//! Desktop gadgets: small borderless glass windows with live stats.
//!
//! Each gadget is a deferred egui viewport, so it repaints on its own when the
//! sampler asks it to. That keeps gadgets live while the main window is hidden.

use crate::sampler::{Shared, Snapshot};
use crate::theme;
use crate::ui::Series;
use crate::ui::widgets::{Line, Scale, chart, nice_bytes};
use crate::win;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Shape, Stroke, ViewportBuilder, ViewportId, pos2, vec2};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Overview = 0,
    Cpu = 1,
    Memory = 2,
    Gpu = 3,
    Network = 4,
    Disk = 5,
}

pub const KEYS: [&str; 6] = ["overview", "cpu", "memory", "gpu", "network", "disk"];

impl Kind {
    pub const ALL: [Kind; 6] = [Kind::Overview, Kind::Cpu, Kind::Memory, Kind::Gpu, Kind::Network, Kind::Disk];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Overview => "Overview",
            Kind::Cpu => "CPU",
            Kind::Memory => "Memory",
            Kind::Gpu => "GPU",
            Kind::Network => "Network",
            Kind::Disk => "Disk",
        }
    }

    fn size(self) -> egui::Vec2 {
        match self {
            Kind::Overview => vec2(270.0, 214.0),
            Kind::Cpu | Kind::Memory | Kind::Gpu => vec2(176.0, 196.0),
            Kind::Network | Kind::Disk => vec2(270.0, 142.0),
        }
    }

    fn title(self) -> String {
        format!("Task Manager+ {} gadget", self.label())
    }

    fn viewport_id(self) -> ViewportId {
        ViewportId::from_hash_of(("tmplus-gadget", KEYS[self as usize]))
    }
}

/// Rolling data shared by all gadget windows (they may repaint without the main window).
#[derive(Default)]
struct Feed {
    last_seq: u64,
    cpu: Series,
    mem: Series,
    gpu: Series,
    rx: Series,
    tx: Series,
    dr: Series,
    dw: Series,
    /// Gadget windows that already got their backdrop.
    styled: HashSet<Kind>,
}

impl Feed {
    fn update(&mut self, s: &Snapshot) {
        if s.seq == self.last_seq {
            return;
        }
        self.last_seq = s.seq;
        self.cpu.push(s.cpu);
        self.mem.push(s.mem_pct());
        self.gpu.push(s.gpu.unwrap_or(0.0));
        self.rx.push(s.net_rx as f32);
        self.tx.push(s.net_tx as f32);
        self.dr.push(s.disk_r as f32);
        self.dw.push(s.disk_w as f32);
    }
}

static FEED: Mutex<Option<Feed>> = Mutex::new(None);

/// Called by the main window every frame. Shows the enabled gadgets and tells
/// the sampler which viewports to repaint.
pub fn show_all(ctx: &egui::Context, shared: &Arc<Shared>) {
    let cfg = shared.settings.lock().unwrap().gadgets.clone();
    let mut ids = Vec::new();
    if cfg.shown {
        let monitor = ctx.input(|i| i.viewport().monitor_size).unwrap_or(vec2(1920.0, 1080.0));
        let mut auto_y = 60.0;
        for kind in Kind::ALL {
            let item = &cfg.items[kind as usize];
            if !item.on {
                continue;
            }
            let size = kind.size();
            // Default placement: a column along the right edge of the screen.
            let pos = item.pos.map(|[x, y]| pos2(x, y)).unwrap_or_else(|| {
                let p = pos2(monitor.x - size.x - 24.0, auto_y);
                auto_y += size.y + 12.0;
                p
            });
            let builder = ViewportBuilder::default()
                .with_title(kind.title())
                .with_decorations(false)
                .with_transparent(true)
                .with_resizable(false)
                .with_taskbar(false)
                .with_inner_size(size)
                .with_position(pos)
                .with_window_level(if cfg.on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal });
            let sh = shared.clone();
            ctx.show_viewport_deferred(kind.viewport_id(), builder, move |ui, _class| gadget_ui(ui, kind, &sh));
            ids.push(kind.viewport_id());
        }
    }
    *shared.gadget_viewports.lock().unwrap() = ids;
}

fn find_window(title: &str) -> Option<windows::Win32::Foundation::HWND> {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId};
    use windows::core::BOOL;
    struct Search<'a> {
        title: &'a str,
        found: Option<HWND>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let s = &mut *(lparam.0 as *mut Search);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == std::process::id() {
                let mut buf = [0u16; 128];
                let n = GetWindowTextW(hwnd, &mut buf) as usize;
                if String::from_utf16_lossy(&buf[..n]) == s.title {
                    s.found = Some(hwnd);
                    return false.into();
                }
            }
            true.into()
        }
    }
    let mut s = Search { title, found: None };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut s as *mut _ as isize));
    }
    s.found
}

