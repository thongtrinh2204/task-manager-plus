//! Process control and window detection via Win32.

use super::wide;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM};
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, GetPriorityClass, GetProcessInformation,
    HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, OpenProcess, PROCESS_CREATION_FLAGS,
    PROCESS_DUP_HANDLE, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_INFORMATION, PROCESS_SUSPEND_RESUME, PROCESS_TERMINATE, PROCESS_VM_READ, ProcessPowerThrottling,
    REALTIME_PRIORITY_CLASS, SetPriorityClass, SetProcessInformation, TerminateProcess,
};
use windows::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW, GetWindowTextLengthW,
    GetWindowThreadProcessId, IsWindowVisible, SW_SHOWNORMAL, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PCWSTR};

/// PIDs that own at least one visible, top-level, titled window: these are
/// what the user thinks of as "apps", everything else is a background process.
pub fn pids_with_windows() -> HashSet<u32> {
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let set = &mut *(lparam.0 as *mut HashSet<u32>);
            if !IsWindowVisible(hwnd).as_bool() {
                return true.into();
            }
            if GetWindow(hwnd, GW_OWNER).is_ok_and(|h| !h.is_invalid()) {
                return true.into();
            }
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW.0 != 0 || GetWindowTextLengthW(hwnd) == 0 {
                return true.into();
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != 0 {
                set.insert(pid);
            }
            true.into()
        }
    }
    let mut set = HashSet::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut set as *mut _ as isize));
    }
    set
}

pub fn kill(pid: u32) -> Result<(), String> {
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, false, pid).map_err(|e| e.message())?;
        let r = TerminateProcess(h, 1).map_err(|e| e.message());
        let _ = CloseHandle(h);
        r
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Priority {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
    High,
    Realtime,
}

impl Priority {
    pub const ALL: [Priority; 6] = [
        Priority::Realtime,
        Priority::High,
        Priority::AboveNormal,
        Priority::Normal,
        Priority::BelowNormal,
        Priority::Idle,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Priority::Idle => "Low",
            Priority::BelowNormal => "Below normal",
            Priority::Normal => "Normal",
            Priority::AboveNormal => "Above normal",
            Priority::High => "High",
            Priority::Realtime => "Realtime",
        }
    }

    fn flag(self) -> PROCESS_CREATION_FLAGS {
        match self {
            Priority::Idle => IDLE_PRIORITY_CLASS,
            Priority::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
            Priority::Normal => NORMAL_PRIORITY_CLASS,
            Priority::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
            Priority::High => HIGH_PRIORITY_CLASS,
            Priority::Realtime => REALTIME_PRIORITY_CLASS,
        }
    }
}

pub fn priority(pid: u32) -> Option<Priority> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let p = GetPriorityClass(h);
        let _ = CloseHandle(h);
        Priority::ALL.into_iter().find(|x| x.flag().0 == p)
    }
}

pub fn set_priority(pid: u32, p: Priority) -> Result<(), String> {
    unsafe {
        let h = OpenProcess(PROCESS_SET_INFORMATION, false, pid).map_err(|e| e.message())?;
        let r = SetPriorityClass(h, p.flag()).map_err(|e| e.message());
        let _ = CloseHandle(h);
        r
    }
}

fn shell_execute(verb: &str, file: &str, params: &str) -> Result<(), String> {
    let (v, f, p) = (wide(verb), wide(file), wide(params));
    let r = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(v.as_ptr()),
            PCWSTR(f.as_ptr()),
            if params.is_empty() { PCWSTR::null() } else { PCWSTR(p.as_ptr()) },
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecute returns a value > 32 on success.
    if r.0 as isize > 32 { Ok(()) } else { Err(format!("ShellExecute failed ({})", r.0 as isize)) }
}

/// Open a URL in the default browser.
pub fn open_url(url: &str) -> Result<(), String> {
    shell_execute("open", url, "")
}

/// Open Explorer with the file selected.
pub fn reveal_in_explorer(path: &Path) -> Result<(), String> {
    shell_execute("open", "explorer.exe", &format!("/select,\"{}\"", path.display()))
}

pub fn is_elevated() -> bool {
    unsafe { IsUserAnAdmin().as_bool() }
}

/// Relaunch this executable elevated (UAC prompt). Caller should exit on success.
pub fn relaunch_as_admin() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    shell_execute("runas", &exe.to_string_lossy(), "--wait-instance")
}

// ------------------------------------------------------------ efficiency mode

fn throttle_state(on: bool) -> PROCESS_POWER_THROTTLING_STATE {
    PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
    }
}

/// Windows 11 "Efficiency mode": EcoQoS execution-speed throttling plus idle
/// priority, which is exactly what Task Manager applies.
pub fn set_efficiency(pid: u32, on: bool) -> Result<(), String> {
    unsafe {
        let h = OpenProcess(PROCESS_SET_INFORMATION, false, pid).map_err(|e| e.message())?;
        let st = throttle_state(on);
        let r = SetProcessInformation(
            h,
            ProcessPowerThrottling,
            (&st as *const PROCESS_POWER_THROTTLING_STATE).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
        .and_then(|_| SetPriorityClass(h, if on { IDLE_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS }))
        .map_err(|e| e.message());
        let _ = CloseHandle(h);
        r
    }
}

/// Whether a process is in efficiency mode (None if it can't be queried).
pub fn efficiency(pid: u32) -> Option<bool> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut st = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ..Default::default() };
        let r = GetProcessInformation(
            h,
            ProcessPowerThrottling,
            (&mut st as *mut PROCESS_POWER_THROTTLING_STATE).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
        let _ = CloseHandle(h);
        r.ok()?;
        Some(st.ControlMask & st.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED != 0)
    }
}

