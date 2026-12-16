//! Colours, fonts, global style and value formatting.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, Mesh, Pos2, Rect, Shape, Stroke, pos2, vec2};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

// Opaque palette (the "Solid" appearance, and the base tint of glass surfaces).
const BG_SOLID: Color32 = Color32::from_rgb(0x12, 0x14, 0x19);
const PANEL_SOLID: Color32 = Color32::from_rgb(0x18, 0x1B, 0x22);
const CARD_SOLID: Color32 = Color32::from_rgb(0x1E, 0x22, 0x2B);
const CARD_HOVER_SOLID: Color32 = Color32::from_rgb(0x25, 0x2A, 0x35);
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

/// Whether the glass look is active (a system backdrop shows through).
static GLASS: AtomicBool = AtomicBool::new(false);

pub fn glass() -> bool {
    GLASS.load(Ordering::Relaxed)
}

/// Window chrome: header, metric strip, status bar.
pub fn bg() -> Color32 {
    if glass() { Color32::from_rgba_unmultiplied(10, 12, 18, 55) } else { BG_SOLID }
}
/// Main content area.
pub fn panel() -> Color32 {
    if glass() { Color32::from_rgba_unmultiplied(14, 16, 22, 85) } else { PANEL_SOLID }
}
pub fn card() -> Color32 {
    if glass() { Color32::from_rgba_unmultiplied(255, 255, 255, 16) } else { CARD_SOLID }
}
pub fn card_hover() -> Color32 {
    if glass() { Color32::from_rgba_unmultiplied(255, 255, 255, 30) } else { CARD_HOVER_SOLID }
}
/// Popups, menus and tooltips: nearly opaque even with glass, for legibility
/// (egui can't blur what's beneath a popup).
pub fn popup() -> Color32 {
    if glass() { Color32::from_rgba_unmultiplied(26, 29, 37, 245) } else { PANEL_SOLID }
}

/// Secondary series colour for two-line charts (write vs read, send vs receive).
pub fn secondary(c: Color32) -> Color32 {
    lerp(c, Color32::WHITE, 0.45)
}

pub fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    let (a, b) = (a.to_srgba_unmultiplied(), b.to_srgba_unmultiplied());
    Color32::from_rgba_unmultiplied(f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2]), f(a[3], b[3]))
}

pub fn alpha(c: Color32, a: f32) -> Color32 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (a.clamp(0.0, 1.0) * 255.0) as u8)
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

/// Install fonts and visuals. Call again (without fonts) when the appearance changes.
pub fn install(ctx: &egui::Context, glass_on: bool) {
    install_fonts(ctx);
    set_glass(ctx, glass_on);
}

pub fn set_glass(ctx: &egui::Context, on: bool) {
    GLASS.store(on, Ordering::Relaxed);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 26.0;
        let v = &mut style.visuals;
        *v = egui::Visuals::dark();
        let rim = if on { Color32::from_rgba_unmultiplied(255, 255, 255, 26) } else { BORDER };
        v.panel_fill = panel();
        v.window_fill = popup();
        v.extreme_bg_color = if on { Color32::from_rgba_unmultiplied(0, 0, 0, 70) } else { BG_SOLID };
        v.faint_bg_color = if on { Color32::from_rgba_unmultiplied(255, 255, 255, 7) } else { Color32::from_rgb(0x1B, 0x1F, 0x27) };
        v.override_text_color = Some(TEXT);
        v.hyperlink_color = CPU;
        v.selection.bg_fill = alpha(CPU, if on { 0.30 } else { 0.35 });
        v.selection.stroke = Stroke::new(1.0, CPU);
        v.window_stroke = Stroke::new(1.0, if on { Color32::from_rgba_unmultiplied(255, 255, 255, 36) } else { BORDER });
        if on {
            v.window_shadow = egui::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(110) };
            v.popup_shadow = egui::Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(100) };
        }
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, rim);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_DIM);
        v.widgets.inactive.bg_fill = card();
        v.widgets.inactive.weak_bg_fill = card();
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, rim);
        v.widgets.hovered.bg_fill = card_hover();
        v.widgets.hovered.weak_bg_fill = card_hover();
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
            w.corner_radius = egui::CornerRadius::same(if on { 8 } else { 6 });
        }
        v.window_corner_radius = egui::CornerRadius::same(if on { 14 } else { 10 });
        v.menu_corner_radius = egui::CornerRadius::same(if on { 12 } else { 8 });
    });
}

// ---------------------------------------------------------------- glass surfaces

/// Points around a rounded rectangle (clockwise from the top-left arc).
fn rounded_outline(rect: Rect, r: f32) -> Vec<Pos2> {
    let r = r.min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.0);
    let corners = [
        (pos2(rect.left() + r, rect.top() + r), 180.0f32),
        (pos2(rect.right() - r, rect.top() + r), 270.0),
        (pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (pos2(rect.left() + r, rect.bottom() - r), 90.0),
    ];
    let steps = 6;
    let mut pts = Vec::with_capacity(4 * (steps + 1));
    for (c, start) in corners {
        for i in 0..=steps {
            let a = (start + 90.0 * i as f32 / steps as f32).to_radians();
            pts.push(pos2(c.x + r * a.cos(), c.y + r * a.sin()));
        }
    }
    pts
}

