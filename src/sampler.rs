//! Background sampling thread. Owns all `sysinfo` state, publishes immutable
//! snapshots for the UI, writes history, and loads exe metadata lazily.

use crate::alerts::{self, Alert};
use crate::history::{self, Field};
use crate::settings::Settings;
use crate::win::trust::{self, Signature};
use crate::win::exemeta::{self, ExeMeta};
use crate::win::process::pids_with_windows;
use eframe::egui;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use sysinfo::{
    CpuRefreshKind, DiskKind, DiskRefreshKind, Disks, Gpus, InterfaceOperationalState, MemoryRefreshKind, Networks,
    ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind,
};

#[derive(Clone, Debug)]
pub struct ProcInfo {
    pub pid: u32,
    pub ppid: Option<u32>,
    pub name: String,
    pub exe: Option<PathBuf>,
    pub cmd: String,
    /// Share of the whole machine, 0–100.
    pub cpu: f32,
    pub mem: u64,
    pub vmem: u64,
    pub disk_r: f64,
    pub disk_w: f64,
    pub gpu: f32,
    pub gpu_mem: u64,
    pub has_window: bool,
    pub start_time: u64,
    pub run_time: u64,
    pub status: String,
    /// Efficiency mode (EcoQoS) is on. Only sampled while the window is visible.
    pub eco: bool,
}

#[derive(Clone, Debug)]
pub struct DiskStat {
    pub name: String,
    pub mount: String,
    pub fs: String,
    pub kind: String,
    pub total: u64,
    pub avail: u64,
    pub read_bps: f64,
    pub write_bps: f64,
    pub removable: bool,
}

#[derive(Clone, Debug)]
pub struct NetStat {
    pub name: String,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub total_rx: u64,
    pub total_tx: u64,
    pub mac: String,
    pub ips: Vec<String>,
    pub link_bps: Option<u64>,
    pub up: bool,
}

#[derive(Clone, Debug)]
pub struct GpuStat {
    pub name: String,
    pub usage: Option<f32>,
    pub used_mem: Option<u64>,
    pub total_mem: Option<u64>,
}

#[derive(Clone, Debug)]
#[cfg_attr(test, derive(Default))]
pub struct Snapshot {
    pub seq: u64,
    pub cpu: f32,
    pub cores: Vec<f32>,
    pub cpu_mhz: u64,
    pub mem_used: u64,
    pub mem_total: u64,
    pub mem_avail: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub disk_r: f64,
    pub disk_w: f64,
    pub net_rx: f64,
    pub net_tx: f64,
    pub gpu: Option<f32>,
    pub disks: Vec<DiskStat>,
    pub nets: Vec<NetStat>,
    pub gpus: Vec<GpuStat>,
    pub procs: Vec<ProcInfo>,
    pub uptime: u64,
}

impl Snapshot {
    pub fn mem_pct(&self) -> f32 {
        if self.mem_total == 0 { 0.0 } else { self.mem_used as f32 / self.mem_total as f32 * 100.0 }
    }
    pub fn proc(&self, pid: u32) -> Option<&ProcInfo> {
        self.procs.iter().find(|p| p.pid == pid)
    }
}

/// Machine facts that don't change while running.
#[derive(Clone, Debug, Default)]
pub struct Hardware {
    pub host: String,
    pub os: String,
    pub cpu_brand: String,
    pub physical_cores: Option<usize>,
    pub logical_cores: usize,
    pub board: Option<String>,
    pub board_vendor: Option<String>,
    pub product: Option<String>,
}

