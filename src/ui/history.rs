//! History tab: up to 7 days of recorded performance, downsampled to fit.

use super::widgets::{area, card, nice_bytes};
use super::{Job, dim};
use crate::app::Cx;
use crate::history::{self, Field, ProcEntry, ProcRecord, Record};
use std::collections::HashMap;
use crate::theme;
use chrono::{Local, TimeZone};
use eframe::egui::{self, Color32, Pos2, RichText, Sense, Shape, Stroke, pos2, vec2};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Range {
    H1,
    H6,
    H24,
    D3,
    D7,
}

impl Range {
    fn secs(self) -> i64 {
        match self {
            Range::H1 => 3600,
            Range::H6 => 6 * 3600,
            Range::H24 => 24 * 3600,
            Range::D3 => 3 * 86400,
            Range::D7 => 7 * 86400,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Range::H1 => "1 hour",
            Range::H6 => "6 hours",
            Range::H24 => "24 hours",
            Range::D3 => "3 days",
            Range::D7 => "7 days",
        }
    }
}

#[derive(Clone, Copy)]
enum Unit {
    Pct,
    Rate,
}

pub struct View {
    range: Range,
    recs: Vec<Record>,
    procs: Vec<ProcRecord>,
    job: Job<(Vec<Record>, Vec<ProcRecord>)>,
    loaded_at: Option<Instant>,
    loaded_range: Option<Range>,
    hover_t: Option<i64>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            range: Range::H1,
            recs: vec![],
            procs: vec![],
            job: Job::default(),
            loaded_at: None,
            loaded_range: None,
            hover_t: None,
        }
    }
}

impl View {
    /// Drop cached data when the tab is left; it reloads on the next visit.
    pub fn release(&mut self) {
        self.recs = Vec::new();
        self.procs = Vec::new();
        self.loaded_at = None;
        self.loaded_range = None;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, _cx: &mut Cx) {
        let ctx = ui.ctx().clone();
        if let Some((r, p)) = self.job.poll() {
            self.recs = r;
            self.procs = p;
        }
        let stale = self.loaded_at.is_none_or(|t| t.elapsed() > Duration::from_secs(history::RECORD_EVERY_SECS as u64));
        if !self.job.running() && (stale || self.loaded_range != Some(self.range)) {
            let since = history::now_unix() - self.range.secs();
            self.loaded_at = Some(Instant::now());
            self.loaded_range = Some(self.range);
            self.job.spawn(&ctx, move || (history::load(since), history::load_procs(since)));
        }
        ctx.request_repaint_after(Duration::from_secs(5));

        let t1 = history::now_unix();
        let t0 = t1 - self.range.secs();
        let recs: Vec<&Record> = self.recs.iter().filter(|r| r.ts >= t0).collect();
        let procs: Vec<&ProcRecord> = self.procs.iter().filter(|r| r.ts >= t0).collect();

        ui.horizontal(|ui| {
            ui.label(RichText::new("History").size(16.0).strong());
            ui.add_space(12.0);
            for r in [Range::H1, Range::H6, Range::H24, Range::D3, Range::D7] {
                ui.selectable_value(&mut self.range, r, r.label());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.job.running() {
                    ui.spinner();
                }
                ui.label(dim(format!("{} samples", recs.len())));
            });
        });
        ui.label(dim(format!(
            "Recorded every {} s while Task Manager+ is running · kept for 7 days · {}",
            history::RECORD_EVERY_SECS,
            history::path().display()
        )));
        ui.add_space(8.0);

