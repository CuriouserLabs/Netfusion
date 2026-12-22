//! Routing service. The GUI never changes routes itself: plans are built here (unprivileged, pure),
//! then handed to `netfusion-helper` through PolicyKit (`pkexec`), which re-validates and applies them.

use crate::shared::Shared;
use netfusion_core::*;
use netfusion_routing::plan::app_cgroup_path;
use netfusion_routing::{build_plan, Plan, PlanInput, RoutingError, UplinkState};
use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::mpsc::UnboundedReceiver;

#[derive(Debug)]
pub enum RoutingMsg {
    Preview(RoutingConfig),
    Apply(RoutingConfig),
    Restore,
    /// Link health or the adapter list changed.
    Replan,
    Launch(String),
}

#[derive(serde::Deserialize, Debug, Default)]
struct HelperReply {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    notes: Vec<String>,
}

/// Fixed install locations of the privileged helper. (Debug builds also accept `NETFUSION_HELPER`.)
fn helper_path() -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        if let Some(p) = std::env::var_os("NETFUSION_HELPER").map(PathBuf::from).filter(|p| p.is_file()) {
            return Some(p);
        }
    }
    ["/usr/libexec/netfusion-helper", "/usr/lib/netfusion/netfusion-helper"].iter().map(PathBuf::from).find(|p| p.is_file())
}

/// Run `pkexec <helper> <verb>` with an optional JSON plan on stdin.
async fn run_helper(verb: &'static str, stdin: Option<String>) -> Result<HelperReply, String> {
    let helper = helper_path().ok_or_else(|| "the NetFusion helper is not installed (expected /usr/libexec/netfusion-helper). Install the .deb package or see docs/INSTALL.md.".to_string())?;
    let mut cmd = Command::new("pkexec");
    cmd.arg(&helper).arg(verb).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "pkexec was not found — install the 'policykit-1' package".to_string()
        } else {
            format!("could not start pkexec: {e}")
        }
    })?;
    if let Some(mut si) = child.stdin.take() {
        if let Some(data) = stdin {
            si.write_all(data.as_bytes()).await.map_err(|e| format!("could not send the plan to the helper: {e}"))?;
        }
        // dropping closes stdin
    }
    // generous: the user may take a while to type the administrator password
    let out =
        tokio::time::timeout(Duration::from_secs(180), child.wait_with_output()).await.map_err(|_| "timed out waiting for administrator authorisation".to_string())?.map_err(|e| e.to_string())?;
    let code = out.status.code();
    if matches!(code, Some(126) | Some(127)) {
        return Err("administrator authorisation was cancelled or denied — nothing was changed".into());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout.lines().rev().find(|l| l.trim_start().starts_with('{'));
    match line.and_then(|l| serde_json::from_str::<HelperReply>(l).ok()) {
        Some(r) => Ok(r),
        None => Err(format!("unexpected helper output (exit {code:?}): {}", String::from_utf8_lossy(&out.stderr).trim())),
    }
}

fn current_uid() -> u32 {
    std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(1000)
}

pub struct RoutingService {
    sh: Arc<Shared>,
    /// What is applied to the kernel now.
    active: Option<(RoutingConfig, Plan)>,
    /// Links that failed while `auto_recovery` is off: stay excluded until the user applies again.
    sticky_down: BTreeSet<String>,
    last_replan: Option<Instant>,
}

impl RoutingService {
    pub fn new(sh: Arc<Shared>) -> Self {
        Self { sh, active: None, sticky_down: BTreeSet::new(), last_replan: None }
    }

    fn status(&self, error: Option<String>, notes: Vec<String>) -> RoutingStatus {
        RoutingStatus { active_mode: self.active.as_ref().map(|(c, _)| c.mode), plan_preview: Vec::new(), notes, error, preview_only: false }
    }

    fn uplinks(&self, cfg: &RoutingConfig) -> Vec<UplinkState> {
        let health = self.sh.health.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let snap = self.sh.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(snap) = snap else { return Vec::new() };
        let _ = cfg;
        snap.uplinks()
            .filter(|a| a.info.is_up())
            .filter_map(|a| {
                let ip = a.info.ipv4.first()?.parse().ok()?;
                let gw = a.info.gateway.as_ref()?.parse().ok()?;
                let healthy = health.get(&a.info.name).and_then(|h| h.online) != Some(false) && !self.sticky_down.contains(&a.info.name);
                Some(UplinkState { name: a.info.name.clone(), ipv4: ip, gateway: gw, healthy })
            })
            .collect()
    }

    fn running_scopes(cfg: &RoutingConfig, uid: u32) -> Vec<String> {
        cfg.app_preferences.iter().filter(|p| Path::new("/sys/fs/cgroup").join(app_cgroup_path(uid, &p.app_id)).exists()).map(|p| p.app_id.clone()).collect()
    }

