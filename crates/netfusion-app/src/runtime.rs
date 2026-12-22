//! Starts the background services on their own thread with a Tokio runtime and dispatches UI commands.

use crate::monitoring::{self, HealthChanged};
use crate::routing_svc::{routing_loop, RoutingMsg};
use crate::shared::{now_ms, Shared};
use crate::speed_svc::{self, SpeedControl};
use crate::wifi_svc::wifi_loop;
use netfusion_core::*;
use netfusion_storage::Store;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::unbounded_channel;

/// Open the database; falls back to "no history" (with a message) rather than refusing to start.
fn open_store(cfg: &AppConfig, demo: bool) -> (Option<Store>, Option<String>) {
    if demo {
        return (Store::open_in_memory().ok(), None);
    }
    let path = match cfg.db_path() {
        Ok(p) => p,
        Err(e) => return (None, Some(format!("history disabled: {e}"))),
    };
    if let Some(dir) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            return (None, Some(format!("history disabled: cannot create {}: {e}", dir.display())));
        }
    }
    match Store::open(&path) {
        Ok(s) => (Some(s), None),
        Err(e) => (None, Some(format!("history disabled: cannot open {}: {e}", path.display()))),
    }
}

pub fn spawn(config: AppConfig, demo: bool, startup_notes: Vec<String>, cmd_rx: Receiver<UiCommand>, events: Sender<ServiceEvent>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("netfusion-services".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(3).enable_all().thread_name("netfusion-worker").build() {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("cannot start the async runtime: {e}");
                    return;
                }
            };
            rt.block_on(run(config, demo, startup_notes, cmd_rx, events));
            rt.shutdown_timeout(Duration::from_secs(2));
        })
        .expect("spawn services thread")
}

