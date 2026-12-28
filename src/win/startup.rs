//! Startup apps: registry Run keys and Startup folders, with the same
//! enable/disable mechanism Windows' own Task Manager uses (StartupApproved).

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use winreg::RegKey;
use winreg::RegValue;
use winreg::enums::*;

const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    User,
    Machine,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub command: String,
    /// Best-effort path of the executable that will run.
    pub exe: Option<PathBuf>,
    pub location: String,
    pub scope: Scope,
    pub enabled: bool,
    approved_subkey: &'static str,
}

struct Source {
    root: isize,
    key: &'static str,
    approved: &'static str,
    label: &'static str,
}

const RUN_KEYS: [Source; 3] = [
    Source { root: 0, key: r"Software\Microsoft\Windows\CurrentVersion\Run", approved: "Run", label: r"HKCU\…\Run" },
    Source { root: 1, key: r"Software\Microsoft\Windows\CurrentVersion\Run", approved: "Run", label: r"HKLM\…\Run" },
    Source {
        root: 1,
        key: r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
        approved: "Run32",
        label: r"HKLM\…\WOW6432Node\…\Run",
    },
];

fn hive(root: isize) -> RegKey {
    RegKey::predef(if root == 0 { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE })
}

fn scope_of(root: isize) -> Scope {
    if root == 0 { Scope::User } else { Scope::Machine }
}

/// StartupApproved data: missing or even first byte = enabled, odd = disabled.
fn is_enabled(root: isize, approved: &str, name: &str) -> bool {
    hive(root)
        .open_subkey(format!(r"{APPROVED}\{approved}"))
        .and_then(|k| k.get_raw_value(name))
        .map(|v| v.bytes.first().is_none_or(|b| b & 1 == 0))
        .unwrap_or(true)
}

