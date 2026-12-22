//! Reusable widgets: cards, status dots, signal bars, rate plots.

use crate::model::{chart_series, CHART_WINDOWS};
use crate::theme::Palette;
use egui::{Color32, CornerRadius, Frame, Margin, RichText, Sense, Stroke, Ui, Vec2};
use egui_plot::{Corner, Legend, Line, Plot};
use netfusion_core::{format_rate, RateHistory, RateUnit};

pub fn card<R>(ui: &mut Ui, p: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new().fill(p.card).stroke(Stroke::new(1.0, p.card_border)).corner_radius(CornerRadius::same(12)).inner_margin(Margin::same(14)).show(ui, add).inner
}

pub fn page_title(ui: &mut Ui, p: &Palette, title: &str, subtitle: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(title).size(24.0).strong());
    if !subtitle.is_empty() {
        ui.label(RichText::new(subtitle).color(p.muted));
    }
    ui.add_space(6.0);
}

pub fn muted(ui: &mut Ui, p: &Palette, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).color(p.muted));
}

pub fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 5.0, color);
}

/// Four rising bars; `bars` is 0..=4.
pub fn signal_icon(ui: &mut Ui, p: &Palette, bars: u8) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(22.0, 16.0), Sense::hover());
    for i in 0..4u8 {
        let h = 4.0 + i as f32 * 3.5;
        let x = rect.left() + i as f32 * 5.5;
        let r = egui::Rect::from_min_max(egui::pos2(x, rect.bottom() - h), egui::pos2(x + 4.0, rect.bottom()));
        ui.painter().rect_filled(r, CornerRadius::same(1), if i < bars { p.accent } else { p.card_border });
    }
    resp.on_hover_text(format!("{bars}/4 bars"));
}

/// A big number with a small caption underneath.
pub fn stat(ui: &mut Ui, p: &Palette, caption: &str, value: impl Into<String>, color: Option<Color32>) {
    ui.vertical(|ui| {
        ui.label(RichText::new(caption).color(p.muted).size(12.0));
        let mut t = RichText::new(value.into()).size(20.0).strong();
        if let Some(c) = color {
            t = t.color(c);
        }
        ui.label(t);
    });
}

pub fn window_selector(ui: &mut Ui, window: &mut u32) {
    egui::ComboBox::from_id_salt("chart_window").selected_text(CHART_WINDOWS.iter().find(|(s, _)| s == window).map(|(_, l)| *l).unwrap_or("Custom")).show_ui(ui, |ui| {
        for (secs, label) in CHART_WINDOWS {
            ui.selectable_value(window, secs, label);
        }
    });
}

pub fn unit_selector(ui: &mut Ui, unit: &mut RateUnit) {
    egui::ComboBox::from_id_salt("rate_unit").selected_text(unit.label()).show_ui(ui, |ui| {
        for u in RateUnit::ALL {
            ui.selectable_value(unit, u, u.label());
        }
    });
}

/// Download/upload plot for a history. Time axis is "seconds ago".
pub fn rate_plot(ui: &mut Ui, p: &Palette, id: &str, hist: &RateHistory, window: u32, unit: RateUnit, height: f32) {
    let (rx, tx) = chart_series(hist, window as f64, unit, 600);
    let unit_label = unit.label();
    Plot::new(id)
        .height(height)
        .legend(Legend::default().position(Corner::LeftTop))
        .allow_zoom(false)
        .allow_drag(false)
        .allow_scroll(false)
        .allow_boxed_zoom(false)
        .include_y(0.0)
        .include_x(-(window as f64))
        .include_x(0.0)
        .x_axis_formatter(|m, _| {
            let s = -m.value;
            if s >= 60.0 {
                format!("-{:.0} min", s / 60.0)
            } else {
                format!("-{s:.0} s")
            }
        })
        .y_axis_formatter(move |m, _| format!("{:.1} {unit_label}", m.value))
        .show(ui, |pu| {
            pu.line(Line::new("Download", rx).color(p.rx).width(2.0));
            pu.line(Line::new("Upload", tx).color(p.tx).width(2.0));
        });
}

pub fn rate(bytes_per_sec: f64, unit: RateUnit) -> String {
    format_rate(bytes_per_sec, unit)
}
