//! Process details pane (Processes tab): general info with signature and hash,
//! loaded modules, threads, handles and environment. Each part loads on a
//! background thread the first time it's shown.

use super::{Job, copy, dim};
use crate::app::Cx;
use crate::sampler::ProcInfo;
use crate::theme;
use crate::win::inspect::{self, Extra, Handle, Module, Thread};
use crate::win::process;
use crate::win::trust::{self, Signature};
use chrono::{Local, TimeZone};
use eframe::egui::{self, Align, Layout, RichText, Sense};
use egui_extras::{Column, TableBuilder};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sub {
    General,
    Modules,
    Threads,
    Handles,
    Environment,
}

struct General {
    extra: Extra,
    sha256: Option<Result<String, String>>,
    signature: Option<Signature>,
}

pub enum Outcome {
    Keep,
    Close,
    /// Select a different process (e.g. the parent).
    Select(u32),
}

pub struct Details {
    pub pid: u32,
    name: String,
    exe: Option<PathBuf>,
    sub: Sub,
    general: Option<General>,
    general_job: Job<General>,
    modules: Option<Result<Vec<Module>, String>>,
    modules_job: Job<Result<Vec<Module>, String>>,
    threads: Option<Result<Vec<Thread>, String>>,
    threads_job: Job<Result<Vec<Thread>, String>>,
    handles: Option<Result<Vec<Handle>, String>>,
    handles_job: Job<Result<Vec<Handle>, String>>,
    filter: String,
    named_only: bool,
}

impl Details {
    pub fn new(ctx: &egui::Context, p: &ProcInfo) -> Self {
        let mut d = Self {
            pid: p.pid,
            name: p.name.clone(),
            exe: p.exe.clone(),
            sub: Sub::General,
            general: None,
            general_job: Job::default(),
            modules: None,
            modules_job: Job::default(),
            threads: None,
            threads_job: Job::default(),
            handles: None,
            handles_job: Job::default(),
            filter: String::new(),
            named_only: true,
        };
        d.load_general(ctx);
        d
    }

    fn load_general(&mut self, ctx: &egui::Context) {
        let (pid, exe) = (self.pid, self.exe.clone());
        self.general_job.spawn(ctx, move || General {
            extra: inspect::extra(pid),
            sha256: exe.as_ref().map(|e| trust::sha256(e)),
            signature: exe.as_ref().map(|e| trust::check(e)),
        });
    }