#[cfg_attr(test, derive(Default))]
pub struct Shared {
    latest: Mutex<Option<Arc<Snapshot>>>,
    pub interval_ms: AtomicU64,
    pub paused: AtomicBool,
    pub hardware: OnceLock<Hardware>,
    meta: Mutex<HashMap<PathBuf, Arc<ExeMeta>>>,
    meta_requested: Mutex<HashSet<PathBuf>>,
    meta_tx: Mutex<Option<Sender<PathBuf>>>,
    /// The main window is on screen (not hidden in the tray, not minimised).
    pub visible: AtomicBool,
    /// Set by the tray to ask the UI to open a tab (see `win::tray::OPEN_*`).
    pub open_request: AtomicU8,
    pub settings: Mutex<Settings>,
    pub alert_log: Mutex<VecDeque<Alert>>,
    sigs: Mutex<HashMap<PathBuf, Signature>>,
    sig_requested: Mutex<HashSet<PathBuf>>,
    sig_tx: Mutex<Option<Sender<PathBuf>>>,
    /// Open gadget windows, repainted after every sample (even when the main window is hidden).
    pub gadget_viewports: Mutex<Vec<egui::ViewportId>>,
}

impl Shared {
    pub fn latest(&self) -> Option<Arc<Snapshot>> {
        self.latest.lock().unwrap().clone()
    }

    /// Metadata for an exe, requesting a background load if we don't have it yet.
    pub fn meta(&self, path: &PathBuf) -> Option<Arc<ExeMeta>> {
        if let Some(m) = self.meta.lock().unwrap().get(path) {
            return Some(m.clone());
        }
        self.request_meta(path);
        None
    }

    /// Authenticode status for an exe, verified lazily on a low-priority thread.
    pub fn signature(&self, path: &PathBuf) -> Option<Signature> {
        if let Some(s) = self.sigs.lock().unwrap().get(path) {
            return Some(s.clone());
        }
        if self.sig_requested.lock().unwrap().insert(path.clone())
            && let Some(tx) = &*self.sig_tx.lock().unwrap()
        {
            let _ = tx.send(path.clone());
        }
        None
    }

    pub fn request_meta(&self, path: &PathBuf) {
        if self.meta_requested.lock().unwrap().insert(path.clone())
            && let Some(tx) = &*self.meta_tx.lock().unwrap()
        {
            let _ = tx.send(path.clone());
        }
    }
}

pub fn start(ctx: egui::Context, settings: Settings, visible: bool) -> Arc<Shared> {
    let shared = Arc::new(Shared {
        latest: Mutex::new(None),
        interval_ms: AtomicU64::new(settings.interval_ms),
        paused: AtomicBool::new(false),
        hardware: OnceLock::new(),
        meta: Mutex::new(HashMap::new()),
        meta_requested: Mutex::new(HashSet::new()),
        meta_tx: Mutex::new(None),
        visible: AtomicBool::new(visible),
        open_request: AtomicU8::new(0),
        settings: Mutex::new(settings),
        alert_log: Mutex::new(alerts::load_log()),
        sigs: Mutex::new(HashMap::new()),
        sig_requested: Mutex::new(HashSet::new()),
        sig_tx: Mutex::new(None),
        gadget_viewports: Mutex::new(Vec::new()),
    });
    crate::win::tray::start(shared.clone(), ctx.clone());

    let (stx, srx) = channel::<PathBuf>();
    *shared.sig_tx.lock().unwrap() = Some(stx);
    {
        let shared = shared.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("signatures".into())
            .spawn(move || sig_loop(srx, shared, ctx))
            .expect("spawn signature thread");
    }

    let (tx, rx) = channel::<PathBuf>();
    *shared.meta_tx.lock().unwrap() = Some(tx);
    {
        let shared = shared.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("exe-meta".into())
            .spawn(move || meta_loop(rx, shared, ctx))
            .expect("spawn meta thread");
    }
    {
        let shared = shared.clone();
        std::thread::Builder::new()
            .name("sampler".into())
            .spawn(move || sample_loop(shared, ctx))
            .expect("spawn sampler thread");
    }
    shared
}

fn meta_loop(rx: Receiver<PathBuf>, shared: Arc<Shared>, ctx: egui::Context) {
    // Block for the first path of a burst, then drain the rest, repainting in batches.
    while let Ok(first) = rx.recv() {
        let mut next = Some(first);
        let mut since_repaint = 0;
        while let Some(path) = next {
            let m = Arc::new(exemeta::load(&path));
            shared.meta.lock().unwrap().insert(path, m);
            since_repaint += 1;
            if since_repaint >= 16 {
                ctx.request_repaint();
                since_repaint = 0;
            }
            next = rx.try_recv().ok();
        }
        ctx.request_repaint();
    }
}

