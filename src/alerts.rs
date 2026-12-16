//! Alert rules, evaluated on the sampler thread after every snapshot so they
//! keep working while the window is hidden in the tray.

use crate::history::{data_dir, now_unix};
use crate::sampler::Snapshot;
use crate::settings::{Alerts, AutoAction};
use crate::theme;
use crate::win::process::{self, Priority};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const COOLDOWN: Duration = Duration::from_secs(30 * 60);
const LEAK_COOLDOWN: Duration = Duration::from_secs(2 * 3600);
const DISK_COOLDOWN: Duration = Duration::from_secs(24 * 3600);
const LEAK_SAMPLE_EVERY: Duration = Duration::from_secs(30);
/// Processes smaller than this aren't tracked for leaks (keeps the engine cheap).
const LEAK_MIN_BYTES: u64 = 200 << 20;
pub const LOG_KEEP: usize = 500;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Cpu,
    Memory,
    Leak,
    SystemMemory,
    Disk,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Cpu => "High CPU",
            Kind::Memory => "High memory",
            Kind::Leak => "Possible memory leak",
            Kind::SystemMemory => "System memory",
            Kind::Disk => "Low disk space",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Kind::Cpu => "cpu",
            Kind::Memory => "memory",
            Kind::Leak => "leak",
            Kind::SystemMemory => "sysmem",
            Kind::Disk => "disk",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "cpu" => Kind::Cpu,
            "memory" => Kind::Memory,
            "leak" => Kind::Leak,
            "sysmem" => Kind::SystemMemory,
            "disk" => Kind::Disk,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Alert {
    pub ts: i64,
    pub kind: Kind,
    /// Process name, disk, or "System".
    pub subject: String,
    pub pid: Option<u32>,
    pub detail: String,
    pub action: String,
}

pub fn log_path() -> PathBuf {
    data_dir().join("alerts.log")
}

/// Read the most recent alerts from the log file (tab-separated lines).
pub fn load_log() -> VecDeque<Alert> {
    let text = std::fs::read_to_string(log_path()).unwrap_or_default();
    let mut out: VecDeque<Alert> = text
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 6 {
                return None;
            }
            Some(Alert {
                ts: f[0].parse().ok()?,
                kind: Kind::parse(f[1])?,
                subject: f[2].to_string(),
                pid: f[3].parse().ok(),
                detail: f[4].to_string(),
                action: f[5].to_string(),
            })
        })
        .collect();
    while out.len() > LOG_KEEP {
        out.pop_front();
    }
    out
}

fn append_log(a: &Alert) {
    let _ = std::fs::create_dir_all(data_dir());
    // Keep the file bounded: rewrite it with the newest half when it gets big.
    if std::fs::metadata(log_path()).map(|m| m.len() > 512 * 1024).unwrap_or(false) {
        let keep = load_log();
        let mut text = String::new();
        for a in keep.iter().skip(keep.len() / 2) {
            text.push_str(&line(a));
        }
        let _ = std::fs::write(log_path(), text);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path()) {
        let _ = f.write_all(line(a).as_bytes());
    }
}

fn line(a: &Alert) -> String {
    let clean = |s: &str| s.replace(['\t', '\n'], " ");
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\n",
        a.ts,
        a.kind.key(),
        clean(&a.subject),
        a.pid.map(|p| p.to_string()).unwrap_or_default(),
        clean(&a.detail),
        clean(&a.action)
    )
}

#[derive(Default)]
pub struct Engine {
    /// When each process first went above the CPU threshold.
    cpu_since: HashMap<u32, Instant>,
    sys_mem_since: Option<Instant>,
    /// Memory samples per pid for leak detection.
    mem_samples: HashMap<u32, VecDeque<(Instant, u64)>>,
    last_leak_sample: Option<Instant>,
    fired: HashMap<(Kind, String), Instant>,
}

impl Engine {
    fn cooled(&mut self, kind: Kind, key: &str, cooldown: Duration) -> bool {
        let k = (kind, key.to_string());
        match self.fired.get(&k) {
            Some(t) if t.elapsed() < cooldown => false,
            _ => {
                self.fired.insert(k, Instant::now());
                true
            }
        }
    }

