//! UI state and the pure logic behind it. Contains **no egui types**, so everything here is unit-testable.

use netfusion_core::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    Dashboard,
    Wifi,
    Adapters,
    Connections,
    SpeedTest,
    Apps,
    History,
    Settings,
    Logs,
}

impl Page {
    pub const ALL: [Page; 9] = [Page::Dashboard, Page::Wifi, Page::Adapters, Page::Connections, Page::SpeedTest, Page::Apps, Page::History, Page::Settings, Page::Logs];

    pub fn label(self) -> &'static str {
        match self {
            Page::Dashboard => "Dashboard",
            Page::Wifi => "Wi-Fi Networks",
            Page::Adapters => "Network Adapters",
            Page::Connections => "Connection Manager",
            Page::SpeedTest => "Speed Test",
            Page::Apps => "Application Monitor",
            Page::History => "Bandwidth History",
            Page::Settings => "Settings",
            Page::Logs => "System Logs",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppSort {
    Download,
    Upload,
    Total,
    Name,
}

impl AppSort {
    pub const ALL: [AppSort; 4] = [AppSort::Download, AppSort::Upload, AppSort::Total, AppSort::Name];
    pub fn label(self) -> &'static str {
        match self {
            AppSort::Download => "Highest download",
            AppSort::Upload => "Highest upload",
            AppSort::Total => "Total bandwidth",
            AppSort::Name => "Application name",
        }
    }
}

pub const CHART_WINDOWS: [(u32, &str); 4] = [(60, "Last 60 seconds"), (300, "Last 5 minutes"), (900, "Last 15 minutes"), (3600, "Last hour")];

pub struct Toast {
    pub notice: UserNotice,
    pub created: Instant,
}

#[derive(Default)]
pub struct SpeedState {
    pub running: bool,
    /// adapter → (phase, current Mbit/s, fraction 0..1)
    pub progress: BTreeMap<String, (SpeedTestPhase, f64, f64)>,
    /// newest first
    pub results: Vec<SpeedTestResult>,
    pub combined: Option<(f64, f64)>,
    pub target: Option<SpeedTestTarget>,
}

impl SpeedState {
    /// Most recent successful download result per adapter (Mbit/s).
    pub fn latest_download_per_adapter(&self) -> BTreeMap<String, f64> {
        let mut m = BTreeMap::new();
        for r in &self.results {
            if let Some(d) = r.download_mbps {
                m.entry(r.adapter.clone()).or_insert(d);
            }
        }
        m
    }
}

pub struct Model {
    pub page: Page,
    pub page_changed_at: Instant,
    pub config: AppConfig,
    pub demo: bool,

    pub snapshot: Option<Snapshot>,
    pub total_hist: RateHistory,
    pub adapter_hist: BTreeMap<String, RateHistory>,

    pub apps: Vec<AppUsage>,
    pub proc_status: ProcessMonitorStatus,
    pub app_search: String,
    pub app_sort: AppSort,
    pub app_group: bool,

    pub wifi_available: Option<Result<(), String>>,
    pub wifi_devices: Vec<WifiDeviceInfo>,
    pub wifi_saved: Vec<SavedConnection>,
    pub wifi_scans: BTreeMap<String, Result<Vec<AccessPoint>, String>>,
    pub wifi_busy: BTreeSet<String>,
    pub wifi_selected: Option<String>,
    pub wifi_target_ssid: Option<String>,
    /// Passphrase being typed. Cleared (and zeroized) the moment it is sent.
    pub wifi_password: SecretBuffer,

    pub speed: SpeedState,

    pub routing: RoutingStatus,
    pub routing_draft: RoutingConfig,
    pub routing_dirty: bool,

    pub history_query: HistoryQuery,
    pub history_rows: Vec<UsageRow>,
    pub history_loaded: Option<HistoryQuery>,
    pub export_path: String,

