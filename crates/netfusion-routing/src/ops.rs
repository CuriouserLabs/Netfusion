use crate::error::{RoutingError, RoutingResult};
use netfusion_core::{is_valid_iface_name, ConnectionMode};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

/// Routing tables used by NetFusion: `NF_TABLE_BASE ..= NF_TABLE_BASE + 31`.
pub const NF_TABLE_BASE: u32 = 4200;
pub const NF_TABLE_COUNT: u32 = 32;
/// `ip rule` priorities used by NetFusion: `NF_PRIO_BASE ..= NF_PRIO_BASE + 999`.
pub const NF_PRIO_BASE: u32 = 11_000;
pub const NF_PRIO_COUNT: u32 = 1000;
/// Firewall marks used for per-application routing: `NF_MARK_BASE + 1 ..= NF_MARK_BASE + 255` ("NF" in ASCII).
pub const NF_MARK_BASE: u32 = 0x4e46_0000;
/// Metrics of the default routes NetFusion adds to the main table (NetworkManager uses ≥ 100).
pub const NF_METRIC_MIN: u32 = 50;
pub const NF_METRIC_MAX: u32 = 99;
/// The nftables table NetFusion owns completely; deleting it removes every NetFusion firewall rule.
pub const NFT_TABLE: &str = "netfusion";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextHop {
    pub gateway: Ipv4Addr,
    pub dev: String,
    pub weight: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRule {
    /// cgroup v2 path relative to the root, e.g. `user.slice/user-1000.slice/user@1000.service/app.slice/netfusion-chrome.scope`.
    pub cgroup_path: String,
    pub mark: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasqRule {
    pub mark: u32,
    pub dev: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum Op {
    /// Default route of a private per-adapter table (used by source-based and mark-based rules).
    TableDefault { table: u32, gateway: Ipv4Addr, dev: String },
    /// Traffic *from* this local address uses the adapter's own table (keeps replies on the right link).
    RuleFrom { prio: u32, from: Ipv4Addr, table: u32 },
    /// Packets with this firewall mark use the adapter's table (per-application routing).
    RuleFwmark { prio: u32, mark: u32, table: u32 },
    /// Default route in the main table. One next hop = plain route, several = ECMP multipath.
    MainDefault { metric: u32, nexthops: Vec<NextHop> },
    /// `net.ipv4.fib_multipath_hash_policy`: 0 = L3, 1 = L3+L4 (spreads connections between the same two hosts).
    MultipathHashPolicy { value: u8 },
    /// Egress rate limit (token bucket). Download shaping would need an IFB device and is not done.
    EgressLimit { dev: String, mbit: u32 },
    /// The `inet netfusion` table: cgroup → mark rules and masquerade for marked traffic.
    NftTable { app_rules: Vec<AppRule>, masq: Vec<MasqRule> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Program {
    Ip,
    Nft,
    Tc,
    Sysctl,
}

impl Program {
    pub fn name(self) -> &'static str {
        match self {
            Program::Ip => "ip",
            Program::Nft => "nft",
            Program::Tc => "tc",
            Program::Sysctl => "sysctl",
        }
    }
    /// Absolute path candidates; the helper never searches `$PATH`.
    pub fn candidates(self) -> &'static [&'static str] {
        match self {
            Program::Ip => &["/usr/sbin/ip", "/sbin/ip", "/usr/bin/ip", "/bin/ip"],
            Program::Nft => &["/usr/sbin/nft", "/sbin/nft", "/usr/bin/nft"],
            Program::Tc => &["/usr/sbin/tc", "/sbin/tc", "/usr/bin/tc"],
            Program::Sysctl => &["/usr/sbin/sysctl", "/sbin/sysctl", "/usr/bin/sysctl"],
        }
    }
}

/// A program and an argument vector — executed directly with `execve`, never through a shell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandSpec {
    pub program: Program,
    pub args: Vec<String>,
    /// Data written to the program's stdin (used for `nft -f -`).
    pub stdin: Option<String>,
}

impl CommandSpec {
    pub fn new(program: Program, args: &[&str]) -> Self {
        Self { program, args: args.iter().map(|s| s.to_string()).collect(), stdin: None }
    }

    pub fn display(&self) -> String {
        let mut s = format!("{} {}", self.program.name(), self.args.join(" "));
        if let Some(stdin) = &self.stdin {
            s.push_str(" <<'EOF'\n");
            s.push_str(stdin.trim_end());
            s.push_str("\nEOF");
        }
        s
    }
}

fn unsafe_(msg: impl Into<String>) -> RoutingError {
    RoutingError::Unsafe(msg.into())
}

fn check_dev(dev: &str) -> RoutingResult<()> {
    if is_valid_iface_name(dev) {
        Ok(())
    } else {
        Err(unsafe_(format!("'{dev}' is not an acceptable interface name")))
    }
}

fn check_table(t: u32) -> RoutingResult<()> {
    if (NF_TABLE_BASE..NF_TABLE_BASE + NF_TABLE_COUNT).contains(&t) {
        Ok(())
    } else {
        Err(unsafe_(format!("routing table {t} is outside NetFusion's range")))
    }
}

fn check_prio(p: u32) -> RoutingResult<()> {
    if (NF_PRIO_BASE..NF_PRIO_BASE + NF_PRIO_COUNT).contains(&p) {
        Ok(())
    } else {
        Err(unsafe_(format!("rule priority {p} is outside NetFusion's range")))
    }
}

fn check_mark(m: u32) -> RoutingResult<()> {
    if m > NF_MARK_BASE && m <= NF_MARK_BASE + 255 {
        Ok(())
    } else {
        Err(unsafe_(format!("firewall mark {m:#x} is outside NetFusion's range")))
    }
}

fn check_ip(ip: Ipv4Addr, what: &str) -> RoutingResult<()> {
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() || ip.is_broadcast() {
        Err(unsafe_(format!("{what} {ip} is not a usable unicast address")))
    } else {
        Ok(())
    }
}

/// A cgroup v2 path: 1–10 components of `[A-Za-z0-9_.@:-]`, no empty components, no `..`.
pub fn check_cgroup_path(p: &str) -> RoutingResult<usize> {
    let comps: Vec<&str> = p.split('/').collect();
    if p.len() > 256 || comps.is_empty() || comps.len() > 10 {
        return Err(unsafe_("cgroup path has an unacceptable length"));
    }
    for c in &comps {
        let ok = !c.is_empty() && *c != "." && *c != ".." && c.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '@' | ':' | '-'));
        if !ok {
            return Err(unsafe_(format!("cgroup path component '{c}' is not acceptable")));
        }
    }
    Ok(comps.len())
}

