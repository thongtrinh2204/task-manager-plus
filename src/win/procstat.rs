//! CPU, memory and I/O for *every* process from a single system call.
//!
//! Per-process APIs (GetProcessTimes, GetProcessMemoryInfo…) need a handle, and
//! Windows refuses one for protected and system processes unless elevated. That
//! silently hid the biggest consumers: WSL's `vmmemWSL`, Memory Compression,
//! Defender… `NtQuerySystemInformation` reports them all without admin rights.

use std::collections::HashMap;
use std::time::Instant;
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;

const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC0000004u32 as i32;
/// 100 ns ticks between 1601 (FILETIME) and 1970 (Unix).
const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;

#[derive(Clone, Debug, Default)]
pub struct ProcStat {
    pub name: String,
    pub ppid: u32,
    /// Unix seconds; 0 if Windows doesn't report one.
    pub start_time: u64,
    /// Share of the whole machine since the previous sample, 0–100.
    pub cpu: f32,
    /// Working set, bytes.
    pub mem: u64,
    pub vmem: u64,
    /// Bytes per second since the previous sample.
    pub read_bps: f64,
    pub write_bps: f64,
}

/// Running totals from the previous sample, to turn counters into rates.
struct Prev {
    created: i64,
    cpu: i64,
    read: i64,
    write: i64,
}

pub struct Reader {
    buf: Vec<u64>,
    prev: HashMap<u32, Prev>,
    at: Instant,
    cpus: f64,
}

/// The fields we need out of the crate struct's opaque `Reserved1` / `Reserved7`.
fn i64_at(bytes: &[u8; 48], offset: usize) -> i64 {
    i64::from_ne_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

impl Reader {
    pub fn new(cpus: usize) -> Self {
        Self { buf: vec![0; 64 * 1024], prev: HashMap::new(), at: Instant::now(), cpus: cpus.max(1) as f64 }
    }

    /// Usage of every process except the idle process (pid 0), by pid.
    /// Rates are zero for a process's first sample.
    pub fn sample(&mut self) -> HashMap<u32, ProcStat> {
        let mut out = HashMap::new();
        loop {
            let mut needed = 0u32;
            let st = unsafe {
                NtQuerySystemInformation(
                    SystemProcessInformation,
                    self.buf.as_mut_ptr().cast(),
                    (self.buf.len() * 8) as u32,
                    &mut needed,
                )
            };
            if st.0 == STATUS_INFO_LENGTH_MISMATCH {
                // Leave headroom: processes can start between the two calls.
                let want = (needed as usize / 8 + 8 * 1024).max(self.buf.len() + 8 * 1024);
                self.buf.resize(want, 0);
                continue;
            }
            if st.is_err() {
                return out;
            }
            break;
        }
        let now = Instant::now();
        let secs = (now - self.at).as_secs_f64().max(0.001);
        self.at = now;

        let mut seen = HashMap::with_capacity(self.prev.len());
        let base = self.buf.as_ptr().cast::<u8>();
        let mut offset = 0usize;
        loop {
            // SAFETY: the kernel filled the buffer with a chain of 8-byte aligned
            // entries linked by NextEntryOffset, ending with offset 0.
            let e = unsafe { &*base.add(offset).cast::<SYSTEM_PROCESS_INFORMATION>() };
            let pid = e.UniqueProcessId.0 as usize as u32;
            if pid != 0 {
                let created = i64_at(&e.Reserved1, 24);
                let cpu = i64_at(&e.Reserved1, 32) + i64_at(&e.Reserved1, 40);
                let (read, write) = (e.Reserved7[3], e.Reserved7[4]);
                // Same pid but a different creation time is a different process.
                let p = self.prev.get(&pid).filter(|p| p.created == created);
                let rate = |cur: i64, prev: i64| (cur - prev).max(0) as f64 / secs;
                let name = if e.ImageName.Buffer.is_null() {
                    String::new()
                } else {
                    // SAFETY: ImageName points into the same buffer; Length is in bytes.
                    unsafe {
                        String::from_utf16_lossy(std::slice::from_raw_parts(
                            e.ImageName.Buffer.0,
                            e.ImageName.Length as usize / 2,
                        ))
                    }
                };
                out.insert(
                    pid,
                    ProcStat {
                        name,
                        ppid: e.Reserved2 as usize as u32,
                        start_time: ((created - UNIX_EPOCH_TICKS).max(0) / 10_000_000) as u64,
                        cpu: p
                            .map(|p| (rate(cpu, p.cpu) / 1e7 / self.cpus * 100.0).min(100.0) as f32)
                            .unwrap_or(0.0),
                        mem: e.WorkingSetSize as u64,
                        vmem: e.VirtualSize as u64,
                        read_bps: p.map(|p| rate(read, p.read)).unwrap_or(0.0),
                        write_bps: p.map(|p| rate(write, p.write)).unwrap_or(0.0),
                    },
                );
                seen.insert(pid, Prev { created, cpu, read, write });
            }
            if e.NextEntryOffset == 0 {
                break;
            }
            offset += e.NextEntryOffset as usize;
        }
        self.prev = seen;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_processes_it_cannot_open() {
        let s = Reader::new(1).sample();
        // The System process can't be opened without admin rights, but always exists.
        let system = s.get(&4).expect("System process listed");
        assert_eq!(system.name, "System");
        // csrss is a protected process: per-process APIs report 0 bytes for it.
        let csrss = s.values().find(|p| p.name.eq_ignore_ascii_case("csrss.exe")).expect("csrss listed");
        assert!(csrss.mem > 0, "protected process has a working set");
        assert!(csrss.start_time > 1_500_000_000, "plausible start time: {}", csrss.start_time);
        assert!(!s.contains_key(&0), "idle process excluded");
    }

    #[test]
    fn own_cpu_and_io_are_plausible() {
        let me = std::process::id();
        let mut r = Reader::new(1); // one CPU: a busy thread reads as ~100%
        r.sample();
        let file = std::env::temp_dir().join(format!("tmplus-io-{me}.bin"));
        std::fs::write(&file, vec![7u8; 4 << 20]).unwrap();
        let t = Instant::now();
        let mut x = 0u64;
        while t.elapsed().as_millis() < 400 {
            x = std::hint::black_box(x.wrapping_mul(31).wrapping_add(1));
        }
        let s = r.sample();
        let _ = std::fs::remove_file(&file);
        let own = &s[&me];
        assert!(own.cpu > 30.0, "busy loop should show up as CPU, got {}", own.cpu);
        assert!(own.write_bps > 1e6, "4 MB write should show up, got {}", own.write_bps);
        assert!(own.mem > 1 << 20, "working set, got {}", own.mem);
    }
}
