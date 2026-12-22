//! Abstraction over "where do adapters and counters come from", so the stats engine can be driven
//! by the real kernel, by a mock in tests, or by clearly-labelled simulated data in demo mode.

use crate::error::{NetworkError, NetworkResult};
use crate::procnet::parse_proc_net_dev;
use crate::route::{gateways_by_iface, parse_proc_net_route};
use crate::sysfs::SysfsReader;
use netfusion_core::{AdapterInfo, InterfaceCounters};
use std::collections::BTreeMap;
use std::fs;

pub trait NetworkProvider: Send {
    /// Currently present adapters (USB adapters disappear when unplugged).
    fn adapters(&mut self) -> NetworkResult<Vec<AdapterInfo>>;
    /// Raw kernel counters per interface name.
    fn counters(&mut self) -> NetworkResult<BTreeMap<String, InterfaceCounters>>;
    /// `true` for simulated providers (demo mode).
    fn is_simulated(&self) -> bool {
        false
    }
}

/// Real data from the running kernel.
pub struct LinuxNetworkProvider {
    sysfs: SysfsReader,
    proc_net_dev: String,
    proc_net_route: String,
}

impl Default for LinuxNetworkProvider {
    fn default() -> Self {
        Self { sysfs: SysfsReader::default(), proc_net_dev: "/proc/net/dev".into(), proc_net_route: "/proc/net/route".into() }
    }
}

impl LinuxNetworkProvider {
    pub fn new() -> Self {
        Self::default()
    }
}

fn read(path: &str) -> NetworkResult<String> {
    fs::read_to_string(path).map_err(|e| NetworkError::Io { path: path.to_string(), source: e })
}

impl NetworkProvider for LinuxNetworkProvider {
    fn adapters(&mut self) -> NetworkResult<Vec<AdapterInfo>> {
        let gateways = gateways_by_iface(&parse_proc_net_route(&read(&self.proc_net_route)?)?);
        // IPv4 addresses via getifaddrs (native libc call through the `if-addrs` crate).
        let mut ips: BTreeMap<String, Vec<String>> = BTreeMap::new();
        if let Ok(list) = if_addrs::get_if_addrs() {
            for i in list {
                if let if_addrs::IfAddr::V4(v4) = i.addr {
                    ips.entry(i.name).or_default().push(v4.ip.to_string());
                }
            }
        }
        let mut out: Vec<AdapterInfo> = self
            .sysfs
            .interface_names()
            .into_iter()
            .map(|n| {
                let mut a = self.sysfs.read_adapter(&n);
                a.ipv4 = ips.remove(&n).unwrap_or_default();
                a.gateway = gateways.get(&n).map(|g| g.to_string());
                a
            })
            .collect();
        out.sort_by_key(|a| (kind_rank(a.kind), a.name.clone()));
        Ok(out)
    }

    fn counters(&mut self) -> NetworkResult<BTreeMap<String, InterfaceCounters>> {
        parse_proc_net_dev(&read(&self.proc_net_dev)?)
    }
}

fn kind_rank(k: netfusion_core::AdapterKind) -> u8 {
    use netfusion_core::AdapterKind::*;
    match k {
        Wifi => 0,
        Ethernet => 1,
        Other => 2,
        Virtual => 3,
        Loopback => 4,
    }
}

/// Scriptable provider for tests: set the adapters and counters you want the next tick to see.
#[derive(Default, Clone)]
pub struct MockNetworkProvider {
    pub adapters: Vec<AdapterInfo>,
    pub counters: BTreeMap<String, InterfaceCounters>,
    pub fail: bool,
}

impl NetworkProvider for MockNetworkProvider {
    fn adapters(&mut self) -> NetworkResult<Vec<AdapterInfo>> {
        if self.fail {
            return Err(NetworkError::Provider("mock failure".into()));
        }
        Ok(self.adapters.clone())
    }
    fn counters(&mut self) -> NetworkResult<BTreeMap<String, InterfaceCounters>> {
        if self.fail {
            return Err(NetworkError::Provider("mock failure".into()));
        }
        Ok(self.counters.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Smoke test against the machine the tests run on: must not fail and must contain `lo`.
    #[test]
    fn linux_provider_reads_this_machine() {
        let mut p = LinuxNetworkProvider::new();
        let counters = p.counters().expect("/proc/net/dev readable");
        assert!(counters.contains_key("lo"));
        let adapters = p.adapters().expect("sysfs readable");
        let lo = adapters.iter().find(|a| a.name == "lo").expect("lo present");
        assert_eq!(lo.kind, netfusion_core::AdapterKind::Loopback);
        assert!(lo.ipv4.iter().any(|ip| ip == "127.0.0.1"));
    }
}