/// Rounded rectangle filled with a vertical gradient (convex, so a fan works).
fn gradient_fill(rect: Rect, r: f32, top: Color32, bottom: Color32) -> Mesh {
    let mut mesh = Mesh::default();
    let color_at = |y: f32| lerp(top, bottom, ((y - rect.top()) / rect.height().max(1.0)).powf(0.7));
    mesh.colored_vertex(rect.center(), color_at(rect.center().y));
    let outline = rounded_outline(rect, r);
    for p in &outline {
        mesh.colored_vertex(*p, color_at(p.y));
    }
    let n = outline.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    mesh
}

/// A 1 px highlight along the top edge that fades out towards the corners,
/// the specular "rim" that makes a pane read as glass.
fn top_highlight(rect: Rect, r: f32, strength: f32) -> Mesh {
    let mut mesh = Mesh::default();
    let (x0, x1) = (rect.left() + r * 0.6, rect.right() - r * 0.6);
    let y = rect.top() + 0.5;
    let segs = 16;
    for i in 0..=segs {
        let t = i as f32 / segs as f32;
        let x = x0 + (x1 - x0) * t;
        // brightest a little left of centre, like light from the upper left
        let a = (1.0 - ((t - 0.4) * 2.0).powi(2)).max(0.0) * strength;
        let c = Color32::from_rgba_unmultiplied(255, 255, 255, (a * 255.0) as u8);
        mesh.colored_vertex(pos2(x, y - 0.5), c);
        mesh.colored_vertex(pos2(x, y + 0.6), alpha(c, a * 0.4));
        if i > 0 {
            let k = (i as u32) * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k + 1, k);
        }
    }
    mesh
}

/// Shapes for a glass (or, in solid mode, a plain card) surface behind `rect`.
pub fn surface(rect: Rect, radius: f32, hovered: bool, accent: Option<Color32>) -> Vec<Shape> {
    if !glass() {
        let fill = if hovered { card_hover() } else { card() };
        let border = accent.map(|c| alpha(c, 0.8)).unwrap_or(BORDER);
        return vec![
            Shape::rect_filled(rect, radius, fill),
            Shape::rect_stroke(rect, radius, Stroke::new(1.0, border), egui::StrokeKind::Inside),
        ];
    }
    let lift: f32 = if hovered { 1.6 } else { 1.0 };
    let mut shapes = Vec::with_capacity(5);
    // Soft drop shadow lifts the pane off the backdrop.
    let shadow = egui::Shadow { offset: [0, 4], blur: 18, spread: 0, color: Color32::from_black_alpha(55) };
    shapes.push(Shape::from(shadow.as_shape(rect, radius)));
    // Dark tint keeps text readable over bright wallpapers…
    shapes.push(Shape::rect_filled(rect, radius, Color32::from_rgba_unmultiplied(12, 14, 20, 92)));
    // …and a white sheen, brighter at the top, gives the glassy body.
    let top = Color32::from_rgba_unmultiplied(255, 255, 255, (22.0 * lift) as u8);
    let bottom = Color32::from_rgba_unmultiplied(255, 255, 255, (5.0 * lift) as u8);
    shapes.push(Shape::mesh(gradient_fill(rect, radius, top, bottom)));
    // Thin rim around the whole pane, tinted by the accent when selected.
    let rim = match accent {
        Some(c) => alpha(c, 0.75),
        None => Color32::from_rgba_unmultiplied(255, 255, 255, (26.0 * lift) as u8),
    };
    shapes.push(Shape::rect_stroke(rect, radius, Stroke::new(1.0, rim), egui::StrokeKind::Inside));
    shapes.push(Shape::mesh(top_highlight(rect.shrink(0.5), radius, 0.55 * lift.min(1.3))));
    shapes
}

/// Soft radial colour glows painted behind everything: with a blurred backdrop
/// they give the glass something to tint, like light through coloured liquid.
pub fn paint_glows(ctx: &egui::Context) {
    if !glass() {
        return;
    }
    let screen = ctx.content_rect();
    let painter = ctx.layer_painter(egui::LayerId::background());
    let (w, h) = (screen.width(), screen.height());
    let blobs = [
        (pos2(0.12, 0.18), 0.60, CPU, 0.30),
        (pos2(0.88, 0.62), 0.55, MEM, 0.26),
        (pos2(0.45, 1.05), 0.50, GPU, 0.18),
    ];
    for (c, rad, color, strength) in blobs {
        let center = screen.min + vec2(c.x * w, c.y * h);
        let r = rad * w.max(h);
        let mut mesh = Mesh::default();
        let rings: [(f32, f32); 4] = [(0.0, 1.0), (0.35, 0.55), (0.7, 0.18), (1.0, 0.0)];
        let segs = 48u32;
        mesh.colored_vertex(center, alpha(color, strength));
        for (ri, &(f, a)) in rings.iter().enumerate().skip(1) {
            for s in 0..segs {
                let ang = s as f32 / segs as f32 * std::f32::consts::TAU;
                mesh.colored_vertex(center + vec2(ang.cos(), ang.sin()) * r * f, alpha(color, strength * a));
            }
            let base = 1 + (ri as u32 - 1) * segs;
            for s in 0..segs {
                let (a, b) = (base + s, base + (s + 1) % segs);
                if ri == 1 {
                    mesh.add_triangle(0, a, b);
                } else {
                    let (pa, pb) = (a - segs, b - segs);
                    mesh.add_triangle(pa, a, b);
                    mesh.add_triangle(pa, b, pb);
                }
            }
        }
        painter.add(Shape::mesh(mesh));
    }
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
