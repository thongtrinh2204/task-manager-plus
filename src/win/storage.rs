//! What takes up space: scans a drive or folder for its largest folders and files.
//!
//! Sizes are *on disk* (allocated), because file lengths mislead: a sparse WSL disk
//! image or a cloud-only OneDrive file can claim far more than it occupies, and the
//! same data can have several names (hard links, all over `Windows\WinSxS`). Junctions
//! and symbolic links are not followed, so nothing is counted twice.

#[cfg(test)]
use super::wide;
use std::collections::HashSet;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, ERROR_NO_MORE_FILES, HANDLE};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
use windows::core::PCWSTR;

/// Smaller files and folders only count towards the totals of the folder they are in.
/// Keeps a scan of a million files down to a few MB of memory.
pub const MIN_SIZE: u64 = 1024 * 1024;
const MAX_THREADS: usize = 8;
/// How many unreadable folders to remember by name.
const UNREADABLE_KEEP: usize = 200;
const BUF_BYTES: usize = 64 * 1024;
/// Reparse tags with this bit stand for another place (junction, symlink, mount point).
/// Others, such as OneDrive's, sit on ordinary folders that should be scanned.
const NAME_SURROGATE: u32 = 0x2000_0000;
/// Volume flag from winnt.h; the `windows` crate leaves it out.
const FILE_SUPPORTS_HARD_LINKS: u32 = 0x0040_0000;
/// 100 ns ticks between 1601 (FILETIME) and 1970 (Unix).
const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;

/// Live counters for the UI, and the way to stop a scan.
#[derive(Default)]
pub struct Progress {
    pub cancel: AtomicBool,
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
}

/// A folder of at least [`MIN_SIZE`], subfolders included in its numbers.
#[derive(Clone, Debug)]
pub struct Dir {
    pub name: String,
    /// Index into [`Tree::dirs`]; the root is its own parent.
    pub parent: u32,
    pub on_disk: u64,
    /// Sum of file lengths.
    pub length: u64,
    pub files: u64,
}

/// A file of at least [`MIN_SIZE`] on disk.
#[derive(Clone, Debug)]
pub struct File {
    pub name: String,
    pub dir: u32,
    pub on_disk: u64,
    pub length: u64,
    /// Unix seconds.
    pub modified: i64,
    /// Names this file has on the drive; more than one means hard links.
    pub links: u32,
}

pub struct Tree {
    pub root: PathBuf,
    /// Parents come before their children; `[0]` is the scanned folder.
    pub dirs: Vec<Dir>,
    pub files: Vec<File>,
    /// Folders seen, including those too small to list.
    pub dir_count: u64,
    pub unreadable: Vec<String>,
    pub unreadable_count: u64,
    pub took: Duration,
}

impl Tree {
    pub fn dir_path(&self, dir: u32) -> PathBuf {
        let mut names = Vec::new();
        let mut i = dir;
        while i != 0 {
            names.push(&self.dirs[i as usize].name);
            i = self.dirs[i as usize].parent;
        }
        let mut p = self.root.clone();
        p.extend(names.into_iter().rev());
        p
    }

    pub fn file_path(&self, file: u32) -> PathBuf {
        let f = &self.files[file as usize];
        self.dir_path(f.dir).join(&f.name)
    }

    /// Folders worth looking at on their own: skips the scanned folder itself, and
    /// folders that are only big because of one subfolder (which is listed instead).
    pub fn notable_dirs(&self) -> Vec<u32> {
        let mut biggest_child = vec![0u64; self.dirs.len()];
        for d in self.dirs.iter().skip(1) {
            let b = &mut biggest_child[d.parent as usize];
            *b = (*b).max(d.on_disk);
        }
        (1..self.dirs.len()).filter(|&i| biggest_child[i] < self.dirs[i].on_disk / 5 * 4).map(|i| i as u32).collect()
    }
}

// ------------------------------------------------------------------ scanning

struct Work {
    id: u32,
    parent: u32,
    /// Full path in `\\?\` form, without a trailing backslash.
    path: Vec<u16>,
    name: String,
}

