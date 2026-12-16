//! Deep per-process inspection for the details pane: loaded modules, threads,
//! handles, and user / working directory / environment.

use super::{from_wide_buf, from_wide_ptr};
use std::collections::HashMap;
use std::path::PathBuf;
use windows::Wdk::Foundation::{NtQueryObject, OBJECT_INFORMATION_CLASS, ObjectTypeInformation};
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SYSTEM_INFORMATION_CLASS};
use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, FILETIME, HANDLE, HLOCAL, HMODULE, LocalFree, UNICODE_STRING,
};
use windows::Win32::Storage::FileSystem::{FILE_NAME_NORMALIZED, FILE_TYPE_DISK, GetFileType, GetFinalPathNameByHandleW};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::ProcessStatus::{
    EnumProcessModulesEx, GetModuleFileNameExW, GetModuleInformation, LIST_MODULES_ALL, MODULEINFO,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessId, GetThreadDescription, GetThreadId, GetThreadTimes, OpenProcess, OpenThread,
    PROCESS_DUP_HANDLE, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ, THREAD_QUERY_LIMITED_INFORMATION,
};

// ------------------------------------------------------------ modules

#[derive(Clone, Debug)]
pub struct Module {
    pub path: PathBuf,
    pub base: usize,
    pub size: u32,
    pub description: Option<String>,
    pub company: Option<String>,
}

pub fn modules(pid: u32) -> Result<Vec<Module>, String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid).map_err(|e| e.message())?;
        let mut mods = vec![HMODULE::default(); 1024];
        let mut needed = 0u32;
        let r = EnumProcessModulesEx(h, mods.as_mut_ptr(), (mods.len() * size_of::<HMODULE>()) as u32, &mut needed, LIST_MODULES_ALL);
        if r.is_ok() && needed as usize > mods.len() * size_of::<HMODULE>() {
            mods.resize(needed as usize / size_of::<HMODULE>() + 16, HMODULE::default());
            let _ = EnumProcessModulesEx(h, mods.as_mut_ptr(), (mods.len() * size_of::<HMODULE>()) as u32, &mut needed, LIST_MODULES_ALL);
        }
        if let Err(e) = r {
            let _ = CloseHandle(h);
            return Err(e.message());
        }
        let count = (needed as usize / size_of::<HMODULE>()).min(mods.len());
        let mut out = Vec::with_capacity(count);
        for m in &mods[..count] {
            let mut buf = [0u16; 1024];
            let n = GetModuleFileNameExW(Some(h), Some(*m), &mut buf);
            if n == 0 {
                continue;
            }
            let mut info = MODULEINFO::default();
            let _ = GetModuleInformation(h, *m, &mut info, size_of::<MODULEINFO>() as u32);
            let path = PathBuf::from(String::from_utf16_lossy(&buf[..n as usize]));
            let (description, company) = super::exemeta::version_strings(&path);
            out.push(Module { path, base: info.lpBaseOfDll as usize, size: info.SizeOfImage, description, company });
        }
        let _ = CloseHandle(h);
        Ok(out)
    }
}

// ------------------------------------------------------------ threads

#[derive(Clone, Debug)]
pub struct Thread {
    pub tid: u32,
    pub name: String,
    pub base_priority: i32,
    /// Kernel + user CPU time, seconds.
    pub cpu_secs: f64,
    /// Unix seconds.
    pub created: Option<i64>,
}

fn ft_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

pub fn threads(pid: u32) -> Result<Vec<Thread>, String> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).map_err(|e| e.message())?;
        let mut te = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut out = Vec::new();
        let mut ok = Thread32First(snap, &mut te).is_ok();
        while ok {
            if te.th32OwnerProcessID == pid {
                let mut t = Thread {
                    tid: te.th32ThreadID,
                    name: String::new(),
                    base_priority: te.tpBasePri,
                    cpu_secs: 0.0,
                    created: None,
                };
                if let Ok(h) = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, te.th32ThreadID) {
                    let (mut c, mut e, mut k, mut u) = Default::default();
                    if GetThreadTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok() {
                        t.cpu_secs = (ft_u64(k) + ft_u64(u)) as f64 / 1e7;
                        let unix = ft_u64(c) as i64 / 10_000_000 - 11_644_473_600;
                        t.created = (unix > 0).then_some(unix);
                    }
                    if let Ok(p) = GetThreadDescription(h) {
                        t.name = from_wide_ptr(p.0);
                        let _ = LocalFree(Some(HLOCAL(p.0.cast())));
                    }
                    let _ = CloseHandle(h);
                }
                out.push(t);
            }
            te.dwSize = size_of::<THREADENTRY32>() as u32;
            ok = Thread32Next(snap, &mut te).is_ok();
        }
        let _ = CloseHandle(snap);
        out.sort_by(|a, b| b.cpu_secs.total_cmp(&a.cpu_secs));
        Ok(out)
    }
}

