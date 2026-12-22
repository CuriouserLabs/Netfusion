//! Applying plans, recording inverses and rolling back.

use crate::error::{RoutingError, RoutingResult};
use crate::ops::{CommandSpec, Op, Plan, Program};
use netfusion_core::ConnectionMode;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

pub trait Executor {
    fn run(&mut self, spec: &CommandSpec) -> RoutingResult<()>;
    /// Current value of `net.ipv4.fib_multipath_hash_policy` (to restore it later).
    fn read_multipath_policy(&mut self) -> Option<String>;
}

/// Runs commands for real (needs root — the GUI never does this itself; the PolicyKit helper does).
pub struct RealExecutor;

fn resolve(p: Program) -> RoutingResult<&'static str> {
    p.candidates().iter().copied().find(|c| Path::new(c).exists()).ok_or_else(|| RoutingError::ProgramMissing(p.name().to_string()))
}

impl Executor for RealExecutor {
    fn run(&mut self, spec: &CommandSpec) -> RoutingResult<()> {
        let bin = resolve(spec.program)?;
        let mut cmd = Command::new(bin);
        cmd.args(&spec.args).env_clear().env("LC_ALL", "C").stdout(Stdio::null()).stderr(Stdio::piped());
        cmd.stdin(if spec.stdin.is_some() { Stdio::piped() } else { Stdio::null() });
        let mut child = cmd.spawn().map_err(|e| RoutingError::CommandFailed { command: spec.display(), code: None, stderr: e.to_string() })?;
        if let (Some(data), Some(mut stdin)) = (&spec.stdin, child.stdin.take()) {
            stdin.write_all(data.as_bytes()).map_err(|e| RoutingError::CommandFailed { command: spec.display(), code: None, stderr: e.to_string() })?;
        }
        let out = child.wait_with_output().map_err(|e| RoutingError::CommandFailed { command: spec.display(), code: None, stderr: e.to_string() })?;
        if out.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if stderr.contains("Operation not permitted") || stderr.contains("Permission denied") {
            return Err(RoutingError::PermissionDenied(spec.display()));
        }
        Err(RoutingError::CommandFailed { command: spec.display(), code: out.status.code(), stderr })
    }