    pub logs: VecDeque<LogEntry>,
    pub log_min_level: LogLevel,
    pub log_search: String,
    pub health_events: VecDeque<HealthEvent>,

    pub toasts: Vec<Toast>,
    pub settings_error: Option<String>,
}

/// A text buffer for secrets whose memory is zeroed on `clear()`/drop.
#[derive(Default)]
pub struct SecretBuffer(pub String);

impl SecretBuffer {
    pub fn clear(&mut self) {
        use zeroize::Zeroize;
        self.0.zeroize();
    }
    pub fn take_secret(&mut self) -> SecretString {
        let s = SecretString::new(self.0.clone());
        self.clear();
        s
    }
}

impl Drop for SecretBuffer {
    fn drop(&mut self) {
        self.clear();
    }
}

const MAX_LOGS: usize = 2000;
const MAX_RESULTS: usize = 100;

impl Model {
    pub fn new(config: AppConfig) -> Self {
        let routing = config.routing.clone();
        Self {
            page: Page::Dashboard,
            page_changed_at: Instant::now(),
            demo: false,
            snapshot: None,
            total_hist: RateHistory::default(),
            adapter_hist: BTreeMap::new(),
            apps: Vec::new(),
            proc_status: ProcessMonitorStatus::default(),
            app_search: String::new(),
            app_sort: AppSort::Total,
            app_group: false,
            wifi_available: None,
            wifi_devices: Vec::new(),
            wifi_saved: Vec::new(),
            wifi_scans: BTreeMap::new(),
            wifi_busy: BTreeSet::new(),
            wifi_selected: None,
            wifi_target_ssid: None,
            wifi_password: SecretBuffer::default(),
            speed: SpeedState::default(),
            routing: RoutingStatus::default(),
            routing_draft: routing,
            routing_dirty: false,
            history_query: HistoryQuery::default(),
            history_rows: Vec::new(),
            history_loaded: None,
            export_path: default_export_path(),
            logs: VecDeque::new(),
            log_min_level: LogLevel::Info,
            log_search: String::new(),
            health_events: VecDeque::new(),
            toasts: Vec::new(),
            settings_error: None,
            config,
        }
    }

    pub fn set_page(&mut self, p: Page) {
        if self.page != p {
            self.page = p;
            self.page_changed_at = Instant::now();
            // never keep a half-typed passphrase around when leaving the page
            self.wifi_password.clear();
        }
    }

    pub fn toast(&mut self, level: NoticeLevel, text: impl Into<String>) {
        self.toasts.push(Toast { notice: UserNotice::new(level, text), created: Instant::now() });
        if self.toasts.len() > 6 {
            self.toasts.remove(0);
        }
    }

    pub fn expire_toasts(&mut self, now: Instant) {
        self.toasts.retain(|t| now.duration_since(t.created) < Duration::from_secs(6));
    }

    pub fn log_local(&mut self, level: LogLevel, source: &str, message: impl Into<String>) {
        self.logs.push_back(LogEntry { unix_ms: 0, level, source: source.into(), message: message.into() });
        while self.logs.len() > MAX_LOGS {
            self.logs.pop_front();
        }
    }

