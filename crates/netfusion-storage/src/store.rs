use netfusion_core::{Granularity, HealthEvent, HistoryDimension, HistoryQuery, SpeedTestResult, UsageRow};
use rusqlite::{params, Connection};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("could not create the data directory {path}: {source}")]
    CreateDir {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("export failed for {path}: {message}")]
    Export { path: String, message: String },
}

pub type StorageResult<T> = Result<T, StorageError>;

const BUCKET_SECS: i64 = 3600;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS usage (
    bucket  INTEGER NOT NULL,
    adapter TEXT    NOT NULL,
    router  TEXT    NOT NULL,
    rx      INTEGER NOT NULL DEFAULT 0,
    tx      INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (bucket, adapter, router)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS app_usage (
    bucket INTEGER NOT NULL,
    app    TEXT    NOT NULL,
    rx     INTEGER NOT NULL DEFAULT 0,
    tx     INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (bucket, app)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS health_events (
    id      INTEGER PRIMARY KEY,
    ts      INTEGER NOT NULL,
    adapter TEXT    NOT NULL,
    kind    TEXT    NOT NULL,
    detail  TEXT    NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_health_ts ON health_events(ts);
CREATE TABLE IF NOT EXISTS speedtests (
    id       INTEGER PRIMARY KEY,
    ts       INTEGER NOT NULL,
    adapter  TEXT    NOT NULL,
    server   TEXT    NOT NULL,
    down     REAL,
    up       REAL,
    latency  REAL,
    jitter   REAL,
    loss     REAL,
    duration REAL    NOT NULL,
    error    TEXT
);
CREATE INDEX IF NOT EXISTS idx_speed_ts ON speedtests(ts);
PRAGMA user_version = 1;
";

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> StorageResult<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| StorageError::CreateDir { path: dir.display().to_string(), source: e })?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> StorageResult<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> StorageResult<Self> {
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    fn bucket(ts: i64) -> i64 {
        ts - ts.rem_euclid(BUCKET_SECS)
    }

    /// Add traffic to the hour containing `ts` (unix seconds). Upserts.
    pub fn add_usage(&self, ts: i64, adapter: &str, router: &str, rx: u64, tx: u64) -> StorageResult<()> {
        self.conn.execute(
            "INSERT INTO usage(bucket, adapter, router, rx, tx) VALUES (?1,?2,?3,?4,?5)
             ON CONFLICT(bucket, adapter, router) DO UPDATE SET rx = rx + excluded.rx, tx = tx + excluded.tx",
            params![Self::bucket(ts), adapter, router, rx as i64, tx as i64],
        )?;
        Ok(())
    }

    pub fn add_app_usage(&self, ts: i64, app: &str, rx: u64, tx: u64) -> StorageResult<()> {
        self.conn.execute(
            "INSERT INTO app_usage(bucket, app, rx, tx) VALUES (?1,?2,?3,?4)
             ON CONFLICT(bucket, app) DO UPDATE SET rx = rx + excluded.rx, tx = tx + excluded.tx",
            params![Self::bucket(ts), app, rx as i64, tx as i64],
        )?;
        Ok(())
    }

    /// Run several writes in one transaction (used when flushing the in-memory accumulator).
    pub fn transaction<T>(&mut self, f: impl FnOnce(&Store) -> StorageResult<T>) -> StorageResult<T> {
        self.conn.execute_batch("BEGIN")?;
        match f(self) {
            Ok(v) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(v)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    pub fn log_health_event(&self, e: &HealthEvent) -> StorageResult<()> {
        self.conn.execute("INSERT INTO health_events(ts, adapter, kind, detail) VALUES (?1,?2,?3,?4)", params![(e.unix_ms / 1000) as i64, e.adapter, e.tag(), e.body()])?;
        Ok(())
    }

    /// Latest health events: `(unix_ms, adapter, kind, detail)`.
    pub fn recent_health_events(&self, limit: usize) -> StorageResult<Vec<(u64, String, String, String)>> {
        let mut st = self.conn.prepare("SELECT ts, adapter, kind, detail FROM health_events ORDER BY ts DESC, id DESC LIMIT ?1")?;
        let rows = st.query_map([limit as i64], |r| Ok((r.get::<_, i64>(0)? as u64 * 1000, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn save_speedtest(&self, r: &SpeedTestResult) -> StorageResult<()> {
        self.conn.execute(
            "INSERT INTO speedtests(ts, adapter, server, down, up, latency, jitter, loss, duration, error) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![(r.unix_ms / 1000) as i64, r.adapter, r.server, r.download_mbps, r.upload_mbps, r.latency_ms, r.jitter_ms, r.loss_pct, r.duration_secs, r.error],
        )?;
        Ok(())
    }

    pub fn recent_speedtests(&self, limit: usize) -> StorageResult<Vec<SpeedTestResult>> {
        let mut st = self.conn.prepare("SELECT ts, adapter, server, down, up, latency, jitter, loss, duration, error FROM speedtests ORDER BY ts DESC, id DESC LIMIT ?1")?;
        let rows = st.query_map([limit as i64], |r| {
            Ok(SpeedTestResult {
                unix_ms: r.get::<_, i64>(0)? as u64 * 1000,
                adapter: r.get(1)?,
                server: r.get(2)?,
                download_mbps: r.get(3)?,
                upload_mbps: r.get(4)?,
                latency_ms: r.get(5)?,
                jitter_ms: r.get(6)?,
                loss_pct: r.get(7)?,
                duration_secs: r.get(8)?,
                error: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Aggregate usage. `now` is unix seconds (injected for testability).
    pub fn query_usage(&self, q: &HistoryQuery, now: i64) -> StorageResult<Vec<UsageRow>> {
        let fmt = match q.granularity {
            Granularity::Daily => "%Y-%m-%d",
            Granularity::Weekly => "%Y-W%W",
            Granularity::Monthly => "%Y-%m",
        };
        let since = now - i64::from(q.days.max(1)) * 86_400;
        let (table, key_expr) = match q.dimension {
            HistoryDimension::Adapter => ("usage", "adapter"),
            HistoryDimension::Router => ("usage", "router"),
            HistoryDimension::Application => ("app_usage", "app"),
            HistoryDimension::Total => ("usage", "'all'"),
        };
        // `fmt`, `table` and `key_expr` are compile-time constants chosen from enums above, never user text.
        let sql = format!(
            "SELECT strftime('{fmt}', bucket, 'unixepoch', 'localtime') AS period, {key_expr} AS k, SUM(rx), SUM(tx)
             FROM {table} WHERE bucket >= ?1 GROUP BY period, k ORDER BY period ASC, k ASC"
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([since], |r| Ok(UsageRow { period: r.get(0)?, key: r.get(1)?, rx_bytes: r.get::<_, i64>(2)? as u64, tx_bytes: r.get::<_, i64>(3)? as u64 }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Delete everything older than `retention_days`. Returns the number of rows removed.
    pub fn cleanup(&self, retention_days: u32, now: i64) -> StorageResult<usize> {
        let cutoff = now - i64::from(retention_days.max(1)) * 86_400;
        let mut n = 0;
        n += self.conn.execute("DELETE FROM usage WHERE bucket < ?1", [cutoff])?;
        n += self.conn.execute("DELETE FROM app_usage WHERE bucket < ?1", [cutoff])?;
        n += self.conn.execute("DELETE FROM health_events WHERE ts < ?1", [cutoff])?;
        n += self.conn.execute("DELETE FROM speedtests WHERE ts < ?1", [cutoff])?;
        Ok(n)
    }

    pub fn row_counts(&self) -> StorageResult<(i64, i64, i64, i64)> {
        let c = |t: &str| -> rusqlite::Result<i64> { self.conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0)) };
        Ok((c("usage")?, c("app_usage")?, c("health_events")?, c("speedtests")?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use netfusion_core::HealthEventKind;

    // 2026-03-02 12:00:00 UTC (a Monday); noon keeps the local date stable in any time zone
    const MON: i64 = 1_772_452_800;
    const DAY: i64 = 86_400;

    fn q(g: Granularity, d: HistoryDimension) -> HistoryQuery {
        HistoryQuery { granularity: g, dimension: d, days: 400 }
    }

    #[test]
    fn upsert_accumulates_within_an_hour_bucket() {
        let s = Store::open_in_memory().unwrap();
        s.add_usage(MON, "wlan0", "HomeNet", 100, 10).unwrap();
        s.add_usage(MON + 600, "wlan0", "HomeNet", 50, 5).unwrap();
        let rows = s.query_usage(&q(Granularity::Daily, HistoryDimension::Adapter), MON + 1000).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].rx_bytes, rows[0].tx_bytes), (150, 15));
        assert_eq!(s.row_counts().unwrap().0, 1, "same hour => one row");
    }

    #[test]
    fn daily_weekly_monthly_grouping() {
        let s = Store::open_in_memory().unwrap();
        s.add_usage(MON, "wlan0", "A", 1000, 0).unwrap(); // 2026-03-02
        s.add_usage(MON + DAY, "wlan0", "A", 2000, 0).unwrap(); // 03-03 same week
        s.add_usage(MON + 7 * DAY, "wlan0", "A", 4000, 0).unwrap(); // next week
        s.add_usage(MON + 40 * DAY, "wlan0", "A", 8000, 0).unwrap(); // April
        let now = MON + 41 * DAY;
        let d = s.query_usage(&q(Granularity::Daily, HistoryDimension::Total), now).unwrap();
        assert_eq!(d.len(), 4);
        assert_eq!(d[0].period, "2026-03-02");
        let w = s.query_usage(&q(Granularity::Weekly, HistoryDimension::Total), now).unwrap();
        assert_eq!(w.len(), 3);
        assert_eq!(w[0].rx_bytes, 3000);
        let m = s.query_usage(&q(Granularity::Monthly, HistoryDimension::Total), now).unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].period, "2026-03");
        assert_eq!(m[0].rx_bytes, 7000);
        assert_eq!(m[1].rx_bytes, 8000);
        assert_eq!(m[0].key, "all");
    }

    #[test]
    fn per_adapter_per_router_per_app() {
        let s = Store::open_in_memory().unwrap();
        s.add_usage(MON, "wlan0", "RouterA", 10, 1).unwrap();
        s.add_usage(MON, "wlan1", "RouterB", 20, 2).unwrap();
        s.add_usage(MON, "wlan1", "RouterC", 30, 3).unwrap();
        s.add_app_usage(MON, "Google Chrome", 500, 50).unwrap();
        s.add_app_usage(MON, "Steam", 900, 10).unwrap();
        let by_adapter = s.query_usage(&q(Granularity::Daily, HistoryDimension::Adapter), MON).unwrap();
        assert_eq!(by_adapter.iter().map(|r| (r.key.as_str(), r.rx_bytes)).collect::<Vec<_>>(), [("wlan0", 10), ("wlan1", 50)]);
        let by_router = s.query_usage(&q(Granularity::Daily, HistoryDimension::Router), MON).unwrap();
        assert_eq!(by_router.len(), 3);
        let by_app = s.query_usage(&q(Granularity::Daily, HistoryDimension::Application), MON).unwrap();
        assert_eq!(by_app.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(), ["Google Chrome", "Steam"]);
    }

    #[test]
    fn days_window_filters_old_data() {
        let s = Store::open_in_memory().unwrap();
        s.add_usage(MON, "wlan0", "A", 1, 1).unwrap();
        s.add_usage(MON + 20 * DAY, "wlan0", "A", 2, 2).unwrap();
        let now = MON + 21 * DAY;
        let r = s.query_usage(&HistoryQuery { days: 7, ..q(Granularity::Daily, HistoryDimension::Total) }, now).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].rx_bytes, 2);
    }

    #[test]
    fn cleanup_removes_only_old_rows() {
        let s = Store::open_in_memory().unwrap();
        let now = MON + 400 * DAY;
        s.add_usage(MON, "wlan0", "A", 1, 1).unwrap();
        s.add_usage(now - DAY, "wlan0", "A", 1, 1).unwrap();
        s.add_app_usage(MON, "x", 1, 1).unwrap();
        s.log_health_event(&HealthEvent { unix_ms: MON as u64 * 1000, adapter: "wlan0".into(), kind: HealthEventKind::RouterDisconnected }).unwrap();
        s.save_speedtest(&SpeedTestResult { unix_ms: MON as u64 * 1000, adapter: "wlan0".into(), server: "s".into(), duration_secs: 1.0, ..Default::default() }).unwrap();
        let removed = s.cleanup(365, now).unwrap();
        assert_eq!(removed, 4);
        assert_eq!(s.row_counts().unwrap(), (1, 0, 0, 0));
    }

    #[test]
    fn speedtest_and_health_round_trip() {
        let s = Store::open_in_memory().unwrap();
        let r = SpeedTestResult {
            unix_ms: 5_000_000,
            adapter: "wlan1".into(),
            server: "example".into(),
            download_mbps: Some(93.5),
            upload_mbps: None,
            latency_ms: Some(12.5),
            jitter_ms: Some(1.5),
            loss_pct: Some(0.0),
            duration_secs: 9.0,
            error: Some("upload failed".into()),
        };
        s.save_speedtest(&r).unwrap();
        let back = s.recent_speedtests(10).unwrap();
        assert_eq!(back, vec![r]);
        s.log_health_event(&HealthEvent { unix_ms: 9_000_000, adapter: "wlan1".into(), kind: HealthEventKind::Recovered { downtime_secs: 7.0 } }).unwrap();
        let ev = s.recent_health_events(5).unwrap();
        assert_eq!(ev[0].1, "wlan1");
        assert_eq!(ev[0].2, "recovered");
    }

    #[test]
    fn file_database_persists_and_creates_directories() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a/b/db.sqlite3");
        {
            let s = Store::open(&p).unwrap();
            s.add_usage(MON, "wlan0", "A", 5, 6).unwrap();
        }
        let s = Store::open(&p).unwrap();
        assert_eq!(s.row_counts().unwrap().0, 1);
    }

    #[test]
    fn failed_transaction_rolls_back() {
        let mut s = Store::open_in_memory().unwrap();
        let r: StorageResult<()> = s.transaction(|st| {
            st.add_usage(MON, "wlan0", "A", 1, 1)?;
            Err(StorageError::Export { path: "x".into(), message: "boom".into() })
        });
        assert!(r.is_err());
        assert_eq!(s.row_counts().unwrap().0, 0);
    }

    #[test]
    fn opening_an_unwritable_location_gives_a_clear_error() {
        let e = Store::open(Path::new("/proc/definitely/not/writable/db.sqlite3")).err().unwrap();
        assert!(e.to_string().contains("data directory") || e.to_string().contains("database"));
    }
}