    fn read_multipath_policy(&mut self) -> Option<String> {
        std::fs::read_to_string("/proc/sys/net/ipv4/fib_multipath_hash_policy").ok().map(|s| s.trim().to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedStep {
    /// Human-readable description of what was done.
    pub done: String,
    /// How to undo it (`None` = nothing to undo).
    pub inverse: Option<CommandSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AppliedState {
    pub mode: Option<ConnectionMode>,
    pub steps: Vec<AppliedStep>,
}

fn state_err(path: &Path, e: impl ToString) -> RoutingError {
    RoutingError::State { path: path.display().to_string(), message: e.to_string() }
}

pub fn load_state(path: &Path) -> RoutingResult<Option<AppliedState>> {
    match std::fs::read_to_string(path) {
        Ok(s) => serde_json::from_str(&s).map(Some).map_err(|e| state_err(path, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(state_err(path, e)),
    }
}

fn save_state(path: &Path, st: &AppliedState) -> RoutingResult<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| state_err(path, e))?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(st).map_err(|e| state_err(path, e))?).map_err(|e| state_err(path, e))?;
    std::fs::rename(&tmp, path).map_err(|e| state_err(path, e))
}

/// Run all recorded inverses (newest first). Individual failures (e.g. a route that is already gone)
/// are collected, not fatal. Always removes the state file. Returns `(steps_undone, failures)`.
pub fn restore(exec: &mut dyn Executor, state_path: &Path) -> RoutingResult<(usize, Vec<String>)> {
    let Some(st) = load_state(state_path)? else { return Ok((0, vec![])) };
    let mut failures = Vec::new();
    let mut n = 0;
    for step in st.steps.iter().rev() {
        if let Some(inv) = &step.inverse {
            match exec.run(inv) {
                Ok(()) => n += 1,
                Err(e) => failures.push(format!("{}: {e}", inv.display())),
            }
        }
    }
    let _ = std::fs::remove_file(state_path);
    Ok((n, failures))
}

fn rollback_in_memory(exec: &mut dyn Executor, st: &AppliedState) -> String {
    let mut failed = 0;
    for step in st.steps.iter().rev() {
        if let Some(inv) = &step.inverse {
            if exec.run(inv).is_err() {
                failed += 1;
            }
        }
    }
    if failed == 0 {
        "All earlier changes were rolled back.".into()
    } else {
        format!("{failed} change(s) could not be rolled back automatically — use 'Restore default routing'.")
    }
}

/// Validate and apply a plan. Any previous NetFusion state is restored first, so applying is idempotent.
/// If a step fails, every step already done is undone.
pub fn apply(exec: &mut dyn Executor, plan: &Plan, state_path: &Path) -> RoutingResult<AppliedState> {
    plan.validate()?;
    restore(exec, state_path)?;
    let mut st = AppliedState { mode: plan.mode, steps: Vec::new() };
    for (i, op) in plan.ops.iter().enumerate() {
        let spec = op.to_command();
        let inverse = match op {
            Op::MultipathHashPolicy { .. } => exec.read_multipath_policy().and_then(|v| v.parse::<u8>().ok()).filter(|v| *v <= 2).map(|v| Op::MultipathHashPolicy { value: v }.to_command()),
            other => other.inverse(),
        };
        if let Err(e) = exec.run(&spec) {
            // a step that failed might have partially applied (nft/ip are atomic per command, so normally not)
            let rollback = rollback_in_memory(exec, &st);
            let _ = std::fs::remove_file(state_path);
            return Err(RoutingError::ApplyFailed { step: i + 1, command: spec.display(), cause: e.to_string(), rollback });
        }
        st.steps.push(AppliedStep { done: spec.display(), inverse });
        save_state(state_path, &st)?; // persisted after *every* step so a crash can still be rolled back
    }
    Ok(st)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ops::NextHop;

    #[derive(Default)]
    pub struct MockExec {
        pub log: Vec<String>,
        pub fail_on: Option<usize>, // index into log of commands that should fail
        pub prev_policy: Option<String>,
        pub fail_matching: Option<String>,
    }
    impl Executor for MockExec {
        fn run(&mut self, spec: &CommandSpec) -> RoutingResult<()> {
            let n = self.log.len();
            self.log.push(spec.display());
            if self.fail_on == Some(n) || self.fail_matching.as_ref().is_some_and(|m| spec.display().contains(m)) {
                return Err(RoutingError::CommandFailed { command: spec.display(), code: Some(2), stderr: "RTNETLINK answers: File exists".into() });
            }
            Ok(())
        }
        fn read_multipath_policy(&mut self) -> Option<String> {
            self.prev_policy.clone()
        }
    }

    fn plan3() -> Plan {
        Plan {
            mode: Some(ConnectionMode::LoadBalance),
            ops: vec![
                Op::TableDefault { table: 4200, gateway: "192.168.0.1".parse().unwrap(), dev: "wlan0".into() },
                Op::RuleFrom { prio: 11000, from: "192.168.0.20".parse().unwrap(), table: 4200 },
                Op::MultipathHashPolicy { value: 1 },
                Op::MainDefault { metric: 50, nexthops: vec![NextHop { gateway: "192.168.0.1".parse().unwrap(), dev: "wlan0".into(), weight: 1 }] },
            ],
            warnings: vec![],
        }
    }

    #[test]
    fn apply_records_inverses_and_restore_undoes_in_reverse_order() {
        let dir = tempfile::tempdir().unwrap();
        let sp = dir.path().join("state.json");
        let mut ex = MockExec { prev_policy: Some("0".into()), ..Default::default() };
        let st = apply(&mut ex, &plan3(), &sp).unwrap();
        assert_eq!(st.steps.len(), 4);
        assert!(sp.exists());
        ex.log.clear();
        let (n, fails) = restore(&mut ex, &sp).unwrap();
        assert!(fails.is_empty());
        assert_eq!(n, 4);
        assert_eq!(
            ex.log,
            [
                "ip -4 route del default metric 50",
                "sysctl -w net.ipv4.fib_multipath_hash_policy=0", // previous value restored
                "ip -4 rule del priority 11000",
                "ip -4 route flush table 4200",
            ]
        );
        assert!(!sp.exists(), "state removed after restore");
        // restoring again is a harmless no-op
        assert_eq!(restore(&mut ex, &sp).unwrap(), (0, vec![]));
    }

    #[test]
    fn failure_midway_rolls_back_what_was_done() {
        let dir = tempfile::tempdir().unwrap();
        let sp = dir.path().join("state.json");
        let mut ex = MockExec { fail_matching: Some("route replace default metric".into()), ..Default::default() };
        let mut p = plan3();
        p.ops[3] = Op::MainDefault {
            metric: 50,
            nexthops: vec![NextHop { gateway: "192.168.0.1".parse().unwrap(), dev: "wlan0".into(), weight: 1 }, NextHop { gateway: "192.168.1.1".parse().unwrap(), dev: "wlan1".into(), weight: 1 }],
        };
        let e = apply(&mut ex, &p, &sp).unwrap_err();
        match e {
            RoutingError::ApplyFailed { step, rollback, .. } => {
                assert_eq!(step, 4);
                assert!(rollback.contains("rolled back"));
            }
            other => panic!("{other:?}"),
        }
        assert!(ex.log.iter().any(|l| l == "ip -4 rule del priority 11000"));
        assert!(ex.log.iter().any(|l| l == "ip -4 route flush table 4200"));
        assert!(!sp.exists());
    }

    #[test]
    fn reapply_first_restores_previous_state() {
        let dir = tempfile::tempdir().unwrap();
        let sp = dir.path().join("state.json");
        let mut ex = MockExec::default();
        apply(&mut ex, &plan3(), &sp).unwrap();
        ex.log.clear();
        apply(&mut ex, &plan3(), &sp).unwrap();
        let first_add = ex.log.iter().position(|l| l.contains("route replace")).unwrap();
        let last_del = ex.log.iter().rposition(|l| l.contains(" del ") || l.contains("flush")).unwrap();
        assert!(last_del < first_add, "old state removed before new state is applied: {:?}", ex.log);
    }

    #[test]
    fn invalid_plan_is_never_executed() {
        let dir = tempfile::tempdir().unwrap();
        let mut ex = MockExec::default();
        let bad = Plan { mode: None, ops: vec![Op::TableDefault { table: 254, gateway: "10.0.0.1".parse().unwrap(), dev: "x".into() }], warnings: vec![] };
        assert!(matches!(apply(&mut ex, &bad, &dir.path().join("s.json")), Err(RoutingError::Unsafe(_))));
        assert!(ex.log.is_empty());
    }

    #[test]
    fn real_executor_reports_missing_or_unprivileged_commands_cleanly() {
        // Without privileges (or without iproute2) this must produce a friendly error, not a panic.
        let mut ex = RealExecutor;
        let r = ex.run(&CommandSpec::new(Program::Ip, &["-4", "route", "flush", "table", "4231"]));
        match r {
            Ok(()) => {} // running as root in a sandbox: allowed, harmless on an empty private table
            Err(RoutingError::PermissionDenied(_)) | Err(RoutingError::ProgramMissing(_)) | Err(RoutingError::CommandFailed { .. }) => {}
            Err(other) => panic!("unexpected {other:?}"),
        }
    }
}