    fn load_current(&mut self, ctx: &egui::Context, names: HashMap<u32, String>) {
        let pid = self.pid;
        match self.sub {
            Sub::General | Sub::Environment => self.load_general(ctx),
            Sub::Modules => self.modules_job.spawn(ctx, move || inspect::modules(pid)),
            Sub::Threads => self.threads_job.spawn(ctx, move || inspect::threads(pid)),
            Sub::Handles => self.handles_job.spawn(ctx, move || inspect::handles(pid, &names)),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) -> Outcome {
        ui.style_mut().interaction.selectable_labels = true; // paths, hashes… are worth copying
        let ctx = ui.ctx().clone();
        if let Some(g) = self.general_job.poll() {
            self.general = Some(g);
        }
        if let Some(m) = self.modules_job.poll() {
            self.modules = Some(m);
        }
        if let Some(t) = self.threads_job.poll() {
            self.threads = Some(t);
        }
        if let Some(h) = self.handles_job.poll() {
            self.handles = Some(h);
        }
        let names: HashMap<u32, String> = cx.snap.procs.iter().map(|p| (p.pid, p.name.clone())).collect();
        let live = cx.snap.proc(self.pid).cloned();
        let mut outcome = Outcome::Keep;

        // ---- header
        ui.horizontal(|ui| {
            let tex = self.exe.as_ref().and_then(|e| cx.icons.get(&ctx, cx.shared, e));
            super::icon(ui, tex.as_ref());
            ui.label(RichText::new(&self.name).size(15.0).strong());
            ui.label(dim(format!("PID {}", self.pid)));
            if live.is_none() {
                ui.colored_label(theme::DANGER, "· exited");
            }
            ui.add_space(12.0);
            let before = self.sub;
            for (s, label) in [
                (Sub::General, "General"),
                (Sub::Modules, "Modules"),
                (Sub::Threads, "Threads"),
                (Sub::Handles, "Handles"),
                (Sub::Environment, "Environment"),
            ] {
                ui.selectable_value(&mut self.sub, s, label);
            }
            if self.sub != before {
                self.filter.clear();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("✕").on_hover_text("Close details").clicked() {
                    outcome = Outcome::Close;
                }
                let busy = self.general_job.running()
                    || self.modules_job.running()
                    || self.threads_job.running()
                    || self.handles_job.running();
                if ui.add_enabled(!busy && live.is_some(), egui::Button::new("⟳ Refresh")).clicked() {
                    self.load_current(&ctx, names.clone());
                }
                if busy {
                    ui.spinner();
                }
                if matches!(self.sub, Sub::Modules | Sub::Handles | Sub::Environment) {
                    ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter…").desired_width(200.0));
                }
                if self.sub == Sub::Handles {
                    ui.checkbox(&mut self.named_only, "Named only");
                }
            });
        });
        ui.separator();

        // Lazy loads for the tab being shown.
        if live.is_some() {
            match self.sub {
                Sub::Modules if self.modules.is_none() && !self.modules_job.running() => {
                    let pid = self.pid;
                    self.modules_job.spawn(&ctx, move || inspect::modules(pid));
                }
                Sub::Threads if self.threads.is_none() && !self.threads_job.running() => {
                    let pid = self.pid;
                    self.threads_job.spawn(&ctx, move || inspect::threads(pid));
                }
                Sub::Handles if self.handles.is_none() && !self.handles_job.running() => {
                    let pid = self.pid;
                    let names = names.clone();
                    self.handles_job.spawn(&ctx, move || inspect::handles(pid, &names));
                }
                _ => {}
            }
        }

        match self.sub {
            Sub::General => {
                if let Some(sel) = self.general_ui(ui, cx, live.as_ref(), &names) {
                    outcome = Outcome::Select(sel);
                }
            }
            Sub::Modules => self.modules_ui(ui),
            Sub::Threads => self.threads_ui(ui),
            Sub::Handles => self.handles_ui(ui),
            Sub::Environment => self.env_ui(ui),
        }
        outcome
    }

