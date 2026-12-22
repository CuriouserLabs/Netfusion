use super::PageCtx;
use crate::widgets::*;
use egui::{Grid, RichText, Ui};
use netfusion_core::*;

fn or_dash(o: Option<String>) -> String {
    o.unwrap_or_else(|| "—".into())
}

pub fn show(ui: &mut Ui, c: &mut PageCtx) {
    let p = c.p;
    page_title(ui, &p, "Network Adapters", "Every detected adapter, with live counters");
    let Some(snap) = c.m.snapshot.clone() else {
        card(ui, &p, |ui| muted(ui, &p, "Waiting for the first measurement…"));
        return;
    };
    let unit = c.m.config.ui.unit;
    for a in snap.adapters.iter().filter(|a| a.info.kind != AdapterKind::Loopback) {
        let key = format!("adapter:{}", a.info.name);
        card(ui, &p, |ui| {
            ui.horizontal(|ui| {
                status_dot(ui, if a.info.is_up() { p.good } else { p.bad });
                let mut name = c.m.friendly(&key, &a.info.name);
                ui.label(RichText::new("Name").color(p.muted));
                if ui.add(egui::TextEdit::singleline(&mut name).desired_width(180.0)).lost_focus() {
                    let name = name.trim().to_string();
                    if name.is_empty() || name == a.info.name {
                        c.m.config.friendly_names.remove(&key);
                    } else {
                        c.m.config.friendly_names.insert(key.clone(), name);
                    }
                    c.send(UiCommand::SaveConfig(c.m.config.clone()));
                }
                ui.label(RichText::new(format!("{} · {}", a.info.kind.label(), a.info.link_state.label())).color(p.muted));
                if a.info.is_usb {
                    ui.label(RichText::new("USB").color(p.accent));
                }
            });
            Grid::new(format!("grid_{}", a.info.name)).num_columns(4).spacing([24.0, 6.0]).show(ui, |ui| {
                let kv = |ui: &mut Ui, k: &str, v: String| {
                    ui.label(RichText::new(k).color(p.muted));
                    ui.label(v);
                };
                kv(ui, "Interface", a.info.name.clone());
                kv(ui, "Model", or_dash(a.info.model.clone()));
                ui.end_row();
                kv(ui, "MAC address", or_dash(a.info.mac.clone()));
                kv(ui, "Driver", or_dash(a.info.driver.clone()));
                ui.end_row();
                kv(ui, "IPv4", if a.info.ipv4.is_empty() { "—".into() } else { a.info.ipv4.join(", ") });
                kv(ui, "Gateway", or_dash(a.info.gateway.clone()));
                ui.end_row();
                kv(ui, "Link speed", or_dash(a.info.link_speed_mbps.map(|s| format!("{s} Mbit/s"))));
                kv(ui, "MTU", or_dash(a.info.mtu.map(|m| m.to_string())));
                ui.end_row();
                kv(ui, "Download now", rate(a.throughput.rx_bytes_per_sec, unit));
                kv(ui, "Upload now", rate(a.throughput.tx_bytes_per_sec, unit));
                ui.end_row();
                kv(ui, "Received", format!("{} ({} packets)", format_bytes(a.counters.rx_bytes), a.counters.rx_packets));
                kv(ui, "Sent", format!("{} ({} packets)", format_bytes(a.counters.tx_bytes), a.counters.tx_packets));
                ui.end_row();
                kv(ui, "Errors rx / tx", format!("{} / {}", a.counters.rx_errors, a.counters.tx_errors));
                kv(ui, "Dropped rx / tx", format!("{} / {}", a.counters.rx_dropped, a.counters.tx_dropped));
                ui.end_row();
                kv(ui, "Uptime", or_dash(a.uptime_secs.map(format_duration)));
                kv(ui, "Router", or_dash(a.router.clone()));
                ui.end_row();
            });
        });
        ui.add_space(6.0);
    }
}
