use super::PageCtx;
use crate::model::signal_bars;
use crate::widgets::*;
use egui::{RichText, Ui};
use netfusion_core::*;

pub fn show(ui: &mut Ui, c: &mut PageCtx) {
    let p = c.p;
    page_title(ui, &p, "Wi-Fi Networks", "Scan, connect and manage every Wi-Fi adapter independently");
    match &c.m.wifi_available {
        None => {
            card(ui, &p, |ui| muted(ui, &p, "Contacting NetworkManager…"));
            return;
        }
        Some(Err(why)) => {
            card(ui, &p, |ui| {
                ui.label(RichText::new("NetworkManager is not available").color(p.bad).strong());
                ui.label(why.clone());
                muted(ui, &p, "Wi-Fi management needs NetworkManager on the system D-Bus. Monitoring, speed tests and history still work.");
            });
            return;
        }
        Some(Ok(())) => {}
    }
    if c.m.wifi_devices.is_empty() {
        card(ui, &p, |ui| muted(ui, &p, "No Wi-Fi adapters were found."));
        return;
    }

    // adapter chooser
    ui.horizontal(|ui| {
        ui.label("Adapter:");
        let current = c.m.wifi_selected.clone().unwrap_or_default();
        let devs: Vec<String> = c.m.wifi_devices.iter().map(|d| d.iface.clone()).collect();
        egui::ComboBox::from_id_salt("wifi_adapter").selected_text(c.m.config.friendly_adapter_name(&current)).show_ui(ui, |ui| {
            for d in &devs {
                let label = format!("{} ({d})", c.m.config.friendly_adapter_name(d));
                if ui.selectable_label(&current == d, label).clicked() {
                    c.m.wifi_selected = Some(d.clone());
                    c.m.wifi_target_ssid = None;
                    c.m.wifi_password.clear();
                }
            }
        });
        if ui.button("Refresh").clicked() {
            c.send(UiCommand::Wifi(WifiCommand::Refresh));
        }
    });
    let Some(iface) = c.m.wifi_selected.clone() else { return };
    let Some(dev) = c.m.wifi_devices.iter().find(|d| d.iface == iface).cloned() else { return };
    let busy = c.m.wifi_busy.contains(&iface);

    // device card
    card(ui, &p, |ui| {
        ui.horizontal(|ui| {
            status_dot(ui, if dev.connected { p.good } else { p.muted });
            ui.label(RichText::new(c.m.config.friendly_adapter_name(&iface)).strong().size(16.0));
            ui.label(RichText::new(format!("{iface} · {}", dev.state)).color(p.muted));
            if let Some(model) = &dev.model {
                ui.label(RichText::new(model).color(p.muted));
            }
        });
        egui::Grid::new("wifi_dev_grid").num_columns(4).spacing([24.0, 4.0]).show(ui, |ui| {
            let kv = |ui: &mut Ui, k: &str, v: String| {
                ui.label(RichText::new(k).color(p.muted));
                ui.label(v);
            };
            kv(ui, "Network", dev.ssid.clone().unwrap_or_else(|| "not connected".into()));
            kv(ui, "Signal", dev.signal_pct.map(|s| format!("{s} %")).unwrap_or_else(|| "—".into()));
            ui.end_row();
            kv(
                ui,
                "Channel",
                match (dev.channel, dev.frequency_mhz) {
                    (Some(ch), Some(f)) => format!("{ch} ({f} MHz)"),
                    _ => "—".into(),
                },
            );
            kv(ui, "Link speed", dev.link_speed_mbps.map(|s| format!("{s} Mbit/s")).unwrap_or_else(|| "—".into()));
            ui.end_row();
            kv(ui, "IP address", dev.ipv4.clone().unwrap_or_else(|| "—".into()));
            kv(ui, "Gateway / router", dev.gateway.clone().unwrap_or_else(|| "—".into()));
            ui.end_row();
            kv(ui, "BSSID", dev.bssid.clone().unwrap_or_else(|| "—".into()));
            kv(ui, "MAC", dev.mac.clone().unwrap_or_else(|| "—".into()));
            ui.end_row();
        });
        ui.horizontal(|ui| {
            ui.add_enabled_ui(dev.enabled && !busy, |ui| {
                if ui.button("Scan").clicked() {
                    c.m.wifi_busy.insert(iface.clone());
                    c.send(UiCommand::Wifi(WifiCommand::Scan { iface: iface.clone() }));
                }
                if ui.add_enabled(dev.connected, egui::Button::new("Disconnect")).clicked() {
                    c.send(UiCommand::Wifi(WifiCommand::Disconnect { iface: iface.clone() }));
                }
                let saved_for_ssid = dev.ssid.as_ref().and_then(|s| c.m.wifi_saved.iter().find(|x| &x.ssid == s));
                let last_saved = saved_for_ssid.or(c.m.wifi_saved.first()).map(|x| x.uuid.clone());
                if ui.add_enabled(last_saved.is_some() && !dev.connected, egui::Button::new("Reconnect")).on_hover_text("Reconnect using a saved network (no password needed)").clicked() {
                    if let Some(uuid) = last_saved {
                        c.send(UiCommand::Wifi(WifiCommand::Reconnect { iface: iface.clone(), uuid }));
                    }
                }
            });
            let mut enabled = dev.enabled;
            if ui.checkbox(&mut enabled, "Adapter enabled").changed() {
                c.send(UiCommand::Wifi(WifiCommand::SetEnabled { iface: iface.clone(), enabled }));
            }
            if busy {
                ui.spinner();
            }
        });
    });
    ui.add_space(8.0);

    // scan results
    let scan = c.m.wifi_scans.get(&iface).cloned();
    card(ui, &p, |ui| {
        ui.label(RichText::new("Available networks").strong().size(16.0));
        match scan {
            None => muted(ui, &p, "Press Scan to look for networks."),
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(p.bad));
            }
            Some(Ok(list)) if list.is_empty() => muted(ui, &p, "No networks found."),
            Some(Ok(list)) => {
                for ap in list {
                    ui.horizontal(|ui| {
                        signal_icon(ui, &p, signal_bars(ap.signal_pct));
                        let name = if ap.ssid.is_empty() { "(hidden network)".to_string() } else { ap.ssid.clone() };
                        let selected = c.m.wifi_target_ssid.as_deref() == Some(ap.ssid.as_str());
                        if ui.selectable_label(selected, RichText::new(name).strong()).clicked() {
                            c.m.wifi_target_ssid = Some(ap.ssid.clone());
                            c.m.wifi_password.clear();
                        }
                        ui.label(
                            RichText::new(format!(
                                "{} · ch {} · {:.1} GHz · {} %",
                                ap.security.label(),
                                ap.channel.map(|c| c.to_string()).unwrap_or_else(|| "?".into()),
                                ap.frequency_mhz as f64 / 1000.0,
                                ap.signal_pct
                            ))
                            .color(p.muted),
                        );
                        if ap.in_use {
                            ui.label(RichText::new("connected").color(p.good));
                        } else if ap.saved_uuid.is_some() {
                            ui.label(RichText::new("saved").color(p.accent));
                        }
                    });
                    if c.m.wifi_target_ssid.as_deref() == Some(ap.ssid.as_str()) && !ap.in_use {
                        ui.indent(("connect", &ap.bssid), |ui| connect_form(ui, c, &iface, &ap, busy));
                    }
                }
            }
        }
    });
    ui.add_space(8.0);

    // saved networks
    card(ui, &p, |ui| {
        ui.label(RichText::new("Saved networks").strong().size(16.0));
        muted(ui, &p, "Passwords are stored by NetworkManager, never by NetFusion.");
        if c.m.wifi_saved.is_empty() {
            muted(ui, &p, "None.");
        }
        for s in c.m.wifi_saved.clone() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&s.ssid).strong());
                let mut auto = s.autoconnect;
                if ui.checkbox(&mut auto, "Auto-connect").changed() {
                    c.send(UiCommand::Wifi(WifiCommand::SetAutoconnect { uuid: s.uuid.clone(), autoconnect: auto }));
                }
                if ui.button("Connect").clicked() {
                    c.send(UiCommand::Wifi(WifiCommand::Reconnect { iface: iface.clone(), uuid: s.uuid.clone() }));
                }
                if ui.button("Forget").clicked() {
                    c.send(UiCommand::Wifi(WifiCommand::Forget { uuid: s.uuid.clone() }));
                }
            });
        }
    });
}

