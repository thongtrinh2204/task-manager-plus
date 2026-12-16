//! Processes tab: grouped by app or as a parent/child tree, heat-mapped,
//! sortable, with process actions and a details pane.

use super::details::{Details, Outcome};
use super::{Job, copy, heat_bg, icon, right};
use crate::app::{Cx, Nav};
use crate::sampler::ProcInfo;
use crate::theme;
use crate::win::process::{self, Priority};
use crate::win::trust::Signature;
use eframe::egui::{self, Align, Key, Layout, RichText, Sense};
use egui_extras::{Column, TableBuilder};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Col {
    Name,
    Pid,
    Cpu,
    Mem,
    Read,
    Write,
    Gpu,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Section {
    Apps,
    Background,
    Windows,
}

impl Section {
    fn label(self) -> &'static str {
        match self {
            Section::Apps => "Apps",
            Section::Background => "Background processes",
            Section::Windows => "Windows processes",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Sel {
    Pid(u32),
    Group(String),
}

struct Group<'a> {
    key: String,
    label: String,
    exe: Option<&'a PathBuf>,
    procs: Vec<&'a ProcInfo>,
    cpu: f32,
    mem: u64,
    read: f64,
    write: f64,
    gpu: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Grouped,
    Tree,
}

enum Row {
    Section(Section, usize),
    Group(usize),
    /// (group index, process index within group)
    Child(usize, usize),
    /// Tree mode: process, depth, has children.
    Tree(u32, u16, bool),
}

enum Action {
    Select(Sel),
    Toggle(String),
    Kill(Vec<u32>, String),
    KillTree(u32, String),
    Priority(u32, Priority),
    Reveal(PathBuf),
    Copy(String),
    Network(u32),
    Suspend(u32, String),
    Resume(u32, String),
    Efficiency(u32, bool, String),
    Dump(u32, String),
    Details(u32),
    ToggleTree(u32),
}

struct Confirm {
    title: String,
    body: String,
    pids: Vec<u32>,
}

pub struct View {
    sort: Col,
    desc: bool,
    expanded: HashSet<String>,
    collapsed_sections: HashSet<Section>,
    selected: Option<Sel>,
    confirm: Option<Confirm>,
    show_hw: bool,
    scroll_to: Option<u32>,
    mode: Mode,
    collapsed_tree: HashSet<u32>,
    /// Processes we suspended (Windows has no cheap "is suspended" query).
    suspended: HashSet<u32>,
    dump: Job<Result<PathBuf, String>>,
    dumping: Option<String>,
    details: Option<Details>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            sort: Col::Name,
            desc: false,
            expanded: HashSet::new(),
            collapsed_sections: HashSet::new(),
            selected: None,
            confirm: None,
            show_hw: true,
            scroll_to: None,
            mode: Mode::Grouped,
            collapsed_tree: HashSet::new(),
            suspended: HashSet::new(),
            dump: Job::default(),
            dumping: None,
            details: None,
        }
    }
}

/// Processes whose termination will crash or log off Windows.
const CRITICAL: [&str; 9] = [
    "system",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "svchost.exe",
    "dwm.exe",
];

fn is_windows_path(p: &std::path::Path) -> bool {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into()).to_lowercase();
    p.to_string_lossy().to_lowercase().starts_with(&windir)
}

fn section_of(p: &ProcInfo) -> Section {
    if p.has_window {
        return Section::Apps;
    }
    match &p.exe {
        None => Section::Windows,
        Some(e) if is_windows_path(e) => Section::Windows,
        _ => Section::Background,
    }
}

impl View {
    /// Drop cached data when the tab is left; it reloads on the next visit.
    pub fn release(&mut self) {
        self.details = None;
    }

    pub fn reveal(&mut self, pid: u32) {
        self.selected = Some(Sel::Pid(pid));
        self.scroll_to = Some(pid);
    }

    fn cmp_proc(&self, a: &ProcInfo, b: &ProcInfo, la: &str, lb: &str) -> Ordering {
        let o = match self.sort {
            Col::Name => la.to_lowercase().cmp(&lb.to_lowercase()),
            Col::Pid => a.pid.cmp(&b.pid),
            Col::Cpu => a.cpu.total_cmp(&b.cpu),
            Col::Mem => a.mem.cmp(&b.mem),
            Col::Read => a.disk_r.total_cmp(&b.disk_r),
            Col::Write => a.disk_w.total_cmp(&b.disk_w),
            Col::Gpu => a.gpu.total_cmp(&b.gpu),
        };
        if self.desc { o.reverse() } else { o }
    }

