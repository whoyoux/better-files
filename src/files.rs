use crate::search::Progress;
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::SystemTime,
};

/// Beginning of the names of folders for work in progress.
pub const STAGE: &[u8] = b".better-files-";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Name,
    Modified,
    Kind,
    Size,
}

#[derive(Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub kind: String,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub directory: bool,
    /// A Mac app: a folder, or a link to one, that opens like a file.
    pub app: bool,
    pub hidden: bool,
    pub link: bool,
    /// When the app itself or the one behind a link changed, and which folder it is.
    pub bundle: Option<(SystemTime, u64)>,
    /// Where a search in file contents found the text.
    pub hit: Option<Hit>,
    key: String,
}

#[derive(Clone)]
pub struct Hit {
    pub line: usize,
    pub text: String,
    /// The found part of the text.
    pub mark: std::ops::Range<usize>,
}

/// Where the text in the filter box is looked for.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Folder,
    /// Names in this folder and below.
    Names,
    /// Text inside files in this folder and below.
    Contents,
}

/// Whether the path stands for a Mac app. A link to a folder counts as a folder.
pub fn is_app(path: &Path, directory: bool) -> bool {
    directory
        && path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("app"))
}

impl Entry {
    pub fn is_hidden(item: &fs::DirEntry) -> bool {
        item.file_name().as_encoded_bytes().starts_with(b".")
    }

    pub fn read(item: &fs::DirEntry) -> Self {
        Self::new(item.path(), item.metadata().ok(), Self::is_hidden(item))
    }

    /// The metadata must describe a link itself, not its target.
    pub fn new(path: PathBuf, meta: Option<fs::Metadata>, hidden: bool) -> Self {
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let link = meta.as_ref().is_some_and(|m| m.is_symlink());
        let behind = link.then(|| path.metadata().ok()).flatten();
        let real = behind.as_ref().or(meta.as_ref());
        let directory = real.is_some_and(|m| m.is_dir());
        let app = is_app(&path, directory);
        let bundle = real
            .filter(|_| app)
            .and_then(|m| Some((m.modified().ok()?, m.ino())));
        let kind = if app {
            "Application".into()
        } else if link {
            "Link".into()
        } else if directory {
            "Folder".into()
        } else {
            path.extension()
                .map(|x| x.to_string_lossy().to_uppercase())
                .unwrap_or("File".into())
        };
        Self {
            path,
            kind,
            key: name.to_lowercase(),
            name,
            directory,
            app,
            hidden,
            link,
            bundle,
            size: meta.as_ref().filter(|m| m.is_file()).map(|m| m.len()),
            modified: meta.and_then(|m| m.modified().ok()),
            hit: None,
        }
    }

    /// A folder shown and sorted as one, which apps are not.
    pub fn browsable(&self) -> bool {
        self.directory && !self.app
    }

    /// The query must be lowercase.
    pub fn matches(&self, query: &str) -> bool {
        self.key.contains(query)
    }
}

/// Results from below the folder, shown in place of its own entries.
pub struct Search {
    pub results: Vec<Entry>,
    pub progress: Arc<Progress>,
    pub running: bool,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

pub fn scan(
    path: &Path,
    mut preview: impl FnMut(Vec<Entry>),
    cancelled: impl Fn() -> bool,
) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in fs::read_dir(path)? {
        if cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let item = item?;
        // Unfinished results of copying, ZIP files and conversions.
        if item.file_name().as_encoded_bytes().starts_with(STAGE) {
            continue;
        }
        entries.push(Entry::read(&item));
        if entries.len() == 128 {
            let mut early = entries.clone();
            sort_entries(&mut early);
            preview(early);
        }
    }
    sort_entries(&mut entries);
    Ok(entries)
}

/// Compares numbers inside names by value, so "file 2" comes before "file 10".
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        // Up to here both are the same.
        let same = a
            .iter()
            .zip(b)
            .take_while(|(a, b)| a == b && !a.is_ascii_digit());
        let same = same.count();
        (a, b) = (&a[same..], &b[same..]);
        let digits = |s: &[u8]| s.iter().take_while(|c| c.is_ascii_digit()).count();
        let (in_a, in_b) = (digits(a), digits(b));
        if in_a == 0 || in_b == 0 {
            return a.cmp(b);
        }
        let ((x, rest_a), (y, rest_b)) = (a.split_at(in_a), b.split_at(in_b));
        let zeros = |number: &[u8]| number.iter().take_while(|c| **c == b'0').count();
        let (x, y) = (&x[zeros(x)..], &y[zeros(y)..]);
        let order = x.len().cmp(&y.len()).then(x.cmp(y));
        if order.is_ne() {
            return order;
        }
        (a, b) = (rest_a, rest_b);
    }
}

pub fn sort_entries(entries: &mut [Entry]) {
    entries.sort_unstable_by(|a, b| {
        b.browsable()
            .cmp(&a.browsable())
            .then_with(|| natural(&a.key, &b.key))
            .then_with(|| a.path.cmp(&b.path))
    });
}

