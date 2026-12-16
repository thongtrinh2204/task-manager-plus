//! Custom-painted widgets: area charts, sparklines, metric cards, bars.

use super::{LIVE_POINTS, Series};
use crate::theme;
use eframe::egui::{self, Color32, Mesh, Pos2, Rect, Sense, Shape, Stroke, Vec2, pos2, vec2};

#[derive(Clone, Copy)]
pub enum Scale {
    /// Fixed 0–100.
    Percent,
    /// Rounded-up maximum of the visible data (for byte rates).
    Auto,
}

pub struct Line<'a> {
    pub data: &'a Series,
    pub color: Color32,
    pub fill: bool,
}

/// Round a byte quantity up to a nice axis maximum in binary units (1, 2, 5, 10… KB/MB/GB).
pub fn nice_bytes(v: f32) -> f32 {
    let mut unit = 1.0f32;
    while v / unit >= 1000.0 && unit < 1024f32.powi(4) {
        unit *= 1024.0;
    }
    nice_max(v / unit) * unit
}

/// Round up to a "nice" axis maximum: 1, 2, 5 × 10ⁿ.
pub fn nice_max(v: f32) -> f32 {
    if v <= 0.0 {
        return 1.0;
    }
    let exp = v.log10().floor();
    let base = 10f32.powf(exp);
    let m = v / base;
    let nice = if m <= 1.0 {
        1.0
    } else if m <= 2.0 {
        2.0
    } else if m <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * base
}

/// Area chart of live series, newest sample at the right edge.
pub fn chart(ui: &mut egui::Ui, size: Vec2, lines: &[Line], scale: Scale, grid: bool) -> (egui::Response, f32) {
    let (resp, painter) = ui.allocate_painter(size, Sense::hover());
    let rect = resp.rect;
    let max = match scale {
        Scale::Percent => 100.0,
        Scale::Auto => nice_bytes(lines.iter().map(|l| l.data.max()).fold(0.0, f32::max) * 1.1),
    };
    if grid {
        painter.rect_filled(rect, 6, theme::alpha(theme::bg(), 0.6));
        let gs = Stroke::new(1.0, theme::alpha(theme::BORDER, 0.6));
        for i in 1..4 {
            let y = rect.top() + rect.height() * i as f32 / 4.0;
            painter.hline(rect.x_range(), y, gs);
        }
        for i in 1..6 {
            let x = rect.left() + rect.width() * i as f32 / 6.0;
            painter.vline(x, rect.y_range(), gs);
        }
        painter.rect_stroke(rect, 6, Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
    }
    let inner = rect.shrink(1.0);
    for l in lines {
        draw_series(&painter, inner, l.data, max, l.color, l.fill);
    }
    (resp, max)
}

fn draw_series(painter: &egui::Painter, rect: Rect, s: &Series, max: f32, color: Color32, fill: bool) {
    let n = s.data.len();
    if n < 2 {
        return;
    }
    let step = rect.width() / (LIVE_POINTS - 1) as f32;
    let x0 = rect.right() - step * (n - 1) as f32;
    let pts: Vec<Pos2> = s
        .data
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let f = (v / max).clamp(0.0, 1.0);
            pos2(x0 + step * i as f32, rect.bottom() - f * rect.height())
        })
        .collect();
    if fill {
        area(painter, &pts, rect.bottom(), color);
    }
    painter.add(Shape::line(pts, Stroke::new(1.5, color)));
}