async fn run(config: AppConfig, demo: bool, startup_notes: Vec<String>, cmd_rx: Receiver<UiCommand>, events: Sender<ServiceEvent>) {
    let (store, store_err) = open_store(&config, demo);
    let sh = Arc::new(Shared::new(events, config, demo, store));
    sh.emit(ServiceEvent::DemoMode(demo));
    sh.log(LogLevel::Info, "app", if demo { "NetFusion started in DEMO mode — all data is simulated" } else { "NetFusion started" });
    for n in startup_notes {
        sh.log(LogLevel::Warn, "app", n);
    }
    if let Some(e) = store_err {
        sh.log(LogLevel::Error, "storage", e.clone());
        sh.notice(NoticeLevel::Warning, e);
    }
    if !demo {
        if let Some(Ok(v)) = sh.with_store(|s| s.recent_speedtests(30)) {
            sh.emit(ServiceEvent::SpeedTestHistory(v));
        }
    }

    let (wifi_tx, wifi_rx) = unbounded_channel::<WifiCommand>();
    let (route_tx, route_rx) = unbounded_channel::<RoutingMsg>();
    let (health_tx, mut health_rx) = unbounded_channel::<HealthChanged>();
    let speed = Arc::new(SpeedControl::default());

    tokio::spawn(monitoring::stats_loop(sh.clone()));
    tokio::spawn(monitoring::process_loop(sh.clone()));
    tokio::spawn(monitoring::health_loop(sh.clone(), health_tx));
    tokio::spawn(wifi_loop(sh.clone(), wifi_rx));
    tokio::spawn(routing_loop(sh.clone(), route_rx));
    {
        let route_tx = route_tx.clone();
        tokio::spawn(async move {
            while health_rx.recv().await.is_some() {
                let _ = route_tx.send(RoutingMsg::Replan);
            }
        });
    }
    // housekeeping: flush usage regularly, apply retention once a day
    {
        let sh = sh.clone();
        tokio::spawn(async move {
            let mut last_cleanup = std::time::Instant::now() - Duration::from_secs(86_400);
            while !sh.shutting_down() {
                tokio::time::sleep(Duration::from_secs(sh.cfg().storage.flush_interval_secs.clamp(5, 600))).await;
                sh.flush_usage();
                if last_cleanup.elapsed() > Duration::from_secs(86_400) {
                    last_cleanup = std::time::Instant::now();
                    let days = sh.cfg().storage.retention_days;
                    if let Some(Ok(n)) = sh.with_store(|s| s.cleanup(days, (now_ms() / 1000) as i64)) {
                        if n > 0 {
                            sh.log(LogLevel::Info, "storage", format!("removed {n} old history rows"));
                        }
                    }
                }
            }
        });
    }

    // the UI sends on a std channel; bridge it into async land
    let (ui_tx, mut ui_rx) = unbounded_channel::<UiCommand>();
    std::thread::spawn(move || {
        while let Ok(c) = cmd_rx.recv() {
            let stop = matches!(c, UiCommand::Shutdown);
            if ui_tx.send(c).is_err() || stop {
                break;
            }
        }
        // channel closed without Shutdown (window closed) → make sure the dispatcher ends
        let _ = ui_tx.send(UiCommand::Shutdown);
    });

    while let Some(cmd) = ui_rx.recv().await {
        match cmd {
            UiCommand::Shutdown => break,
            UiCommand::Wifi(c) => {
                let _ = wifi_tx.send(c);
            }
            UiCommand::StartSpeedTest(t) => {
                tokio::spawn(speed_svc::start(sh.clone(), speed.clone(), t));
            }
            UiCommand::CancelSpeedTest => speed.cancel(),
            UiCommand::PreviewRouting(c) => {
                let _ = route_tx.send(RoutingMsg::Preview(c));
            }
            UiCommand::ApplyRouting(c) => {
                let _ = route_tx.send(RoutingMsg::Apply(c));
            }
            UiCommand::RestoreDefaultRouting => {
                let _ = route_tx.send(RoutingMsg::Restore);
            }
            UiCommand::LaunchApp { app_id } => {
                let _ = route_tx.send(RoutingMsg::Launch(app_id));
            }
            UiCommand::SaveConfig(c) => save_config(&sh, c),
            UiCommand::QueryHistory(q) => {
                tokio::spawn(speed_svc::history(sh.clone(), q));
            }
            UiCommand::ExportHistory { query, format, path } => {
                tokio::spawn(speed_svc::export(sh.clone(), query, format, path));
            }
            UiCommand::CleanupHistory => {
                let days = sh.cfg().storage.retention_days;
                match sh.with_store(|s| s.cleanup(days, (now_ms() / 1000) as i64)) {
                    Some(Ok(n)) => sh.notice(NoticeLevel::Success, format!("Deleted {n} history rows older than {days} days")),
                    Some(Err(e)) => sh.notice(NoticeLevel::Error, format!("Cleanup failed: {e}")),
                    None => sh.notice(NoticeLevel::Warning, "History database is not available"),
                }
            }
        }
    }
    sh.log(LogLevel::Info, "app", "shutting down");
    sh.request_shutdown();
    sh.flush_usage();
}

