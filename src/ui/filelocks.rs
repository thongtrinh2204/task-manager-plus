//! File locks tab: find which processes are holding a file or folder open.

use super::{Job, dim, icon};
use crate::app::{Cx, Nav};
use crate::theme;
use crate::win::filelock::{self, Scan};
use crate::win::process;
use eframe::egui::{self, Align, Layout, RichText, Sense, vec2};
use egui_extras::{Column, TableBuilder};
use std::path::PathBuf;

#[derive(Default)]
pub struct View {
    path: String,
    scanned: Option<PathBuf>,
    job: Job<Result<Scan, String>>,
    result: Option<Result<Scan, String>>,
}

impl View {
    /// Drop cached data when the tab is left; it reloads on the next visit.
    pub fn release(&mut self) {
        if !self.job.running() {
            self.result = None;
        }
    }

    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub fn start_scan(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.path = path.display().to_string();
        self.scan(ctx);
    }

    fn scan(&mut self, ctx: &egui::Context) {
        let p = PathBuf::from(self.path.trim().trim_matches('"'));
        if p.as_os_str().is_empty() || self.job.running() {
            return;
        }
        self.scanned = Some(p.clone());
        self.job.spawn(ctx, move || filelock::scan(&p));
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let ctx = ui.ctx().clone();
        if let Some(r) = self.job.poll() {
            self.result = Some(r);
        }

        // Drag & drop anywhere on the window while this tab is open.
        let dropped: Option<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).find(|p| !p.as_os_str().is_empty()));
        if let Some(p) = dropped {
            self.path = p.display().to_string();
            self.scan(&ctx);
        }
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());

        ui.label(RichText::new("Who is locking this file?").size(16.0).strong());
        ui.label(dim(
            "Finds processes holding a file open (the reason for “The action can’t be completed because the file is open in…”). \
             Folders are scanned recursively, up to 5,000 files.",
        ));
        ui.add_space(8.0);

        // Drop zone
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 84.0), Sense::hover());
        let accent = if hovering { theme::CPU } else { theme::BORDER };
        ui.painter().rect_filled(rect, 10, if hovering { theme::alpha(theme::CPU, 0.08) } else { theme::card() });
        ui.painter().rect_stroke(rect, 10, egui::Stroke::new(1.5, accent), egui::StrokeKind::Inside);
        ui.painter().text(
            rect.center() - vec2(0.0, 10.0),
            egui::Align2::CENTER_CENTER,
            if hovering { "Release to scan" } else { "Drop a file or folder here" },
            egui::FontId::proportional(16.0),
            if hovering { theme::CPU } else { theme::TEXT },
        );
        ui.painter().text(
            rect.center() + vec2(0.0, 14.0),
            egui::Align2::CENTER_CENTER,
            "or paste a path below",
            egui::FontId::proportional(12.0),
            theme::TEXT_DIM,
        );
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.path)
                    .hint_text(r"C:\path\to\file-or-folder")
                    .desired_width(ui.available_width() - 110.0),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add_enabled(!self.job.running(), egui::Button::new("Scan")).clicked() || enter {
                self.scan(&ctx);
            }
            if self.job.running() {
                ui.spinner();
            }
        });
        ui.add_space(10.0);

        let mut kill = None;
        let mut goto = None;
        match &self.result {
            None => {}
            Some(Err(e)) => {
                ui.colored_label(theme::DANGER, e);
            }
            Some(Ok(scan)) => {
                let target = self.scanned.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                if scan.lockers.is_empty() {
                    ui.horizontal(|ui| {
                        ui.colored_label(theme::OK, "✔");
                        ui.label(format!("Nothing is locking {target}"));
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.colored_label(theme::WARN, "●");
                        ui.label(format!("{} process(es) are using {target}", scan.lockers.len()));
                    });
                }
                ui.label(dim(format!(
                    "{} file(s) checked{}",
                    scan.files_checked,
                    if scan.truncated { " (limit reached, folder partially scanned)" } else { "" }
                )));
                ui.add_space(6.0);
                if !scan.lockers.is_empty() {
                    TableBuilder::new(ui)
                        .id_salt("lockers")
                        .striped(true)
                        .resizable(true)
                        .cell_layout(Layout::left_to_right(Align::Center))
                        .column(Column::initial(260.0).clip(true))
                        .column(Column::initial(70.0))
                        .column(Column::initial(170.0))
                        .column(Column::initial(150.0).clip(true))
                        .column(Column::remainder().at_least(200.0))
                        .header(28.0, |mut h| {
                            for t in ["Process", "PID", "Type", "Service", ""] {
                                h.col(|ui| {
                                    ui.label(dim(t));
                                });
                            }
                        })
                        .body(|body| {
                            body.rows(30.0, scan.lockers.len(), |mut row| {
                                let l = &scan.lockers[row.index()];
                                let p = cx.snap.proc(l.pid);
                                let tex = p.and_then(|p| p.exe.as_ref()).and_then(|e| cx.icons.get(&ctx, cx.shared, e));
                                row.col(|ui| {
                                    icon(ui, tex.as_ref());
                                    let name = if l.app_name.is_empty() { p.map(|p| p.name.clone()).unwrap_or_default() } else { l.app_name.clone() };
                                    let r = ui.label(name);
                                    if let Some(e) = p.and_then(|p| p.exe.as_ref()) {
                                        r.on_hover_text(e.display().to_string());
                                    }
                                });
                                row.col(|ui| {
                                    ui.label(dim(l.pid.to_string()));
                                });
                                row.col(|ui| {
                                    let r = ui.label(l.kind);
                                    if l.restartable {
                                        r.on_hover_text("This app supports being restarted by Windows Restart Manager");
                                    }
                                });
                                row.col(|ui| {
                                    ui.label(dim(l.service.clone()));
                                });
                                row.col(|ui| {
                                    if ui.button(RichText::new("End process").color(theme::DANGER)).clicked() {
                                        kill = Some((l.pid, l.app_name.clone()));
                                    }
                                    if ui.button("Show in Processes").clicked() {
                                        goto = Some(l.pid);
                                    }
                                });
                            });
                        });
                }
            }
        }

        if let Some(pid) = goto {
            *cx.nav = Some(Nav::Process(pid));
        }
        if let Some((pid, name)) = kill {
            cx.toasts.result(process::kill(pid), format!("Ended {name}"), &format!("End {name}"));
            std::thread::sleep(std::time::Duration::from_millis(150));
            self.scan(&ctx);
        }
    }
}