impl Op {
    pub fn validate(&self) -> RoutingResult<()> {
        match self {
            Op::TableDefault { table, gateway, dev } => {
                check_table(*table)?;
                check_ip(*gateway, "gateway")?;
                check_dev(dev)
            }
            Op::RuleFrom { prio, from, table } => {
                check_prio(*prio)?;
                check_table(*table)?;
                check_ip(*from, "source address")
            }
            Op::RuleFwmark { prio, mark, table } => {
                check_prio(*prio)?;
                check_mark(*mark)?;
                check_table(*table)
            }
            Op::MainDefault { metric, nexthops } => {
                if !(NF_METRIC_MIN..=NF_METRIC_MAX).contains(metric) {
                    return Err(unsafe_(format!("metric {metric} is outside NetFusion's range {NF_METRIC_MIN}-{NF_METRIC_MAX}")));
                }
                if nexthops.is_empty() || nexthops.len() > 8 {
                    return Err(unsafe_("a default route needs between 1 and 8 next hops"));
                }
                for h in nexthops {
                    check_ip(h.gateway, "gateway")?;
                    check_dev(&h.dev)?;
                    if !(1..=256).contains(&h.weight) {
                        return Err(unsafe_(format!("next-hop weight {} is outside 1-256", h.weight)));
                    }
                }
                Ok(())
            }
            Op::MultipathHashPolicy { value } => {
                if *value <= 2 {
                    Ok(())
                } else {
                    Err(unsafe_("fib_multipath_hash_policy must be 0, 1 or 2"))
                }
            }
            Op::EgressLimit { dev, mbit } => {
                check_dev(dev)?;
                if (1..=100_000).contains(mbit) {
                    Ok(())
                } else {
                    Err(unsafe_("egress limit must be between 1 and 100000 Mbit/s"))
                }
            }
            Op::NftTable { app_rules, masq } => {
                if app_rules.len() > 64 || masq.len() > 64 {
                    return Err(unsafe_("too many firewall rules"));
                }
                for r in app_rules {
                    check_cgroup_path(&r.cgroup_path)?;
                    check_mark(r.mark)?;
                }
                for m in masq {
                    check_mark(m.mark)?;
                    check_dev(&m.dev)?;
                }
                Ok(())
            }
        }
    }