fn sig_loop(rx: Receiver<PathBuf>, shared: Arc<Shared>, ctx: egui::Context) {
    // Background mode lowers this thread's CPU *and* I/O priority: verifying
    // signatures reads whole executables and must not compete with the user.
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
    while let Ok(path) = rx.recv() {
        let sig = trust::check(&path);
        shared.sigs.lock().unwrap().insert(path, sig);
        ctx.request_repaint();
    }
}

/// What sysinfo is still used for per process. CPU, memory and I/O come from
/// `win::procstat`, which also covers processes we aren't allowed to open.
fn proc_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
        .with_exe(UpdateKind::OnlyIfNotSet)
        .with_cmd(UpdateKind::OnlyIfNotSet)
        .with_gpu_usage()
        .with_gpu_memory()
}

fn sample_loop(shared: Arc<Shared>, ctx: egui::Context) {
    let Ok(mut sys) = System::new() else { return };
    sys.refresh_cpu_all();
    sys.refresh_memory();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, proc_kind());
    let mut networks = Networks::new_with_refreshed_list().ok();
    let disk_kind = DiskRefreshKind::everything();
    let mut disks = Disks::new_with_refreshed_list_specifics(disk_kind).ok();
    let mut gpus = Gpus::new_with_refreshed_list().ok();

    let _ = shared.hardware.set(hardware(&sys));
    let mut history = history::Writer::open();
    let mut engine = alerts::Engine::default();
    let mut last_tooltip = Instant::now() - Duration::from_secs(60);
    // While hidden, give resident pages back to Windows shortly after hiding
    // and then once a minute (sampling slowly re-touches a little memory).
    let mut hidden_since: Option<Instant> = None;
    let mut last_trim: Option<Instant> = None;
    let mut seq = 0u64;
    let mut last = Instant::now();
    let mut stats = crate::win::procstat::Reader::new(sys.cpus().len());
    stats.sample(); // baseline, so the first tick already has rates

    loop {
        // The first tick only needs a short CPU delta, so the UI fills in quickly.
        let visible = shared.visible.load(Ordering::Relaxed);
        let interval = if seq == 0 {
            Duration::from_millis(250)
        } else if !visible {
            // In the tray only history and alerts need data: sample less often.
            Duration::from_millis(shared.interval_ms.load(Ordering::Relaxed).max(2000))
        } else {
            Duration::from_millis(shared.interval_ms.load(Ordering::Relaxed).max(250))
        };
        let deadline = last + interval;
        let now = Instant::now();
        if deadline > now {
            std::thread::sleep(deadline - now);
        }
        // History keeps recording while the view is paused; only the UI freezes.
        let paused = shared.paused.load(Ordering::Relaxed);
        let elapsed = last.elapsed().as_secs_f64().max(0.001);
        last = Instant::now();

        sys.refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage().with_frequency());
        sys.refresh_memory_specifics(MemoryRefreshKind::everything());
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, proc_kind());
        if let Some(n) = &mut networks {
            n.refresh(true);
        }
        if let Some(d) = &mut disks {
            d.refresh_specifics(true, disk_kind);
        }
        if let Some(g) = &mut gpus {
            g.refresh(true);
        }

        let visible = shared.visible.load(Ordering::Relaxed);
        // Window ownership and efficiency mode only matter for the on-screen table.
        let windows = if visible { pids_with_windows() } else { HashSet::new() };
        // Windows' own list is the source of truth for which processes exist and
        // what they use; sysinfo adds paths, command lines and GPU where it can.
        let now_unix = history::now_unix().max(0) as u64;
        let procs: Vec<ProcInfo> = stats
            .sample()
            .into_iter()
            .map(|(pid, st)| {
                let p = sys.process(sysinfo::Pid::from_u32(pid));
                ProcInfo {
                    pid,
                    ppid: (st.ppid != 0).then_some(st.ppid),
                    name: if st.name.is_empty() { format!("PID {pid}") } else { st.name },
                    exe: p.and_then(|p| p.exe()).map(|e| e.to_path_buf()),
                    cmd: p
                        .map(|p| p.cmd().iter().map(|s| s.to_string_lossy()).collect::<Vec<_>>().join(" "))
                        .unwrap_or_default(),
                    cpu: st.cpu,
                    mem: st.mem,
                    vmem: st.vmem,
                    disk_r: st.read_bps,
                    disk_w: st.write_bps,
                    gpu: p.and_then(|p| p.gpu_usage()).unwrap_or(0.0),
                    gpu_mem: p.and_then(|p| p.gpu_memory()).unwrap_or(0),
                    has_window: windows.contains(&pid),
                    start_time: st.start_time,
                    run_time: if st.start_time > 0 { now_unix.saturating_sub(st.start_time) } else { 0 },
                    status: p.map(|p| p.status().to_string()).unwrap_or_default(),
                    eco: visible && crate::win::process::efficiency(pid).unwrap_or(false),
                }
            })
            .collect();

        if visible {
            for p in &procs {
                if let Some(exe) = &p.exe {
                    shared.request_meta(exe);
                }
            }
        }

        let disk_stats: Vec<DiskStat> = disks
            .as_ref()
            .map(|ds| {
                ds
                    .iter()
                    .map(|d| {
                        let u = d.usage();
                        DiskStat {
                            name: d.name().to_string_lossy().to_string(),
                            mount: d.mount_point().display().to_string(),
                            fs: d.file_system().to_string_lossy().to_string(),
                            kind: match d.kind() {
                                DiskKind::SSD => "SSD".into(),
                                DiskKind::HDD => "HDD".into(),
                                _ => "Disk".into(),
                            },
                            total: d.total_space(),
                            avail: d.available_space(),
                            read_bps: u.read_bytes as f64 / elapsed,
                            write_bps: u.written_bytes as f64 / elapsed,
                            removable: d.is_removable(),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        let net_stats: Vec<NetStat> = networks
            .as_ref()
            .map(|ns| {
                let mut v: Vec<NetStat> = ns
                    .iter()
                    .filter(|(name, _)| !name.to_string_lossy().to_lowercase().contains("loopback"))
                    .map(|(name, d)| NetStat {
                        name: name.to_string_lossy().to_string(),
                        rx_bps: d.received() as f64 / elapsed,
                        tx_bps: d.transmitted() as f64 / elapsed,
                        total_rx: d.total_received(),
                        total_tx: d.total_transmitted(),
                        mac: d.mac_address().to_string(),
                        ips: d.ip_networks().iter().map(|ip| ip.addr.to_string()).collect(),
                        link_bps: d.receive_link_speed().or(d.transmit_link_speed()),
                        up: d.operational_state() == InterfaceOperationalState::Up,
                    })
                    .collect();
                v.sort_by(|a, b| (b.total_rx + b.total_tx).cmp(&(a.total_rx + a.total_tx)));
                v
            })
            .unwrap_or_default();

        let gpu_stats: Vec<GpuStat> = gpus
            .as_ref()
            .map(|gs| {
                gs.iter()
                    .map(|g| GpuStat {
                        name: g.model().or(g.vendor()).unwrap_or("GPU").to_string(),
                        usage: g.usage(),
                        used_mem: g.used_memory(),
                        total_mem: g.total_memory(),
                    })
                    .collect()
            })
            .unwrap_or_default();

        let gpu = gpu_stats.iter().filter_map(|g| g.usage).reduce(f32::max);
        let cores: Vec<f32> = sys.cpus().iter().map(|c| c.usage()).collect();
        let cpu_mhz = sys.cpus().iter().map(|c| c.frequency()).max().unwrap_or(0);

        seq += 1;
        let snap = Snapshot {
            seq,
            cpu: sys.global_cpu_usage(),
            cores,
            cpu_mhz,
            mem_used: sys.used_memory(),
            mem_total: sys.total_memory(),
            mem_avail: sys.available_memory(),
            swap_used: sys.used_swap(),
            swap_total: sys.total_swap(),
            disk_r: disk_stats.iter().map(|d| d.read_bps).sum(),
            disk_w: disk_stats.iter().map(|d| d.write_bps).sum(),
            net_rx: net_stats.iter().map(|n| n.rx_bps).sum(),
            net_tx: net_stats.iter().map(|n| n.tx_bps).sum(),
            gpu,
            disks: disk_stats,
            nets: net_stats,
            gpus: gpu_stats,
            procs,
            uptime: System::uptime().unwrap_or(0),
        };

        let mut rec = [0f32; history::FIELDS];
        rec[Field::Cpu as usize] = snap.cpu;
        rec[Field::MemPct as usize] = snap.mem_pct();
        rec[Field::MemUsedGb as usize] = snap.mem_used as f32 / (1u64 << 30) as f32;
        rec[Field::DiskRead as usize] = snap.disk_r as f32;
        rec[Field::DiskWrite as usize] = snap.disk_w as f32;
        rec[Field::NetRx as usize] = snap.net_rx as f32;
        rec[Field::NetTx as usize] = snap.net_tx as f32;
        rec[Field::Gpu as usize] = snap.gpu.unwrap_or(0.0);
        history.push(rec, &snap.procs);

        // Alerts run whether or not the window is visible.
        let cfg = shared.settings.lock().unwrap().alerts.clone();
        let fired = engine.evaluate(&snap, &cfg);
        if !fired.is_empty() {
            let mut log = shared.alert_log.lock().unwrap();
            for a in &fired {
                if cfg.notify {
                    let title = format!("{}: {}", a.kind.label(), a.subject);
                    let body = if a.action == "Notified" { a.detail.clone() } else { format!("{}. {}.", a.detail, a.action) };
                    crate::win::tray::notify(&title, &body, true);
                }
                log.push_back(a.clone());
            }
            while log.len() > alerts::LOG_KEEP {
                log.pop_front();
            }
        }

        if last_tooltip.elapsed() >= Duration::from_secs(2) {
            last_tooltip = Instant::now();
            crate::win::tray::set_tooltip(&format!(
                "Task Manager+\nCPU {} · Memory {}{}",
                crate::theme::pct(snap.cpu),
                crate::theme::pct(snap.mem_pct()),
                snap.gpu.map(|g| format!(" · GPU {}", crate::theme::pct(g))).unwrap_or_default()
            ));
        }

        if !paused || !visible {
            *shared.latest.lock().unwrap() = Some(Arc::new(snap));
        }
        if visible && (!paused || !fired.is_empty()) {
            ctx.request_repaint();
        }
        for id in shared.gadget_viewports.lock().unwrap().iter() {
            ctx.request_repaint_of(*id);
        }

        if visible {
            hidden_since = None;
            last_trim = None;
        } else {
            let since = *hidden_since.get_or_insert_with(Instant::now);
            let due = match last_trim {
                None => since.elapsed() >= Duration::from_secs(2),
                Some(t) => t.elapsed() >= Duration::from_secs(60),
            };
            if due {
                crate::win::process::trim_working_set();
                last_trim = Some(Instant::now());
            }
        }
    }
}

/// Filter out the placeholder strings many BIOSes ship with.
fn is_real(s: &str) -> bool {
    let l = s.trim().to_lowercase();
    !(l.is_empty()
        || l.contains("to be filled")
        || l.contains("system product name")
        || l.contains("default string")
        || l == "not applicable"
        || l == "none")
}

fn hardware(sys: &System) -> Hardware {
    let cpu0 = sys.cpus().first();
    let mb = sysinfo::Motherboard::new().ok();
    Hardware {
        host: System::host_name().unwrap_or_default(),
        os: System::long_os_version().unwrap_or_else(|_| "Windows".into()),
        cpu_brand: cpu0.map(|c| c.brand().trim().to_string()).unwrap_or_default(),
        physical_cores: System::physical_core_count().ok(),
        logical_cores: sys.cpus().len(),
        board: mb.as_ref().and_then(|m| m.name()).filter(|s| is_real(s)),
        board_vendor: mb.as_ref().and_then(|m| m.vendor_name()).filter(|s| is_real(s)),
        product: sysinfo::Product::name().ok().filter(|s| is_real(s)),
    }
}