#[derive(Default)]
struct Queue {
    stack: Vec<Work>,
    /// Workers that may still add to the stack.
    busy: usize,
}

struct RawDir {
    id: u32,
    dir: Dir,
}

/// Where a file ID was seen, to spot several names for the same data.
struct Seen {
    file_id: i64,
    on_disk: u64,
    length: u64,
    dir: u32,
    /// Index into the worker's (later: the merged) file list.
    file: Option<u32>,
}

#[derive(Default)]
struct Found {
    dirs: Vec<RawDir>,
    files: Vec<File>,
    seen: Vec<Seen>,
    unreadable: Vec<String>,
    unreadable_count: u64,
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// `path` must be NUL-terminated.
fn open(path: &[u16], access: u32, flags: FILE_FLAGS_AND_ATTRIBUTES) -> windows::core::Result<Handle> {
    debug_assert_eq!(path.last(), Some(&0));
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    unsafe { CreateFileW(PCWSTR(path.as_ptr()), access, share, None, OPEN_EXISTING, flags, None).map(Handle) }
}

fn open_dir(path: &[u16]) -> windows::core::Result<Handle> {
    let mut p = path.to_vec();
    p.extend([b'\\' as u16, 0]);
    open(&p, FILE_LIST_DIRECTORY.0, FILE_FLAG_BACKUP_SEMANTICS)
}

/// Turn what the user typed into an absolute path.
pub fn normalize(input: &str) -> Option<PathBuf> {
    let s = input.trim().trim_matches('"').trim();
    if s.is_empty() {
        return None;
    }
    // "C:" alone means "the current folder on C:", which nobody expects here.
    let s = if s.len() == 2 && s.ends_with(':') { format!("{s}\\") } else { s.to_string() };
    std::path::absolute(s).ok()
}

/// `\\?\` form, so paths longer than 260 characters work.
fn verbatim(path: &Path) -> Vec<u16> {
    let raw: Vec<u16> = path.as_os_str().encode_wide().collect();
    let starts = |p: &str| raw.starts_with(&p.encode_utf16().collect::<Vec<_>>());
    let mut out: Vec<u16> = if starts(r"\\?\") || starts(r"\\.\") {
        raw
    } else if starts(r"\\") {
        r"\\?\UNC\".encode_utf16().chain(raw[2..].iter().copied()).collect()
    } else {
        r"\\?\".encode_utf16().chain(raw.iter().copied()).collect()
    };
    while out.last() == Some(&(b'\\' as u16)) {
        out.pop();
    }
    out
}

/// Scan `root` and everything below it. `Ok(None)` if cancelled.
pub fn scan(root: &Path, progress: &Progress) -> Result<Option<Tree>, String> {
    let started = Instant::now();
    let path = verbatim(root);
    // Opening it first gives a proper message for a missing or forbidden folder.
    let unique_ids = {
        let h = open_dir(&path).map_err(|e| format!("{}: {}", root.display(), e.message()))?;
        let mut flags = 0u32;
        // File IDs are only reliable where hard links exist; others can't have duplicates.
        let known = unsafe { GetVolumeInformationByHandleW(h.0, None, None, None, Some(&mut flags), None).is_ok() };
        known && flags & FILE_SUPPORTS_HARD_LINKS != 0
    };

    let queue = Mutex::new(Queue { stack: vec![Work { id: 0, parent: 0, path, name: root.display().to_string() }], busy: 0 });
    let wake = Condvar::new();
    let next_id = AtomicU32::new(1);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(2, MAX_THREADS);
    let found: Vec<Found> = std::thread::scope(|s| {
        let workers: Vec<_> =
            (0..threads).map(|_| s.spawn(|| worker(&queue, &wake, &next_id, unique_ids, progress))).collect();
        workers.into_iter().map(|w| w.join().unwrap_or_default()).collect()
    });
    if progress.cancel.load(Relaxed) {
        return Ok(None);
    }
    let mut tree = build(root, found)?;
    tree.took = started.elapsed();
    Ok(Some(tree))
}

fn worker(queue: &Mutex<Queue>, wake: &Condvar, next_id: &AtomicU32, unique_ids: bool, progress: &Progress) -> Found {
    // Stay out of the way of whatever the user is doing meanwhile.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    let mut found = Found::default();
    let mut buf = vec![0u64; BUF_BYTES / 8];
    loop {
        let work = {
            let mut q = queue.lock().unwrap();
            loop {
                if let Some(w) = q.stack.pop() {
                    q.busy += 1;
                    break w;
                }
                if q.busy == 0 {
                    return found;
                }
                q = wake.wait(q).unwrap();
            }
        };
        let children = list(work, next_id, unique_ids, progress, &mut buf, &mut found);
        let mut q = queue.lock().unwrap();
        q.busy -= 1;
        if progress.cancel.load(Relaxed) {
            q.stack.clear();
        } else {
            q.stack.extend(children);
        }
        drop(q);
        wake.notify_all();
    }
}

/// Read one folder; returns its subfolders.
fn list(work: Work, next_id: &AtomicU32, unique_ids: bool, progress: &Progress, buf: &mut [u64], found: &mut Found) -> Vec<Work> {
    let Work { id, parent, path, name } = work;
    let mut dir = Dir { name, parent, on_disk: 0, length: 0, files: 0 };
    let mut children = Vec::new();
    let mut readable = false;
    if let Ok(h) = open_dir(&path) {
        loop {
            let size = std::mem::size_of_val(buf);
            let r = unsafe { GetFileInformationByHandleEx(h.0, FileIdBothDirectoryInfo, buf.as_mut_ptr().cast(), size as u32) };
            if let Err(e) = r {
                readable = e.code() == ERROR_NO_MORE_FILES.to_hresult();
                break;
            }
            if progress.cancel.load(Relaxed) {
                return Vec::new();
            }
            for (e, name) in entries(buf) {
                let attrs = FILE_FLAGS_AND_ATTRIBUTES(e.FileAttributes);
                // For reparse points this field holds the tag instead of the EA size.
                let link = attrs.contains(FILE_ATTRIBUTE_REPARSE_POINT) && e.EaSize & NAME_SURROGATE != 0;
                if link || name == [b'.' as u16] || name == [b'.' as u16; 2] {
                    continue;
                }
                if attrs.contains(FILE_ATTRIBUTE_DIRECTORY) {
                    // Not downloaded yet: nothing on disk, and opening it would fetch it.
                    if attrs.contains(FILE_ATTRIBUTE_RECALL_ON_OPEN) {
                        continue;
                    }
                    let mut p = Vec::with_capacity(path.len() + 1 + name.len());
                    p.extend_from_slice(&path);
                    p.push(b'\\' as u16);
                    p.extend_from_slice(name);
                    children.push(Work { id: next_id.fetch_add(1, Relaxed), parent: id, path: p, name: String::from_utf16_lossy(name) });
                    continue;
                }
                let mut on_disk = e.AllocationSize.max(0) as u64;
                let mut length = e.EndOfFile.max(0) as u64;
                let mut links = 1;
                // The listing lags behind for files that are open or hard-linked; one still
                // being written can even show as empty. Ask those that matter directly.
                if (on_disk >= MIN_SIZE || length == 0)
                    && let Some(s) = standard_info(&path, name)
                {
                    on_disk = s.AllocationSize.max(0) as u64;
                    length = s.EndOfFile.max(0) as u64;
                    links = s.NumberOfLinks;
                }
                dir.files += 1;
                dir.on_disk += on_disk;
                dir.length += length;
                progress.bytes.fetch_add(on_disk, Relaxed);
                let file = (on_disk >= MIN_SIZE).then(|| {
                    let modified = (e.LastWriteTime - UNIX_EPOCH_TICKS) / 10_000_000;
                    found.files.push(File { name: String::from_utf16_lossy(name), dir: id, on_disk, length, modified, links });
                    found.files.len() as u32 - 1
                });
                // -1 is Windows' "doesn't fit in 64 bits". Empty files can't skew anything.
                if unique_ids && on_disk > 0 && e.FileId != 0 && e.FileId != -1 {
                    found.seen.push(Seen { file_id: e.FileId, on_disk, length, dir: id, file });
                }
            }
        }
    }
    if !readable {
        found.unreadable_count += 1;
        if found.unreadable.len() < UNREADABLE_KEEP {
            found.unreadable.push(String::from_utf16_lossy(&path).replacen(r"\\?\UNC\", r"\\", 1).replacen(r"\\?\", "", 1));
        }
    }
    progress.files.fetch_add(dir.files, Relaxed);
    progress.dirs.fetch_add(1, Relaxed);
    found.dirs.push(RawDir { id, dir });
    children
}

/// Walk the variable-length records Windows wrote to `buf`.
fn entries(buf: &[u64]) -> impl Iterator<Item = (FILE_ID_BOTH_DIR_INFO, &[u16])> {
    let bytes = std::mem::size_of_val(buf);
    let header = std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
    let mut next = Some(0usize);
    std::iter::from_fn(move || {
        let at = next?;
        if at + std::mem::size_of::<FILE_ID_BOTH_DIR_INFO>() > bytes {
            return None;
        }
        // SAFETY: the record header was just checked to be inside `buf`; the name is below.
        unsafe {
            let p = buf.as_ptr().cast::<u8>().add(at);
            let e = p.cast::<FILE_ID_BOTH_DIR_INFO>().read_unaligned();
            next = (e.NextEntryOffset != 0).then(|| at + e.NextEntryOffset as usize);
            let len = (e.FileNameLength as usize).min(bytes - at - header) / 2;
            Some((e, std::slice::from_raw_parts(p.add(header).cast::<u16>(), len)))
        }
    })
}

/// Current size and link count straight from the file. Asks for no access to the
/// contents, so it works on files in use and never downloads cloud files.
fn standard_info(dir: &[u16], name: &[u16]) -> Option<FILE_STANDARD_INFO> {
    let mut p = Vec::with_capacity(dir.len() + name.len() + 2);
    p.extend_from_slice(dir);
    p.push(b'\\' as u16);
    p.extend_from_slice(name);
    p.push(0);
    let h = open(&p, FILE_READ_ATTRIBUTES.0, FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL).ok()?;
    let mut info = FILE_STANDARD_INFO::default();
    let size = std::mem::size_of_val(&info) as u32;
    unsafe { GetFileInformationByHandleEx(h.0, FileStandardInfo, (&raw mut info).cast(), size).ok()? };
    Some(info)
}

// ------------------------------------------------------------------ totals

fn build(root: &Path, found: Vec<Found>) -> Result<Tree, String> {
    let mut raw = Vec::new();
    let mut files: Vec<File> = Vec::new();
    let mut seen: Vec<Seen> = Vec::new();
    let mut unreadable = Vec::new();
    let mut unreadable_count = 0;
    for f in found {
        let base = files.len() as u32;
        raw.extend(f.dirs);
        files.extend(f.files);
        seen.extend(f.seen.into_iter().map(|s| Seen { file: s.file.map(|i| i + base), ..s }));
        unreadable.extend(f.unreadable);
        unreadable_count += f.unreadable_count;
    }
    // Every ID handed out was scanned exactly once, so after sorting ID == index.
    raw.sort_unstable_by_key(|d| d.id);
    if raw.is_empty() || raw.iter().enumerate().any(|(i, d)| d.id as usize != i) {
        return Err("the scan stopped unexpectedly".into());
    }
    let mut dirs: Vec<Dir> = raw.into_iter().map(|d| d.dir).collect();
    unreadable.sort();
    unreadable.truncate(UNREADABLE_KEEP);

    let dropped = count_links_once(&mut dirs, &mut seen);
    drop(seen);

    // Children have higher IDs than their parents: one pass backwards adds everything up.
    for i in (1..dirs.len()).rev() {
        let (on_disk, length, n) = (dirs[i].on_disk, dirs[i].length, dirs[i].files);
        let parent = dirs[i].parent as usize;
        let p = &mut dirs[parent];
        p.on_disk += on_disk;
        p.length += length;
        p.files += n;
    }

    // Keep what's big enough to list. A kept folder's parents are at least as big.
    let dir_count = dirs.len() as u64;
    let mut new_id = vec![0u32; dirs.len()];
    let mut kept: Vec<Dir> = Vec::new();
    for (i, mut d) in dirs.into_iter().enumerate() {
        if i == 0 || d.on_disk >= MIN_SIZE {
            new_id[i] = kept.len() as u32;
            d.parent = new_id[d.parent as usize];
            kept.push(d);
        }
    }
    kept.shrink_to_fit();
    let files = files
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !dropped.contains(&(*i as u32)))
        .map(|(_, f)| File { dir: new_id[f.dir as usize], ..f })
        .collect();
    Ok(Tree { root: root.to_path_buf(), dirs: kept, files, dir_count, unreadable, unreadable_count, took: Duration::ZERO })
}

/// Files with several names are credited to the first folder by path, so results
/// don't depend on which thread got there first. Returns the files to leave out.
fn count_links_once(dirs: &mut [Dir], seen: &mut [Seen]) -> HashSet<u32> {
    let path = |dirs: &[Dir], mut i: u32| {
        let mut names = Vec::new();
        while i != 0 {
            names.push(dirs[i as usize].name.to_lowercase());
            i = dirs[i as usize].parent;
        }
        names.reverse();
        names
    };
    let mut dropped = HashSet::new();
    seen.sort_unstable_by_key(|s| s.file_id);
    for run in seen.chunk_by(|a, b| a.file_id == b.file_id).filter(|r| r.len() > 1) {
        let keep = (0..run.len()).min_by_key(|&i| path(dirs, run[i].dir)).unwrap_or(0);
        for (i, s) in run.iter().enumerate() {
            if i != keep {
                let d = &mut dirs[s.dir as usize];
                d.on_disk -= s.on_disk;
                d.length -= s.length;
                if let Some(f) = s.file {
                    dropped.insert(f);
                }
            }
        }
    }
    dropped
}

/// Size on disk as Windows Explorer computes it, to check our numbers against.
#[cfg(test)]
fn explorer_size_on_disk(path: &Path) -> u64 {
    let mut high = 0u32;
    let low = unsafe { GetCompressedFileSizeW(PCWSTR(wide(&path.to_string_lossy()).as_ptr()), Some(&mut high)) };
    (high as u64) << 32 | low as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const MB: usize = 1024 * 1024;

    /// A throwaway folder, removed when dropped.
    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("tmplus-storage-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn file(&self, rel: &str, size: usize) -> PathBuf {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, vec![7u8; size]).unwrap();
            p
        }
        fn scan(&self) -> Tree {
            scan(&self.0, &Progress::default()).unwrap().unwrap()
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir<'a>(t: &'a Tree, name: &str) -> &'a Dir {
        t.dirs.iter().find(|d| d.name == name).unwrap_or_else(|| panic!("{name} not listed"))
    }

    #[test]
    fn adds_up_and_lists_big_items() {
        let t = Temp::new("sum");
        t.file("a/big.bin", 5 * MB);
        t.file("a/deep/er/bigger.bin", 7 * MB);
        t.file("b/small.txt", 5000);
        let s = t.scan();
        assert_eq!(s.dirs[0].length, 12 * MB as u64 + 5000);
        assert_eq!((s.dirs[0].files, s.dir_count, s.unreadable_count), (3, 5, 0));
        assert_eq!(dir(&s, "a").length, 12 * MB as u64);
        assert_eq!(dir(&s, "deep").files, 1);
        assert!(s.dirs.iter().all(|d| d.name != "b"), "too small to list");
        let i = s.files.iter().position(|f| f.name == "bigger.bin").unwrap();
        assert_eq!(s.file_path(i as u32), t.0.join(r"a\deep\er\bigger.bin"));
        // "deep" is big only because of "er"; "a" also holds big.bin itself.
        let notable: Vec<_> = s.notable_dirs().iter().map(|&i| s.dirs[i as usize].name.clone()).collect();
        assert!(notable.contains(&"a".into()) && notable.contains(&"er".into()) && !notable.contains(&"deep".into()), "{notable:?}");
    }

    #[test]
    fn hard_links_count_once_and_junctions_are_skipped() {
        let t = Temp::new("links");
        let f = t.file("one/data.bin", 4 * MB);
        std::fs::create_dir_all(t.0.join("two")).unwrap();
        std::fs::hard_link(&f, t.0.join("two/same.bin")).unwrap();
        let ok = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([t.0.join("loop"), t.0.clone()])
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "could not create the junction");
        let s = t.scan();
        // The junction must go before the folder is removed.
        std::fs::remove_dir(t.0.join("loop")).unwrap();
        assert_eq!(s.dirs[0].length, 4 * MB as u64);
        assert_eq!(s.files.len(), 1);
        assert_eq!((s.files[0].name.as_str(), s.files[0].links), ("data.bin", 2));
    }

