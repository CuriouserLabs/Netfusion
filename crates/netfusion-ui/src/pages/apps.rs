use super::PageCtx;
use crate::model::{visible_apps, AppSort};
use crate::widgets::*;
use egui::{RichText, Ui};
use netfusion_core::*;

pub fn show(ui: &mut Ui, c: &mut PageCtx) {
    let p = c.p;
    page_title(ui, &p, "Application Monitor", "Which programs are using the network right now");
    let unit = c.m.config.ui.unit;
    let st = c.m.proc_status.clone();

    card(ui, &p, |ui| {
        if !st.available {
            ui.label(RichText::new("Per-application data is not available").color(p.warn).strong());
            ui.label(st.note.clone().unwrap_or_else(|| "The kernel socket-diagnostics interface could not be opened.".into()));
        } else {
            ui.label(RichText::new("Counts TCP traffic of your own processes, measured from the kernel's per-socket byte counters.").color(p.muted));
            ui.label(
                RichText::new("Not counted: UDP and QUIC (e.g. some video calls, HTTP/3), other users' processes, and data on connections that opened and closed between two refreshes.")
                    .color(p.muted),
            );
            if let Some(n) = &st.note {
                ui.label(RichText::new(n).color(p.warn));
            }
        }
    });
    ui.add_space(8.0);

    ui.horizontal_wrapped(|ui| {
        ui.label("Search");
        ui.add(egui::TextEdit::singleline(&mut c.m.app_search).hint_text("name, PID, address, adapter").desired_width(220.0));
        ui.label("Sort");
        egui::ComboBox::from_id_salt("app_sort").selected_text(c.m.app_sort.label()).show_ui(ui, |ui| {
            for s in AppSort::ALL {
                ui.selectable_value(&mut c.m.app_sort, s, s.label());
            }
        });
        ui.checkbox(&mut c.m.app_group, "Group processes by application");
    });

    let rows = visible_apps(&c.m.apps, c.m.app_sort, &c.m.app_search, c.m.app_group);
    card(ui, &p, |ui| {
        if rows.is_empty() {
            muted(ui, &p, if st.available { "No application has network traffic right now." } else { "—" });
            return;
        }
        egui::ScrollArea::horizontal().show(ui, |ui| {
            egui::Grid::new("apps_grid").striped(true).num_columns(9).spacing([16.0, 6.0]).show(ui, |ui| {
                for h in ["Application", "Process", "PID", "Download", "Upload", "Total received", "Total sent", "Conn.", "Adapter · remote"] {
                    ui.label(RichText::new(h).color(p.muted));
                }
                ui.end_row();
                for a in rows.iter().take(300) {
                    ui.label(RichText::new(&a.app_name).strong());
                    ui.label(&a.process_name);
                    ui.label(a.pid.to_string());
                    ui.label(RichText::new(rate(a.rx_bytes_per_sec, unit)).color(p.rx));
                    ui.label(RichText::new(rate(a.tx_bytes_per_sec, unit)).color(p.tx));
                    ui.label(format_bytes(a.rx_total));
                    ui.label(format_bytes(a.tx_total));
                    ui.label(a.connections.to_string());
                    let r = format!("{} · {}", a.interfaces.join(","), a.remotes.iter().take(2).cloned().collect::<Vec<_>>().join(", "));
                    ui.label(RichText::new(r).color(p.muted).size(12.0));
                    ui.end_row();
                }
            });
        });
    });
    if st.available && (st.unattributed_sockets > 0) {
        muted(
            ui,
            &p,
            format!(
                "{} socket(s) belong to other users or system services and are shown as unattributed ({} down / {} up).",
                st.unattributed_sockets,
                rate(st.unattributed_rx_bytes_per_sec, unit),
                rate(st.unattributed_tx_bytes_per_sec, unit)
            ),
        );
    }
}
