//! The helper is the only privileged program: check how it behaves when started carelessly.

use std::io::Write;
use std::process::{Command, Stdio};

fn euid_is_root() -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").map(|m| m.uid() == 0).unwrap_or(false)
}

fn run(args: &[&str], stdin: &str) -> (i32, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_netfusion-helper")).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    // the helper may exit before reading (non-root refusal), so a closed pipe is fine
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let out = child.wait_with_output().unwrap();
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).to_string())
}

#[test]
fn refuses_to_do_anything_without_root() {
    if euid_is_root() {
        return; // covered by the next test
    }
    for verb in ["apply", "restore", "status", "bogus"] {
        let (code, out) = run(&[verb], "{}");
        assert_eq!(code, 1, "{verb}");
        assert!(out.contains("must run as root"), "{out}");
    }
}

#[test]
fn rejects_unknown_verbs_and_garbage_plans() {
    if !euid_is_root() {
        return; // non-root runs are covered above
    }
    let (code, out) = run(&["bogus"], "");
    assert_eq!(code, 1);
    assert!(out.contains("usage"), "{out}");
    // not JSON, wrong shape, and an out-of-namespace operation: nothing may be executed
    for bad in ["not json", "{\"ops\":[{\"MainDefault\":{}}]}", "{\"mode\":null,\"ops\":[{\"TableDefault\":{\"table\":254,\"gateway\":\"10.0.0.1\",\"dev\":\"lo\"}}],\"warnings\":[]}"] {
        let (code, out) = run(&["apply"], bad);
        assert_eq!(code, 1, "{bad}");
        assert!(out.contains("\"ok\":false"), "{out}");
    }
}