pub struct Tab {
    pub path: PathBuf,
    pub entries: Vec<Entry>,
    pub visible: Vec<usize>,
    pub selected: std::collections::BTreeSet<PathBuf>,
    lead: Option<PathBuf>,
    anchor: Option<PathBuf>,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
    pub query: String,
    pub scope: Scope,
    pub search: Option<Search>,
    /// Sizes of folders, if they have been asked for.
    pub sizes: Option<crate::sizes::Sizes>,
    pub column: Column,
    pub descending: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub generation: u64,
}

// Borrows only these fields, so callers can change the selection meanwhile.
fn rows<'a>(search: &'a Option<Search>, entries: &'a [Entry]) -> &'a [Entry] {
    search.as_ref().map_or(entries, |search| &search.results)
}

impl Tab {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            entries: vec![],
            visible: vec![],
            selected: Default::default(),
            lead: None,
            anchor: None,
            back: vec![],
            forward: vec![],
            query: String::new(),
            scope: Scope::Folder,
            search: None,
            sizes: None,
            column: Column::Name,
            descending: false,
            loading: true,
            error: None,
            generation: 0,
        }
    }
    pub fn wants_search(&self) -> bool {
        self.scope != Scope::Folder && !self.query.is_empty()
    }
    /// What the list shows: search results if there are any, else the folder.
    pub fn rows(&self) -> &[Entry] {
        rows(&self.search, &self.entries)
    }
    pub fn rebuild(&mut self, hidden: bool) {
        if let Some(sizes) = &self.sizes {
            let rows = match &mut self.search {
                Some(search) => &mut search.results,
                None => &mut self.entries,
            };
            for entry in rows.iter_mut().filter(|entry| entry.directory) {
                entry.size = sizes.found.get(&entry.path).copied();
            }
        }
        let q = self.query.to_lowercase();
        // A result found by its contents can have any name.
        let named = self.search.is_none() || self.scope != Scope::Contents;
        self.visible = self
            .rows()
            .iter()
            .enumerate()
            .filter(|(_, e)| (hidden || !e.hidden) && (!named || e.matches(&q)))
            .map(|(i, _)| i)
            .collect();
        if self.column != Column::Name || self.descending {
            let rows = rows(&self.search, &self.entries);
            // Folders with a known size stand among the files.
            let mixed = self.column == Column::Size && self.sizes.is_some();
            self.visible.sort_unstable_by(|&i, &j| {
                let (a, b) = (&rows[i], &rows[j]);
                (b.browsable() && !mixed)
                    .cmp(&(a.browsable() && !mixed))
                    .then_with(|| {
                        let order = match self.column {
                            Column::Name => i.cmp(&j),
                            Column::Kind => a.kind.cmp(&b.kind),
                            Column::Size => a.size.cmp(&b.size),
                            Column::Modified => a.modified.cmp(&b.modified),
                        };
                        if self.descending {
                            order.reverse()
                        } else {
                            order
                        }
                    })
                    .then(i.cmp(&j))
            });
        }
        if !self.selected.is_empty() {
            let rows = rows(&self.search, &self.entries);
            self.selected = self
                .visible
                .iter()
                .filter_map(|&i| self.selected.take(&rows[i].path))
                .collect();
            if !self
                .lead
                .as_ref()
                .is_some_and(|p| self.selected.contains(p))
            {
                self.lead = self.selected.first().cloned();
                self.anchor = self.lead.clone();
            }
        }
    }
    pub fn select(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.selected = paths.into_iter().collect();
        self.lead = self.selected.first().cloned();
        self.anchor = self.lead.clone();
    }
    pub fn pick(&mut self, row: usize, toggle: bool, range: bool) {
        let path = self.row(row).path.clone();
        let rows = rows(&self.search, &self.entries);
        if range {
            let from = self
                .visible
                .iter()
                .position(|&i| Some(&rows[i].path) == self.anchor.as_ref())
                .unwrap_or(0);
            if !toggle {
                self.selected.clear();
            }
            for &i in &self.visible[from.min(row)..=from.max(row)] {
                self.selected.insert(rows[i].path.clone());
            }
            self.lead = Some(path);
        } else if toggle {
            if self.selected.remove(&path) {
                self.lead = self.selected.first().cloned();
            } else {
                self.selected.insert(path.clone());
                self.lead = Some(path);
            }
            self.anchor = self.lead.clone();
        } else {
            self.select([path]);
        }
    }
    pub fn select_all(&mut self) {
        let paths = self
            .visible
            .iter()
            .map(|&i| self.rows()[i].path.clone())
            .collect::<Vec<_>>();
        self.select(paths);
    }
    pub fn cursor(&self) -> Option<usize> {
        let selected = self.lead.as_ref()?;
        self.visible
            .iter()
            .position(|&i| self.rows()[i].path == *selected)
    }
    /// Next row whose name starts with the typed text. Repeating one letter cycles.
    pub fn find(&self, typed: &str) -> Option<usize> {
        let typed = typed.to_lowercase();
        let count = self.visible.len();
        let current = self.cursor();
        let search = |text: &str, from: usize| {
            (0..count)
                .map(|step| (from + step) % count)
                .find(|&row| self.row(row).key.starts_with(text))
        };
        let first = typed.chars().next()?;
        let next = current.map_or(0, |row| row + 1);
        if typed.chars().all(|letter| letter == first) {
            let whole = (typed.chars().count() > 1)
                .then(|| search(&typed, current.unwrap_or(0)))
                .flatten();
            return whole.or_else(|| search(first.encode_utf8(&mut [0; 4]), next));
        }
        search(&typed, current.unwrap_or(0))
    }
    pub fn row(&self, index: usize) -> &Entry {
        &self.rows()[self.visible[index]]
    }
}