fn save_config(sh: &Shared, c: AppConfig) {
    let problems = c.routing.validate_all();
    // an unfinished routing draft must not block saving unrelated settings, so only log it
    if !problems.is_empty() {
        sh.log(LogLevel::Debug, "config", format!("routing draft has issues (saved anyway, cannot be applied): {}", problems.join("; ")));
    }
    *sh.config.lock().unwrap_or_else(|e| e.into_inner()) = c.clone();
    if sh.demo {
        return; // demo mode never writes to the user's configuration
    }
    if let Err(e) = c.save() {
        sh.log(LogLevel::Error, "config", format!("could not save settings: {e}"));
        sh.notice(NoticeLevel::Error, format!("Could not save settings: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Instant;

    struct Harness {
        cmd: Sender<UiCommand>,
        ev: Receiver<ServiceEvent>,
        handle: Option<std::thread::JoinHandle<()>>,
        log: Vec<ServiceEvent>,
    }

    impl Harness {
        fn start(demo: bool) -> Self {
            let (cmd, cmd_rx) = channel();
            let (ev_tx, ev) = channel();
            let handle = spawn(AppConfig::default(), demo, vec![], cmd_rx, ev_tx);
            Self { cmd, ev, handle: Some(handle), log: Vec::new() }
        }

        /// Wait until an event matching `f` arrives (everything seen is kept in `log`).
        fn wait<T>(&mut self, secs: u64, mut f: impl FnMut(&ServiceEvent) -> Option<T>) -> Option<T> {
            if let Some(i) = self.log.iter().position(|e| f(e).is_some()) {
                let e = self.log.remove(i);
                return f(&e);
            }
            let end = Instant::now() + Duration::from_secs(secs);
            while Instant::now() < end {
                if let Ok(e) = self.ev.recv_timeout(Duration::from_millis(100)) {
                    if let Some(v) = f(&e) {
                        return Some(v);
                    }
                    self.log.push(e);
                }
            }
            None
        }

        fn stop(mut self) {
            self.cmd.send(UiCommand::Shutdown).unwrap();
            self.handle.take().unwrap().join().unwrap();
        }
    }

    #[test]
    fn demo_mode_end_to_end() {
        let mut h = Harness::start(true);
        assert_eq!(h.wait(5, |e| matches!(e, ServiceEvent::DemoMode(true)).then_some(())), Some(()));
        // statistics: 3 simulated adapters with rates after the second tick
        let snap = h.wait(10, |e| match e {
            ServiceEvent::Snapshot(s) if s.total_rx_rate() > 0.0 => Some(s.clone()),
            _ => None,
        });
        let snap = snap.expect("snapshot with traffic");
        assert_eq!(snap.uplinks().count(), 3);
        assert!(snap.uplinks().all(|a| a.info.model.as_deref().unwrap_or("").contains("SIMULATED")));
        // simulated Wi-Fi
        assert!(h.wait(10, |e| matches!(e, ServiceEvent::WifiAvailability { available: true, .. }).then_some(())).is_some());
        let devs = h.wait(10, |e| if let ServiceEvent::WifiDevices(d) = e { Some(d.clone()) } else { None }).unwrap();
        assert_eq!(devs.len(), 3);
        h.cmd.send(UiCommand::Wifi(WifiCommand::Scan { iface: devs[0].iface.clone() })).unwrap();
        let scan = h.wait(10, |e| if let ServiceEvent::WifiScan { result, .. } = e { Some(result.clone()) } else { None }).unwrap();
        assert!(!scan.unwrap().is_empty());
        // simulated applications
        let apps = h.wait(15, |e| if let ServiceEvent::Processes { apps, .. } = e { (!apps.is_empty()).then(|| apps.clone()) } else { None });
        assert!(apps.is_some());
        // health: simulated, online
        assert!(h.wait(15, |e| matches!(e, ServiceEvent::Snapshot(s) if s.uplinks().all(|a| a.health.online == Some(true))).then_some(())).is_some());
        // routing: preview shows commands, apply is simulated and clearly says so, restore returns to default
        let mut cfg = RoutingConfig { mode: ConnectionMode::LoadBalance, ..Default::default() };
        for (i, n) in ["wlan0", "wlan1", "wlan2"].iter().enumerate() {
            let mut p = AdapterPolicy::new(*n);
            p.role = if i == 0 { AdapterRole::Primary } else { AdapterRole::Secondary };
            cfg.adapters.push(p);
        }
        h.cmd.send(UiCommand::PreviewRouting(cfg.clone())).unwrap();
        let prev = h.wait(10, |e| if let ServiceEvent::Routing(r) = e { Some(r.clone()) } else { None }).unwrap();
        assert!(prev.preview_only && prev.error.is_none(), "{prev:?}");
        assert!(prev.plan_preview.iter().any(|l| l.contains("ip")), "{prev:?}");
        h.cmd.send(UiCommand::ApplyRouting(cfg)).unwrap();
        let applied = h.wait(10, |e| if let ServiceEvent::Routing(r) = e { Some(r.clone()) } else { None }).unwrap();
        assert_eq!(applied.active_mode, Some(ConnectionMode::LoadBalance));
        assert!(applied.notes.iter().any(|n| n.contains("SIMULATED")), "{applied:?}");
        h.cmd.send(UiCommand::RestoreDefaultRouting).unwrap();
        let restored = h.wait(10, |e| if let ServiceEvent::Routing(r) = e { Some(r.clone()) } else { None }).unwrap();
        assert_eq!(restored.active_mode, None);
        // simulated speed test on one adapter
        h.cmd.send(UiCommand::StartSpeedTest(SpeedTestTarget::Adapter("wlan1".into()))).unwrap();
        let res = h.wait(20, |e| if let ServiceEvent::SpeedTest(SpeedTestEvent::Finished { result, .. }) = e { Some(result.clone()) } else { None }).expect("speed test result");
        assert!(res.server.contains("SIMULATED"), "demo speed tests must say they are simulated");
        // history works against the in-memory database
        let q = HistoryQuery::default();
        h.cmd.send(UiCommand::QueryHistory(q)).unwrap();
        assert!(h.wait(10, |e| matches!(e, ServiceEvent::History { .. }).then_some(())).is_some());
        // launching apps is refused in demo mode
        h.cmd.send(UiCommand::LaunchApp { app_id: "x".into() }).unwrap();
        assert!(h.wait(10, |e| matches!(e, ServiceEvent::Notice(n) if n.text.contains("demo")).then_some(())).is_some());
        h.stop();
    }

    #[test]
    fn real_mode_reads_this_machine_and_degrades_gracefully() {
        // isolate config + data so the test never touches the real home directory
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("HOME", tmp.path());
        std::env::set_var("XDG_CONFIG_HOME", tmp.path().join("config"));
        std::env::set_var("XDG_DATA_HOME", tmp.path().join("data"));
        let mut h = Harness::start(false);
        assert_eq!(h.wait(5, |e| matches!(e, ServiceEvent::DemoMode(false)).then_some(())), Some(()));
        let snap = h.wait(10, |e| if let ServiceEvent::Snapshot(s) = e { Some(s.clone()) } else { None }).expect("real snapshot");
        assert!(snap.adapters.iter().any(|a| a.info.name == "lo"), "reads /proc/net/dev for real");
        assert!(snap.adapters.iter().all(|a| !a.info.model.as_deref().unwrap_or("").contains("SIMULATED")));
        // no NetworkManager in this sandbox: the Wi-Fi page must get a reason instead of fake data
        let avail = h.wait(30, |e| if let ServiceEvent::WifiAvailability { available, reason } = e { Some((*available, reason.clone())) } else { None }).expect("wifi availability");
        if !avail.0 {
            assert!(avail.1.unwrap().to_lowercase().contains("networkmanager"));
        }
        // process monitor is real
        let st = h.wait(15, |e| if let ServiceEvent::Processes { status, .. } = e { Some(status.clone()) } else { None }).expect("process status");
        assert!(st.available || st.note.is_some());
        // routing preview with no usable uplink returns a clear error, never a panic and never touches the system
        let mut cfg = RoutingConfig::default();
        cfg.adapters.push(AdapterPolicy { role: AdapterRole::Primary, ..AdapterPolicy::new("wlan9") });
        h.cmd.send(UiCommand::PreviewRouting(cfg)).unwrap();
        let prev = h.wait(10, |e| if let ServiceEvent::Routing(r) = e { Some(r.clone()) } else { None }).unwrap();
        assert!(prev.error.is_some() && prev.preview_only, "{prev:?}");
        // history: empty but valid; settings persist to the temp dir
        h.cmd.send(UiCommand::QueryHistory(HistoryQuery::default())).unwrap();
        assert!(h.wait(10, |e| matches!(e, ServiceEvent::History { .. }).then_some(())).is_some());
        let mut cfg = AppConfig::default();
        cfg.ui.theme = ThemeMode::Light;
        h.cmd.send(UiCommand::SaveConfig(cfg)).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        h.stop();
        let saved = AppConfig::load().unwrap();
        assert_eq!(saved.ui.theme, ThemeMode::Light);
        assert!(tmp.path().join("config").join("netfusion").join("config.toml").exists() || AppConfig::config_path().unwrap().exists());
    }
}
