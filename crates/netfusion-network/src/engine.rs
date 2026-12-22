//! Turns raw counter samples into [`Snapshot`]s (throughput, uptime, merged health).

use crate::error::NetworkResult;
use crate::provider::NetworkProvider;
use netfusion_core::{compute_throughput, AdapterStats, HealthSnapshot, InterfaceCounters, Snapshot};
use std::collections::BTreeMap;
use std::time::Instant;

pub struct StatsEngine {
    start: Instant,
    prev: BTreeMap<String, (Instant, InterfaceCounters)>,
    up_since: BTreeMap<String, Instant>,
    health: BTreeMap<String, HealthSnapshot>,
    router_names: BTreeMap<String, String>,
}

impl StatsEngine {
    pub fn new(start: Instant) -> Self {
        Self { start, prev: BTreeMap::new(), up_since: BTreeMap::new(), health: BTreeMap::new(), router_names: BTreeMap::new() }
    }

    pub fn set_health(&mut self, adapter: &str, h: HealthSnapshot) {
        self.health.insert(adapter.to_string(), h);
    }

    /// Wi-Fi SSIDs (or other router labels) per adapter, supplied by the Wi-Fi service.
    pub fn set_router_name(&mut self, adapter: &str, name: Option<String>) {
        match name {
            Some(n) => {
                self.router_names.insert(adapter.to_string(), n);
            }
            None => {
                self.router_names.remove(adapter);
            }
        }
    }

