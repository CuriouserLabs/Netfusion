//! Pure throughput maths and rolling history buffers.

use crate::model::{InterfaceCounters, Throughput};
use std::collections::VecDeque;

/// Difference between two monotonic counters, tolerant of resets.
///
/// If the counter went *backwards* the interface was re-created (USB adapter replugged,
/// driver reloaded) so the new value is the amount counted since the reset.
pub fn counter_delta(prev: u64, cur: u64) -> u64 {
    if cur >= prev {
        cur - prev
    } else {
        cur
    }
}

/// Real throughput from two counter samples and the elapsed wall-clock time.
/// This is *measured traffic*, not the negotiated Wi-Fi link speed.
pub fn compute_throughput(prev: &InterfaceCounters, cur: &InterfaceCounters, elapsed_secs: f64) -> Throughput {
    if !(elapsed_secs.is_finite()) || elapsed_secs <= 0.0 {
        return Throughput::default();
    }
    Throughput {
        rx_bytes_per_sec: counter_delta(prev.rx_bytes, cur.rx_bytes) as f64 / elapsed_secs,
        tx_bytes_per_sec: counter_delta(prev.tx_bytes, cur.tx_bytes) as f64 / elapsed_secs,
        rx_packets_per_sec: counter_delta(prev.rx_packets, cur.rx_packets) as f64 / elapsed_secs,
        tx_packets_per_sec: counter_delta(prev.tx_packets, cur.tx_packets) as f64 / elapsed_secs,
    }
}

/// One point of the dashboard chart.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RatePoint {
    /// Seconds since the application started (monotonic, plotting x axis).
    pub t: f64,
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
}

/// Fixed-capacity ring of [`RatePoint`]s (one per second, one hour = 3600 points).
#[derive(Debug, Clone)]
pub struct RateHistory {
    cap: usize,
    points: VecDeque<RatePoint>,
}

impl RateHistory {
    pub fn new(cap: usize) -> Self {
        Self { cap: cap.max(1), points: VecDeque::with_capacity(cap.max(1)) }
    }

    pub fn push(&mut self, p: RatePoint) {
        if self.points.len() == self.cap {
            self.points.pop_front();
        }
        self.points.push_back(p);
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    pub fn latest(&self) -> Option<&RatePoint> {
        self.points.back()
    }

    /// Points whose timestamp lies within `window_secs` of the newest point.
    pub fn window(&self, window_secs: f64) -> impl Iterator<Item = &RatePoint> {
        let newest = self.points.back().map(|p| p.t).unwrap_or(0.0);
        let min_t = newest - window_secs;
        self.points.iter().filter(move |p| p.t >= min_t)
    }
}

impl Default for RateHistory {
    fn default() -> Self {
        Self::new(3600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(rx: u64, tx: u64) -> InterfaceCounters {
        InterfaceCounters { rx_bytes: rx, tx_bytes: tx, rx_packets: rx / 1000, tx_packets: tx / 1000, ..Default::default() }
    }

    #[test]
    fn throughput_from_counter_difference() {
        let t = compute_throughput(&c(1_000_000, 500_000), &c(3_000_000, 700_000), 2.0);
        assert_eq!(t.rx_bytes_per_sec, 1_000_000.0);
        assert_eq!(t.tx_bytes_per_sec, 100_000.0);
        assert_eq!(t.rx_packets_per_sec, 1000.0);
    }

    #[test]
    fn counter_reset_is_handled() {
        // adapter re-plugged: counters restart from a small value
        let t = compute_throughput(&c(9_000_000_000, 9_000_000_000), &c(4_000, 2_000), 1.0);
        assert_eq!(t.rx_bytes_per_sec, 4_000.0);
        assert_eq!(t.tx_bytes_per_sec, 2_000.0);
    }

    #[test]
    fn zero_or_negative_elapsed_gives_zero() {
        assert_eq!(compute_throughput(&c(0, 0), &c(100, 100), 0.0), Throughput::default());
        assert_eq!(compute_throughput(&c(0, 0), &c(100, 100), -1.0), Throughput::default());
        assert_eq!(compute_throughput(&c(0, 0), &c(100, 100), f64::NAN), Throughput::default());
    }

    #[test]
    fn history_is_bounded_and_windowed() {
        let mut h = RateHistory::new(5);
        for i in 0..10 {
            h.push(RatePoint { t: i as f64, rx_bytes_per_sec: i as f64, tx_bytes_per_sec: 0.0 });
        }
        assert_eq!(h.len(), 5);
        assert_eq!(h.latest().unwrap().t, 9.0);
        assert_eq!(h.window(2.0).count(), 3); // t = 7, 8, 9
    }
}
