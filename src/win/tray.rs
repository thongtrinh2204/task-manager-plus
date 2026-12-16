//! Notification-area (tray) icon with its own thread and message loop, so it
//! keeps working while the main window is hidden. Also handles notifications
//! ("balloons", shown as toasts on Windows 10/11) and single-instance hand-off.

use super::wide;
use crate::sampler::Shared;
use eframe::egui;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, w};

const CLASS: PCWSTR = w!("TaskManagerPlusTray");
const MSG_TRAY: u32 = WM_APP + 1;
const MSG_QUEUE: u32 = WM_APP + 2;
pub const APP_TITLE: &str = "Task Manager+";

const ID_OPEN: usize = 1;
const ID_ALERTS: usize = 2;
const ID_PAUSE_ALERTS: usize = 3;
const ID_AUTOSTART: usize = 4;
const ID_EXIT: usize = 5;
const ID_GADGETS: usize = 6;

/// What the UI should do after the tray brought the window back.
pub const OPEN_NONE: u8 = 0;
pub const OPEN_ALERTS: u8 = 1;

enum Cmd {
    Notify { title: String, body: String, warning: bool },
    Tooltip(String),
}

struct State {
    shared: Arc<Shared>,
    ctx: egui::Context,
    queue: Mutex<VecDeque<Cmd>>,
    hwnd: AtomicIsize,
    show_msg: u32,
    taskbar_created: u32,
}

static STATE: OnceLock<State> = OnceLock::new();

fn show_message_id() -> u32 {
    unsafe { RegisterWindowMessageW(w!("TaskManagerPlus.Show")) }
}

// ------------------------------------------------------------ single instance

/// Holds the single-instance mutex for the life of the process.
pub struct InstanceGuard(#[allow(dead_code)] HANDLE);

/// Become the only running instance. If another one is running, ask it to show
/// its window and return `None`. With `wait`, keep trying for a few seconds
/// (used when relaunching elevated while the old instance is still exiting).
pub fn acquire_instance(wait: bool) -> Option<InstanceGuard> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(if wait { 8 } else { 0 });
    loop {
        unsafe {
            // A test instance with its own data folder gets its own lock, so it never
            // hands off to (or blocks) the user's real instance.
            let name = match std::env::var("TMPLUS_DATA_DIR") {
                Ok(d) => {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    d.hash(&mut h);
                    format!("Local\\TaskManagerPlus.SingleInstance.{:x}", h.finish())
                }
                Err(_) => "Local\\TaskManagerPlus.SingleInstance".to_string(),
            };
            let name_w = super::wide(&name);
            if let Ok(h) = CreateMutexW(None, true, PCWSTR(name_w.as_ptr())) {
                if windows::Win32::Foundation::GetLastError() != windows::Win32::Foundation::ERROR_ALREADY_EXISTS {
                    return Some(InstanceGuard(h));
                }
                let _ = windows::Win32::Foundation::CloseHandle(h);
            }
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    if std::env::var_os("TMPLUS_DATA_DIR").is_none() {
        unsafe {
            if let Ok(h) = FindWindowW(CLASS, PCWSTR::null()) {
                let _ = PostMessageW(Some(h), show_message_id(), WPARAM(0), LPARAM(0));
            }
        }
    }
    None
}

// ------------------------------------------------------------ public API

pub fn start(shared: Arc<Shared>, ctx: egui::Context) {
    let _ = STATE.set(State {
        shared,
        ctx,
        queue: Mutex::new(VecDeque::new()),
        hwnd: AtomicIsize::new(0),
        show_msg: show_message_id(),
        taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
    });
    std::thread::Builder::new().name("tray".into()).spawn(run).expect("spawn tray thread");
}

fn post(cmd: Cmd) {
    let Some(st) = STATE.get() else { return };
    st.queue.lock().unwrap().push_back(cmd);
    let h = st.hwnd.load(Ordering::Acquire);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as _)), MSG_QUEUE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Show a Windows notification from the tray icon.
pub fn notify(title: &str, body: &str, warning: bool) {
    post(Cmd::Notify { title: title.into(), body: body.into(), warning });
}

pub fn set_tooltip(text: &str) {
    post(Cmd::Tooltip(text.into()));
}

/// Remove the tray icon and end the process (history is flushed per record).
pub fn exit_app() -> ! {
    if let Some(st) = STATE.get() {
        let h = st.hwnd.load(Ordering::Acquire);
        if h != 0 {
            unsafe {
                let nid = base_nid(HWND(h as _));
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
        }
    }
    std::process::exit(0);
}

static APP_HWND: AtomicIsize = AtomicIsize::new(0);

/// Find the main eframe window of this process (works while it is hidden).
/// Cached after the first lookup; this is called every frame.
pub fn app_window() -> Option<HWND> {
    let cached = APP_HWND.load(Ordering::Relaxed);
    if cached != 0 && unsafe { IsWindow(Some(HWND(cached as _))).as_bool() } {
        return Some(HWND(cached as _));
    }
    let found = find_app_window();
    if let Some(h) = found {
        APP_HWND.store(h.0 as isize, Ordering::Relaxed);
    }
    found
}

fn find_app_window() -> Option<HWND> {
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let out = &mut *(lparam.0 as *mut Option<HWND>);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != std::process::id() {
                return true.into();
            }
            let mut buf = [0u16; 64];
            let n = GetWindowTextW(hwnd, &mut buf);
            if String::from_utf16_lossy(&buf[..n as usize]) == APP_TITLE {
                *out = Some(hwnd);
                return false.into();
            }
            true.into()
        }
    }
    let mut found: Option<HWND> = None;
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut found as *mut _ as isize));
    }
    found
}