    fn cmp_group(&self, a: &Group, b: &Group) -> Ordering {
        let o = match self.sort {
            Col::Name => a.label.to_lowercase().cmp(&b.label.to_lowercase()),
            Col::Pid => a.procs[0].pid.cmp(&b.procs[0].pid),
            Col::Cpu => a.cpu.total_cmp(&b.cpu),
            Col::Mem => a.mem.cmp(&b.mem),
            Col::Read => a.read.total_cmp(&b.read),
            Col::Write => a.write.total_cmp(&b.write),
            Col::Gpu => a.gpu.total_cmp(&b.gpu),
        };
        if self.desc { o.reverse() } else { o }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        if self.show_hw {
            egui::Panel::right("hw-panel")
                .resizable(true)
                .default_size(300.0)
                .min_size(240.0)
                .frame(egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 0, top: 0, bottom: 0 }))
                .show(ui, |ui| super::hardware::ui(ui, cx));
        }

        let snap = cx.snap.clone();
        let query = cx.search.trim().to_lowercase();
        let egui_ctx = ui.ctx().clone();
        self.suspended.retain(|pid| snap.proc(*pid).is_some());
        if let Some(r) = self.dump.poll() {
            let name = self.dumping.take().unwrap_or_default();
            match r {
                Ok(path) => {
                    cx.toasts.ok(format!("Dump of {name} saved ({})", path.display()));
                    let _ = process::reveal_in_explorer(&path);
                }
                Err(e) => cx.toasts.err(super::explain_error(&format!("Dump of {name} failed: {e}"))),
            }
        }

        if let Some(d) = &mut self.details {
            let mut outcome = Outcome::Keep;
            egui::Panel::bottom("proc-details")
                .resizable(true)
                .default_size(300.0)
                .min_size(160.0)
                .frame(egui::Frame::new().inner_margin(egui::Margin { left: 10, right: 10, top: 16, bottom: 10 }))
                .show(ui, |ui| {
                    // Glass surface behind the pane, inset a little from the panel edge.
                    let slot = ui.painter().add(egui::Shape::Noop);
                    outcome = d.ui(ui, cx);
                    let r = ui.max_rect().expand2(egui::vec2(10.0, 10.0)).with_min_y(ui.max_rect().top() - 10.0);
                    ui.painter().set(slot, egui::Shape::Vec(theme::surface(r, 12.0, false, None)));
                });
            match outcome {
                Outcome::Keep => {}
                Outcome::Close => self.details = None,
                Outcome::Select(pid) => {
                    if let Some(p) = snap.proc(pid) {
                        self.details = Some(Details::new(&egui_ctx, p));
                        self.reveal(pid);
                    }
                }
            }
        }

        // ---- build groups per section
        let mut by_key: HashMap<(Section, String), Vec<&ProcInfo>> = HashMap::new();
        for p in &snap.procs {
            if p.pid == 0 {
                continue; // System Idle Process
            }
            by_key.entry((section_of(p), p.name.to_lowercase())).or_default().push(p);
        }
        // A whole app group goes to "Apps" if any member has a window.
        let mut merged: HashMap<(Section, String), Vec<&ProcInfo>> = HashMap::new();
        let app_names: HashSet<String> =
            by_key.keys().filter(|(s, _)| *s == Section::Apps).map(|(_, n)| n.clone()).collect();
        for ((sec, name), v) in by_key {
            let sec = if app_names.contains(&name) { Section::Apps } else { sec };
            merged.entry((sec, name)).or_default().extend(v);
        }

        let mut sections: HashMap<Section, Vec<Group>> = HashMap::new();
        for ((sec, key), mut procs) in merged {
            let exe = procs.iter().find_map(|p| p.exe.as_ref());
            let desc = exe.and_then(|e| cx.shared.meta(e)).and_then(|m| m.description.clone());
            let name = procs[0].name.clone();
            let label = match desc {
                Some(d) if !d.is_empty() => d,
                _ => name.trim_end_matches(".exe").to_string(),
            };
            if !query.is_empty() {
                let hit_group = label.to_lowercase().contains(&query) || key.contains(&query);
                if !hit_group {
                    procs.retain(|p| {
                        p.pid.to_string() == query
                            || p.exe.as_ref().is_some_and(|e| e.to_string_lossy().to_lowercase().contains(&query))
                            || p.cmd.to_lowercase().contains(&query)
                    });
                    if procs.is_empty() {
                        continue;
                    }
                }
            }
            procs.sort_by(|a, b| self.cmp_proc(a, b, &a.name, &b.name));
            let g = Group {
                key: format!("{sec:?}/{key}"),
                label,
                exe,
                cpu: procs.iter().map(|p| p.cpu).sum(),
                mem: procs.iter().map(|p| p.mem).sum(),
                read: procs.iter().map(|p| p.disk_r).sum(),
                write: procs.iter().map(|p| p.disk_w).sum(),
                gpu: procs.iter().map(|p| p.gpu).sum::<f32>().min(100.0),
                procs,
            };
            sections.entry(sec).or_default().push(g);
        }

        let mut groups: Vec<Group> = Vec::new();
        let mut rows: Vec<Row> = Vec::new();
        let tree = self.mode == Mode::Tree;
        for sec in [Section::Apps, Section::Background, Section::Windows] {
            let Some(mut gs) = sections.remove(&sec) else { continue };
            gs.sort_by(|a, b| self.cmp_group(a, b));
            let count: usize = gs.iter().map(|g| g.procs.len()).sum();
            rows.push(Row::Section(sec, count));
            if self.collapsed_sections.contains(&sec) {
                continue;
            }
            for g in gs {
                let gi = groups.len();
                rows.push(Row::Group(gi));
                let force_open = !query.is_empty()
                    || self.scroll_to.is_some_and(|pid| g.procs.len() > 1 && g.procs.iter().any(|p| p.pid == pid));
                if g.procs.len() > 1 && (force_open || self.expanded.contains(&g.key)) {
                    if force_open && query.is_empty() {
                        self.expanded.insert(g.key.clone());
                    }
                    for ci in 0..g.procs.len() {
                        rows.push(Row::Child(gi, ci));
                    }
                }
                groups.push(g);
            }
        }

        if self.mode == Mode::Tree {
            rows = self.tree_rows(&snap.procs, &query, cx);
        }

        // ---- toolbar
        let mut actions: Vec<Action> = Vec::new();
        let selected_pids: Vec<u32> = match &self.selected {
            Some(Sel::Pid(pid)) => vec![*pid],
            Some(Sel::Group(k)) => groups.iter().find(|g| &g.key == k).map(|g| g.procs.iter().map(|p| p.pid).collect()).unwrap_or_default(),
            None => vec![],
        };
        let selected_name = match &self.selected {
            Some(Sel::Pid(pid)) => snap.proc(*pid).map(|p| p.name.clone()).unwrap_or_default(),
            Some(Sel::Group(k)) => groups.iter().find(|g| &g.key == k).map(|g| g.label.clone()).unwrap_or_default(),
            None => String::new(),
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new("Processes").size(16.0).strong());
            let shown = if tree {
                rows.len()
            } else {
                groups.iter().map(|g| g.procs.len()).sum::<usize>()
            };
            ui.label(super::dim(format!("{shown} shown")));
            ui.add_space(10.0);
            ui.selectable_value(&mut self.mode, Mode::Grouped, "Grouped").on_hover_text("Grouped by app, like Task Manager");
            ui.selectable_value(&mut self.mode, Mode::Tree, "Tree").on_hover_text("Parent / child process tree");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.selectable_label(self.show_hw, "System info").clicked() {
                    self.show_hw = !self.show_hw;
                }
                let single = match &self.selected {
                    Some(Sel::Pid(pid)) => Some(*pid),
                    _ => None,
                };
                let open = self.details.as_ref().map(|d| d.pid);
                if ui
                    .add_enabled(single.is_some(), egui::Button::selectable(open.is_some() && open == single, "Details"))
                    .on_hover_text("Modules, threads, handles, signature… (double-click a process)")
                    .clicked()
                    && let Some(pid) = single
                {
                    if open == Some(pid) {
                        actions.push(Action::Details(0));
                    } else {
                        actions.push(Action::Details(pid));
                    }
                }
                if let Some(n) = &self.dumping {
                    ui.spinner();
                    ui.label(super::dim(format!("Writing dump of {n}…")));
                }
                let can_end = !selected_pids.is_empty();
                if ui
                    .add_enabled(can_end, egui::Button::new(RichText::new("End task").color(if can_end { theme::DANGER } else { theme::TEXT_FAINT })))
                    .on_hover_text("End the selected process or app (Del)")
                    .clicked()
                {
                    actions.push(Action::Kill(selected_pids.clone(), selected_name.clone()));
                }
                if !selected_name.is_empty() {
                    ui.label(super::dim(selected_name.clone()));
                }
            });
        });
        ui.add_space(4.0);

        if !selected_pids.is_empty()
            && self.confirm.is_none()
            && ui.input(|i| i.key_pressed(Key::Delete))
            && !ui.ctx().egui_wants_keyboard_input()
        {
            actions.push(Action::Kill(selected_pids.clone(), selected_name.clone()));
        }

        // ---- table
        let totals = [
            String::new(),
            String::new(),
            theme::pct(snap.cpu),
            theme::pct(snap.mem_pct()),
            theme::rate(snap.disk_r),
            theme::rate(snap.disk_w),
            snap.gpu.map(theme::pct).unwrap_or_default(),
        ];
        let scroll_row = self.scroll_to.and_then(|pid| {
            rows.iter().position(|r| match r {
                Row::Group(gi) => groups[*gi].procs.len() == 1 && groups[*gi].procs[0].pid == pid,
                Row::Child(gi, ci) => groups[*gi].procs[*ci].pid == pid,
                Row::Tree(p, _, _) => *p == pid,
                _ => false,
            })
        });
        self.scroll_to = None;

        let mem_total = snap.mem_total.max(1) as f32;
        let by_pid: HashMap<u32, &ProcInfo> = snap.procs.iter().map(|p| (p.pid, p)).collect();
        let mut table = TableBuilder::new(ui)
            .id_salt("procs")
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::remainder().at_least(220.0).clip(true))
            .column(Column::initial(64.0).at_least(50.0))
            .column(Column::initial(72.0).at_least(56.0))
            .column(Column::initial(92.0).at_least(70.0))
            .column(Column::initial(92.0).at_least(70.0))
            .column(Column::initial(92.0).at_least(70.0))
            .column(Column::initial(64.0).at_least(50.0));
        if let Some(r) = scroll_row {
            table = table.scroll_to_row(r, Some(Align::Center));
        }
        let headers = [
            (Col::Name, "Name"),
            (Col::Pid, "PID"),
            (Col::Cpu, "CPU"),
            (Col::Mem, "Memory"),
            (Col::Read, "Disk read"),
            (Col::Write, "Disk write"),
            (Col::Gpu, "GPU"),
        ];
        table
            .header(40.0, |mut header| {
                for (i, (col, name)) in headers.iter().enumerate() {
                    header.col(|ui| {
                        let active = self.sort == *col;
                        let arrow = if active { if self.desc { " ▼" } else { " ▲" } } else { "" };
                        let layout = if i == 0 { Layout::top_down(Align::Min) } else { Layout::top_down(Align::Max) };
                        let r = ui
                            .with_layout(layout, |ui| {
                                ui.label(RichText::new(&totals[i]).size(15.0).strong());
                                ui.label(
                                    RichText::new(format!("{name}{arrow}"))
                                        .size(12.0)
                                        .color(if active { theme::CPU } else { theme::TEXT_DIM }),
                                );
                            })
                            .response;
                        let r = ui.interact(r.rect.union(ui.max_rect()), ui.scope_id().with(i), Sense::click());
                        if r.clicked() {
                            if self.sort == *col {
                                self.desc = !self.desc;
                            } else {
                                self.sort = *col;
                                self.desc = !matches!(col, Col::Name | Col::Pid);
                            }
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(26.0, rows.len(), |mut row| {
                    let r = &rows[row.index()];
                    match r {
                        Row::Section(sec, count) => {
                            let collapsed = self.collapsed_sections.contains(sec);
                            row.col(|ui| {
                                let arrow = if collapsed { "▸" } else { "▾" };
                                ui.label(
                                    RichText::new(format!("{arrow}  {} ({count})", sec.label()))
                                        .strong()
                                        .color(theme::CPU),
                                );
                            });
                            for _ in 0..6 {
                                row.col(|_| {});
                            }
                            if row.response().clicked() {
                                if collapsed {
                                    self.collapsed_sections.remove(sec);
                                } else {
                                    self.collapsed_sections.insert(*sec);
                                }
                            }
                        }
                        Row::Group(gi) => {
                            let g = &groups[*gi];
                            let single = g.procs.len() == 1;
                            let sel = if single { Sel::Pid(g.procs[0].pid) } else { Sel::Group(g.key.clone()) };
                            row.set_selected(self.selected.as_ref() == Some(&sel));
                            let expanded = self.expanded.contains(&g.key);
                            let tex = g.exe.and_then(|e| cx.icons.get(&egui_ctx, cx.shared, e));
                            let mut toggle = false;
                            row.col(|ui| {
                                if single {
                                    ui.add_space(18.0);
                                } else {
                                    let arrow = if expanded { "▾" } else { "▸" };
                                    if ui
                                        .add(egui::Label::new(RichText::new(arrow).size(14.0).color(theme::TEXT_DIM)).sense(Sense::click()))
                                        .clicked()
                                    {
                                        toggle = true;
                                    }
                                    ui.add_space(2.0);
                                }
                                icon(ui, tex.as_ref());
                                let name = if single { g.label.clone() } else { format!("{} ({})", g.label, g.procs.len()) };
                                let resp = ui.label(name);
                                let exe_name = &g.procs[0].name;
                                if !g.label.eq_ignore_ascii_case(exe_name.trim_end_matches(".exe")) {
                                    ui.label(RichText::new(exe_name).size(11.5).color(theme::TEXT_FAINT));
                                }
                                let p0 = g.procs[0];
                                badges(
                                    ui,
                                    single && p0.eco,
                                    single && self.suspended.contains(&p0.pid),
                                    signature_of(cx, g.exe),
                                );
                                if single {
                                    resp.on_hover_ui(|ui| proc_tooltip(ui, g.procs[0]));
                                }
                            });
                            row.col(|ui| {
                                if single {
                                    right(ui, super::dim(g.procs[0].pid.to_string()));
                                }
                            });
                            metric_cells(&mut row, g.cpu, g.mem, g.read, g.write, g.gpu, mem_total);
                            let resp = row.response();
                            if resp.clicked() {
                                actions.push(Action::Select(sel.clone()));
                            }
                            if toggle || (!single && resp.double_clicked()) {
                                actions.push(Action::Toggle(g.key.clone()));
                            }
                            if single && resp.double_clicked() {
                                actions.push(Action::Details(g.procs[0].pid));
                            }
                            resp.context_menu(|ui| {
                                actions.push(Action::Select(sel.clone()));
                                let pids: Vec<u32> = g.procs.iter().map(|p| p.pid).collect();
                                let susp = self.suspended.contains(&g.procs[0].pid);
                                context_menu(ui, &mut actions, g.procs[0], pids, &g.label, single, susp);
                            });
                        }
                        Row::Child(gi, ci) => {
                            let g = &groups[*gi];
                            let p = g.procs[*ci];
                            let sel = Sel::Pid(p.pid);
                            row.set_selected(self.selected.as_ref() == Some(&sel));
                            let tex = p.exe.as_ref().and_then(|e| cx.icons.get(&egui_ctx, cx.shared, e));
                            row.col(|ui| {
                                ui.add_space(40.0);
                                icon(ui, tex.as_ref());
                                ui.label(RichText::new(&p.name).color(theme::TEXT_DIM))
                                    .on_hover_ui(|ui| proc_tooltip(ui, p));
                                badges(ui, p.eco, self.suspended.contains(&p.pid), None);
                            });
                            row.col(|ui| right(ui, super::dim(p.pid.to_string())));
                            metric_cells(&mut row, p.cpu, p.mem, p.disk_r, p.disk_w, p.gpu, mem_total);
                            let resp = row.response();
                            if resp.clicked() {
                                actions.push(Action::Select(sel));
                            }
                            if resp.double_clicked() {
                                actions.push(Action::Details(p.pid));
                            }
                            resp.context_menu(|ui| {
                                actions.push(Action::Select(Sel::Pid(p.pid)));
                                let susp = self.suspended.contains(&p.pid);
                                context_menu(ui, &mut actions, p, vec![p.pid], &p.name, true, susp);
                            });
                        }
                        Row::Tree(pid, depth, has_children) => {
                            let Some(p) = by_pid.get(pid).copied() else { return };
                            let sel = Sel::Pid(p.pid);
                            row.set_selected(self.selected.as_ref() == Some(&sel));
                            let tex = p.exe.as_ref().and_then(|e| cx.icons.get(&egui_ctx, cx.shared, e));
                            let collapsed = self.collapsed_tree.contains(pid);
                            let mut toggle = false;
                            row.col(|ui| {
                                ui.add_space(4.0 + *depth as f32 * 16.0);
                                if *has_children {
                                    let arrow = if collapsed { "▸" } else { "▾" };
                                    if ui
                                        .add(egui::Label::new(RichText::new(arrow).size(14.0).color(theme::TEXT_DIM)).sense(Sense::click()))
                                        .clicked()
                                    {
                                        toggle = true;
                                    }
                                } else {
                                    ui.add_space(14.0);
                                }
                                icon(ui, tex.as_ref());
                                ui.label(&p.name).on_hover_ui(|ui| proc_tooltip(ui, p));
                                if let Some(d) = p.exe.as_ref().and_then(|e| cx.shared.meta(e)).and_then(|m| m.description.clone())
                                    && !d.eq_ignore_ascii_case(p.name.trim_end_matches(".exe"))
                                {
                                    ui.label(RichText::new(d).size(11.5).color(theme::TEXT_FAINT));
                                }
                                badges(ui, p.eco, self.suspended.contains(&p.pid), signature_of(cx, p.exe.as_ref()));
                            });
                            row.col(|ui| right(ui, super::dim(p.pid.to_string())));
                            metric_cells(&mut row, p.cpu, p.mem, p.disk_r, p.disk_w, p.gpu, mem_total);
                            let resp = row.response();
                            if resp.clicked() {
                                actions.push(Action::Select(sel));
                            }
                            if toggle {
                                actions.push(Action::ToggleTree(*pid));
                            }
                            if resp.double_clicked() {
                                actions.push(Action::Details(p.pid));
                            }
                            resp.context_menu(|ui| {
                                actions.push(Action::Select(Sel::Pid(p.pid)));
                                let susp = self.suspended.contains(&p.pid);
                                context_menu(ui, &mut actions, p, vec![p.pid], &p.name, true, susp);
                            });
                        }
                    }
                });
            });

        // ---- apply actions
        for a in actions {
            match a {
                Action::Select(s) => self.selected = Some(s),
                Action::Toggle(k) => {
                    if !self.expanded.remove(&k) {
                        self.expanded.insert(k);
                    }
                }
                Action::Kill(pids, name) => {
                    let critical = pids
                        .iter()
                        .filter_map(|pid| snap.proc(*pid))
                        .any(|p| CRITICAL.contains(&p.name.to_lowercase().as_str()));
                    if critical || pids.len() > 1 {
                        let body = if critical {
                            format!("“{name}” is a Windows system process. Ending it may make Windows unstable or log you off.")
                        } else {
                            format!("End all {} processes of “{name}”? Unsaved data will be lost.", pids.len())
                        };
                        self.confirm = Some(Confirm { title: format!("End {name}?"), body, pids });
                    } else {
                        kill_all(cx, &pids, &name);
                    }
                }
                Action::KillTree(pid, name) => {
                    let mut tree = vec![pid];
                    let mut i = 0;
                    while i < tree.len() {
                        let parent = tree[i];
                        tree.extend(snap.procs.iter().filter(|p| p.ppid == Some(parent) && p.pid != parent).map(|p| p.pid));
                        i += 1;
                    }
                    tree.dedup();
                    self.confirm = Some(Confirm {
                        title: format!("End process tree of {name}?"),
                        body: format!("This ends {name} and {} descendant process(es). Unsaved data will be lost.", tree.len() - 1),
                        pids: tree,
                    });
                }
                Action::Priority(pid, p) => {
                    let r = process::set_priority(pid, p);
                    cx.toasts.result(r, format!("Priority set to {}", p.label()), "Set priority");
                }
                Action::Reveal(path) => {
                    if let Err(e) = process::reveal_in_explorer(&path) {
                        cx.toasts.err(e);
                    }
                }
                Action::Copy(text) => {
                    copy(ui, text);
                    cx.toasts.ok("Copied to clipboard");
                }
                Action::Network(pid) => *cx.nav = Some(Nav::NetworkForPid(pid)),
                Action::Suspend(pid, name) => match process::suspend(pid) {
                    Ok(()) => {
                        self.suspended.insert(pid);
                        cx.toasts.ok(format!("Suspended {name}"));
                    }
                    Err(e) => cx.toasts.err(super::explain_error(&format!("Suspend {name}: {e}"))),
                },
                Action::Resume(pid, name) => match process::resume(pid) {
                    Ok(()) => {
                        self.suspended.remove(&pid);
                        cx.toasts.ok(format!("Resumed {name}"));
                    }
                    Err(e) => cx.toasts.err(super::explain_error(&format!("Resume {name}: {e}"))),
                },
                Action::Efficiency(pid, on, name) => {
                    let r = process::set_efficiency(pid, on);
                    let msg = if on { format!("Efficiency mode on for {name}") } else { format!("Efficiency mode off for {name}") };
                    cx.toasts.result(r, msg, "Efficiency mode");
                }
                Action::Dump(pid, name) => {
                    if !self.dump.running() {
                        self.dumping = Some(name.clone());
                        self.dump.spawn(&egui_ctx, move || process::create_dump(pid, &name));
                    }
                }
                Action::Details(0) => self.details = None,
                Action::Details(pid) => {
                    if let Some(p) = snap.proc(pid) {
                        self.details = Some(Details::new(&egui_ctx, p));
                        self.selected = Some(Sel::Pid(pid));
                    }
                }
                Action::ToggleTree(pid) => {
                    if !self.collapsed_tree.remove(&pid) {
                        self.collapsed_tree.insert(pid);
                    }
                }
            }
        }

        // ---- confirmation dialog
        if let Some(c) = &self.confirm {
            let mut close = false;
            let mut go = false;
            egui::Modal::new(egui::Id::unique("confirm-kill")).show(ui.ctx(), |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new(&c.title).size(16.0).strong());
                ui.add_space(6.0);
                ui.label(&c.body);
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("End process").color(theme::DANGER)).clicked() {
                        go = true;
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        close = true;
                    }
                });
            });
            if go {
                let pids = c.pids.clone();
                let name = c.title.clone();
                kill_all(cx, &pids, name.trim_start_matches("End ").trim_end_matches('?'));
                close = true;
            }
            if close {
                self.confirm = None;
            }
        }
    }
}

