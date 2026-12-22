//! Parser for `/proc/net/route` (IPv4 default gateways).

use crate::error::{NetworkError, NetworkResult};
use std::collections::BTreeMap;
use std::net::Ipv4Addr;

const RTF_UP: u32 = 0x1;
const RTF_GATEWAY: u32 = 0x2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultRoute {
    pub iface: String,
    pub gateway: Ipv4Addr,
    pub metric: u32,
}

fn parse_hex_le_ip(s: &str) -> Option<Ipv4Addr> {
    let v = u32::from_str_radix(s, 16).ok()?;
    // /proc/net/route prints the address as a native-endian u32; on little-endian machines the
    // bytes are reversed relative to dotted notation.
    Some(Ipv4Addr::from(v.to_le_bytes()))
}

pub fn parse_proc_net_route(text: &str) -> NetworkResult<Vec<DefaultRoute>> {
    let mut v = Vec::new();
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 8 {
            continue;
        }
        if f[1] != "00000000" || f[7] != "00000000" {
            continue; // not a default route
        }
        let flags = u32::from_str_radix(f[3], 16).map_err(|e| NetworkError::Parse { what: "/proc/net/route", detail: e.to_string() })?;
        if flags & RTF_UP == 0 || flags & RTF_GATEWAY == 0 {
            continue;
        }
        let gw = parse_hex_le_ip(f[2]).ok_or_else(|| NetworkError::Parse { what: "/proc/net/route", detail: format!("bad gateway '{}'", f[2]) })?;
        let metric = f[6].parse::<u32>().unwrap_or(0);
        v.push(DefaultRoute { iface: f[0].to_string(), gateway: gw, metric });
    }
    Ok(v)
}

/// Best (lowest metric) default gateway per interface.
pub fn gateways_by_iface(routes: &[DefaultRoute]) -> BTreeMap<String, Ipv4Addr> {
    let mut best: BTreeMap<String, (u32, Ipv4Addr)> = BTreeMap::new();
    for r in routes {
        best.entry(r.iface.clone())
            .and_modify(|e| {
                if r.metric < e.0 {
                    *e = (r.metric, r.gateway)
                }
            })
            .or_insert((r.metric, r.gateway));
    }
    best.into_iter().map(|(k, (_, g))| (k, g)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
wlan0\t00000000\t0100A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0
wlan1\t00000000\t0101A8C0\t0003\t0\t0\t601\t00000000\t0\t0\t0
wlan1\t00000000\t0102A8C0\t0003\t0\t0\t700\t00000000\t0\t0\t0
wlan0\t0000A8C0\t00000000\t0001\t0\t0\t600\t00FFFFFF\t0\t0\t0
";

    #[test]
    fn parses_default_routes() {
        let r = parse_proc_net_route(SAMPLE).unwrap();
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].gateway, Ipv4Addr::new(192, 168, 0, 1));
        assert_eq!(r[1].gateway, Ipv4Addr::new(192, 168, 1, 1));
        let g = gateways_by_iface(&r);
        assert_eq!(g["wlan1"], Ipv4Addr::new(192, 168, 1, 1)); // lowest metric wins
        assert_eq!(g.len(), 2);
    }

    #[test]
    fn ignores_down_routes() {
        let s = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\nx\t00000000\t0100A8C0\t0002\t0\t0\t1\t00000000\n";
        assert!(parse_proc_net_route(s).unwrap().is_empty());
    }
}
