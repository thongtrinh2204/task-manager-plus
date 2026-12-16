//! Windows services via the Service Control Manager.

use super::{from_wide_ptr, wide};
use std::time::{Duration, Instant};
use windows::Win32::System::Services::*;
use windows::core::PCWSTR;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StartType {
    Boot,
    System,
    Automatic,
    AutomaticDelayed,
    Manual,
    Disabled,
    Unknown,
}

impl StartType {
    pub fn label(self) -> &'static str {
        match self {
            StartType::Boot => "Boot",
            StartType::System => "System",
            StartType::Automatic => "Automatic",
            StartType::AutomaticDelayed => "Automatic (delayed)",
            StartType::Manual => "Manual",
            StartType::Disabled => "Disabled",
            StartType::Unknown => "—",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Stopped,
    StartPending,
    StopPending,
    Running,
    ContinuePending,
    PausePending,
    Paused,
    Unknown,
}

impl State {
    fn from_raw(v: u32) -> Self {
        match v {
            1 => State::Stopped,
            2 => State::StartPending,
            3 => State::StopPending,
            4 => State::Running,
            5 => State::ContinuePending,
            6 => State::PausePending,
            7 => State::Paused,
            _ => State::Unknown,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            State::Stopped => "Stopped",
            State::StartPending => "Starting…",
            State::StopPending => "Stopping…",
            State::Running => "Running",
            State::ContinuePending => "Resuming…",
            State::PausePending => "Pausing…",
            State::Paused => "Paused",
            State::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Service {
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub state: State,
    pub start_type: StartType,
    pub pid: u32,
    pub binary: String,
    pub account: String,
}

struct Handle(SC_HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn scm(access: u32) -> Result<Handle, String> {
    unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access).map(Handle).map_err(|e| e.message()) }
}

fn open(scm: &Handle, name: &str, access: u32) -> Result<Handle, String> {
    let n = wide(name);
    unsafe { OpenServiceW(scm.0, PCWSTR(n.as_ptr()), access).map(Handle).map_err(|e| e.message()) }
}

pub fn list() -> Result<Vec<Service>, String> {
    let scm = scm(SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE)?;
    let mut needed = 0u32;
    let mut count = 0u32;
    let mut resume = 0u32;
    let mut out = Vec::new();
    // u64 backing store keeps the pointer-bearing structs aligned.
    let mut buf: Vec<u64> = vec![0; 64 * 1024 / 8];
    loop {
        let bytes = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, buf.len() * 8) };
        let r = unsafe {
            EnumServicesStatusExW(
                scm.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                Some(bytes),
                &mut needed,
                &mut count,
                Some(&mut resume),
                PCWSTR::null(),
            )
        };
        let items =
            unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW, count as usize) };
        for it in items {
            let ssp = it.ServiceStatusProcess;
            out.push(Service {
                name: unsafe { from_wide_ptr(it.lpServiceName.0) },
                display_name: unsafe { from_wide_ptr(it.lpDisplayName.0) },
                description: String::new(),
                state: State::from_raw(ssp.dwCurrentState.0),
                start_type: StartType::Unknown,
                pid: ssp.dwProcessId,
                binary: String::new(),
                account: String::new(),
            });
        }
        match r {
            Ok(()) => break,
            Err(e) if e.code() == windows::Win32::Foundation::ERROR_MORE_DATA.to_hresult() => {
                if count == 0 {
                    buf.resize((needed as usize).div_ceil(8) + 1, 0);
                }
            }
            Err(e) => return Err(e.message()),
        }
    }
    for s in &mut out {
        fill_config(&scm, s);
    }
    out.sort_by_key(|s| s.name.to_lowercase());
    Ok(out)
}