// ------------------------------------------------------------ handles

#[derive(Clone, Debug)]
pub struct Handle {
    pub value: usize,
    pub kind: String,
    pub name: String,
}

/// SYSTEM_HANDLE_TABLE_ENTRY_INFO_EX (not in the windows crate).
#[repr(C)]
#[derive(Clone, Copy)]
struct HandleEntry {
    object: usize,
    pid: usize,
    value: usize,
    access: u32,
    creator_back_trace: u16,
    type_index: u16,
    attributes: u32,
    reserved: u32,
}

const SYSTEM_EXTENDED_HANDLE_INFORMATION: SYSTEM_INFORMATION_CLASS = SYSTEM_INFORMATION_CLASS(64);
const OBJECT_NAME_INFORMATION: OBJECT_INFORMATION_CLASS = OBJECT_INFORMATION_CLASS(1);
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC0000004u32 as i32;
const MAX_HANDLES: usize = 20_000;

/// Types whose names can be queried without risk of the call blocking.
/// (Files are handled separately; querying some pipes by name can hang.)
const NAMED_TYPES: [&str; 12] = [
    "Key", "Section", "Mutant", "Event", "Semaphore", "Directory", "SymbolicLink", "Desktop", "WindowStation", "Timer",
    "Job", "ALPC Port",
];

fn unicode(u: &UNICODE_STRING) -> String {
    if u.Buffer.is_null() || u.Length == 0 {
        return String::new();
    }
    unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(u.Buffer.0, u.Length as usize / 2)) }
}

unsafe fn query_object(h: HANDLE, class: OBJECT_INFORMATION_CLASS) -> Option<String> {
    unsafe {
        let mut buf = vec![0u64; 512]; // 4 KB, aligned
        let mut len = 0u32;
        let st = NtQueryObject(Some(h), class, Some(buf.as_mut_ptr().cast()), (buf.len() * 8) as u32, Some(&mut len));
        if st.is_err() {
            return None;
        }
        // Both OBJECT_TYPE_INFORMATION and OBJECT_NAME_INFORMATION start with a UNICODE_STRING.
        let s = unicode(&*(buf.as_ptr() as *const UNICODE_STRING));
        (!s.is_empty()).then_some(s)
    }
}

fn pretty_key(name: &str) -> String {
    let upper = name.to_uppercase();
    for (prefix, short) in [
        ("\\REGISTRY\\MACHINE", "HKLM"),
        ("\\REGISTRY\\USER", "HKU"),
    ] {
        if upper.starts_with(prefix) {
            return format!("{short}{}", &name[prefix.len()..]);
        }
    }
    name.to_string()
}