pub fn list() -> Vec<Entry> {
    let mut out = Vec::new();
    for src in &RUN_KEYS {
        let Ok(key) = hive(src.root).open_subkey(src.key) else { continue };
        for (name, value) in key.enum_values().flatten() {
            if !matches!(value.vtype, REG_SZ | REG_EXPAND_SZ) {
                continue;
            }
            let command = reg_string(&value.bytes);
            if command.trim().is_empty() {
                continue;
            }
            out.push(Entry {
                enabled: is_enabled(src.root, src.approved, &name),
                exe: exe_from_command(&command),
                name,
                command,
                location: src.label.to_string(),
                scope: scope_of(src.root),
                approved_subkey: src.approved,
            });
        }
    }
    let folders = [
        (0, std::env::var("APPDATA").ok(), "Startup folder (user)"),
        (1, std::env::var("ProgramData").ok(), "Startup folder (all users)"),
    ];
    for (root, base, label) in folders {
        let Some(base) = base else { continue };
        let dir = Path::new(&base).join(r"Microsoft\Windows\Start Menu\Programs\Startup");
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for f in rd.flatten() {
            let file_name = f.file_name().to_string_lossy().to_string();
            if file_name.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let path = f.path();
            out.push(Entry {
                enabled: is_enabled(root, "StartupFolder", &file_name),
                name: path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or(file_name),
                command: path.display().to_string(),
                exe: Some(path),
                location: label.to_string(),
                scope: scope_of(root),
                approved_subkey: "StartupFolder",
            });
        }
    }
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

pub fn set_enabled(e: &Entry, enabled: bool) -> Result<(), String> {
    let root = if e.scope == Scope::User { 0 } else { 1 };
    let (key, _) = hive(root)
        .create_subkey(format!(r"{APPROVED}\{}", e.approved_subkey))
        .map_err(|err| format!("{err} (try running as administrator)"))?;
    let value_name = if e.approved_subkey == "StartupFolder" {
        e.exe.as_ref().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
    } else {
        e.name.clone()
    };
    let mut bytes = vec![0u8; 12];
    bytes[0] = if enabled { 0x02 } else { 0x03 };
    if !enabled {
        // Windows stores the time the entry was disabled as a FILETIME.
        let ft = filetime_now();
        bytes[4..12].copy_from_slice(&ft.to_le_bytes());
    }
    key.set_raw_value(value_name, &RegValue { bytes: Cow::Owned(bytes), vtype: REG_BINARY })
        .map_err(|err| format!("{err} (try running as administrator)"))
}

fn filetime_now() -> u64 {
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    (unix.as_nanos() / 100) as u64 + 116_444_736_000_000_000
}

fn reg_string(bytes: &[u8]) -> String {
    let wide: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    super::from_wide_buf(&wide)
}

fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) => {
                let var = &after[..end];
                match std::env::var(var) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(var);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Pull the executable path out of a Run-key command line.
pub fn exe_from_command(cmd: &str) -> Option<PathBuf> {
    let cmd = expand_env(cmd.trim());
    let path = if let Some(rest) = cmd.strip_prefix('"') {
        rest.split('"').next()?.to_string()
    } else {
        let lower = cmd.to_lowercase();
        match lower.find(".exe") {
            Some(i) => cmd[..i + 4].to_string(),
            None => cmd.split_whitespace().next()?.to_string(),
        }
    };
    let p = PathBuf::from(path);
    if p.is_absolute() { Some(p) } else { None }
}

// ------------------------------------------------------------ our own autostart

const AUTOSTART_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const AUTOSTART_NAME: &str = "Task Manager+";

fn command_for(exe: &Path) -> String {
    format!("\"{}\" --minimized", exe.display())
}

fn autostart_command() -> Option<String> {
    Some(command_for(&std::env::current_exe().ok()?))
}

/// Every release has its own file name, so after an update the entry would keep
/// starting the old version. Call at launch: a newer version takes the entry over.
pub fn refresh_autostart() {
    // Development and test copies must never end up in the user's startup.
    if cfg!(debug_assertions) || std::env::var_os("TMPLUS_DATA_DIR").is_some() {
        return;
    }
    if let Ok(exe) = std::env::current_exe()
        && let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(AUTOSTART_KEY, KEY_READ | KEY_SET_VALUE)
    {
        take_over(&key, &exe, env!("CARGO_PKG_VERSION"));
    }
}

/// Point an existing entry at `exe` if it starts an older version or a file that is
/// gone. Never adds an entry, and leaves alone whether Windows has it disabled.
fn take_over(key: &RegKey, exe: &Path, version: &str) -> bool {
    let Ok(command) = key.get_value::<String, _>(AUTOSTART_NAME) else { return false };
    let Some(registered) = exe_from_command(&command) else { return false };
    let outdated = match registered.try_exists() {
        Ok(false) => true,
        Ok(true) => super::exemeta::file_version(&registered).is_some_and(|v| parse_version(&v) < parse_version(version)),
        Err(_) => false,
    };
    outdated && key.set_value(AUTOSTART_NAME, &command_for(exe)).is_ok()
}

/// The leading numbers: "10.0.26100.1 (WinBuild…)" is [10, 0, 26100, 1].
fn parse_version(v: &str) -> Vec<u32> {
    let end = v.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(v.len());
    v[..end].split('.').map_while(|n| n.parse().ok()).collect()
}

/// Whether this executable is registered to start (minimized) at sign-in.
pub fn autostart_enabled() -> bool {
    let Some(want) = autostart_command() else { return false };
    let registered: Option<String> =
        RegKey::predef(HKEY_CURRENT_USER).open_subkey(AUTOSTART_KEY).and_then(|k| k.get_value(AUTOSTART_NAME)).ok();
    registered.is_some_and(|r| r.eq_ignore_ascii_case(&want))
        && is_enabled(0, "Run", AUTOSTART_NAME)
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(AUTOSTART_KEY).map_err(|e| e.to_string())?;
    if on {
        let cmd = autostart_command().ok_or("cannot locate executable")?;
        key.set_value(AUTOSTART_NAME, &cmd).map_err(|e| e.to_string())?;
        // Clear any "disabled" flag left by Settings › Startup apps.
        if let Ok(approved) =
            RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(format!(r"{APPROVED}\Run"), KEY_SET_VALUE)
        {
            let _ = approved.delete_value(AUTOSTART_NAME);
        }
        Ok(())
    } else {
        match key.delete_value(AUTOSTART_NAME) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_versions_take_over_the_startup_entry() {
        // A scratch key, not the real Run key.
        let path = format!(r"Software\TaskManagerPlusTest-{}", std::process::id());
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu.create_subkey(&path).unwrap();
        let entry = || key.get_value::<String, _>(AUTOSTART_NAME).ok();
        let me = Path::new(r"C:\new folder\tm.exe");
        let mine = r#""C:\new folder\tm.exe" --minimized"#;

        let none = (take_over(&key, me, "9999.0.0"), entry());
        // Any installed program with a version stands in for the registered copy (10.x).
        let other = command_for(&PathBuf::from(std::env::var("WINDIR").unwrap()).join(r"System32\notepad.exe"));
        key.set_value(AUTOSTART_NAME, &other).unwrap();
        let older = (take_over(&key, me, "0.3.0"), entry());
        let newer = (take_over(&key, me, "9999.0.0"), entry());
        key.set_value(AUTOSTART_NAME, &command_for(Path::new(r"C:\tmplus-no-such\old.exe"))).unwrap();
        let gone = (take_over(&key, me, "0.3.0"), entry());
        hkcu.delete_subkey_all(&path).unwrap();

        assert_eq!(none, (false, None), "must not turn autostart on");
        assert_eq!(older, (false, Some(other)), "an older copy must not replace a newer one");
        assert_eq!(newer, (true, Some(mine.into())));
        assert_eq!(gone, (true, Some(mine.into())));
    }

    #[test]
    fn versions_compare_as_numbers() {
        let v = parse_version;
        assert!(v("0.3.0") < v("0.10.0") && v("0.3.0") < v("0.3.1") && v("0.9.9") < v("1.0.0"));
        assert_eq!(v("10.0.26100.1 (WinBuild.160101.0800)"), [10, 0, 26100, 1]);
    }
}