        if recs.is_empty() {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label("No history recorded for this range yet.");
                ui.label(dim("Keep the app open and samples will appear here within a few seconds."));
            });
            return;
        }

        // Summary
        let avg = |f: Field| recs.iter().map(|r| r.get(f) as f64).sum::<f64>() / recs.len() as f64;
        let peak = |f: Field| recs.iter().map(|r| r.get(f)).fold(0.0f32, f32::max);
        let total = |f: Field| recs.iter().map(|r| r.get(f) as f64 * history::RECORD_EVERY_SECS as f64).sum::<f64>();
        let coverage = (recs.len() as f64 * history::RECORD_EVERY_SECS as f64 / self.range.secs() as f64).min(1.0);
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 28.0;
                let s = |ui: &mut egui::Ui, l: &str, v: String| super::widgets::stat_block(ui, l, v, 120.0);
                s(ui, "CPU avg / peak", format!("{} / {}", theme::pct(avg(Field::Cpu) as f32), theme::pct(peak(Field::Cpu))));
                s(ui, "Memory avg / peak", format!("{} / {}", theme::pct(avg(Field::MemPct) as f32), theme::pct(peak(Field::MemPct))));
                s(ui, "GPU avg / peak", format!("{} / {}", theme::pct(avg(Field::Gpu) as f32), theme::pct(peak(Field::Gpu))));
                s(ui, "Disk read / written", format!("{} / {}", theme::bytes_f(total(Field::DiskRead)), theme::bytes_f(total(Field::DiskWrite))));
                s(ui, "Downloaded / uploaded", format!("{} / {}", theme::bytes_f(total(Field::NetRx)), theme::bytes_f(total(Field::NetTx))));
                s(ui, "Coverage", format!("{:.0}% of range", coverage * 100.0));
            });
        });
        ui.add_space(8.0);

        let mut hover_next = None;
        egui::ScrollArea::vertical().id_salt("hist-scroll").show(ui, |ui| {
            let charts: [(&str, Unit, &[(Field, Color32, &str)], Option<ProcMetric>); 5] = [
                ("CPU", Unit::Pct, &[(Field::Cpu, theme::CPU, "CPU")], Some(ProcMetric::Cpu)),
                ("Memory", Unit::Pct, &[(Field::MemPct, theme::MEM, "In use")], Some(ProcMetric::Mem)),
                (
                    "Disk",
                    Unit::Rate,
                    &[(Field::DiskRead, theme::DISK, "Read"), (Field::DiskWrite, theme::secondary(theme::DISK), "Write")],
                    Some(ProcMetric::Disk),
                ),
                (
                    "Network",
                    Unit::Rate,
                    &[(Field::NetRx, theme::NET, "Receive"), (Field::NetTx, theme::secondary(theme::NET), "Send")],
                    None,
                ),
                ("GPU", Unit::Pct, &[(Field::Gpu, theme::GPU, "GPU")], Some(ProcMetric::Gpu)),
            ];
            for (title, unit, fields, metric) in charts {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(title).strong());
                    for (_, c, name) in fields {
                        let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                        ui.painter().rect_filled(r, 2, *c);
                        ui.label(dim(*name));
                    }
                });
                let top = metric.map(|m| (m, procs.as_slice()));
                if let Some(t) = hist_chart(ui, &recs, top, t0, t1, fields, unit, 130.0, self.hover_t, self.range) {
                    hover_next = Some(t);
                }
                ui.add_space(10.0);
            }
            top_table(ui, &procs, recs.len());
        });
        self.hover_t = hover_next;
    }
}

