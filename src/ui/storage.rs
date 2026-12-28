//! Storage tab: what takes up space on a drive or in a folder.

use super::{Job, copy, dim, right, widgets};
use crate::app::{Cx, Nav};
use crate::theme;
use crate::win::process;
use crate::win::storage::{self, MIN_SIZE, Progress, Tree};
use chrono::{Local, TimeZone};
use eframe::egui::{self, Align, Layout, RichText, Sense, pos2, vec2};
use egui_extras::{Column, TableBuilder};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

/// Rows in the "largest" lists.
const TOP: usize = 1000;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Mode {
    #[default]
    Browse,
    Folders,
    Files,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum SortBy {
    Name,
    #[default]
    Size,
    Files,
    Modified,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Item {
    Dir(u32),
    File(u32),
    /// Everything in the folder that's too small to list.
    Rest,
}

struct Row {
    item: Item,
    name: String,
    location: String,
    on_disk: u64,
    length: u64,
    files: Option<u64>,
    modified: Option<i64>,
    links: u32,
}

/// What the row list was built from; rebuilt when any of it changes.
#[derive(Clone, PartialEq, Default)]
struct Key {
    scan: u32,
    mode: Mode,
    dir: u32,
    sort: SortBy,
    asc: bool,
    filter: String,
}

#[derive(Default)]
pub struct View {
    path: String,
    job: Job<Result<Option<Tree>, String>>,
    progress: Arc<Progress>,
    /// Folder being scanned, or last scanned.
    target: PathBuf,
    /// Used bytes on the drive being scanned, to show how far along it is.
    expected: Option<u64>,
    tree: Option<Tree>,
    finished: String,
    error: Option<String>,
    /// Scan number, mode, folder, sorting.
    key: Key,
    built: Option<Key>,
    rows: Vec<Row>,
    selected: Option<Item>,
    scroll_to: bool,
}

impl View {
    pub fn start_scan(&mut self, ctx: &egui::Context, path: PathBuf, expected: Option<u64>) {
        if self.job.running() {
            return;
        }
        self.path = path.display().to_string();
        self.target = path.clone();
        self.expected = expected;
        self.error = None;
        self.progress = Arc::default();
        let progress = self.progress.clone();
        self.job.spawn(ctx, move || storage::scan(&path, &progress));
    }

    fn poll(&mut self) {
        match self.job.poll() {
            Some(Ok(Some(tree))) => {
                self.tree = Some(tree);
                self.finished = Local::now().format("%H:%M").to_string();
                self.key = Key { scan: self.key.scan + 1, mode: self.key.mode, ..Default::default() };
                self.selected = None;
            }
            Some(Ok(None)) => {} // cancelled: keep showing the previous results
            Some(Err(e)) => self.error = Some(e),
            None => {}
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        let ctx = ui.ctx().clone();
        self.poll();
        let mut start: Option<(PathBuf, Option<u64>)> = None;

        // Drag & drop anywhere on the window while this tab is open.
        if let Some(p) = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).find(|p| p.is_dir())) {
            start = Some((p, None));
        }

        ui.label(RichText::new("What is taking up space?").size(16.0).strong());
        ui.label(dim("Pick a drive, or drop or paste a folder. Scanning only reads folder listings; nothing is changed."));
        ui.add_space(6.0);

        let running = self.job.running();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
            let mut disks: Vec<_> = cx.snap.disks.iter().collect();
            disks.sort_by_key(|d| &d.mount);
            for d in disks {
                let current = PathBuf::from(&d.mount) == self.target;
                if drive_card(ui, d, current).clicked() && !running {
                    start = Some((PathBuf::from(&d.mount), Some(d.total.saturating_sub(d.avail))));
                }
            }
        });
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.path)
                    .hint_text(r"C:\Users\you\Downloads")
                    .desired_width((ui.available_width() - 110.0).max(100.0)),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if running {
                if ui.button("Cancel").clicked() {
                    self.progress.cancel.store(true, Relaxed);
                }
            } else if (ui.button("Scan").clicked() || enter)
                && let Some(p) = storage::normalize(&self.path)
            {
                let drive = cx.snap.disks.iter().find(|d| PathBuf::from(&d.mount) == p);
                start = Some((p, drive.map(|d| d.total.saturating_sub(d.avail))));
            }
        });
        ui.add_space(6.0);

        if running {
            self.progress_line(ui);
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if let Some(e) = &self.error {
            ui.colored_label(theme::DANGER, e);
        }
        if self.tree.is_some() {
            self.results(ui, cx);
        }

        if let Some((p, expected)) = start {
            self.start_scan(&ctx, p, expected);
        }
    }

    fn progress_line(&self, ui: &mut egui::Ui) {
        let bytes = self.progress.bytes.load(Relaxed);
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("Scanning {}", self.target.display()));
            ui.label(dim(format!(
                "{} in {} files, {} folders",
                theme::bytes(bytes),
                thousands(self.progress.files.load(Relaxed)),
                thousands(self.progress.dirs.load(Relaxed))
            )));
        });
        if let Some(total) = self.expected.filter(|t| *t > 0) {
            // Hard links are only sorted out at the end, so this can run slightly over.
            widgets::bar(ui, ui.available_width(), (bytes as f32 / total as f32).min(1.0), theme::DISK);
        }
        ui.add_space(6.0);
    }

    fn results(&mut self, ui: &mut egui::Ui, cx: &mut Cx) {
        self.key.filter = cx.search.trim().to_lowercase();
        let Some(tree) = &self.tree else { return };
        if self.built.as_ref() != Some(&self.key) {
            self.rows = build_rows(tree, &self.key);
            self.built = Some(self.key.clone());
        }
        let mut open: Option<u32> = None;

        summary(ui, tree, &self.finished, cx);
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (m, label, tip) in [
                (Mode::Browse, "Browse", "Go through folders, largest first"),
                (Mode::Folders, "Largest folders", "From anywhere in the scan. A folder that's only big because of one subfolder is left out; that subfolder is listed instead."),
                (Mode::Files, "Largest files", "From anywhere in the scan"),
            ] {
                if ui.selectable_label(self.key.mode == m, label).on_hover_text(tip).clicked() {
                    self.key.mode = m;
                    self.selected = None;
                }
            }
            ui.add_space(12.0);
            if self.key.mode == Mode::Browse {
                let mut trail = vec![self.key.dir];
                while let Some(&i) = trail.last()
                    && i != 0
                {
                    trail.push(tree.dirs[i as usize].parent);
                }
                for (n, &i) in trail.iter().rev().enumerate() {
                    if n > 0 {
                        ui.label(dim("›"));
                    }
                    let here = i == self.key.dir;
                    let text = RichText::new(&tree.dirs[i as usize].name).color(if here { theme::TEXT } else { theme::CPU });
                    if ui.add(egui::Label::new(text).sense(Sense::click())).clicked() && !here {
                        open = Some(i);
                    }
                }
            } else if self.rows.len() == TOP {
                ui.label(dim(format!("top {}", thousands(TOP as u64))));
            }
        });
        ui.add_space(4.0);

        // Bars show the share of the open folder, or of the whole scan in the flat lists.
        let browse = self.key.mode == Mode::Browse;
        let whole = tree.dirs[if browse { self.key.dir as usize } else { 0 }].on_disk.max(1);
        let mut headers = vec![(Some(SortBy::Name), "Name")];
        if !browse {
            headers.push((None, "Location"));
        }
        headers.extend([(Some(SortBy::Size), "Size on disk"), (None, "Share")]);
        if self.key.mode != Mode::Files {
            headers.push((Some(SortBy::Files), "Files"));
        }
        if self.key.mode != Mode::Folders {
            headers.push((Some(SortBy::Modified), "Modified"));
        }
        let mut sort = None;
        let mut reveal = None;
        let mut select = None;
        let mut locks = None;

        super::rows_take_clicks(ui);
        let mut table = TableBuilder::new(ui)
            .id_salt(("storage", self.key.mode as u8))
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center));
        table = if browse {
            table.column(Column::remainder().at_least(180.0).clip(true))
        } else {
            table.column(Column::initial(320.0).at_least(140.0).clip(true)).column(Column::remainder().at_least(140.0).clip(true))
        };
        table = table.column(Column::initial(110.0).at_least(90.0)).column(Column::initial(170.0).at_least(110.0));
        for _ in 0..(browse as usize + 1) {
            table = table.column(Column::initial(130.0).at_least(80.0));
        }
        if self.scroll_to
            && let Some(i) = self.rows.iter().position(|r| Some(r.item) == self.selected)
        {
            table = table.scroll_to_row(i, Some(Align::Center));
        }
        self.scroll_to = false;
        table
            .header(28.0, |mut h| {
                for (by, name) in &headers {
                    h.col(|ui| {
                        let on = by.is_some_and(|b| b == self.key.sort);
                        let arrow = if !on { "" } else if self.key.asc { " ▲" } else { " ▼" };
                        let text = RichText::new(format!("{name}{arrow}")).color(if on { theme::CPU } else { theme::TEXT_DIM });
                        let r = ui.add(egui::Label::new(text).sense(if by.is_some() { Sense::click() } else { Sense::hover() }));
                        if r.clicked() {
                            sort = *by;
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(26.0, self.rows.len(), |mut row| {
                    let r = &self.rows[row.index()];
                    row.set_selected(self.selected == Some(r.item));
                    row.col(|ui| {
                        let icon = match r.item {
                            Item::Dir(_) => "📁",
                            Item::File(_) => "📄",
                            Item::Rest => "…",
                        };
                        ui.label(RichText::new(icon).color(if matches!(r.item, Item::Dir(_)) { theme::NET } else { theme::TEXT_DIM }));
                        ui.label(if r.item == Item::Rest { dim(&r.name) } else { RichText::new(&r.name) });
                        if r.links > 1 {
                            ui.label(dim("linked")).on_hover_text(format!(
                                "This file has {} names on the drive (hard links). Its space is counted once, and is only freed when all of them are deleted.",
                                r.links
                            ));
                        }
                    });
                    if !browse {
                        row.col(|ui| {
                            ui.label(dim(&r.location));
                        });
                    }
                    row.col(|ui| right(ui, theme::bytes(r.on_disk)));
                    row.col(|ui| {
                        let f = r.on_disk as f32 / whole as f32;
                        widgets::bar(ui, (ui.available_width() - 48.0).max(20.0), f, theme::DISK);
                        right(ui, dim(theme::pct(f * 100.0)));
                    });
                    if self.key.mode != Mode::Files {
                        row.col(|ui| right(ui, dim(r.files.map(thousands).unwrap_or_default())));
                    }
                    if self.key.mode != Mode::Folders {
                        row.col(|ui| {
                            let t = r.modified.and_then(|t| Local.timestamp_opt(t, 0).single());
                            right(ui, dim(t.map(|t| t.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()));
                        });
                    }

                    let mut resp = row.response();
                    // Only worth saying when they really differ, not for cluster rounding.
                    if r.on_disk.abs_diff(r.length) > r.length.max(r.on_disk) / 20 {
                        resp = resp.on_hover_text(format!(
                            "Takes {} on disk, though its contents add up to {} (compressed, sparse or cloud-only files)",
                            theme::bytes(r.on_disk),
                            theme::bytes(r.length)
                        ));
                    }
                    if r.item == Item::Rest {
                        return;
                    }
                    if resp.clicked() {
                        select = Some(r.item);
                    }
                    if resp.double_clicked() {
                        match r.item {
                            Item::Dir(d) => open = Some(d),
                            Item::File(_) => reveal = Some(r.item),
                            Item::Rest => {}
                        }
                    }
                    resp.context_menu(|ui| {
                        select = Some(r.item);
                        ui.set_min_width(200.0);
                        if let Item::Dir(d) = r.item
                            && ui.button("Browse this folder").clicked()
                        {
                            open = Some(d);
                            ui.close();
                        }
                        if ui.button("Show in File Explorer").clicked() {
                            reveal = Some(r.item);
                            ui.close();
                        }
                        if ui.button("Who is using this?").clicked() {
                            locks = Some(r.item);
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Copy path").clicked() {
                            if let Some(p) = path_of(tree, r.item) {
                                copy(ui, p.display().to_string());
                            }
                            ui.close();
                        }
                    });
                });
            });
        if self.rows.is_empty() {
            let why = if self.key.filter.is_empty() { "Nothing of 1 MB or more here" } else { "Nothing matches the search" };
            ui.label(dim(why));
        }

        if let Some(p) = reveal.and_then(|i| path_of(tree, i)) {
            if p.exists() {
                if let Err(e) = process::reveal_in_explorer(&p) {
                    cx.toasts.err(e);
                }
            } else {
                cx.toasts.err(format!("{} is gone; scan again to refresh", p.display()));
            }
        }
        if let Some(p) = locks.and_then(|i| path_of(tree, i)) {
            *cx.nav = Some(Nav::Locks(p));
        }
        if let Some(by) = sort {
            // First click: names A–Z, everything else largest or newest first.
            self.key.asc = if self.key.sort == by { !self.key.asc } else { by == SortBy::Name };
            self.key.sort = by;
        }
        if select.is_some() {
            self.selected = select;
        }
        if let Some(d) = open {
            // Going up: keep the folder we came from selected and in view.
            let mut from = self.key.dir;
            while from != 0 && tree.dirs[from as usize].parent != d {
                from = tree.dirs[from as usize].parent;
            }
            self.selected = (browse && from != 0).then_some(Item::Dir(from));
            self.scroll_to = self.selected.is_some();
            self.key.mode = Mode::Browse;
            self.key.dir = d;
        }
    }

    #[cfg(debug_assertions)]
    pub fn selftest_setup(&mut self, ctx: &egui::Context, step: u8) {
        self.key.mode = [Mode::Browse, Mode::Folders, Mode::Files][step as usize - 10];
        if self.tree.is_none() {
            let p = storage::normalize(&std::env::var("TMPLUS_SCAN").unwrap_or_else(|_| ".".into()));
            self.start_scan(ctx, p.unwrap_or_default(), None);
        }
    }
}

fn path_of(tree: &Tree, item: Item) -> Option<PathBuf> {
    match item {
        Item::Dir(d) => Some(tree.dir_path(d)),
        Item::File(f) => Some(tree.file_path(f)),
        Item::Rest => None,
    }
}

fn build_rows(tree: &Tree, key: &Key) -> Vec<Row> {
    let dir = |i: u32| {
        let d = &tree.dirs[i as usize];
        Row { item: Item::Dir(i), name: d.name.clone(), location: String::new(), on_disk: d.on_disk, length: d.length, files: Some(d.files), modified: None, links: 1 }
    };
    let file = |i: usize| {
        let f = &tree.files[i];
        Row { item: Item::File(i as u32), name: f.name.clone(), location: String::new(), on_disk: f.on_disk, length: f.length, files: None, modified: Some(f.modified), links: f.links }
    };
    let matches = |name: &str| key.filter.is_empty() || name.to_lowercase().contains(&key.filter);
    let mut rows: Vec<Row> = match key.mode {
        Mode::Browse => {
            let inside = (1..tree.dirs.len()).filter(|&i| tree.dirs[i].parent == key.dir).map(|i| dir(i as u32));
            inside.chain((0..tree.files.len()).filter(|&i| tree.files[i].dir == key.dir).map(file)).collect()
        }
        Mode::Folders => tree.notable_dirs().into_iter().filter(|&i| matches(&tree.dirs[i as usize].name)).map(dir).collect(),
        Mode::Files => (0..tree.files.len()).filter(|&i| matches(&tree.files[i].name)).map(file).collect(),
    };
    let mut rest = None;
    if key.mode == Mode::Browse {
        let d = &tree.dirs[key.dir as usize];
        let sum = |f: fn(&Row) -> u64| rows.iter().map(f).sum::<u64>();
        let left = d.on_disk.saturating_sub(sum(|r| r.on_disk));
        let files = d.files.saturating_sub(sum(|r| r.files.unwrap_or(1)));
        if files > 0 && key.filter.is_empty() {
            rest = Some(Row {
                item: Item::Rest,
                name: format!("Files and folders under {}", theme::bytes(MIN_SIZE)),
                location: String::new(),
                on_disk: left,
                length: d.length.saturating_sub(sum(|r| r.length)),
                files: Some(files),
                modified: None,
                links: 1,
            });
        }
        rows.retain(|r| matches(&r.name));
    } else {
        // Largest first, whatever the display order, then cut.
        rows.sort_by_key(|r| std::cmp::Reverse(r.on_disk));
        rows.truncate(TOP);
        for r in &mut rows {
            let parent = match r.item {
                Item::Dir(d) => tree.dirs[d as usize].parent,
                Item::File(f) => tree.files[f as usize].dir,
                Item::Rest => 0,
            };
            r.location = tree.dir_path(parent).display().to_string();
        }
    }
    rows.sort_by(|a, b| {
        let o = match key.sort {
            SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortBy::Size => a.on_disk.cmp(&b.on_disk),
            SortBy::Files => a.files.unwrap_or(1).cmp(&b.files.unwrap_or(1)),
            SortBy::Modified => a.modified.cmp(&b.modified),
        };
        if key.asc { o } else { o.reverse() }
    });
    rows.extend(rest); // always last: it's a remainder, not an item
    rows
}

/// Totals, plus an honest word about what the scan couldn't see.
fn summary(ui: &mut egui::Ui, tree: &Tree, finished: &str, cx: &Cx) {
    let all = &tree.dirs[0];
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(theme::bytes(all.on_disk)).size(16.0).strong());
        ui.label(dim(format!(
            "in {} files and {} folders · {} · scanned at {finished} in {:.1} s",
            thousands(all.files),
            thousands(tree.dir_count),
            tree.root.display(),
            tree.took.as_secs_f32()
        )));
        if tree.unreadable_count > 0 {
            let mut list = tree.unreadable.iter().take(15).cloned().collect::<Vec<_>>().join("\n");
            if tree.unreadable_count > 15 {
                list += &format!("\n… and {} more", thousands(tree.unreadable_count - 15));
            }
            ui.colored_label(theme::WARN, format!("{} folders couldn't be read", thousands(tree.unreadable_count)))
                .on_hover_text(format!("Windows denied access. Running as administrator reads most of them.\n\n{list}"));
        }
        if let Some(d) = cx.snap.disks.iter().find(|d| PathBuf::from(&d.mount) == tree.root) {
            let gap = d.total.saturating_sub(d.avail).saturating_sub(all.on_disk);
            if gap > 1 << 30 {
                ui.label(dim(format!("· {} more in use", theme::bytes(gap)))).on_hover_text(
                    "Space Windows reports as used that no readable file accounts for: folders that couldn't be read, \
                     restore points, and the file system's own records.",
                );
            }
        }
    });
}

