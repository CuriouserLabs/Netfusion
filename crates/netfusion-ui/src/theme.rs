//! Dark and light themes, plus the small palette the pages share.

use egui::{Color32, CornerRadius, Stroke, Visuals};
use netfusion_core::ThemeMode;

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub sidebar: Color32,
    pub card: Color32,
    pub card_border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
    pub rx: Color32,
    pub tx: Color32,
}

pub fn palette(mode: ThemeMode) -> Palette {
    match mode {
        ThemeMode::Dark => Palette {
            bg: Color32::from_rgb(0x12, 0x15, 0x1c),
            sidebar: Color32::from_rgb(0x0d, 0x10, 0x16),
            card: Color32::from_rgb(0x1b, 0x20, 0x2a),
            card_border: Color32::from_rgb(0x2a, 0x31, 0x3f),
            text: Color32::from_rgb(0xe6, 0xe9, 0xef),
            muted: Color32::from_rgb(0x8d, 0x96, 0xa8),
            accent: Color32::from_rgb(0x4c, 0x8d, 0xff),
            good: Color32::from_rgb(0x3d, 0xd6, 0x8c),
            warn: Color32::from_rgb(0xf5, 0xb5, 0x42),
            bad: Color32::from_rgb(0xff, 0x5c, 0x6c),
            rx: Color32::from_rgb(0x4c, 0xc9, 0xf0),
            tx: Color32::from_rgb(0xf7, 0x8f, 0x4a),
        },
        ThemeMode::Light => Palette {
            bg: Color32::from_rgb(0xf3, 0xf5, 0xf9),
            sidebar: Color32::from_rgb(0xe6, 0xea, 0xf2),
            card: Color32::from_rgb(0xff, 0xff, 0xff),
            card_border: Color32::from_rgb(0xd5, 0xdb, 0xe6),
            text: Color32::from_rgb(0x1a, 0x1f, 0x2b),
            muted: Color32::from_rgb(0x5d, 0x67, 0x7a),
            accent: Color32::from_rgb(0x1f, 0x6f, 0xeb),
            good: Color32::from_rgb(0x12, 0x9b, 0x5c),
            warn: Color32::from_rgb(0xc7, 0x7d, 0x00),
            bad: Color32::from_rgb(0xd1, 0x2f, 0x40),
            rx: Color32::from_rgb(0x00, 0x7f, 0xb0),
            tx: Color32::from_rgb(0xd3, 0x5f, 0x0b),
        },
    }
}

/// Apply the theme to the egui context (both themes are configured so a system theme switch cannot undo it).
pub fn apply(ctx: &egui::Context, mode: ThemeMode) {
    let p = palette(mode);
    let mut v = match mode {
        ThemeMode::Dark => Visuals::dark(),
        ThemeMode::Light => Visuals::light(),
    };
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.extreme_bg_color = p.sidebar;
    v.faint_bg_color = p.card;
    v.override_text_color = Some(p.text);
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.accent.linear_multiply(0.45);
    v.selection.stroke = Stroke::new(1.0, p.accent);
    let r = CornerRadius::same(8);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = r;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.card_border);
    v.widgets.inactive.bg_fill = p.card_border.linear_multiply(0.6);
    v.widgets.inactive.weak_bg_fill = p.card_border.linear_multiply(0.5);
    v.widgets.hovered.weak_bg_fill = p.accent.linear_multiply(0.35);
    v.widgets.active.weak_bg_fill = p.accent.linear_multiply(0.55);
    v.window_corner_radius = CornerRadius::same(12);
    let theme = match mode {
        ThemeMode::Dark => egui::Theme::Dark,
        ThemeMode::Light => egui::Theme::Light,
    };
    ctx.set_theme(match mode {
        ThemeMode::Dark => egui::ThemePreference::Dark,
        ThemeMode::Light => egui::ThemePreference::Light,
    });
    ctx.set_visuals_of(theme, v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
    });
}
