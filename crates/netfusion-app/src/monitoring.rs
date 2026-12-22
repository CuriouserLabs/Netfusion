//! Periodic loops: traffic statistics, per-application usage, connection health.

use crate::notify::Notifier;
use crate::shared::{now_ms, Shared};
use netfusion_core::*;
use netfusion_monitor::demo::DemoProcessSource;
use netfusion_monitor::ProcessMonitor;
use netfusion_network::demo::DemoNetworkProvider;
use netfusion_network::{health::probe_any, HealthTracker, LinuxNetworkProvider, NetworkProvider, StatsEngine, TcpProbe};
use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

/// Sent to the routing task when the set of healthy links may have changed.
#[derive(Debug, Clone, Copy)]
pub struct HealthChanged;

pub async fn stats_loop(sh: Arc<Shared>) {
    let mut provider: Box<dyn NetworkProvider> = if sh.demo { Box::new(DemoNetworkProvider::new()) } else { Box::new(LinuxNetworkProvider::new()) };
    let start = Instant::now();
    let mut engine = StatsEngine::new(start);
    let mut last_error_logged = false;
    while !sh.shutting_down() {
        let tick_start = Instant::now();
        let health = sh.health.lock().unwrap_or_else(|e| e.into_inner()).clone();
        for (k, v) in health {
            engine.set_health(&k, v);
        }
        let routers = sh.router_names.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if sh.demo {
            for (name, router, _, _) in DemoNetworkProvider::ADAPTERS {
                engine.set_router_name(name, Some(router.to_string()));
            }
        } else if let Some(s) = sh.snapshot.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            for a in &s.adapters {
                engine.set_router_name(&a.info.name, routers.get(&a.info.name).cloned());
            }
        }
        match engine.tick(provider.as_mut(), tick_start, now_ms()) {
            Ok(snap) => {
                last_error_logged = false;
                sh.acc.lock().unwrap_or_else(|e| e.into_inner()).observe_snapshot(&snap);
                *sh.snapshot.lock().unwrap_or_else(|e| e.into_inner()) = Some(snap.clone());
                sh.emit(ServiceEvent::Snapshot(snap));
            }
            Err(e) => {
                if !last_error_logged {
                    sh.log(LogLevel::Error, "network", format!("could not read network statistics: {e}"));
                    last_error_logged = true;
                }
            }
        }
        let every = Duration::from_millis(sh.cfg().monitor.stats_interval_ms.clamp(250, 10_000));
        tokio::time::sleep(every.saturating_sub(tick_start.elapsed())).await;
    }
}

enum ProcSource {
    Real(ProcessMonitor),
    Demo(DemoProcessSource),
}

pub async fn process_loop(sh: Arc<Shared>) {
    let source = Arc::new(Mutex::new(if sh.demo { ProcSource::Demo(DemoProcessSource::new()) } else { ProcSource::Real(ProcessMonitor::system()) }));
    let mut was_enabled = true;
    while !sh.shutting_down() {
        let cfg = sh.cfg().monitor;
        if cfg.process_monitor_enabled {
            was_enabled = true;
            let local: HashMap<IpAddr, String> = sh
                .snapshot
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .map(|s| s.adapters.iter().flat_map(|a| a.info.ipv4.iter().filter_map(|ip| ip.parse::<IpAddr>().ok()).map(|ip| (ip, a.info.name.clone()))).collect())
                .unwrap_or_default();
            let src = source.clone();
            // sock_diag + /proc scans are blocking syscalls
            let res = tokio::task::spawn_blocking(move || {
                let mut g = src.lock().unwrap_or_else(|e| e.into_inner());
                match &mut *g {
                    ProcSource::Real(m) => m.tick(Instant::now(), &local),
                    ProcSource::Demo(d) => d.tick(),
                }
            })
            .await;
            if let Ok((apps, status)) = res {
                sh.acc.lock().unwrap_or_else(|e| e.into_inner()).observe_apps(&apps);
                sh.emit(ServiceEvent::Processes { apps, status });
            }
        } else if was_enabled {
            was_enabled = false;
            sh.emit(ServiceEvent::Processes {
                apps: Vec::new(),
                status: ProcessMonitorStatus { available: false, note: Some("Per-application monitor is turned off in Settings.".into()), ..Default::default() },
            });
        }
        tokio::time::sleep(Duration::from_millis(cfg.process_interval_ms.clamp(500, 30_000))).await;
    }
}