fn kill_all(cx: &mut Cx, pids: &[u32], name: &str) {
    let mut failed = Vec::new();
    for pid in pids {
        if let Err(e) = process::kill(*pid) {
            failed.push(format!("{pid}: {e}"));
        }
    }
    if failed.is_empty() {
        cx.toasts.ok(format!("Ended {name}"));
    } else {
        cx.toasts.err(super::explain_error(&format!("Could not end {} process(es): {}", failed.len(), failed.join("; "))));
    }
}

fn metric_cells(row: &mut egui_extras::TableRow, cpu: f32, mem: u64, read: f64, write: f64, gpu: f32, mem_total: f32) {
    row.col(|ui| {
        heat_bg(ui, cpu / 100.0 * 2.0);
        right(ui, theme::pct(cpu));
    });
    row.col(|ui| {
        heat_bg(ui, mem as f32 / mem_total * 6.0);
        right(ui, theme::bytes(mem));
    });
    row.col(|ui| {
        heat_bg(ui, (read / 50e6) as f32);
        right(ui, theme::rate(read));
    });
    row.col(|ui| {
        heat_bg(ui, (write / 50e6) as f32);
        right(ui, theme::rate(write));
    });
    row.col(|ui| {
        heat_bg(ui, gpu / 100.0 * 2.0);
        right(ui, if gpu > 0.0 { theme::pct(gpu) } else { String::new() });
    });
}