    fn plan_for(&self, cfg: &RoutingConfig) -> Result<Plan, RoutingError> {
        let uid = current_uid();
        let scopes = Self::running_scopes(cfg, uid);
        build_plan(PlanInput { cfg, uplinks: &self.uplinks(cfg), uid, active_scopes: &scopes })
    }

    pub async fn preview(&self, cfg: RoutingConfig) {
        match self.plan_for(&cfg) {
            Ok(plan) => {
                let mut st = self.status(None, plan.warnings.clone());
                st.plan_preview = plan.preview();
                st.preview_only = true;
                self.sh.emit(ServiceEvent::Routing(st));
            }
            Err(e) => {
                let mut st = self.status(Some(e.to_string()), vec![]);
                st.preview_only = true;
                self.sh.emit(ServiceEvent::Routing(st));
            }
        }
    }

    /// Build and apply. `silent` suppresses the success toast (automatic failover).
    async fn apply_cfg(&mut self, cfg: RoutingConfig) -> Result<Vec<String>, String> {
        let plan = self.plan_for(&cfg).map_err(|e| e.to_string())?;
        if self.sh.demo {
            self.active = Some((cfg.clone(), plan.clone()));
            let mut notes = plan.warnings.clone();
            notes.push("SIMULATED — demo mode did not change anything on this computer.".into());
            return Ok(notes);
        }
        let json = serde_json::to_string(&plan).map_err(|e| e.to_string())?;
        self.sh.log(LogLevel::Info, "routing", format!("applying {} ({} steps)", cfg.mode.label(), plan.ops.len()));
        match run_helper("apply", Some(json)).await {
            Ok(r) if r.ok => {
                let mut notes = plan.warnings.clone();
                notes.extend(r.notes);
                self.active = Some((cfg, plan));
                Ok(notes)
            }
            Ok(r) => {
                // the helper rolls back on failure → default routing is in place again
                self.active = None;
                Err(r.error.unwrap_or_else(|| "the helper reported a failure".into()))
            }
            Err(e) => Err(e),
        }
    }

    pub async fn apply(&mut self, cfg: RoutingConfig) {
        self.sticky_down.clear();
        match self.apply_cfg(cfg).await {
            Ok(notes) => self.sh.emit(ServiceEvent::Routing(self.status(None, notes))),
            Err(e) => {
                self.sh.log(LogLevel::Error, "routing", &e);
                self.sh.emit(ServiceEvent::Routing(self.status(Some(e), vec![])));
            }
        }
    }

    pub async fn restore(&mut self) {
        self.sticky_down.clear();
        let result = if self.sh.demo { Ok(HelperReply { ok: true, ..Default::default() }) } else { run_helper("restore", None).await };
        match result {
            Ok(r) if r.ok => {
                self.active = None;
                self.sh.log(LogLevel::Info, "routing", "default routing restored");
                self.sh.emit(ServiceEvent::Routing(self.status(None, vec![])));
            }
            Ok(r) => {
                self.active = None;
                self.sh.emit(ServiceEvent::Routing(self.status(Some(format!("{} — {}", r.error.unwrap_or_default(), r.notes.join("; "))), vec![])));
            }
            Err(e) => self.sh.emit(ServiceEvent::Routing(self.status(Some(e), vec![]))),
        }
    }

