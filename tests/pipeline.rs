//! Cross-crate behaviour: counters → statistics → storage → export, health → routing, Wi-Fi → UI state.

use netfusion_core::*;
use netfusion_network::{HealthTracker, MockNetworkProvider, StatsEngine};
use netfusion_routing::{build_plan, PlanInput, UplinkState};
use netfusion_storage::{rows_to_csv, Store, UsageAccumulator};
use netfusion_ui::model::Model;
use netfusion_wifi::{MockWifiProvider, WifiProvider};
use std::time::{Duration, Instant};

fn wifi_info(name: &str) -> AdapterInfo {
    AdapterInfo { name: name.into(), kind: AdapterKind::Wifi, link_state: LinkState::Up, ipv4: vec!["192.168.1.20".into()], gateway: Some("192.168.1.1".into()), ..Default::default() }
}

#[test]
fn counters_flow_through_statistics_into_history_and_csv() {
    let mut provider = MockNetworkProvider { adapters: vec![wifi_info("wlan0"), wifi_info("wlan1")], ..Default::default() };
    let mut engine = StatsEngine::new(Instant::now());
    let mut acc = UsageAccumulator::new();
    let t0 = Instant::now();
    let mut last = None;
    // 10 seconds, wlan0 +1 MB/s down, wlan1 +250 kB/s down; an unplug/replug (counter reset) in the middle of wlan1
    for i in 0..=10u64 {
        provider.counters.insert("wlan0".into(), InterfaceCounters { rx_bytes: 5_000_000 + i * 1_000_000, tx_bytes: i * 10_000, ..Default::default() });
        let wlan1_rx = if i < 5 { 100 + i * 250_000 } else { (i - 5) * 250_000 }; // reset at i == 5
        provider.counters.insert("wlan1".into(), InterfaceCounters { rx_bytes: wlan1_rx, ..Default::default() });
        let snap = engine.tick(&mut provider, t0 + Duration::from_secs(i), 1_700_000_000_000 + i * 1000).unwrap();
        acc.observe_snapshot(&snap);
        last = Some(snap);
    }
    let last = last.unwrap();
    let w0 = last.adapters.iter().find(|a| a.info.name == "wlan0").unwrap();
    assert!((w0.throughput.rx_bytes_per_sec - 1_000_000.0).abs() < 1.0, "{}", w0.throughput.rx_bytes_per_sec);
    assert!((last.total_rx_rate() - 1_250_000.0).abs() < 10.0);

    let mut store = Store::open_in_memory().unwrap();
    acc.flush(&mut store, 1_700_000_010).unwrap();
    let rows = store.query_usage(&HistoryQuery { granularity: Granularity::Daily, dimension: HistoryDimension::Adapter, days: 3650 }, 1_700_000_100).unwrap();
    let rx_of = |k: &str| rows.iter().filter(|r| r.key == k).map(|r| r.rx_bytes).sum::<u64>();
    assert_eq!(rx_of("wlan0"), 10_000_000, "10 s × 1 MB/s, first sample is only a baseline");
    // the counter reset must not produce a 2^64 spike: 4 deltas before + the post-reset sample + 5 after
    assert!(rx_of("wlan1") < 3_000_000, "reset handled, got {}", rx_of("wlan1"));
    let csv = rows_to_csv(&rows);
    assert!(csv.starts_with("period,"), "{csv}");
    assert!(csv.contains("wlan0"));
}

