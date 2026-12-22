//! Routing configuration → typed, validated, **reversible** plans.
//!
//! * [`plan::build_plan`] turns a [`netfusion_core::RoutingConfig`] plus the live uplink state into a
//!   [`ops::Plan`] — a list of strongly typed operations, never free-form shell text.
//! * [`ops::Plan::validate`] re-checks every field against the NetFusion-owned namespace (routing
//!   table numbers, rule priorities, firewall marks, metrics). The privileged helper calls it again,
//!   so a compromised GUI cannot make the helper touch anything outside that namespace.
//! * [`exec`] applies a plan through an [`exec::Executor`], records an inverse for every step in a
//!   state file, and can roll everything back ([`exec::restore`]) — also after a crash.
//!
//! What this can and cannot do is described in `docs/LIMITATIONS.md`: it balances *flows* across
//! links and can pin *new* connections of an application to a link; it cannot speed up a single TCP
//! stream and cannot move already-established connections.

pub mod error;
pub mod exec;
pub mod ops;
pub mod plan;

pub use error::{RoutingError, RoutingResult};
pub use exec::{apply, restore, Executor, RealExecutor};
pub use ops::{CommandSpec, Op, Plan, Program};
pub use plan::{build_plan, PlanInput, UplinkState};
