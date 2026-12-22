//! Build a [`Plan`] for a [`RoutingConfig`].
//!
//! How each mode is realised with standard Linux routing (all reversible, all in NetFusion-owned
//! tables / priorities / metrics, never touching NetworkManager's own routes):
//!
//! | mode | main-table default route(s) |
//! |------|-----------------------------|
//! | Single | one route, metric 50, via the Primary adapter |
//! | Failover | one route per adapter, metrics 50, 60, 70 … in role/priority order — the kernel uses the lowest *reachable*; unhealthy adapters are dropped on re-plan |
//! | Load balancing | one ECMP route with equal-weight next hops, L3+L4 hashing so *connections* spread |
//! | Weighted | same, with each adapter's configured weight |
//! | Bonded | refused: needs a remote aggregation server (see docs/BONDING.md) |

use crate::error::{RoutingError, RoutingResult};
use crate::ops::*;
use netfusion_core::{ConnectionMode, RoutingConfig};
use std::net::Ipv4Addr;

/// Live facts about one adapter, gathered by the caller from the kernel/NetworkManager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UplinkState {
    pub name: String,
    pub ipv4: Ipv4Addr,
    pub gateway: Ipv4Addr,
    /// Result of the health monitor (`true` = internet reachable through it).
    pub healthy: bool,
}

pub struct PlanInput<'a> {
    pub cfg: &'a RoutingConfig,
    pub uplinks: &'a [UplinkState],
    /// Numeric user id owning the applications (used for the systemd user-scope cgroup path).
    pub uid: u32,
    /// `app_id`s whose `netfusion-<id>.scope` cgroup exists *right now*. nftables refuses a cgroup rule
    /// for a cgroup that does not exist, so rules are only generated for running scopes.
    pub active_scopes: &'a [String],
}

/// cgroup path of the transient scope `systemd-run --user --scope --unit=netfusion-<id>` creates.
pub fn app_cgroup_path(uid: u32, app_id: &str) -> String {
    format!("user.slice/user-{uid}.slice/user@{uid}.service/app.slice/netfusion-{app_id}.scope")
}

