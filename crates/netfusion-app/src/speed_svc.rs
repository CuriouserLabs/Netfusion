//! Speed-test orchestration and history queries / exports.

use crate::shared::{now_ms, Shared};
use netfusion_core::*;
use netfusion_speedtest::{run_combined, run_test};
use netfusion_storage::write_export;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
pub struct SpeedControl {
    cancel: Mutex<Option<Arc<AtomicBool>>>,
    run_id: AtomicU64,
}

impl SpeedControl {
    pub fn cancel(&self) {
        if let Some(c) = self.cancel.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            c.store(true, Ordering::Relaxed);
        }
    }

    fn begin(&self) -> Option<(Arc<AtomicBool>, u64)> {
        let mut g = self.cancel.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_some() {
            return None;
        }
        let flag = Arc::new(AtomicBool::new(false));
        *g = Some(flag.clone());
        Some((flag, self.run_id.fetch_add(1, Ordering::Relaxed) + 1))
    }

    fn end(&self) {
        *self.cancel.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn connected_uplinks(sh: &Shared) -> Vec<String> {
    sh.snapshot.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.uplinks().filter(|a| a.info.is_up() && !a.info.ipv4.is_empty()).map(|a| a.info.name.clone()).collect()).unwrap_or_default()
}

/// Clearly labelled fake run for demo mode (never used in normal mode).
async fn simulated(sh: &Shared, adapter: String, run_id: u64, cancel: &AtomicBool) -> SpeedTestResult {
    let ev = |e| sh.emit(ServiceEvent::SpeedTest(e));
    ev(SpeedTestEvent::Started { run_id, adapter: adapter.clone() });
    let speed = DEMO_SPEEDS.iter().find(|(n, _)| *n == adapter).map(|(_, s)| *s).unwrap_or(50.0);
    for (phase, steps) in [(SpeedTestPhase::Latency, 3), (SpeedTestPhase::Download, 12), (SpeedTestPhase::Upload, 8)] {
        for i in 0..steps {
            if cancel.load(Ordering::Relaxed) {
                ev(SpeedTestEvent::Cancelled { run_id });
                return SpeedTestResult { unix_ms: now_ms(), adapter, server: "simulated".into(), error: Some("cancelled".into()), ..Default::default() };
            }
            let frac = (i + 1) as f64 / steps as f64;
            let mbps = if phase == SpeedTestPhase::Latency { 0.0 } else { speed * frac.sqrt() * if phase == SpeedTestPhase::Upload { 0.4 } else { 1.0 } };
            ev(SpeedTestEvent::Progress { run_id, adapter: adapter.clone(), phase: phase.clone(), mbps_now: mbps, fraction: frac });
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    SpeedTestResult {
        unix_ms: now_ms(),
        adapter,
        server: "SIMULATED (demo mode)".into(),
        download_mbps: Some(speed),
        upload_mbps: Some(speed * 0.4),
        latency_ms: Some(24.0),
        jitter_ms: Some(2.5),
        loss_pct: Some(0.0),
        duration_secs: 5.0,
        error: None,
    }
}

const DEMO_SPEEDS: [(&str, f64); 3] = [("wlan0", 94.0), ("wlan1", 41.0), ("wlan2", 18.0)];

pub async fn start(sh: Arc<Shared>, ctl: Arc<SpeedControl>, target: SpeedTestTarget) {
    let Some((cancel, run_id)) = ctl.begin() else {
        sh.notice(NoticeLevel::Info, "A speed test is already running");
        return;
    };
    let adapters = match &target {
        SpeedTestTarget::Adapter(a) => vec![a.clone()],
        _ => connected_uplinks(&sh),
    };
    if adapters.is_empty() {
        ctl.end();
        sh.notice(NoticeLevel::Warning, "No connected adapter to test");
        return;
    }
    let cfg = sh.cfg().speedtest;
    sh.log(LogLevel::Info, "speedtest", format!("starting test on {}", adapters.join(", ")));
    let events: Arc<dyn Fn(SpeedTestEvent) + Send + Sync> = {
        let sh = sh.clone();
        Arc::new(move |e| sh.emit(ServiceEvent::SpeedTest(e)))
    };
    let mut results = Vec::new();
    match target {
        SpeedTestTarget::Combined => {
            if sh.demo {
                let mut hs = Vec::new();
                for a in adapters.clone() {
                    let (s, c) = (sh.clone(), cancel.clone());
                    hs.push(tokio::spawn(async move { simulated(&s, a, run_id, &c).await }));
                }
                for h in hs {
                    if let Ok(r) = h.await {
                        results.push(r);
                    }
                }
            } else {
                results = run_combined(adapters.clone(), cfg, cancel.clone(), run_id, events.clone()).await;
            }
        }
        _ => {
            for a in adapters.clone() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                results.push(if sh.demo { simulated(&sh, a, run_id, &cancel).await } else { run_test(a, cfg.clone(), cancel.clone(), run_id, events.clone()).await });
            }
        }
    }
    let was_cancelled = cancel.load(Ordering::Relaxed);
    if !was_cancelled {
        for r in &results {
            if !sh.demo {
                let _ = sh.with_store(|s| s.save_speedtest(r));
            }
            sh.emit(ServiceEvent::SpeedTest(SpeedTestEvent::Finished { run_id, result: r.clone() }));
        }
        if matches!(target, SpeedTestTarget::Combined) {
            let d: f64 = results.iter().filter_map(|r| r.download_mbps).sum();
            let u: f64 = results.iter().filter_map(|r| r.upload_mbps).sum();
            sh.emit(ServiceEvent::SpeedTest(SpeedTestEvent::CombinedFinished { run_id, download_mbps: d, upload_mbps: u }));
        }
    } else {
        sh.emit(ServiceEvent::SpeedTest(SpeedTestEvent::Cancelled { run_id }));
    }
    ctl.end();
}

pub async fn history(sh: Arc<Shared>, q: HistoryQuery) {
    sh.flush_usage();
    let now = (now_ms() / 1000) as i64;
    let rows = sh.with_store(|s| s.query_usage(&q, now));
    match rows {
        Some(Ok(rows)) => sh.emit(ServiceEvent::History { query: q, rows }),
        Some(Err(e)) => {
            sh.log(LogLevel::Error, "storage", format!("history query failed: {e}"));
            sh.emit(ServiceEvent::History { query: q, rows: Vec::new() });
            sh.notice(NoticeLevel::Error, format!("Could not read history: {e}"));
        }
        None => {
            sh.emit(ServiceEvent::History { query: q, rows: Vec::new() });
            sh.notice(NoticeLevel::Warning, "History database is not available");
        }
    }
}

pub async fn export(sh: Arc<Shared>, q: HistoryQuery, format: ExportFormat, path: std::path::PathBuf) {
    sh.flush_usage();
    let now = (now_ms() / 1000) as i64;
    let result = match sh.with_store(|s| s.query_usage(&q, now)) {
        Some(Ok(rows)) => write_export(&rows, format, &path).map_err(|e| e.to_string()),
        Some(Err(e)) => Err(e.to_string()),
        None => Err("history database is not available".into()),
    };
    sh.emit(ServiceEvent::ExportDone { path, result });
}
