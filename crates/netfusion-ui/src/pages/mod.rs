pub mod adapters;
pub mod apps;
pub mod connections;
pub mod dashboard;
pub mod history;
pub mod logs;
pub mod settings;
pub mod speedtest;
pub mod wifi;

use crate::model::Model;
use crate::theme::Palette;
use netfusion_core::UiCommand;
use std::sync::mpsc::Sender;

/// Everything a page needs to draw and to talk to the services.
pub struct PageCtx<'a> {
    pub m: &'a mut Model,
    pub p: Palette,
    pub tx: &'a Sender<UiCommand>,
}

impl PageCtx<'_> {
    pub fn send(&self, c: UiCommand) {
        // The services only go away on shutdown; a failed send then is harmless.
        let _ = self.tx.send(c);
    }
}
