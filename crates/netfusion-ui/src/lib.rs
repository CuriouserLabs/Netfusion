//! NetFusion user interface (egui/eframe). Depends only on `netfusion-core`: all system access happens in
//! background services that talk to this crate via [`UiLink`].

mod app;
pub mod model;
mod pages;
mod theme;
mod widgets;

pub use app::{run, NetFusionApp, UiLink};
