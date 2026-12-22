//! `netfusion-helper` — the only part of NetFusion that runs with root privileges.
//!
//! It is started on demand through PolicyKit (`pkexec /usr/libexec/netfusion-helper <command>`)
//! and does exactly three things:
//!
//! * `apply`   — read a JSON routing *plan* from stdin, validate it, apply it, record how to undo it
//! * `restore` — undo everything NetFusion applied (also used after a crash)
//! * `status`  — print what is currently applied
//!
//! It never runs a shell, never accepts command strings: the plan is a list of strongly typed
//! operations that are re-validated here against NetFusion's own namespace (routing tables 4200–4231,
//! rule priorities 11000–11999, metrics 50–99, firewall marks 0x4e460001–0x4e4600ff, nftables table
//! `netfusion`). It cannot be used to edit anything else.

use netfusion_routing::exec::{apply, load_state, restore};
use netfusion_routing::{Plan, RealExecutor};
use serde::Serialize;
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

const STATE_PATH: &str = "/var/lib/netfusion/applied.json";
const MAX_INPUT: u64 = 1024 * 1024;

#[derive(Serialize)]
struct Reply {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    notes: Vec<String>,
    steps: usize,
}

fn reply(r: Reply) -> ExitCode {
    println!("{}", serde_json::to_string(&r).unwrap_or_else(|_| "{\"ok\":false}".into()));
    if r.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn fail(msg: impl Into<String>) -> ExitCode {
    reply(Reply { ok: false, error: Some(msg.into()), notes: vec![], steps: 0 })
}

fn ensure_state_dir() -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = Path::new(STATE_PATH).parent().unwrap();
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("cannot protect {}: {e}", dir.display()))
}

fn main() -> ExitCode {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        return fail("netfusion-helper must run as root. NetFusion starts it through PolicyKit (pkexec); do not run it directly.");
    }
    let cmd = std::env::args().nth(1).unwrap_or_default();
    if let Err(e) = ensure_state_dir() {
        return fail(e);
    }
    let state = Path::new(STATE_PATH);
    let mut exec = RealExecutor;
    match cmd.as_str() {
        "apply" => {
            let mut buf = String::new();
            if let Err(e) = std::io::stdin().take(MAX_INPUT + 1).read_to_string(&mut buf) {
                return fail(format!("could not read plan: {e}"));
            }
            if buf.len() as u64 > MAX_INPUT {
                return fail("plan is too large");
            }
            let plan: Plan = match serde_json::from_str(&buf) {
                Ok(p) => p,
                Err(e) => return fail(format!("plan is not valid: {e}")),
            };
            match apply(&mut exec, &plan, state) {
                Ok(st) => reply(Reply { ok: true, error: None, notes: plan.warnings, steps: st.steps.len() }),
                Err(e) => fail(e.to_string()),
            }
        }
        "restore" => match restore(&mut exec, state) {
            Ok((n, failures)) => reply(Reply { ok: failures.is_empty(), error: (!failures.is_empty()).then(|| "some changes could not be undone".to_string()), notes: failures, steps: n }),
            Err(e) => fail(e.to_string()),
        },
        "status" => match load_state(state) {
            Ok(Some(st)) => reply(Reply { ok: true, error: None, notes: st.steps.iter().map(|s| s.done.clone()).collect(), steps: st.steps.len() }),
            Ok(None) => reply(Reply { ok: true, error: None, notes: vec!["no NetFusion routing changes are applied".into()], steps: 0 }),
            Err(e) => fail(e.to_string()),
        },
        _ => fail("usage: netfusion-helper <apply|restore|status>"),
    }
}
