//! Network tab: live TCP/UDP endpoints and the processes that own them.

use super::{Job, copy, dim, icon, status_color};
use crate::app::{Cx, Nav};
use crate::theme;
use crate::win::netconn::{self, Conn, Proto};
use crate::win::process;
use eframe::egui::{self, Align, Layout, RichText, Sense};
use egui_extras::{Column, TableBuilder};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    All,
    Tcp,
    Udp,
    Listening,
    Established,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Process,
    Pid,
    Proto,
    Local,
    Remote,
    State,
}

pub struct View {
    conns: Vec<Conn>,
    job: Job<Vec<Conn>>,
    last: Option<Instant>,
    kind: Kind,
    hide_loopback: bool,
    pid: Option<u32>,
    sort: (SortBy, bool),
    selected: Option<usize>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            conns: vec![],
            job: Job::default(),
            last: None,
            kind: Kind::All,
            hide_loopback: false,
            pid: None,
            sort: (SortBy::Process, false),
            selected: None,
        }
    }
}

impl View {
    /// Drop cached data when the tab is left; it reloads on the next visit.
    pub fn release(&mut self) {
        self.conns = Vec::new();
        self.last = None;
        self.selected = None;
    }

    pub fn filter_pid(&mut self, pid: u32) {
        self.pid = Some(pid);
        self.kind = Kind::All;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        super::rows_take_clicks(ui);
        let ctx = ui.ctx().clone();
        if let Some(c) = self.job.poll() {
            self.conns = c;
        }
        if !self.job.running() && self.last.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            self.last = Some(Instant::now());
            self.job.spawn(&ctx, netconn::list);
        }
        ctx.request_repaint_after(Duration::from_secs(2));

        let names: HashMap<u32, (&str, Option<&std::path::PathBuf>)> =
            cx.snap.procs.iter().map(|p| (p.pid, (p.name.as_str(), p.exe.as_ref()))).collect();
        let proc_name = |pid: u32| -> &str {
            match pid {
                0 => "System Idle",
                4 => "System",
                _ => names.get(&pid).map(|n| n.0).unwrap_or("?"),
            }
        };

        let q = cx.search.trim().to_lowercase();
        let mut rows: Vec<&Conn> = self
            .conns
            .iter()
            .filter(|c| match self.kind {
                Kind::All => true,
                Kind::Tcp => c.proto == Proto::Tcp,
                Kind::Udp => c.proto == Proto::Udp,
                Kind::Listening => c.is_listening(),
                Kind::Established => c.state == "ESTABLISHED",
            })
            .filter(|c| self.pid.is_none_or(|p| p == c.pid))
            .filter(|c| !self.hide_loopback || !(c.local.is_loopback() && c.remote.is_none_or(|r| r.is_loopback())))
            .filter(|c| {
                if q.is_empty() {
                    return true;
                }
                proc_name(c.pid).to_lowercase().contains(&q)
                    || c.pid.to_string() == q
                    || c.local.to_string().contains(&q)
                    || c.local_port.to_string() == q
                    || c.remote.is_some_and(|r| r.to_string().contains(&q))
                    || c.remote_port.to_string() == q
                    || c.state.to_lowercase().contains(&q)
            })
            .collect();
        let (sort, desc) = self.sort;
        rows.sort_by(|a, b| {
            let o = match sort {
                SortBy::Process => proc_name(a.pid).to_lowercase().cmp(&proc_name(b.pid).to_lowercase()),
                SortBy::Pid => a.pid.cmp(&b.pid),
                SortBy::Proto => (a.proto as u8, a.is_v6()).cmp(&(b.proto as u8, b.is_v6())),
                SortBy::Local => (a.local, a.local_port).cmp(&(b.local, b.local_port)),
                SortBy::Remote => (a.remote, a.remote_port).cmp(&(b.remote, b.remote_port)),
                SortBy::State => a.state.cmp(b.state),
            }
            .then(a.local_port.cmp(&b.local_port));
            if desc { o.reverse() } else { o }
        });

        ui.horizontal(|ui| {
            ui.label(RichText::new("Network connections").size(16.0).strong());
            let tcp = self.conns.iter().filter(|c| c.proto == Proto::Tcp).count();
            let listen = self.conns.iter().filter(|c| c.state == "LISTEN").count();
            ui.label(dim(format!("{tcp} TCP · {} UDP · {listen} listening", self.conns.len() - tcp)));
            ui.add_space(12.0);
            for (k, label) in [
                (Kind::All, "All"),
                (Kind::Established, "Established"),
                (Kind::Listening, "Listening / ports"),
                (Kind::Tcp, "TCP"),
                (Kind::Udp, "UDP"),
            ] {
                ui.selectable_value(&mut self.kind, k, label);
            }
            ui.add_space(8.0);
            ui.checkbox(&mut self.hide_loopback, "Hide loopback");
            if let Some(pid) = self.pid {
                ui.add_space(8.0);
                let chip = format!("PID {pid} · {}  ✖", proc_name(pid));
                if ui.button(RichText::new(chip).color(theme::NET)).on_hover_text("Clear process filter").clicked() {
                    self.pid = None;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(dim(format!("{} shown · refreshes every 2 s", rows.len())));
            });
        });
        ui.add_space(4.0);