    fn general_ui(
        &mut self,
        ui: &mut egui::Ui,
        cx: &mut Cx,
        live: Option<&ProcInfo>,
        names: &HashMap<u32, String>,
    ) -> Option<u32> {
        let mut select = None;
        let meta = self.exe.as_ref().and_then(|e| cx.shared.meta(e));
        egui::ScrollArea::vertical().id_salt("details-general").show(ui, |ui| {
            egui::Grid::new("details-grid").num_columns(2).spacing([18.0, 3.0]).striped(false).show(ui, |ui| {
                let key = |ui: &mut egui::Ui, k: &str| {
                    ui.label(dim(k));
                };
                if let Some(m) = &meta {
                    if let Some(d) = &m.description {
                        key(ui, "Description");
                        ui.label(d);
                        ui.end_row();
                    }
                    if let Some(c) = &m.company {
                        key(ui, "Company");
                        ui.label(c);
                        ui.end_row();
                    }
                }
                if let Some(exe) = &self.exe {
                    key(ui, "Path");
                    ui.horizontal(|ui| {
                        ui.label(exe.display().to_string());
                        if ui.small_button("Open location").clicked()
                            && let Err(e) = process::reveal_in_explorer(exe)
                        {
                            cx.toasts.err(e);
                        }
                    });
                    ui.end_row();
                }
                let g = self.general.as_ref();
                key(ui, "Signature");
                match g.and_then(|g| g.signature.as_ref()) {
                    None if self.exe.is_none() => {
                        ui.label(dim("— (no executable path)"));
                    }
                    None => {
                        ui.label(dim("Verifying…"));
                    }
                    Some(s) => {
                        let c = match s {
                            Signature::Valid { .. } => theme::OK,
                            Signature::Unsigned => theme::WARN,
                            Signature::Invalid(_) => theme::DANGER,
                        };
                        ui.colored_label(c, s.summary());
                    }
                }
                ui.end_row();
                if self.exe.is_some() {
                    key(ui, "SHA-256");
                    match g.and_then(|g| g.sha256.as_ref()) {
                        None => {
                            ui.label(dim("Hashing…"));
                        }
                        Some(Err(e)) => {
                            ui.colored_label(theme::DANGER, e);
                        }
                        Some(Ok(h)) => {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(h).monospace().size(12.0));
                                if ui.small_button("Copy").clicked() {
                                    copy(ui, h.clone());
                                }
                                if ui
                                    .small_button("Look up on VirusTotal")
                                    .on_hover_text("Opens virustotal.com in your browser with this file's hash. Only the hash is sent, never the file.")
                                    .clicked()
                                    && let Err(e) = process::open_url(&format!("https://www.virustotal.com/gui/file/{h}"))
                                {
                                    cx.toasts.err(e);
                                }
                            });
                        }
                    }
                    ui.end_row();
                }
                let cmd = g.map(|g| g.extra.cmd.clone()).filter(|c| !c.is_empty()).or_else(|| live.map(|p| p.cmd.clone()));
                if let Some(cmd) = cmd.filter(|c| !c.is_empty()) {
                    key(ui, "Command line");
                    ui.horizontal_wrapped(|ui| {
                        ui.set_max_width(900.0);
                        ui.add(egui::Label::new(RichText::new(&cmd).monospace().size(12.0)).wrap());
                        if ui.small_button("Copy").clicked() {
                            copy(ui, cmd.clone());
                        }
                    });
                    ui.end_row();
                }
                if let Some(cwd) = g.and_then(|g| g.extra.cwd.as_ref()) {
                    key(ui, "Working directory");
                    ui.label(cwd.display().to_string());
                    ui.end_row();
                }
                key(ui, "User");
                ui.label(match g {
                    None => "…".to_string(),
                    Some(g) => g.extra.user.clone().unwrap_or_else(|| "— (needs administrator)".into()),
                });
                ui.end_row();
                if let Some(p) = live {
                    if let Some(pp) = p.ppid {
                        key(ui, "Parent");
                        match names.get(&pp) {
                            Some(n) => {
                                if ui.link(format!("{n} ({pp})")).clicked() {
                                    select = Some(pp);
                                }
                            }
                            None => {
                                ui.label(dim(format!("{pp} (exited)")));
                            }
                        }
                        ui.end_row();
                    }
                    key(ui, "Started");
                    let started = Local
                        .timestamp_opt(p.start_time as i64, 0)
                        .single()
                        .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
                        .unwrap_or_default();
                    ui.label(format!("{started}  ({} ago)", theme::duration(p.run_time)));
                    ui.end_row();
                    key(ui, "Now");
                    ui.label(format!(
                        "CPU {} · Memory {} · Disk R {} W {}{}",
                        theme::pct(p.cpu),
                        theme::bytes(p.mem),
                        theme::rate(p.disk_r),
                        theme::rate(p.disk_w),
                        if p.gpu > 0.0 { format!(" · GPU {}", theme::pct(p.gpu)) } else { String::new() }
                    ));
                    ui.end_row();
                    key(ui, "Priority");
                    let eco = if p.eco { " · Efficiency mode" } else { "" };
                    ui.label(format!(
                        "{}{eco}",
                        process::priority(p.pid).map(|x| x.label()).unwrap_or("— (access denied)")
                    ));
                    ui.end_row();
                }
            });
        });
        select
    }

    fn modules_ui(&mut self, ui: &mut egui::Ui) {
        let Some(res) = &self.modules else {
            ui.label(dim("Loading modules…"));
            return;
        };
        let list = match res {
            Ok(l) => l,
            Err(e) => {
                ui.colored_label(theme::DANGER, super::explain_error(e));
                return;
            }
        };
        let q = self.filter.to_lowercase();
        let rows: Vec<&Module> = list
            .iter()
            .filter(|m| {
                q.is_empty()
                    || m.path.to_string_lossy().to_lowercase().contains(&q)
                    || m.description.as_deref().unwrap_or("").to_lowercase().contains(&q)
                    || m.company.as_deref().unwrap_or("").to_lowercase().contains(&q)
            })
            .collect();
        ui.label(dim(format!("{} modules · {} total size", rows.len(), theme::bytes(rows.iter().map(|m| m.size as u64).sum()))));
        TableBuilder::new(ui)
            .id_salt("modules")
            .striped(true)
            .resizable(true)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(200.0).clip(true))
            .column(Column::initial(220.0).clip(true))
            .column(Column::initial(170.0).clip(true))
            .column(Column::initial(130.0))
            .column(Column::initial(80.0))
            .column(Column::remainder().at_least(200.0).clip(true))
            .header(24.0, |mut h| {
                for t in ["Name", "Description", "Company", "Base", "Size", "Path"] {
                    h.col(|ui| {
                        ui.label(dim(t));
                    });
                }
            })
            .body(|body| {
                body.rows(22.0, rows.len(), |mut row| {
                    let m = rows[row.index()];
                    row.col(|ui| {
                        ui.label(m.path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default());
                    });
                    row.col(|ui| {
                        ui.label(dim(m.description.clone().unwrap_or_default()));
                    });
                    row.col(|ui| {
                        ui.label(dim(m.company.clone().unwrap_or_default()));
                    });
                    row.col(|ui| {
                        ui.monospace(format!("0x{:X}", m.base));
                    });
                    row.col(|ui| {
                        ui.label(theme::bytes(m.size as u64));
                    });
                    row.col(|ui| {
                        ui.label(dim(m.path.display().to_string()));
                    });
                });
            });
    }

    fn threads_ui(&mut self, ui: &mut egui::Ui) {
        let Some(res) = &self.threads else {
            ui.label(dim("Loading threads…"));
            return;
        };
        let list = match res {
            Ok(l) => l,
            Err(e) => {
                ui.colored_label(theme::DANGER, super::explain_error(e));
                return;
            }
        };
        ui.label(dim(format!("{} threads · sorted by CPU time", list.len())));
        TableBuilder::new(ui)
            .id_salt("threads")
            .striped(true)
            .resizable(true)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(80.0))
            .column(Column::initial(300.0).clip(true))
            .column(Column::initial(110.0))
            .column(Column::initial(100.0))
            .column(Column::remainder())
            .header(24.0, |mut h| {
                for t in ["TID", "Name", "CPU time", "Base priority", "Started"] {
                    h.col(|ui| {
                        ui.label(dim(t));
                    });
                }
            })
            .body(|body| {
                body.rows(22.0, list.len(), |mut row| {
                    let t = &list[row.index()];
                    row.col(|ui| {
                        ui.label(t.tid.to_string());
                    });
                    row.col(|ui| {
                        if t.name.is_empty() {
                            ui.label(dim("—"));
                        } else {
                            ui.label(&t.name);
                        }
                    });
                    row.col(|ui| {
                        ui.label(cpu_time(t.cpu_secs));
                    });
                    row.col(|ui| {
                        ui.label(t.base_priority.to_string());
                    });
                    row.col(|ui| {
                        let s = t
                            .created
                            .and_then(|c| Local.timestamp_opt(c, 0).single())
                            .map(|d| d.format("%H:%M:%S").to_string())
                            .unwrap_or_default();
                        ui.label(dim(s));
                    });
                });
            });
    }

    fn handles_ui(&mut self, ui: &mut egui::Ui) {
        let Some(res) = &self.handles else {
            ui.label(dim("Loading handles…"));
            return;
        };
        let list = match res {
            Ok(l) => l,
            Err(e) => {
                ui.colored_label(theme::DANGER, super::explain_error(e));
                return;
            }
        };
        let mut by_type: BTreeMap<&str, usize> = BTreeMap::new();
        for h in list {
            *by_type.entry(h.kind.as_str()).or_default() += 1;
        }
        let mut counts: Vec<(&str, usize)> = by_type.into_iter().collect();
        counts.sort_by(|a, b| b.1.cmp(&a.1));
        let summary = counts.iter().take(8).map(|(k, n)| format!("{k} {n}")).collect::<Vec<_>>().join(" · ");
        ui.label(dim(format!("{} handles — {summary}", list.len())));

        let q = self.filter.to_lowercase();
        let rows: Vec<&Handle> = list
            .iter()
            .filter(|h| !self.named_only || !h.name.is_empty())
            .filter(|h| q.is_empty() || h.name.to_lowercase().contains(&q) || h.kind.to_lowercase().contains(&q))
            .collect();
        TableBuilder::new(ui)
            .id_salt("handles")
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(130.0))
            .column(Column::initial(90.0))
            .column(Column::remainder().at_least(300.0).clip(true))
            .header(24.0, |mut h| {
                for t in ["Type", "Handle", "Name"] {
                    h.col(|ui| {
                        ui.label(dim(t));
                    });
                }
            })
            .body(|body| {
                body.rows(22.0, rows.len(), |mut row| {
                    let h = rows[row.index()];
                    row.col(|ui| {
                        ui.label(&h.kind);
                    });
                    row.col(|ui| {
                        ui.monospace(format!("0x{:X}", h.value));
                    });
                    row.col(|ui| {
                        ui.label(&h.name);
                    });
                    row.response().context_menu(|ui| {
                        if ui.button("Copy name").clicked() {
                            copy(ui, h.name.clone());
                            ui.close();
                        }
                    });
                });
            });
    }

    fn env_ui(&mut self, ui: &mut egui::Ui) {
        let Some(g) = &self.general else {
            ui.label(dim("Loading…"));
            return;
        };
        if g.extra.environ.is_empty() {
            ui.label(dim("No environment available (the process may need administrator rights to read)."));
            return;
        }
        let q = self.filter.to_lowercase();
        let rows: Vec<(&str, &str)> = g
            .extra
            .environ
            .iter()
            .map(|e| e.split_once('=').unwrap_or((e.as_str(), "")))
            .filter(|(k, v)| q.is_empty() || k.to_lowercase().contains(&q) || v.to_lowercase().contains(&q))
            .collect();
        TableBuilder::new(ui)
            .id_salt("environ")
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(240.0).clip(true))
            .column(Column::remainder().at_least(300.0).clip(true))
            .header(24.0, |mut h| {
                for t in ["Variable", "Value"] {
                    h.col(|ui| {
                        ui.label(dim(t));
                    });
                }
            })
            .body(|body| {
                body.rows(22.0, rows.len(), |mut row| {
                    let (k, v) = rows[row.index()];
                    row.col(|ui| {
                        ui.label(RichText::new(k).strong());
                    });
                    row.col(|ui| {
                        ui.label(v).on_hover_text(v);
                    });
                    row.response().context_menu(|ui| {
                        if ui.button("Copy value").clicked() {
                            copy(ui, v.to_string());
                            ui.close();
                        }
                    });
                });
            });
    }
}

fn cpu_time(secs: f64) -> String {
    let ms = (secs.fract() * 1000.0) as u64;
    let s = secs as u64;
    format!("{}:{:02}:{:02}.{:03}", s / 3600, (s % 3600) / 60, s % 60, ms)
}

#[cfg(debug_assertions)]
impl Details {
    pub fn selftest_sub(&mut self, step: u8) {
        self.sub = match step {
            2 => Sub::Modules,
            3 => Sub::Threads,
            4 => Sub::Handles,
            _ => Sub::General,
        };
    }
}