    /// Apply one event from the background services.
    pub fn apply_event(&mut self, ev: ServiceEvent) {
        match ev {
            ServiceEvent::Snapshot(s) => self.apply_snapshot(s),
            ServiceEvent::Processes { apps, status } => {
                self.apps = apps;
                self.proc_status = status;
            }
            ServiceEvent::WifiDevices(d) => {
                if self.wifi_selected.as_ref().is_none_or(|s| !d.iter().any(|x| &x.iface == s)) {
                    self.wifi_selected = d.first().map(|x| x.iface.clone());
                }
                self.wifi_devices = d;
            }
            ServiceEvent::WifiSaved(s) => self.wifi_saved = s,
            ServiceEvent::WifiScan { iface, result } => {
                self.wifi_busy.remove(&iface);
                if let Err(e) = &result {
                    self.toast(NoticeLevel::Error, format!("Scan on {iface} failed: {e}"));
                }
                self.wifi_scans.insert(iface, result);
            }
            ServiceEvent::WifiOpResult { description, result } => {
                self.wifi_busy.clear();
                match result {
                    Ok(()) => self.toast(NoticeLevel::Success, description),
                    Err(e) => self.toast(NoticeLevel::Error, format!("{description}: {e}")),
                }
            }
            ServiceEvent::WifiAvailability { available, reason } => {
                self.wifi_available = Some(if available { Ok(()) } else { Err(reason.unwrap_or_else(|| "NetworkManager is not available".into())) });
            }
            ServiceEvent::Health(h) => {
                self.toast(
                    match h.kind {
                        HealthEventKind::Recovered { .. } => NoticeLevel::Success,
                        HealthEventKind::HighLatency { .. } => NoticeLevel::Warning,
                        _ => NoticeLevel::Error,
                    },
                    format!("{} — {}", h.title(), h.body()),
                );
                self.health_events.push_front(h);
                self.health_events.truncate(200);
            }
            ServiceEvent::SpeedTest(e) => self.apply_speed_event(e),
            ServiceEvent::SpeedTestHistory(mut v) => {
                // merge persisted results below the ones from this session
                v.retain(|r| !self.speed.results.iter().any(|x| x.unix_ms == r.unix_ms && x.adapter == r.adapter));
                self.speed.results.extend(v);
                self.speed.results.truncate(MAX_RESULTS);
            }
            ServiceEvent::Routing(r) => {
                if let Some(e) = &r.error {
                    self.toast(NoticeLevel::Error, e.clone());
                } else if !r.preview_only {
                    self.toast(
                        NoticeLevel::Success,
                        match r.active_mode {
                            Some(m) => format!("Routing applied: {}", m.label()),
                            None => "Default routing restored".to_string(),
                        },
                    );
                }
                self.routing = r;
            }
            ServiceEvent::History { query, rows } => {
                self.history_loaded = Some(query);
                self.history_rows = rows;
            }
            ServiceEvent::ExportDone { path, result } => match result {
                Ok(n) => self.toast(NoticeLevel::Success, format!("Exported {n} rows to {}", path.display())),
                Err(e) => self.toast(NoticeLevel::Error, format!("Export failed: {e}")),
            },
            ServiceEvent::Log(l) => {
                self.logs.push_back(l);
                while self.logs.len() > MAX_LOGS {
                    self.logs.pop_front();
                }
            }
            ServiceEvent::Notice(n) => self.toast(n.level, n.text),
            ServiceEvent::DemoMode(d) => self.demo = d,
        }
    }

    fn apply_snapshot(&mut self, s: Snapshot) {
        self.total_hist.push(RatePoint { t: s.t, rx_bytes_per_sec: s.total_rx_rate(), tx_bytes_per_sec: s.total_tx_rate() });
        let names: BTreeSet<&str> = s.adapters.iter().map(|a| a.info.name.as_str()).collect();
        self.adapter_hist.retain(|k, _| names.contains(k.as_str()));
        for a in s.uplinks() {
            self.adapter_hist.entry(a.info.name.clone()).or_default().push(RatePoint { t: s.t, rx_bytes_per_sec: a.throughput.rx_bytes_per_sec, tx_bytes_per_sec: a.throughput.tx_bytes_per_sec });
        }
        self.snapshot = Some(s);
        self.sync_routing_draft();
    }

