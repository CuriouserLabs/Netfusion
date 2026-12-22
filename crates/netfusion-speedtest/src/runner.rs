use crate::latency::measure_latency;
use crate::transfer::{build_client, measure, TransferKind};
use netfusion_core::{is_valid_iface_name, SpeedTestConfig, SpeedTestEvent, SpeedTestPhase, SpeedTestResult};
use netfusion_network::{ProbeBackend, TcpProbe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub type CancelFlag = Arc<AtomicBool>;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// `https://speed.example/__down?bytes=1` → `speed.example`
fn server_label(url: &str) -> String {
    url.split("://").nth(1).unwrap_or(url).split(['/', '?']).next().unwrap_or(url).to_string()
}

fn down_url(cfg: &SpeedTestConfig) -> String {
    cfg.download_url.replace("{bytes}", "16777216")
}

/// Run a full test (latency → download → upload) through `adapter`.
///
/// The returned result is always populated with what was measured; failed phases are `None` and
/// described in `error`. `events` receives progress (called from async context — keep it cheap).
pub async fn run_test(adapter: String, cfg: SpeedTestConfig, cancel: CancelFlag, run_id: u64, events: Arc<dyn Fn(SpeedTestEvent) + Send + Sync>) -> SpeedTestResult {
    run_test_with_probe(adapter, cfg, cancel, run_id, events, Arc::new(TcpProbe)).await
}

pub(crate) async fn run_test_with_probe(
    adapter: String,
    cfg: SpeedTestConfig,
    cancel: CancelFlag,
    run_id: u64,
    events: Arc<dyn Fn(SpeedTestEvent) + Send + Sync>,
    probe: Arc<dyn ProbeBackend>,
) -> SpeedTestResult {
    let t0 = Instant::now();
    let mut res = SpeedTestResult { unix_ms: now_ms(), adapter: adapter.clone(), server: server_label(&cfg.download_url), ..Default::default() };
    let finish = |mut r: SpeedTestResult, t0: Instant| {
        r.duration_secs = t0.elapsed().as_secs_f64();
        r
    };
    events(SpeedTestEvent::Started { run_id, adapter: adapter.clone() });

    if !is_valid_iface_name(&adapter) || !std::path::Path::new("/sys/class/net").join(&adapter).exists() {
        res.error = Some(format!("adapter '{adapter}' is not present (was it unplugged?)"));
        return finish(res, t0);
    }

    // 1. latency / jitter / loss
    events(SpeedTestEvent::Progress { run_id, adapter: adapter.clone(), phase: SpeedTestPhase::Latency, mbps_now: 0.0, fraction: 0.0 });
    let (a, target, n, c2, p2) = (adapter.clone(), cfg.latency_target.clone(), cfg.latency_samples.max(1), cancel.clone(), probe.clone());
    let lat = tokio::task::spawn_blocking(move || measure_latency(p2.as_ref(), &a, &target, n, Duration::from_secs(2), Duration::from_millis(100), &|| c2.load(Ordering::Relaxed))).await;
    match lat {
        Ok(Ok(s)) => {
            res.latency_ms = s.latency_ms;
            res.jitter_ms = s.jitter_ms;
            res.loss_pct = Some(s.loss_pct);
            if s.latency_ms.is_none() && !cancel.load(Ordering::Relaxed) {
                // Nothing answers through this adapter: skip the transfers instead of waiting for timeouts.
                res.error = Some(format!("no reply from {} through {adapter}: the connection may be offline", cfg.latency_target));
                return finish(res, t0);
            }
        }
        Ok(Err(e)) => {
            // cannot bind to the adapter → nothing else would be bound either; stop here
            res.error = Some(e);
            return finish(res, t0);
        }
        Err(e) => res.error = Some(format!("latency task failed: {e}")),
    }
    if cancel.load(Ordering::Relaxed) {
        events(SpeedTestEvent::Cancelled { run_id });
        return finish(res, t0);
    }

    let client = match build_client(&adapter) {
        Ok(c) => c,
        Err(e) => {
            res.error = Some(e);
            return finish(res, t0);
        }
    };
    let dur = Duration::from_secs(cfg.duration_secs.clamp(2, 60));

    // 2. download
    let ev = events.clone();
    let a = adapter.clone();
    let m = measure(TransferKind::Download, client.clone(), down_url(&cfg), cfg.parallel_streams, dur, cancel.clone(), move |mb, fr| {
        ev(SpeedTestEvent::Progress { run_id, adapter: a.clone(), phase: SpeedTestPhase::Download, mbps_now: mb, fraction: fr * 0.5 })
    })
    .await;
    if let Some(e) = &m.error {
        res.error = Some(format!("download failed: {e}"));
    } else if m.bytes > 0 {
        res.download_mbps = Some(m.mbps);
    }
    if cancel.load(Ordering::Relaxed) {
        events(SpeedTestEvent::Cancelled { run_id });
        return finish(res, t0);
    }

    // 3. upload
    let ev = events.clone();
    let a = adapter.clone();
    let m = measure(TransferKind::Upload, client, cfg.upload_url.clone(), cfg.parallel_streams, dur, cancel.clone(), move |mb, fr| {
        ev(SpeedTestEvent::Progress { run_id, adapter: a.clone(), phase: SpeedTestPhase::Upload, mbps_now: mb, fraction: 0.5 + fr * 0.5 })
    })
    .await;
    if let Some(e) = &m.error {
        let msg = format!("upload failed: {e}");
        res.error = Some(match res.error.take() {
            Some(prev) => format!("{prev}; {msg}"),
            None => msg,
        });
    } else if m.bytes > 0 {
        res.upload_mbps = Some(m.mbps);
    }
    if cancel.load(Ordering::Relaxed) {
        events(SpeedTestEvent::Cancelled { run_id });
    } else {
        events(SpeedTestEvent::Progress { run_id, adapter: adapter.clone(), phase: SpeedTestPhase::Done, mbps_now: 0.0, fraction: 1.0 });
    }
    finish(res, t0)
}

/// Test several adapters **at the same time** and sum the results. Each test is still bound to its own
/// adapter. This can use all of your bandwidth on every link for the duration of the test.
pub async fn run_combined(adapters: Vec<String>, cfg: SpeedTestConfig, cancel: CancelFlag, run_id: u64, events: Arc<dyn Fn(SpeedTestEvent) + Send + Sync>) -> Vec<SpeedTestResult> {
    let mut handles = Vec::new();
    for a in adapters {
        handles.push(tokio::spawn(run_test(a, cfg.clone(), cancel.clone(), run_id, events.clone())));
    }
    let mut out = Vec::new();
    for h in handles {
        if let Ok(r) = h.await {
            out.push(r);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use netfusion_network::ProbeError;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Minimal local HTTP server: GET /down → 16 MiB zero body; POST /up → read Content-Length bytes, answer 200.
    async fn spawn_server() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else { return };
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    let header_end = loop {
                        let n = match s.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break p + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..header_end]).to_lowercase();
                    if head.starts_with("get") {
                        let body = vec![0u8; 16 * 1024 * 1024];
                        let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len()).as_bytes()).await;
                        let _ = s.write_all(&body).await;
                    } else {
                        let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
                        let mut got = buf.len() - header_end;
                        while got < len {
                            match s.read(&mut tmp).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => got += n,
                            }
                        }
                        let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok").await;
                    }
                });
            }
        });
        port
    }

    struct FixedProbe(Mutex<Vec<Result<Duration, ProbeError>>>);
    impl ProbeBackend for FixedProbe {
        fn probe(&self, _i: &str, _t: &str, _to: Duration) -> Result<Duration, ProbeError> {
            let mut g = self.0.lock().unwrap();
            if g.is_empty() {
                Ok(Duration::from_millis(5))
            } else {
                g.remove(0)
            }
        }
    }

    fn cfg(port: u16) -> SpeedTestConfig {
        SpeedTestConfig {
            download_url: format!("http://127.0.0.1:{port}/down?bytes={{bytes}}"),
            upload_url: format!("http://127.0.0.1:{port}/up"),
            latency_target: format!("127.0.0.1:{port}"),
            duration_secs: 2,
            parallel_streams: 2,
            latency_samples: 4,
        }
    }

    #[allow(clippy::type_complexity)]
    fn sink() -> (Arc<dyn Fn(SpeedTestEvent) + Send + Sync>, Arc<Mutex<Vec<SpeedTestEvent>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let l2 = log.clone();
        (Arc::new(move |e| l2.lock().unwrap().push(e)), log)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn full_test_over_loopback_measures_real_traffic() {
        let port = spawn_server().await;
        let (ev, log) = sink();
        let r = run_test("lo".into(), cfg(port), Arc::new(AtomicBool::new(false)), 7, ev).await;
        if let Some(e) = &r.error {
            if e.contains("cannot use adapter") || e.contains("cannot create an HTTP client") {
                eprintln!("SO_BINDTODEVICE not permitted here; skipping: {e}");
                return;
            }
        }
        assert_eq!(r.error, None, "{r:?}");
        assert_eq!(r.adapter, "lo");
        assert!(r.download_mbps.unwrap() > 10.0, "loopback download should be fast: {r:?}");
        assert!(r.upload_mbps.unwrap() > 10.0, "loopback upload should be fast: {r:?}");
        assert!(r.latency_ms.unwrap() < 100.0);
        assert_eq!(r.loss_pct, Some(0.0));
        assert!(r.duration_secs >= 3.5, "two 2 s phases: {}", r.duration_secs);
        assert_eq!(r.server, "127.0.0.1:".to_string() + &port.to_string());
        let events = log.lock().unwrap();
        assert!(matches!(events.first(), Some(SpeedTestEvent::Started { run_id: 7, .. })));
        assert!(events.iter().any(|e| matches!(e, SpeedTestEvent::Progress { phase: SpeedTestPhase::Download, mbps_now, .. } if *mbps_now > 0.0)));
        assert!(events.iter().any(|e| matches!(e, SpeedTestEvent::Progress { phase: SpeedTestPhase::Upload, .. })));
    }

    #[tokio::test]
    async fn missing_adapter_fails_instead_of_using_the_default_route() {
        let port = spawn_server().await; // reachable via the default route — must NOT be used
        let (ev, _) = sink();
        let r = run_test("nf-nonexistent0".into(), cfg(port), Arc::new(AtomicBool::new(false)), 1, ev).await;
        assert!(r.error.as_ref().unwrap().contains("not present"));
        assert_eq!((r.download_mbps, r.upload_mbps, r.latency_ms), (None, None, None), "no invented numbers");
    }

    #[tokio::test]
    async fn invalid_adapter_names_are_rejected() {
        let (ev, _) = sink();
        let r = run_test("../../etc".into(), SpeedTestConfig::default(), Arc::new(AtomicBool::new(false)), 1, ev).await;
        assert!(r.error.is_some());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn unreachable_server_yields_errors_not_numbers() {
        // port 1 on loopback: connection refused
        let c = SpeedTestConfig { duration_secs: 2, ..cfg(1) };
        let (ev, _) = sink();
        let probe = Arc::new(FixedProbe(Mutex::new(vec![]))); // latency "succeeds"
        let r = run_test_with_probe("lo".into(), c, Arc::new(AtomicBool::new(false)), 1, ev, probe).await;
        assert_eq!(r.download_mbps, None);
        assert_eq!(r.upload_mbps, None);
        let e = r.error.unwrap();
        assert!(e.contains("download failed") && e.contains("upload failed"), "{e}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn offline_connection_reports_loss_and_no_latency() {
        let (ev, _) = sink();
        let probe = Arc::new(FixedProbe(Mutex::new((0..10).map(|_| Err(ProbeError::Connect("timeout".into()))).collect())));
        let r = run_test_with_probe("lo".into(), cfg(1), Arc::new(AtomicBool::new(false)), 1, ev, probe).await;
        assert_eq!(r.latency_ms, None);
        assert_eq!(r.loss_pct, Some(100.0));
        assert!(r.error.unwrap().contains("offline"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cancellation_stops_quickly() {
        let port = spawn_server().await;
        let (ev, log) = sink();
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(900)).await;
            c2.store(true, Ordering::Relaxed);
        });
        let t0 = Instant::now();
        let c = SpeedTestConfig { duration_secs: 30, ..cfg(port) };
        let probe = Arc::new(FixedProbe(Mutex::new(vec![])));
        let _ = run_test_with_probe("lo".into(), c, cancel, 3, ev, probe).await;
        assert!(t0.elapsed() < Duration::from_secs(5), "cancel must not wait for the 30 s test: {:?}", t0.elapsed());
        assert!(log.lock().unwrap().iter().any(|e| matches!(e, SpeedTestEvent::Cancelled { run_id: 3 })));
    }

    #[test]
    fn labels() {
        assert_eq!(server_label("https://speed.cloudflare.com/__down?bytes=1"), "speed.cloudflare.com");
        assert_eq!(server_label("http://127.0.0.1:8080/x"), "127.0.0.1:8080");
    }
}
