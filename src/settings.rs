//! User settings, stored as simple `key = value` lines in
//! %LOCALAPPDATA%\TaskManagerPlus\settings.ini.

use crate::history::data_dir;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AutoAction {
    None,
    LowerPriority,
    Efficiency,
}

impl AutoAction {
    pub const ALL: [AutoAction; 3] = [AutoAction::None, AutoAction::LowerPriority, AutoAction::Efficiency];
    pub fn label(self) -> &'static str {
        match self {
            AutoAction::None => "Notify only",
            AutoAction::LowerPriority => "Notify + lower priority",
            AutoAction::Efficiency => "Notify + efficiency mode",
        }
    }
    fn key(self) -> &'static str {
        match self {
            AutoAction::None => "none",
            AutoAction::LowerPriority => "lower_priority",
            AutoAction::Efficiency => "efficiency",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "lower_priority" => AutoAction::LowerPriority,
            "efficiency" => AutoAction::Efficiency,
            _ => AutoAction::None,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Alerts {
    pub enabled: bool,
    pub notify: bool,
    /// A single process above this share of total CPU…
    pub cpu_on: bool,
    pub cpu_pct: f32,
    /// …for at least this long.
    pub cpu_minutes: f32,
    pub cpu_action: AutoAction,
    pub mem_on: bool,
    pub mem_gb: f32,
    /// A process whose memory keeps growing by this much…
    pub leak_on: bool,
    pub leak_gb: f32,
    /// …over this window.
    pub leak_minutes: f32,
    pub sys_mem_on: bool,
    pub sys_mem_pct: f32,
    pub sys_mem_minutes: f32,
    pub disk_on: bool,
    pub disk_free_pct: f32,
    /// Comma-separated process names never alerted on.
    pub exclusions: String,
}

impl Default for Alerts {
    fn default() -> Self {
        Self {
            enabled: true,
            notify: true,
            cpu_on: true,
            cpu_pct: 30.0,
            cpu_minutes: 2.0,
            cpu_action: AutoAction::None,
            mem_on: true,
            mem_gb: 4.0,
            leak_on: true,
            leak_gb: 1.0,
            leak_minutes: 30.0,
            sys_mem_on: true,
            sys_mem_pct: 90.0,
            sys_mem_minutes: 2.0,
            disk_on: true,
            disk_free_pct: 10.0,
            exclusions: String::new(),
        }
    }
}

impl Alerts {
    pub fn excluded(&self, name: &str) -> bool {
        self.exclusions.split(',').map(str::trim).any(|e| !e.is_empty() && e.eq_ignore_ascii_case(name))
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    /// Closing the window keeps the app running in the notification area.
    pub close_to_tray: bool,
    /// The one-time "still running in the tray" notice has been shown.
    pub tray_notice_shown: bool,
    pub interval_ms: u64,
    pub appearance: crate::win::glass::Backdrop,
    pub alerts: Alerts,
    pub gadgets: Gadgets,
}

#[derive(Clone, PartialEq, Debug)]
pub struct GadgetCfg {
    pub on: bool,
    /// Last screen position (top-left, points); None = place automatically.
    pub pos: Option<[f32; 2]>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Gadgets {
    /// Master switch: gadgets are on the desktop.
    pub shown: bool,
    pub on_top: bool,
    /// Indexed by `gadgets::Kind as usize`.
    pub items: Vec<GadgetCfg>,
}

impl Default for Gadgets {
    fn default() -> Self {
        let on = |b: bool| GadgetCfg { on: b, pos: None };
        // Overview and CPU are pre-selected for when the user first turns gadgets on.
        Self { shown: false, on_top: true, items: vec![on(true), on(true), on(false), on(false), on(false), on(false)] }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            tray_notice_shown: false,
            interval_ms: 1000,
            appearance: crate::win::glass::Backdrop::Acrylic,
            alerts: Alerts::default(),
            gadgets: Gadgets::default(),
        }
    }
}

fn path() -> PathBuf {
    data_dir().join("settings.ini")
}

impl Settings {
    pub fn load() -> Self {
        let mut s = Settings::default();
        let Ok(text) = std::fs::read_to_string(path()) else { return s };
        let kv: HashMap<&str, &str> = text
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.trim(), v.trim()))
            .collect();
        let b = |k: &str, d: bool| kv.get(k).map(|v| *v == "true").unwrap_or(d);
        let f = |k: &str, d: f32| kv.get(k).and_then(|v| v.parse().ok()).unwrap_or(d);
        let a = &mut s.alerts;
        s.close_to_tray = b("close_to_tray", s.close_to_tray);
        s.tray_notice_shown = b("tray_notice_shown", s.tray_notice_shown);
        s.interval_ms = kv.get("interval_ms").and_then(|v| v.parse().ok()).unwrap_or(s.interval_ms);
        if let Some(v) = kv.get("appearance") {
            s.appearance = crate::win::glass::Backdrop::parse(v);
        }
        a.enabled = b("alerts.enabled", a.enabled);
        a.notify = b("alerts.notify", a.notify);
        a.cpu_on = b("alerts.cpu_on", a.cpu_on);
        a.cpu_pct = f("alerts.cpu_pct", a.cpu_pct);
        a.cpu_minutes = f("alerts.cpu_minutes", a.cpu_minutes);
        a.cpu_action = kv.get("alerts.cpu_action").map(|v| AutoAction::parse(v)).unwrap_or(a.cpu_action);
        a.mem_on = b("alerts.mem_on", a.mem_on);
        a.mem_gb = f("alerts.mem_gb", a.mem_gb);
        a.leak_on = b("alerts.leak_on", a.leak_on);
        a.leak_gb = f("alerts.leak_gb", a.leak_gb);
        a.leak_minutes = f("alerts.leak_minutes", a.leak_minutes);
        a.sys_mem_on = b("alerts.sys_mem_on", a.sys_mem_on);
        a.sys_mem_pct = f("alerts.sys_mem_pct", a.sys_mem_pct);
        a.sys_mem_minutes = f("alerts.sys_mem_minutes", a.sys_mem_minutes);
        a.disk_on = b("alerts.disk_on", a.disk_on);
        a.disk_free_pct = f("alerts.disk_free_pct", a.disk_free_pct);
        a.exclusions = kv.get("alerts.exclusions").map(|v| v.to_string()).unwrap_or_default();
        let g = &mut s.gadgets;
        g.shown = b("gadgets.shown", g.shown);
        g.on_top = b("gadgets.on_top", g.on_top);
        for (i, key) in crate::gadgets::KEYS.iter().enumerate() {
            if let Some(v) = kv.get(format!("gadget.{key}").as_str()) {
                let parts: Vec<&str> = v.split(',').map(str::trim).collect();
                let item = &mut g.items[i];
                item.on = parts.first() == Some(&"true");
                if let (Some(x), Some(y)) = (parts.get(1).and_then(|x| x.parse().ok()), parts.get(2).and_then(|y| y.parse().ok())) {
                    item.pos = Some([x, y]);
                }
            }
        }
        s
    }

    pub fn save(&self) {
        let a = &self.alerts;
        let text = format!(
            "# Task Manager+ settings\n\
             close_to_tray = {}\ntray_notice_shown = {}\ninterval_ms = {}\nappearance = {}\n\
             alerts.enabled = {}\nalerts.notify = {}\n\
             alerts.cpu_on = {}\nalerts.cpu_pct = {}\nalerts.cpu_minutes = {}\nalerts.cpu_action = {}\n\
             alerts.mem_on = {}\nalerts.mem_gb = {}\n\
             alerts.leak_on = {}\nalerts.leak_gb = {}\nalerts.leak_minutes = {}\n\
             alerts.sys_mem_on = {}\nalerts.sys_mem_pct = {}\nalerts.sys_mem_minutes = {}\n\
             alerts.disk_on = {}\nalerts.disk_free_pct = {}\nalerts.exclusions = {}\n",
            self.close_to_tray,
            self.tray_notice_shown,
            self.interval_ms,
            self.appearance.key(),
            a.enabled,
            a.notify,
            a.cpu_on,
            a.cpu_pct,
            a.cpu_minutes,
            a.cpu_action.key(),
            a.mem_on,
            a.mem_gb,
            a.leak_on,
            a.leak_gb,
            a.leak_minutes,
            a.sys_mem_on,
            a.sys_mem_pct,
            a.sys_mem_minutes,
            a.disk_on,
            a.disk_free_pct,
            a.exclusions.replace('\n', " "),
        );
        let mut text = text;
        text.push_str(&format!("gadgets.shown = {}\ngadgets.on_top = {}\n", self.gadgets.shown, self.gadgets.on_top));
        for (i, key) in crate::gadgets::KEYS.iter().enumerate() {
            let g = &self.gadgets.items[i];
            match g.pos {
                Some([x, y]) => text.push_str(&format!("gadget.{key} = {},{x:.0},{y:.0}\n", g.on)),
                None => text.push_str(&format!("gadget.{key} = {}\n", g.on)),
            }
        }
        let _ = std::fs::create_dir_all(data_dir());
        let p = path();
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}
