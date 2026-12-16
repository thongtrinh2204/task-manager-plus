//! "System info" side panel: what this machine is made of.

use super::widgets::{bar, section_title};
use crate::app::{Cx, Nav, PerfItem};
use crate::theme;
use eframe::egui::{self, RichText, Sense};

fn block(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    color: egui::Color32,
    title: &str,
    add: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let r = egui::Frame::new()
        .fill(theme::CARD)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .corner_radius(8)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(4.0, 14.0), Sense::hover());
                ui.painter().rect_filled(r, 2, color);
                ui.label(RichText::new(title).size(12.0).color(theme::TEXT_DIM).strong());
            });
            add(ui);
        })
        .response;
    ui.add_space(6.0);
    ui.interact(r.rect, ui.scope_id().with((title, id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn line(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).size(13.5));
}

fn sub(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).size(11.5).color(theme::TEXT_DIM));
}

pub fn ui(ui: &mut egui::Ui, cx: &mut Cx) {
    let s = cx.snap;
    let Some(hw) = cx.shared.hardware.get() else {
        ui.spinner();
        return;
    };
    egui::ScrollArea::vertical().id_salt("hw-scroll").show(ui, |ui| {
        section_title(ui, "THIS PC");
        ui.add_space(2.0);

        block(ui, 0, theme::TEXT_DIM, "Computer", |ui| {
            line(ui, &hw.host);
            sub(ui, &hw.os);
            if let Some(p) = &hw.product {
                sub(ui, p);
            }
            if let Some(b) = &hw.board {
                let vendor = hw.board_vendor.clone().unwrap_or_default();
                sub(ui, format!("Board: {vendor} {b}").trim().to_string());
            }
            sub(ui, format!("Uptime {}", theme::duration(s.uptime)));
        });

        if block(ui, 0, theme::CPU, "Processor", |ui| {
            line(ui, &hw.cpu_brand);
            let cores = hw.physical_cores.map(|c| format!("{c} cores · ")).unwrap_or_default();
            sub(ui, format!("{cores}{} threads · {:.2} GHz now", hw.logical_cores, s.cpu_mhz as f32 / 1000.0));
            bar(ui, ui.available_width(), s.cpu / 100.0, theme::CPU);
        })
        .clicked()
        {
            *cx.nav = Some(Nav::Perf(PerfItem::Cpu));
        }

        if block(ui, 0, theme::MEM, "Memory", |ui| {
            line(ui, format!("{} installed (usable)", theme::bytes(s.mem_total)));
            sub(ui, format!("{} in use · {} available", theme::bytes(s.mem_used), theme::bytes(s.mem_avail)));
            if s.swap_total > 0 {
                sub(ui, format!("Page file {} / {}", theme::bytes(s.swap_used), theme::bytes(s.swap_total)));
            }
            bar(ui, ui.available_width(), s.mem_pct() / 100.0, theme::MEM);
        })
        .clicked()
        {
            *cx.nav = Some(Nav::Perf(PerfItem::Memory));
        }

        for (i, g) in s.gpus.iter().enumerate() {
            if block(ui, i, theme::GPU, "Graphics", |ui| {
                line(ui, &g.name);
                let mut parts = Vec::new();
                if let Some(t) = g.total_mem {
                    parts.push(format!("{} VRAM", theme::bytes(t)));
                }
                if let Some(u) = g.usage {
                    parts.push(format!("{} busy", theme::pct(u)));
                }
                sub(ui, parts.join(" · "));
                bar(ui, ui.available_width(), g.usage.unwrap_or(0.0) / 100.0, theme::GPU);
            })
            .clicked()
            {
                *cx.nav = Some(Nav::Perf(PerfItem::Gpu(i)));
            }
        }

        for d in &s.disks {
            if block(ui, &d.mount, theme::DISK, "Storage", |ui| {
                let name = if d.name.is_empty() { "Local disk".to_string() } else { d.name.clone() };
                line(ui, format!("{name} ({})", d.mount.trim_end_matches('\\')));
                sub(ui, format!(
                    "{} · {} · {} free of {}",
                    d.kind,
                    d.fs,
                    theme::bytes(d.avail),
                    theme::bytes(d.total)
                ));
                let used = 1.0 - d.avail as f32 / d.total.max(1) as f32;
                bar(ui, ui.available_width(), used, if used > 0.9 { theme::DANGER } else { theme::DISK });
            })
            .clicked()
            {
                *cx.nav = Some(Nav::Perf(PerfItem::Disk(d.mount.clone())));
            }
        }

        for n in s.nets.iter().filter(|n| n.up && (!n.ips.is_empty() || n.total_rx > 0)) {
            if block(ui, &n.name, theme::NET, "Network", |ui| {
                line(ui, &n.name);
                let speed = n.link_bps.map(|b| theme::bits(b as f64)).unwrap_or_default();
                let ipv4 = n.ips.iter().find(|ip| !ip.contains(':')).cloned().unwrap_or_default();
                sub(ui, [speed, ipv4].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · "));
                sub(ui, format!("↓ {}  ↑ {}", theme::rate(n.rx_bps), theme::rate(n.tx_bps)));
            })
            .clicked()
            {
                *cx.nav = Some(Nav::Perf(PerfItem::Net(n.name.clone())));
            }
        }
    });
}
