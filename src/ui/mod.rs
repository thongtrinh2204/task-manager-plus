//! UI: shared helpers plus one module per tab.

pub mod alerts;
pub mod details;
pub mod filelocks;
pub mod hardware;
pub mod history;
pub mod network;
pub mod performance;
pub mod processes;
pub mod services;
pub mod startup;
pub mod storage;
#[cfg(test)]
pub mod testing;
pub mod widgets;

use crate::sampler::{Shared, Snapshot};
use crate::theme;
use eframe::egui::{self, Color32, TextureHandle, TextureOptions};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

// ------------------------------------------------------------------ jobs

/// A unit of blocking work run on its own thread, polled from the UI.
pub struct Job<T> {
    rx: Option<Receiver<T>>,
}

impl<T> Default for Job<T> {
    fn default() -> Self {
        Self { rx: None }
    }
}

impl<T: Send + 'static> Job<T> {
    pub fn spawn(&mut self, ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f());
            ctx.request_repaint();
        });
        self.rx = Some(rx);
    }

    pub fn running(&self) -> bool {
        self.rx.is_some()
    }

    pub fn poll(&mut self) -> Option<T> {
        let rx = self.rx.as_ref()?;
        match rx.try_recv() {
            Ok(v) => {
                self.rx = None;
                Some(v)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                None
            }
        }
    }
}

// ------------------------------------------------------------------ toasts

pub struct Toast {
    pub text: String,
    pub error: bool,
    pub at: Instant,
}

#[derive(Default)]
pub struct Toasts {
    items: Vec<Toast>,
}

impl Toasts {
    pub fn ok(&mut self, text: impl Into<String>) {
        self.items.push(Toast { text: text.into(), error: false, at: Instant::now() });
    }
    pub fn err(&mut self, text: impl Into<String>) {
        self.items.push(Toast { text: text.into(), error: true, at: Instant::now() });
    }
    pub fn result(&mut self, r: Result<(), String>, ok: impl Into<String>, what: &str) {
        match r {
            Ok(()) => self.ok(ok),
            Err(e) => self.err(format!("{what}: {}", explain_error(&e))),
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        let ttl = Duration::from_secs(5);
        self.items.retain(|t| t.at.elapsed() < ttl);
        if self.items.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -40.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                for t in &self.items {
                    let c = if t.error { theme::DANGER } else { theme::OK };
                    egui::Frame::new()
                        .fill(theme::popup())
                        .shadow(egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: egui::Color32::from_black_alpha(90) })
                        .stroke(egui::Stroke::new(1.0, theme::alpha(c, 0.7)))
                        .corner_radius(8)
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_max_width(420.0);
                            ui.horizontal(|ui| {
                                ui.colored_label(c, if t.error { "✖" } else { "✔" });
                                ui.label(&t.text);
                            });
                        });
                    ui.add_space(6.0);
                }
            });
        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

/// Make common Win32 failures actionable.
pub fn explain_error(e: &str) -> String {
    let lower = e.to_lowercase();
    if lower.contains("access is denied") || lower.contains("0x80070005") {
        format!("{e} — try “Run as administrator”")
    } else {
        e.to_string()
    }
}

// ------------------------------------------------------------------ icons

/// Turns exe metadata icons into GPU textures, once per path.
#[derive(Default)]
pub struct Icons {
    cache: HashMap<PathBuf, Option<TextureHandle>>,
}

impl Icons {
    pub fn get(&mut self, ctx: &egui::Context, shared: &Shared, path: &Path) -> Option<TextureHandle> {
        if let Some(t) = self.cache.get(path) {
            return t.clone();
        }
        let meta = shared.meta(&path.to_path_buf())?; // not loaded yet: try next frame
        let tex = meta.icon.as_ref().map(|ic| {
            let img = egui::ColorImage::from_rgba_unmultiplied(ic.size, &ic.rgba);
            ctx.load_texture(path.to_string_lossy(), img, TextureOptions::LINEAR)
        });
        self.cache.insert(path.to_path_buf(), tex.clone());
        tex
    }
}

