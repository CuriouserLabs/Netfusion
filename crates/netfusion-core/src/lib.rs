//! Shared domain models, configuration, unit formatting and message types.
//!
//! This crate has no system integration: everything here is plain data plus pure
//! functions, which keeps it trivially testable and lets the UI crate depend on it
//! without pulling in any Linux-specific code.

pub mod config;
pub mod error;
pub mod events;
pub mod model;
pub mod secret;
pub mod stats;
pub mod units;

pub use config::*;
pub use error::*;
pub use events::*;
pub use model::*;
pub use secret::SecretString;
pub use stats::*;
pub use units::*;
