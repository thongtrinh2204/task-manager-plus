//! "Who is locking this file?" via the Restart Manager API.

use super::{from_wide_buf, wide};
use std::path::{Path, PathBuf};
use windows::Win32::System::RestartManager::*;
use windows::core::{PCWSTR, PWSTR};

/// Folders are expanded to the files inside them, up to this many.
pub const MAX_FILES: usize = 5000;

#[derive(Clone, Debug)]
pub struct Locker {
    pub pid: u32,
    pub app_name: String,
    pub service: String,
    pub kind: &'static str,
    pub restartable: bool,
}

pub struct Scan {
    pub files_checked: usize,
    pub truncated: bool,
    pub lockers: Vec<Locker>,
}

fn app_type(t: RM_APP_TYPE) -> &'static str {
    match t.0 {
        1 => "App (main window)",
        2 => "App (other window)",
        3 => "Service",
        4 => "Windows Explorer",
        5 => "Console app",
        1000 => "Can't be restarted",
        _ => "Unknown",
    }
}

fn collect(path: &Path, out: &mut Vec<PathBuf>) -> bool {
    if out.len() >= MAX_FILES {
        return true;
    }
    if path.is_file() {
        out.push(path.to_path_buf());
        return false;
    }
    let Ok(rd) = std::fs::read_dir(path) else { return false };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if collect(&e.path(), out) {
            return true;
        }
    }
    false
}

pub fn scan(target: &Path) -> Result<Scan, String> {
    if !target.exists() {
        return Err("path does not exist".into());
    }
    let mut files = Vec::new();
    let truncated = collect(target, &mut files);
    if files.is_empty() {
        return Ok(Scan { files_checked: 0, truncated, lockers: vec![] });
    }
    let wide_paths: Vec<Vec<u16>> = files.iter().map(|p| wide(&p.to_string_lossy())).collect();
    let ptrs: Vec<PCWSTR> = wide_paths.iter().map(|w| PCWSTR(w.as_ptr())).collect();

    unsafe {
        let mut session = 0u32;
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        let r = RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr()));
        if r.0 != 0 {
            return Err(format!("RmStartSession failed ({})", r.0));
        }
        let result = (|| {
            // Register in chunks to keep individual calls reasonable.
            for chunk in ptrs.chunks(500) {
                let r = RmRegisterResources(session, Some(chunk), None, None);
                if r.0 != 0 {
                    return Err(format!("RmRegisterResources failed ({})", r.0));
                }
            }
            let mut needed = 0u32;
            let mut reasons = 0u32;
            let mut infos: Vec<RM_PROCESS_INFO> = Vec::new();
            for _ in 0..5 {
                let mut count = infos.len() as u32;
                let ptr = if infos.is_empty() { None } else { Some(infos.as_mut_ptr()) };
                let r = RmGetList(session, &mut needed, &mut count, ptr, &mut reasons);
                if r.0 == 0 {
                    infos.truncate(count as usize);
                    return Ok(infos);
                }
                if r.0 == 234 {
                    // ERROR_MORE_DATA
                    infos = vec![RM_PROCESS_INFO::default(); needed as usize + 4];
                    continue;
                }
                return Err(format!("RmGetList failed ({})", r.0));
            }
            Err("process list kept changing; try again".into())
        })();
        let _ = RmEndSession(session);
        let infos = result?;
        let mut lockers: Vec<Locker> = infos
            .iter()
            .map(|i| Locker {
                kind: if i.Process.dwProcessId == std::process::id() { "This app" } else { app_type(i.ApplicationType) },
                pid: i.Process.dwProcessId,
                app_name: from_wide_buf(&i.strAppName),
                service: from_wide_buf(&i.strServiceShortName),
                restartable: i.bRestartable.as_bool(),
            })
            .collect();
        lockers.sort_by_key(|l| l.pid);
        lockers.dedup_by_key(|l| l.pid);
        Ok(Scan { files_checked: files.len(), truncated, lockers })
    }
}