/// Filled area under a polyline with a vertical fade.
pub fn area(painter: &egui::Painter, pts: &[Pos2], base_y: f32, color: Color32) {
    let mut mesh = Mesh::default();
    let top = theme::alpha(color, 0.35);
    let bottom = theme::alpha(color, 0.04);
    for (i, p) in pts.iter().enumerate() {
        mesh.colored_vertex(*p, top);
        mesh.colored_vertex(pos2(p.x, base_y), bottom);
        if i > 0 {
            let k = (i as u32) * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k + 1, k);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// A headline card: label, big value, sub-line, and a sparkline.
#[allow(clippy::too_many_arguments)]
pub fn metric_card(
    ui: &mut egui::Ui,
    width: f32,
    title: &str,
    value: &str,
    sub: &str,
    color: Color32,
    lines: &[Line],
    scale: Scale,
    selected: bool,
) -> egui::Response {
    let height = 86.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    // Unclipped painter for the surface so its shadow can spill outside the card.
    ui.painter().extend(theme::surface(rect, 12.0, resp.hovered(), selected.then_some(color)));
    let painter = ui.painter_at(rect);

    let pad = 12.0;
    painter.circle_filled(pos2(rect.left() + pad + 3.0, rect.top() + pad + 7.0), 3.5, color);
    painter.text(
        pos2(rect.left() + pad + 12.0, rect.top() + pad),
        egui::Align2::LEFT_TOP,
        title,
        egui::FontId::proportional(13.0),
        theme::TEXT_DIM,
    );
    painter.text(
        pos2(rect.left() + pad, rect.top() + pad + 20.0),
        egui::Align2::LEFT_TOP,
        value,
        egui::FontId::proportional(24.0),
        theme::TEXT,
    );
    painter.text(
        pos2(rect.left() + pad, rect.bottom() - pad),
        egui::Align2::LEFT_BOTTOM,
        sub,
        egui::FontId::proportional(11.5),
        theme::TEXT_DIM,
    );
    // sparkline in the right half
    let spark = Rect::from_min_max(
        pos2(rect.left() + width * 0.46, rect.top() + 14.0),
        pos2(rect.right() - pad, rect.bottom() - 12.0),
    );
    let max = match scale {
        Scale::Percent => 100.0,
        Scale::Auto => nice_bytes(lines.iter().map(|l| l.data.max()).fold(0.0, f32::max) * 1.1),
    };
    for l in lines {
        draw_series(&painter, spark, l.data, max, l.color, l.fill);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Thin horizontal usage bar.
pub fn bar(ui: &mut egui::Ui, width: f32, fraction: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 3, theme::alpha(theme::TEXT_FAINT, 0.35));
    let mut fill = rect;
    fill.set_width(rect.width() * fraction.clamp(0.0, 1.0));
    if fill.width() > 0.5 {
        ui.painter().rect_filled(fill, 3, color);
    }
}

/// Card-style container.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    glass_frame(ui, 12, 12.0, add).inner
}

/// A frame whose background is a glass surface (or a plain card in solid mode).
/// The surface is painted *behind* the content once its size is known.
pub fn glass_frame<R>(
    ui: &mut egui::Ui,
    margin: i8,
    radius: f32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let slot = ui.painter().add(egui::Shape::Noop);
    let inner = egui::Frame::new().corner_radius(radius as u8).inner_margin(egui::Margin::same(margin)).show(ui, add);
    let hovered = ui.rect_contains_pointer(inner.response.rect) && inner.response.sense.senses_click();
    ui.painter().set(slot, egui::Shape::Vec(theme::surface(inner.response.rect, radius, hovered, None)));
    inner
}

/// Label-over-value block with a fixed minimum width; never wraps mid-word.
pub fn stat_block(ui: &mut egui::Ui, label: &str, value: impl Into<String>, min_width: f32) {
    ui.allocate_ui_with_layout(vec2(min_width, 44.0), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_min_width(min_width);
        ui.add(
            egui::Label::new(egui::RichText::new(label).size(11.5).color(theme::TEXT_DIM))
                .wrap_mode(egui::TextWrapMode::Extend),
        );
        ui.add(egui::Label::new(egui::RichText::new(value.into()).size(17.0)).wrap_mode(egui::TextWrapMode::Extend));
    });
}

pub fn section_title(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(12.0).color(theme::TEXT_DIM).strong());
}
