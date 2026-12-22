//! Security properties that must hold across crate boundaries.

use netfusion_core::*;
use netfusion_routing::{build_plan, Plan, PlanInput, UplinkState};

fn sample_plan() -> Plan {
    let mut cfg = RoutingConfig { mode: ConnectionMode::LoadBalance, ..Default::default() };
    cfg.adapters.push(AdapterPolicy { role: AdapterRole::Primary, max_bandwidth_mbps: Some(40), ..AdapterPolicy::new("wlan0") });
    cfg.adapters.push(AdapterPolicy { role: AdapterRole::Secondary, ..AdapterPolicy::new("wlan1") });
    let up = |n: &str, i: u8| UplinkState { name: n.into(), ipv4: format!("192.168.{i}.20").parse().unwrap(), gateway: format!("192.168.{i}.1").parse().unwrap(), healthy: true };
    build_plan(PlanInput { cfg: &cfg, uplinks: &[up("wlan0", 0), up("wlan1", 1)], uid: 1000, active_scopes: &[] }).unwrap()
}

#[test]
fn a_valid_plan_survives_the_json_hop_to_the_helper() {
    let plan = sample_plan();
    let json = serde_json::to_string(&plan).unwrap();
    let back: Plan = serde_json::from_str(&json).unwrap();
    assert_eq!(plan, back);
    back.validate().unwrap();
}

/// The helper trusts nothing it receives: edit the JSON like an attacker would and make sure validation refuses it.
#[test]
fn tampered_plans_are_refused_by_validation() {
    let json = serde_json::to_string(&sample_plan()).unwrap();
    let tamper = |from: &str, to: &str| {
        assert!(json.contains(from), "test assumes {from} appears in {json}");
        json.replacen(from, to, 1)
    };
    let cases = [
        ("routing table outside NetFusion's range", tamper("\"table\":4200", "\"table\":254")),
        ("rule priority below NetFusion's range", tamper("\"prio\":11000", "\"prio\":0")),
        ("device name with option injection", tamper("\"dev\":\"wlan0\"", "\"dev\":\"--help\"")),
        ("device name with shell metacharacters", tamper("\"dev\":\"wlan0\"", "\"dev\":\"wlan0;reboot\"")),
        ("metric that would beat NetworkManager's own", tamper("\"metric\":50", "\"metric\":1")),
    ];
    for (what, bad) in cases {
        match serde_json::from_str::<Plan>(&bad) {
            Err(_) => {} // refusing at parse time is fine too
            Ok(p) => assert!(p.validate().is_err(), "{what} was accepted: {bad}"),
        }
    }
}

#[test]
fn unsafe_names_never_reach_a_plan() {
    for bad in ["wlan0; rm -rf /", "-h", "../../etc", "a b", "", "wlan0\n"] {
        assert!(!is_valid_iface_name(bad), "{bad:?}");
    }
    for bad in ["../x", "a/b", "UPPER", "", "x;y", &"a".repeat(80)] {
        assert!(!is_valid_app_id(bad), "{bad:?}");
    }
    let mut cfg = RoutingConfig::default();
    cfg.adapters.push(AdapterPolicy { role: AdapterRole::Primary, ..AdapterPolicy::new("wlan0;reboot") });
    assert!(!cfg.validate_all().is_empty());
}

#[test]
fn wifi_passwords_are_never_printed_or_serialised() {
    let secret = SecretString::new("correct-horse-battery-staple");
    let dbg = format!("{secret:?}");
    assert!(!dbg.contains("correct-horse"), "{dbg}");
    let cmd = UiCommand::Wifi(WifiCommand::Connect { iface: "wlan0".into(), ssid: "Cafe".into(), password: Some(secret.clone()) });
    assert!(!format!("{cmd:?}").contains("battery"), "UI commands must not leak the password into logs");
    // nothing in the persisted configuration can hold a password
    let toml = toml_like(&AppConfig::default());
    assert!(!toml.to_lowercase().contains("password") && !toml.to_lowercase().contains("psk"), "{toml}");
}

fn toml_like(c: &AppConfig) -> String {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("c.toml");
    c.save_to(&p).unwrap();
    std::fs::read_to_string(p).unwrap()
}
