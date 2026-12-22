//! Per-connection health monitoring.
//!
//! A probe is one TCP handshake to a configurable `host:port`, forced out of a *specific* adapter
//! with `SO_BINDTODEVICE`. It costs roughly 120 bytes per probe, so a 10 s interval is a few
//! hundred bytes per minute per connection. "Loss" is the fraction of failed probes in a sliding
//! window — it is **probe loss**, not ICMP packet loss.

use netfusion_core::{HealthConfig, HealthEventKind, HealthSnapshot};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::VecDeque;
use std::net::{SocketAddr, ToSocketAddrs};
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ProbeError {
    #[error("cannot bind to interface '{0}': {1}")]
    Bind(String, String),
    #[error("could not resolve '{0}'")]
    Resolve(String),
    #[error("connection failed or timed out: {0}")]
    Connect(String),
}

pub trait ProbeBackend: Send + Sync {
    /// Round-trip time of one probe through `iface`.
    fn probe(&self, iface: &str, target: &str, timeout: Duration) -> Result<Duration, ProbeError>;
}

/// Real probe: TCP connect bound to the interface.
#[derive(Debug, Default, Clone, Copy)]
pub struct TcpProbe;

impl ProbeBackend for TcpProbe {
    fn probe(&self, iface: &str, target: &str, timeout: Duration) -> Result<Duration, ProbeError> {
        let addr: SocketAddr = target.to_socket_addrs().map_err(|_| ProbeError::Resolve(target.into()))?.find(|a| a.is_ipv4()).ok_or_else(|| ProbeError::Resolve(target.into()))?;
        let sock = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP)).map_err(|e| ProbeError::Connect(e.to_string()))?;
        sock.bind_device(Some(iface.as_bytes())).map_err(|e| ProbeError::Bind(iface.into(), e.to_string()))?;
        let t0 = Instant::now();
        sock.connect_timeout(&addr.into(), timeout).map_err(|e| ProbeError::Connect(e.to_string()))?;
        Ok(t0.elapsed())
    }
}

