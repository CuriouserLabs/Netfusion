//! Parser for `/proc/net/dev`.

use crate::error::{NetworkError, NetworkResult};
use netfusion_core::InterfaceCounters;
use std::collections::BTreeMap;

/// Parse the text of `/proc/net/dev`.
///
/// ```text
/// Inter-|   Receive                                                |  Transmit
///  face |bytes    packets errs drop fifo frame compressed multicast|bytes packets errs drop ...
///   eth0: 1234 10 0 0 0 0 0 0 5678 12 0 0 0 0 0 0
/// ```
pub fn parse_proc_net_dev(text: &str) -> NetworkResult<BTreeMap<String, InterfaceCounters>> {
    let mut out = BTreeMap::new();
    for line in text.lines().skip(2) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (name, rest) = line.split_once(':').ok_or_else(|| NetworkError::Parse { what: "/proc/net/dev", detail: format!("no ':' in line '{line}'") })?;
        let f: Vec<u64> = rest.split_whitespace().map(|x| x.parse::<u64>()).collect::<Result<_, _>>().map_err(|e| NetworkError::Parse { what: "/proc/net/dev", detail: format!("{name}: {e}") })?;
        if f.len() < 16 {
            return Err(NetworkError::Parse { what: "/proc/net/dev", detail: format!("{name}: expected 16 fields, got {}", f.len()) });
        }
        out.insert(
            name.trim().to_string(),
            InterfaceCounters { rx_bytes: f[0], rx_packets: f[1], rx_errors: f[2], rx_dropped: f[3], tx_bytes: f[8], tx_packets: f[9], tx_errors: f[10], tx_dropped: f[11] },
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo:  500000    1000    0    0    0     0          0         0   500000    1000    0    0    0     0       0          0
wlan0: 123456789  98765    1    2    0     0          0         0 22334455   11223    3    4    0     0       0          0
";

    #[test]
    fn parses_real_layout() {
        let m = parse_proc_net_dev(SAMPLE).unwrap();
        assert_eq!(m.len(), 2);
        let w = m["wlan0"];
        assert_eq!(w.rx_bytes, 123_456_789);
        assert_eq!(w.rx_packets, 98_765);
        assert_eq!(w.rx_errors, 1);
        assert_eq!(w.rx_dropped, 2);
        assert_eq!(w.tx_bytes, 22_334_455);
        assert_eq!(w.tx_packets, 11_223);
        assert_eq!(w.tx_errors, 3);
        assert_eq!(w.tx_dropped, 4);
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_proc_net_dev("h1\nh2\nnot a line\n").is_err());
        assert!(parse_proc_net_dev("h1\nh2\neth0: 1 2 3\n").is_err());
        assert!(parse_proc_net_dev("h1\nh2\neth0: a b c d e f g h i j k l m n o p\n").is_err());
    }

    #[test]
    fn name_without_space_after_colon() {
        let m = parse_proc_net_dev("h\nh\nenp3s0:1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16\n").unwrap();
        assert_eq!(m["enp3s0"].rx_bytes, 1);
        assert_eq!(m["enp3s0"].tx_bytes, 9);
    }
}
