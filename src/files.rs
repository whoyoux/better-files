use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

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
    pub hidden: bool,
    pub link: bool,
    key: String,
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
        let path = item.path();
        let name = item.file_name().to_string_lossy().into_owned();
        let meta = item.metadata().ok();
        let link = meta.as_ref().is_some_and(|m| m.is_symlink());
        let directory = if link {
            path.is_dir()
        } else {
            item.file_type().is_ok_and(|t| t.is_dir())
        };
        let kind = if link {
            "Link".into()
        } else if directory {
            "Folder".into()
        } else {
            path.extension()
                .map(|x| x.to_string_lossy().to_uppercase())
                .unwrap_or("File".into())
        };
        let hidden = name.starts_with('.');
        #[cfg(windows)]
        let hidden = hidden
            || meta.as_ref().is_some_and(|m| {
                use std::os::windows::fs::MetadataExt;
                m.file_attributes() & 2 != 0
            });
        entries.push(Entry {
            path,
            kind,
            key: name.to_lowercase(),
            name,
            directory,
            hidden,
            link,
            size: meta.as_ref().filter(|m| m.is_file()).map(|m| m.len()),
            modified: meta.and_then(|m| m.modified().ok()),
        });
        if entries.len() == 128 {
            let mut early = entries.clone();
            sort_entries(&mut early);
            preview(early);
        }
    }
    sort_entries(&mut entries);
    Ok(entries)
}

fn sort_entries(entries: &mut [Entry]) {
    entries.sort_unstable_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.key.cmp(&b.key))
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
    pub column: Column,
    pub descending: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub generation: u64,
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
            column: Column::Name,
            descending: false,
            loading: true,
            error: None,
            generation: 0,
        }
    }
    pub fn rebuild(&mut self, hidden: bool) {
        let q = self.query.to_lowercase();
        self.visible = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| (hidden || !e.hidden) && e.key.contains(&q))
            .map(|(i, _)| i)
            .collect();
        if self.column != Column::Name || self.descending {
            self.visible.sort_unstable_by(|&i, &j| {
                let (a, b) = (&self.entries[i], &self.entries[j]);
                b.directory
                    .cmp(&a.directory)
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
            self.selected = self
                .visible
                .iter()
                .filter_map(|&i| self.selected.take(&self.entries[i].path))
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
        if range {
            let from = self
                .visible
                .iter()
                .position(|&i| Some(&self.entries[i].path) == self.anchor.as_ref())
                .unwrap_or(0);
            if !toggle {
                self.selected.clear();
            }
            for &i in &self.visible[from.min(row)..=from.max(row)] {
                self.selected.insert(self.entries[i].path.clone());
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
            .map(|&i| self.entries[i].path.clone())
            .collect::<Vec<_>>();
        self.select(paths);
    }
    pub fn cursor(&self) -> Option<usize> {
        let selected = self.lead.as_ref()?;
        self.visible
            .iter()
            .position(|&i| self.entries[i].path == *selected)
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
        &self.entries[self.visible[index]]
    }
}

pub fn bytes(n: u64) -> String {
    let mut amount = n as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if amount < 1024. || unit == "TB" {
            return if unit == "B" {
                format!("{n} B")
            } else {
                format!("{amount:.1} {unit}")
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