/// Probe each target in turn until one answers; returns the best latency in ms, or `None`.
pub fn probe_any(backend: &dyn ProbeBackend, iface: &str, targets: &[String], timeout: Duration) -> Option<f64> {
    for t in targets {
        match backend.probe(iface, t, timeout) {
            Ok(d) => return Some(d.as_secs_f64() * 1000.0),
            Err(e) => tracing::debug!("probe {iface} -> {t}: {e}"),
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Unknown,
    Up,
    Down { since_ms: u64, was_ever_up: bool },
}

/// State machine behind health notifications. Pure logic: feed it results, get events back.
#[derive(Debug, Clone)]
pub struct HealthTracker {
    window: VecDeque<Option<f64>>,
    window_cap: usize,
    failures_before_down: u32,
    high_latency_ms: f64,
    state: State,
    ever_up: bool,
    consecutive_failures: u32,
    consecutive_high: u32,
    high_latency_active: bool,
    interruptions: u32,
    last_recovery_secs: Option<f64>,
}

impl HealthTracker {
    pub fn new(cfg: &HealthConfig) -> Self {
        Self {
            window: VecDeque::new(),
            window_cap: cfg.loss_window.max(1),
            failures_before_down: cfg.failures_before_down.max(1),
            high_latency_ms: cfg.high_latency_ms,
            state: State::Unknown,
            ever_up: false,
            consecutive_failures: 0,
            consecutive_high: 0,
            high_latency_active: false,
            interruptions: 0,
            last_recovery_secs: None,
        }
    }

    fn push(&mut self, v: Option<f64>) {
        if self.window.len() == self.window_cap {
            self.window.pop_front();
        }
        self.window.push_back(v);
    }

    /// Record one check.
    ///
    /// * `link_ok` – adapter is up and has an IP address (otherwise no probe is attempted).
    /// * `probe_ms` – latency if the probe succeeded, `None` if it failed (ignored when `!link_ok`).
    pub fn record(&mut self, link_ok: bool, probe_ms: Option<f64>, now_ms: u64) -> Vec<HealthEventKind> {
        let mut ev = Vec::new();
        if !link_ok {
            self.consecutive_failures = 0;
            self.consecutive_high = 0;
            self.high_latency_active = false;
            match self.state {
                State::Up => {
                    self.interruptions += 1;
                    self.state = State::Down { since_ms: now_ms, was_ever_up: true };
                    ev.push(HealthEventKind::RouterDisconnected);
                }
                State::Unknown => self.state = State::Down { since_ms: now_ms, was_ever_up: self.ever_up },
                State::Down { .. } => {}
            }
            return ev;
        }

        match probe_ms {
            Some(ms) => {
                self.push(Some(ms));
                self.consecutive_failures = 0;
                match self.state {
                    State::Down { since_ms, was_ever_up } => {
                        if was_ever_up {
                            let secs = now_ms.saturating_sub(since_ms) as f64 / 1000.0;
                            self.last_recovery_secs = Some(secs);
                            ev.push(HealthEventKind::Recovered { downtime_secs: secs });
                        }
                    }
                    State::Unknown | State::Up => {}
                }
                self.state = State::Up;
                self.ever_up = true;
                // high latency with hysteresis: 3 consecutive slow probes to raise, one good one (<80 %) to clear
                if ms > self.high_latency_ms {
                    self.consecutive_high += 1;
                    if self.consecutive_high >= 3 && !self.high_latency_active {
                        self.high_latency_active = true;
                        ev.push(HealthEventKind::HighLatency { latency_ms: ms });
                    }
                } else {
                    self.consecutive_high = 0;
                    if ms < self.high_latency_ms * 0.8 {
                        self.high_latency_active = false;
                    }
                }
            }
            None => {
                self.push(None);
                self.consecutive_failures += 1;
                if self.consecutive_failures >= self.failures_before_down {
                    match self.state {
                        State::Up | State::Unknown => {
                            let was_up = matches!(self.state, State::Up);
                            if was_up {
                                self.interruptions += 1;
                            }
                            self.state = State::Down { since_ms: now_ms, was_ever_up: self.ever_up };
                            ev.push(HealthEventKind::InternetUnavailable);
                        }
                        State::Down { .. } => {}
                    }
                }
            }
        }
        ev
    }

    pub fn snapshot(&self) -> HealthSnapshot {
        let total = self.window.len();
        let failed = self.window.iter().filter(|v| v.is_none()).count();
        let ok: Vec<f64> = self.window.iter().filter_map(|v| *v).collect();
        let jitter = if ok.len() >= 2 { Some(ok.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>() / (ok.len() - 1) as f64) } else { None };
        HealthSnapshot {
            online: match self.state {
                State::Unknown => None,
                State::Up => Some(true),
                State::Down { .. } => Some(false),
            },
            latency_ms: self.window.iter().rev().find_map(|v| *v),
            jitter_ms: jitter,
            loss_pct: if total == 0 { 0.0 } else { failed as f64 * 100.0 / total as f64 },
            interruptions: self.interruptions,
            last_recovery_secs: self.last_recovery_secs,
            probes_in_window: total as u32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Mutex;

    fn cfg() -> HealthConfig {
        HealthConfig { failures_before_down: 3, high_latency_ms: 200.0, loss_window: 10, ..Default::default() }
    }

    #[test]
    fn first_success_is_quiet() {
        let mut t = HealthTracker::new(&cfg());
        assert!(t.record(true, Some(20.0), 1000).is_empty());
        let s = t.snapshot();
        assert_eq!(s.online, Some(true));
        assert_eq!(s.latency_ms, Some(20.0));
        assert_eq!(s.loss_pct, 0.0);
    }

    #[test]
    fn internet_outage_and_recovery_with_downtime() {
        let mut t = HealthTracker::new(&cfg());
        t.record(true, Some(20.0), 0);
        assert!(t.record(true, None, 10_000).is_empty());
        assert!(t.record(true, None, 20_000).is_empty());
        let ev = t.record(true, None, 30_000);
        assert_eq!(ev, vec![HealthEventKind::InternetUnavailable]);
        assert_eq!(t.snapshot().online, Some(false));
        // still down: no repeated event
        assert!(t.record(true, None, 40_000).is_empty());
        let ev = t.record(true, Some(25.0), 70_000);
        assert_eq!(ev, vec![HealthEventKind::Recovered { downtime_secs: 40.0 }]);
        let s = t.snapshot();
        assert_eq!(s.interruptions, 1);
        assert_eq!(s.last_recovery_secs, Some(40.0));
        assert!(s.loss_pct > 0.0);
    }

    #[test]
    fn router_disconnect_and_recover() {
        let mut t = HealthTracker::new(&cfg());
        t.record(true, Some(10.0), 0);
        assert_eq!(t.record(false, None, 5_000), vec![HealthEventKind::RouterDisconnected]);
        assert!(t.record(false, None, 6_000).is_empty());
        assert_eq!(t.record(true, Some(12.0), 15_000), vec![HealthEventKind::Recovered { downtime_secs: 10.0 }]);
    }

    #[test]
    fn adapter_that_was_never_up_does_not_spam() {
        let mut t = HealthTracker::new(&cfg());
        assert!(t.record(false, None, 0).is_empty());
        assert!(t.record(false, None, 1000).is_empty());
        // first time it works: no "recovered" because it never was up
        assert!(t.record(true, Some(30.0), 2000).is_empty());
    }

    #[test]
    fn high_latency_raised_once_and_cleared_with_hysteresis() {
        let mut t = HealthTracker::new(&cfg());
        t.record(true, Some(50.0), 0);
        assert!(t.record(true, Some(300.0), 1).is_empty());
        assert!(t.record(true, Some(300.0), 2).is_empty());
        assert_eq!(t.record(true, Some(310.0), 3), vec![HealthEventKind::HighLatency { latency_ms: 310.0 }]);
        assert!(t.record(true, Some(320.0), 4).is_empty(), "no repeat while still high");
        assert!(t.record(true, Some(190.0), 5).is_empty()); // below threshold but above 80 % -> still active
        assert!(t.record(true, Some(100.0), 6).is_empty()); // cleared
        t.record(true, Some(300.0), 7);
        t.record(true, Some(300.0), 8);
        assert_eq!(t.record(true, Some(300.0), 9).len(), 1, "can be raised again after clearing");
    }

    #[test]
    fn loss_and_jitter_window() {
        let mut t = HealthTracker::new(&cfg());
        t.record(true, Some(10.0), 0);
        t.record(true, Some(20.0), 1);
        t.record(true, None, 2);
        t.record(true, Some(10.0), 3);
        let s = t.snapshot();
        assert_eq!(s.probes_in_window, 4);
        assert_eq!(s.loss_pct, 25.0);
        // |20-10| + |10-20| over 2 gaps = 10
        assert_eq!(s.jitter_ms, Some(10.0));
    }

    struct Scripted(Mutex<Vec<Result<Duration, ProbeError>>>);
    impl ProbeBackend for Scripted {
        fn probe(&self, _i: &str, _t: &str, _to: Duration) -> Result<Duration, ProbeError> {
            self.0.lock().unwrap().remove(0)
        }
    }

    #[test]
    fn probe_any_falls_back_to_next_target() {
        let b = Scripted(Mutex::new(vec![Err(ProbeError::Connect("x".into())), Ok(Duration::from_millis(42))]));
        let ms = probe_any(&b, "wlan0", &["a:1".into(), "b:2".into()], Duration::from_secs(1)).unwrap();
        assert!((ms - 42.0).abs() < 1e-6);
        let b = Scripted(Mutex::new(vec![Err(ProbeError::Connect("x".into()))]));
        assert!(probe_any(&b, "wlan0", &["a:1".into()], Duration::from_secs(1)).is_none());
    }

    /// Real socket test over the loopback interface. Skipped (not failed) if the sandbox forbids SO_BINDTODEVICE.
    #[test]
    fn tcp_probe_over_loopback() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        match TcpProbe.probe("lo", &format!("127.0.0.1:{port}"), Duration::from_secs(2)) {
            Ok(d) => assert!(d < Duration::from_secs(1)),
            Err(ProbeError::Bind(..)) => eprintln!("SO_BINDTODEVICE not permitted here; skipping"),
            Err(e) => panic!("unexpected: {e}"),
        }
        // closed port -> failure, not a hang
        drop(l);
        let r = TcpProbe.probe("lo", &format!("127.0.0.1:{port}"), Duration::from_millis(500));
        assert!(r.is_err());
    }
}
