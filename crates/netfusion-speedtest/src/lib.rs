//! Real, interface-bound speed tests.
//!
//! * Every connection of a test is forced out of the **selected adapter** (`SO_BINDTODEVICE`, via
//!   reqwest's `interface()` and the TCP latency probes). If the adapter is missing or cannot be bound,
//!   the test **fails** — it never silently falls back to the default route.
//! * Numbers are measured: download/upload are bytes actually moved divided by elapsed time after a
//!   short warm-up; latency/jitter/loss come from timed TCP handshakes. A phase that fails leaves its
//!   value empty. Nothing is estimated or invented.
//! * Test servers are configuration (`SpeedTestConfig`), not hard-coded.

mod latency;
mod runner;
mod transfer;

pub use latency::{summarize_latency, LatencyStats};
pub use runner::{run_combined, run_test, CancelFlag};
pub use transfer::{mbps, TransferKind};