        let headers = [
            (SortBy::Process, "Process"),
            (SortBy::Pid, "PID"),
            (SortBy::Proto, "Protocol"),
            (SortBy::Local, "Local address"),
            (SortBy::Remote, "Remote address"),
            (SortBy::State, "State"),
        ];
        let mut new_sort = None;
        let mut kill = None;
        let mut select = None;
        TableBuilder::new(ui)
            .id_salt("netconns")
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(240.0).at_least(120.0).clip(true))
            .column(Column::initial(70.0))
            .column(Column::initial(80.0))
            .column(Column::initial(240.0).at_least(120.0).clip(true))
            .column(Column::remainder().at_least(160.0).clip(true))
            .column(Column::initial(110.0))
            .header(28.0, |mut h| {
                for (k, name) in headers {
                    h.col(|ui| {
                        let arrow = if sort == k { if desc { " ▼" } else { " ▲" } } else { "" };
                        let r = ui.add(
                            egui::Label::new(RichText::new(format!("{name}{arrow}")).color(if sort == k { theme::CPU } else { theme::TEXT_DIM }))
                                .sense(Sense::click()),
                        );
                        if r.clicked() {
                            new_sort = Some(if sort == k { (k, !desc) } else { (k, false) });
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(26.0, rows.len(), |mut row| {
                    let idx = row.index();
                    let c = rows[idx];
                    row.set_selected(self.selected == Some(idx));
                    let exe = names.get(&c.pid).and_then(|n| n.1);
                    let tex = exe.and_then(|e| cx.icons.get(&ctx, cx.shared, e));
                    row.col(|ui| {
                        icon(ui, tex.as_ref());
                        ui.label(proc_name(c.pid));
                    });
                    row.col(|ui| {
                        ui.label(dim(c.pid.to_string()));
                    });
                    row.col(|ui| {
                        let p = match (c.proto, c.is_v6()) {
                            (Proto::Tcp, false) => "TCP",
                            (Proto::Tcp, true) => "TCPv6",
                            (Proto::Udp, false) => "UDP",
                            (Proto::Udp, true) => "UDPv6",
                        };
                        ui.label(p);
                    });
                    row.col(|ui| {
                        ui.monospace(endpoint(&c.local.to_string(), c.local_port));
                    });
                    row.col(|ui| {
                        match c.remote {
                            Some(r) if !r.is_unspecified() => ui.monospace(endpoint(&r.to_string(), c.remote_port)),
                            _ => ui.label(dim("—")),
                        };
                    });
                    row.col(|ui| {
                        if !c.state.is_empty() {
                            ui.colored_label(status_color(c.state), c.state);
                        }
                    });
                    let resp = row.response();
                    if resp.clicked() {
                        select = Some(idx);
                    }
                    resp.context_menu(|ui| {
                        select = Some(idx);
                        ui.set_min_width(200.0);
                        if ui.button("Only this process").clicked() {
                            self.pid = Some(c.pid);
                            ui.close();
                        }
                        if ui.button("Go to process").clicked() {
                            *cx.nav = Some(Nav::Process(c.pid));
                            ui.close();
                        }
                        if c.pid > 4 && ui.button(RichText::new("End process").color(theme::DANGER)).clicked() {
                            kill = Some(c.pid);
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Copy local address").clicked() {
                            copy(ui, endpoint(&c.local.to_string(), c.local_port));
                            ui.close();
                        }
                        if let Some(r) = c.remote
                            && ui.button("Copy remote address").clicked()
                        {
                            copy(ui, endpoint(&r.to_string(), c.remote_port));
                            ui.close();
                        }
                    });
                });
            });

        if let Some(s) = new_sort {
            self.sort = s;
        }
        if let Some(i) = select {
            self.selected = Some(i);
        }
        if let Some(pid) = kill {
            let name = proc_name(pid).to_string();
            cx.toasts.result(process::kill(pid), format!("Ended {name}"), &format!("End {name}"));
            self.last = None;
        }
    }
}

fn endpoint(addr: &str, port: u16) -> String {
    if addr.contains(':') { format!("[{addr}]:{port}") } else { format!("{addr}:{port}") }
}
