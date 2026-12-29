//! Dracula colour theme (https://draculatheme.com, MIT), applied as egui's
//! dark visuals.

use eframe::egui::{self, Color32, Stroke};

pub const BG: Color32 = Color32::from_rgb(0x28, 0x2a, 0x36);
/// Dracula's darker background, for text fields, the log and code.
pub const BG_DARK: Color32 = Color32::from_rgb(0x21, 0x22, 0x2c);
pub const CURRENT: Color32 = Color32::from_rgb(0x44, 0x47, 0x5a);
pub const FG: Color32 = Color32::from_rgb(0xf8, 0xf8, 0xf2);
pub const COMMENT: Color32 = Color32::from_rgb(0x62, 0x72, 0xa4);
pub const CYAN: Color32 = Color32::from_rgb(0x8b, 0xe9, 0xfd);
pub const GREEN: Color32 = Color32::from_rgb(0x50, 0xfa, 0x7b);
pub const ORANGE: Color32 = Color32::from_rgb(0xff, 0xb8, 0x6c);
pub const PINK: Color32 = Color32::from_rgb(0xff, 0x79, 0xc6);
pub const PURPLE: Color32 = Color32::from_rgb(0xbd, 0x93, 0xf9);
pub const RED: Color32 = Color32::from_rgb(0xff, 0x55, 0x55);

/// Between CURRENT and COMMENT: hovered widgets.
const HOVER: Color32 = Color32::from_rgb(0x53, 0x57, 0x70);

pub fn apply(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = BG;
    v.window_stroke = Stroke::new(1.0, CURRENT);
    v.extreme_bg_color = BG_DARK;
    v.faint_bg_color = Color32::from_rgb(0x2e, 0x30, 0x3e);
    v.code.bg_color = BG_DARK;
    v.hyperlink_color = CYAN;
    v.warn_fg_color = ORANGE;
    v.error_fg_color = RED;
    v.weak_text_color = Some(COMMENT);
    v.selection.bg_fill = CURRENT;
    v.selection.stroke = Stroke::new(1.0, PURPLE);
    v.text_cursor.stroke = Stroke::new(2.0, PINK);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = BG;
    w.noninteractive.weak_bg_fill = BG;
    w.noninteractive.bg_stroke = Stroke::new(1.0, CURRENT);
    w.noninteractive.fg_stroke = Stroke::new(1.0, FG);
    for (s, fill, stroke) in [
        (&mut w.inactive, CURRENT, Stroke::NONE),
        (&mut w.hovered, HOVER, Stroke::new(1.0, PURPLE)),
        (&mut w.active, COMMENT, Stroke::new(1.0, PURPLE)),
        (&mut w.open, CURRENT, Stroke::new(1.0, CURRENT)),
    ] {
        s.bg_fill = fill;
        s.weak_bg_fill = fill;
        s.bg_stroke = stroke;
        s.fg_stroke = Stroke::new(1.0, FG);
    }

    ctx.set_visuals_of(egui::Theme::Dark, v);
    ctx.set_theme(egui::ThemePreference::Dark);
}
