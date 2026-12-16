//! Processes tab: grouped by app, heat-mapped, sortable, with process actions.

use super::{copy, heat_bg, icon, right};
use crate::app::{Cx, Nav};
use crate::sampler::ProcInfo;
use crate::theme;
use crate::win::process::{self, Priority};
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

enum Row {
    Section(Section, usize),
    Group(usize),
    /// (group index, process index within group)
    Child(usize, usize),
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
            ui.label(super::dim(format!("{} shown", groups.iter().map(|g| g.procs.len()).sum::<usize>())));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.selectable_label(self.show_hw, "System info").clicked() {
                    self.show_hw = !self.show_hw;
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
                _ => false,
            })
        });
        self.scroll_to = None;

        let mem_total = snap.mem_total.max(1) as f32;
        let egui_ctx = ui.ctx().clone();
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
                                let arrow = if collapsed { "▶" } else { "▼" };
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
                                    let arrow = if expanded { "▼" } else { "▶" };
                                    if ui
                                        .add(egui::Label::new(RichText::new(arrow).size(10.0).color(theme::TEXT_DIM)).sense(Sense::click()))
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
                            resp.context_menu(|ui| {
                                actions.push(Action::Select(sel.clone()));
                                let pids: Vec<u32> = g.procs.iter().map(|p| p.pid).collect();
                                context_menu(ui, &mut actions, g.procs[0], pids, &g.label, single);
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
                                let title = p.exe.as_ref().map(|_| p.name.clone()).unwrap_or_else(|| p.name.clone());
                                ui.label(RichText::new(title).color(theme::TEXT_DIM))
                                    .on_hover_ui(|ui| proc_tooltip(ui, p));
                            });
                            row.col(|ui| right(ui, super::dim(p.pid.to_string())));
                            metric_cells(&mut row, p.cpu, p.mem, p.disk_r, p.disk_w, p.gpu, mem_total);
                            let resp = row.response();
                            if resp.clicked() {
                                actions.push(Action::Select(sel));
                            }
                            resp.context_menu(|ui| {
                                actions.push(Action::Select(Sel::Pid(p.pid)));
                                context_menu(ui, &mut actions, p, vec![p.pid], &p.name, true);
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

fn context_menu(ui: &mut egui::Ui, actions: &mut Vec<Action>, p: &ProcInfo, pids: Vec<u32>, label: &str, single: bool) {
    ui.set_min_width(200.0);
    let end_label = if single { "End task".to_string() } else { format!("End all {} processes", pids.len()) };
    if ui.button(RichText::new(end_label).color(theme::DANGER)).clicked() {
        actions.push(Action::Kill(pids.clone(), label.to_string()));
        ui.close();
    }
    if single && ui.button("End process tree").clicked() {
        actions.push(Action::KillTree(p.pid, label.to_string()));
        ui.close();
    }
    if single {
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
