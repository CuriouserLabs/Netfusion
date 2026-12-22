//! Message types exchanged between the GUI thread and the Tokio background services.

use crate::config::{AppConfig, ConnectionMode, RoutingConfig};
use crate::model::*;
use crate::secret::SecretString;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub enum WifiCommand {
    /// Re-read devices and saved connections.
    Refresh,
    Scan {
        iface: String,
    },
    Connect {
        iface: String,
        ssid: String,
        password: Option<SecretString>,
    },
    Disconnect {
        iface: String,
    },
    Reconnect {
        iface: String,
        uuid: String,
    },
    SetEnabled {
        iface: String,
        enabled: bool,
    },
    SetAutoconnect {
        uuid: String,
        autoconnect: bool,
    },
    Forget {
        uuid: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpeedTestTarget {
    /// One adapter (= one router).
    Adapter(String),
    /// Every connected uplink, one after another.
    AllSeparately,
    /// Every connected uplink at the same time; results are summed.
    Combined,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportFormat {
    Csv,
    Json,
}

/// Commands the GUI sends to the background services.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum UiCommand {
    Wifi(WifiCommand),
    StartSpeedTest(SpeedTestTarget),
    CancelSpeedTest,
    /// Validate and show what applying this routing configuration would do. Changes nothing.
    PreviewRouting(RoutingConfig),
    ApplyRouting(RoutingConfig),
    RestoreDefaultRouting,
    SaveConfig(AppConfig),
    QueryHistory(HistoryQuery),
    ExportHistory {
        query: HistoryQuery,
        format: ExportFormat,
        path: PathBuf,
    },
    /// Delete rows older than the configured retention right now.
    CleanupHistory,
    /// Start the application configured under `routing.app_preferences` inside its own cgroup scope so
    /// that its *new* connections follow the preferred adapter.
    LaunchApp {
        app_id: String,
    },
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RoutingStatus {
    /// The mode that is actually applied to the kernel right now (None = system default routing).
    pub active_mode: Option<ConnectionMode>,
    pub plan_preview: Vec<String>,
    pub notes: Vec<String>,
    pub error: Option<String>,
    /// `true` when a preview was requested and nothing has been changed.
    pub preview_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserNotice {
    pub level: NoticeLevel,
    pub text: String,
}

impl UserNotice {
    pub fn new(level: NoticeLevel, text: impl Into<String>) -> Self {
        Self { level, text: text.into() }
    }
}

/// Events the background services send to the GUI.
#[derive(Debug, Clone)]
pub enum ServiceEvent {
    Snapshot(Snapshot),
    Processes {
        apps: Vec<AppUsage>,
        status: ProcessMonitorStatus,
    },
    WifiDevices(Vec<WifiDeviceInfo>),
    WifiSaved(Vec<SavedConnection>),
    WifiScan {
        iface: String,
        result: Result<Vec<AccessPoint>, String>,
    },
    /// Result of a Wi-Fi operation, for toasts and logs.
    WifiOpResult {
        description: String,
        result: Result<(), String>,
    },
    /// `None` provider means NetworkManager is not available.
    WifiAvailability {
        available: bool,
        reason: Option<String>,
    },
    Health(HealthEvent),
    SpeedTest(SpeedTestEvent),
    Routing(RoutingStatus),
    History {
        query: HistoryQuery,
        rows: Vec<UsageRow>,
    },
    ExportDone {
        path: PathBuf,
        result: Result<usize, String>,
    },
    SpeedTestHistory(Vec<SpeedTestResult>),
    Log(LogEntry),
    Notice(UserNotice),
    /// The data source is simulated (demo mode). Shown as a permanent banner.
    DemoMode(bool),
}
