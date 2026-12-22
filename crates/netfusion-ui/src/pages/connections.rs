use super::PageCtx;
use crate::widgets::*;
use egui::{Id, RichText, Ui};
use netfusion_core::*;

#[derive(Clone, Default)]
struct NewApp {
    app_id: String,
    exe: String,
    adapter: String,
}

pub fn show(ui: &mut Ui, c: &mut PageCtx) {
    let p = c.p;
    page_title(ui, &p, "Connection Manager", "Decide how traffic uses your connections. Every change is reversible.");

    // what is applied right now
    card(ui, &p, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Active routing:").color(p.muted));
            let active = c.m.routing.active_mode.is_some();
            status_dot(ui, if active { p.good } else { p.muted });
            ui.label(RichText::new(c.m.active_mode_label()).strong());
        });
        if let Some(e) = &c.m.routing.error {
            ui.label(RichText::new(e).color(p.bad));
        }
        for n in &c.m.routing.notes {
            muted(ui, &p, n);
        }
    });
    ui.add_space(8.0);

    // mode
    card(ui, &p, |ui| {
        ui.label(RichText::new("Mode").strong().size(16.0));
        for mode in ConnectionMode::ALL {
            let before = c.m.routing_draft.mode;
            ui.radio_value(&mut c.m.routing_draft.mode, mode, mode.label());
            if before != c.m.routing_draft.mode {
                c.m.routing_dirty = true;
            }
        }
        let mode = c.m.routing_draft.mode;
        ui.add_space(4.0);
        muted(ui, &p, mode.description());
        if mode.is_aggregate_only() {
            ui.add_space(4.0);
            ui.label(RichText::new("Honest note: this adds up the bandwidth of several links for many simultaneous connections. A single download, video call or game session still uses ONE link and is not made faster.").color(p.warn));
        }
        if mode.requires_remote_server() {
            ui.add_space(4.0);
            ui.label(RichText::new("Bonding needs an aggregation server that you operate (see docs/BONDING.md). It is not available in this build and cannot be applied.").color(p.warn));
            let b = &mut c.m.routing_draft.bonding;
            ui.horizontal(|ui| {
                ui.label("Server host");
                ui.add(egui::TextEdit::singleline(&mut b.server_host).desired_width(200.0));
                ui.label("port");
                ui.add(egui::DragValue::new(&mut b.server_port).range(1..=65535));
            });
        }
    });
    ui.add_space(8.0);

    // adapters
    card(ui, &p, |ui| {
        ui.label(RichText::new("Adapters").strong().size(16.0));
        if c.m.routing_draft.adapters.is_empty() {
            muted(ui, &p, "No adapters detected yet.");
        }
        egui::Grid::new("policy_grid").num_columns(7).spacing([14.0, 8.0]).striped(true).show(ui, |ui| {
            for h in ["Adapter", "Role", "Priority", "Weight", "Max Mbit/s", "Auto-reconnect", "Link"] {
                ui.label(RichText::new(h).color(p.muted));
            }
            ui.end_row();
            let names: Vec<String> = c.m.routing_draft.adapters.iter().map(|a| a.adapter.clone()).collect();
            let mut changed = false;
            for (i, name) in names.iter().enumerate() {
                let live = c.m.latest_adapter(name).cloned();
                let pol = &mut c.m.routing_draft.adapters[i];
                ui.label(RichText::new(c.m.config.friendly_names.get(&format!("adapter:{name}")).cloned().unwrap_or_else(|| name.clone())).strong());
                egui::ComboBox::from_id_salt(("role", i)).selected_text(pol.role.label()).show_ui(ui, |ui| {
                    for r in AdapterRole::ALL {
                        changed |= ui.selectable_value(&mut pol.role, r, r.label()).changed();
                    }
                });
                changed |= ui.add(egui::DragValue::new(&mut pol.priority).range(1..=99)).on_hover_text("Lower number = tried first (failover order)").changed();
                changed |= ui
                    .add_enabled(matches!(c.m.routing_draft.mode, ConnectionMode::WeightedLoadBalance), egui::DragValue::new(&mut pol.weight).range(1..=100))
                    .on_hover_text("Share of new connections in weighted mode")
                    .changed();
                ui.horizontal(|ui| {
                    let mut limited = pol.max_bandwidth_mbps.is_some();
                    if ui.checkbox(&mut limited, "").changed() {
                        pol.max_bandwidth_mbps = limited.then_some(50);
                        changed = true;
                    }
                    if let Some(v) = pol.max_bandwidth_mbps.as_mut() {
                        changed |= ui.add(egui::DragValue::new(v).range(1..=100_000)).changed();
                    }
                });
                changed |= ui.checkbox(&mut pol.auto_reconnect, "").changed();
                match live {
                    Some(a) if a.info.is_up() => ui.label(RichText::new("up").color(p.good)),
                    Some(_) => ui.label(RichText::new("down").color(p.bad)),
                    None => ui.label(RichText::new("missing").color(p.warn)),
                };
                ui.end_row();
            }
            if changed {
                c.m.routing_dirty = true;
            }
        });
        ui.horizontal(|ui| {
            let mut d = c.m.routing_draft.clone();
            let a = ui.checkbox(&mut d.auto_failover, "Fail over automatically").changed();
            let b = ui.checkbox(&mut d.auto_recovery, "Return to the primary when it recovers").changed();
            if a || b {
                c.m.routing_draft.auto_failover = d.auto_failover;
                c.m.routing_draft.auto_recovery = d.auto_recovery;
                c.m.routing_dirty = true;
            }
        });
        muted(ui, &p, "Limits apply to upload (egress) only on Linux; download limiting is not possible without an IFB device.");
    });
    ui.add_space(8.0);

    // actions
    let problems = c.m.routing_draft.validate_all();
    let can_apply = problems.is_empty() && !c.m.routing_draft.mode.requires_remote_server();
    card(ui, &p, |ui| {
        for e in &problems {
            ui.label(RichText::new(e).color(p.bad));
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(problems.is_empty() && !c.m.routing_draft.mode.requires_remote_server(), egui::Button::new("Preview changes")).clicked() {
                c.send(UiCommand::PreviewRouting(c.m.routing_draft.clone()));
            }
            if ui.add_enabled(can_apply, egui::Button::new(RichText::new("Apply").strong())).on_hover_text("Asks for administrator permission through PolicyKit").clicked() {
                c.m.config.routing = c.m.routing_draft.clone();
                c.m.routing_dirty = false;
                c.send(UiCommand::ApplyRouting(c.m.routing_draft.clone()));
                c.send(UiCommand::SaveConfig(c.m.config.clone()));
            }
            if ui.button("Restore default routing").on_hover_text("Removes every NetFusion routing rule").clicked() {
                c.send(UiCommand::RestoreDefaultRouting);
            }
            if c.m.routing_dirty {
                ui.label(RichText::new("unsaved changes").color(p.warn));
            }
        });
        if c.m.routing.preview_only && !c.m.routing.plan_preview.is_empty() {
            ui.separator();
            ui.label(RichText::new("Preview — nothing has been changed").strong());
            for line in &c.m.routing.plan_preview {
                ui.label(RichText::new(line).monospace().size(12.0));
            }
        }
    });
    ui.add_space(8.0);
    app_prefs(ui, c);
}

