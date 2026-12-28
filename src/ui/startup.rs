//! Startup tab: Run keys and Startup folders, enable/disable.

use super::{Job, copy, dim, icon};
use crate::app::Cx;
use crate::theme;
use crate::win::process;
use crate::win::startup::{self, Entry, Scope};
use eframe::egui::{self, Align, Layout, RichText, Sense};
use egui_extras::{Column, TableBuilder};

#[derive(Default)]
pub struct View {
    list: Vec<Entry>,
    loaded: bool,
    load: Job<Vec<Entry>>,
    selected: Option<usize>,
}

impl View {
    /// Drop cached data when the tab is left; it reloads on the next visit.
    pub fn release(&mut self) {
        self.list = Vec::new();
        self.loaded = false;
        self.selected = None;
    }

    fn reload(&mut self, ctx: &egui::Context) {
        if !self.load.running() {
            self.load.spawn(ctx, startup::list);
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        super::rows_take_clicks(ui);
        let ctx = ui.ctx().clone();
        if !self.loaded {
            self.loaded = true;
            self.reload(&ctx);
        }
        if let Some(l) = self.load.poll() {
            self.list = l;
        }

        let q = cx.search.trim().to_lowercase();
        let rows: Vec<usize> = (0..self.list.len())
            .filter(|&i| {
                let e = &self.list[i];
                q.is_empty() || e.name.to_lowercase().contains(&q) || e.command.to_lowercase().contains(&q)
            })
            .collect();

        let mut refresh = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Startup apps").size(16.0).strong());
            let enabled = self.list.iter().filter(|e| e.enabled).count();
            ui.label(dim(format!("{} entries · {enabled} enabled", self.list.len())));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("⟳ Refresh").clicked() {
                    refresh = true;
                }
                if self.load.running() {
                    ui.spinner();
                }
            });
        });
        ui.label(dim(
            "Disabling uses the same switch as Windows Settings › Startup apps, so it is fully reversible. \
             Machine-wide entries need administrator rights.",
        ));
        ui.add_space(4.0);

        let mut toggle: Option<(usize, bool)> = None;
        let mut reveal = None;
        let mut select = None;
        TableBuilder::new(ui)
            .id_salt("startup")
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(70.0))
            .column(Column::initial(260.0).at_least(140.0).clip(true))
            .column(Column::initial(170.0).clip(true))
            .column(Column::remainder().at_least(200.0).clip(true))
            .column(Column::initial(190.0).clip(true))
            .header(28.0, |mut h| {
                for t in ["Enabled", "Name", "Publisher", "Command", "Location"] {
                    h.col(|ui| {
                        ui.label(dim(t));
                    });
                }
            })
            .body(|body| {
                body.rows(28.0, rows.len(), |mut row| {
                    let i = rows[row.index()];
                    let e = &self.list[i];
                    row.set_selected(self.selected == Some(i));
                    let meta = e.exe.as_ref().and_then(|p| cx.shared.meta(p));
                    let tex = e.exe.as_ref().and_then(|p| cx.icons.get(&ctx, cx.shared, p));
                    row.col(|ui| {
                        if toggle_switch(ui, e.enabled).clicked() {
                            toggle = Some((i, !e.enabled));
                        }
                    });
                    row.col(|ui| {
                        icon(ui, tex.as_ref());
                        let c = if e.enabled { theme::TEXT } else { theme::TEXT_DIM };
                        let title = meta.as_ref().and_then(|m| m.description.clone()).filter(|d| !d.is_empty());
                        ui.colored_label(c, title.unwrap_or_else(|| e.name.clone())).on_hover_text(&e.name);
                    });
                    row.col(|ui| {
                        ui.label(dim(meta.as_ref().and_then(|m| m.company.clone()).unwrap_or_default()));
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(&e.command).size(12.0).color(theme::TEXT_DIM)).on_hover_text(&e.command);
                    });
                    row.col(|ui| {
                        let scope = if e.scope == Scope::Machine { "All users" } else { "Current user" };
                        ui.label(dim(format!("{} · {scope}", e.location)));
                    });
                    let resp = row.response();
                    if resp.clicked() {
                        select = Some(i);
                    }
                    resp.context_menu(|ui| {
                        select = Some(i);
                        if ui.button(if e.enabled { "Disable" } else { "Enable" }).clicked() {
                            toggle = Some((i, !e.enabled));
                            ui.close();
                        }
                        if let Some(p) = &e.exe
                            && ui.button("Open file location").clicked()
                        {
                            reveal = Some(p.clone());
                            ui.close();
                        }
                        if ui.button("Copy command").clicked() {
                            copy(ui, e.command.clone());
                            ui.close();
                        }
                    });
                });
            });

        if let Some(i) = select {
            self.selected = Some(i);
        }
        if let Some(p) = reveal
            && let Err(e) = process::reveal_in_explorer(&p)
        {
            cx.toasts.err(e);
        }
        if let Some((i, en)) = toggle {
            let e = &self.list[i];
            match startup::set_enabled(e, en) {
                Ok(()) => {
                    cx.toasts.ok(format!("{} {}", e.name, if en { "enabled" } else { "disabled" }));
                    self.list[i].enabled = en;
                }
                Err(err) => cx.toasts.err(format!("{}: {err}", e.name)),
            }
        }
        if refresh {
            self.reload(&ctx);
        }
    }
}

/// iOS-style on/off switch.
pub fn toggle_switch(ui: &mut egui::Ui, on: bool) -> egui::Response {
    let size = egui::vec2(36.0, 18.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let t = ui.ctx().animate_bool_responsive(resp.id, on);
    let bg = theme::lerp(theme::alpha(theme::TEXT_FAINT, 0.6), theme::CPU, t);
    let p = ui.painter();
    p.rect_filled(rect, 9, bg);
    let x = egui::lerp((rect.left() + 9.0)..=(rect.right() - 9.0), t);
    p.circle_filled(egui::pos2(x, rect.center().y), 7.0, egui::Color32::WHITE);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