    fn apply_speed_event(&mut self, e: SpeedTestEvent) {
        match e {
            SpeedTestEvent::Started { adapter, .. } => {
                self.speed.running = true;
                self.speed.progress.insert(adapter, (SpeedTestPhase::Latency, 0.0, 0.0));
            }
            SpeedTestEvent::Progress { adapter, phase, mbps_now, fraction, .. } => {
                self.speed.running = true;
                self.speed.progress.insert(adapter, (phase, mbps_now, fraction));
            }
            SpeedTestEvent::Finished { result, .. } => {
                self.speed.progress.remove(&result.adapter);
                if let Some(err) = &result.error {
                    self.toast(NoticeLevel::Warning, format!("{}: {err}", result.adapter));
                }
                self.speed.results.insert(0, result);
                self.speed.results.truncate(MAX_RESULTS);
                self.speed.running = !self.speed.progress.is_empty();
            }
            SpeedTestEvent::Cancelled { .. } => {
                self.speed.progress.clear();
                self.speed.running = false;
                self.toast(NoticeLevel::Info, "Speed test cancelled");
            }
            SpeedTestEvent::CombinedFinished { download_mbps, upload_mbps, .. } => {
                self.speed.combined = Some((download_mbps, upload_mbps));
                self.speed.running = false;
            }
        }
    }

    /// Make sure every physical uplink has an entry in the routing draft (without overwriting edits).
    pub fn sync_routing_draft(&mut self) {
        let Some(s) = &self.snapshot else { return };
        let names: Vec<String> = s.uplinks().map(|a| a.info.name.clone()).collect();
        for n in names {
            if !self.routing_draft.adapters.iter().any(|a| a.adapter == n) {
                let mut p = AdapterPolicy::new(n);
                p.role = if self.routing_draft.adapters.iter().any(|a| a.role == AdapterRole::Primary) { AdapterRole::Secondary } else { AdapterRole::Primary };
                p.priority = self.routing_draft.adapters.len() as u32 + 1;
                self.routing_draft.adapters.push(p);
            }
        }
    }

    pub fn latest_adapter(&self, name: &str) -> Option<&AdapterStats> {
        self.snapshot.as_ref().and_then(|s| s.adapters.iter().find(|a| a.info.name == name))
    }

    /// The routing mode that is *actually applied* — shown prominently so users are never misled.
    pub fn active_mode_label(&self) -> String {
        match self.routing.active_mode {
            Some(m) => m.label().to_string(),
            None => "System default routing (NetworkManager)".to_string(),
        }
    }