fn proc_tooltip(ui: &mut egui::Ui, p: &ProcInfo) {
    egui::Grid::new("tt").num_columns(2).spacing([12.0, 3.0]).show(ui, |ui| {
        let mut kv = |k: &str, v: String| {
            ui.label(super::dim(k));
            ui.label(v);
            ui.end_row();
        };
        kv("Name", p.name.clone());
        kv("PID", p.pid.to_string());
        if let Some(pp) = p.ppid {
            kv("Parent PID", pp.to_string());
        }
        if let Some(e) = &p.exe {
            kv("Path", e.display().to_string());
        }
        if !p.cmd.is_empty() {
            let mut c = p.cmd.clone();
            if c.len() > 300 {
                c.truncate(300);
                c.push('…');
            }
            kv("Command line", c);
        }
        kv("Status", p.status.clone());
        if let Some(t) = chrono::DateTime::from_timestamp(p.start_time as i64, 0) {
            kv("Started", t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string());
        }
        kv("Running for", theme::duration(p.run_time));
        kv("Working set", theme::bytes(p.mem));
        kv("Virtual memory", theme::bytes(p.vmem));
        if p.gpu_mem > 0 {
            kv("GPU memory", theme::bytes(p.gpu_mem));
        }
    });
}

fn context_menu(
    ui: &mut egui::Ui,
    actions: &mut Vec<Action>,
    p: &ProcInfo,
    pids: Vec<u32>,
    label: &str,
    single: bool,
    suspended: bool,
) {
    ui.set_min_width(200.0);
    let end_label = if single { "End task".to_string() } else { format!("End all {} processes", pids.len()) };
    if single {
        if ui.button(RichText::new("Details…").strong()).clicked() {
            actions.push(Action::Details(p.pid));
            ui.close();
        }
        ui.separator();
    }
    if ui.button(RichText::new(end_label).color(theme::DANGER)).clicked() {
        actions.push(Action::Kill(pids.clone(), label.to_string()));
        ui.close();
    }
    if single && ui.button("End process tree").clicked() {
        actions.push(Action::KillTree(p.pid, label.to_string()));
        ui.close();
    }
    if single {
        ui.separator();
        if suspended {
            if ui.button("Resume").clicked() {
                actions.push(Action::Resume(p.pid, label.to_string()));
                ui.close();
            }
        } else if ui.button("Suspend").on_hover_text("Freeze all of the process's threads").clicked() {
            actions.push(Action::Suspend(p.pid, label.to_string()));
            ui.close();
        }
        let mut eco = p.eco;
        if ui
            .checkbox(&mut eco, "Efficiency mode")
            .on_hover_text("Lower priority and power throttling (EcoQoS), like Windows Task Manager")
            .clicked()
        {
            actions.push(Action::Efficiency(p.pid, eco, label.to_string()));
            ui.close();
        }
        ui.menu_button("Set priority", |ui| {
            let current = process::priority(p.pid);
            for pr in Priority::ALL {
                if ui.radio(current == Some(pr), pr.label()).clicked() {
                    actions.push(Action::Priority(p.pid, pr));
                    ui.close();
                }
            }
        });
    }
    ui.separator();
    if let Some(exe) = &p.exe
        && ui.button("Open file location").clicked()
    {
        actions.push(Action::Reveal(exe.clone()));
        ui.close();
    }
    if single
        && ui
            .button("Create dump file")
            .on_hover_text("Full memory dump for debugging, saved under %LOCALAPPDATA%\\TaskManagerPlus\\Dumps")
            .clicked()
    {
        actions.push(Action::Dump(p.pid, p.name.clone()));
        ui.close();
    }
    if ui.button("Show network connections").clicked() {
        actions.push(Action::Network(p.pid));
        ui.close();
    }
    ui.separator();
    ui.menu_button("Copy", |ui| {
        if ui.button("Name").clicked() {
            actions.push(Action::Copy(p.name.clone()));
            ui.close();
        }
        if ui.button("PID").clicked() {
            actions.push(Action::Copy(if single { p.pid.to_string() } else { pids.iter().map(u32::to_string).collect::<Vec<_>>().join(", ") }));
            ui.close();
        }
        if let Some(exe) = &p.exe
            && ui.button("Path").clicked()
        {
            actions.push(Action::Copy(exe.display().to_string()));
            ui.close();
        }
        if !p.cmd.is_empty() && ui.button("Command line").clicked() {
            actions.push(Action::Copy(p.cmd.clone()));
            ui.close();
        }
    });
}