#[test]
fn unhealthy_link_is_dropped_from_the_routing_plan_and_returns_on_recovery() {
    let cfg_h = HealthConfig::default();
    let mut tracker = HealthTracker::new(&cfg_h);
    // healthy start
    tracker.record(true, Some(20.0), 1_000);
    assert_eq!(tracker.snapshot().online, Some(true));
    // the internet dies behind the router while the link stays up
    let mut events = Vec::new();
    for i in 0..cfg_h.failures_before_down {
        events.extend(tracker.record(true, None, 2_000 + i as u64 * 1000));
    }
    assert_eq!(tracker.snapshot().online, Some(false));
    assert!(events.iter().any(|e| matches!(e, HealthEventKind::InternetUnavailable)), "{events:?}");

    let mut cfg = RoutingConfig { mode: ConnectionMode::Failover, ..Default::default() };
    cfg.adapters.push(AdapterPolicy { role: AdapterRole::Primary, priority: 1, ..AdapterPolicy::new("wlan0") });
    cfg.adapters.push(AdapterPolicy { role: AdapterRole::Secondary, priority: 2, ..AdapterPolicy::new("wlan1") });
    let up = |n: &str, i: u8, healthy: bool| UplinkState { name: n.into(), ipv4: format!("192.168.{i}.20").parse().unwrap(), gateway: format!("192.168.{i}.1").parse().unwrap(), healthy };
    let plan = |h0: bool| build_plan(PlanInput { cfg: &cfg, uplinks: &[up("wlan0", 0, h0), up("wlan1", 1, true)], uid: 1000, active_scopes: &[] }).unwrap();
    let normal = plan(true);
    let degraded = plan(tracker.snapshot().online != Some(false));
    assert_ne!(normal, degraded, "failing primary must change the plan");
    let main_default = |p: &netfusion_routing::Plan| p.preview().into_iter().find(|l| l.contains("default") && l.contains("table main") || l.contains("metric 50")).unwrap_or_default();
    assert!(!main_default(&degraded).contains("wlan0"), "primary must not carry the default route: {}", main_default(&degraded));
    // recovery
    let ev = tracker.record(true, Some(25.0), 30_000);
    assert!(ev.iter().any(|e| matches!(e, HealthEventKind::Recovered { .. })));
    assert_eq!(plan(tracker.snapshot().online != Some(false)), normal, "recovered link returns to the original plan");
}

#[tokio::test]
async fn wifi_provider_results_drive_ui_state_and_wrong_passwords_are_reported() {
    let wifi = MockWifiProvider::demo();
    let mut model = Model::new(AppConfig::default());
    model.apply_event(ServiceEvent::WifiAvailability { available: true, reason: None });
    model.apply_event(ServiceEvent::WifiDevices(wifi.devices().await.unwrap()));
    assert_eq!(model.wifi_devices.len(), 3);
    assert_eq!(model.wifi_selected.as_deref(), Some("wlan0"));
    let scan = wifi.scan("wlan0").await;
    model.apply_event(ServiceEvent::WifiScan { iface: "wlan0".into(), result: scan.map_err(|e| e.to_string()) });
    let list = model.wifi_scans["wlan0"].as_ref().unwrap();
    assert!(list.windows(2).all(|w| w[0].signal_pct >= w[1].signal_pct), "strongest network first");
    let saved_before = wifi.saved_connections().await.unwrap();
    let secured = list.iter().find(|a| a.security.needs_password() && a.saved_uuid.is_none() && !saved_before.iter().any(|s| s.ssid == a.ssid)).expect("an unsaved secured demo network").clone();
    // a wrong password must surface as an error toast and never be remembered
    let r = wifi.connect("wlan0", &secured.ssid, Some(&SecretString::new("definitely-wrong"))).await;
    let msg = r.expect_err("wrong password must fail").to_string();
    model.apply_event(ServiceEvent::WifiOpResult { description: format!("Connect to {}", secured.ssid), result: Err(msg.clone()) });
    assert_eq!(model.toasts.last().unwrap().notice.level, NoticeLevel::Error);
    assert!(model.toasts.last().unwrap().notice.text.contains("password"), "{msg}");
    assert!(!model.toasts.last().unwrap().notice.text.contains("definitely-wrong"));
    assert_eq!(wifi.saved_connections().await.unwrap(), saved_before, "failed attempts leave no saved profile behind");
    // the right password works and is then remembered by NetworkManager (not by NetFusion)
    wifi.connect("wlan0", &secured.ssid, Some(&SecretString::new("demo-password"))).await.unwrap();
    assert!(wifi.saved_connections().await.unwrap().iter().any(|s| s.ssid == secured.ssid));
}

#[test]
fn routing_modes_are_honest_about_what_they_do() {
    for mode in ConnectionMode::ALL {
        let d = mode.description().to_lowercase();
        if mode.is_aggregate_only() {
            assert!(d.contains("single"), "{mode:?} must say a single download is not sped up: {d}");
        }
    }
    assert!(ConnectionMode::Bonded.requires_remote_server());
    let mut cfg = RoutingConfig { mode: ConnectionMode::Bonded, ..Default::default() };
    cfg.adapters.push(AdapterPolicy { role: AdapterRole::Primary, ..AdapterPolicy::new("wlan0") });
    let up = [UplinkState { name: "wlan0".into(), ipv4: "192.168.1.2".parse().unwrap(), gateway: "192.168.1.1".parse().unwrap(), healthy: true }];
    let err = build_plan(PlanInput { cfg: &cfg, uplinks: &up, uid: 1000, active_scopes: &[] }).unwrap_err().to_string();
    assert!(err.contains("aggregation server"), "{err}");
}