fn gadget_ui(ui: &mut egui::Ui, kind: Kind, shared: &Arc<Shared>) {
    let ctx = ui.ctx().clone();
    let snap = shared.latest();
    let mut feed_guard = FEED.lock().unwrap();
    let feed = feed_guard.get_or_insert_with(Feed::default);
    if let Some(s) = &snap {
        feed.update(s);
    }
    // Give the window the same Windows backdrop as the main window, once.
    if !feed.styled.contains(&kind)
        && let Some(hwnd) = find_window(&kind.title())
    {
        let mode = shared.settings.lock().unwrap().appearance;
        win::glass::strip_caption(hwnd);
        win::glass::apply(hwnd, mode);
        feed.styled.insert(kind);
    }

    let rect = ui.max_rect();
    let resp = ui.interact(rect, ui.scope_id().with("gadget-drag"), Sense::click_and_drag());
    ui.painter().extend(theme::surface(rect.shrink(1.0), 16.0, resp.hovered(), None));

    if resp.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    // Windows runs the drag itself, so egui may never see it end: just persist
    // the position whenever the window has moved and no button is held.
    if let Some(r) = ctx.input(|i| i.viewport().outer_rect)
        && !ctx.input(|i| i.pointer.any_down())
    {
        let mut s = shared.settings.lock().unwrap();
        let item = &mut s.gadgets.items[kind as usize];
        let moved = item.pos.is_none_or(|[x, y]| (x - r.min.x).abs() > 1.0 || (y - r.min.y).abs() > 1.0);
        if moved {
            item.pos = Some([r.min.x, r.min.y]);
            s.save();
        }
    }
    if resp.double_clicked() {
        win::tray::show_app(win::tray::OPEN_NONE);
    }
    resp.context_menu(|ui| {
        ui.set_min_width(190.0);
        if ui.button("Open Task Manager+").clicked() {
            win::tray::show_app(win::tray::OPEN_NONE);
            ui.close();
        }
        ui.separator();
        let mut s = shared.settings.lock().unwrap();
        let mut on_top = s.gadgets.on_top;
        if ui.checkbox(&mut on_top, "Stay on top").clicked() {
            s.gadgets.on_top = on_top;
            s.save();
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
            ui.close();
        }
        if ui.button(format!("Close {} gadget", kind.label())).clicked() {
            s.gadgets.items[kind as usize].on = false;
            s.save();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ui.close();
        }
        if ui.button("Hide all gadgets").clicked() {
            s.gadgets.shown = false;
            s.save();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ui.close();
        }
    });
    // A gadget closed from its own menu must not be re-created by the main window.
    if ctx.input(|i| i.viewport().close_requested()) {
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    let Some(s) = snap else { return };
    let inner = rect.shrink2(vec2(16.0, 14.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    match kind {
        Kind::Overview => overview(&mut child, &s, feed),
        Kind::Cpu => ring_gadget(
            &mut child,
            "CPU",
            s.cpu,
            &format!("{:.2} GHz", s.cpu_mhz as f32 / 1000.0),
            theme::CPU,
            &feed.cpu,
        ),
        Kind::Memory => ring_gadget(
            &mut child,
            "Memory",
            s.mem_pct(),
            &format!("{:.1} / {:.1} GB", s.mem_used as f64 / (1u64 << 30) as f64, s.mem_total as f64 / (1u64 << 30) as f64),
            theme::MEM,
            &feed.mem,
        ),
        Kind::Gpu => {
            let g = s.gpus.iter().find(|g| g.usage.is_some()).or(s.gpus.first());
            let sub = g
                .and_then(|g| match (g.used_mem, g.total_mem) {
                    (Some(u), Some(t)) => Some(format!("{} / {}", theme::bytes(u), theme::bytes(t))),
                    _ => None,
                })
                .unwrap_or_default();
            ring_gadget(&mut child, "GPU", s.gpu.unwrap_or(0.0), &sub, theme::GPU, &feed.gpu)
        }
        Kind::Network => rate_gadget(&mut child, "Network", "↓", s.net_rx, "↑", s.net_tx, theme::NET, &feed.rx, &feed.tx),
        Kind::Disk => rate_gadget(&mut child, "Disk", "R", s.disk_r, "W", s.disk_w, theme::DISK, &feed.dr, &feed.dw),
    }
}

fn header(ui: &mut egui::Ui, title: &str, color: Color32) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 4.0, color);
        ui.label(RichText::new(title).size(13.0).color(theme::TEXT_DIM).strong());
    });
}

