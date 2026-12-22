//! Parallel HTTP download/upload bound to one network interface.

use bytes::Bytes;
use futures_util::StreamExt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferKind {
    Download,
    Upload,
}

/// Megabits per second from a byte count and a duration. `0` for an empty interval.
pub fn mbps(bytes: u64, secs: f64) -> f64 {
    if secs <= 0.0 {
        0.0
    } else {
        bytes as f64 * 8.0 / 1_000_000.0 / secs
    }
}

const CHUNK: usize = 64 * 1024;
static ZEROS: [u8; CHUNK] = [0u8; CHUNK];
/// Bytes requested/sent per HTTP request; streams loop until the test deadline.
const PER_REQUEST: u64 = 16 * 1024 * 1024;

pub(crate) fn build_client(iface: &str) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .interface(iface)
        .connect_timeout(Duration::from_secs(5))
        .pool_max_idle_per_host(0)
        .no_proxy() // a system proxy would hide which adapter the traffic really uses
        .build()
        .map_err(|e| format!("cannot create an HTTP client bound to {iface}: {e}"))
}

pub(crate) struct Measurement {
    pub mbps: f64,
    pub bytes: u64,
    /// First error seen by any stream *if no data at all was transferred*.
    pub error: Option<String>,
}

/// Run `streams` parallel transfers for `duration`, reporting `(mbps_now, fraction)` every ~250 ms.
///
/// The first 15 % of the window (at least 0.5 s for tests ≥ 4 s) is treated as TCP slow-start warm-up
/// and excluded from the rate, so the result is the sustained rate.
pub(crate) async fn measure(kind: TransferKind, client: reqwest::Client, url: String, streams: usize, duration: Duration, cancel: Arc<AtomicBool>, mut progress: impl FnMut(f64, f64)) -> Measurement {
    let counter = Arc::new(AtomicU64::new(0));
    let first_error: Arc<std::sync::Mutex<Option<String>>> = Arc::new(std::sync::Mutex::new(None));
    let stop = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    let deadline = start + duration;

    let mut tasks = Vec::new();
    for _ in 0..streams.max(1) {
        let (client, url, counter, stop, cancel, first_error) = (client.clone(), url.clone(), counter.clone(), stop.clone(), cancel.clone(), first_error.clone());
        tasks.push(tokio::spawn(async move {
            while !stop.load(Ordering::Relaxed) && !cancel.load(Ordering::Relaxed) && Instant::now() < deadline {
                let res = match kind {
                    TransferKind::Download => match client.get(&url).send().await {
                        Ok(resp) if resp.status().is_success() => {
                            let mut body = resp.bytes_stream();
                            let mut err = None;
                            while let Some(chunk) = body.next().await {
                                match chunk {
                                    Ok(c) => {
                                        counter.fetch_add(c.len() as u64, Ordering::Relaxed);
                                        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
                                            break;
                                        }
                                    }
                                    Err(e) => {
                                        err = Some(e.to_string());
                                        break;
                                    }
                                }
                            }
                            err.map_or(Ok(()), Err)
                        }
                        Ok(resp) => Err(format!("server answered HTTP {}", resp.status())),
                        Err(e) => Err(describe(&e)),
                    },
                    TransferKind::Upload => {
                        let (counter2, stop2, cancel2) = (counter.clone(), stop.clone(), cancel.clone());
                        let sent = Arc::new(AtomicU64::new(0));
                        let stream = futures_util::stream::unfold(sent, move |sent| {
                            let (counter, stop, cancel) = (counter2.clone(), stop2.clone(), cancel2.clone());
                            async move {
                                let so_far = sent.load(Ordering::Relaxed);
                                if so_far >= PER_REQUEST || stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
                                    return None;
                                }
                                sent.fetch_add(CHUNK as u64, Ordering::Relaxed);
                                counter.fetch_add(CHUNK as u64, Ordering::Relaxed);
                                Some((Ok::<Bytes, std::io::Error>(Bytes::from_static(&ZEROS)), sent))
                            }
                        });
                        let req = client
                            .post(&url)
                            .header(reqwest::header::CONTENT_LENGTH, PER_REQUEST)
                            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                            .body(reqwest::Body::wrap_stream(stream));
                        match req.send().await {
                            Ok(r) if r.status().is_success() => Ok(()),
                            Ok(r) => Err(format!("server answered HTTP {}", r.status())),
                            Err(e) => Err(describe(&e)),
                        }
                    }
                };
                if let Err(msg) = res {
                    // errors after the deadline/cancel are just the connection being torn down
                    if !stop.load(Ordering::Relaxed) && !cancel.load(Ordering::Relaxed) && Instant::now() < deadline {
                        let mut g = first_error.lock().unwrap();
                        g.get_or_insert(msg);
                    }
                    break;
                }
            }
        }));
    }

    // sampler
    let warm = if duration >= Duration::from_secs(4) { (duration.mul_f64(0.15)).max(Duration::from_millis(500)) } else { Duration::ZERO };
    let mut base: Option<(u64, Instant)> = if warm.is_zero() { Some((0, start)) } else { None };
    let mut last = (0u64, start);
    loop {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let now = Instant::now();
        let total = counter.load(Ordering::Relaxed);
        if base.is_none() && now.duration_since(start) >= warm {
            base = Some((total, now));
        }
        let inst = mbps(total - last.0, now.duration_since(last.1).as_secs_f64());
        last = (total, now);
        let frac = (now.duration_since(start).as_secs_f64() / duration.as_secs_f64()).min(1.0);
        progress(inst, frac);
        let all_done = tasks.iter().all(|t| t.is_finished());
        if now >= deadline || cancel.load(Ordering::Relaxed) || all_done {
            break;
        }
    }
    stop.store(true, Ordering::Relaxed);
    let end = Instant::now();
    let total = counter.load(Ordering::Relaxed);
    for t in &tasks {
        t.abort();
    }
    let (b0, t0) = base.unwrap_or((0, start));
    let secs = end.duration_since(t0).as_secs_f64();
    let bytes = total.saturating_sub(b0);
    let error = if total == 0 { first_error.lock().unwrap().clone().or_else(|| (!cancel.load(Ordering::Relaxed)).then(|| "no data was transferred".to_string())) } else { None };
    Measurement { mbps: mbps(bytes, secs), bytes, error }
}

fn describe(e: &reqwest::Error) -> String {
    let mut s = e.to_string();
    let mut src = std::error::Error::source(e);
    while let Some(inner) = src {
        s.push_str(": ");
        s.push_str(&inner.to_string());
        src = inner.source();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mbps_math() {
        assert_eq!(mbps(12_500_000, 1.0), 100.0);
        assert_eq!(mbps(1_000_000, 0.0), 0.0);
        assert_eq!(mbps(0, 5.0), 0.0);
    }
}