fn fill_config(scm: &Handle, s: &mut Service) {
    let Ok(h) = open(scm, &s.name, SERVICE_QUERY_CONFIG) else { return };
    unsafe {
        let mut needed = 0u32;
        let _ = QueryServiceConfigW(h.0, None, 0, &mut needed);
        if needed > 0 {
            let mut buf: Vec<u64> = vec![0; (needed as usize).div_ceil(8)];
            let p = buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
            if QueryServiceConfigW(h.0, Some(p), needed, &mut needed).is_ok() {
                let c = &*p;
                s.start_type = match c.dwStartType {
                    SERVICE_BOOT_START => StartType::Boot,
                    SERVICE_SYSTEM_START => StartType::System,
                    SERVICE_AUTO_START => StartType::Automatic,
                    SERVICE_DEMAND_START => StartType::Manual,
                    SERVICE_DISABLED => StartType::Disabled,
                    _ => StartType::Unknown,
                };
                s.binary = from_wide_ptr(c.lpBinaryPathName.0);
                s.account = from_wide_ptr(c.lpServiceStartName.0);
            }
        }
        if s.start_type == StartType::Automatic {
            let mut info = SERVICE_DELAYED_AUTO_START_INFO::default();
            let bytes = std::slice::from_raw_parts_mut(
                (&mut info as *mut SERVICE_DELAYED_AUTO_START_INFO).cast::<u8>(),
                size_of::<SERVICE_DELAYED_AUTO_START_INFO>(),
            );
            if QueryServiceConfig2W(h.0, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, Some(bytes), &mut needed).is_ok()
                && info.fDelayedAutostart.as_bool()
            {
                s.start_type = StartType::AutomaticDelayed;
            }
        }
        let mut needed = 0u32;
        let _ = QueryServiceConfig2W(h.0, SERVICE_CONFIG_DESCRIPTION, None, &mut needed);
        if needed > 0 {
            let mut buf: Vec<u64> = vec![0; (needed as usize).div_ceil(8)];
            let bytes = std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, buf.len() * 8);
            if QueryServiceConfig2W(h.0, SERVICE_CONFIG_DESCRIPTION, Some(bytes), &mut needed).is_ok() {
                let d = &*(buf.as_ptr() as *const SERVICE_DESCRIPTIONW);
                s.description = from_wide_ptr(d.lpDescription.0);
            }
        }
    }
}

fn status(h: &Handle) -> Option<State> {
    let mut st = SERVICE_STATUS::default();
    unsafe { QueryServiceStatus(h.0, &mut st).ok()? };
    Some(State::from_raw(st.dwCurrentState.0))
}

fn wait_for(h: &Handle, want: State, timeout: Duration) -> Result<(), String> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if status(h) == Some(want) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(format!("timed out waiting for service to be {}", want.label().to_lowercase()))
}

pub fn start(name: &str) -> Result<(), String> {
    let scm = scm(SC_MANAGER_CONNECT)?;
    let h = open(&scm, name, SERVICE_START | SERVICE_QUERY_STATUS)?;
    unsafe { StartServiceW(h.0, None).map_err(|e| e.message())? };
    wait_for(&h, State::Running, Duration::from_secs(20))
}

pub fn stop(name: &str) -> Result<(), String> {
    let scm = scm(SC_MANAGER_CONNECT)?;
    let h = open(&scm, name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;
    let mut st = SERVICE_STATUS::default();
    unsafe { ControlService(h.0, SERVICE_CONTROL_STOP, &mut st).map_err(|e| e.message())? };
    wait_for(&h, State::Stopped, Duration::from_secs(20))
}

pub fn restart(name: &str) -> Result<(), String> {
    stop(name)?;
    start(name)
}

pub fn set_start_type(name: &str, t: StartType) -> Result<(), String> {
    let scm = scm(SC_MANAGER_CONNECT)?;
    let h = open(&scm, name, SERVICE_CHANGE_CONFIG)?;
    let raw = match t {
        StartType::Automatic | StartType::AutomaticDelayed => SERVICE_AUTO_START,
        StartType::Manual => SERVICE_DEMAND_START,
        StartType::Disabled => SERVICE_DISABLED,
        _ => return Err("unsupported start type".into()),
    };
    unsafe {
        ChangeServiceConfigW(
            h.0,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            raw,
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            PCWSTR::null(),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        )
        .map_err(|e| e.message())?;
        if raw == SERVICE_AUTO_START {
            let info = SERVICE_DELAYED_AUTO_START_INFO { fDelayedAutostart: (t == StartType::AutomaticDelayed).into() };
            ChangeServiceConfig2W(
                h.0,
                SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                Some((&info as *const SERVICE_DELAYED_AUTO_START_INFO).cast()),
            )
            .map_err(|e| e.message())?;
        }
    }
    Ok(())
}