    /// The command that performs this operation. Call [`Op::validate`] first.
    pub fn to_command(&self) -> CommandSpec {
        use Program::*;
        match self {
            Op::TableDefault { table, gateway, dev } => CommandSpec::new(Ip, &["-4", "route", "replace", "default", "via", &gateway.to_string(), "dev", dev, "table", &table.to_string()]),
            Op::RuleFrom { prio, from, table } => CommandSpec::new(Ip, &["-4", "rule", "add", "from", &format!("{from}/32"), "lookup", &table.to_string(), "priority", &prio.to_string()]),
            Op::RuleFwmark { prio, mark, table } => CommandSpec::new(Ip, &["-4", "rule", "add", "fwmark", &format!("{mark:#x}"), "lookup", &table.to_string(), "priority", &prio.to_string()]),
            Op::MainDefault { metric, nexthops } => {
                if nexthops.len() == 1 {
                    let h = &nexthops[0];
                    CommandSpec::new(Ip, &["-4", "route", "replace", "default", "via", &h.gateway.to_string(), "dev", &h.dev, "metric", &metric.to_string()])
                } else {
                    let mut a: Vec<String> = ["-4", "route", "replace", "default", "metric"].iter().map(|s| s.to_string()).collect();
                    a.push(metric.to_string());
                    for h in nexthops {
                        a.extend(["nexthop", "via", &h.gateway.to_string(), "dev", &h.dev, "weight", &h.weight.to_string()].map(String::from));
                    }
                    CommandSpec { program: Ip, args: a, stdin: None }
                }
            }
            Op::MultipathHashPolicy { value } => CommandSpec::new(Sysctl, &["-w", &format!("net.ipv4.fib_multipath_hash_policy={value}")]),
            Op::EgressLimit { dev, mbit } => {
                let burst = (u64::from(*mbit) * 1250).max(32_768);
                CommandSpec::new(Tc, &["qdisc", "replace", "dev", dev, "root", "tbf", "rate", &format!("{mbit}mbit"), "burst", &burst.to_string(), "latency", "50ms"])
            }
            Op::NftTable { app_rules, masq } => {
                let mut s = format!(
                    "add table inet {t}\nflush table inet {t}\n\
                     add chain inet {t} output {{ type route hook output priority -150; policy accept; }}\n\
                     add chain inet {t} postrouting {{ type nat hook postrouting priority 100; policy accept; }}\n",
                    t = NFT_TABLE
                );
                for r in app_rules {
                    let level = r.cgroup_path.split('/').count();
                    s.push_str(&format!("add rule inet {NFT_TABLE} output socket cgroupv2 level {level} \"{}\" meta mark set {:#x}\n", r.cgroup_path, r.mark));
                }
                for m in masq {
                    s.push_str(&format!("add rule inet {NFT_TABLE} postrouting meta mark {:#x} oifname \"{}\" masquerade\n", m.mark, m.dev));
                }
                CommandSpec { program: Nft, args: vec!["-f".into(), "-".into()], stdin: Some(s) }
            }
        }
    }

