use super::speedtest::fmt_time;
use super::PageCtx;
use crate::widgets::*;
use egui::{RichText, Ui};
use netfusion_core::*;

pub fn show(ui: &mut Ui, c: &mut PageCtx) {
    let p = c.p;
    page_title(ui, &p, "System Logs", "What NetFusion has been doing, and network health events");

    card(ui, &p, |ui| {
        ui.label(RichText::new("Connection events").strong().size(16.0));
        if c.m.health_events.is_empty() {
            muted(ui, &p, "No disconnects or recoveries during this session.");
        }
        for e in c.m.health_events.iter().take(20) {
            let col = match e.kind {
                HealthEventKind::Recovered { .. } => p.good,
                HealthEventKind::HighLatency { .. } => p.warn,
                _ => p.bad,
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(fmt_time(e.unix_ms)).color(p.muted));
                ui.label(RichText::new(e.title()).color(col));
                ui.label(e.body());
            });
        }
    });
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        ui.label("Level");
        egui::ComboBox::from_id_salt("log_level").selected_text(c.m.log_min_level.label()).show_ui(ui, |ui| {
            for l in [LogLevel::Debug, LogLevel::Info, LogLevel::Warn, LogLevel::Error] {
                ui.selectable_value(&mut c.m.log_min_level, l, l.label());
            }
        });
        ui.add(egui::TextEdit::singleline(&mut c.m.log_search).hint_text("filter").desired_width(220.0));
        if ui.button("Clear").clicked() {
            c.m.logs.clear();
        }
    });
    let q = c.m.log_search.to_lowercase();
    card(ui, &p, |ui| {
        egui::ScrollArea::vertical().max_height(480.0).stick_to_bottom(true).auto_shrink([false, true]).show(ui, |ui| {
            for l in c.m.logs.iter().filter(|l| l.level >= c.m.log_min_level && (q.is_empty() || l.message.to_lowercase().contains(&q) || l.source.to_lowercase().contains(&q))) {
                let col = match l.level {
                    LogLevel::Debug => p.muted,
                    LogLevel::Info => p.text,
                    LogLevel::Warn => p.warn,
                    LogLevel::Error => p.bad,
                };
                ui.label(RichText::new(format!("{} {:5} [{}] {}", fmt_time(l.unix_ms), l.level.label(), l.source, l.message)).monospace().size(12.0).color(col));
            }
        });
    });
}
