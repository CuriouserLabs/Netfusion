use super::PageCtx;
use crate::widgets::*;
use egui::{RichText, Ui};
use netfusion_core::*;

pub fn show(ui: &mut Ui, c: &mut PageCtx) {
    let p = c.p;
    page_title(ui, &p, "Dashboard", "Live traffic across all of your connections");
    let unit = c.m.config.ui.unit;
    let Some(snap) = c.m.snapshot.clone() else {
        card(ui, &p, |ui| muted(ui, &p, "Waiting for the first measurement…"));
        return;
    };

    // summary cards
    card(ui, &p, |ui| {
        ui.horizontal_wrapped(|ui| {
            stat(ui, &p, "Total download", rate(snap.total_rx_rate(), unit), Some(p.rx));
            ui.add_space(24.0);
            stat(ui, &p, "Total upload", rate(snap.total_tx_rate(), unit), Some(p.tx));
            ui.add_space(24.0);
            stat(ui, &p, "Active connections", snap.active_connections().to_string(), None);
            ui.add_space(24.0);
            stat(ui, &p, "Avg latency", snap.mean_latency_ms().map(|l| format!("{l:.0} ms")).unwrap_or_else(|| "—".into()), None);
            ui.add_space(24.0);
            stat(ui, &p, "Packet loss", snap.mean_loss_pct().map(|l| format!("{l:.1} %")).unwrap_or_else(|| "—".into()), None);
            ui.add_space(24.0);
            stat(ui, &p, "Longest uptime", snap.max_uptime_secs().map(format_duration).unwrap_or_else(|| "—".into()), None);
            ui.add_space(24.0);
            let (txt, col) = match snap.internet_available() {
                Some(true) => ("Online", p.good),
                Some(false) => ("Offline", p.bad),
                None => ("Checking…", p.muted),
            };
            stat(ui, &p, "Internet", txt, Some(col));
            ui.add_space(24.0);
            stat(ui, &p, "Routing mode", c.m.active_mode_label(), None);
        });
    });
    ui.add_space(8.0);

    // combined chart
    card(ui, &p, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Combined throughput").strong().size(16.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut unit_v = c.m.config.ui.unit;
                unit_selector(ui, &mut unit_v);
                let mut w = c.m.config.ui.chart_window_secs;
                window_selector(ui, &mut w);
                if unit_v != c.m.config.ui.unit || w != c.m.config.ui.chart_window_secs {
                    c.m.config.ui.unit = unit_v;
                    c.m.config.ui.chart_window_secs = w;
                    c.send(UiCommand::SaveConfig(c.m.config.clone()));
                }
            });
        });
        rate_plot(ui, &p, "total_plot", &c.m.total_hist, c.m.config.ui.chart_window_secs, c.m.config.ui.unit, 220.0);
    });
    ui.add_space(8.0);

    // per-adapter cards
    ui.label(RichText::new("Connections").strong().size(16.0));
    let unit = c.m.config.ui.unit;
    let window = c.m.config.ui.chart_window_secs;
    for a in snap.uplinks() {
        card(ui, &p, |ui| {
            ui.horizontal(|ui| {
                let (col, state) = match (a.info.is_up(), a.health.online) {
                    (false, _) => (p.bad, "Disconnected"),
                    (true, Some(true)) => (p.good, "Online"),
                    (true, Some(false)) => (p.warn, "No internet"),
                    (true, None) => (p.muted, "Checking…"),
                };
                status_dot(ui, col);
                ui.label(RichText::new(c.m.config.friendly_adapter_name(&a.info.name)).strong().size(16.0));
                ui.label(RichText::new(format!("{} · {}", a.info.kind.label(), a.info.name)).color(p.muted));
                ui.label(RichText::new(state).color(col));
                if let Some(r) = &a.router {
                    ui.label(RichText::new(format!("router: {r}")).color(p.muted));
                }
            });
            ui.horizontal_wrapped(|ui| {
                stat(ui, &p, "Download", rate(a.throughput.rx_bytes_per_sec, unit), Some(p.rx));
                ui.add_space(18.0);
                stat(ui, &p, "Upload", rate(a.throughput.tx_bytes_per_sec, unit), Some(p.tx));
                ui.add_space(18.0);
                stat(ui, &p, "Latency", a.health.latency_ms.map(|l| format!("{l:.0} ms")).unwrap_or_else(|| "—".into()), None);
                ui.add_space(18.0);
                stat(ui, &p, "Jitter", a.health.jitter_ms.map(|l| format!("{l:.1} ms")).unwrap_or_else(|| "—".into()), None);
                ui.add_space(18.0);
                stat(ui, &p, "Loss", if a.health.probes_in_window > 0 { format!("{:.0} %", a.health.loss_pct) } else { "—".into() }, None);
                ui.add_space(18.0);
                stat(ui, &p, "Downloaded", format_bytes(a.counters.rx_bytes), None);
                ui.add_space(18.0);
                stat(ui, &p, "Uploaded", format_bytes(a.counters.tx_bytes), None);
                ui.add_space(18.0);
                stat(ui, &p, "Interruptions", a.health.interruptions.to_string(), None);
            });
            if let Some(h) = c.m.adapter_hist.get(&a.info.name) {
                rate_plot(ui, &p, &format!("plot_{}", a.info.name), h, window, unit, 110.0);
            }
        });
        ui.add_space(6.0);
    }
    if snap.uplinks().next().is_none() {
        card(ui, &p, |ui| muted(ui, &p, "No Wi-Fi or Ethernet adapters were found."));
    }
}
