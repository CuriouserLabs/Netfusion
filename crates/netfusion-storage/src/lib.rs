//! SQLite persistence: bandwidth history (hourly buckets), per-application usage, health events and
//! speed-test results, with CSV/JSON export and retention clean-up.

mod accumulator;
mod export;
mod store;

pub use accumulator::UsageAccumulator;
pub use export::{rows_to_csv, rows_to_json, write_export};
pub use store::{StorageError, StorageResult, Store};
