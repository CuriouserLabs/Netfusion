//! Linux network adapter discovery, kernel counter sampling, throughput calculation and
//! per-interface connection health probing.
//!
//! Everything reads native kernel interfaces (`/sys/class/net`, `/proc/net/dev`, `/proc/net/route`,
//! udev's database) — no external commands are spawned.

pub mod demo;
pub mod engine;
pub mod error;
pub mod health;
pub mod procnet;
pub mod provider;
pub mod route;
pub mod sysfs;

pub use engine::StatsEngine;
pub use error::{NetworkError, NetworkResult};
pub use health::{HealthTracker, ProbeBackend, ProbeError, TcpProbe};
pub use provider::{LinuxNetworkProvider, MockNetworkProvider, NetworkProvider};
