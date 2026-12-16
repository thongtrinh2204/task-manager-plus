//! Performance tab: pick a resource on the left, big live charts on the right.

use super::dim;
use super::widgets::{Line, Scale, card, chart, nice_bytes};
use crate::app::{Cx, PerfItem};
use crate::theme;
use eframe::egui::{self, Color32, RichText, Sense, vec2};

pub struct View {
    selected: PerfItem,
}

impl Default for View {
    fn default() -> Self {
        Self { selected: PerfItem::Cpu }
    }
}

struct Entry<'a> {
    item: PerfItem,
    title: String,
    value: String,
    color: Color32,
    lines: Vec<Line<'a>>,
    scale: Scale,
}

impl View {
    pub fn select(&mut self, item: PerfItem) {
        self.selected = item;
    }
    pub fn selected(&self) -> &PerfItem {
        &self.selected
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let s = cx.snap;
        let live = cx.live;
        let mut entries: Vec<Entry> = vec![
            Entry {
                item: PerfItem::Cpu,
                title: "CPU".into(),
                value: format!("{} {:.2} GHz", theme::pct(s.cpu), s.cpu_mhz as f32 / 1000.0),
                color: theme::CPU,
                lines: vec![Line { data: &live.cpu, color: theme::CPU, fill: true }],
                scale: Scale::Percent,
            },
            Entry {
                item: PerfItem::Memory,
                title: "Memory".into(),
                value: format!("{}/{} ({})", theme::bytes(s.mem_used), theme::bytes(s.mem_total), theme::pct(s.mem_pct())),
                color: theme::MEM,
                lines: vec![Line { data: &live.mem, color: theme::MEM, fill: true }],
                scale: Scale::Percent,
            },
        ];
        for d in &s.disks {
            if let Some((r, w)) = live.disks.get(&d.mount) {
                entries.push(Entry {
                    item: PerfItem::Disk(d.mount.clone()),
                    title: format!("Disk {}", d.mount.trim_end_matches('\\')),
                    value: format!("{} · R {} W {}", d.kind, theme::rate(d.read_bps), theme::rate(d.write_bps)),
                    color: theme::DISK,
                    lines: vec![
                        Line { data: r, color: theme::DISK, fill: true },
                        Line { data: w, color: theme::secondary(theme::DISK), fill: false },
                    ],
                    scale: Scale::Auto,
                });
            }
        }
        for n in s.nets.iter().filter(|n| n.up || n.total_rx > 0) {
            if let Some((rx, tx)) = live.nets.get(&n.name) {
                entries.push(Entry {
                    item: PerfItem::Net(n.name.clone()),
                    title: n.name.clone(),
                    value: format!("↓ {} ↑ {}", theme::rate(n.rx_bps), theme::rate(n.tx_bps)),
                    color: theme::NET,
                    lines: vec![
                        Line { data: rx, color: theme::NET, fill: true },
                        Line { data: tx, color: theme::secondary(theme::NET), fill: false },
                    ],
                    scale: Scale::Auto,
                });
            }
        }
        for (i, g) in s.gpus.iter().enumerate() {
            if let Some((u, _)) = live.gpus.get(i) {
                entries.push(Entry {
                    item: PerfItem::Gpu(i),
                    title: format!("GPU {i}"),
                    value: format!("{} · {}", g.name, g.usage.map(theme::pct).unwrap_or_else(|| "—".into())),
                    color: theme::GPU,
                    lines: vec![Line { data: u, color: theme::GPU, fill: true }],
                    scale: Scale::Percent,
                });
            }
        }
        if !entries.iter().any(|e| e.item == self.selected) {
            self.selected = PerfItem::Cpu;
        }

        egui::Panel::left("perf-list")
            .resizable(false)
            .exact_size(260.0)
            .frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 12, top: 0, bottom: 0 }))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("perf-list-scroll").show(ui, |ui| {
                    for e in &entries {
                        let selected = e.item == self.selected;
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::click());
                        let p = ui.painter_at(rect);
                        let bg = if selected {
                            theme::alpha(e.color, 0.14)
                        } else if resp.hovered() {
                            theme::CARD_HOVER
                        } else {
                            theme::CARD
                        };
                        p.rect_filled(rect, 8, bg);
                        if selected {
                            p.rect_stroke(rect, 8, egui::Stroke::new(1.0, theme::alpha(e.color, 0.7)), egui::StrokeKind::Inside);
                        }
                        // mini chart on the left
                        let mini = egui::Rect::from_min_size(rect.min + vec2(8.0, 10.0), vec2(70.0, 42.0));
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(mini));
                        chart(&mut child, mini.size(), &e.lines, e.scale, true);
                        p.text(
                            rect.min + vec2(88.0, 12.0),
                            egui::Align2::LEFT_TOP,
                            &e.title,
                            egui::FontId::proportional(14.0),
                            theme::TEXT,
                        );
                        p.text(
                            rect.min + vec2(88.0, 34.0),
                            egui::Align2::LEFT_TOP,
                            &e.value,
                            egui::FontId::proportional(11.5),
                            theme::TEXT_DIM,
                        );
                        if resp.clicked() {
                            self.selected = e.item.clone();
                        }
                        ui.add_space(6.0);
                    }
                });
            });

        let entry = entries.iter().find(|e| e.item == self.selected).unwrap();
        egui::ScrollArea::vertical().id_salt("perf-detail").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&entry.title).size(22.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let sub = match &self.selected {
                        PerfItem::Cpu => cx.shared.hardware.get().map(|h| h.cpu_brand.clone()).unwrap_or_default(),
                        PerfItem::Gpu(i) => s.gpus.get(*i).map(|g| g.name.clone()).unwrap_or_default(),
                        PerfItem::Disk(m) => s.disks.iter().find(|d| &d.mount == m).map(|d| d.name.clone()).unwrap_or_default(),
                        _ => String::new(),
                    };
                    ui.label(RichText::new(sub).size(14.0).color(theme::TEXT_DIM));
                });
            });
            ui.add_space(4.0);
            let w = ui.available_width();
            let legend = |ui: &mut egui::Ui, items: &[(&str, Color32)], max: Option<String>| {
                ui.horizontal(|ui| {
                    for (name, c) in items {
                        let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                        ui.painter().rect_filled(r, 2, *c);
                        ui.label(dim(*name));
                        ui.add_space(8.0);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(m) = max {
                            ui.label(dim(m));
                        }
                        ui.label(dim("Last 2 minutes"));
                    });
                });
            };

            match &self.selected {
                PerfItem::Cpu => {
                    legend(ui, &[("Utilisation", theme::CPU)], Some("100%".into()));
                    chart(ui, vec2(w, 220.0), &entry.lines, Scale::Percent, true);
                    ui.add_space(10.0);
                    // per-core grid
                    let cores = &live.cores;
                    if !cores.is_empty() {
                        ui.label(dim(format!("Logical processors ({})", cores.len())));
                        let cols = ((cores.len() as f32).sqrt().ceil() as usize).clamp(4, 8);
                        // leave room for the scroll bar on the right
                        let cw = (w - 14.0 - (cols as f32 - 1.0) * 6.0) / cols as f32;
                        egui::Grid::new("cores").spacing([6.0, 6.0]).show(ui, |ui| {
                            for (i, c) in cores.iter().enumerate() {
                                ui.vertical(|ui| {
                                    chart(ui, vec2(cw, 54.0), &[Line { data: c, color: theme::CPU, fill: true }], Scale::Percent, true);
                                    ui.label(RichText::new(format!("CPU {i}  {}", theme::pct(c.last()))).size(10.5).color(theme::TEXT_DIM));
                                });
                                if (i + 1) % cols == 0 {
                                    ui.end_row();
                                }
                            }
                        });
                    }
                    ui.add_space(10.0);
                    let hw = cx.shared.hardware.get();
                    card(ui, |ui| {
                        egui::Grid::new("cpu-stats").num_columns(3).spacing([24.0, 6.0]).show(ui, |ui| {
                            stat_inline(ui, "Utilisation", theme::pct(s.cpu));
                            stat_inline(ui, "Speed", format!("{:.2} GHz", s.cpu_mhz as f32 / 1000.0));
                            stat_inline(ui, "Processes", s.procs.len().to_string());
                            ui.end_row();
                            stat_inline(ui, "Cores", hw.and_then(|h| h.physical_cores).map(|c| c.to_string()).unwrap_or("—".into()));
                            stat_inline(ui, "Logical processors", hw.map(|h| h.logical_cores.to_string()).unwrap_or_default());
                            stat_inline(ui, "Up time", theme::duration(s.uptime));
                            ui.end_row();
                        });
                    });
                }
                PerfItem::Memory => {
                    legend(ui, &[("In use", theme::MEM)], Some(theme::bytes(s.mem_total)));
                    chart(ui, vec2(w, 260.0), &entry.lines, Scale::Percent, true);
                    ui.add_space(10.0);
                    composition_bar(ui, w, s.mem_used, s.mem_total);
                    ui.add_space(10.0);
                    card(ui, |ui| {
                        egui::Grid::new("mem-stats").num_columns(3).spacing([24.0, 6.0]).show(ui, |ui| {
                            stat_inline(ui, "In use", theme::bytes(s.mem_used));
                            stat_inline(ui, "Available", theme::bytes(s.mem_avail));
                            stat_inline(ui, "Total", theme::bytes(s.mem_total));
                            ui.end_row();
                            stat_inline(ui, "Page file used", theme::bytes(s.swap_used));
                            stat_inline(ui, "Page file size", theme::bytes(s.swap_total));
                            let top = s.procs.iter().max_by_key(|p| p.mem);
                            stat_inline(ui, "Largest process", top.map(|p| format!("{} ({})", p.name, theme::bytes(p.mem))).unwrap_or_default());
                            ui.end_row();
                        });
                    });
                }
                PerfItem::Disk(m) => {
                    let d = s.disks.iter().find(|d| &d.mount == m);
                    let max = nice_bytes(entry.lines.iter().map(|l| l.data.max()).fold(0.0, f32::max) * 1.1);
                    legend(ui, &[("Read", theme::DISK), ("Write", theme::secondary(theme::DISK))], Some(theme::rate(max as f64)));
                    chart(ui, vec2(w, 260.0), &entry.lines, Scale::Auto, true);
                    ui.add_space(10.0);
                    if let Some(d) = d {
                        card(ui, |ui| {
                            egui::Grid::new("disk-stats").num_columns(3).spacing([24.0, 6.0]).show(ui, |ui| {
                                stat_inline(ui, "Read speed", theme::rate(d.read_bps));
                                stat_inline(ui, "Write speed", theme::rate(d.write_bps));
                                stat_inline(ui, "Type", format!("{}{}", d.kind, if d.removable { " (removable)" } else { "" }));
                                ui.end_row();
                                stat_inline(ui, "Capacity", theme::bytes(d.total));
                                stat_inline(ui, "Free", theme::bytes(d.avail));
                                stat_inline(ui, "File system", d.fs.clone());
                                ui.end_row();
                            });
                        });
                        ui.add_space(8.0);
                        top_procs(ui, cx, "Top disk activity", |p| p.disk_r + p.disk_w, |v| theme::rate(v));
                    }
                }
                PerfItem::Net(name) => {
                    let n = s.nets.iter().find(|n| &n.name == name);
                    let max = nice_bytes(entry.lines.iter().map(|l| l.data.max()).fold(0.0, f32::max) * 1.1);
                    legend(ui, &[("Receive", theme::NET), ("Send", theme::secondary(theme::NET))], Some(theme::rate(max as f64)));
                    chart(ui, vec2(w, 260.0), &entry.lines, Scale::Auto, true);
                    ui.add_space(10.0);
                    if let Some(n) = n {
                        card(ui, |ui| {
                            egui::Grid::new("net-stats").num_columns(3).spacing([24.0, 6.0]).show(ui, |ui| {
                                stat_inline(ui, "Receive", theme::rate(n.rx_bps));
                                stat_inline(ui, "Send", theme::rate(n.tx_bps));
                                stat_inline(ui, "Link speed", n.link_bps.map(|b| theme::bits(b as f64)).unwrap_or("—".into()));
                                ui.end_row();
                                stat_inline(ui, "Received (total)", theme::bytes(n.total_rx));
                                stat_inline(ui, "Sent (total)", theme::bytes(n.total_tx));
                                stat_inline(ui, "MAC address", n.mac.clone());
                                ui.end_row();
                            });
                            if !n.ips.is_empty() {
                                ui.add_space(6.0);
                                ui.label(dim("Addresses"));
                                for ip in &n.ips {
                                    ui.monospace(ip);
                                }
                            }
                        });
                    }
                }
                PerfItem::Gpu(i) => {
                    let g = s.gpus.get(*i);
                    legend(ui, &[("Utilisation (busiest engine)", theme::GPU)], Some("100%".into()));
                    chart(ui, vec2(w, 220.0), &entry.lines, Scale::Percent, true);
                    ui.add_space(10.0);
                    if let Some((_, mem)) = live.gpus.get(*i) {
                        legend(ui, &[("Dedicated memory", theme::secondary(theme::GPU))], None);
                        chart(ui, vec2(w, 110.0), &[Line { data: mem, color: theme::secondary(theme::GPU), fill: true }], Scale::Percent, true);
                        ui.add_space(10.0);
                    }
                    if let Some(g) = g {
                        card(ui, |ui| {
                            egui::Grid::new("gpu-stats").num_columns(3).spacing([24.0, 6.0]).show(ui, |ui| {
                                stat_inline(ui, "Utilisation", g.usage.map(theme::pct).unwrap_or("—".into()));
                                stat_inline(ui, "Memory used", g.used_mem.map(theme::bytes).unwrap_or("—".into()));
                                stat_inline(ui, "Memory total", g.total_mem.map(theme::bytes).unwrap_or("—".into()));
                                ui.end_row();
                            });
                        });
                        ui.add_space(8.0);
                        top_procs(ui, cx, "Top GPU users", |p| p.gpu as f64, |v| theme::pct(v as f32));
                    }
                }
            }
        });
    }
}

