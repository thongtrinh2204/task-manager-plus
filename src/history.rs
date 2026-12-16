//! 7-day performance history: fixed-size binary records appended to a file
//! under %LOCALAPPDATA%. Small enough (~2.5 MB/week) to load whole.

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
    sum: [f64; FIELDS],
    n: u32,
    window_start: i64,
}

impl Writer {
    pub fn open() -> Self {
        let _ = fs::create_dir_all(data_dir());
        prune();
        let p = path();
        let fresh = fs::metadata(&p).map(|m| m.len() < HEADER as u64).unwrap_or(true);
        let file = OpenOptions::new().create(true).append(true).open(&p).ok().map(|f| {
            let mut w = BufWriter::new(f);
            if fresh {
                let _ = w.write_all(&header());
                let _ = w.flush();
            }
            w
        });
        Writer { file, sum: [0.0; FIELDS], n: 0, window_start: now_unix() }
    }

    pub fn push(&mut self, values: [f32; FIELDS]) {
        for (s, v) in self.sum.iter_mut().zip(values) {
            *s += v as f64;
        }
        self.n += 1;
        let now = now_unix();
        if now - self.window_start >= RECORD_EVERY_SECS {
            let mut v = [0f32; FIELDS];
            for (o, s) in v.iter_mut().zip(self.sum) {
                *o = (s / self.n as f64) as f32;
            }
            if let Some(f) = &mut self.file {
                let mut buf = Vec::with_capacity(RECORD);
                encode(&Record { ts: now, v }, &mut buf);
                let _ = f.write_all(&buf);
                let _ = f.flush();
            }
            self.sum = [0.0; FIELDS];
            self.n = 0;
            self.window_start = now;
        }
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
