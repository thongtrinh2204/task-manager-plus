use crate::sampler::{self, Shared, Snapshot};
use crate::theme;
use crate::ui::widgets::{self, Line, Scale};
use crate::ui::{self, Icons, Live, Toasts};
use crate::win;
use eframe::egui::{self, Key, Modifiers, RichText, vec2};
use std::sync::Arc;
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Processes,
    Performance,
    Services,
    Startup,
    Network,
    Storage,
    FileLocks,
    History,
    Alerts,
}

impl Tab {
    pub const ALL: [Tab; 9] = [
        Tab::Processes,
        Tab::Performance,
        Tab::Services,
        Tab::Startup,
        Tab::Network,
        Tab::Storage,
        Tab::FileLocks,
        Tab::History,
        Tab::Alerts,
    ];
    fn label(self) -> &'static str {
        match self {
            Tab::Processes => "Processes",
            Tab::Performance => "Performance",
            Tab::Services => "Services",
            Tab::Startup => "Startup",
            Tab::Network => "Network",
            Tab::Storage => "Storage",
            Tab::FileLocks => "File locks",
            Tab::History => "History",
            Tab::Alerts => "Alerts",
        }
    }
    fn search_hint(self) -> &'static str {
        match self {
            Tab::Processes => "Search name, PID, path…",
            Tab::Services => "Search services…",
            Tab::Startup => "Search startup apps…",
            Tab::Network => "Search process, address, port…",
            Tab::Storage => "Filter by name, e.g. .iso",
            _ => "Search…",
        }
    }
    fn has_search(self) -> bool {
        matches!(self, Tab::Processes | Tab::Services | Tab::Startup | Tab::Network | Tab::Storage)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PerfItem {
    Cpu,
    Memory,
    Disk(String),
    Net(String),
    Gpu(usize),
}

/// Cross-tab navigation requests raised by views.
pub enum Nav {
    NetworkForPid(u32),
    Process(u32),
    /// Find what is using this file or folder.
    Locks(std::path::PathBuf),
    Perf(PerfItem),
}

/// Everything a tab needs for one frame.
pub struct Cx<'a> {
    pub snap: &'a Arc<Snapshot>,
    pub shared: &'a Arc<Shared>,
    pub live: &'a Live,
    pub icons: &'a mut Icons,
    pub toasts: &'a mut Toasts,
    pub nav: &'a mut Option<Nav>,
    pub search: &'a str,
}