pub fn handles(pid: u32, names: &HashMap<u32, String>) -> Result<Vec<Handle>, String> {
    unsafe {
        let proc = OpenProcess(PROCESS_DUP_HANDLE, false, pid).map_err(|e| e.message())?;
        // System-wide handle table; grow the buffer until it fits.
        let mut buf: Vec<u64> = vec![0; 1 << 19];
        loop {
            let mut ret = 0u32;
            let st = NtQuerySystemInformation(
                SYSTEM_EXTENDED_HANDLE_INFORMATION,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut ret,
            );
            if st.0 == STATUS_INFO_LENGTH_MISMATCH {
                buf.resize((ret as usize / 8).max(buf.len() * 2) + 4096, 0);
                continue;
            }
            if st.is_err() {
                let _ = CloseHandle(proc);
                return Err(format!("NtQuerySystemInformation 0x{:08X}", st.0 as u32));
            }
            break;
        }
        let count = buf[0] as usize;
        let entries = std::slice::from_raw_parts(buf.as_ptr().add(2) as *const HandleEntry, count);
        let me = GetCurrentProcess();
        let mut type_names: HashMap<u16, String> = HashMap::new();
        let mut out = Vec::new();
        for e in entries.iter().filter(|e| e.pid == pid as usize).take(MAX_HANDLES) {
            let mut dup = HANDLE::default();
            if DuplicateHandle(proc, HANDLE(e.value as _), me, &mut dup, 0, false, DUPLICATE_SAME_ACCESS).is_err() {
                let kind = type_names.get(&e.type_index).cloned().unwrap_or_else(|| format!("Type {}", e.type_index));
                out.push(Handle { value: e.value, kind, name: String::new() });
                continue;
            }
            let kind = match type_names.get(&e.type_index) {
                Some(k) => k.clone(),
                None => {
                    let k = query_object(dup, ObjectTypeInformation).unwrap_or_else(|| format!("Type {}", e.type_index));
                    type_names.insert(e.type_index, k.clone());
                    k
                }
            };
            let name = match kind.as_str() {
                "File" => {
                    if GetFileType(dup) == FILE_TYPE_DISK {
                        let mut p = [0u16; 1024];
                        let n = GetFinalPathNameByHandleW(dup, &mut p, FILE_NAME_NORMALIZED) as usize;
                        if n > 0 && n < p.len() {
                            from_wide_buf(&p[..n]).trim_start_matches(r"\\?\").to_string()
                        } else {
                            String::new()
                        }
                    } else {
                        String::new()
                    }
                }
                "Process" => {
                    let id = GetProcessId(dup);
                    match names.get(&id) {
                        Some(n) => format!("{n} ({id})"),
                        None if id != 0 => format!("PID {id}"),
                        None => String::new(),
                    }
                }
                "Thread" => {
                    let id = GetThreadId(dup);
                    if id != 0 { format!("TID {id}") } else { String::new() }
                }
                k if NAMED_TYPES.contains(&k) => {
                    let n = query_object(dup, OBJECT_NAME_INFORMATION).unwrap_or_default();
                    if k == "Key" { pretty_key(&n) } else { n }
                }
                _ => String::new(),
            };
            let _ = CloseHandle(dup);
            out.push(Handle { value: e.value, kind, name });
        }
        let _ = CloseHandle(proc);
        out.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        Ok(out)
    }
}

// ------------------------------------------------------------ user / cwd / environment

#[derive(Clone, Debug, Default)]
pub struct Extra {
    pub user: Option<String>,
    pub cwd: Option<PathBuf>,
    pub environ: Vec<String>,
    pub cmd: String,
}

pub fn extra(pid: u32) -> Extra {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind, Users};
    let Ok(mut sys) = System::new() else { return Extra::default() };
    let pid = Pid::from_u32(pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing()
            .with_user(UpdateKind::Always)
            .with_cwd(UpdateKind::Always)
            .with_environ(UpdateKind::Always)
            .with_cmd(UpdateKind::Always),
    );
    let Some(p) = sys.process(pid) else { return Extra::default() };
    let user = p.user_id().map(|uid| {
        let sid = uid.to_string();
        match sid.as_str() {
            "S-1-5-18" => "SYSTEM".to_string(),
            "S-1-5-19" => "LOCAL SERVICE".to_string(),
            "S-1-5-20" => "NETWORK SERVICE".to_string(),
            _ => Users::new_with_refreshed_list()
                .ok()
                .and_then(|users| users.get_user_by_id(uid).map(|u| u.name().to_string()))
                .unwrap_or(sid),
        }
    });
    let mut environ: Vec<String> = p.environ().iter().map(|e| e.to_string_lossy().to_string()).collect();
    environ.sort_by_key(|e| e.to_lowercase());
    Extra {
        user,
        cwd: p.cwd().map(|c| c.to_path_buf()),
        environ,
        cmd: p.cmd().iter().map(|s| s.to_string_lossy()).collect::<Vec<_>>().join(" "),
    }
}