#[allow(clippy::too_many_arguments)]
fn hist_chart(
    ui: &mut egui::Ui,
    recs: &[&Record],
    top: Option<(ProcMetric, &[&ProcRecord])>,
    t0: i64,
    t1: i64,
    fields: &[(Field, Color32, &str)],
    unit: Unit,
    height: f32,
    hover_t: Option<i64>,
    range: Range,
) -> Option<i64> {
    let axis_w = 64.0;
    let w = ui.available_width();
    let (resp, painter) = ui.allocate_painter(vec2(w, height + 18.0), Sense::hover());
    let full = resp.rect;
    let rect = egui::Rect::from_min_max(pos2(full.left() + axis_w, full.top()), pos2(full.right(), full.top() + height));
    painter.rect_filled(rect, 6, theme::alpha(theme::bg(), 0.6));

    // bucketise
    let n = ((rect.width() / 3.0) as usize).clamp(10, 600);
    let span = (t1 - t0).max(1) as f64;
    let mut sums = vec![vec![0f64; n]; fields.len()];
    let mut counts = vec![0u32; n];
    for r in recs {
        let i = (((r.ts - t0) as f64 / span) * n as f64) as isize;
        if i < 0 || i >= n as isize {
            continue;
        }
        let i = i as usize;
        counts[i] += 1;
        for (fi, (f, _, _)) in fields.iter().enumerate() {
            sums[fi][i] += r.get(*f) as f64;
        }
    }
    let vals: Vec<Vec<Option<f32>>> = sums
        .iter()
        .map(|s| s.iter().zip(&counts).map(|(v, c)| (*c > 0).then(|| (*v / *c as f64) as f32)).collect())
        .collect();
    let max = match unit {
        Unit::Pct => 100.0,
        Unit::Rate => nice_bytes(vals.iter().flatten().flatten().copied().fold(0.0, f32::max) * 1.1),
    };

    // grid + axis labels
    let gs = Stroke::new(1.0, theme::alpha(theme::BORDER, 0.6));
    for i in 0..=4 {
        let y = rect.top() + rect.height() * i as f32 / 4.0;
        painter.hline(rect.x_range(), y, gs);
        let v = max * (1.0 - i as f32 / 4.0);
        let label = match unit {
            Unit::Pct => format!("{v:.0}%"),
            Unit::Rate => theme::rate(v as f64),
        };
        let align = match i {
            0 => egui::Align2::RIGHT_TOP,
            4 => egui::Align2::RIGHT_BOTTOM,
            _ => egui::Align2::RIGHT_CENTER,
        };
        painter.text(pos2(rect.left() - 6.0, y), align, label, egui::FontId::proportional(10.5), theme::TEXT_FAINT);
    }
    let fmt_t = |t: i64| -> String {
        let dt = Local.timestamp_opt(t, 0).single();
        match (dt, range) {
            (Some(d), Range::H1 | Range::H6 | Range::H24) => d.format("%H:%M").to_string(),
            (Some(d), _) => d.format("%a %H:%M").to_string(),
            _ => String::new(),
        }
    };
    for i in 0..=6 {
        let x = rect.left() + rect.width() * i as f32 / 6.0;
        if i > 0 && i < 6 {
            painter.vline(x, rect.y_range(), gs);
        }
        let t = t0 + ((t1 - t0) as f64 * i as f64 / 6.0) as i64;
        let align = match i {
            0 => egui::Align2::LEFT_TOP,
            6 => egui::Align2::RIGHT_TOP,
            _ => egui::Align2::CENTER_TOP,
        };
        painter.text(pos2(x, rect.bottom() + 3.0), align, fmt_t(t), egui::FontId::proportional(10.5), theme::TEXT_FAINT);
    }

    // series: contiguous runs only, gaps where the app wasn't running
    let bx = |i: usize| rect.left() + rect.width() * (i as f32 + 0.5) / n as f32;
    let by = |v: f32| rect.bottom() - (v / max).clamp(0.0, 1.0) * rect.height();
    for (fi, (_, color, _)) in fields.iter().enumerate() {
        let mut run: Vec<Pos2> = Vec::new();
        let flush = |run: &mut Vec<Pos2>| {
            if run.len() == 1 {
                painter.circle_filled(run[0], 1.5, *color);
            } else if run.len() > 1 {
                if fi == 0 {
                    area(&painter, run, rect.bottom(), *color);
                }
                painter.add(Shape::line(std::mem::take(run), Stroke::new(1.4, *color)));
            }
            run.clear();
        };
        for (i, v) in vals[fi].iter().enumerate() {
            match v {
                Some(v) => run.push(pos2(bx(i), by(*v))),
                None => flush(&mut run),
            }
        }
        flush(&mut run);
    }
    painter.rect_stroke(rect, 6, Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);

    // crosshair, shared between charts through hover_t
    let mut hovered = None;
    if let Some(p) = resp.hover_pos()
        && rect.contains(p)
    {
        hovered = Some(t0 + ((p.x - rect.left()) / rect.width() * span as f32) as i64);
    }
    if let Some(t) = hovered.or(hover_t) {
        let x = rect.left() + ((t - t0) as f64 / span) as f32 * rect.width();
        painter.vline(x, rect.y_range(), Stroke::new(1.0, theme::alpha(theme::TEXT, 0.4)));
        let i = (((t - t0) as f64 / span) * n as f64) as usize;
        if i < n {
            let mut lines = vec![fmt_t(t)];
            for (fi, (_, _, name)) in fields.iter().enumerate() {
                let v = vals[fi][i];
                if let Some(v) = v {
                    painter.circle_filled(pos2(bx(i), by(v)), 3.0, fields[fi].1);
                }
                lines.push(match (v, unit) {
                    (None, _) => format!("{name}: no data"),
                    (Some(v), Unit::Pct) => format!("{name}: {}", theme::pct(v)),
                    (Some(v), Unit::Rate) => format!("{name}: {}", theme::rate(v as f64)),
                });
            }
            // Who was responsible: top processes during this bucket.
            if let Some((metric, precs)) = top {
                let b0 = t0 + (span * i as f64 / n as f64) as i64;
                let b1 = t0 + (span * (i + 1) as f64 / n as f64) as i64;
                let in_bucket: Vec<&ProcRecord> =
                    precs.iter().copied().filter(|r| r.ts >= b0 && r.ts < b1.max(b0 + history::RECORD_EVERY_SECS)).collect();
                let leaders = leaders(&in_bucket, metric, 3);
                if !leaders.is_empty() {
                    lines.push(String::new());
                    for (name, v) in leaders {
                        lines.push(format!("{}  {}", short(&name), metric.fmt(v)));
                    }
                }
            }
            let text = lines.join("\n");
            let galley = painter.layout_no_wrap(text, egui::FontId::proportional(12.0), theme::TEXT);
            let size = galley.size() + vec2(14.0, 10.0);
            let mut pos = pos2(x + 10.0, rect.top() + 6.0);
            if pos.x + size.x > rect.right() {
                pos.x = x - 10.0 - size.x;
            }
            let bg = egui::Rect::from_min_size(pos, size);
            painter.rect_filled(bg, 6, theme::alpha(theme::card(), 0.95));
            painter.rect_stroke(bg, 6, Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
            painter.galley(pos + vec2(7.0, 5.0), galley, theme::TEXT);
        }
    }
    hovered
}

#[derive(Clone, Copy)]
enum ProcMetric {
    Cpu,
    Mem,
    Disk,
    Gpu,
}

impl ProcMetric {
    fn get(self, e: &ProcEntry) -> f32 {
        match self {
            ProcMetric::Cpu => e.cpu,
            ProcMetric::Mem => e.mem,
            ProcMetric::Disk => e.disk,
            ProcMetric::Gpu => e.gpu,
        }
    }
    fn fmt(self, v: f32) -> String {
        match self {
            ProcMetric::Cpu | ProcMetric::Gpu => theme::pct(v),
            ProcMetric::Mem => theme::bytes_f(v as f64),
            ProcMetric::Disk => theme::rate(v as f64),
        }
    }
}

fn short(name: &str) -> &str {
    name.strip_suffix(".exe").unwrap_or(name)
}

/// Average of a metric per process name across records (0 where absent).
fn leaders(recs: &[&ProcRecord], metric: ProcMetric, count: usize) -> Vec<(String, f32)> {
    if recs.is_empty() {
        return vec![];
    }
    let mut sum: HashMap<&str, f32> = HashMap::new();
    for r in recs {
        for e in &r.entries {
            *sum.entry(e.name.as_str()).or_default() += metric.get(e);
        }
    }
    let n = recs.len() as f32;
    let mut v: Vec<(String, f32)> = sum.into_iter().map(|(k, s)| (k.to_string(), s / n)).filter(|(_, v)| *v > 0.0).collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v.truncate(count);
    v
}

/// "Heaviest processes in this range" table under the charts.
fn top_table(ui: &mut egui::Ui, recs: &[&ProcRecord], _samples: usize) {
    #[derive(Default)]
    struct Agg {
        cpu_sum: f32,
        cpu_peak: f32,
        mem_sum: f32,
        mem_peak: f32,
        disk_bytes: f64,
        gpu_sum: f32,
    }
    if recs.is_empty() {
        return;
    }
    let n = recs.len() as f32;
    let mut by: HashMap<&str, Agg> = HashMap::new();
    for r in recs {
        for e in &r.entries {
            let a = by.entry(e.name.as_str()).or_default();
            a.cpu_sum += e.cpu;
            a.cpu_peak = a.cpu_peak.max(e.cpu);
            a.mem_sum += e.mem;
            a.mem_peak = a.mem_peak.max(e.mem);
            a.disk_bytes += e.disk as f64 * history::RECORD_EVERY_SECS as f64;
            a.gpu_sum += e.gpu;
        }
    }
    let mut rows: Vec<(&str, Agg)> = by.into_iter().collect();
    rows.sort_by(|a, b| b.1.cpu_sum.total_cmp(&a.1.cpu_sum));
    rows.truncate(15);
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new("Heaviest processes in this range").strong());
        ui.label(dim("Averages across the range; a process counts as 0 while it isn't among the top consumers."));
        ui.add_space(4.0);
        egui::Grid::new("hist-top").num_columns(7).striped(true).spacing([22.0, 4.0]).show(ui, |ui| {
            for h in ["Process", "Avg CPU", "Peak CPU", "Avg memory", "Peak memory", "Disk I/O", "Avg GPU"] {
                ui.label(dim(h));
            }
            ui.end_row();
            for (name, a) in rows {
                ui.label(short(name));
                ui.label(theme::pct(a.cpu_sum / n));
                ui.label(theme::pct(a.cpu_peak));
                ui.label(theme::bytes_f((a.mem_sum / n) as f64));
                ui.label(theme::bytes_f(a.mem_peak as f64));
                ui.label(theme::bytes_f(a.disk_bytes));
                ui.label(if a.gpu_sum > 0.0 { theme::pct(a.gpu_sum / n) } else { String::new() });
                ui.end_row();
            }
        });
    });
}