/// Ring gauge with a soft glow under the arc.
fn ring(painter: &egui::Painter, center: Pos2, radius: f32, frac: f32, color: Color32) {
    let width = 9.0;
    painter.circle_stroke(center, radius, Stroke::new(width, Color32::from_rgba_unmultiplied(255, 255, 255, 18)));
    let frac = frac.clamp(0.0, 1.0);
    if frac <= 0.002 {
        return;
    }
    let steps = (frac * 96.0).ceil().max(2.0) as usize;
    let start = -std::f32::consts::FRAC_PI_2;
    let pts: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let a = start + std::f32::consts::TAU * frac * i as f32 / steps as f32;
            center + vec2(a.cos(), a.sin()) * radius
        })
        .collect();
    painter.add(Shape::line(pts.clone(), Stroke::new(width + 8.0, theme::alpha(color, 0.18))));
    painter.add(Shape::line(pts.clone(), Stroke::new(width, color)));
    // Round end caps.
    painter.circle_filled(pts[0], width / 2.0, color);
    painter.circle_filled(*pts.last().unwrap(), width / 2.0, theme::lerp(color, Color32::WHITE, 0.25));
}

fn ring_gadget(ui: &mut egui::Ui, title: &str, pct: f32, sub: &str, color: Color32, series: &Series) {
    header(ui, title, color);
    let rect = ui.max_rect();
    let center = pos2(rect.center().x, rect.top() + 92.0);
    let p = ui.painter();
    ring(p, center, 50.0, pct / 100.0, color);
    p.text(center - vec2(0.0, 4.0), egui::Align2::CENTER_CENTER, theme::pct(pct), egui::FontId::proportional(26.0), theme::TEXT);
    p.text(center + vec2(0.0, 20.0), egui::Align2::CENTER_CENTER, sub, egui::FontId::proportional(11.0), theme::TEXT_DIM);
    // Tiny sparkline along the bottom.
    let spark = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 22.0), rect.max);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(spark));
    chart(&mut child, spark.size(), &[Line { data: series, color, fill: true }], Scale::Percent, false);
}

#[allow(clippy::too_many_arguments)]
fn rate_gadget(
    ui: &mut egui::Ui,
    title: &str,
    a_label: &str,
    a: f64,
    b_label: &str,
    b: f64,
    color: Color32,
    sa: &Series,
    sb: &Series,
) {
    header(ui, title, color);
    ui.horizontal(|ui| {
        ui.label(RichText::new(a_label).size(14.0).color(color));
        ui.label(RichText::new(theme::rate(a)).size(20.0));
        ui.add_space(10.0);
        ui.label(RichText::new(b_label).size(14.0).color(theme::secondary(color)));
        ui.label(RichText::new(theme::rate(b)).size(20.0).color(theme::TEXT_DIM));
    });
    let size = vec2(ui.available_width(), ui.available_height().max(30.0));
    chart(
        ui,
        size,
        &[Line { data: sa, color, fill: true }, Line { data: sb, color: theme::secondary(color), fill: false }],
        Scale::Auto,
        false,
    );
}

fn overview(ui: &mut egui::Ui, s: &Snapshot, feed: &Feed) {
    header(ui, "Task Manager+", theme::CPU);
    ui.add_space(2.0);
    let net_max = nice_bytes(feed.rx.max().max(feed.tx.max()).max(1024.0) * 1.1);
    let disk_max = nice_bytes(feed.dr.max().max(feed.dw.max()).max(1024.0 * 64.0) * 1.1);
    let rows: [(&str, f32, String, Color32); 5] = [
        ("CPU", s.cpu / 100.0, theme::pct(s.cpu), theme::CPU),
        ("Memory", s.mem_pct() / 100.0, theme::pct(s.mem_pct()), theme::MEM),
        ("GPU", s.gpu.unwrap_or(0.0) / 100.0, s.gpu.map(theme::pct).unwrap_or_else(|| "—".into()), theme::GPU),
        ("Disk", ((s.disk_r + s.disk_w) as f32 / disk_max).min(1.0), theme::rate(s.disk_r + s.disk_w), theme::DISK),
        ("Network", ((s.net_rx + s.net_tx) as f32 / net_max).min(1.0), theme::rate(s.net_rx + s.net_tx), theme::NET),
    ];
    for (label, frac, value, color) in rows {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
        let p = ui.painter();
        p.text(pos2(r.left(), r.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(12.5), theme::TEXT_DIM);
        p.text(pos2(r.right(), r.center().y), egui::Align2::RIGHT_CENTER, value, egui::FontId::proportional(13.5), theme::TEXT);
        let bar = Rect::from_min_max(pos2(r.left() + 62.0, r.center().y - 3.0), pos2(r.right() - 74.0, r.center().y + 3.0));
        p.rect_filled(bar, 3, Color32::from_rgba_unmultiplied(255, 255, 255, 20));
        let mut fill = bar;
        fill.set_width(bar.width() * frac.clamp(0.0, 1.0));
        if fill.width() > 0.5 {
            p.rect_filled(fill.expand(2.0), 5, theme::alpha(color, 0.18));
            p.rect_filled(fill, 3, color);
        }
    }
}
