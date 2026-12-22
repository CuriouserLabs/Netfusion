//! Persistent configuration (TOML via Serde). Wi-Fi passwords are **never** part of the
//! configuration: they are handed straight to NetworkManager, which stores them.

use crate::error::{CoreError, CoreResult};
use crate::units::RateUnit;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

/// How traffic is distributed across the uplinks.
///
/// IMPORTANT: only [`ConnectionMode::Bonded`] can speed up a *single* TCP stream, and only with a
/// cooperating remote aggregation server. The others never exceed one link's speed per connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Hash)]
pub enum ConnectionMode {
    #[default]
    Single,
    LoadBalance,
    Failover,
    WeightedLoadBalance,
    Bonded,
}

impl ConnectionMode {
    pub const ALL: [ConnectionMode; 5] = [ConnectionMode::Single, ConnectionMode::Failover, ConnectionMode::LoadBalance, ConnectionMode::WeightedLoadBalance, ConnectionMode::Bonded];

    pub fn label(self) -> &'static str {
        match self {
            ConnectionMode::Single => "Single connection",
            ConnectionMode::LoadBalance => "Load balancing",
            ConnectionMode::Failover => "Failover",
            ConnectionMode::WeightedLoadBalance => "Weighted load balancing",
            ConnectionMode::Bonded => "Bonded connection (needs aggregation server)",
        }
    }

    /// One-line honest description for the GUI.
    pub fn description(self) -> &'static str {
        match self {
            ConnectionMode::Single => "All traffic uses the primary connection. Others stay connected but idle.",
            ConnectionMode::LoadBalance => {
                "New connections are spread across all selected links. Aggregate bandwidth across many connections/apps — a single download still tops out at one link's speed."
            }
            ConnectionMode::Failover => "Traffic uses the primary link; if it fails, the next link by priority takes over, and traffic returns when the primary recovers.",
            ConnectionMode::WeightedLoadBalance => "Like load balancing, but links receive connections in proportion to their weights. Still no single-stream speed-up.",
            ConnectionMode::Bonded => "True single-stream bonding: traffic is tunnelled through a remote aggregation server that you operate. Not available until a server is configured.",
        }
    }

    /// Does this mode only increase *aggregate* throughput across many flows?
    pub fn is_aggregate_only(self) -> bool {
        matches!(self, ConnectionMode::LoadBalance | ConnectionMode::WeightedLoadBalance)
    }

    pub fn requires_remote_server(self) -> bool {
        matches!(self, ConnectionMode::Bonded)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AdapterRole {
    #[default]
    Primary,
    Secondary,
    Backup,
    /// Connected but excluded from routing decisions.
    Unused,
}

impl AdapterRole {
    pub const ALL: [AdapterRole; 4] = [AdapterRole::Primary, AdapterRole::Secondary, AdapterRole::Backup, AdapterRole::Unused];
    pub fn label(self) -> &'static str {
        match self {
            AdapterRole::Primary => "Primary",
            AdapterRole::Secondary => "Secondary",
            AdapterRole::Backup => "Backup",
            AdapterRole::Unused => "Unused",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdapterPolicy {
    pub adapter: String,
    #[serde(default)]
    pub friendly_name: Option<String>,
    #[serde(default)]
    pub role: AdapterRole,
    /// 1 = highest priority.
    #[serde(default = "default_priority")]
    pub priority: u32,
    /// 1..=100, used by weighted load balancing.
    #[serde(default = "default_weight")]
    pub weight: u32,
    /// Informational cap (Mbit/s). Enforced via `tc` only if the helper supports it.
    #[serde(default)]
    pub max_bandwidth_mbps: Option<u32>,
    #[serde(default = "yes")]
    pub auto_reconnect: bool,
}

fn default_priority() -> u32 {
    1
}
fn default_weight() -> u32 {
    1
}
fn yes() -> bool {
    true
}

impl AdapterPolicy {
    pub fn new(adapter: impl Into<String>) -> Self {
        Self { adapter: adapter.into(), friendly_name: None, role: AdapterRole::Secondary, priority: 1, weight: 1, max_bandwidth_mbps: None, auto_reconnect: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct BondingConfig {
    pub enabled: bool,
    pub server_host: String,
    pub server_port: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppRoutePreference {
    /// Stable machine id, `[a-z0-9._-]{1,48}`, e.g. `chrome`.
    pub app_id: String,
    /// Executable to launch inside the dedicated cgroup scope.
    pub exe_path: String,
    pub adapter: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingConfig {
    #[serde(default)]
    pub mode: ConnectionMode,
    #[serde(default)]
    pub adapters: Vec<AdapterPolicy>,
    #[serde(default = "yes")]
    pub auto_failover: bool,
    #[serde(default = "yes")]
    pub auto_recovery: bool,
    #[serde(default)]
    pub bonding: BondingConfig,
    #[serde(default)]
    pub app_preferences: Vec<AppRoutePreference>,
}

impl Default for RoutingConfig {
    fn default() -> Self {
        // Must agree with the serde defaults above: automatic failover and recovery are on by default.
        Self { mode: ConnectionMode::default(), adapters: Vec::new(), auto_failover: true, auto_recovery: true, bonding: BondingConfig::default(), app_preferences: Vec::new() }
    }
}

/// Valid Linux interface name: 1–15 chars, no `/`, whitespace or NUL; we are stricter and allow
/// only `[A-Za-z0-9_.-]` so a name can never be misread as a command-line option or shell syntax.
pub fn is_valid_iface_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 15 && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

pub fn is_valid_app_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 48 && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

impl RoutingConfig {
    /// Returns *all* validation problems (empty = valid) so the GUI can show them together.
    pub fn validate_all(&self) -> Vec<String> {
        let mut errs = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for a in &self.adapters {
            if !is_valid_iface_name(&a.adapter) {
                errs.push(format!("'{}' is not a valid interface name", a.adapter));
            }
            if !seen.insert(a.adapter.as_str()) {
                errs.push(format!("adapter '{}' is configured twice", a.adapter));
            }
            if !(1..=100).contains(&a.weight) {
                errs.push(format!("{}: weight must be between 1 and 100", a.adapter));
            }
            if a.priority == 0 {
                errs.push(format!("{}: priority must be 1 or higher", a.adapter));
            }
            if a.max_bandwidth_mbps == Some(0) {
                errs.push(format!("{}: maximum bandwidth must be above 0", a.adapter));
            }
        }
        let active: Vec<&AdapterPolicy> = self.adapters.iter().filter(|a| a.role != AdapterRole::Unused).collect();
        let primaries = active.iter().filter(|a| a.role == AdapterRole::Primary).count();
        match self.mode {
            ConnectionMode::Single => {
                if primaries != 1 {
                    errs.push("Single connection mode needs exactly one adapter with the Primary role".into());
                }
            }
            ConnectionMode::Failover => {
                if primaries != 1 {
                    errs.push("Failover mode needs exactly one Primary adapter".into());
                }
                if active.len() < 2 {
                    errs.push("Failover mode needs at least one Secondary or Backup adapter".into());
                }
            }
            ConnectionMode::LoadBalance | ConnectionMode::WeightedLoadBalance => {
                if active.len() < 2 {
                    errs.push("Load balancing needs at least two adapters that are not 'Unused'".into());
                }
            }
            ConnectionMode::Bonded => {
                if !self.bonding.enabled || self.bonding.server_host.trim().is_empty() || self.bonding.server_port == 0 {
                    errs.push("Bonded mode requires a configured remote aggregation server (host and port)".into());
                }
                if active.len() < 2 {
                    errs.push("Bonding needs at least two adapters that are not 'Unused'".into());
                }
            }
        }
        let mut ids = std::collections::BTreeSet::new();
        for p in &self.app_preferences {
            if !is_valid_app_id(&p.app_id) {
                errs.push(format!("application id '{}' is invalid (use a-z, 0-9, '.', '_' or '-')", p.app_id));
            }
            if !ids.insert(p.app_id.as_str()) {
                errs.push(format!("application '{}' has two routing preferences", p.app_id));
            }
            if !p.exe_path.starts_with('/') {
                errs.push(format!("{}: executable path must be absolute", p.app_id));
            }
            if !self.adapters.iter().any(|a| a.adapter == p.adapter) {
                errs.push(format!("{}: adapter '{}' is not part of the routing configuration", p.app_id, p.adapter));
            }
        }
        errs
    }

    pub fn validate(&self) -> CoreResult<()> {
        match self.validate_all().into_iter().next() {
            None => Ok(()),
            Some(e) => Err(CoreError::Invalid(e)),
        }
    }

    /// Adapters that take part in routing, ordered by priority then name.
    pub fn active_adapters(&self) -> Vec<&AdapterPolicy> {
        let mut v: Vec<&AdapterPolicy> = self.adapters.iter().filter(|a| a.role != AdapterRole::Unused).collect();
        v.sort_by(|a, b| (role_rank(a.role), a.priority, &a.adapter).cmp(&(role_rank(b.role), b.priority, &b.adapter)));
        v
    }
}

fn role_rank(r: AdapterRole) -> u8 {
    match r {
        AdapterRole::Primary => 0,
        AdapterRole::Secondary => 1,
        AdapterRole::Backup => 2,
        AdapterRole::Unused => 3,
    }
}

// ───────────────────────── other sections ─────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HealthConfig {
    /// Seconds between probes per connection. Each probe is one TCP handshake (~120 bytes).
    pub interval_secs: u64,
    pub timeout_ms: u64,
    /// `host:port` TCP endpoints probed through each adapter.
    pub targets: Vec<String>,
    pub high_latency_ms: f64,
    /// Number of recent probes used for packet-loss calculation.
    pub loss_window: usize,
    /// Consecutive failed probes before a connection is declared unavailable.
    pub failures_before_down: u32,
    pub notifications: bool,
}

impl Default for HealthConfig {
    fn default() -> Self {
        Self { interval_secs: 10, timeout_ms: 2000, targets: vec!["1.1.1.1:443".into(), "8.8.8.8:443".into()], high_latency_ms: 300.0, loss_window: 20, failures_before_down: 3, notifications: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeedTestConfig {
    /// Download endpoints; `{bytes}` is replaced with the requested size.
    pub download_url: String,
    pub upload_url: String,
    /// `host:port` used for latency/jitter/loss (TCP handshake timing).
    pub latency_target: String,
    pub duration_secs: u64,
    pub parallel_streams: usize,
    pub latency_samples: usize,
}

impl Default for SpeedTestConfig {
    fn default() -> Self {
        Self {
            download_url: "https://speed.cloudflare.com/__down?bytes={bytes}".into(),
            upload_url: "https://speed.cloudflare.com/__up".into(),
            latency_target: "speed.cloudflare.com:443".into(),
            duration_secs: 8,
            parallel_streams: 4,
            latency_samples: 10,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorConfig {
    pub stats_interval_ms: u64,
    pub process_interval_ms: u64,
    pub process_monitor_enabled: bool,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self { stats_interval_ms: 1000, process_interval_ms: 2000, process_monitor_enabled: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StorageConfig {
    pub retention_days: u32,
    /// Seconds between database writes (usage is aggregated per minute in memory).
    pub flush_interval_secs: u64,
    #[serde(default)]
    pub db_path: Option<PathBuf>,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self { retention_days: 365, flush_interval_secs: 60, db_path: None }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiConfig {
    pub theme: ThemeMode,
    pub unit: RateUnit,
    /// Chart window in seconds (60, 300, 900, 3600).
    pub chart_window_secs: u32,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self { theme: ThemeMode::Dark, unit: RateUnit::Mbps, chart_window_secs: 60 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AppConfig {
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub monitor: MonitorConfig,
    #[serde(default)]
    pub health: HealthConfig,
    #[serde(default)]
    pub speedtest: SpeedTestConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    #[serde(default)]
    pub routing: RoutingConfig,
    /// Friendly names, keyed `adapter:<iface>` or `router:<ssid>`.
    #[serde(default)]
    pub friendly_names: BTreeMap<String, String>,
}

impl AppConfig {
    pub fn config_path() -> CoreResult<PathBuf> {
        Ok(dirs::config_dir().ok_or(CoreError::NoConfigDir)?.join("netfusion").join("config.toml"))
    }

    pub fn data_dir() -> CoreResult<PathBuf> {
        Ok(dirs::data_dir().ok_or(CoreError::NoConfigDir)?.join("netfusion"))
    }

    pub fn db_path(&self) -> CoreResult<PathBuf> {
        match &self.storage.db_path {
            Some(p) => Ok(p.clone()),
            None => Ok(Self::data_dir()?.join("netfusion.sqlite3")),
        }
    }

    pub fn load_from(path: &Path) -> CoreResult<Self> {
        match std::fs::read_to_string(path) {
            Ok(s) => Ok(toml::from_str(&s)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(CoreError::Io { path: path.display().to_string(), source: e }),
        }
    }

    pub fn load() -> CoreResult<Self> {
        Self::load_from(&Self::config_path()?)
    }

    /// Atomic save (write temp file, then rename).
    pub fn save_to(&self, path: &Path) -> CoreResult<()> {
        let io = |e| CoreError::Io { path: path.display().to_string(), source: e };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string_pretty(self)?).map_err(io)?;
        std::fs::rename(&tmp, path).map_err(io)?;
        Ok(())
    }

    pub fn save(&self) -> CoreResult<()> {
        self.save_to(&Self::config_path()?)
    }

    pub fn friendly_adapter_name(&self, iface: &str) -> String {
        self.friendly_names.get(&format!("adapter:{iface}")).cloned().unwrap_or_else(|| iface.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pol(name: &str, role: AdapterRole) -> AdapterPolicy {
        AdapterPolicy { role, ..AdapterPolicy::new(name) }
    }

    #[test]
    fn default_config_round_trips_through_toml() {
        let mut c = AppConfig::default();
        c.routing.adapters.push(pol("wlan0", AdapterRole::Primary));
        c.friendly_names.insert("adapter:wlan0".into(), "Living room".into());
        let s = toml::to_string_pretty(&c).unwrap();
        let back: AppConfig = toml::from_str(&s).unwrap();
        assert_eq!(c, back);
        assert!(!s.to_lowercase().contains("password"), "config must never contain secrets");
    }

    #[test]
    fn default_and_serde_default_agree() {
        let from_empty: RoutingConfig = toml::from_str("").unwrap();
        assert_eq!(from_empty, RoutingConfig::default());
        assert!(RoutingConfig::default().auto_failover && RoutingConfig::default().auto_recovery);
    }

    #[test]
    fn partial_config_uses_defaults() {
        let c: AppConfig = toml::from_str("[ui]\ntheme = \"Light\"\nunit = \"Gbps\"\nchart_window_secs = 300\n").unwrap();
        assert_eq!(c.ui.theme, ThemeMode::Light);
        assert_eq!(c.health.interval_secs, 10);
    }

    #[test]
    fn save_and_load_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("nested/config.toml");
        let mut c = AppConfig::default();
        c.storage.retention_days = 30;
        c.save_to(&p).unwrap();
        assert_eq!(AppConfig::load_from(&p).unwrap().storage.retention_days, 30);
        // missing file -> defaults
        assert_eq!(AppConfig::load_from(&dir.path().join("none.toml")).unwrap(), AppConfig::default());
        // corrupt file -> clear error
        std::fs::write(&p, "this is = = not toml").unwrap();
        assert!(matches!(AppConfig::load_from(&p), Err(CoreError::ParseConfig(_))));
    }

    #[test]
    fn iface_name_validation_blocks_injection() {
        assert!(is_valid_iface_name("wlan0"));
        assert!(is_valid_iface_name("wlx00e04c680001"));
        assert!(!is_valid_iface_name(""));
        assert!(!is_valid_iface_name("-flag"));
        assert!(!is_valid_iface_name("wlan0; rm -rf /"));
        assert!(!is_valid_iface_name("a/b"));
        assert!(!is_valid_iface_name("this_name_is_way_too_long"));
    }

    #[test]
    fn single_mode_validation() {
        let mut r = RoutingConfig { mode: ConnectionMode::Single, ..Default::default() };
        assert!(r.validate().is_err()); // no primary
        r.adapters.push(pol("wlan0", AdapterRole::Primary));
        assert!(r.validate().is_ok());
        r.adapters.push(pol("wlan1", AdapterRole::Primary));
        assert!(r.validate().is_err()); // two primaries
    }

    #[test]
    fn failover_and_balance_validation() {
        let mut r = RoutingConfig { mode: ConnectionMode::Failover, ..Default::default() };
        r.adapters.push(pol("wlan0", AdapterRole::Primary));
        assert!(!r.validate_all().is_empty());
        r.adapters.push(pol("wlan1", AdapterRole::Backup));
        assert!(r.validate_all().is_empty());
        r.mode = ConnectionMode::LoadBalance;
        assert!(r.validate_all().is_empty());
        r.adapters[1].role = AdapterRole::Unused;
        assert!(!r.validate_all().is_empty());
    }

    #[test]
    fn weights_priorities_and_duplicates() {
        let mut r = RoutingConfig { mode: ConnectionMode::WeightedLoadBalance, ..Default::default() };
        r.adapters.push(AdapterPolicy { weight: 0, ..pol("wlan0", AdapterRole::Primary) });
        r.adapters.push(AdapterPolicy { weight: 101, ..pol("wlan1", AdapterRole::Secondary) });
        r.adapters.push(pol("wlan1", AdapterRole::Secondary));
        let e = r.validate_all().join("|");
        assert!(e.contains("weight"));
        assert!(e.contains("twice"));
    }

    #[test]
    fn bonded_requires_server() {
        let mut r = RoutingConfig { mode: ConnectionMode::Bonded, ..Default::default() };
        r.adapters.push(pol("wlan0", AdapterRole::Primary));
        r.adapters.push(pol("wlan1", AdapterRole::Secondary));
        assert!(r.validate().is_err());
        r.bonding = BondingConfig { enabled: true, server_host: "agg.example.org".into(), server_port: 5555 };
        assert!(r.validate().is_ok());
    }

    #[test]
    fn app_preferences_validation() {
        let mut r = RoutingConfig { mode: ConnectionMode::LoadBalance, ..Default::default() };
        r.adapters.push(pol("wlan0", AdapterRole::Primary));
        r.adapters.push(pol("wlan1", AdapterRole::Secondary));
        r.app_preferences.push(AppRoutePreference { app_id: "chrome".into(), exe_path: "/usr/bin/google-chrome".into(), adapter: "wlan0".into() });
        assert!(r.validate().is_ok());
        r.app_preferences.push(AppRoutePreference { app_id: "Bad ID".into(), exe_path: "relative".into(), adapter: "nope".into() });
        assert!(r.validate_all().len() >= 3);
    }

    #[test]
    fn active_adapters_ordering() {
        let mut r = RoutingConfig::default();
        r.adapters.push(AdapterPolicy { priority: 2, ..pol("b", AdapterRole::Secondary) });
        r.adapters.push(pol("c", AdapterRole::Backup));
        r.adapters.push(pol("a", AdapterRole::Primary));
        r.adapters.push(pol("z", AdapterRole::Unused));
        let names: Vec<_> = r.active_adapters().iter().map(|a| a.adapter.as_str()).collect();
        assert_eq!(names, ["a", "b", "c"]);
    }
}