/// Draw a 16px icon (or a neutral placeholder) at the start of a row.
pub fn icon(ui: &mut egui::Ui, tex: Option<&TextureHandle>) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
    match tex {
        Some(t) => {
            egui::Image::new(egui::load::SizedTexture::new(t.id(), egui::vec2(16.0, 16.0))).paint_at(ui, rect);
        }
        None => {
            ui.painter().rect_filled(rect.shrink(2.0), 3, theme::alpha(theme::TEXT_FAINT, 0.5));
        }
    }
}

// ------------------------------------------------------------------ live series

pub const LIVE_POINTS: usize = 120;

#[derive(Clone, Default)]
pub struct Series {
    pub data: VecDeque<f32>,
}

impl Series {
    pub fn push(&mut self, v: f32) {
        if self.data.len() >= LIVE_POINTS {
            self.data.pop_front();
        }
        self.data.push_back(v);
    }
    pub fn last(&self) -> f32 {
        self.data.back().copied().unwrap_or(0.0)
    }
    pub fn max(&self) -> f32 {
        self.data.iter().copied().fold(0.0, f32::max)
    }
}

/// Rolling in-memory history for the sparklines and Performance tab.
#[derive(Default)]
pub struct Live {
    pub cpu: Series,
    pub mem: Series,
    pub disk_r: Series,
    pub disk_w: Series,
    pub net_rx: Series,
    pub net_tx: Series,
    pub gpu: Series,
    pub cores: Vec<Series>,
    pub disks: HashMap<String, (Series, Series)>,
    pub nets: HashMap<String, (Series, Series)>,
    pub gpus: Vec<(Series, Series)>,
}

impl Live {
    pub fn push(&mut self, s: &Snapshot) {
        self.cpu.push(s.cpu);
        self.mem.push(s.mem_pct());
        self.disk_r.push(s.disk_r as f32);
        self.disk_w.push(s.disk_w as f32);
        self.net_rx.push(s.net_rx as f32);
        self.net_tx.push(s.net_tx as f32);
        self.gpu.push(s.gpu.unwrap_or(0.0));
        self.cores.resize_with(s.cores.len(), Series::default);
        for (c, v) in self.cores.iter_mut().zip(&s.cores) {
            c.push(*v);
        }
        for d in &s.disks {
            let e = self.disks.entry(d.mount.clone()).or_default();
            e.0.push(d.read_bps as f32);
            e.1.push(d.write_bps as f32);
        }
        for n in &s.nets {
            let e = self.nets.entry(n.name.clone()).or_default();
            e.0.push(n.rx_bps as f32);
            e.1.push(n.tx_bps as f32);
        }
        self.gpus.resize_with(s.gpus.len(), Default::default);
        for (g, st) in self.gpus.iter_mut().zip(&s.gpus) {
            g.0.push(st.usage.unwrap_or(0.0));
            let mem = match (st.used_mem, st.total_mem) {
                (Some(u), Some(t)) if t > 0 => u as f32 / t as f32 * 100.0,
                _ => 0.0,
            };
            g.1.push(mem);
        }
    }
}

// ------------------------------------------------------------------ misc helpers

pub fn dim(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).color(theme::TEXT_DIM)
}

pub fn status_color(state: &str) -> Color32 {
    match state {
        "Running" | "ESTABLISHED" => theme::OK,
        "Stopped" | "CLOSED" | "TIME_WAIT" | "CLOSE_WAIT" => theme::TEXT_DIM,
        "LISTEN" => theme::CPU,
        _ => theme::WARN,
    }
}

pub fn copy(ui: &egui::Ui, text: impl Into<String>) {
    ui.ctx().copy_text(text.into());
}

/// Paint a heat-map tint behind the current table cell.
pub fn heat_bg(ui: &mut egui::Ui, fraction: f32) {
    if let Some(c) = theme::heat(fraction) {
        let r = ui.max_rect().expand2(egui::vec2(4.0, 2.0));
        ui.painter().rect_filled(r, 0, c);
    }
}

/// For tables with clickable rows: egui makes label text selectable by default, and
/// then clicking on a name selects text instead of the row.
pub fn rows_take_clicks(ui: &mut egui::Ui) {
    ui.style_mut().interaction.selectable_labels = false;
}

/// Right-aligned text inside a table cell.
pub fn right(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.label(text);
    });
}