fn drive_card(ui: &mut egui::Ui, d: &crate::sampler::DiskStat, current: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(250.0, 66.0), Sense::click());
    ui.painter().extend(theme::surface(rect, 10.0, resp.hovered(), current.then_some(theme::DISK)));
    let p = ui.painter_at(rect);
    let inner = rect.shrink2(vec2(12.0, 9.0));
    let letter = d.mount.trim_end_matches('\\');
    let name = if d.name.is_empty() { "Local disk" } else { &d.name };
    p.text(inner.left_top(), egui::Align2::LEFT_TOP, format!("{name} ({letter})"), egui::FontId::proportional(14.0), theme::TEXT);
    p.text(
        inner.left_top() + vec2(0.0, 19.0),
        egui::Align2::LEFT_TOP,
        format!("{} free of {}", theme::bytes(d.avail), theme::bytes(d.total)),
        egui::FontId::proportional(11.5),
        theme::TEXT_DIM,
    );
    let used = 1.0 - d.avail as f32 / d.total.max(1) as f32;
    let track = egui::Rect::from_min_max(pos2(inner.left(), inner.bottom() - 6.0), inner.right_bottom());
    p.rect_filled(track, 3, theme::alpha(theme::TEXT_FAINT, 0.35));
    let fill = track.with_max_x(track.left() + track.width() * used.clamp(0.0, 1.0));
    p.rect_filled(fill, 3, if used > 0.9 { theme::DANGER } else { theme::DISK });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("Scan {letter}"))
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::testing::Screen;
    use crate::win::storage::{Dir, File};

    fn tree() -> Tree {
        let mb = MIN_SIZE;
        let d = |name: &str, parent, on_disk, files| Dir { name: name.into(), parent, on_disk, length: on_disk, files };
        let f = |name: &str, dir, on_disk| File { name: name.into(), dir, on_disk, length: on_disk, modified: 0, links: 1 };
        Tree {
            root: r"X:\".into(),
            dirs: vec![d(r"X:\", 0, 100 * mb, 10), d("games", 0, 70 * mb, 4), d("docs", 0, 20 * mb, 3)],
            files: vec![f("a.iso", 0, 5 * mb), f("b.pak", 1, 65 * mb), f("c.pdf", 2, 20 * mb)],
            dir_count: 5,
            unreadable: vec![],
            unreadable_count: 0,
            took: Duration::ZERO,
        }
    }

    #[test]
    fn a_folder_lists_everything_in_it() {
        let rows = build_rows(&tree(), &Key::default());
        let names: Vec<_> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names[..3], ["games", "docs", "a.iso"]);
        assert_eq!(rows[3].item, Item::Rest);
        // Rows always add up to the folder: 100 = 70 + 20 + 5 + 5 MB, 10 = 4 + 3 + 1 + 2 files.
        assert_eq!((rows[3].on_disk, rows[3].files), (5 * MIN_SIZE, Some(2)));
    }

    #[test]
    fn flat_lists_filter_and_locate() {
        let key = Key { mode: Mode::Files, filter: ".p".into(), ..Default::default() };
        let rows = build_rows(&tree(), &key);
        assert_eq!(rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["b.pak", "c.pdf"]);
        assert_eq!(rows[0].location, r"X:\games");
    }

    #[test]
    fn clicking_around() {
        use egui::PointerButton::{Primary, Secondary};
        let view = View { tree: Some(tree()), ..Default::default() };
        let mut s = Screen::new(view, Default::default(), View::ui);
        s.click("games", Primary, 1);
        assert_eq!((s.view.selected, s.view.key.dir), (Some(Item::Dir(1)), 0));
        s.click("games", Primary, 2);
        assert_eq!(s.view.key.dir, 1);
        assert!(s.find("b.pak").is_some() && s.find("docs").is_none());
        // Back up through the trail: the folder we were in stays selected.
        s.click("X:\\", Primary, 1);
        assert_eq!((s.view.key.dir, s.view.selected), (0, Some(Item::Dir(1))));
        s.click("Size on disk", Primary, 1);
        assert_eq!(s.view.rows[0].name, "a.iso");
        s.click("Largest files", Primary, 1);
        assert_eq!(s.view.rows.len(), 3);
        s.click("c.pdf", Secondary, 1);
        s.click("Who is using this?", Primary, 1);
        assert!(matches!(&s.nav, Some(Nav::Locks(p)) if p == std::path::Path::new(r"X:\docs\c.pdf")));
    }

    #[test]
    fn thousands_are_grouped() {
        assert_eq!([0, 999, 1000, 1290024].map(thousands), ["0", "999", "1,000", "1,290,024"]);
    }
}
