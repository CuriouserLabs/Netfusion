use crate::store::{StorageResult, Store};
use netfusion_core::{counter_delta, AppUsage, Snapshot};
use std::collections::HashMap;

/// Collects traffic deltas in memory and writes them to SQLite in one transaction every
/// `flush_interval` seconds, so the database sees a handful of writes per minute rather than one per second.
#[derive(Default)]
pub struct UsageAccumulator {
    prev_adapter: HashMap<String, (u64, u64)>,
    prev_app: HashMap<u32, (u64, u64)>,
    adapters: HashMap<(String, String), (u64, u64)>,
    apps: HashMap<String, (u64, u64)>,
}

impl UsageAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add the byte deltas since the previous snapshot (physical uplinks only).
    pub fn observe_snapshot(&mut self, s: &Snapshot) {
        let present: std::collections::HashSet<&str> = s.adapters.iter().map(|a| a.info.name.as_str()).collect();
        self.prev_adapter.retain(|k, _| present.contains(k.as_str()));
        for a in s.uplinks() {
            let cur = (a.counters.rx_bytes, a.counters.tx_bytes);
            if let Some(p) = self.prev_adapter.get(&a.info.name) {
                let (rx, tx) = (counter_delta(p.0, cur.0), counter_delta(p.1, cur.1));
                if rx > 0 || tx > 0 {
                    let router = a.router.clone().unwrap_or_else(|| "unknown".into());
                    let e = self.adapters.entry((a.info.name.clone(), router)).or_default();
                    e.0 += rx;
                    e.1 += tx;
                }
            }
            self.prev_adapter.insert(a.info.name.clone(), cur);
        }
    }

    /// Add per-application deltas (grouped by friendly application name).
    pub fn observe_apps(&mut self, apps: &[AppUsage]) {
        let present: std::collections::HashSet<u32> = apps.iter().map(|a| a.pid).collect();
        self.prev_app.retain(|k, _| present.contains(k));
        for a in apps {
            let cur = (a.rx_total, a.tx_total);
            let p = self.prev_app.get(&a.pid).copied().unwrap_or((0, 0));
            let (rx, tx) = (counter_delta(p.0, cur.0), counter_delta(p.1, cur.1));
            if rx > 0 || tx > 0 {
                let e = self.apps.entry(a.app_name.clone()).or_default();
                e.0 += rx;
                e.1 += tx;
            }
            self.prev_app.insert(a.pid, cur);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.adapters.is_empty() && self.apps.is_empty()
    }

    /// Write and clear everything collected so far. On error the data is kept for the next attempt.
    pub fn flush(&mut self, store: &mut Store, now_unix: i64) -> StorageResult<()> {
        if self.is_empty() {
            return Ok(());
        }
        let (adapters, apps) = (&self.adapters, &self.apps);
        store.transaction(|s| {
            for ((adapter, router), (rx, tx)) in adapters {
                s.add_usage(now_unix, adapter, router, *rx, *tx)?;
            }
            for (app, (rx, tx)) in apps {
                s.add_app_usage(now_unix, app, *rx, *tx)?;
            }
            Ok(())
        })?;
        self.adapters.clear();
        self.apps.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use netfusion_core::*;

    fn snap(rx: u64, tx: u64) -> Snapshot {
        Snapshot {
            adapters: vec![
                AdapterStats {
                    info: AdapterInfo { name: "wlan0".into(), kind: AdapterKind::Wifi, ..Default::default() },
                    counters: InterfaceCounters { rx_bytes: rx, tx_bytes: tx, ..Default::default() },
                    router: Some("HomeNet".into()),
                    ..Default::default()
                },
                AdapterStats {
                    info: AdapterInfo { name: "lo".into(), kind: AdapterKind::Loopback, ..Default::default() },
                    counters: InterfaceCounters { rx_bytes: rx * 100, ..Default::default() },
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn deltas_are_flushed_to_the_database() {
        let mut acc = UsageAccumulator::new();
        let mut store = Store::open_in_memory().unwrap();
        acc.observe_snapshot(&snap(1000, 100)); // baseline only
        assert!(acc.is_empty());
        acc.observe_snapshot(&snap(3000, 400));
        acc.observe_snapshot(&snap(4000, 500));
        acc.flush(&mut store, 1_772_452_800).unwrap();
        assert!(acc.is_empty());
        let rows = store.query_usage(&HistoryQuery { days: 400, dimension: HistoryDimension::Adapter, ..Default::default() }, 1_772_452_900).unwrap();
        assert_eq!(rows.len(), 1, "loopback is not recorded");
        assert_eq!((rows[0].key.as_str(), rows[0].rx_bytes, rows[0].tx_bytes), ("wlan0", 3000, 400));
        let routers = store.query_usage(&HistoryQuery { days: 400, dimension: HistoryDimension::Router, ..Default::default() }, 1_772_452_900).unwrap();
        assert_eq!(routers[0].key, "HomeNet");
    }

    #[test]
    fn app_usage_groups_processes_of_one_application() {
        let mut acc = UsageAccumulator::new();
        let mut store = Store::open_in_memory().unwrap();
        let mk = |pid, rx, tx| AppUsage { pid, app_name: "Google Chrome".into(), rx_total: rx, tx_total: tx, ..Default::default() };
        acc.observe_apps(&[mk(1, 100, 10), mk(2, 50, 5)]);
        acc.observe_apps(&[mk(1, 300, 30), mk(2, 50, 5)]);
        acc.flush(&mut store, 1_772_452_800).unwrap();
        let rows = store.query_usage(&HistoryQuery { days: 400, dimension: HistoryDimension::Application, ..Default::default() }, 1_772_452_900).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].rx_bytes, 350); // 150 baseline-from-zero + 200 growth
    }
}