    /// Sample the provider and compute the current snapshot.
    ///
    /// The first sample of an adapter reports zero throughput (there is no previous sample).
    /// Adapters that vanished (e.g. unplugged USB Wi-Fi) are forgotten so that, when they come
    /// back with fresh counters, no bogus spike is reported.
    pub fn tick(&mut self, provider: &mut dyn NetworkProvider, now: Instant, unix_ms: u64) -> NetworkResult<Snapshot> {
        let adapters = provider.adapters()?;
        let counters = provider.counters()?;

        let present: std::collections::BTreeSet<&str> = adapters.iter().map(|a| a.name.as_str()).collect();
        self.prev.retain(|k, _| present.contains(k.as_str()));
        self.up_since.retain(|k, _| present.contains(k.as_str()));
        self.health.retain(|k, _| present.contains(k.as_str()));
        self.router_names.retain(|k, _| present.contains(k.as_str()));

        let mut out = Vec::with_capacity(adapters.len());
        for info in adapters {
            let cur = counters.get(&info.name).copied().unwrap_or_default();
            let throughput = match self.prev.get(&info.name) {
                Some((t0, c0)) => compute_throughput(c0, &cur, now.saturating_duration_since(*t0).as_secs_f64()),
                None => Default::default(),
            };
            self.prev.insert(info.name.clone(), (now, cur));

            let connected = info.is_up() && !info.ipv4.is_empty();
            let uptime_secs = if connected {
                let since = *self.up_since.entry(info.name.clone()).or_insert(now);
                Some(now.saturating_duration_since(since).as_secs())
            } else {
                self.up_since.remove(&info.name);
                None
            };

            let router = self.router_names.get(&info.name).cloned().or_else(|| info.gateway.clone());
            out.push(AdapterStats { health: self.health.get(&info.name).cloned().unwrap_or_default(), info, counters: cur, throughput, uptime_secs, router });
        }
        Ok(Snapshot { unix_ms, t: now.saturating_duration_since(self.start).as_secs_f64(), adapters: out })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::field_reassign_with_default)]
    use super::*;
    use crate::provider::MockNetworkProvider;
    use netfusion_core::{AdapterInfo, AdapterKind, LinkState};
    use std::time::Duration;

    fn wifi(name: &str, up: bool) -> AdapterInfo {
        AdapterInfo {
            name: name.into(),
            kind: AdapterKind::Wifi,
            link_state: if up { LinkState::Up } else { LinkState::Down },
            ipv4: if up { vec!["192.168.1.20".into()] } else { vec![] },
            gateway: if up { Some("192.168.1.1".into()) } else { None },
            ..Default::default()
        }
    }

    fn ctr(rx: u64, tx: u64) -> InterfaceCounters {
        InterfaceCounters { rx_bytes: rx, tx_bytes: tx, ..Default::default() }
    }

    #[test]
    fn first_sample_zero_then_rate_from_difference() {
        let t0 = Instant::now();
        let mut e = StatsEngine::new(t0);
        let mut p = MockNetworkProvider::default();
        p.adapters = vec![wifi("wlan0", true)];
        p.counters.insert("wlan0".into(), ctr(1_000, 1_000));
        let s = e.tick(&mut p, t0, 0).unwrap();
        assert_eq!(s.adapters[0].throughput.rx_bytes_per_sec, 0.0);

        p.counters.insert("wlan0".into(), ctr(1_000 + 2_500_000, 1_000 + 500_000));
        let s = e.tick(&mut p, t0 + Duration::from_secs(2), 2000).unwrap();
        assert_eq!(s.adapters[0].throughput.rx_bytes_per_sec, 1_250_000.0);
        assert_eq!(s.adapters[0].throughput.tx_bytes_per_sec, 250_000.0);
        assert_eq!(s.adapters[0].uptime_secs, Some(2));
        assert_eq!(s.adapters[0].router.as_deref(), Some("192.168.1.1"));
        assert_eq!(s.t, 2.0);
    }

    #[test]
    fn unplugged_adapter_is_forgotten_and_replug_has_no_spike() {
        let t0 = Instant::now();
        let mut e = StatsEngine::new(t0);
        let mut p = MockNetworkProvider::default();
        p.adapters = vec![wifi("wlan1", true)];
        p.counters.insert("wlan1".into(), ctr(9_000_000, 9_000_000));
        e.tick(&mut p, t0, 0).unwrap();

        // unplug
        p.adapters.clear();
        p.counters.clear();
        let s = e.tick(&mut p, t0 + Duration::from_secs(1), 1000).unwrap();
        assert!(s.adapters.is_empty());

        // replug: counters restart at a *different* value; first sample must be zero throughput
        p.adapters = vec![wifi("wlan1", true)];
        p.counters.insert("wlan1".into(), ctr(500, 500));
        let s = e.tick(&mut p, t0 + Duration::from_secs(2), 2000).unwrap();
        assert_eq!(s.adapters[0].throughput.rx_bytes_per_sec, 0.0);
        assert_eq!(s.adapters[0].uptime_secs, Some(0));
    }

    #[test]
    fn uptime_resets_when_link_drops() {
        let t0 = Instant::now();
        let mut e = StatsEngine::new(t0);
        let mut p = MockNetworkProvider::default();
        p.adapters = vec![wifi("wlan0", true)];
        e.tick(&mut p, t0, 0).unwrap();
        let s = e.tick(&mut p, t0 + Duration::from_secs(30), 0).unwrap();
        assert_eq!(s.adapters[0].uptime_secs, Some(30));
        p.adapters = vec![wifi("wlan0", false)];
        let s = e.tick(&mut p, t0 + Duration::from_secs(31), 0).unwrap();
        assert_eq!(s.adapters[0].uptime_secs, None);
        p.adapters = vec![wifi("wlan0", true)];
        let s = e.tick(&mut p, t0 + Duration::from_secs(40), 0).unwrap();
        assert_eq!(s.adapters[0].uptime_secs, Some(0));
    }

    #[test]
    fn provider_failure_is_reported_not_panicked() {
        let mut e = StatsEngine::new(Instant::now());
        let mut p = MockNetworkProvider { fail: true, ..Default::default() };
        assert!(e.tick(&mut p, Instant::now(), 0).is_err());
    }

    #[test]
    fn health_and_router_name_are_merged() {
        let t0 = Instant::now();
        let mut e = StatsEngine::new(t0);
        let mut p = MockNetworkProvider::default();
        p.adapters = vec![wifi("wlan0", true)];
        e.set_health("wlan0", HealthSnapshot { online: Some(true), latency_ms: Some(21.0), ..Default::default() });
        e.set_router_name("wlan0", Some("HomeNet".into()));
        let s = e.tick(&mut p, t0, 0).unwrap();
        assert_eq!(s.adapters[0].health.latency_ms, Some(21.0));
        assert_eq!(s.adapters[0].router.as_deref(), Some("HomeNet"));
    }
}