// ------------------------------------------------------------ suspend / resume

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSuspendProcess(process: HANDLE) -> i32;
    fn NtResumeProcess(process: HANDLE) -> i32;
}

fn nt_call(pid: u32, f: unsafe extern "system" fn(HANDLE) -> i32) -> Result<(), String> {
    unsafe {
        let h = OpenProcess(PROCESS_SUSPEND_RESUME, false, pid).map_err(|e| e.message())?;
        let status = f(h);
        let _ = CloseHandle(h);
        if status >= 0 { Ok(()) } else { Err(format!("NTSTATUS 0x{:08X}", status as u32)) }
    }
}

pub fn suspend(pid: u32) -> Result<(), String> {
    nt_call(pid, NtSuspendProcess)
}

pub fn resume(pid: u32) -> Result<(), String> {
    nt_call(pid, NtResumeProcess)
}

// ------------------------------------------------------------ dump files

pub fn dumps_dir() -> PathBuf {
    crate::history::data_dir().join("Dumps")
}

/// Write a full-memory dump (like Task Manager's "Create memory dump file").
pub fn create_dump(pid: u32, name: &str) -> Result<PathBuf, String> {
    use windows::Win32::Storage::FileSystem::{CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE};
    use windows::Win32::System::Diagnostics::Debug::*;
    let dir = dumps_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stem = name.trim_end_matches(".exe");
    let path = dir.join(format!("{stem}_{pid}_{}.dmp", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    let p = wide(&path.to_string_lossy());
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | PROCESS_DUP_HANDLE, false, pid)
            .map_err(|e| e.message())?;
        let file = match CreateFileW(
            PCWSTR(p.as_ptr()),
            0x4000_0000, // GENERIC_WRITE
            FILE_SHARE_NONE,
            None,
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            None,
        ) {
            Ok(f) => f,
            Err(e) => {
                let _ = CloseHandle(h);
                return Err(e.message());
            }
        };
        let kind = MINIDUMP_TYPE(
            MiniDumpWithFullMemory.0
                | MiniDumpWithHandleData.0
                | MiniDumpWithUnloadedModules.0
                | MiniDumpWithFullMemoryInfo.0
                | MiniDumpWithThreadInfo.0,
        );
        let r = MiniDumpWriteDump(h, pid, file, kind, None, None, None).map_err(|e| e.message());
        let _ = CloseHandle(file);
        let _ = CloseHandle(h);
        if r.is_err() {
            let _ = std::fs::remove_file(&path);
        }
        r.map(|_| path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exercises the process actions on a throwaway child process.
    #[test]
    fn actions_on_a_child_process() {
        let dir = std::env::temp_dir().join(format!("tmplus-test-{}", std::process::id()));
        // SAFETY: single-threaded at this point of the test; only this test reads it.
        unsafe { std::env::set_var("TMPLUS_DATA_DIR", &dir) };
        let mut child = std::process::Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("spawn ping");
        let pid = child.id();
        // Let the child finish starting before acting on it.
        std::thread::sleep(std::time::Duration::from_millis(300));

        suspend(pid).expect("suspend");
        resume(pid).expect("resume");

        set_efficiency(pid, true).expect("efficiency on");
        assert_eq!(efficiency(pid), Some(true), "efficiency mode should read back as on");
        assert_eq!(priority(pid), Some(Priority::Idle), "efficiency mode sets idle priority");
        set_efficiency(pid, false).expect("efficiency off");
        assert_eq!(efficiency(pid), Some(false), "efficiency mode should read back as off");

        set_priority(pid, Priority::BelowNormal).expect("priority");
        assert_eq!(priority(pid), Some(Priority::BelowNormal), "priority should read back");

        let dump = create_dump(pid, "PING.EXE").expect("dump");
        assert!(std::fs::metadata(&dump).map(|m| m.len() > 0).unwrap_or(false), "dump written");

        kill(pid).expect("kill");
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Hand this process's resident pages back to Windows. Used while the window
/// is hidden in the tray: pages fault back in on demand, so it's safe, and the
/// app's footprint in the Memory column drops to what is actually in use.
pub fn trim_working_set() {
    unsafe {
        let _ = windows::Win32::System::ProcessStatus::EmptyWorkingSet(windows::Win32::System::Threading::GetCurrentProcess());
    }
}

/// Private committed memory of this process, bytes (self-test diagnostics).
#[cfg_attr(not(debug_assertions), allow(dead_code))]
pub fn private_bytes() -> u64 {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    unsafe {
        let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
        let ok = GetProcessMemoryInfo(
            windows::Win32::System::Threading::GetCurrentProcess(),
            (&mut c as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            c.cb,
        );
        if ok.is_ok() { c.PrivateUsage as u64 } else { 0 }
    }
}