    /// The command that undoes this operation, when it is statically known.
    /// (`MultipathHashPolicy` is special: the executor reads the previous value first.)
    pub fn inverse(&self) -> Option<CommandSpec> {
        use Program::*;
        match self {
            Op::TableDefault { table, .. } => Some(CommandSpec::new(Ip, &["-4", "route", "flush", "table", &table.to_string()])),
            Op::RuleFrom { prio, .. } | Op::RuleFwmark { prio, .. } => Some(CommandSpec::new(Ip, &["-4", "rule", "del", "priority", &prio.to_string()])),
            Op::MainDefault { metric, .. } => Some(CommandSpec::new(Ip, &["-4", "route", "del", "default", "metric", &metric.to_string()])),
            Op::EgressLimit { dev, .. } => Some(CommandSpec::new(Tc, &["qdisc", "del", "dev", dev, "root"])),
            Op::NftTable { .. } => Some(CommandSpec::new(Nft, &["delete", "table", "inet", NFT_TABLE])),
            Op::MultipathHashPolicy { .. } => None,
        }
    }
}

/// An ordered list of operations plus human-readable context for the GUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Plan {
    pub mode: Option<ConnectionMode>,
    pub ops: Vec<Op>,
    /// Things the user should know (skipped adapters, caveats).
    pub warnings: Vec<String>,
}

impl Plan {
    pub fn validate(&self) -> RoutingResult<()> {
        if self.ops.len() > 512 {
            return Err(unsafe_("plan is unreasonably large"));
        }
        self.ops.iter().try_for_each(Op::validate)
    }

    pub fn commands(&self) -> Vec<CommandSpec> {
        self.ops.iter().map(Op::to_command).collect()
    }