pub struct App {
    shared: Arc<Shared>,
    snap: Option<Arc<Snapshot>>,
    last_seq: u64,
    live: Live,
    icons: Icons,
    toasts: Toasts,
    tab: Tab,
    search: [String; 9],
    elevated: bool,
    processes: ui::processes::View,
    performance: ui::performance::View,
    services: ui::services::View,
    startup: ui::startup::View,
    network: ui::network::View,
    storage: ui::storage::View,
    locks: ui::filelocks::View,
    history: ui::history::View,
    alerts: ui::alerts::View,
    /// Alert log length when the Alerts tab was last viewed (for the badge).
    alerts_seen: usize,
    /// Last settings written to disk, to save only on change.
    saved_settings: crate::settings::Settings,
    /// Started with --minimized: keep the window hidden until eframe has
    /// finished showing it (it makes new windows visible after the first frame).
    start_hidden_frames: u32,
    /// Tab shown last frame, to release a tab's cached data when it's left.
    prev_tab: Tab,
    /// Backdrop currently applied to the window (None until the window exists).
    applied_backdrop: Option<win::glass::Backdrop>,
    #[cfg(debug_assertions)]
    selftest: Option<crate::selftest::SelfTest>,
    #[cfg(debug_assertions)]
    created: std::time::Instant,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, start_hidden: bool) -> Self {
        let settings = crate::settings::Settings::load();
        theme::install(&cc.egui_ctx, settings.appearance != win::glass::Backdrop::Solid);
        let shared = sampler::start(cc.egui_ctx.clone(), settings.clone(), !start_hidden);
        let alerts_seen = shared.alert_log.lock().unwrap().len();
        Self {
            shared,
            alerts: Default::default(),
            alerts_seen,
            saved_settings: settings,
            start_hidden_frames: if start_hidden { 30 } else { 0 },
            applied_backdrop: None,
            prev_tab: Tab::Processes,
            snap: None,
            last_seq: 0,
            live: Live::default(),
            icons: Icons::default(),
            toasts: Toasts::default(),
            tab: Tab::Processes,
            search: Default::default(),
            elevated: win::process::is_elevated(),
            processes: Default::default(),
            performance: Default::default(),
            services: Default::default(),
            startup: Default::default(),
            network: Default::default(),
            storage: Default::default(),
            locks: Default::default(),
            history: Default::default(),
            #[cfg(debug_assertions)]
            selftest: crate::selftest::SelfTest::from_env(),
            #[cfg(debug_assertions)]
            created: std::time::Instant::now(),
        }
    }

    fn search_index(&self) -> usize {
        Tab::ALL.iter().position(|t| *t == self.tab).unwrap_or(0)
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let search_id = egui::Id::unique("global-search");
        let focus_search = ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::F));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            logo(ui);
            ui.add_space(6.0);
            // Narrow window: the tabs need the room more than the title does.
            let narrow = ui.available_width() < 1200.0;
            if !narrow {
                ui.label(RichText::new("Task Manager+").size(17.0).strong());
                ui.add_space(18.0);
            }
            let unread = self.shared.alert_log.lock().unwrap().len().saturating_sub(self.alerts_seen);
            for t in Tab::ALL {
                let selected = self.tab == t;
                let label = if t == Tab::Alerts && unread > 0 && !selected {
                    format!("Alerts ({unread})")
                } else {
                    t.label().to_string()
                };
                let color = if t == Tab::Alerts && unread > 0 && !selected {
                    theme::WARN
                } else if selected {
                    theme::TEXT
                } else {
                    theme::TEXT_DIM
                };
                let text = RichText::new(label).size(14.0).color(color);
                let r = ui.add(egui::Button::new(text).frame(false).min_size(vec2(0.0, 30.0)));
                if selected {
                    let rr = r.rect;
                    ui.painter().hline(
                        rr.x_range().shrink(4.0),
                        rr.bottom() + 2.0,
                        egui::Stroke::new(2.5, theme::CPU),
                    );
                }
                if r.clicked() {
                    self.tab = t;
                }
                ui.add_space(6.0);
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if self.elevated {
                    ui.label(RichText::new("● Administrator").color(theme::OK).size(12.0))
                        .on_hover_text("Running elevated: services, other users' processes and HKLM startup entries can be managed.");
                } else if ui
                    .button(if narrow { "Run as admin" } else { "Run as administrator" })
                    .on_hover_text("Restart elevated to manage services, system processes and machine-wide startup apps")
                    .clicked()
                {
                    match win::process::relaunch_as_admin() {
                        // The elevated instance waits for this one to go away.
                        Ok(()) => win::tray::exit_app(),
                        Err(e) => self.toasts.err(e),
                    }
                }

                ui.menu_button("Settings", |ui| {
                    ui.set_min_width(260.0);
                    let mut s = self.shared.settings.lock().unwrap();
                    ui.checkbox(&mut s.close_to_tray, "Keep running in the tray when closed")
                        .on_hover_text("Closing the window hides it; history and alerts keep working. Exit from the tray icon.");
                    drop(s);
                    let mut auto = win::startup::autostart_enabled();
                    if ui
                        .checkbox(&mut auto, "Start with Windows (in the tray)")
                        .on_hover_text("Records history and watches for alerts from sign-in")
                        .changed()
                    {
                        if let Err(e) = win::startup::set_autostart(auto) {
                            self.toasts.err(format!("Startup setting: {e}"));
                        }
                    }
                    ui.separator();
                    ui.menu_button("Desktop gadgets", |ui| {
                        ui.set_min_width(220.0);
                        let mut s = self.shared.settings.lock().unwrap();
                        ui.checkbox(&mut s.gadgets.shown, RichText::new("Show gadgets").strong());
                        ui.add_enabled_ui(s.gadgets.shown, |ui| {
                            for kind in crate::gadgets::Kind::ALL {
                                ui.checkbox(&mut s.gadgets.items[kind as usize].on, kind.label());
                            }
                            ui.separator();
                            ui.checkbox(&mut s.gadgets.on_top, "Stay on top");
                            if ui.button("Reset positions").clicked() {
                                for g in &mut s.gadgets.items {
                                    g.pos = None;
                                }
                                ui.close();
                            }
                        });
                        ui.label(RichText::new("Drag to move · right-click for options").size(11.0).color(theme::TEXT_DIM));
                    });
                    ui.separator();
                    ui.label(RichText::new("Appearance").size(12.0).color(theme::TEXT_DIM));
                    {
                        let mut s = self.shared.settings.lock().unwrap();
                        for b in win::glass::Backdrop::ALL {
                            ui.radio_value(&mut s.appearance, b, b.label());
                        }
                    }
                    ui.separator();
                    if ui.button("Open data folder").clicked() {
                        let _ = win::process::reveal_in_explorer(&crate::history::path());
                        ui.close();
                    }
                    if ui.button(RichText::new("Exit Task Manager+").color(theme::DANGER)).clicked() {
                        win::tray::exit_app();
                    }
                });

                let paused = self.shared.paused.load(Ordering::Relaxed);
                if ui
                    .selectable_label(paused, if paused { "▸ Resume" } else { "‖ Pause" })
                    .on_hover_text("Freeze the display (history keeps recording)")
                    .clicked()
                {
                    self.shared.paused.store(!paused, Ordering::Relaxed);
                }

                let mut ms = self.shared.interval_ms.load(Ordering::Relaxed);
                let label = |ms: u64| match ms {
                    500 => "0.5 s",
                    1000 => "1 s",
                    2000 => "2 s",
                    5000 => "5 s",
                    _ => "?",
                };
                egui::ComboBox::from_id_salt("interval")
                    .selected_text(format!("Update: {}", label(ms)))
                    .width(110.0)
                    .show_ui(ui, |ui| {
                        for v in [500, 1000, 2000, 5000] {
                            ui.selectable_value(&mut ms, v, label(v));
                        }
                    });
                self.shared.interval_ms.store(ms, Ordering::Relaxed);
                self.shared.settings.lock().unwrap().interval_ms = ms;

                if self.tab.has_search() {
                    let idx = self.search_index();
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.search[idx])
                            .id(search_id)
                            .hint_text(self.tab.search_hint())
                            .desired_width(240.0),
                    );
                    if focus_search {
                        r.request_focus();
                    }
                    if r.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                        self.search[idx].clear();
                    }
                }
            });
        });
    }

    fn metric_cards(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
        let gap = 10.0;
        let w = ((ui.available_width() - gap * 4.0) / 5.0).max(150.0);
        let live = &self.live;
        let on_perf = self.tab == Tab::Performance;
        let current = self.performance.selected().clone();
        let sel = |kind: fn(&PerfItem) -> bool| on_perf && kind(&current);
        let mut go = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let hw = self.shared.hardware.get();
            let threads = hw.map(|h| h.logical_cores).unwrap_or(0);
            if widgets::metric_card(
                ui,
                w,
                "CPU",
                &theme::pct(s.cpu),
                &format!("{:.2} GHz · {} threads", s.cpu_mhz as f32 / 1000.0, threads),
                theme::CPU,
                &[Line { data: &live.cpu, color: theme::CPU, fill: true }],
                Scale::Percent,
                sel(|i| *i == PerfItem::Cpu),
            )
            .clicked()
            {
                go = Some(PerfItem::Cpu);
            }
            if widgets::metric_card(
                ui,
                w,
                "Memory",
                &format!("{} / {}", theme::bytes(s.mem_used), theme::bytes(s.mem_total)),
                &format!("{} in use · {} available", theme::pct(s.mem_pct()), theme::bytes(s.mem_avail)),
                theme::MEM,
                &[Line { data: &live.mem, color: theme::MEM, fill: true }],
                Scale::Percent,
                sel(|i| *i == PerfItem::Memory),
            )
            .clicked()
            {
                go = Some(PerfItem::Memory);
            }
            if widgets::metric_card(
                ui,
                w,
                "Disk",
                &theme::rate(s.disk_r + s.disk_w),
                &format!("R {} · W {}", theme::rate(s.disk_r), theme::rate(s.disk_w)),
                theme::DISK,
                &[
                    Line { data: &live.disk_r, color: theme::DISK, fill: true },
                    Line { data: &live.disk_w, color: theme::secondary(theme::DISK), fill: false },
                ],
                Scale::Auto,
                sel(|i| matches!(i, PerfItem::Disk(_))),
            )
            .clicked()
            {
                go = s.disks.first().map(|d| PerfItem::Disk(d.mount.clone()));
            }
            if widgets::metric_card(
                ui,
                w,
                "Network",
                &theme::rate(s.net_rx + s.net_tx),
                &format!("↓ {} · ↑ {}", theme::rate(s.net_rx), theme::rate(s.net_tx)),
                theme::NET,
                &[
                    Line { data: &live.net_rx, color: theme::NET, fill: true },
                    Line { data: &live.net_tx, color: theme::secondary(theme::NET), fill: false },
                ],
                Scale::Auto,
                sel(|i| matches!(i, PerfItem::Net(_))),
            )
            .clicked()
            {
                go = s.nets.iter().find(|n| n.up).or(s.nets.first()).map(|n| PerfItem::Net(n.name.clone()));
            }
            let gpu_sub = s
                .gpus
                .iter()
                .find(|g| g.usage.is_some())
                .or(s.gpus.first())
                .map(|g| match (g.used_mem, g.total_mem) {
                    (Some(u), Some(t)) => format!("{} / {} VRAM", theme::bytes(u), theme::bytes(t)),
                    _ => g.name.clone(),
                })
                .unwrap_or_else(|| "No GPU counters".into());
            if widgets::metric_card(
                ui,
                w,
                "GPU",
                &s.gpu.map(theme::pct).unwrap_or_else(|| "—".into()),
                &gpu_sub,
                theme::GPU,
                &[Line { data: &live.gpu, color: theme::GPU, fill: true }],
                Scale::Percent,
                sel(|i| matches!(i, PerfItem::Gpu(_))),
            )
            .clicked()
            {
                go = Some(PerfItem::Gpu(0));
            }
        });
        if let Some(item) = go {
            self.performance.select(item);
            self.tab = Tab::Performance;
        }
    }

    fn status_bar(&self, ui: &mut egui::Ui, s: &Snapshot) {
        ui.horizontal(|ui| {
            let apps = s.procs.iter().filter(|p| p.has_window).count();
            let txt = |t: String| RichText::new(t).size(12.0).color(theme::TEXT_DIM);
            ui.label(txt(format!("{} processes", s.procs.len())));
            ui.label(txt("·".into()));
            ui.label(txt(format!("{apps} with windows")));
            ui.label(txt("·".into()));
            ui.label(txt(format!("CPU {}", theme::pct(s.cpu))));
            ui.label(txt("·".into()));
            ui.label(txt(format!("Memory {}", theme::pct(s.mem_pct()))));
            ui.label(txt("·".into()));
            ui.label(txt(format!("Up {}", theme::duration(s.uptime))));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.shared.paused.load(Ordering::Relaxed) {
                    ui.label(RichText::new("Display paused").size(12.0).color(theme::WARN));
                }
                if let Some(h) = self.shared.hardware.get() {
                    ui.label(txt(h.host.clone()));
                }
            });
        });
    }

    fn handle_nav(&mut self, ctx: &egui::Context, nav: Nav) {
        match nav {
            Nav::NetworkForPid(pid) => {
                self.network.filter_pid(pid);
                self.tab = Tab::Network;
            }
            Nav::Process(pid) => {
                self.processes.reveal(pid);
                self.search[0].clear();
                self.tab = Tab::Processes;
            }
            Nav::Perf(item) => {
                self.performance.select(item);
                self.tab = Tab::Performance;
            }
            Nav::Locks(path) => {
                self.locks.start_scan(ctx, path);
                self.tab = Tab::FileLocks;
            }
        }
    }
}