fn stat_inline(ui: &mut egui::Ui, label: &str, value: impl Into<String>) {
    super::widgets::stat_block(ui, label, value, 170.0);
}

fn composition_bar(ui: &mut egui::Ui, w: f32, used: u64, total: u64) {
    ui.label(dim("Memory composition"));
    let (rect, _) = ui.allocate_exact_size(vec2(w, 26.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 5, theme::alpha(theme::MEM, 0.12));
    let mut u = rect;
    u.set_width(rect.width() * used as f32 / total.max(1) as f32);
    p.rect_filled(u, 5, theme::alpha(theme::MEM, 0.7));
    p.rect_stroke(rect, 5, egui::Stroke::new(1.0, theme::alpha(theme::MEM, 0.6)), egui::StrokeKind::Inside);
    p.text(u.left_center() + vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, format!("In use {}", theme::bytes(used)), egui::FontId::proportional(12.0), theme::TEXT);
    p.text(
        rect.right_center() - vec2(8.0, 0.0),
        egui::Align2::RIGHT_CENTER,
        format!("Available {}", theme::bytes(total.saturating_sub(used))),
        egui::FontId::proportional(12.0),
        theme::TEXT_DIM,
    );
}

fn top_procs(
    ui: &mut egui::Ui,
    cx: &mut Cx,
    title: &str,
    key: impl Fn(&crate::sampler::ProcInfo) -> f64,
    fmt: impl Fn(f64) -> String,
) {
    let mut v: Vec<_> = cx.snap.procs.iter().filter(|p| key(p) > 0.0).collect();
    v.sort_by(|a, b| key(b).total_cmp(&key(a)));
    card(ui, |ui| {
        ui.label(dim(title));
        if v.is_empty() {
            ui.label(dim("Nothing active right now"));
        }
        egui::Grid::new(title).num_columns(3).spacing([24.0, 2.0]).striped(true).show(ui, |ui| {
            for p in v.iter().take(6) {
                ui.label(&p.name);
                ui.label(dim(p.pid.to_string()));
                ui.label(fmt(key(p)));
                ui.end_row();
            }
        });
    });
}