fn app_prefs(ui: &mut Ui, c: &mut PageCtx) {
    let p = c.p;
    card(ui, &p, |ui| {
        ui.label(RichText::new("Per-application preference").strong().size(16.0));
        ui.label(RichText::new("Linux limitation: an application that is already running cannot be moved, and its open connections keep their path. Applications launched from here run in their own cgroup, so only their NEW connections follow the preferred adapter. This needs Single, Failover or load-balancing routing to be applied.").color(p.warn));
        let prefs = c.m.routing_draft.app_preferences.clone();
        let mut remove = None;
        for (i, a) in prefs.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&a.app_id).strong());
                ui.label(RichText::new(&a.exe_path).color(p.muted));
                ui.label("→");
                ui.label(&a.adapter);
                if ui.button("Launch").clicked() {
                    c.send(UiCommand::LaunchApp { app_id: a.app_id.clone() });
                }
                if ui.button("Remove").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            c.m.routing_draft.app_preferences.remove(i);
            c.m.routing_dirty = true;
        }
        let id = Id::unique("new_app_pref");
        let mut n: NewApp = ui.memory_mut(|m| m.data.get_temp(id)).unwrap_or_default();
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut n.app_id).hint_text("id (e.g. firefox)").desired_width(110.0));
            ui.add(egui::TextEdit::singleline(&mut n.exe).hint_text("/usr/bin/firefox").desired_width(200.0));
            let names: Vec<String> = c.m.routing_draft.adapters.iter().map(|a| a.adapter.clone()).collect();
            if n.adapter.is_empty() {
                n.adapter = names.first().cloned().unwrap_or_default();
            }
            egui::ComboBox::from_id_salt("newapp_adapter").selected_text(n.adapter.clone()).show_ui(ui, |ui| {
                for nm in &names {
                    ui.selectable_value(&mut n.adapter, nm.clone(), nm);
                }
            });
            let ok = is_valid_app_id(&n.app_id) && n.exe.starts_with('/') && !n.adapter.is_empty() && !prefs.iter().any(|a| a.app_id == n.app_id);
            if ui.add_enabled(ok, egui::Button::new("Add")).on_hover_text("id: a-z 0-9 . _ - ; the executable must be an absolute path").clicked() {
                c.m.routing_draft.app_preferences.push(AppRoutePreference { app_id: n.app_id.clone(), exe_path: n.exe.clone(), adapter: n.adapter.clone() });
                c.m.routing_dirty = true;
                n = NewApp::default();
            }
        });
        ui.memory_mut(|m| m.data.insert_temp(id, n));
    });
}