    /// Lines for the GUI's "what will happen" preview.
    pub fn preview(&self) -> Vec<String> {
        self.commands().iter().map(CommandSpec::display).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    #[test]
    fn commands_are_exact_and_inverses_exist() {
        let op = Op::TableDefault { table: 4200, gateway: ip("192.168.0.1"), dev: "wlan0".into() };
        assert_eq!(op.to_command().display(), "ip -4 route replace default via 192.168.0.1 dev wlan0 table 4200");
        assert_eq!(op.inverse().unwrap().display(), "ip -4 route flush table 4200");
        let r = Op::RuleFrom { prio: 11000, from: ip("192.168.0.20"), table: 4200 };
        assert_eq!(r.to_command().display(), "ip -4 rule add from 192.168.0.20/32 lookup 4200 priority 11000");
        assert_eq!(r.inverse().unwrap().display(), "ip -4 rule del priority 11000");
        let m = Op::RuleFwmark { prio: 11100, mark: NF_MARK_BASE + 1, table: 4201 };
        assert_eq!(m.to_command().display(), "ip -4 rule add fwmark 0x4e460001 lookup 4201 priority 11100");
    }

    #[test]
    fn multipath_command() {
        let op = Op::MainDefault {
            metric: 50,
            nexthops: vec![NextHop { gateway: ip("192.168.0.1"), dev: "wlan0".into(), weight: 3 }, NextHop { gateway: ip("192.168.1.1"), dev: "wlan1".into(), weight: 1 }],
        };
        assert_eq!(op.to_command().display(), "ip -4 route replace default metric 50 nexthop via 192.168.0.1 dev wlan0 weight 3 nexthop via 192.168.1.1 dev wlan1 weight 1");
        assert_eq!(op.inverse().unwrap().display(), "ip -4 route del default metric 50");
    }

    #[test]
    fn nft_script_is_generated_from_typed_fields() {
        let op = Op::NftTable {
            app_rules: vec![AppRule { cgroup_path: "user.slice/user-1000.slice/user@1000.service/app.slice/netfusion-chrome.scope".into(), mark: NF_MARK_BASE + 1 }],
            masq: vec![MasqRule { mark: NF_MARK_BASE + 1, dev: "wlan1".into() }],
        };
        op.validate().unwrap();
        let c = op.to_command();
        let s = c.stdin.unwrap();
        assert!(s.contains("socket cgroupv2 level 5 \"user.slice/user-1000.slice/user@1000.service/app.slice/netfusion-chrome.scope\" meta mark set 0x4e460001"));
        assert!(s.contains("meta mark 0x4e460001 oifname \"wlan1\" masquerade"));
        assert_eq!(op.inverse().unwrap().display(), "nft delete table inet netfusion");
    }

    #[test]
    fn validation_rejects_anything_outside_the_namespace() {
        let bad: Vec<Op> = vec![
            Op::TableDefault { table: 254, gateway: ip("10.0.0.1"), dev: "wlan0".into() }, // main table!
            Op::TableDefault { table: 4200, gateway: ip("10.0.0.1"), dev: "wlan0; reboot".into() },
            Op::TableDefault { table: 4200, gateway: ip("0.0.0.0"), dev: "wlan0".into() },
            Op::RuleFrom { prio: 0, from: ip("10.0.0.2"), table: 4200 }, // would shadow the local table
            Op::RuleFrom { prio: 32766, from: ip("10.0.0.2"), table: 4200 },
            Op::RuleFwmark { prio: 11000, mark: 1, table: 4200 },
            Op::MainDefault { metric: 0, nexthops: vec![NextHop { gateway: ip("10.0.0.1"), dev: "a".into(), weight: 1 }] },
            Op::MainDefault { metric: 600, nexthops: vec![NextHop { gateway: ip("10.0.0.1"), dev: "a".into(), weight: 1 }] },
            Op::MainDefault { metric: 50, nexthops: vec![] },
            Op::MainDefault { metric: 50, nexthops: vec![NextHop { gateway: ip("10.0.0.1"), dev: "a".into(), weight: 0 }] },
            Op::MultipathHashPolicy { value: 9 },
            Op::EgressLimit { dev: "-x".into(), mbit: 10 },
            Op::EgressLimit { dev: "wlan0".into(), mbit: 0 },
            Op::NftTable { app_rules: vec![AppRule { cgroup_path: "a/../../b".into(), mark: NF_MARK_BASE + 1 }], masq: vec![] },
            Op::NftTable { app_rules: vec![AppRule { cgroup_path: "a\" accept; flush ruleset; \"".into(), mark: NF_MARK_BASE + 1 }], masq: vec![] },
            Op::NftTable { app_rules: vec![], masq: vec![MasqRule { mark: NF_MARK_BASE + 1, dev: "wlan1\" drop".into() }] },
        ];
        for op in bad {
            assert!(op.validate().is_err(), "should be rejected: {op:?}");
        }
    }

    #[test]
    fn plan_json_round_trip_and_revalidation() {
        let p = Plan {
            mode: Some(ConnectionMode::Single),
            ops: vec![Op::MainDefault { metric: 50, nexthops: vec![NextHop { gateway: ip("10.0.0.1"), dev: "eth0".into(), weight: 1 }] }],
            warnings: vec![],
        };
        let j = serde_json::to_string(&p).unwrap();
        let back: Plan = serde_json::from_str(&j).unwrap();
        assert_eq!(back, p);
        back.validate().unwrap();
        // a hostile JSON document must fail validation even though it deserialises
        let evil = j.replace("eth0", "eth0 table 254");
        let evil: Plan = serde_json::from_str(&evil).unwrap();
        assert!(evil.validate().is_err());
        // unknown ops are rejected at parse time
        assert!(serde_json::from_str::<Plan>(r#"{"ops":[{"op":"RunShell","cmd":"id"}],"warnings":[]}"#).is_err());
    }

    #[test]
    fn cgroup_path_levels() {
        assert_eq!(check_cgroup_path("a/b/c").unwrap(), 3);
        assert!(check_cgroup_path("").is_err());
        assert!(check_cgroup_path("/abs").is_err());
        assert!(check_cgroup_path("a//b").is_err());
    }
}