fn connect_form(ui: &mut Ui, c: &mut PageCtx, iface: &str, ap: &AccessPoint, busy: bool) {
    let p = c.p;
    if ap.security == WifiSecurity::Enterprise {
        muted(ui, &p, "802.1X (enterprise) networks must be configured in the system network settings.");
        return;
    }
    if ap.security == WifiSecurity::Wep && ap.saved_uuid.is_none() {
        muted(ui, &p, "WEP is insecure and not supported. Use WPA2/WPA3 on the router if you can.");
        return;
    }
    if let Some(uuid) = &ap.saved_uuid {
        if ui.add_enabled(!busy, egui::Button::new("Connect with saved credentials")).clicked() {
            c.m.wifi_busy.insert(iface.to_string());
            c.send(UiCommand::Wifi(WifiCommand::Reconnect { iface: iface.to_string(), uuid: uuid.clone() }));
        }
        return;
    }
    ui.horizontal(|ui| {
        let needs = ap.security.needs_password();
        if needs {
            ui.label("Password:");
            // masked field — never echoed, wiped when sent or when leaving the page
            ui.add(egui::TextEdit::singleline(&mut c.m.wifi_password.0).password(true).desired_width(220.0));
        }
        let ready = !needs || c.m.wifi_password.0.len() >= 8 || (ap.security == WifiSecurity::Wep && !c.m.wifi_password.0.is_empty());
        if ui.add_enabled(ready && !busy, egui::Button::new("Connect")).clicked() {
            let pw = needs.then(|| c.m.wifi_password.take_secret());
            c.m.wifi_busy.insert(iface.to_string());
            c.send(UiCommand::Wifi(WifiCommand::Connect { iface: iface.to_string(), ssid: ap.ssid.clone(), password: pw }));
            c.m.wifi_target_ssid = None;
        }
        if needs && !ready {
            muted(ui, &p, "WPA passwords need at least 8 characters");
        }
    });
}
