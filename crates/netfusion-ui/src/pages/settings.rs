use super::PageCtx;
use crate::widgets::*;
use egui::{Id, RichText, Ui};
use netfusion_core::*;

pub fn show(ui: &mut Ui, c: &mut PageCtx) {
    let p = c.p;
    page_title(ui, &p, "Settings", "Stored in ~/.config/netfusion/config.toml — never contains Wi-Fi passwords");
    let before = c.m.config.clone();

    card(ui, &p, |ui| {
        ui.label(RichText::new("Appearance").strong().size(16.0));
        ui.horizontal(|ui| {
            ui.label("Theme");
            ui.radio_value(&mut c.m.config.ui.theme, ThemeMode::Dark, "Dark");
            ui.radio_value(&mut c.m.config.ui.theme, ThemeMode::Light, "Light");
        });
        ui.horizontal(|ui| {
            ui.label("Speed unit");
            unit_selector(ui, &mut c.m.config.ui.unit);
            ui.label("Chart range");
            window_selector(ui, &mut c.m.config.ui.chart_window_secs);
        });
    });
    ui.add_space(8.0);

    card(ui, &p, |ui| {
        ui.label(RichText::new("Connection health").strong().size(16.0));
        egui::Grid::new("set_health").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            let h = &mut c.m.config.health;
            ui.label("Probe every");
            ui.add(egui::DragValue::new(&mut h.interval_secs).range(2..=300).suffix(" s"));
            ui.end_row();
            ui.label("Probe timeout");
            ui.add(egui::DragValue::new(&mut h.timeout_ms).range(200..=10_000).suffix(" ms"));
            ui.end_row();
            ui.label("Failures before “down”");
            ui.add(egui::DragValue::new(&mut h.failures_before_down).range(1..=20));
            ui.end_row();
            ui.label("High-latency warning");
            ui.add(egui::DragValue::new(&mut h.high_latency_ms).range(20.0..=5000.0).suffix(" ms"));
            ui.end_row();
            ui.label("Desktop notifications");
            ui.checkbox(&mut h.notifications, "");
            ui.end_row();
        });
        let id = Id::unique("targets_text");
        let mut text: String = ui.memory_mut(|m| m.data.get_temp(id)).unwrap_or_else(|| c.m.config.health.targets.join("\n"));
        ui.label("Probe targets (host:port, one per line — TCP connect, no ICMP)");
        if ui.add(egui::TextEdit::multiline(&mut text).desired_rows(3).desired_width(260.0)).changed() {
            let targets: Vec<String> = text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
            if targets.iter().all(|t| t.rsplit_once(':').is_some_and(|(h, port)| !h.is_empty() && port.parse::<u16>().is_ok())) && !targets.is_empty() {
                c.m.config.health.targets = targets;
                c.m.settings_error = None;
            } else {
                c.m.settings_error = Some("Each probe target must look like host:port".into());
            }
        }
        ui.memory_mut(|m| m.data.insert_temp(id, text));
        if let Some(e) = &c.m.settings_error {
            ui.label(RichText::new(e).color(p.bad));
        }
    });
    ui.add_space(8.0);

    card(ui, &p, |ui| {
        ui.label(RichText::new("Speed test").strong().size(16.0));
        let s = &mut c.m.config.speedtest;
        egui::Grid::new("set_speed").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            ui.label("Seconds per direction");
            ui.add(egui::DragValue::new(&mut s.duration_secs).range(3..=60));
            ui.end_row();
            ui.label("Parallel streams");
            ui.add(egui::DragValue::new(&mut s.parallel_streams).range(1..=16));
            ui.end_row();
            ui.label("Download URL");
            ui.add(egui::TextEdit::singleline(&mut s.download_url).desired_width(360.0));
            ui.end_row();
            ui.label("Upload URL");
            ui.add(egui::TextEdit::singleline(&mut s.upload_url).desired_width(360.0));
            ui.end_row();
        });
        muted(ui, &p, "Download URL may contain {bytes}. Tests use real data and count against your quota.");
    });
    ui.add_space(8.0);

    card(ui, &p, |ui| {
        ui.label(RichText::new("Monitoring and storage").strong().size(16.0));
        ui.checkbox(&mut c.m.config.monitor.process_monitor_enabled, "Per-application monitor");
        ui.horizontal(|ui| {
            ui.label("Keep history for");
            ui.add(egui::DragValue::new(&mut c.m.config.storage.retention_days).range(7..=3650).suffix(" days"));
            if ui.button("Delete older data now").clicked() {
                c.send(UiCommand::CleanupHistory);
            }
        });
    });

    if c.m.config != before {
        // theme/unit take effect immediately; everything is persisted right away so nothing is lost on crash
        c.send(UiCommand::SaveConfig(c.m.config.clone()));
    }
}
