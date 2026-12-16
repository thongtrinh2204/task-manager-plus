//! 7-day performance history: fixed-size binary records appended to a file
//! under %LOCALAPPDATA%. Small enough (~2.5 MB/week) to load whole.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Read, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const RETENTION_SECS: i64 = 7 * 24 * 3600;
/// One record is written per this many seconds (averaged over the window).
pub const RECORD_EVERY_SECS: i64 = 10;

const MAGIC: &[u8; 4] = b"TMPH";
const VERSION: u32 = 1;
pub const FIELDS: usize = 8;
const HEADER: usize = 12;
const RECORD: usize = 8 + FIELDS * 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Cpu = 0,
    MemPct = 1,
    MemUsedGb = 2,
    DiskRead = 3,
    DiskWrite = 4,
    NetRx = 5,
    NetTx = 6,
    Gpu = 7,
}

#[derive(Clone, Copy, Debug)]
pub struct Record {
    pub ts: i64,
    pub v: [f32; FIELDS],
}

impl Record {
    pub fn get(&self, f: Field) -> f32 {
        self.v[f as usize]
    }
}

pub fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn data_dir() -> PathBuf {
    // Override for tests, so they never touch the user's real history/settings.
    if let Some(d) = std::env::var_os("TMPLUS_DATA_DIR") {
        return PathBuf::from(d);
    }
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("TaskManagerPlus")
}

pub fn path() -> PathBuf {
    data_dir().join("history.bin")
}

fn decode(bytes: &[u8]) -> Vec<Record> {
    if bytes.len() < HEADER || &bytes[0..4] != MAGIC {
        return Vec::new();
    }
    let fields = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if fields != FIELDS {
        return Vec::new();
    }
    bytes[HEADER..]
        .chunks_exact(RECORD)
        .map(|c| {
            let ts = i64::from_le_bytes(c[0..8].try_into().unwrap());
            let mut v = [0f32; FIELDS];
            for (i, x) in v.iter_mut().enumerate() {
                let o = 8 + i * 4;
                *x = f32::from_le_bytes(c[o..o + 4].try_into().unwrap());
            }
            Record { ts, v }
        })
        .collect()
}

fn encode(r: &Record, out: &mut Vec<u8>) {
    out.extend_from_slice(&r.ts.to_le_bytes());
    for x in r.v {
        out.extend_from_slice(&x.to_le_bytes());
    }
}

fn header() -> Vec<u8> {
    let mut h = Vec::with_capacity(HEADER);
    h.extend_from_slice(MAGIC);
    h.extend_from_slice(&VERSION.to_le_bytes());
    h.extend_from_slice(&(FIELDS as u32).to_le_bytes());
    h
}

/// All records newer than `since` (unix seconds).
pub fn load(since: i64) -> Vec<Record> {
    let mut bytes = Vec::new();
    if let Ok(mut f) = File::open(path()) {
        let _ = f.read_to_end(&mut bytes);
    }
    let mut recs = decode(&bytes);
    recs.retain(|r| r.ts >= since);
    recs
}

/// Accumulates live samples and appends averaged records.
pub struct Writer {
    file: Option<BufWriter<File>>,
    procs_file: Option<BufWriter<File>>,
    sum: [f64; FIELDS],
    n: u32,
    window_start: i64,
    /// Per process name: summed CPU / disk / GPU, last memory, over the window.
    acc: HashMap<String, [f64; 4]>,
}

impl Writer {
    pub fn open() -> Self {
        let _ = fs::create_dir_all(data_dir());
        prune();
        prune_procs();
        let open = |p: PathBuf, header: Vec<u8>| {
            let fresh = fs::metadata(&p).map(|m| m.len() < header.len() as u64).unwrap_or(true);
            OpenOptions::new().create(true).append(true).open(&p).ok().map(|f| {
                let mut w = BufWriter::new(f);
                if fresh {
                    let _ = w.write_all(&header);
                    let _ = w.flush();
                }
                w
            })
        };
        Writer {
            file: open(path(), header()),
            procs_file: open(procs_path(), procs_header()),
            sum: [0.0; FIELDS],
            n: 0,
            window_start: now_unix(),
            acc: HashMap::new(),
        }
    }