impl eframe::App for App {
    /// Transparent in glass mode so the Windows backdrop shows through.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if theme::glass() {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            egui::Color32::from_rgb(0x12, 0x14, 0x19).to_normalized_gamma_f32()
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Gadgets first: every early return below must keep them alive.
        crate::gadgets::show_all(&ctx, &self.shared);

        // Closing hides to the tray (unless disabled); Exit lives in the tray menu.
        if ctx.input(|i| i.viewport().close_requested()) {
            let to_tray = self.shared.settings.lock().unwrap().close_to_tray;
            if to_tray {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                win::tray::hide_app();
                let mut s = self.shared.settings.lock().unwrap();
                if !s.tray_notice_shown {
                    s.tray_notice_shown = true;
                    win::tray::notify(
                        "Task Manager+ is still running",
                        "It keeps recording history and watching for alerts. Right-click the tray icon to exit.",
                        false,
                    );
                }
                return;
            }
            win::tray::exit_app();
        }
        // `visible` starts false with --minimized; the tray sets it when the user opens us.
        if self.start_hidden_frames > 0 && self.shared.visible.load(Ordering::Relaxed) {
            self.start_hidden_frames = 0;
        }
        if self.start_hidden_frames > 0 {
            self.start_hidden_frames -= 1;
            if win::tray::app_window_visible() {
                win::tray::hide_app();
            }
            if self.start_hidden_frames > 0 {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            return;
        }
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let shown = !minimized && win::tray::app_window_visible();
        self.shared.visible.store(shown, Ordering::Relaxed);

        // Persist settings changed from anywhere (menus, Alerts tab, tray).
        let current = self.shared.settings.lock().unwrap().clone();
        if current != self.saved_settings {
            current.save();
            self.saved_settings = current;
        }

        if self.shared.open_request.swap(win::tray::OPEN_NONE, Ordering::Relaxed) == win::tray::OPEN_ALERTS {
            self.tab = Tab::Alerts;
        }
        if !shown {
            return;
        }

        // Apply the Windows backdrop once the window exists, and on every change.
        let wanted = self.shared.settings.lock().unwrap().appearance;
        if self.applied_backdrop != Some(wanted)
            && let Some(hwnd) = win::tray::app_window()
        {
            let ok = win::glass::apply(hwnd, wanted);
            theme::set_glass(&ctx, ok && wanted != win::glass::Backdrop::Solid);
            if !ok {
                self.toasts.err("Glass needs Windows 11 (22H2 or later); using the solid look.");
                self.shared.settings.lock().unwrap().appearance = win::glass::Backdrop::Solid;
            }
            self.applied_backdrop = Some(if ok { wanted } else { win::glass::Backdrop::Solid });
        }
        theme::paint_glows(&ctx);
        if self.tab == Tab::Alerts {
            self.alerts_seen = self.shared.alert_log.lock().unwrap().len();
        }
        if self.tab != self.prev_tab {
            match self.prev_tab {
                Tab::Processes => self.processes.release(),
                Tab::Services => self.services.release(),
                Tab::Startup => self.startup.release(),
                Tab::Network => self.network.release(),
                Tab::FileLocks => self.locks.release(),
                Tab::History => self.history.release(),
                // Storage keeps its (small) results: scanning again takes a while.
                Tab::Performance | Tab::Storage | Tab::Alerts => {}
            }
            self.prev_tab = self.tab;
        }

        if let Some(s) = self.shared.latest()
            && s.seq != self.last_seq
        {
            #[cfg(debug_assertions)]
            if self.last_seq == 0 {
                eprintln!("first snapshot after {:?}", self.created.elapsed());
            }
            self.last_seq = s.seq;
            self.live.push(&s);
            self.snap = Some(s);
        }

        #[cfg(debug_assertions)]
        if let Some(t) = &mut self.selftest
            && self.snap.is_some()
            && let crate::selftest::Step::Show(tab, setup, first) = t.tick(&ctx)
        {
            self.tab = tab;
            if setup == 5 && t.finishing() {
                eprintln!("{}", self.processes.selftest_churn());
            }
            if first && tab == Tab::FileLocks {
                // Our own history file is held open by the sampler: a guaranteed hit.
                self.locks.start_scan(&ctx, crate::history::path());
            }
            if first && setup >= 10 {
                self.storage.selftest_setup(&ctx, setup);
            } else if first
                && setup > 0
                && let Some(snap) = &self.snap
            {
                self.processes.selftest_setup(&ctx, snap, setup);
            }
        }

        egui::Panel::top("header")
            .frame(egui::Frame::new().fill(theme::bg()).inner_margin(egui::Margin::symmetric(14, 8)))
            .show(ui, |ui| self.header(ui));

        let Some(snap) = self.snap.clone() else {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| ui.spinner());
            });
            return;
        };

        egui::Panel::top("metrics")
            .frame(egui::Frame::new().fill(theme::bg()).inner_margin(egui::Margin { left: 14, right: 14, top: 2, bottom: 10 }))
            .show(ui, |ui| self.metric_cards(ui, &snap));

        egui::Panel::bottom("status")
            .frame(egui::Frame::new().fill(theme::bg()).inner_margin(egui::Margin::symmetric(14, 5)))
            .show(ui, |ui| self.status_bar(ui, &snap));

        let mut nav = None;
        let idx = self.search_index();
        let search = self.search[idx].clone();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::panel()).inner_margin(egui::Margin::same(12)))
            .show(ui, |ui| {
                let mut cx = Cx {
                    snap: &snap,
                    shared: &self.shared,
                    live: &self.live,
                    icons: &mut self.icons,
                    toasts: &mut self.toasts,
                    nav: &mut nav,
                    search: &search,
                };
                match self.tab {
                    Tab::Processes => self.processes.ui(ui, &mut cx),
                    Tab::Performance => self.performance.ui(ui, &mut cx),
                    Tab::Services => self.services.ui(ui, &mut cx),
                    Tab::Startup => self.startup.ui(ui, &mut cx),
                    Tab::Network => self.network.ui(ui, &mut cx),
                    Tab::Storage => self.storage.ui(ui, &mut cx),
                    Tab::FileLocks => self.locks.ui(ui, &mut cx),
                    Tab::History => self.history.ui(ui, &mut cx),
                    Tab::Alerts => self.alerts.ui(ui, &mut cx),
                }
            });
        if let Some(n) = nav {
            self.handle_nav(&ctx, n);
        }
        self.toasts.show(&ctx);
    }
}

/// App mark: a pulse line on a rounded tile.
fn logo(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 7, theme::card());
    p.rect_stroke(rect, 7, egui::Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
    let l = rect.left() + 4.0;
    let w = rect.width() - 8.0;
    let y = rect.center().y + 2.0;
    let pts = [
        (0.0, 0.0),
        (0.3, 0.0),
        (0.4, -7.0),
        (0.52, 6.0),
        (0.62, -3.0),
        (0.7, 0.0),
        (1.0, 0.0),
    ]
    .map(|(x, dy)| egui::pos2(l + w * x, y + dy));
    p.add(egui::Shape::line(pts.to_vec(), egui::Stroke::new(2.0, theme::CPU)));
}