/// Small status chips after a process name.
fn badges(ui: &mut egui::Ui, eco: bool, suspended: bool, sig: Option<Signature>) {
    let chip = |ui: &mut egui::Ui, text: &str, color: egui::Color32, tip: &str| {
        egui::Frame::new()
            .fill(theme::alpha(color, 0.15))
            .stroke(egui::Stroke::new(1.0, theme::alpha(color, 0.5)))
            .corner_radius(4)
            .inner_margin(egui::Margin::symmetric(5, 0))
            .show(ui, |ui| {
                ui.label(RichText::new(text).size(10.5).color(color));
            })
            .response
            .on_hover_text(tip);
    };
    if suspended {
        chip(ui, "Suspended", theme::WARN, "Suspended by Task Manager+. Right-click › Resume.");
    }
    if eco {
        chip(ui, "Eco", theme::OK, "Efficiency mode: low priority and power throttling");
    }
    match sig {
        Some(Signature::Unsigned) => chip(ui, "Unsigned", theme::WARN, "This executable has no digital signature"),
        Some(Signature::Invalid(e)) => chip(ui, "Bad signature", theme::DANGER, &format!("Signature check failed: {e}")),
        _ => {}
    }
}

/// Signature status worth flagging: only for executables outside the Windows
/// folder (in-box binaries are catalog-signed; checking them all is wasted I/O).
/// Verification is lazy, so only rows actually on screen trigger a check.
fn signature_of(cx: &Cx, exe: Option<&PathBuf>) -> Option<Signature> {
    let exe = exe?;
    if is_windows_path(exe) {
        return None;
    }
    cx.shared.signature(exe)
}

