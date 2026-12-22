use netfusion_network::{ProbeBackend, ProbeError};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct LatencyStats {
    pub latency_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub loss_pct: f64,
    pub samples: usize,
}

/// Latency = median of successful samples; jitter = mean absolute difference of consecutive
/// successful samples (as in RFC 3550); loss = failed / attempted.
pub fn summarize_latency(samples: &[Option<f64>]) -> LatencyStats {
    let ok: Vec<f64> = samples.iter().filter_map(|s| *s).collect();
    let loss_pct = if samples.is_empty() { 0.0 } else { (samples.len() - ok.len()) as f64 * 100.0 / samples.len() as f64 };
    if ok.is_empty() {
        return LatencyStats { latency_ms: None, jitter_ms: None, loss_pct, samples: samples.len() };
    }
    let mut sorted = ok.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let median = if sorted.len() % 2 == 1 { sorted[sorted.len() / 2] } else { (sorted[sorted.len() / 2 - 1] + sorted[sorted.len() / 2]) / 2.0 };
    let jitter = (ok.len() >= 2).then(|| ok.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>() / (ok.len() - 1) as f64);
    LatencyStats { latency_ms: Some(median), jitter_ms: jitter, loss_pct, samples: samples.len() }
}

/// Blocking: take `count` timed handshakes through `iface`. Errors binding to the interface abort at once.
pub(crate) fn measure_latency(backend: &dyn ProbeBackend, iface: &str, target: &str, count: usize, timeout: Duration, pause: Duration, cancelled: &dyn Fn() -> bool) -> Result<LatencyStats, String> {
    let mut samples = Vec::with_capacity(count);
    for i in 0..count {
        if cancelled() {
            break;
        }
        match backend.probe(iface, target, timeout) {
            Ok(d) => samples.push(Some(d.as_secs_f64() * 1000.0)),
            Err(ProbeError::Bind(i2, e)) => return Err(format!("cannot use adapter {i2}: {e}")),
            Err(ProbeError::Resolve(t)) => return Err(format!("cannot resolve latency target {t}")),
            Err(ProbeError::Connect(_)) => samples.push(None),
        }
        if i + 1 < count {
            std::thread::sleep(pause);
        }
    }
    Ok(summarize_latency(&samples))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_math() {
        let s = summarize_latency(&[Some(10.0), Some(20.0), None, Some(40.0), Some(30.0)]);
        assert_eq!(s.latency_ms, Some(25.0)); // median of 10,20,30,40
        assert_eq!(s.loss_pct, 20.0);
        // jitter: |20-10|, |40-20|, |30-40| => (10+20+10)/3
        assert!((s.jitter_ms.unwrap() - 40.0 / 3.0).abs() < 1e-9);
        assert_eq!(s.samples, 5);
    }

    #[test]
    fn all_lost_means_no_latency_not_zero() {
        let s = summarize_latency(&[None, None]);
        assert_eq!(s.latency_ms, None);
        assert_eq!(s.jitter_ms, None);
        assert_eq!(s.loss_pct, 100.0);
        let e = summarize_latency(&[]);
        assert_eq!(e.loss_pct, 0.0);
    }

    #[test]
    fn single_sample_has_no_jitter() {
        let s = summarize_latency(&[Some(12.0)]);
        assert_eq!(s.latency_ms, Some(12.0));
        assert_eq!(s.jitter_ms, None);
    }
}