pub fn bytes(n: u64) -> String {
    let mut amount = n as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if amount < 1024. || unit == "TB" {
            return if unit == "B" {
                format!("{n} B")
            } else {
                crate::lang::decimal(format!("{amount:.1} {unit}"))
            };
        }
        amount /= 1024.;
    }
    unreachable!()
}

#[test]
fn browse_a_project_and_filter_without_losing_the_selected_file() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    fs::create_dir(dir.path().join("src"))?;
    fs::write(dir.path().join(".env"), "")?;
    let file = dir.path().join("Écho.md");
    fs::write(&file, "Hello")?;
    let mut tab = Tab::new(dir.path().into());
    tab.entries = scan(&tab.path, |_| {}, || false)?;
    tab.loading = false;
    tab.rebuild(false);
    assert_eq!(tab.visible.len(), 2);
    assert_eq!(tab.row(0).name, "src");
    tab.pick(0, false, false);
    tab.pick(1, false, true);
    assert_eq!(tab.selected.len(), 2);
    tab.query = "ÉC".into();
    tab.rebuild(true);
    assert_eq!(tab.selected, [file].into());
    assert_eq!(tab.cursor(), Some(0));
    assert_eq!(tab.row(0).size, Some(5));
    Ok(())
}

#[test]
fn numbers_in_names_sort_by_value() {
    let sorted = [
        "a", "a 2", "a 02b", "a 10", "a 10.5", "a10", "b1x", "b1y", "ż",
    ];
    for pair in sorted.windows(2) {
        assert!(natural(pair[0], pair[1]).is_lt(), "{pair:?}");
    }
}

#[test]
fn apps_and_links_to_them_are_told_apart_from_folders() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir()?;
    let at = |name: &str| dir.path().join(name);
    // Case-insensitive disks cannot hold X.app and X.APP side by side.
    for folder in ["X.app", "Y.APP", "plain"] {
        fs::create_dir(at(folder))?;
    }
    fs::write(at("file.app"), "")?;
    symlink(at("X.app"), at("Linked.app"))?;
    symlink(at("plain"), at("shortcut"))?;
    for (name, app, directory, link, kind) in [
        ("X.app", true, true, false, "Application"),
        ("Y.APP", true, true, false, "Application"),
        ("Linked.app", true, true, true, "Application"),
        ("file.app", false, false, false, "APP"),
        ("plain", false, true, false, "Folder"),
        ("shortcut", false, true, true, "Link"),
    ] {
        let meta = fs::symlink_metadata(at(name))?;
        let entry = Entry::new(at(name), Some(meta), false);
        assert_eq!(entry.name, name);
        assert_eq!(
            (entry.app, entry.directory, entry.link, entry.kind.as_str()),
            (app, directory, link, kind),
            "{name}"
        );
        assert_eq!(entry.browsable(), directory && !app, "{name}");
    }
    Ok(())
}

#[test]
fn apps_sort_among_files_and_keep_their_calculated_size() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    fs::create_dir(dir.path().join("b.app"))?;
    fs::create_dir(dir.path().join("z"))?;
    fs::write(dir.path().join("a.txt"), "1")?;
    fs::write(dir.path().join("c.txt"), "333")?;
    let mut tab = Tab::new(dir.path().into());
    tab.entries = scan(&tab.path, |_| {}, || false)?;
    let shown = |tab: &mut Tab| {
        tab.rebuild(false);
        (0..tab.visible.len())
            .map(|row| tab.row(row).name.clone())
            .collect::<Vec<_>>()
    };
    let names = tab.entries.iter().map(|e| e.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["z", "a.txt", "b.app", "c.txt"]);
    assert_eq!(shown(&mut tab), ["z", "a.txt", "b.app", "c.txt"]);
    tab.descending = true;
    assert_eq!(shown(&mut tab), ["z", "c.txt", "b.app", "a.txt"]);
    tab.column = Column::Kind;
    tab.descending = false;
    assert_eq!(shown(&mut tab), ["z", "b.app", "a.txt", "c.txt"]);
    let app = dir.path().join("b.app");
    tab.sizes = Some(crate::sizes::Sizes::known([(app, 2)].into()));
    tab.column = Column::Size;
    assert_eq!(shown(&mut tab), ["z", "a.txt", "b.app", "c.txt"]);
    assert_eq!(tab.row(2).size, Some(2));
    Ok(())
}
