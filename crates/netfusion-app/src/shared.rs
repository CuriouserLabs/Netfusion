//! State shared by all background tasks.

use netfusion_core::*;
use netfusion_storage::{Store, UsageAccumulator};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Shared {
    events: Sender<ServiceEvent>,
    pub demo: bool,
    pub config: Mutex<AppConfig>,
    pub snapshot: Mutex<Option<Snapshot>>,
    pub health: Mutex<BTreeMap<String, HealthSnapshot>>,
    /// adapter → connected SSID (used as the "router" name for history)
    pub router_names: Mutex<BTreeMap<String, String>>,
    pub store: Option<Mutex<Store>>,
    pub acc: Mutex<UsageAccumulator>,
    shutdown: AtomicBool,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Shared {
    pub fn new(events: Sender<ServiceEvent>, config: AppConfig, demo: bool, store: Option<Store>) -> Self {
        Self {
            events,
            demo,
            config: Mutex::new(config),
            snapshot: Mutex::new(None),
            health: Mutex::new(BTreeMap::new()),
            router_names: Mutex::new(BTreeMap::new()),
            store: store.map(Mutex::new),
            acc: Mutex::new(UsageAccumulator::new()),
            shutdown: AtomicBool::new(false),
        }
    }

    pub fn emit(&self, ev: ServiceEvent) {
        let _ = self.events.send(ev);
    }

    pub fn cfg(&self) -> AppConfig {
        self.config.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn log(&self, level: LogLevel, source: &str, message: impl Into<String>) {
        let message = message.into();
        if level >= LogLevel::Info {
            eprintln!("[{}] {source}: {message}", level.label());
        }
        self.emit(ServiceEvent::Log(LogEntry { unix_ms: now_ms(), level, source: source.into(), message }));
    }

    pub fn notice(&self, level: NoticeLevel, text: impl Into<String>) {
        self.emit(ServiceEvent::Notice(UserNotice::new(level, text)));
    }

    pub fn shutting_down(&self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
    }

    pub fn request_shutdown(&self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }

    /// Run `f` with the database, if one is open.
    pub fn with_store<T>(&self, f: impl FnOnce(&mut Store) -> T) -> Option<T> {
        let m = self.store.as_ref()?;
        let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
        Some(f(&mut g))
    }

    /// Write buffered usage to the database.
    pub fn flush_usage(&self) {
        let now = (now_ms() / 1000) as i64;
        let mut acc = self.acc.lock().unwrap_or_else(|e| e.into_inner());
        if acc.is_empty() {
            return;
        }
        if let Some(Err(e)) = self.with_store(|s| acc.flush(s, now)) {
            drop(acc);
            self.log(LogLevel::Error, "storage", format!("could not save usage: {e}"));
        }
    }
}
