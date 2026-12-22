use crate::store::{StorageError, StorageResult};
use netfusion_core::{ExportFormat, UsageRow};
use std::path::Path;

fn csv_field(s: &str) -> String {
    // RFC 4180 quoting, plus neutralise spreadsheet formula injection (=,+,-,@ at the start)
    let needs_guard = matches!(s.chars().next(), Some('=' | '+' | '-' | '@'));
    let s = if needs_guard { format!("'{s}") } else { s.to_string() };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

pub fn rows_to_csv(rows: &[UsageRow]) -> String {
    let mut out = String::from("period,key,rx_bytes,tx_bytes,total_bytes\n");
    for r in rows {
        out.push_str(&format!("{},{},{},{},{}\n", csv_field(&r.period), csv_field(&r.key), r.rx_bytes, r.tx_bytes, r.rx_bytes + r.tx_bytes));
    }
    out
}

pub fn rows_to_json(rows: &[UsageRow]) -> String {
    serde_json::to_string_pretty(rows).unwrap_or_else(|_| "[]".into())
}

/// Write `rows` to `path`. Returns the number of rows written.
pub fn write_export(rows: &[UsageRow], format: ExportFormat, path: &Path) -> StorageResult<usize> {
    let text = match format {
        ExportFormat::Csv => rows_to_csv(rows),
        ExportFormat::Json => rows_to_json(rows),
    };
    std::fs::write(path, text).map_err(|e| StorageError::Export { path: path.display().to_string(), message: e.to_string() })?;
    Ok(rows.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(period: &str, key: &str, rx: u64, tx: u64) -> UsageRow {
        UsageRow { period: period.into(), key: key.into(), rx_bytes: rx, tx_bytes: tx }
    }

    #[test]
    fn csv_format_and_escaping() {
        let csv = rows_to_csv(&[row("2026-03-02", "wlan0", 10, 5), row("2026-03-02", "Weird, \"name\"", 1, 2), row("2026-03-03", "=HYPERLINK(1)", 0, 0)]);
        let lines: Vec<_> = csv.lines().collect();
        assert_eq!(lines[0], "period,key,rx_bytes,tx_bytes,total_bytes");
        assert_eq!(lines[1], "2026-03-02,wlan0,10,5,15");
        assert_eq!(lines[2], "2026-03-02,\"Weird, \"\"name\"\"\",1,2,3");
        assert!(lines[3].contains("'=HYPERLINK"), "formula injection guarded");
    }

    #[test]
    fn json_round_trip_and_file_export() {
        let rows = vec![row("2026-03", "wlan1", 7, 8)];
        let back: Vec<UsageRow> = serde_json::from_str(&rows_to_json(&rows)).unwrap();
        assert_eq!(back, rows);
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("out.csv");
        assert_eq!(write_export(&rows, ExportFormat::Csv, &p).unwrap(), 1);
        assert!(std::fs::read_to_string(&p).unwrap().contains("wlan1"));
        assert!(write_export(&rows, ExportFormat::Json, &d.path().join("no/such/dir/x.json")).is_err());
    }
}
