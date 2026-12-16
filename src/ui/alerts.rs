//! Alerts tab: configure rules and review what fired (also while in the tray).

use super::widgets::card;
use super::{copy, dim};
use crate::alerts::{self, Kind};
use crate::app::{Cx, Nav};
use crate::settings::AutoAction;
use crate::theme;
use crate::win;
use chrono::{Local, TimeZone};
use eframe::egui::{self, Align, DragValue, Layout, RichText};
use egui_extras::{Column, TableBuilder};

#[derive(Default)]
pub struct View {}

fn rule_header(ui: &mut egui::Ui, on: &mut bool, title: &str, help: &str) {
    ui.horizontal(|ui| {
        ui.checkbox(on, RichText::new(title).strong());
    });
    ui.label(RichText::new(help).size(11.5).color(theme::TEXT_DIM));
}

fn kind_color(k: Kind) -> egui::Color32 {
    match k {
        Kind::Cpu => theme::CPU,
        Kind::Memory | Kind::SystemMemory => theme::MEM,
        Kind::Leak => theme::DANGER,
        Kind::Disk => theme::DISK,
    }
}

impl View {
    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        egui::Panel::left("alert-rules")
            .resizable(false)
            .exact_size(380.0)
            .frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 14, top: 0, bottom: 0 }))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("rules-scroll").show(ui, |ui| self.rules(ui, cx));
            });
        self.log(ui, cx);
    }

    fn rules(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let mut s = cx.shared.settings.lock().unwrap();
        let a = &mut s.alerts;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Alert rules").size(16.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if a.enabled { "On" } else { "Paused" };
                if super::startup::toggle_switch(ui, a.enabled).clicked() {
                    a.enabled = !a.enabled;
                }
                ui.label(RichText::new(label).color(if a.enabled { theme::OK } else { theme::WARN }));
            });
        });
        ui.label(dim("Checked every sample, including while Task Manager+ is hidden in the tray."));
        ui.add_space(6.0);
        ui.add_enabled_ui(a.enabled, |ui| {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                rule_header(ui, &mut a.cpu_on, "Process hogging the CPU", "A single process stays above the limit.");
                ui.add_enabled_ui(a.cpu_on, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Above");
                        ui.add(DragValue::new(&mut a.cpu_pct).range(1.0..=100.0).speed(0.5).suffix("% of total CPU"));
                    });
                    ui.horizontal(|ui| {
                        ui.label("For");
                        ui.add(DragValue::new(&mut a.cpu_minutes).range(0.1..=120.0).speed(0.1).suffix(" min"));
                    });
                    egui::ComboBox::from_id_salt("cpu-action")
                        .selected_text(a.cpu_action.label())
                        .width(240.0)
                        .show_ui(ui, |ui| {
                            for act in AutoAction::ALL {
                                ui.selectable_value(&mut a.cpu_action, act, act.label());
                            }
                        });
                });
            });
            ui.add_space(6.0);
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                rule_header(ui, &mut a.mem_on, "Process using a lot of memory", "One process's working set passes the limit.");
                ui.add_enabled_ui(a.mem_on, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Above");
                        ui.add(DragValue::new(&mut a.mem_gb).range(0.1..=512.0).speed(0.05).suffix(" GB"));
                    });
                });
            });
            ui.add_space(6.0);
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                rule_header(
                    ui,
                    &mut a.leak_on,
                    "Possible memory leak",
                    "Memory climbs steadily (rarely drops) over the whole window.",
                );
                ui.add_enabled_ui(a.leak_on, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Grows by");
                        ui.add(DragValue::new(&mut a.leak_gb).range(0.05..=64.0).speed(0.05).suffix(" GB"));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Within");
                        ui.add(DragValue::new(&mut a.leak_minutes).range(2.0..=720.0).speed(1.0).suffix(" min"));
                    });
                });
            });
            ui.add_space(6.0);
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                rule_header(ui, &mut a.sys_mem_on, "System memory nearly full", "Total memory in use stays high.");
                ui.add_enabled_ui(a.sys_mem_on, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Above");
                        ui.add(DragValue::new(&mut a.sys_mem_pct).range(50.0..=100.0).speed(0.5).suffix("%"));
                        ui.label("for");
                        ui.add(DragValue::new(&mut a.sys_mem_minutes).range(0.1..=120.0).speed(0.1).suffix(" min"));
                    });
                });
            });
            ui.add_space(6.0);
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                rule_header(ui, &mut a.disk_on, "Low disk space", "Free space on a fixed drive drops below the limit.");
                ui.add_enabled_ui(a.disk_on, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Below");
                        ui.add(DragValue::new(&mut a.disk_free_pct).range(1.0..=50.0).speed(0.5).suffix("% free"));
                    });
                });
            });
            ui.add_space(6.0);
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Never alert on").strong());
                ui.label(RichText::new("Process names, comma-separated (e.g. MsMpEng.exe, ffmpeg.exe)").size(11.5).color(theme::TEXT_DIM));
                ui.add(egui::TextEdit::singleline(&mut a.exclusions).desired_width(f32::INFINITY));
                ui.add_space(4.0);
                ui.checkbox(&mut a.notify, "Show Windows notifications");
            });
        });
        drop(s);
        ui.add_space(8.0);
        if ui.button("Send a test notification").clicked() {
            win::tray::notify("Task Manager+", "Notifications are working. Alerts will appear like this.", false);
        }
    }

    fn log(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let log: Vec<alerts::Alert> = cx.shared.alert_log.lock().unwrap().iter().rev().cloned().collect();
        let mut clear = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Alert log").size(16.0).strong());
            ui.label(dim(format!("{} entries", log.len())));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Clear").clicked() {
                    clear = true;
                }
                if ui.button("Open log file").clicked()
                    && let Err(e) = win::process::reveal_in_explorer(&alerts::log_path())
                {
                    cx.toasts.err(e);
                }
            });
        });
        ui.add_space(4.0);
        if log.is_empty() {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label("No alerts yet.");
                ui.label(dim("When a rule fires you'll get a Windows notification and an entry here."));
            });
        }
        let now = crate::history::now_unix();
        let mut goto = None;
        if !log.is_empty() {
            TableBuilder::new(ui)
                .id_salt("alert-log")
                .striped(true)
                .resizable(true)
                .sense(egui::Sense::click())
                .cell_layout(Layout::left_to_right(Align::Center))
                .column(Column::initial(130.0))
                .column(Column::initial(150.0))
                .column(Column::initial(170.0).clip(true))
                .column(Column::remainder().at_least(200.0).clip(true))
                .header(28.0, |mut h| {
                    for t in ["When", "Alert", "Subject", "Details"] {
                        h.col(|ui| {
                            ui.label(dim(t));
                        });
                    }
                })
                .body(|body| {
                    body.rows(28.0, log.len(), |mut row| {
                        let a = &log[row.index()];
                        row.col(|ui| {
                            let t = Local.timestamp_opt(a.ts, 0).single();
                            let ago = now - a.ts;
                            let text = match t {
                                Some(t) if ago < 86_400 => t.format("%H:%M:%S").to_string(),
                                Some(t) => t.format("%a %d %b %H:%M").to_string(),
                                None => String::new(),
                            };
                            ui.label(dim(text));
                        });
                        row.col(|ui| {
                            ui.colored_label(kind_color(a.kind), a.kind.label());
                        });
                        row.col(|ui| {
                            let s = match a.pid {
                                Some(pid) => format!("{} ({pid})", a.subject),
                                None => a.subject.clone(),
                            };
                            ui.label(s);
                        });
                        row.col(|ui| {
                            let text = if a.action == "Notified" { a.detail.clone() } else { format!("{} · {}", a.detail, a.action) };
                            ui.label(text.clone()).on_hover_text(text);
                        });
                        let resp = row.response();
                        resp.context_menu(|ui| {
                            if let Some(pid) = a.pid
                                && cx.snap.proc(pid).is_some()
                                && ui.button("Go to process").clicked()
                            {
                                goto = Some(pid);
                                ui.close();
                            }
                            if ui.button("Copy").clicked() {
                                copy(ui, format!("{} — {}: {}", a.kind.label(), a.subject, a.detail));
                                ui.close();
                            }
                        });
                        if resp.double_clicked()
                            && let Some(pid) = a.pid
                            && cx.snap.proc(pid).is_some()
                        {
                            goto = Some(pid);
                        }
                    });
                });
        }
        if let Some(pid) = goto {
            *cx.nav = Some(Nav::Process(pid));
        }
        if clear {
            cx.shared.alert_log.lock().unwrap().clear();
            let _ = std::fs::remove_file(alerts::log_path());
        }
    }
}