    pub fn evaluate(&mut self, s: &Snapshot, cfg: &Alerts) -> Vec<Alert> {
        let mut out = Vec::new();
        if !cfg.enabled {
            self.cpu_since.clear();
            self.sys_mem_since = None;
            return out;
        }
        let now = Instant::now();
        let own = std::process::id();
        let procs = s.procs.iter().filter(|p| p.pid > 4 && p.pid != own && !cfg.excluded(&p.name));

        // --- sustained per-process CPU
        if cfg.cpu_on {
            let need = Duration::from_secs_f32(cfg.cpu_minutes.max(0.1) * 60.0);
            let mut alive = Vec::new();
            for p in procs.clone() {
                alive.push(p.pid);
                if p.cpu >= cfg.cpu_pct {
                    let since = *self.cpu_since.entry(p.pid).or_insert(now);
                    if now - since >= need && self.cooled(Kind::Cpu, &p.pid.to_string(), COOLDOWN) {
                        let action = apply(cfg.cpu_action, p.pid);
                        out.push(Alert {
                            ts: now_unix(),
                            kind: Kind::Cpu,
                            subject: p.name.clone(),
                            pid: Some(p.pid),
                            detail: format!(
                                "Using {} of total CPU for over {}",
                                theme::pct(p.cpu),
                                minutes(cfg.cpu_minutes)
                            ),
                            action,
                        });
                    }
                } else if p.cpu < cfg.cpu_pct * 0.8 {
                    // a little hysteresis so a process hovering at the line doesn't reset constantly
                    self.cpu_since.remove(&p.pid);
                }
            }
            self.cpu_since.retain(|pid, _| alive.contains(pid));
        }

        // --- per-process memory ceiling
        if cfg.mem_on {
            let limit = (cfg.mem_gb as f64 * (1u64 << 30) as f64) as u64;
            for p in procs.clone().filter(|p| p.mem >= limit) {
                if self.cooled(Kind::Memory, &p.pid.to_string(), COOLDOWN) {
                    out.push(Alert {
                        ts: now_unix(),
                        kind: Kind::Memory,
                        subject: p.name.clone(),
                        pid: Some(p.pid),
                        detail: format!("Using {} of memory", theme::bytes(p.mem)),
                        action: "Notified".into(),
                    });
                }
            }
        }

        // --- leaks: memory that keeps climbing over the window
        if cfg.leak_on && self.last_leak_sample.is_none_or(|t| t.elapsed() >= LEAK_SAMPLE_EVERY) {
            self.last_leak_sample = Some(now);
            let window = Duration::from_secs_f32(cfg.leak_minutes.max(1.0) * 60.0);
            let growth = (cfg.leak_gb as f64 * (1u64 << 30) as f64) as u64;
            let mut alive = Vec::new();
            for p in procs.clone() {
                alive.push(p.pid);
                if p.mem < LEAK_MIN_BYTES && !self.mem_samples.contains_key(&p.pid) {
                    continue;
                }
                let q = self.mem_samples.entry(p.pid).or_default();
                q.push_back((now, p.mem));
                while q.front().is_some_and(|(t, _)| now - *t > window + LEAK_SAMPLE_EVERY) {
                    q.pop_front();
                }
                let (Some(first), Some(last)) = (q.front(), q.back()) else { continue };
                let covered = last.0 - first.0 >= window.mul_f32(0.95);
                let grew = last.1.saturating_sub(first.1) >= growth;
                // Mostly monotonic: at least 80% of steps don't go down.
                let steps = q.len().saturating_sub(1).max(1);
                let ups = q.iter().zip(q.iter().skip(1)).filter(|(a, b)| b.1 >= a.1).count();
                if covered && grew && ups * 10 >= steps * 8 {
                    let (from, to) = (first.1, last.1);
                    if self.cooled(Kind::Leak, &p.pid.to_string(), LEAK_COOLDOWN) {
                        out.push(Alert {
                            ts: now_unix(),
                            kind: Kind::Leak,
                            subject: p.name.clone(),
                            pid: Some(p.pid),
                            detail: format!(
                                "Memory grew steadily from {} to {} in {}",
                                theme::bytes(from),
                                theme::bytes(to),
                                minutes(cfg.leak_minutes)
                            ),
                            action: "Notified".into(),
                        });
                    }
                }
            }
            self.mem_samples.retain(|pid, _| alive.contains(pid));
        }

        // --- whole-system memory pressure
        if cfg.sys_mem_on {
            if s.mem_pct() >= cfg.sys_mem_pct {
                let since = *self.sys_mem_since.get_or_insert(now);
                if now - since >= Duration::from_secs_f32(cfg.sys_mem_minutes.max(0.1) * 60.0)
                    && self.cooled(Kind::SystemMemory, "system", COOLDOWN)
                {
                    let top = s.procs.iter().max_by_key(|p| p.mem);
                    out.push(Alert {
                        ts: now_unix(),
                        kind: Kind::SystemMemory,
                        subject: "System".into(),
                        pid: None,
                        detail: format!(
                            "Memory {} full ({} of {}){}",
                            theme::pct(s.mem_pct()),
                            theme::bytes(s.mem_used),
                            theme::bytes(s.mem_total),
                            top.map(|p| format!(". Largest: {} ({})", p.name, theme::bytes(p.mem))).unwrap_or_default()
                        ),
                        action: "Notified".into(),
                    });
                }
            } else {
                self.sys_mem_since = None;
            }
        }

        // --- low free space on fixed disks
        if cfg.disk_on {
            for d in s.disks.iter().filter(|d| !d.removable && d.total > 0) {
                let free = d.avail as f32 / d.total as f32 * 100.0;
                if free < cfg.disk_free_pct && self.cooled(Kind::Disk, &d.mount, DISK_COOLDOWN) {
                    out.push(Alert {
                        ts: now_unix(),
                        kind: Kind::Disk,
                        subject: d.mount.trim_end_matches('\\').to_string(),
                        pid: None,
                        detail: format!("Only {} free ({:.0}%)", theme::bytes(d.avail), free),
                        action: "Notified".into(),
                    });
                }
            }
        }

        for a in &out {
            append_log(a);
        }
        out
    }
}

fn minutes(m: f32) -> String {
    if m < 1.0 {
        format!("{:.0} s", m * 60.0)
    } else if m.fract() == 0.0 {
        format!("{m:.0} min")
    } else {
        format!("{m:.1} min")
    }
}

fn apply(action: AutoAction, pid: u32) -> String {
    match action {
        AutoAction::None => "Notified".into(),
        AutoAction::LowerPriority => match process::set_priority(pid, Priority::BelowNormal) {
            Ok(()) => "Priority lowered to Below normal".into(),
            Err(e) => format!("Could not lower priority: {e}"),
        },
        AutoAction::Efficiency => match process::set_efficiency(pid, true) {
            Ok(()) => "Efficiency mode turned on".into(),
            Err(e) => format!("Could not enable efficiency mode: {e}"),
        },
    }
}