    /// Health or adapters changed: re-plan so failed links are dropped (and recovered ones return).
    pub async fn replan(&mut self) {
        let Some((cfg, old)) = self.active.clone() else { return };
        if !cfg.auto_failover {
            return;
        }
        if self.last_replan.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
            return;
        }
        // remember links that went down when recovery must be manual
        if !cfg.auto_recovery {
            let health = self.sh.health.lock().unwrap_or_else(|e| e.into_inner()).clone();
            for (name, h) in health {
                if h.online == Some(false) {
                    self.sticky_down.insert(name);
                }
            }
        }
        let new = match self.plan_for(&cfg) {
            Ok(p) => p,
            Err(RoutingError::NoUsableUplink) => return,
            Err(e) => {
                self.sh.log(LogLevel::Warn, "routing", format!("re-plan failed: {e}"));
                return;
            }
        };
        if new == old {
            return;
        }
        self.last_replan = Some(Instant::now());
        self.sh.log(LogLevel::Info, "routing", "link health changed — updating routes");
        match self.apply_cfg(cfg).await {
            Ok(notes) => {
                self.sh.notice(NoticeLevel::Info, "Routing updated after a connection change");
                self.sh.emit(ServiceEvent::Routing(self.status(None, notes)));
            }
            Err(e) => {
                self.sh.log(LogLevel::Error, "routing", format!("automatic failover could not be applied: {e}"));
                self.sh.emit(ServiceEvent::Routing(self.status(Some(format!("Automatic failover could not be applied: {e}")), vec![])));
            }
        }
    }

    /// Start an application inside its own systemd scope, make the routing rules for that scope
    /// active, and only then let the program run, so none of its connections can sneak out first.
    pub async fn launch(&mut self, app_id: String) {
        if self.sh.demo {
            self.sh.notice(NoticeLevel::Info, "Launching applications is disabled in demo mode");
            return;
        }
        let Some((cfg, _)) = self.active.clone() else {
            self.sh.notice(NoticeLevel::Warning, "Apply a routing mode first (Connection Manager → Apply)");
            return;
        };
        let Some(pref) = cfg.app_preferences.iter().find(|p| p.app_id == app_id).cloned() else {
            self.sh.notice(NoticeLevel::Warning, "That application preference is not part of the applied routing — press Apply first");
            return;
        };
        let exe = PathBuf::from(&pref.exe_path);
        if !is_valid_app_id(&pref.app_id) || !exe.is_absolute() || !exe.is_file() {
            self.sh.notice(NoticeLevel::Error, format!("Cannot launch {}: '{}' is not an existing executable file", pref.app_id, pref.exe_path));
            return;
        }
        let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_dir()) else {
            self.sh.notice(NoticeLevel::Error, "XDG_RUNTIME_DIR is not set — cannot start the application safely");
            return;
        };
        let dir = runtime.join("netfusion");
        {
            use std::os::unix::fs::DirBuilderExt;
            let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
        }
        let ready = dir.join(format!("{}.ready", pref.app_id));
        let _ = std::fs::remove_file(&ready);
        let unit = format!("netfusion-{}", pref.app_id);

        // The script only waits for the ready file, then execs the program. All variable parts are
        // passed as separate arguments ($1, $2) — nothing is interpolated into the script.
        const SCRIPT: &str = r#"i=0; while [ ! -e "$1" ] && [ "$i" -lt 200 ]; do i=$((i+1)); sleep 0.05; done; [ -e "$1" ] || exit 1; rm -f -- "$1"; shift; exec "$@""#;
        let spawned = Command::new("systemd-run")
            .args(["--user", "--scope", "--quiet", &format!("--unit={unit}"), "--", "sh", "-c", SCRIPT, "sh"])
            .arg(&ready)
            .arg(&exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                self.sh.notice(NoticeLevel::Error, format!("Could not start systemd-run: {e}"));
                return;
            }
        };
        let cg = Path::new("/sys/fs/cgroup").join(app_cgroup_path(current_uid(), &pref.app_id));
        let mut up = false;
        for _ in 0..100 {
            if cg.exists() {
                up = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let stop_scope = |unit: String| async move {
            let _ = Command::new("systemctl").args(["--user", "stop", &format!("{unit}.scope")]).stdout(Stdio::null()).stderr(Stdio::null()).status().await;
        };
        if !up {
            self.sh.notice(NoticeLevel::Error, "The application's control group did not appear — it was not started");
            let _ = child.kill().await;
            stop_scope(unit).await;
            return;
        }
        match self.apply_cfg(cfg).await {
            Ok(notes) => {
                self.sh.emit(ServiceEvent::Routing(self.status(None, notes)));
                if std::fs::File::create(&ready).is_err() {
                    self.sh.notice(NoticeLevel::Error, "Could not release the application — stopping it");
                    stop_scope(unit).await;
                    return;
                }
                self.sh.log(LogLevel::Info, "routing", format!("launched {} pinned to {}", pref.app_id, pref.adapter));
                self.sh.notice(NoticeLevel::Success, format!("{} started — new connections use {}", pref.app_id, pref.adapter));
                tokio::spawn(async move {
                    let _ = child.wait().await; // reap
                });
            }
            Err(e) => {
                // never let the program run un-routed
                self.sh.emit(ServiceEvent::Routing(self.status(Some(e.clone()), vec![])));
                self.sh.notice(NoticeLevel::Error, format!("{} was not started: {e}", pref.app_id));
                let _ = child.kill().await;
                stop_scope(unit).await;
            }
        }
    }
}

pub async fn routing_loop(sh: Arc<Shared>, mut rx: UnboundedReceiver<RoutingMsg>) {
    let mut svc = RoutingService::new(sh);
    while let Some(msg) = rx.recv().await {
        match msg {
            RoutingMsg::Preview(c) => svc.preview(c).await,
            RoutingMsg::Apply(c) => svc.apply(c).await,
            RoutingMsg::Restore => svc.restore().await,
            RoutingMsg::Replan => svc.replan().await,
            RoutingMsg::Launch(id) => svc.launch(id).await,
        }
    }
}