/// Bring the main window back from the tray.
pub fn show_app(open: u8) {
    let Some(st) = STATE.get() else { return };
    if let Some(h) = app_window() {
        unsafe {
            let _ = ShowWindow(h, SW_SHOW);
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let _ = SetForegroundWindow(h);
        }
    }
    st.shared.visible.store(true, Ordering::Relaxed);
    if open != OPEN_NONE {
        st.shared.open_request.store(open, Ordering::Relaxed);
    }
    st.ctx.request_repaint();
}

/// Hide the main window to the tray.
pub fn hide_app() {
    if let Some(st) = STATE.get() {
        st.shared.visible.store(false, Ordering::Relaxed);
    }
    if let Some(h) = app_window() {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

// ------------------------------------------------------------ window thread

fn base_nid(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

fn copy_into(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

fn add_icon(hwnd: HWND) {
    unsafe {
        let hinst = GetModuleHandleW(PCWSTR::null()).ok();
        let size = GetSystemMetrics(SM_CXSMICON);
        // Resource 1 is the icon embedded by build.rs.
        let icon = LoadImageW(hinst.map(|h| h.into()), PCWSTR(1 as _), IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
            .map(|h| HICON(h.0))
            .unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default());
        let mut nid = base_nid(hwnd);
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        nid.uCallbackMessage = MSG_TRAY;
        nid.hIcon = icon;
        copy_into(&mut nid.szTip, APP_TITLE);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
    }
}

fn drain_queue(hwnd: HWND) {
    let Some(st) = STATE.get() else { return };
    let cmds: Vec<Cmd> = st.queue.lock().unwrap().drain(..).collect();
    for c in cmds {
        let mut nid = base_nid(hwnd);
        match c {
            Cmd::Notify { title, body, warning } => {
                nid.uFlags = NIF_INFO;
                copy_into(&mut nid.szInfoTitle, &title);
                copy_into(&mut nid.szInfo, &body);
                nid.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO };
            }
            Cmd::Tooltip(t) => {
                nid.uFlags = NIF_TIP | NIF_SHOWTIP;
                copy_into(&mut nid.szTip, &t);
            }
        }
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }
}

fn show_menu(hwnd: HWND) {
    let Some(st) = STATE.get() else { return };
    let (alerts_on, gadgets_on) = {
        let s = st.shared.settings.lock().unwrap();
        (s.alerts.enabled, s.gadgets.shown)
    };
    let autostart = super::startup::autostart_enabled();
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let item = |id: usize, text: &str, checked: bool| {
            let t = wide(text);
            let flags = if checked { MF_STRING | MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(menu, flags, id, PCWSTR(t.as_ptr()));
        };
        item(ID_OPEN, "Open Task Manager+", false);
        item(ID_ALERTS, "Alerts…", false);
        item(ID_GADGETS, "Show desktop gadgets", gadgets_on);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        item(ID_PAUSE_ALERTS, "Pause alerts", !alerts_on);
        item(ID_AUTOSTART, "Start with Windows", autostart);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        item(ID_EXIT, "Exit", false);
        let _ = SetMenuDefaultItem(menu, ID_OPEN as u32, 0);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Required so the menu closes when clicking elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
    }
}

fn on_command(id: usize) {
    let Some(st) = STATE.get() else { return };
    match id {
        ID_OPEN => show_app(OPEN_NONE),
        ID_ALERTS => show_app(OPEN_ALERTS),
        ID_PAUSE_ALERTS => {
            let mut s = st.shared.settings.lock().unwrap();
            s.alerts.enabled = !s.alerts.enabled;
            s.save();
            st.ctx.request_repaint();
        }
        ID_AUTOSTART => {
            let on = super::startup::autostart_enabled();
            if let Err(e) = super::startup::set_autostart(!on) {
                notify("Task Manager+", &format!("Could not change startup setting: {e}"), true);
            }
        }
        ID_GADGETS => {
            let mut s = st.shared.settings.lock().unwrap();
            s.gadgets.shown = !s.gadgets.shown;
            s.save();
            drop(s);
            st.ctx.request_repaint();
        }
        ID_EXIT => exit_app(),
        _ => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(st) = STATE.get() else { return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) } };
    match msg {
        MSG_TRAY => {
            // NOTIFYICON_VERSION_4: the event is in the low word of lParam.
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                NIN_SELECT | WM_LBUTTONUP => show_app(OPEN_NONE),
                NIN_BALLOONUSERCLICK => show_app(OPEN_ALERTS),
                WM_CONTEXTMENU => show_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        MSG_QUEUE => {
            drain_queue(hwnd);
            LRESULT(0)
        }
        WM_COMMAND => {
            on_command(wparam.0 & 0xFFFF);
            LRESULT(0)
        }
        m if m == st.show_msg => {
            show_app(OPEN_NONE);
            LRESULT(0)
        }
        m if m == st.taskbar_created => {
            // Explorer restarted: the icon must be added again.
            add_icon(hwnd);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn run() {
    let Some(st) = STATE.get() else { return };
    unsafe {
        let hinst = GetModuleHandleW(PCWSTR::null()).ok();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.map(|h| h.into()).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc);
        // A hidden top-level window (not message-only) so it receives TaskbarCreated.
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            hinst.map(|h| h.into()),
            None,
        ) else {
            return;
        };
        st.hwnd.store(hwnd.0 as isize, Ordering::Release);
        add_icon(hwnd);
        drain_queue(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Whether the main window is currently shown (not hidden to the tray).
pub fn app_window_visible() -> bool {
    app_window().is_some_and(|h| unsafe { IsWindowVisible(h).as_bool() })
}