    #[test]
    fn size_on_disk_matches_explorer() {
        let t = Temp::new("disk");
        let plain = t.file("plain.bin", 3 * MB + 1);
        let packed = t.file("packed.bin", 40 * MB);
        let ok = std::process::Command::new("compact").arg("/c").arg(&packed).output().unwrap().status.success();
        assert!(ok, "could not compress the file");
        let s = t.scan();
        for p in [&plain, &packed] {
            let name = p.file_name().unwrap().to_string_lossy();
            let f = s.files.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("{name} not listed"));
            // Explorer doesn't round up to whole clusters.
            assert!(f.on_disk.abs_diff(explorer_size_on_disk(p)) < 4096, "{name}: {} vs {}", f.on_disk, explorer_size_on_disk(p));
        }
        assert!(s.dirs[0].on_disk < s.dirs[0].length);
    }

    #[test]
    fn sees_files_still_being_written() {
        let t = Temp::new("open");
        let mut f = std::fs::File::create(t.0.join("growing.log")).unwrap();
        f.write_all(&vec![1u8; 6 * MB]).unwrap();
        let s = t.scan();
        assert_eq!(s.dirs[0].length, 6 * MB as u64);
    }

    #[test]
    fn long_paths_and_errors() {
        let t = Temp::new("long");
        let rel = vec!["x".repeat(60); 6].join("\\");
        let deep = PathBuf::from(format!(r"\\?\{}\{rel}", t.0.display()));
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("f.bin"), vec![0u8; 2 * MB]).unwrap();
        assert_eq!(t.scan().dirs[0].length, 2 * MB as u64);
        std::fs::remove_dir_all(format!(r"\\?\{}", t.0.display())).unwrap();
        assert!(scan(&t.0.join("missing"), &Progress::default()).is_err());
        assert_eq!(normalize(" \"C:\" ").unwrap(), Path::new(r"C:\"));
        assert!(normalize("  ").is_none());
    }

    #[test]
    fn can_be_cancelled() {
        let t = Temp::new("cancel");
        t.file("a/b/c.bin", 10);
        let p = Progress::default();
        p.cancel.store(true, Relaxed);
        assert!(scan(&t.0, &p).unwrap().is_none());
    }

    /// Not a test of ours: `TMPLUS_SCAN=C:\ cargo test real_scan -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_scan() {
        let root = normalize(&std::env::var("TMPLUS_SCAN").unwrap()).unwrap();
        let s = scan(&root, &Progress::default()).unwrap().unwrap();
        let r = &s.dirs[0];
        println!("on disk {} length {} files {} dirs {} unreadable {} took {:?}", r.on_disk, r.length, r.files, s.dir_count, s.unreadable_count, s.took);
        println!("listed: {} dirs, {} files", s.dirs.len(), s.files.len());
        println!("private now {:.1} MB", crate::win::process::private_bytes() as f64 / MB as f64);
    }
}
