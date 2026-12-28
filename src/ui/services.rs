//! Services tab: list, start/stop/restart, change start type.

use super::{Job, copy, dim, status_color};
use crate::app::{Cx, Nav};
use crate::theme;
use crate::win::services::{self, Service, StartType, State};
use eframe::egui::{self, Align, Layout, RichText, Sense};
use egui_extras::{Column, TableBuilder};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Running,
    Stopped,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Name,
    Display,
    Status,
    Start,
    Pid,
}

enum Op {
    Start,
    Stop,
    Restart,
    StartType(StartType),
}

#[derive(Default)]
pub struct View {
    list: Vec<Service>,
    loaded: bool,
    load: Job<Result<Vec<Service>, String>>,
    op: Job<(String, Result<(), String>)>,
    busy: Option<String>,
    selected: Option<String>,
    filter: Option<Filter>,
    sort: Option<(SortBy, bool)>,
    error: Option<String>,
}

impl View {
    /// Drop cached data when the tab is left; it reloads on the next visit.
    pub fn release(&mut self) {
        self.list = Vec::new();
        self.loaded = false;
    }

    fn reload(&mut self, ctx: &egui::Context) {
        if !self.load.running() {
            self.load.spawn(ctx, services::list);
        }
    }

    fn run(&mut self, ctx: &egui::Context, name: String, op: Op) {
        if self.op.running() {
            return;
        }
        let label = match &op {
            Op::Start => "Starting",
            Op::Stop => "Stopping",
            Op::Restart => "Restarting",
            Op::StartType(_) => "Updating",
        };
        self.busy = Some(format!("{label} {name}…"));
        self.op.spawn(ctx, move || {
            let r = match op {
                Op::Start => services::start(&name),
                Op::Stop => services::stop(&name),
                Op::Restart => services::restart(&name),
                Op::StartType(t) => services::set_start_type(&name, t),
            };
            (name, r)
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        super::rows_take_clicks(ui);
        let ctx = ui.ctx().clone();
        if !self.loaded {
            self.loaded = true;
            self.reload(&ctx);
        }
        if let Some(r) = self.load.poll() {
            match r {
                Ok(l) => {
                    self.list = l;
                    self.error = None;
                }
                Err(e) => self.error = Some(e),
            }
        }
        if let Some((name, r)) = self.op.poll() {
            self.busy = None;
            cx.toasts.result(r, format!("{name}: done"), &name);
            self.reload(&ctx);
        }

        let filter = self.filter.unwrap_or(Filter::All);
        let (sort, desc) = self.sort.unwrap_or((SortBy::Name, false));
        let q = cx.search.trim().to_lowercase();
        let mut rows: Vec<&Service> = self
            .list
            .iter()
            .filter(|s| match filter {
                Filter::All => true,
                Filter::Running => s.state == State::Running,
                Filter::Stopped => s.state == State::Stopped,
            })
            .filter(|s| {
                q.is_empty()
                    || s.name.to_lowercase().contains(&q)
                    || s.display_name.to_lowercase().contains(&q)
                    || s.description.to_lowercase().contains(&q)
                    || s.pid.to_string() == q
            })
            .collect();
        rows.sort_by(|a, b| {
            let o = match sort {
                SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortBy::Display => a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()),
                SortBy::Status => a.state.label().cmp(b.state.label()),
                SortBy::Start => a.start_type.label().cmp(b.start_type.label()),
                SortBy::Pid => a.pid.cmp(&b.pid),
            };
            if desc { o.reverse() } else { o }
        });

        let selected = self.selected.as_ref().and_then(|n| self.list.iter().find(|s| &s.name == n)).cloned();
        let mut pending: Option<(String, Op)> = None;
        let mut refresh = false;

        ui.horizontal(|ui| {
            ui.label(RichText::new("Services").size(16.0).strong());
            let running = self.list.iter().filter(|s| s.state == State::Running).count();
            ui.label(dim(format!("{} total · {running} running", self.list.len())));
            ui.add_space(12.0);
            let mut f = filter;
            ui.selectable_value(&mut f, Filter::All, "All");
            ui.selectable_value(&mut f, Filter::Running, "Running");
            ui.selectable_value(&mut f, Filter::Stopped, "Stopped");
            self.filter = Some(f);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("⟳ Refresh").clicked() {
                    refresh = true;
                }
                let idle = !self.op.running();
                if let Some(s) = &selected {
                    let can_stop = idle && s.state == State::Running;
                    let can_start = idle && s.state == State::Stopped && s.start_type != StartType::Disabled;
                    if ui.add_enabled(can_stop, egui::Button::new("Restart")).clicked() {
                        pending = Some((s.name.clone(), Op::Restart));
                    }
                    if ui.add_enabled(can_stop, egui::Button::new("Stop")).clicked() {
                        pending = Some((s.name.clone(), Op::Stop));
                    }
                    if ui.add_enabled(can_start, egui::Button::new("Start")).clicked() {
                        pending = Some((s.name.clone(), Op::Start));
                    }
                }
                if let Some(b) = &self.busy {
                    ui.spinner();
                    ui.label(dim(b.clone()));
                } else if self.load.running() {
                    ui.spinner();
                }
            });
        });
        if let Some(e) = &self.error {
            ui.colored_label(theme::DANGER, e);
        }
        ui.add_space(4.0);

