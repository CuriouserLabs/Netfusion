use serde::{Deserialize, Serialize};

/// Units used to display throughput. Decimal (SI) multiples are used throughout:
/// 1 KB/s = 1000 B/s, 1 Mbps = 1 000 000 bit/s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RateUnit {
    BytesPerSec,
    KBps,
    MBps,
    Kbps,
    #[default]
    Mbps,
    Gbps,
}

impl RateUnit {
    pub const ALL: [RateUnit; 6] = [RateUnit::BytesPerSec, RateUnit::KBps, RateUnit::MBps, RateUnit::Kbps, RateUnit::Mbps, RateUnit::Gbps];

    pub fn label(self) -> &'static str {
        match self {
            RateUnit::BytesPerSec => "B/s",
            RateUnit::KBps => "KB/s",
            RateUnit::MBps => "MB/s",
            RateUnit::Kbps => "Kbps",
            RateUnit::Mbps => "Mbps",
            RateUnit::Gbps => "Gbps",
        }
    }

    /// Convert a rate in bytes per second into this unit.
    pub fn from_bytes_per_sec(self, bytes_per_sec: f64) -> f64 {
        match self {
            RateUnit::BytesPerSec => bytes_per_sec,
            RateUnit::KBps => bytes_per_sec / 1_000.0,
            RateUnit::MBps => bytes_per_sec / 1_000_000.0,
            RateUnit::Kbps => bytes_per_sec * 8.0 / 1_000.0,
            RateUnit::Mbps => bytes_per_sec * 8.0 / 1_000_000.0,
            RateUnit::Gbps => bytes_per_sec * 8.0 / 1_000_000_000.0,
        }
    }

    /// Convert a value expressed in this unit back to bytes per second.
    pub fn to_bytes_per_sec(self, value: f64) -> f64 {
        match self {
            RateUnit::BytesPerSec => value,
            RateUnit::KBps => value * 1_000.0,
            RateUnit::MBps => value * 1_000_000.0,
            RateUnit::Kbps => value * 1_000.0 / 8.0,
            RateUnit::Mbps => value * 1_000_000.0 / 8.0,
            RateUnit::Gbps => value * 1_000_000_000.0 / 8.0,
        }
    }
}

fn smart_decimals(v: f64) -> usize {
    let a = v.abs();
    if a >= 100.0 {
        0
    } else if a >= 10.0 {
        1
    } else {
        2
    }
}

/// Format a rate given in bytes/second using `unit`, e.g. `"12.4 Mbps"`.
pub fn format_rate(bytes_per_sec: f64, unit: RateUnit) -> String {
    let v = unit.from_bytes_per_sec(bytes_per_sec.max(0.0));
    let d = if unit == RateUnit::BytesPerSec { 0 } else { smart_decimals(v) };
    format!("{v:.d$} {}", unit.label())
}

/// Format a byte count with decimal prefixes ("1.50 GB").
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1000.0 && i < UNITS.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.2} {}", UNITS[i])
    }
}

/// `3725` -> `"1h 02m 05s"`.
pub fn format_duration(secs: u64) -> String {
    let d = secs / 86_400;
    let h = (secs % 86_400) / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if d > 0 {
        format!("{d}d {h:02}h {m:02}m")
    } else if h > 0 {
        format!("{h}h {m:02}m {s:02}s")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mbps_conversion() {
        // 1 MB/s == 8 Mbps
        assert!((RateUnit::Mbps.from_bytes_per_sec(1_000_000.0) - 8.0).abs() < 1e-9);
        assert!((RateUnit::Gbps.from_bytes_per_sec(125_000_000.0) - 1.0).abs() < 1e-9);
        assert!((RateUnit::Kbps.from_bytes_per_sec(125.0) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn round_trip_all_units() {
        for u in RateUnit::ALL {
            let v = u.from_bytes_per_sec(123_456.0);
            assert!((u.to_bytes_per_sec(v) - 123_456.0).abs() < 1e-6, "{u:?}");
        }
    }

    #[test]
    fn formatting() {
        assert_eq!(format_rate(1_250_000.0, RateUnit::Mbps), "10.0 Mbps");
        assert_eq!(format_rate(1500.0, RateUnit::BytesPerSec), "1500 B/s");
        assert_eq!(format_rate(-5.0, RateUnit::Mbps), "0.00 Mbps");
        assert_eq!(format_bytes(999), "999 B");
        assert_eq!(format_bytes(1_500_000_000), "1.50 GB");
        assert_eq!(format_duration(3725), "1h 02m 05s");
        assert_eq!(format_duration(59), "59s");
        assert_eq!(format_duration(90_000), "1d 01h 00m");
    }
}
