//! Per-application network accounting.
//!
//! # How it works (and what it can honestly claim)
//!
//! * **Per-connection byte counters** come from the kernel's `NETLINK_SOCK_DIAG` interface
//!   (`INET_DIAG_INFO` → `tcp_info.tcpi_bytes_acked` / `tcpi_bytes_received`, Linux ≥ 4.1). No root
//!   is needed and nothing is sniffed.
//! * **Socket → process attribution** walks `/proc/<pid>/fd` and matches `socket:[inode]`. A normal
//!   user can read only their *own* processes' fd tables, so sockets of other users' processes are
//!   reported as **unattributed** (never guessed). A privileged helper could lift that limit.
//! * **TCP only.** UDP/QUIC sockets carry no byte counters in sock_diag, so QUIC-heavy traffic
//!   (e.g. YouTube in Chrome) is *not* visible here. Exact accounting of everything would need an
//!   eBPF program (cgroup/skb or kprobes) loaded by a privileged helper — see `docs/ARCHITECTURE.md`.
//! * Bytes of a connection that closes between two samples are lost; totals are "observed since
//!   NetFusion started" and are a lower bound.

pub mod apps;
pub mod demo;
pub mod engine;
pub mod error;
pub mod procfs;
pub mod sockdiag;

pub use engine::{OwnerSource, ProcessMonitor, SocketSource, SystemOwners, SystemSockets};
pub use error::{MonitorError, MonitorResult};