        let headers = [
            (SortBy::Name, "Name"),
            (SortBy::Display, "Display name"),
            (SortBy::Status, "Status"),
            (SortBy::Start, "Startup type"),
            (SortBy::Pid, "PID"),
        ];
        let mut new_sort = None;
        let mut select = None;
        let mut go_pid = None;
        TableBuilder::new(ui)
            .id_salt("services")
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(180.0).at_least(100.0).clip(true))
            .column(Column::remainder().at_least(200.0).clip(true))
            .column(Column::initial(100.0))
            .column(Column::initial(150.0))
            .column(Column::initial(70.0))
            .column(Column::initial(160.0).clip(true))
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
                h.col(|ui| {
                    ui.label(dim("Log on as"));
                });
            })
            .body(|body| {
                body.rows(26.0, rows.len(), |mut row| {
                    let s = rows[row.index()];
                    row.set_selected(self.selected.as_deref() == Some(&s.name));
                    row.col(|ui| {
                        ui.label(&s.name);
                    });
                    row.col(|ui| {
                        let r = ui.label(&s.display_name);
                        if !s.description.is_empty() || !s.binary.is_empty() {
                            r.on_hover_ui(|ui| {
                                ui.set_max_width(460.0);
                                if !s.description.is_empty() {
                                    ui.label(&s.description);
                                }
                                if !s.binary.is_empty() {
                                    ui.add_space(4.0);
                                    ui.label(dim("Path to executable"));
                                    ui.monospace(&s.binary);
                                }
                            });
                        }
                    });
                    row.col(|ui| {
                        ui.colored_label(status_color(s.state.label()), s.state.label());
                    });
                    row.col(|ui| {
                        let c = if s.start_type == StartType::Disabled { theme::TEXT_FAINT } else { theme::TEXT };
                        ui.colored_label(c, s.start_type.label());
                    });
                    row.col(|ui| {
                        if s.pid != 0 {
                            ui.label(dim(s.pid.to_string()));
                        }
                    });
                    row.col(|ui| {
                        ui.label(dim(s.account.clone()));
                    });
                    let resp = row.response();
                    if resp.clicked() {
                        select = Some(s.name.clone());
                    }
                    resp.context_menu(|ui| {
                        select = Some(s.name.clone());
                        ui.set_min_width(200.0);
                        let idle = !self.op.running();
                        if ui.add_enabled(idle && s.state == State::Stopped, egui::Button::new("Start")).clicked() {
                            pending = Some((s.name.clone(), Op::Start));
                            ui.close();
                        }
                        if ui.add_enabled(idle && s.state == State::Running, egui::Button::new("Stop")).clicked() {
                            pending = Some((s.name.clone(), Op::Stop));
                            ui.close();
                        }
                        if ui.add_enabled(idle && s.state == State::Running, egui::Button::new("Restart")).clicked() {
                            pending = Some((s.name.clone(), Op::Restart));
                            ui.close();
                        }
                        ui.menu_button("Startup type", |ui| {
                            for t in [StartType::Automatic, StartType::AutomaticDelayed, StartType::Manual, StartType::Disabled] {
                                if ui.radio(s.start_type == t, t.label()).clicked() {
                                    pending = Some((s.name.clone(), Op::StartType(t)));
                                    ui.close();
                                }
                            }
                        });
                        ui.separator();
                        if s.pid != 0 && ui.button("Go to process").clicked() {
                            go_pid = Some(s.pid);
                            ui.close();
                        }
                        if ui.button("Copy name").clicked() {
                            copy(ui, s.name.clone());
                            ui.close();
                        }
                    });
                });
            });

        if let Some(s) = new_sort {
            self.sort = Some(s);
        }
        if let Some(n) = select {
            self.selected = Some(n);
        }
        if let Some(pid) = go_pid {
            *cx.nav = Some(Nav::Process(pid));
        }
        if let Some((name, op)) = pending {
            self.run(&ctx, name, op);
        }
        if refresh {
            self.reload(&ctx);
        }
    }
}
