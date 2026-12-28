//! Debug-only visual self-test: set `TMPLUS_SELFTEST=<dir>` and the app walks
//! through every tab, saves a screenshot of each as a BMP, then exits.

use crate::app::Tab;
use eframe::egui;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// (tab, setup code handled by the app on the step's first frame, file name)
const STEPS: [(Tab, u8, &str); 17] = [
    (Tab::Processes, 0, "Processes"),
    (Tab::Processes, 1, "Tree-DetailsGeneral"),
    (Tab::Processes, 2, "DetailsModules"),
    (Tab::Processes, 3, "DetailsThreads"),
    (Tab::Processes, 4, "DetailsHandles"),
    (Tab::Performance, 0, "Performance"),
    (Tab::Services, 0, "Services"),
    (Tab::Startup, 0, "Startup"),
    (Tab::Network, 0, "Network"),
    (Tab::FileLocks, 0, "FileLocks"),
    (Tab::History, 0, "History"),
    (Tab::Alerts, 0, "Alerts"),
    (Tab::Processes, 0, "Processes-again"),
    (Tab::Processes, 5, "SortedByCpu"),
    // Scans `TMPLUS_SCAN`, or the current folder.
    (Tab::Storage, 10, "Storage-Browse"),
    (Tab::Storage, 11, "Storage-Folders"),
    (Tab::Storage, 12, "Storage-Files"),
];
const SETTLE: Duration = Duration::from_millis(3500);

pub struct SelfTest {
    /// All steps, or just those named in `TMPLUS_SELFTEST_ONLY` (comma-separated).
    steps: Vec<(Tab, u8, &'static str)>,
    dir: PathBuf,
    step: usize,
    started: Instant,
    requested: bool,
    saved: Arc<AtomicBool>,
    ticked: bool,
    reported: bool,
}

pub enum Step {
    /// tab, setup code, first frame of the step
    Show(Tab, u8, bool),
    Wait,
}

impl SelfTest {
    pub fn from_env() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("TMPLUS_SELFTEST")?);
        std::fs::create_dir_all(&dir).ok()?;
        let only = std::env::var("TMPLUS_SELFTEST_ONLY").unwrap_or_default();
        let steps = STEPS.into_iter().filter(|(_, _, n)| only.is_empty() || only.split(',').any(|o| o == *n)).collect();
        Some(Self { steps, dir, step: 0, started: Instant::now(), requested: false, saved: Arc::new(AtomicBool::new(false)), ticked: false, reported: false })
    }

    /// The current step just asked for its screenshot.
    pub fn finishing(&mut self) -> bool {
        self.requested && !std::mem::replace(&mut self.reported, true)
    }

    /// Returns the tab to show; `true` the first frame of a new step.
    pub fn tick(&mut self, ctx: &egui::Context) -> Step {
        ctx.request_repaint_after(Duration::from_millis(100));
        if !self.ticked {
            self.ticked = true;
            self.started = Instant::now();
        }
        if self.step >= self.steps.len() {
            // Not a window close: that would just hide to the tray.
            crate::win::tray::exit_app();
        }
        let (tab, setup, file) = self.steps[self.step];
        if self.saved.swap(false, Ordering::SeqCst) {
            self.step += 1;
            self.started = Instant::now();
            self.requested = false;
            return match self.steps.get(self.step) {
                Some((t, s, _)) => Step::Show(*t, *s, true),
                None => Step::Wait,
            };
        }
        if !self.requested && self.started.elapsed() > if setup == 5 { SETTLE * 4 } else { SETTLE } {
            self.requested = true;
            eprintln!("step {:02} {file:<22} private {:>6.1} MB", self.step + 1, crate::win::process::private_bytes() as f64 / 1048576.0);
            let path = self.dir.join(format!("{:02}-{file}.bmp", self.step + 1));
            let saved = self.saved.clone();
            let ctx2 = ctx.clone();
            ctx.request_screenshot(move |img| {
                let _ = write_bmp(&path, &img);
                saved.store(true, Ordering::SeqCst);
                ctx2.request_repaint();
            });
        }
        Step::Show(tab, setup, self.step == 0 && self.started.elapsed() < Duration::from_millis(200))
    }
}

fn write_bmp(path: &PathBuf, img: &egui::ColorImage) -> std::io::Result<()> {
    let [w, h] = img.resolution();
    let data_len = w * h * 4;
    let mut out = Vec::with_capacity(54 + data_len);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((54 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(-(h as i32)).to_le_bytes()); // top-down
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]);
    for p in img.pixels() {
        out.extend_from_slice(&[p.b(), p.g(), p.r(), 255]);
    }
    std::fs::write(path, out)
}