    pub fn friendly(&self, key: &str, fallback: &str) -> String {
        self.config.friendly_names.get(key).cloned().unwrap_or_else(|| fallback.to_string())
    }
}

fn default_export_path() -> String {
    std::env::var("HOME").map(|h| format!("{h}/netfusion-history")).unwrap_or_else(|_| "netfusion-history".into())
}

// ───────────────────────── pure view helpers ─────────────────────────

/// Points for the chart: x = seconds relative to now (≤ 0), y = value in `unit`. At most `max_points`
/// points are returned by averaging neighbouring samples (keeps drawing cheap for the 1-hour view).
pub fn chart_series(hist: &RateHistory, window_secs: f64, unit: RateUnit, max_points: usize) -> (Vec<[f64; 2]>, Vec<[f64; 2]>) {
    let newest = hist.latest().map(|p| p.t).unwrap_or(0.0);
    let pts: Vec<&RatePoint> = hist.window(window_secs).collect();
    let stride = pts.len().div_ceil(max_points.max(1)).max(1);
    let (mut rx, mut tx) = (Vec::new(), Vec::new());
    for chunk in pts.chunks(stride) {
        let n = chunk.len() as f64;
        let t = chunk.iter().map(|p| p.t).sum::<f64>() / n - newest;
        let r = chunk.iter().map(|p| p.rx_bytes_per_sec).sum::<f64>() / n;
        let x = chunk.iter().map(|p| p.tx_bytes_per_sec).sum::<f64>() / n;
        rx.push([t, unit.from_bytes_per_sec(r)]);
        tx.push([t, unit.from_bytes_per_sec(x)]);
    }
    (rx, tx)
}

fn contains_ci(hay: &str, needle_lc: &str) -> bool {
    hay.to_lowercase().contains(needle_lc)
}

/// Filter + sort (+ optionally group by application) for the Application Monitor.
pub fn visible_apps(apps: &[AppUsage], sort: AppSort, search: &str, group: bool) -> Vec<AppUsage> {
    let q = search.trim().to_lowercase();
    let mut v: Vec<AppUsage> = apps
        .iter()
        .filter(|a| {
            q.is_empty()
                || contains_ci(&a.app_name, &q)
                || contains_ci(&a.process_name, &q)
                || a.exe_path.as_deref().is_some_and(|p| contains_ci(p, &q))
                || a.pid.to_string().contains(&q)
                || a.remotes.iter().any(|r| r.to_lowercase().contains(&q))
                || a.interfaces.iter().any(|i| i.to_lowercase().contains(&q))
        })
        .cloned()
        .collect();
    if group {
        let mut map: BTreeMap<String, AppUsage> = BTreeMap::new();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for a in v {
            *counts.entry(a.app_name.clone()).or_default() += 1;
            map.entry(a.app_name.clone())
                .and_modify(|g| {
                    g.rx_bytes_per_sec += a.rx_bytes_per_sec;
                    g.tx_bytes_per_sec += a.tx_bytes_per_sec;
                    g.rx_total += a.rx_total;
                    g.tx_total += a.tx_total;
                    g.connections += a.connections;
                    g.pid = g.pid.min(a.pid);
                    for i in &a.interfaces {
                        if !g.interfaces.contains(i) {
                            g.interfaces.push(i.clone());
                        }
                    }
                    for r in &a.remotes {
                        if g.remotes.len() < 4 && !g.remotes.contains(r) {
                            g.remotes.push(r.clone());
                        }
                    }
                })
                .or_insert(a);
        }
        v = map
            .into_iter()
            .map(|(k, mut a)| {
                let n = counts[&k];
                if n > 1 {
                    a.process_name = format!("{} (+{} more)", a.process_name, n - 1);
                }
                a
            })
            .collect();
    }
    let total = |a: &AppUsage| a.rx_bytes_per_sec + a.tx_bytes_per_sec;
    match sort {
        AppSort::Download => v.sort_by(|a, b| b.rx_bytes_per_sec.total_cmp(&a.rx_bytes_per_sec).then(a.pid.cmp(&b.pid))),
        AppSort::Upload => v.sort_by(|a, b| b.tx_bytes_per_sec.total_cmp(&a.tx_bytes_per_sec).then(a.pid.cmp(&b.pid))),
        AppSort::Total => v.sort_by(|a, b| total(b).total_cmp(&total(a)).then((b.rx_total + b.tx_total).cmp(&(a.rx_total + a.tx_total))).then(a.pid.cmp(&b.pid))),
        AppSort::Name => v.sort_by(|a, b| a.app_name.to_lowercase().cmp(&b.app_name.to_lowercase()).then(a.pid.cmp(&b.pid))),
    }
    v
}

/// 0..=4 bars for a signal percentage.
pub fn signal_bars(pct: u8) -> u8 {
    match pct {
        0..=19 => 0,
        20..=39 => 1,
        40..=59 => 2,
        60..=79 => 3,
        _ => 4,
    }
}

/// Group history rows by `key` → list of `(period, total_bytes)` ordered by period, plus the ordered period axis.
pub type HistorySeries = BTreeMap<String, Vec<(usize, u64)>>;

pub fn history_series(rows: &[UsageRow]) -> (Vec<String>, HistorySeries) {
    let mut periods: Vec<String> = rows.iter().map(|r| r.period.clone()).collect();
    periods.sort();
    periods.dedup();
    let mut series: BTreeMap<String, Vec<(usize, u64)>> = BTreeMap::new();
    for r in rows {
        let idx = periods.binary_search(&r.period).unwrap_or(0);
        series.entry(r.key.clone()).or_default().push((idx, r.rx_bytes + r.tx_bytes));
    }
    (periods, series)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uplink(name: &str, rx: f64, tx: f64) -> AdapterStats {
        AdapterStats {
            info: AdapterInfo { name: name.into(), kind: AdapterKind::Wifi, link_state: LinkState::Up, ipv4: vec!["10.0.0.2".into()], ..Default::default() },
            throughput: Throughput { rx_bytes_per_sec: rx, tx_bytes_per_sec: tx, ..Default::default() },
            ..Default::default()
        }
    }

    fn snap(t: f64, a: Vec<AdapterStats>) -> Snapshot {
        Snapshot { t, adapters: a, ..Default::default() }
    }

    fn app(pid: u32, name: &str, rx: f64, tx: f64) -> AppUsage {
        AppUsage {
            pid,
            app_name: name.into(),
            process_name: name.to_lowercase(),
            rx_bytes_per_sec: rx,
            tx_bytes_per_sec: tx,
            rx_total: rx as u64 * 10,
            tx_total: tx as u64 * 10,
            connections: 1,
            interfaces: vec!["wlan0".into()],
            remotes: vec![format!("1.1.1.{pid}:443")],
            ..Default::default()
        }
    }

    #[test]
    fn snapshot_updates_histories_and_totals() {
        let mut m = Model::new(AppConfig::default());
        m.apply_event(ServiceEvent::Snapshot(snap(1.0, vec![uplink("wlan0", 100.0, 10.0), uplink("wlan1", 50.0, 5.0)])));
        m.apply_event(ServiceEvent::Snapshot(snap(2.0, vec![uplink("wlan0", 200.0, 20.0), uplink("wlan1", 60.0, 6.0)])));
        assert_eq!(m.total_hist.len(), 2);
        assert_eq!(m.total_hist.latest().unwrap().rx_bytes_per_sec, 260.0);
        assert_eq!(m.adapter_hist["wlan0"].len(), 2);
        // an unplugged adapter's history is dropped
        m.apply_event(ServiceEvent::Snapshot(snap(3.0, vec![uplink("wlan0", 1.0, 1.0)])));
        assert!(!m.adapter_hist.contains_key("wlan1"));
    }

    #[test]
    fn routing_draft_gains_new_adapters_without_losing_edits() {
        let mut m = Model::new(AppConfig::default());
        m.apply_event(ServiceEvent::Snapshot(snap(1.0, vec![uplink("wlan0", 0.0, 0.0), uplink("wlan1", 0.0, 0.0)])));
        assert_eq!(m.routing_draft.adapters.len(), 2);
        assert_eq!(m.routing_draft.adapters[0].role, AdapterRole::Primary);
        assert_eq!(m.routing_draft.adapters[1].role, AdapterRole::Secondary);
        m.routing_draft.adapters[1].weight = 7;
        m.apply_event(ServiceEvent::Snapshot(snap(2.0, vec![uplink("wlan0", 0.0, 0.0), uplink("wlan1", 0.0, 0.0), uplink("wlan2", 0.0, 0.0)])));
        assert_eq!(m.routing_draft.adapters.len(), 3);
        assert_eq!(m.routing_draft.adapters[1].weight, 7);
    }

    #[test]
    fn chart_window_and_units() {
        let mut h = RateHistory::new(4000);
        for i in 0..1000 {
            h.push(RatePoint { t: i as f64, rx_bytes_per_sec: 1_250_000.0, tx_bytes_per_sec: 125_000.0 });
        }
        let (rx, tx) = chart_series(&h, 60.0, RateUnit::Mbps, 600);
        assert_eq!(rx.len(), 61);
        assert_eq!(rx.last().unwrap()[0], 0.0);
        assert_eq!(rx.first().unwrap()[0], -60.0);
        assert!((rx[0][1] - 10.0).abs() < 1e-9);
        assert!((tx[0][1] - 1.0).abs() < 1e-9);
        // one hour of data is downsampled
        let mut big = RateHistory::new(4000);
        for i in 0..3600 {
            big.push(RatePoint { t: i as f64, rx_bytes_per_sec: 1000.0, tx_bytes_per_sec: 0.0 });
        }
        let (rx, _) = chart_series(&big, 3600.0, RateUnit::BytesPerSec, 600);
        assert!(rx.len() <= 600, "{}", rx.len());
        assert!((rx[10][1] - 1000.0).abs() < 1e-9, "averaging preserves the level");
    }

    #[test]
    fn app_sorting_and_search() {
        let apps = vec![app(1, "Chrome", 500.0, 10.0), app(2, "Steam", 100.0, 900.0), app(3, "Discord", 50.0, 50.0), app(4, "Firefox", 300.0, 0.0)];
        let names = |v: Vec<AppUsage>| v.into_iter().map(|a| a.app_name).collect::<Vec<_>>();
        assert_eq!(names(visible_apps(&apps, AppSort::Download, "", false)), ["Chrome", "Firefox", "Steam", "Discord"]);
        assert_eq!(names(visible_apps(&apps, AppSort::Upload, "", false)), ["Steam", "Discord", "Chrome", "Firefox"]);
        assert_eq!(names(visible_apps(&apps, AppSort::Total, "", false)), ["Steam", "Chrome", "Firefox", "Discord"]);
        assert_eq!(names(visible_apps(&apps, AppSort::Name, "", false)), ["Chrome", "Discord", "Firefox", "Steam"]);
        assert_eq!(names(visible_apps(&apps, AppSort::Name, "FIRE", false)), ["Firefox"]);
        assert_eq!(names(visible_apps(&apps, AppSort::Name, "1.1.1.3", false)), ["Discord"], "search matches remote endpoints");
        assert_eq!(names(visible_apps(&apps, AppSort::Name, "2", false)), ["Steam"], "search matches pid");
        assert!(visible_apps(&apps, AppSort::Name, "nothing", false).is_empty());
    }

    #[test]
    fn grouping_merges_processes_of_one_app() {
        let apps = vec![app(10, "Chrome", 100.0, 10.0), app(11, "Chrome", 200.0, 20.0), app(12, "Chrome", 50.0, 5.0), app(20, "Steam", 10.0, 1.0)];
        let g = visible_apps(&apps, AppSort::Download, "", true);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].app_name, "Chrome");
        assert_eq!(g[0].rx_bytes_per_sec, 350.0);
        assert_eq!(g[0].connections, 3);
        assert_eq!(g[0].pid, 10);
        assert!(g[0].process_name.contains("+2 more"));
        assert_eq!(g[0].remotes.len(), 3);
    }

    #[test]
    fn speed_events_drive_state() {
        let mut m = Model::new(AppConfig::default());
        m.apply_event(ServiceEvent::SpeedTest(SpeedTestEvent::Started { run_id: 1, adapter: "wlan0".into() }));
        assert!(m.speed.running);
        m.apply_event(ServiceEvent::SpeedTest(SpeedTestEvent::Progress { run_id: 1, adapter: "wlan0".into(), phase: SpeedTestPhase::Download, mbps_now: 42.0, fraction: 0.3 }));
        assert_eq!(m.speed.progress["wlan0"].1, 42.0);
        let r = SpeedTestResult { adapter: "wlan0".into(), download_mbps: Some(90.0), unix_ms: 5, ..Default::default() };
        m.apply_event(ServiceEvent::SpeedTest(SpeedTestEvent::Finished { run_id: 1, result: r }));
        assert!(!m.speed.running);
        assert_eq!(m.speed.latest_download_per_adapter()["wlan0"], 90.0);
        m.apply_event(ServiceEvent::SpeedTest(SpeedTestEvent::Started { run_id: 2, adapter: "wlan1".into() }));
        m.apply_event(ServiceEvent::SpeedTest(SpeedTestEvent::Cancelled { run_id: 2 }));
        assert!(!m.speed.running && m.speed.progress.is_empty());
    }

    #[test]
    fn wifi_events_and_password_hygiene() {
        let mut m = Model::new(AppConfig::default());
        let dev = |n: &str| WifiDeviceInfo { iface: n.into(), ..Default::default() };
        m.apply_event(ServiceEvent::WifiDevices(vec![dev("wlan0"), dev("wlan1")]));
        assert_eq!(m.wifi_selected.as_deref(), Some("wlan0"));
        // selected adapter is unplugged → selection falls back
        m.wifi_selected = Some("wlan1".into());
        m.apply_event(ServiceEvent::WifiDevices(vec![dev("wlan0")]));
        assert_eq!(m.wifi_selected.as_deref(), Some("wlan0"));
        m.wifi_password.0 = "secret-passphrase".into();
        m.set_page(Page::Settings);
        assert!(m.wifi_password.0.is_empty(), "leaving the page wipes the typed password");
        m.wifi_password.0 = "abc".into();
        let s = m.wifi_password.take_secret();
        assert_eq!(s.expose(), "abc");
        assert!(m.wifi_password.0.is_empty());
        m.wifi_busy.insert("wlan0".into());
        m.apply_event(ServiceEvent::WifiOpResult { description: "Connect".into(), result: Err("password not accepted".into()) });
        assert!(m.wifi_busy.is_empty());
        assert_eq!(m.toasts.last().unwrap().notice.level, NoticeLevel::Error);
    }

    #[test]
    fn toasts_expire_and_logs_are_bounded() {
        let mut m = Model::new(AppConfig::default());
        m.toast(NoticeLevel::Info, "hello");
        m.expire_toasts(Instant::now() + Duration::from_secs(10));
        assert!(m.toasts.is_empty());
        for i in 0..2100 {
            m.log_local(LogLevel::Info, "t", format!("{i}"));
        }
        assert_eq!(m.logs.len(), 2000);
        assert_eq!(m.logs.front().unwrap().message, "100");
    }

    #[test]
    fn routing_events_and_active_mode_label() {
        let mut m = Model::new(AppConfig::default());
        assert!(m.active_mode_label().contains("default"));
        m.apply_event(ServiceEvent::Routing(RoutingStatus { active_mode: Some(ConnectionMode::LoadBalance), ..Default::default() }));
        assert_eq!(m.active_mode_label(), "Load balancing");
        m.apply_event(ServiceEvent::Routing(RoutingStatus { error: Some("denied".into()), ..Default::default() }));
        assert!(m.toasts.iter().any(|t| t.notice.text == "denied"));
    }

    #[test]
    fn health_events_become_toasts_and_history() {
        let mut m = Model::new(AppConfig::default());
        m.apply_event(ServiceEvent::Health(HealthEvent { unix_ms: 1, adapter: "wlan1".into(), kind: HealthEventKind::RouterDisconnected }));
        assert_eq!(m.health_events.len(), 1);
        assert_eq!(m.toasts[0].notice.level, NoticeLevel::Error);
    }

    #[test]
    fn signal_bars_and_history_series() {
        assert_eq!(signal_bars(5), 0);
        assert_eq!(signal_bars(45), 2);
        assert_eq!(signal_bars(100), 4);
        let rows = vec![
            UsageRow { period: "2026-03-02".into(), key: "wlan0".into(), rx_bytes: 10, tx_bytes: 1 },
            UsageRow { period: "2026-03-03".into(), key: "wlan0".into(), rx_bytes: 20, tx_bytes: 2 },
            UsageRow { period: "2026-03-03".into(), key: "wlan1".into(), rx_bytes: 5, tx_bytes: 5 },
        ];
        let (periods, series) = history_series(&rows);
        assert_eq!(periods, ["2026-03-02", "2026-03-03"]);
        assert_eq!(series["wlan0"], vec![(0, 11), (1, 22)]);
        assert_eq!(series["wlan1"], vec![(1, 10)]);
    }
}
