//! Colours, fonts, global style and value formatting.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, Stroke};
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(0x12, 0x14, 0x19);
pub const PANEL: Color32 = Color32::from_rgb(0x18, 0x1B, 0x22);
pub const CARD: Color32 = Color32::from_rgb(0x1E, 0x22, 0x2B);
pub const CARD_HOVER: Color32 = Color32::from_rgb(0x25, 0x2A, 0x35);
pub const BORDER: Color32 = Color32::from_rgb(0x2B, 0x30, 0x3B);
pub const TEXT: Color32 = Color32::from_rgb(0xE6, 0xE8, 0xEE);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x8B, 0x93, 0xA3);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(0x5C, 0x64, 0x73);

pub const CPU: Color32 = Color32::from_rgb(0x4C, 0x9A, 0xFF);
pub const MEM: Color32 = Color32::from_rgb(0xB0, 0x7C, 0xFF);
pub const DISK: Color32 = Color32::from_rgb(0x3D, 0xD6, 0x8C);
pub const NET: Color32 = Color32::from_rgb(0xFF, 0xA9, 0x4D);
pub const GPU: Color32 = Color32::from_rgb(0xFF, 0x6B, 0x9D);
pub const DANGER: Color32 = Color32::from_rgb(0xFF, 0x5C, 0x5C);
pub const OK: Color32 = Color32::from_rgb(0x3D, 0xD6, 0x8C);
pub const WARN: Color32 = Color32::from_rgb(0xFF, 0xC1, 0x4D);

/// Secondary series colour for two-line charts (write vs read, send vs receive).
pub fn secondary(c: Color32) -> Color32 {
    lerp(c, Color32::WHITE, 0.45)
}

pub fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()), f(a.a(), b.a()))
}

pub fn alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// Background tint for a table cell, the busier the warmer (like Task Manager's heat map).
pub fn heat(fraction: f32) -> Option<Color32> {
    if !(fraction > 0.005) {
        return None;
    }
    let f = fraction.clamp(0.0, 1.0).powf(0.6);
    let base = if f < 0.5 {
        lerp(Color32::from_rgb(0x2E, 0x4A, 0x6E), Color32::from_rgb(0x8A, 0x6A, 0x1E), f * 2.0)
    } else {
        lerp(Color32::from_rgb(0x8A, 0x6A, 0x1E), Color32::from_rgb(0xA8, 0x2E, 0x2E), (f - 0.5) * 2.0)
    };
    Some(alpha(base, 0.25 + 0.55 * f))
}

pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 26.0;
        let v = &mut style.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.extreme_bg_color = BG;
        v.faint_bg_color = Color32::from_rgb(0x1B, 0x1F, 0x27);
        v.override_text_color = Some(TEXT);
        v.hyperlink_color = CPU;
        v.selection.bg_fill = alpha(CPU, 0.35);
        v.selection.stroke = Stroke::new(1.0, CPU);
        v.window_stroke = Stroke::new(1.0, BORDER);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_DIM);
        v.widgets.inactive.bg_fill = CARD;
        v.widgets.inactive.weak_bg_fill = CARD;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
        v.widgets.hovered.bg_fill = CARD_HOVER;
        v.widgets.hovered.weak_bg_fill = CARD_HOVER;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, alpha(CPU, 0.6));
        v.widgets.active.bg_fill = alpha(CPU, 0.3);
        v.widgets.active.weak_bg_fill = alpha(CPU, 0.3);
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = egui::CornerRadius::same(6);
        }
        v.window_corner_radius = egui::CornerRadius::same(10);
        v.menu_corner_radius = egui::CornerRadius::same(8);
    });
}

/// Segoe UI and Consolas for the native Windows look. Anything they lack (CJK,
/// symbols) comes from eframe's on-demand system font fallback, so no large
/// fallback fonts are held in memory unless such text is actually shown.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let try_load = |file: &str| std::fs::read(format!("{windir}\\Fonts\\{file}")).ok();

    if let Some(bytes) = try_load("segoeui.ttf") {
        fonts.font_data.insert("segoe".into(), Arc::new(FontData::from_owned(bytes)));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    if let Some(bytes) = try_load("consola.ttf") {
        fonts.font_data.insert("consolas".into(), Arc::new(FontData::from_owned(bytes)));
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "consolas".into());
    }
    ctx.set_fonts(fonts);
}

// ---------------------------------------------------------------- formatting

pub fn bytes(b: u64) -> String {
    bytes_f(b as f64)
}

pub fn bytes_f(b: f64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = b.max(0.0);
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{v:.0} {}", UNITS[i])
    } else if v >= 100.0 {
        format!("{v:.0} {}", UNITS[i])
    } else if v >= 10.0 {
        format!("{v:.1} {}", UNITS[i])
    } else {
        format!("{v:.2} {}", UNITS[i])
    }
}

pub fn rate(bps: f64) -> String {
    if bps < 0.5 {
        return "0".into();
    }
    format!("{}/s", bytes_f(bps))
}

/// Bits per second, for network link speeds.
pub fn bits(bps: f64) -> String {
    let (v, u) = if bps >= 1e9 {
        (bps / 1e9, "Gbps")
    } else if bps >= 1e6 {
        (bps / 1e6, "Mbps")
    } else if bps >= 1e3 {
        (bps / 1e3, "Kbps")
    } else {
        (bps, "bps")
    };
    format!("{v:.1} {u}")
}

pub fn pct(p: f32) -> String {
    if p < 0.05 {
        "0%".into()
    } else if p < 10.0 {
        format!("{p:.1}%")
    } else {
        format!("{p:.0}%")
    }
}

pub fn duration(secs: u64) -> String {
    let d = secs / 86_400;
    let h = (secs % 86_400) / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if d > 0 {
        format!("{d}d {h:02}:{m:02}:{s:02}")
    } else {
        format!("{h:02}:{m:02}:{s:02}")
    }
}