impl View {
    /// Parent/child tree. A recorded parent only counts if it is still alive
    /// and started before the child (PIDs get reused).
    fn tree_rows(&self, procs: &[ProcInfo], query: &str, cx: &Cx) -> Vec<Row> {
        let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.pid, p)).collect();
        let parent_of = |p: &ProcInfo| -> Option<u32> {
            let pp = p.ppid?;
            let parent = by_pid.get(&pp)?;
            (pp != p.pid && pp != 0 && parent.start_time <= p.start_time).then_some(pp)
        };
        let mut children: HashMap<u32, Vec<&ProcInfo>> = HashMap::new();
        let mut roots: Vec<&ProcInfo> = Vec::new();
        for p in procs.iter().filter(|p| p.pid != 0) {
            match parent_of(p) {
                Some(pp) => children.entry(pp).or_default().push(p),
                None => roots.push(p),
            }
        }
        // With a search, keep matches plus their ancestors.
        let keep: Option<HashSet<u32>> = (!query.is_empty()).then(|| {
            let mut keep = HashSet::new();
            for p in procs {
                let desc = p.exe.as_ref().and_then(|e| cx.shared.meta(e)).and_then(|m| m.description.clone()).unwrap_or_default();
                let hit = p.name.to_lowercase().contains(query)
                    || desc.to_lowercase().contains(query)
                    || p.pid.to_string() == query
                    || p.cmd.to_lowercase().contains(query);
                if hit {
                    let mut cur = Some(p.pid);
                    while let Some(pid) = cur {
                        if !keep.insert(pid) {
                            break;
                        }
                        cur = by_pid.get(&pid).and_then(|p| parent_of(p));
                    }
                }
            }
            keep
        });
        let sort = |v: &mut Vec<&ProcInfo>| v.sort_by(|a, b| self.cmp_proc(a, b, &a.name, &b.name));
        sort(&mut roots);
        for v in children.values_mut() {
            sort(v);
        }
        // Expand the path to a process we were asked to reveal.
        let mut force_open: HashSet<u32> = HashSet::new();
        if let Some(target) = self.scroll_to {
            let mut cur = by_pid.get(&target).and_then(|p| parent_of(p));
            while let Some(pid) = cur {
                force_open.insert(pid);
                cur = by_pid.get(&pid).and_then(|p| parent_of(p));
            }
        }
        let mut rows = Vec::new();
        let mut stack: Vec<(&ProcInfo, u16)> = roots.into_iter().rev().map(|p| (p, 0)).collect();
        while let Some((p, depth)) = stack.pop() {
            if keep.as_ref().is_some_and(|k| !k.contains(&p.pid)) {
                continue;
            }
            let kids = children.get(&p.pid);
            let has_kids = kids.is_some_and(|k| !k.is_empty());
            rows.push(Row::Tree(p.pid, depth, has_kids));
            let open = !self.collapsed_tree.contains(&p.pid) || force_open.contains(&p.pid) || keep.is_some();
            if open && let Some(kids) = kids {
                for k in kids.iter().rev() {
                    stack.push((k, depth + 1));
                }
            }
        }
        rows
    }
}

#[cfg(debug_assertions)]
impl View {
    /// Self-test: 1 = tree + explorer.exe details, 2..4 = own process details sub-tabs.
    pub fn selftest_setup(&mut self, ctx: &egui::Context, snap: &crate::sampler::Snapshot, step: u8) {
        self.mode = Mode::Tree;
        self.show_hw = false;
        let target = if step == 1 {
            snap.procs.iter().find(|p| p.name.eq_ignore_ascii_case("explorer.exe")).map(|p| p.pid)
        } else {
            Some(std::process::id())
        };
        if let Some(p) = target.and_then(|pid| snap.proc(pid)) {
            let mut d = Details::new(ctx, p);
            d.selftest_sub(step);
            self.details = Some(d);
            self.reveal(p.pid);
        }
    }
}