    pub fn push(&mut self, values: [f32; FIELDS], procs: &[crate::sampler::ProcInfo]) {
        for (s, v) in self.sum.iter_mut().zip(values) {
            *s += v as f64;
        }
        self.n += 1;
        let mut mem_now: HashMap<&str, f64> = HashMap::new();
        for p in procs {
            let a = self.acc.entry(p.name.clone()).or_insert([0.0; 4]);
            a[0] += p.cpu as f64;
            a[2] += p.disk_r + p.disk_w;
            a[3] += p.gpu as f64;
            *mem_now.entry(p.name.as_str()).or_default() += p.mem as f64;
        }
        for (name, m) in mem_now {
            if let Some(a) = self.acc.get_mut(name) {
                a[1] = m;
            }
        }
        let now = now_unix();
        if now - self.window_start >= RECORD_EVERY_SECS {
            let n = self.n as f64;
            let mut v = [0f32; FIELDS];
            for (o, s) in v.iter_mut().zip(self.sum) {
                *o = (s / n) as f32;
            }
            if let Some(f) = &mut self.file {
                let mut buf = Vec::with_capacity(RECORD);
                encode(&Record { ts: now, v }, &mut buf);
                let _ = f.write_all(&buf);
                let _ = f.flush();
            }
            let entries = top_entries(&self.acc, n);
            if let Some(f) = &mut self.procs_file {
                let mut buf = Vec::new();
                encode_procs(&ProcRecord { ts: now, entries }, &mut buf);
                let _ = f.write_all(&buf);
                let _ = f.flush();
            }
            self.sum = [0.0; FIELDS];
            self.n = 0;
            self.acc.clear();
            self.window_start = now;
        }
    }
}

// ------------------------------------------------------------ per-process records

/// The heaviest processes (by name) during one record window.
#[derive(Clone, Debug)]
pub struct ProcRecord {
    pub ts: i64,
    pub entries: Vec<ProcEntry>,
}

#[derive(Clone, Debug)]
pub struct ProcEntry {
    pub name: String,
    /// Average share of total CPU, 0–100.
    pub cpu: f32,
    /// Working set at the end of the window, bytes.
    pub mem: f32,
    /// Average disk read + write, bytes/s.
    pub disk: f32,
    /// Average GPU, 0–100.
    pub gpu: f32,
}

const PROCS_MAGIC: &[u8; 4] = b"TMPP";

pub fn procs_path() -> PathBuf {
    data_dir().join("processes.bin")
}

fn procs_header() -> Vec<u8> {
    let mut h = Vec::new();
    h.extend_from_slice(PROCS_MAGIC);
    h.extend_from_slice(&1u32.to_le_bytes());
    h
}

/// Union of the top consumers by CPU, memory, disk and GPU.
fn top_entries(acc: &HashMap<String, [f64; 4]>, n: f64) -> Vec<ProcEntry> {
    let all: Vec<ProcEntry> = acc
        .iter()
        .map(|(name, a)| ProcEntry {
            name: name.clone(),
            cpu: (a[0] / n) as f32,
            mem: a[1] as f32,
            disk: (a[2] / n) as f32,
            gpu: (a[3] / n) as f32,
        })
        .collect();
    let mut keep: Vec<usize> = Vec::new();
    let mut pick = |key: &dyn Fn(&ProcEntry) -> f32, count: usize| {
        let mut idx: Vec<usize> = (0..all.len()).filter(|&i| key(&all[i]) > 0.0).collect();
        idx.sort_by(|&a, &b| key(&all[b]).total_cmp(&key(&all[a])));
        for i in idx.into_iter().take(count) {
            if !keep.contains(&i) {
                keep.push(i);
            }
        }
    };
    pick(&|e| e.cpu, 6);
    pick(&|e| e.mem, 6);
    pick(&|e| e.disk, 4);
    pick(&|e| e.gpu, 4);
    keep.into_iter().map(|i| all[i].clone()).collect()
}

fn encode_procs(r: &ProcRecord, out: &mut Vec<u8>) {
    out.extend_from_slice(&r.ts.to_le_bytes());
    out.push(r.entries.len().min(255) as u8);
    for e in r.entries.iter().take(255) {
        let name = e.name.as_bytes();
        let len = name.len().min(255);
        out.push(len as u8);
        out.extend_from_slice(&name[..len]);
        for x in [e.cpu, e.mem, e.disk, e.gpu] {
            out.extend_from_slice(&x.to_le_bytes());
        }
    }
}

