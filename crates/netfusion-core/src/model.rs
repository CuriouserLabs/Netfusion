//! Strongly typed data models shared by every crate.

use serde::{Deserialize, Serialize};

// ───────────────────────── adapters ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AdapterKind {
    Wifi,
    Ethernet,
    Loopback,
    /// bridges, veth, docker, tun/tap, VPNs …
    Virtual,
    #[default]
    Other,
}

impl AdapterKind {
    pub fn label(self) -> &'static str {
        match self {
            AdapterKind::Wifi => "Wi-Fi",
            AdapterKind::Ethernet => "Ethernet",
            AdapterKind::Loopback => "Loopback",
            AdapterKind::Virtual => "Virtual",
            AdapterKind::Other => "Other",
        }
    }
}

/// Kernel `operstate` of an interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum LinkState {
    Up,
    Down,
    Dormant,
    #[default]
    Unknown,
}

impl LinkState {
    pub fn parse(s: &str) -> Self {
        match s.trim() {
            "up" => LinkState::Up,
            "down" | "notpresent" | "lowerlayerdown" => LinkState::Down,
            "dormant" => LinkState::Dormant,
            _ => LinkState::Unknown,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            LinkState::Up => "Up",
            LinkState::Down => "Down",
            LinkState::Dormant => "Dormant",
            LinkState::Unknown => "Unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AdapterInfo {
    pub name: String,
    pub kind: AdapterKind,
    pub mac: Option<String>,
    /// Human-readable hardware model (from udev database / USB descriptor), if known.
    pub model: Option<String>,
    pub driver: Option<String>,
    pub is_usb: bool,
    pub link_state: LinkState,
    pub mtu: Option<u32>,
    /// *Negotiated* link speed in Mbit/s (Ethernet only from sysfs). NOT internet speed.
    pub link_speed_mbps: Option<u32>,
    pub ipv4: Vec<String>,
    pub gateway: Option<String>,
}

impl AdapterInfo {
    /// Adapters that can plausibly carry internet traffic for NetFusion.
    pub fn is_candidate_uplink(&self) -> bool {
        matches!(self.kind, AdapterKind::Wifi | AdapterKind::Ethernet)
    }
    pub fn is_up(&self) -> bool {
        self.link_state == LinkState::Up
    }
}

// ───────────────────────── counters / throughput ─────────────────────────

/// Raw kernel counters from `/proc/net/dev`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct InterfaceCounters {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub rx_errors: u64,
    pub tx_errors: u64,
    pub rx_dropped: u64,
    pub tx_dropped: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Throughput {
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
    pub rx_packets_per_sec: f64,
    pub tx_packets_per_sec: f64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct HealthSnapshot {
    /// `None` until the first probe completes.
    pub online: Option<bool>,
    pub latency_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    /// Loss across the probe window, 0..=100.
    pub loss_pct: f64,
    pub interruptions: u32,
    pub last_recovery_secs: Option<f64>,
    pub probes_in_window: u32,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AdapterStats {
    pub info: AdapterInfo,
    pub counters: InterfaceCounters,
    pub throughput: Throughput,
    /// Seconds the link has been continuously up *as observed by NetFusion*.
    pub uptime_secs: Option<u64>,
    pub health: HealthSnapshot,
    /// Name of the router this adapter is connected to (Wi-Fi SSID or gateway IP).
    pub router: Option<String>,
}

/// One tick of statistics for the whole system.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub unix_ms: u64,
    /// Seconds since NetFusion started, monotonic — x axis for charts.
    pub t: f64,
    pub adapters: Vec<AdapterStats>,
}

impl Snapshot {
    /// Adapters that count towards "internet" totals (physical uplinks, not loopback/virtual).
    pub fn uplinks(&self) -> impl Iterator<Item = &AdapterStats> {
        self.adapters.iter().filter(|a| a.info.is_candidate_uplink())
    }
    pub fn total_rx_rate(&self) -> f64 {
        self.uplinks().map(|a| a.throughput.rx_bytes_per_sec).sum()
    }
    pub fn total_tx_rate(&self) -> f64 {
        self.uplinks().map(|a| a.throughput.tx_bytes_per_sec).sum()
    }
    pub fn total_rx_bytes(&self) -> u64 {
        self.uplinks().map(|a| a.counters.rx_bytes).sum()
    }
    pub fn total_tx_bytes(&self) -> u64 {
        self.uplinks().map(|a| a.counters.tx_bytes).sum()
    }
    pub fn active_connections(&self) -> usize {
        self.uplinks().filter(|a| a.info.is_up() && !a.info.ipv4.is_empty()).count()
    }
    /// Mean latency across adapters that have a measurement.
    pub fn mean_latency_ms(&self) -> Option<f64> {
        let v: Vec<f64> = self.uplinks().filter_map(|a| a.health.latency_ms).collect();
        (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
    }
    pub fn mean_loss_pct(&self) -> Option<f64> {
        let v: Vec<f64> = self.uplinks().filter(|a| a.health.probes_in_window > 0).map(|a| a.health.loss_pct).collect();
        (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
    }
    /// Longest observed uptime among the active uplinks.
    pub fn max_uptime_secs(&self) -> Option<u64> {
        self.uplinks().filter_map(|a| a.uptime_secs).max()
    }
    pub fn internet_available(&self) -> Option<bool> {
        let known: Vec<bool> = self.uplinks().filter_map(|a| a.health.online).collect();
        if known.is_empty() {
            None
        } else {
            Some(known.iter().any(|b| *b))
        }
    }
}

// ───────────────────────── health events ─────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum HealthEventKind {
    /// The adapter lost its link / IP address (router disconnected).
    RouterDisconnected,
    /// Link is up but the internet probes fail.
    InternetUnavailable,
    /// A previously failed connection works again.
    Recovered {
        downtime_secs: f64,
    },
    HighLatency {
        latency_ms: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HealthEvent {
    pub unix_ms: u64,
    pub adapter: String,
    pub kind: HealthEventKind,
}

impl HealthEvent {
    pub fn title(&self) -> String {
        match &self.kind {
            HealthEventKind::RouterDisconnected => format!("{}: router disconnected", self.adapter),
            HealthEventKind::InternetUnavailable => format!("{}: internet unavailable", self.adapter),
            HealthEventKind::Recovered { .. } => format!("{}: connection recovered", self.adapter),
            HealthEventKind::HighLatency { .. } => format!("{}: high latency", self.adapter),
        }
    }
    pub fn body(&self) -> String {
        match &self.kind {
            HealthEventKind::RouterDisconnected => "The adapter lost its link or IP address.".into(),
            HealthEventKind::InternetUnavailable => "The link is up but health probes cannot reach the internet.".into(),
            HealthEventKind::Recovered { downtime_secs } => format!("Back online after {downtime_secs:.0} s."),
            HealthEventKind::HighLatency { latency_ms } => format!("Probe latency is {latency_ms:.0} ms."),
        }
    }
    /// Short machine-readable tag for storage.
    pub fn tag(&self) -> &'static str {
        match self.kind {
            HealthEventKind::RouterDisconnected => "router_disconnected",
            HealthEventKind::InternetUnavailable => "internet_unavailable",
            HealthEventKind::Recovered { .. } => "recovered",
            HealthEventKind::HighLatency { .. } => "high_latency",
        }
    }
}

// ───────────────────────── Wi-Fi ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WifiSecurity {
    Open,
    Wep,
    WpaPsk,
    Wpa2Psk,
    Wpa3Sae,
    Enterprise,
    #[default]
    Unknown,
}

impl WifiSecurity {
    pub fn label(self) -> &'static str {
        match self {
            WifiSecurity::Open => "Open",
            WifiSecurity::Wep => "WEP",
            WifiSecurity::WpaPsk => "WPA",
            WifiSecurity::Wpa2Psk => "WPA2",
            WifiSecurity::Wpa3Sae => "WPA3",
            WifiSecurity::Enterprise => "802.1X",
            WifiSecurity::Unknown => "?",
        }
    }
    pub fn needs_password(self) -> bool {
        matches!(self, WifiSecurity::Wep | WifiSecurity::WpaPsk | WifiSecurity::Wpa2Psk | WifiSecurity::Wpa3Sae)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccessPoint {
    pub ssid: String,
    pub bssid: String,
    pub signal_pct: u8,
    pub frequency_mhz: u32,
    pub channel: Option<u32>,
    pub security: WifiSecurity,
    pub in_use: bool,
    /// A saved NetworkManager profile exists for this SSID.
    pub saved_uuid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WifiDeviceInfo {
    pub iface: String,
    pub mac: Option<String>,
    pub model: Option<String>,
    /// Human-readable NM device state ("connected", "disconnected", "unavailable" …).
    pub state: String,
    pub connected: bool,
    pub ssid: Option<String>,
    pub bssid: Option<String>,
    pub signal_pct: Option<u8>,
    pub frequency_mhz: Option<u32>,
    pub channel: Option<u32>,
    /// *Negotiated* link bitrate, Mbit/s. Not internet speed.
    pub link_speed_mbps: Option<u32>,
    pub ipv4: Option<String>,
    pub gateway: Option<String>,
    /// Whether NetFusion lets NetworkManager use this adapter (autoconnect on).
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedConnection {
    pub uuid: String,
    /// NetworkManager profile name.
    pub id: String,
    pub ssid: String,
    pub autoconnect: bool,
}

/// Convert a Wi-Fi centre frequency to its channel number (2.4, 5 and 6 GHz).
pub fn frequency_to_channel(mhz: u32) -> Option<u32> {
    match mhz {
        2412..=2472 => Some((mhz - 2407) / 5),
        2484 => Some(14),
        5160..=5885 => Some((mhz - 5000) / 5),
        5955..=7115 => Some((mhz - 5950) / 5),
        _ => None,
    }
}

// ───────────────────────── per-application monitor ─────────────────────────

/// Usage attributed to one process (see `netfusion-monitor` for the exact accuracy rules).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AppUsage {
    pub pid: u32,
    /// Friendly application name ("Google Chrome"), falling back to the process name.
    pub app_name: String,
    pub process_name: String,
    pub exe_path: Option<String>,
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
    /// Bytes observed since NetFusion started.
    pub rx_total: u64,
    pub tx_total: u64,
    pub connections: u32,
    pub interfaces: Vec<String>,
    /// Up to a few `ip:port` remote endpoints.
    pub remotes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ProcessMonitorStatus {
    /// Whether the data source works at all.
    pub available: bool,
    /// Sockets we saw traffic on but could not attribute to a process (insufficient permission).
    pub unattributed_sockets: u32,
    pub unattributed_rx_bytes_per_sec: f64,
    pub unattributed_tx_bytes_per_sec: f64,
    /// Human-readable explanation of limitations / errors.
    pub note: Option<String>,
}

// ───────────────────────── speed test ─────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SpeedTestPhase {
    Latency,
    Download,
    Upload,
    Done,
}

impl SpeedTestPhase {
    pub fn label(&self) -> &'static str {
        match self {
            SpeedTestPhase::Latency => "Latency",
            SpeedTestPhase::Download => "Download",
            SpeedTestPhase::Upload => "Upload",
            SpeedTestPhase::Done => "Done",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SpeedTestResult {
    pub unix_ms: u64,
    pub adapter: String,
    pub server: String,
    pub download_mbps: Option<f64>,
    pub upload_mbps: Option<f64>,
    pub latency_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub loss_pct: Option<f64>,
    pub duration_secs: f64,
    /// Set if the test (or one phase of it) failed. Failed phases keep `None` values; nothing is invented.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SpeedTestEvent {
    Started {
        run_id: u64,
        adapter: String,
    },
    Progress {
        run_id: u64,
        adapter: String,
        phase: SpeedTestPhase,
        mbps_now: f64,
        fraction: f64,
    },
    Finished {
        run_id: u64,
        result: SpeedTestResult,
    },
    Cancelled {
        run_id: u64,
    },
    /// Combined test finished: sum of the individual simultaneous results.
    CombinedFinished {
        run_id: u64,
        download_mbps: f64,
        upload_mbps: f64,
    },
}

// ───────────────────────── history ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Granularity {
    #[default]
    Daily,
    Weekly,
    Monthly,
}

impl Granularity {
    pub fn label(self) -> &'static str {
        match self {
            Granularity::Daily => "Daily",
            Granularity::Weekly => "Weekly",
            Granularity::Monthly => "Monthly",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum HistoryDimension {
    #[default]
    Adapter,
    Router,
    Application,
    Total,
}

impl HistoryDimension {
    pub fn label(self) -> &'static str {
        match self {
            HistoryDimension::Adapter => "Per adapter",
            HistoryDimension::Router => "Per router",
            HistoryDimension::Application => "Per application",
            HistoryDimension::Total => "Total",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryQuery {
    pub granularity: Granularity,
    pub dimension: HistoryDimension,
    /// How many days back to include.
    pub days: u32,
}

impl Default for HistoryQuery {
    fn default() -> Self {
        Self { granularity: Granularity::Daily, dimension: HistoryDimension::Adapter, days: 30 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageRow {
    /// `YYYY-MM-DD` (daily), `YYYY-Www` (weekly) or `YYYY-MM` (monthly).
    pub period: String,
    /// Adapter, router or application name ("all" for the total dimension).
    pub key: String,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

// ───────────────────────── logs ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub fn label(self) -> &'static str {
        match self {
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub unix_ms: u64,
    pub level: LogLevel,
    pub source: String,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels() {
        assert_eq!(frequency_to_channel(2412), Some(1));
        assert_eq!(frequency_to_channel(2437), Some(6));
        assert_eq!(frequency_to_channel(2484), Some(14));
        assert_eq!(frequency_to_channel(5180), Some(36));
        assert_eq!(frequency_to_channel(5745), Some(149));
        assert_eq!(frequency_to_channel(5955), Some(1));
        assert_eq!(frequency_to_channel(1234), None);
    }

    #[test]
    fn link_state_parse() {
        assert_eq!(LinkState::parse("up\n"), LinkState::Up);
        assert_eq!(LinkState::parse("down"), LinkState::Down);
        assert_eq!(LinkState::parse("weird"), LinkState::Unknown);
    }

    #[test]
    fn snapshot_totals_ignore_loopback_and_virtual() {
        let mk = |name: &str, kind, rx: f64| AdapterStats {
            info: AdapterInfo { name: name.into(), kind, link_state: LinkState::Up, ipv4: vec!["10.0.0.2".into()], ..Default::default() },
            throughput: Throughput { rx_bytes_per_sec: rx, ..Default::default() },
            ..Default::default()
        };
        let s = Snapshot {
            adapters: vec![mk("wlan0", AdapterKind::Wifi, 100.0), mk("lo", AdapterKind::Loopback, 9999.0), mk("docker0", AdapterKind::Virtual, 5.0), mk("eth0", AdapterKind::Ethernet, 50.0)],
            ..Default::default()
        };
        assert_eq!(s.total_rx_rate(), 150.0);
        assert_eq!(s.active_connections(), 2);
    }

    #[test]
    fn internet_available_logic() {
        let mut s = Snapshot::default();
        assert_eq!(s.internet_available(), None);
        let mut a = AdapterStats { info: AdapterInfo { kind: AdapterKind::Wifi, ..Default::default() }, ..Default::default() };
        a.health.online = Some(false);
        s.adapters.push(a.clone());
        assert_eq!(s.internet_available(), Some(false));
        a.health.online = Some(true);
        s.adapters.push(a);
        assert_eq!(s.internet_available(), Some(true));
    }

    #[test]
    fn health_event_text() {
        let e = HealthEvent { unix_ms: 0, adapter: "wlan1".into(), kind: HealthEventKind::Recovered { downtime_secs: 12.4 } };
        assert!(e.title().contains("wlan1"));
        assert!(e.body().contains("12"));
        assert_eq!(e.tag(), "recovered");
    }
}