/// Probes every connected adapter, tracks state transitions and raises events.
pub async fn health_loop(sh: Arc<Shared>, routing_tx: UnboundedSender<HealthChanged>) {
    let notifier = Notifier::connect().await;
    let mut trackers: BTreeMap<String, HealthTracker> = BTreeMap::new();
    let mut cfg_used = sh.cfg().health;
    let mut last_online: BTreeMap<String, Option<bool>> = BTreeMap::new();
    let mut n: u64 = 0;
    while !sh.shutting_down() {
        n += 1;
        let cfg = sh.cfg().health;
        if cfg != cfg_used {
            trackers.clear();
            cfg_used = cfg.clone();
        }
        let adapters: Vec<AdapterInfo> = sh.snapshot.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.uplinks().map(|a| a.info.clone()).collect()).unwrap_or_default();

        // probe all adapters concurrently
        let mut jobs = Vec::new();
        for a in adapters.iter().cloned() {
            let link_ok = a.is_up() && !a.ipv4.is_empty();
            let (targets, timeout, demo) = (cfg.targets.clone(), Duration::from_millis(cfg.timeout_ms), sh.demo);
            jobs.push(tokio::spawn(async move {
                if !link_ok {
                    return (a.name, link_ok, None);
                }
                if demo {
                    // SIMULATED latency for demo mode only
                    let base = 18.0 + (a.name.bytes().last().unwrap_or(0) % 5) as f64 * 14.0;
                    return (a.name, link_ok, Some(base + ((n * 7) % 11) as f64));
                }
                let name = a.name.clone();
                let ms = tokio::task::spawn_blocking(move || probe_any(&TcpProbe, &name, &targets, timeout)).await.ok().flatten();
                (a.name, link_ok, ms)
            }));
        }
        let mut changed = false;
        for j in jobs {
            let Ok((name, link_ok, ms)) = j.await else { continue };
            let tr = trackers.entry(name.clone()).or_insert_with(|| HealthTracker::new(&cfg));
            for kind in tr.record(link_ok, ms, now_ms()) {
                let ev = HealthEvent { unix_ms: now_ms(), adapter: name.clone(), kind };
                sh.log(if matches!(ev.kind, HealthEventKind::Recovered { .. }) { LogLevel::Info } else { LogLevel::Warn }, "health", format!("{}: {}", ev.title(), ev.body()));
                let _ = sh.with_store(|s| s.log_health_event(&ev));
                if cfg.notifications && !sh.demo {
                    notifier.send(&ev.title(), &ev.body()).await;
                }
                sh.emit(ServiceEvent::Health(ev));
            }
            let snap = tr.snapshot();
            if last_online.insert(name.clone(), snap.online) != Some(snap.online) {
                changed = true;
            }
            sh.health.lock().unwrap_or_else(|e| e.into_inner()).insert(name, snap);
        }
        // forget adapters that disappeared
        let present: Vec<&String> = adapters.iter().map(|a| &a.name).collect();
        trackers.retain(|k, _| present.contains(&k));
        let had = last_online.len();
        last_online.retain(|k, _| present.contains(&k));
        if last_online.len() != had {
            changed = true;
        }
        sh.health.lock().unwrap_or_else(|e| e.into_inner()).retain(|k, _| present.contains(&k));
        if changed {
            let _ = routing_tx.send(HealthChanged);
        }
        tokio::time::sleep(Duration::from_secs(cfg.interval_secs.clamp(2, 300))).await;
    }
}