fn decode_procs(bytes: &[u8]) -> Vec<ProcRecord> {
    let mut out = Vec::new();
    if bytes.len() < 8 || &bytes[0..4] != PROCS_MAGIC {
        return out;
    }
    let mut i = 8;
    let f32_at = |b: &[u8], i: usize| f32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    while i + 9 <= bytes.len() {
        let ts = i64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let count = bytes[i + 8] as usize;
        i += 9;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            if i >= bytes.len() {
                return out; // truncated tail (e.g. power loss mid-write)
            }
            let len = bytes[i] as usize;
            if i + 1 + len + 16 > bytes.len() {
                return out;
            }
            let name = String::from_utf8_lossy(&bytes[i + 1..i + 1 + len]).to_string();
            let o = i + 1 + len;
            entries.push(ProcEntry {
                name,
                cpu: f32_at(bytes, o),
                mem: f32_at(bytes, o + 4),
                disk: f32_at(bytes, o + 8),
                gpu: f32_at(bytes, o + 12),
            });
            i = o + 16;
        }
        out.push(ProcRecord { ts, entries });
    }
    out
}

pub fn load_procs(since: i64) -> Vec<ProcRecord> {
    let mut recs = fs::read(procs_path()).map(|b| decode_procs(&b)).unwrap_or_default();
    recs.retain(|r| r.ts >= since);
    recs
}

fn prune_procs() {
    let p = procs_path();
    let Ok(bytes) = fs::read(&p) else { return };
    let recs = decode_procs(&bytes);
    let cutoff = now_unix() - RETENTION_SECS;
    if bytes.len() >= 8 && &bytes[0..4] == PROCS_MAGIC && recs.first().is_none_or(|r| r.ts >= cutoff) {
        return;
    }
    let mut out = procs_header();
    for r in recs.iter().filter(|r| r.ts >= cutoff) {
        encode_procs(r, &mut out);
    }
    let tmp = p.with_extension("tmp");
    if fs::write(&tmp, &out).is_ok() {
        let _ = fs::rename(&tmp, &p);
    }
}

/// Drop records older than the retention window (rewrites the file atomically).
fn prune() {
    let p = path();
    let Ok(bytes) = fs::read(&p) else { return };
    let recs = decode(&bytes);
    let cutoff = now_unix() - RETENTION_SECS;
    let valid_header = bytes.len() >= HEADER && &bytes[0..4] == MAGIC;
    if valid_header && recs.first().is_none_or(|r| r.ts >= cutoff) {
        return;
    }
    let mut out = header();
    for r in recs.iter().filter(|r| r.ts >= cutoff) {
        encode(r, &mut out);
    }
    let tmp = p.with_extension("tmp");
    if fs::write(&tmp, &out).is_ok() {
        let _ = fs::rename(&tmp, &p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, cpu: f32, mem: f32) -> ProcEntry {
        ProcEntry { name: name.into(), cpu, mem, disk: 0.0, gpu: 0.0 }
    }

    #[test]
    fn proc_records_round_trip() {
        let recs = vec![
            ProcRecord { ts: 100, entries: vec![entry("a.exe", 12.5, 1e9), entry("ünïcode.exe", 0.0, 5e6)] },
            ProcRecord { ts: 110, entries: vec![] },
        ];
        let mut bytes = procs_header();
        for r in &recs {
            encode_procs(r, &mut bytes);
        }
        let back = decode_procs(&bytes);
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].ts, 100);
        assert_eq!(back[0].entries[1].name, "ünïcode.exe");
        assert_eq!(back[0].entries[0].cpu, 12.5);
        assert!(back[1].entries.is_empty());
    }

    #[test]
    fn truncated_tail_is_ignored() {
        let mut bytes = procs_header();
        encode_procs(&ProcRecord { ts: 1, entries: vec![entry("a.exe", 1.0, 1.0)] }, &mut bytes);
        let good = bytes.len();
        encode_procs(&ProcRecord { ts: 2, entries: vec![entry("b.exe", 1.0, 1.0)] }, &mut bytes);
        bytes.truncate(good + 12); // power loss mid-record
        let back = decode_procs(&bytes);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].ts, 1);
    }

    #[test]
    fn top_entries_union_of_leaders() {
        let mut acc = HashMap::new();
        // name -> [cpu_sum, mem_last, disk_sum, gpu_sum]
        for i in 0..20 {
            acc.insert(format!("p{i}.exe"), [i as f64, (20 - i) as f64 * 1e6, 0.0, 0.0]);
        }
        let top = top_entries(&acc, 1.0);
        let names: Vec<&str> = top.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"p19.exe"), "top CPU kept");
        assert!(names.contains(&"p0.exe"), "top memory kept");
        assert!(top.len() <= 12);
    }

    #[test]
    fn metric_records_round_trip() {
        let mut v = [0f32; FIELDS];
        v[Field::Cpu as usize] = 42.0;
        let mut bytes = header();
        encode(&Record { ts: 7, v }, &mut bytes);
        let back = decode(&bytes);
        assert_eq!(back[0].get(Field::Cpu), 42.0);
    }
}
