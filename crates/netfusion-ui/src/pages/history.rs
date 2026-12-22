use super::PageCtx;
use crate::model::history_series;
use crate::widgets::*;
use egui::{RichText, Ui};
use egui_plot::{Bar, BarChart, Legend, Plot};
use netfusion_core::*;
use std::path::PathBuf;

pub fn show(ui: &mut Ui, c: &mut PageCtx) {
    let p = c.p;
    page_title(ui, &p, "Bandwidth History", "Usage recorded on this computer (hourly buckets, kept locally)");

    ui.horizontal_wrapped(|ui| {
        let q = &mut c.m.history_query;
        egui::ComboBox::from_id_salt("hist_gran").selected_text(q.granularity.label()).show_ui(ui, |ui| {
            for g in [Granularity::Daily, Granularity::Weekly, Granularity::Monthly] {
                ui.selectable_value(&mut q.granularity, g, g.label());
            }
        });
        egui::ComboBox::from_id_salt("hist_dim").selected_text(q.dimension.label()).show_ui(ui, |ui| {
            for d in [HistoryDimension::Adapter, HistoryDimension::Router, HistoryDimension::Application, HistoryDimension::Total] {
                ui.selectable_value(&mut q.dimension, d, d.label());
            }
        });
        ui.label("last");
        ui.add(egui::DragValue::new(&mut q.days).range(1..=3650).suffix(" days"));
        if ui.button("Refresh").clicked() {
            c.m.history_loaded = None;
        }
    });
    // (re)load whenever the query changed
    if c.m.history_loaded != Some(c.m.history_query) {
        c.m.history_loaded = Some(c.m.history_query);
        c.send(UiCommand::QueryHistory(c.m.history_query));
    }

    let (periods, series) = history_series(&c.m.history_rows);
    card(ui, &p, |ui| {
        if c.m.history_rows.is_empty() {
            muted(ui, &p, "No data recorded for this range yet. Usage is saved while NetFusion runs.");
            return;
        }
        let colors = [p.rx, p.tx, p.good, p.warn, p.accent, p.bad];
        let periods2 = periods.clone();
        Plot::new("history_plot")
            .height(240.0)
            .legend(Legend::default())
            .allow_zoom(false)
            .allow_drag(false)
            .allow_scroll(false)
            .include_y(0.0)
            .x_axis_formatter(move |m, _| periods2.get(m.value.round().max(0.0) as usize).cloned().unwrap_or_default())
            .y_axis_formatter(|m, _| format_bytes(m.value.max(0.0) as u64))
            .show(ui, |pu| {
                let n = series.len().max(1) as f64;
                let w = 0.8 / n;
                for (i, (key, pts)) in series.iter().enumerate() {
                    let bars = pts.iter().map(|(x, bytes)| Bar::new(*x as f64 - 0.4 + w * (i as f64 + 0.5), *bytes as f64).width(w)).collect();
                    pu.bar_chart(BarChart::new(key.clone(), bars).color(colors[i % colors.len()]));
                }
            });
    });
    ui.add_space(8.0);

    card(ui, &p, |ui| {
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            egui::Grid::new("hist_rows").striped(true).num_columns(4).spacing([20.0, 4.0]).show(ui, |ui| {
                for h in ["Period", c.m.history_query.dimension.label(), "Downloaded", "Uploaded"] {
                    ui.label(RichText::new(h).color(p.muted));
                }
                ui.end_row();
                for r in c.m.history_rows.iter().rev().take(500) {
                    ui.label(&r.period);
                    ui.label(&r.key);
                    ui.label(format_bytes(r.rx_bytes));
                    ui.label(format_bytes(r.tx_bytes));
                    ui.end_row();
                }
            });
        });
    });
    ui.add_space(8.0);

    card(ui, &p, |ui| {
        ui.label(RichText::new("Export").strong().size(16.0));
        ui.horizontal(|ui| {
            ui.label("Folder / file name (without extension)");
            ui.add(egui::TextEdit::singleline(&mut c.m.export_path).desired_width(320.0));
        });
        ui.horizontal(|ui| {
            let ok = !c.m.export_path.trim().is_empty();
            for (label, fmt, ext) in [("Export CSV", ExportFormat::Csv, "csv"), ("Export JSON", ExportFormat::Json, "json")] {
                if ui.add_enabled(ok, egui::Button::new(label)).clicked() {
                    let path = PathBuf::from(format!("{}.{ext}", c.m.export_path.trim()));
                    c.send(UiCommand::ExportHistory { query: c.m.history_query, format: fmt, path });
                }
            }
        });
    });
}
