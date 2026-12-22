//! **Simulated** network data for demo mode. Everything produced here is fake and is labelled as such
//! in the adapter model string. The normal application never uses this module.

use crate::error::NetworkResult;
use crate::provider::NetworkProvider;
use netfusion_core::{AdapterInfo, AdapterKind, InterfaceCounters, LinkState};
use std::collections::BTreeMap;

pub struct DemoNetworkProvider {
    tick: u64,
    counters: BTreeMap<String, InterfaceCounters>,
}

impl DemoNetworkProvider {
    pub fn new() -> Self {
        Self { tick: 0, counters: BTreeMap::new() }
    }

    pub const ADAPTERS: [(&'static str, &'static str, &'static str, f64); 3] =
        [("wlan0", "Router A (simulated)", "192.168.0.1", 1.0), ("wlan1", "Router B (simulated)", "192.168.1.1", 0.6), ("wlan2", "Router C (simulated)", "192.168.2.1", 0.35)];
}

impl Default for DemoNetworkProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl NetworkProvider for DemoNetworkProvider {
    fn adapters(&mut self) -> NetworkResult<Vec<AdapterInfo>> {
        Ok(Self::ADAPTERS
            .iter()
            .enumerate()
            .map(|(i, (name, _, gw, _))| AdapterInfo {
                name: (*name).into(),
                kind: AdapterKind::Wifi,
                mac: Some(format!("02:00:00:00:00:{:02x}", i + 1)),
                model: Some("SIMULATED Wi-Fi adapter".into()),
                driver: Some("demo".into()),
                is_usb: i > 0,
                link_state: LinkState::Up,
                mtu: Some(1500),
                link_speed_mbps: None,
                ipv4: vec![format!("192.168.{i}.20")],
                gateway: Some((*gw).into()),
            })
            .collect())
    }

    fn counters(&mut self) -> NetworkResult<BTreeMap<String, InterfaceCounters>> {
        self.tick += 1;
        let t = self.tick as f64;
        for (i, (name, _, _, scale)) in Self::ADAPTERS.iter().enumerate() {
            let phase = i as f64 * 1.7;
            // deterministic pseudo-traffic: smooth waves plus bursts
            let rx = (2.0e6 + 1.5e6 * (t / 9.0 + phase).sin().abs() + if (self.tick + i as u64 * 7) % 23 < 4 { 3.0e6 } else { 0.0 }) * scale;
            let tx = (3.0e5 + 2.0e5 * (t / 5.0 + phase).cos().abs()) * scale;
            let c = self.counters.entry((*name).into()).or_default();
            c.rx_bytes += rx as u64;
            c.tx_bytes += tx as u64;
            c.rx_packets += (rx / 1200.0) as u64;
            c.tx_packets += (tx / 900.0) as u64;
        }
        Ok(self.counters.clone())
    }

    fn is_simulated(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_is_flagged_simulated_and_counters_grow() {
        let mut d = DemoNetworkProvider::new();
        assert!(d.is_simulated());
        let a = d.counters().unwrap();
        let b = d.counters().unwrap();
        assert!(b["wlan0"].rx_bytes > a["wlan0"].rx_bytes);
        assert!(d.adapters().unwrap().iter().all(|x| x.model.as_deref().unwrap().contains("SIMULATED")));
    }
}