pub fn build_plan(input: PlanInput<'_>) -> RoutingResult<Plan> {
    let cfg = input.cfg;
    let errs = cfg.validate_all();
    if !errs.is_empty() {
        return Err(RoutingError::InvalidConfig(errs));
    }
    if cfg.mode == ConnectionMode::Bonded {
        return Err(RoutingError::BondingUnavailable(
            "true single-stream bonding needs a remote aggregation server and a tunnel client, which this release does not ship (see docs/BONDING.md). Use Load balancing for aggregate bandwidth across many connections.".into(),
        ));
    }

    let mut warnings = Vec::new();
    // Active adapters in role/priority order, joined with live state.
    let mut usable: Vec<(&netfusion_core::AdapterPolicy, &UplinkState)> = Vec::new();
    for p in cfg.active_adapters() {
        match input.uplinks.iter().find(|u| u.name == p.adapter) {
            Some(u) => usable.push((p, u)),
            None => warnings.push(format!("{}: no IPv4 address/gateway right now — skipped", p.adapter)),
        }
    }
    if usable.is_empty() {
        return Err(RoutingError::NoUsableUplink);
    }

    // Health-aware selection for the main table (tables for every present adapter are always created).
    let mut routed: Vec<(&netfusion_core::AdapterPolicy, &UplinkState)> = usable.clone();
    if cfg.auto_failover {
        let healthy: Vec<_> = usable.iter().filter(|(_, u)| u.healthy).cloned().collect();
        if healthy.is_empty() {
            warnings.push("no connection currently passes the health check — keeping all of them".into());
        } else {
            for (p, u) in &usable {
                if !u.healthy {
                    warnings.push(format!("{}: failed its health check — excluded from the default route until it recovers", p.adapter));
                    let _ = u;
                }
            }
            routed = healthy;
        }
    }

    let mut ops: Vec<Op> = Vec::new();

    // 1. per-adapter tables + source rules (stable index = position in the sorted config list)
    let mut names: Vec<&str> = cfg.adapters.iter().map(|a| a.adapter.as_str()).collect();
    names.sort_unstable();
    let index_of = |n: &str| names.iter().position(|x| *x == n).unwrap_or(0) as u32;
    for (p, u) in &usable {
        let i = index_of(&p.adapter);
        ops.push(Op::TableDefault { table: NF_TABLE_BASE + i, gateway: u.gateway, dev: p.adapter.clone() });
        ops.push(Op::RuleFrom { prio: NF_PRIO_BASE + i, from: u.ipv4, table: NF_TABLE_BASE + i });
    }

    // 2. main-table default route(s)
    match cfg.mode {
        ConnectionMode::Single => {
            let (p, u) = routed.iter().find(|(p, _)| p.role == netfusion_core::AdapterRole::Primary).or(routed.first()).copied().unwrap();
            if p.role == netfusion_core::AdapterRole::Primary && !routed.iter().any(|(q, _)| q.adapter == p.adapter) {
                warnings.push(format!("primary adapter {} is not available", p.adapter));
            }
            ops.push(Op::MainDefault { metric: NF_METRIC_MIN, nexthops: vec![NextHop { gateway: u.gateway, dev: p.adapter.clone(), weight: 1 }] });
        }
        ConnectionMode::Failover => {
            for (rank, (p, u)) in routed.iter().enumerate() {
                let metric = (NF_METRIC_MIN + 10 * rank as u32).min(NF_METRIC_MAX);
                ops.push(Op::MainDefault { metric, nexthops: vec![NextHop { gateway: u.gateway, dev: p.adapter.clone(), weight: 1 }] });
            }
        }
        ConnectionMode::LoadBalance | ConnectionMode::WeightedLoadBalance => {
            let weighted = cfg.mode == ConnectionMode::WeightedLoadBalance;
            let nexthops: Vec<NextHop> = routed.iter().map(|(p, u)| NextHop { gateway: u.gateway, dev: p.adapter.clone(), weight: if weighted { p.weight } else { 1 } }).collect();
            if nexthops.len() == 1 {
                warnings.push("only one connection is usable, so there is nothing to balance right now".into());
            } else {
                // Hash on L3+L4 so different TCP connections to the same server can take different links.
                ops.push(Op::MultipathHashPolicy { value: 1 });
            }
            ops.push(Op::MainDefault { metric: NF_METRIC_MIN, nexthops });
        }
        ConnectionMode::Bonded => unreachable!("rejected above"),
    }

    // 3. optional egress limits
    for (p, _) in &usable {
        if let Some(m) = p.max_bandwidth_mbps {
            ops.push(Op::EgressLimit { dev: p.adapter.clone(), mbit: m });
        }
    }

    // 4. per-application preferences (new connections of processes started inside the app's scope)
    let mut app_rules = Vec::new();
    let mut masq = Vec::new();
    for (k, pref) in cfg.app_preferences.iter().enumerate() {
        if !input.active_scopes.iter().any(|s| s == &pref.app_id) {
            warnings.push(format!("{}: not running inside its NetFusion scope — start it with 'Launch with preferred connection' for the rule to apply", pref.app_id));
            continue;
        }
        let Some((p, _)) = usable.iter().find(|(p, _)| p.adapter == pref.adapter) else {
            warnings.push(format!("{}: preferred adapter {} is not available — application keeps default routing", pref.app_id, pref.adapter));
            continue;
        };
        let mark = NF_MARK_BASE + 1 + k as u32;
        let i = index_of(&p.adapter);
        app_rules.push(AppRule { cgroup_path: app_cgroup_path(input.uid, &pref.app_id), mark });
        masq.push(MasqRule { mark, dev: p.adapter.clone() });
        ops.push(Op::RuleFwmark { prio: NF_PRIO_BASE + 100 + k as u32, mark, table: NF_TABLE_BASE + i });
    }
    if !app_rules.is_empty() {
        ops.push(Op::NftTable { app_rules, masq });
    }

    let plan = Plan { mode: Some(cfg.mode), ops, warnings };
    plan.validate()?;
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use netfusion_core::{AdapterPolicy, AdapterRole, AppRoutePreference};

    fn up(name: &str, i: u8, healthy: bool) -> UplinkState {
        UplinkState { name: name.into(), ipv4: format!("192.168.{i}.20").parse().unwrap(), gateway: format!("192.168.{i}.1").parse().unwrap(), healthy }
    }

    fn pol(name: &str, role: AdapterRole, prio: u32, weight: u32) -> AdapterPolicy {
        AdapterPolicy { role, priority: prio, weight, ..AdapterPolicy::new(name) }
    }

    fn cfg(mode: ConnectionMode) -> RoutingConfig {
        RoutingConfig { mode, adapters: vec![pol("wlan0", AdapterRole::Primary, 1, 5), pol("wlan1", AdapterRole::Secondary, 2, 3), pol("wlan2", AdapterRole::Backup, 3, 1)], ..Default::default() }
    }

    fn all_up() -> Vec<UplinkState> {
        vec![up("wlan0", 0, true), up("wlan1", 1, true), up("wlan2", 2, true)]
    }

    fn cmds(p: &Plan) -> Vec<String> {
        p.preview()
    }

    #[test]
    fn single_mode_uses_only_the_primary() {
        let c = cfg(ConnectionMode::Single);
        let p = build_plan(PlanInput { cfg: &c, uplinks: &all_up(), uid: 1000, active_scopes: &[] }).unwrap();
        let v = cmds(&p);
        assert!(v.contains(&"ip -4 route replace default via 192.168.0.1 dev wlan0 metric 50".to_string()));
        assert_eq!(v.iter().filter(|s| s.contains("metric")).count(), 1);
        // per-adapter source rules exist for all three so replies stay on the right link
        assert_eq!(v.iter().filter(|s| s.contains("rule add from")).count(), 3);
    }

    #[test]
    fn failover_orders_by_role_and_priority() {
        let c = cfg(ConnectionMode::Failover);
        let p = build_plan(PlanInput { cfg: &c, uplinks: &all_up(), uid: 1000, active_scopes: &[] }).unwrap();
        let v = cmds(&p);
        assert!(v.contains(&"ip -4 route replace default via 192.168.0.1 dev wlan0 metric 50".to_string()));
        assert!(v.contains(&"ip -4 route replace default via 192.168.1.1 dev wlan1 metric 60".to_string()));
        assert!(v.contains(&"ip -4 route replace default via 192.168.2.1 dev wlan2 metric 70".to_string()));
    }

    #[test]
    fn failover_drops_unhealthy_primary_and_recovers() {
        let c = cfg(ConnectionMode::Failover);
        let mut up_ = all_up();
        up_[0].healthy = false;
        let p = build_plan(PlanInput { cfg: &c, uplinks: &up_, uid: 1000, active_scopes: &[] }).unwrap();
        let v = cmds(&p);
        assert!(!v.iter().any(|s| s.contains("dev wlan0 metric")));
        assert!(v.contains(&"ip -4 route replace default via 192.168.1.1 dev wlan1 metric 50".to_string()));
        assert!(p.warnings.iter().any(|w| w.contains("wlan0")));
        // recovery: healthy again → back to the original plan
        up_[0].healthy = true;
        let p2 = build_plan(PlanInput { cfg: &c, uplinks: &up_, uid: 1000, active_scopes: &[] }).unwrap();
        assert!(cmds(&p2).contains(&"ip -4 route replace default via 192.168.0.1 dev wlan0 metric 50".to_string()));
    }

    #[test]
    fn auto_failover_off_ignores_health() {
        let mut c = cfg(ConnectionMode::Failover);
        c.auto_failover = false;
        let mut u = all_up();
        u[0].healthy = false;
        let p = build_plan(PlanInput { cfg: &c, uplinks: &u, uid: 1000, active_scopes: &[] }).unwrap();
        assert!(cmds(&p).iter().any(|s| s.contains("dev wlan0 metric 50")));
    }

    #[test]
    fn load_balance_is_equal_weight_multipath_with_l4_hashing() {
        let c = cfg(ConnectionMode::LoadBalance);
        let p = build_plan(PlanInput { cfg: &c, uplinks: &all_up(), uid: 1000, active_scopes: &[] }).unwrap();
        let v = cmds(&p);
        assert!(v.contains(&"sysctl -w net.ipv4.fib_multipath_hash_policy=1".to_string()));
        let mp = v.iter().find(|s| s.contains("nexthop")).unwrap();
        assert_eq!(mp.matches("weight 1").count(), 3);
    }

    #[test]
    fn weighted_uses_configured_weights() {
        let c = cfg(ConnectionMode::WeightedLoadBalance);
        let p = build_plan(PlanInput { cfg: &c, uplinks: &all_up(), uid: 1000, active_scopes: &[] }).unwrap();
        let mp = cmds(&p).into_iter().find(|s| s.contains("nexthop")).unwrap();
        assert!(mp.contains("dev wlan0 weight 5"));
        assert!(mp.contains("dev wlan1 weight 3"));
        assert!(mp.contains("dev wlan2 weight 1"));
    }

    #[test]
    fn missing_adapter_is_skipped_with_a_warning_and_none_is_an_error() {
        let c = cfg(ConnectionMode::LoadBalance);
        let p = build_plan(PlanInput { cfg: &c, uplinks: &[up("wlan0", 0, true), up("wlan1", 1, true)], uid: 1000, active_scopes: &[] }).unwrap();
        assert!(p.warnings.iter().any(|w| w.contains("wlan2")));
        assert_eq!(build_plan(PlanInput { cfg: &c, uplinks: &[], uid: 1000, active_scopes: &[] }).unwrap_err(), RoutingError::NoUsableUplink);
    }

    #[test]
    fn bonded_is_refused_honestly() {
        let mut c = cfg(ConnectionMode::Bonded);
        c.bonding = netfusion_core::BondingConfig { enabled: true, server_host: "agg.example.org".into(), server_port: 7000 };
        let e = build_plan(PlanInput { cfg: &c, uplinks: &all_up(), uid: 1000, active_scopes: &[] }).unwrap_err();
        assert!(matches!(e, RoutingError::BondingUnavailable(_)));
        assert!(e.to_string().contains("aggregation server"));
    }

    #[test]
    fn invalid_config_is_reported_in_full() {
        let mut c = cfg(ConnectionMode::Single);
        c.adapters[1].role = AdapterRole::Primary; // two primaries
        let e = build_plan(PlanInput { cfg: &c, uplinks: &all_up(), uid: 1000, active_scopes: &[] }).unwrap_err();
        assert!(matches!(e, RoutingError::InvalidConfig(_)));
    }

    #[test]
    fn app_preference_creates_cgroup_mark_rule_and_masquerade() {
        let mut c = cfg(ConnectionMode::LoadBalance);
        c.app_preferences.push(AppRoutePreference { app_id: "steam".into(), exe_path: "/usr/games/steam".into(), adapter: "wlan2".into() });
        let p = build_plan(PlanInput { cfg: &c, uplinks: &all_up(), uid: 1000, active_scopes: &["steam".to_string()] }).unwrap();
        let v = cmds(&p).join("\n");
        assert!(v.contains("ip -4 rule add fwmark 0x4e460001 lookup 4202 priority 11100"), "{v}");
        assert!(v.contains("netfusion-steam.scope\" meta mark set 0x4e460001"));
        assert!(v.contains("oifname \"wlan2\" masquerade"));
        p.validate().unwrap();
    }

    #[test]
    fn app_preference_without_a_running_scope_is_skipped_with_guidance() {
        let mut c = cfg(ConnectionMode::LoadBalance);
        c.app_preferences.push(AppRoutePreference { app_id: "steam".into(), exe_path: "/usr/games/steam".into(), adapter: "wlan2".into() });
        let p = build_plan(PlanInput { cfg: &c, uplinks: &all_up(), uid: 1000, active_scopes: &[] }).unwrap();
        assert!(!p.ops.iter().any(|o| matches!(o, Op::NftTable { .. } | Op::RuleFwmark { .. })));
        assert!(p.warnings.iter().any(|w| w.contains("steam") && w.contains("Launch with preferred connection")));
    }

    #[test]
    fn every_generated_op_has_an_inverse_except_sysctl() {
        let mut c = cfg(ConnectionMode::WeightedLoadBalance);
        c.adapters[0].max_bandwidth_mbps = Some(50);
        c.app_preferences.push(AppRoutePreference { app_id: "chrome".into(), exe_path: "/usr/bin/google-chrome".into(), adapter: "wlan0".into() });
        let p = build_plan(PlanInput { cfg: &c, uplinks: &all_up(), uid: 1000, active_scopes: &["chrome".to_string()] }).unwrap();
        for op in &p.ops {
            if !matches!(op, Op::MultipathHashPolicy { .. }) {
                assert!(op.inverse().is_some(), "{op:?}");
            }
        }
        assert!(cmds(&p).iter().any(|s| s.starts_with("tc qdisc replace dev wlan0 root tbf rate 50mbit")));
    }

    #[test]
    fn plans_never_touch_main_table_ids_or_system_priorities() {
        for mode in [ConnectionMode::Single, ConnectionMode::Failover, ConnectionMode::LoadBalance, ConnectionMode::WeightedLoadBalance] {
            let c = cfg(mode);
            let p = build_plan(PlanInput { cfg: &c, uplinks: &all_up(), uid: 1000, active_scopes: &[] }).unwrap();
            for op in &p.ops {
                match op {
                    Op::TableDefault { table, .. } | Op::RuleFrom { table, .. } | Op::RuleFwmark { table, .. } => assert!(*table >= 4200),
                    _ => {}
                }
                if let Op::RuleFrom { prio, .. } | Op::RuleFwmark { prio, .. } = op {
                    assert!((11000..12000).contains(prio));
                }
            }
        }
    }
}
