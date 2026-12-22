//! Finds names and text below the open folder.
use super::*;
use crate::files::{Entry, Hit, Scope, Search, sort_entries};
use ignore::WalkState;
use regex::bytes::{Regex, RegexBuilder};
use std::{
    collections::VecDeque,
    fs,
    io::{self, Read},
    path::Path,
    sync::{
        Condvar, Mutex, PoisonError,
        atomic::{AtomicU64, AtomicUsize},
    },
    time::Duration,
};

pub(super) const LIMIT: usize = 10_000;

#[derive(Default)]
pub struct Progress {
    pub cancel: AtomicBool,
    pub checked: AtomicU64,
    /// Folders that could not be read, or were left out on purpose.
    pub skipped: AtomicU64,
    /// There were more matches than LIMIT.
    pub full: AtomicBool,
    found: Mutex<Vec<Entry>>,
    count: AtomicUsize,
    done: AtomicBool,
}

#[derive(Default)]
struct Queue {
    folders: VecDeque<PathBuf>,
    busy: usize,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Folders a search from above does not enter. Reading them makes macOS ask for
/// access to photos and other apps' data, or lists the same disk twice.
fn left_out(path: &Path, home: Option<&Path>) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    let package = path.extension().is_some_and(|ext| {
        ["app", "photoslibrary", "musiclibrary", "tvlibrary"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    });
    package
        || path == Path::new("/System/Volumes")
        || home.is_some_and(|home| path.parent() == Some(home) && path.ends_with("Library"))
}

/// Blocks until every folder is read, the limit is reached or the search is canceled.
fn run(root: PathBuf, query: &str, hidden: bool, progress: &Progress) {
    let home = std::env::home_dir();
    let queue = Mutex::new(Queue {
        folders: VecDeque::from([root]),
        busy: 0,
    });
    let changed = Condvar::new();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8));
    let stopped =
        || progress.cancel.load(Ordering::Relaxed) || progress.full.load(Ordering::Relaxed);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let mut state = lock(&queue);
                    let folder = loop {
                        if stopped() {
                            changed.notify_all();
                            return;
                        }
                        // Oldest first, so nearby matches appear before deep ones.
                        if let Some(folder) = state.folders.pop_front() {
                            state.busy += 1;
                            break folder;
                        }
                        if state.busy == 0 {
                            changed.notify_all();
                            return;
                        }
                        state = changed.wait(state).unwrap_or_else(PoisonError::into_inner);
                    };
                    drop(state);
                    let below = read(&folder, query, hidden, home.as_deref(), progress, &stopped);
                    let mut state = lock(&queue);
                    state.folders.extend(below);
                    state.busy -= 1;
                    drop(state);
                    changed.notify_all();
                }
            });
        }
    });
    progress.done.store(true, Ordering::Release);
}

fn read(
    folder: &Path,
    query: &str,
    hidden: bool,
    home: Option<&Path>,
    progress: &Progress,
    stopped: &impl Fn() -> bool,
) -> Vec<PathBuf> {
    let mut below = Vec::new();
    let mut found = Vec::new();
    let mut checked = 0;
    let mut skipped = 0;
    match fs::read_dir(folder) {
        Err(_) => skipped += 1,
        Ok(items) => {
            for item in items {
                if stopped() {
                    break;
                }
                let Ok(item) = item else {
                    skipped += 1;
                    continue;
                };
                checked += 1;
                // Links are listed but not followed, so loops cannot happen.
                let directory = item.file_type().is_ok_and(|kind| kind.is_dir());
                let matches = item
                    .file_name()
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(query);
                if !matches && !directory {
                    continue;
                }
                let concealed = !hidden && Entry::is_hidden(&item);
                if concealed {
                    continue;
                }
                if directory {
                    let path = item.path();
                    if left_out(&path, home) {
                        skipped += 1;
                    } else {
                        below.push(path);
                    }
                }
                if matches {
                    if progress.count.fetch_add(1, Ordering::Relaxed) >= LIMIT {
                        progress.full.store(true, Ordering::Relaxed);
                        break;
                    }
                    found.push(Entry::read(&item));
                }
            }
        }
    }
    progress.checked.fetch_add(checked, Ordering::Relaxed);
    progress.skipped.fetch_add(skipped, Ordering::Relaxed);
    if !found.is_empty() {
        lock(&progress.found).append(&mut found);
    }
    below
}

/// Matches the text literally, in any case.
pub(super) fn pattern(query: &str) -> Option<Regex> {
    RegexBuilder::new(&regex::escape(query))
        .case_insensitive(true)
        .build()
        .ok()
}

/// Like `run`, for the text inside files. Leaves out what Git ignores.
fn run_contents(root: &Path, query: &str, hidden: bool, progress: &Arc<Progress>) {
    if let Some(pattern) = pattern(query) {
        let home = std::env::home_dir();
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8));
        let left = progress.clone();
        ignore::WalkBuilder::new(root)
            .hidden(!hidden)
            .threads(threads)
            .filter_entry(move |item| {
                if item.depth() == 0 {
                    return true;
                }
                let out = left_out(item.path(), home.as_deref());
                if out {
                    left.skipped.fetch_add(1, Ordering::Relaxed);
                }
                !out && item.file_name() != ".git"
            })
            .build_parallel()
            .run(|| {
                let mut buffer = Vec::new();
                let (pattern, overlap) = (pattern.clone(), (query.len() * 4).max(1024));
                Box::new(move |item| {
                    let stopped = || {
                        progress.cancel.load(Ordering::Relaxed)
                            || progress.full.load(Ordering::Relaxed)
                    };
                    if stopped() {
                        return WalkState::Quit;
                    }
                    let skip = || {
                        progress.skipped.fetch_add(1, Ordering::Relaxed);
                        WalkState::Continue
                    };
                    let Ok(item) = item else { return skip() };
                    // Links, pipes and devices are not read.
                    if !item.file_type().is_some_and(|kind| kind.is_file()) {
                        return WalkState::Continue;
                    }
                    progress.checked.fetch_add(1, Ordering::Relaxed);
                    // Reading a file kept in the cloud would download it.
                    if !picture::is_local(item.path()) {
                        return skip();
                    }
                    let hit = fs::File::open(item.path()).and_then(|file| {
                        look_inside(file, &pattern, overlap, &mut buffer, stopped)
                    });
                    match hit {
                        Err(_) => return skip(),
                        Ok(None) => {}
                        Ok(hit) => {
                            if progress.count.fetch_add(1, Ordering::Relaxed) >= LIMIT {
                                progress.full.store(true, Ordering::Relaxed);
                                return WalkState::Quit;
                            }
                            let concealed = item.file_name().as_encoded_bytes().starts_with(b".");
                            let meta = item.metadata().ok();
                            let mut entry = Entry::new(item.into_path(), meta, concealed);
                            entry.hit = hit;
                            lock(&progress.found).push(entry);
                        }
                    }
                    WalkState::Continue
                })
            });
    }
    progress.done.store(true, Ordering::Release);
}

/// The first line with the text. Reads in pieces, so a file can have any size.
fn look_inside(
    mut file: impl Read,
    pattern: &Regex,
    overlap: usize,
    buffer: &mut Vec<u8>,
    stopped: impl Fn() -> bool,
) -> io::Result<Option<Hit>> {
    const PIECE: u64 = 1024 * 1024;
    const WIDE_LIMIT: u64 = 32 * PIECE;
    buffer.clear();
    let mut line = 1;
    let mut first = true;
    loop {
        let read = file.by_ref().take(PIECE).read_to_end(buffer)?;
        if std::mem::take(&mut first) {
            if buffer.starts_with(&[0xff, 0xfe]) || buffer.starts_with(&[0xfe, 0xff]) {
                file.take(WIDE_LIMIT).read_to_end(buffer)?;
                let text = preview::utf16(buffer).unwrap_or_default();
                return Ok(pattern
                    .find(text.as_bytes())
                    .map(|found| hit(text.as_bytes(), found.range(), 1)));
            }
            // Text has no zero bytes.
            if buffer[..buffer.len().min(8192)].contains(&0) {
                return Ok(None);
            }
        }
        if let Some(found) = pattern.find(buffer) {
            return Ok(Some(hit(buffer, found.range(), line)));
        }
        if read < PIECE as usize || stopped() {
            return Ok(None);
        }
        // The text can lie across two pieces.
        let used = buffer.len() - overlap.min(buffer.len());
        line += breaks(&buffer[..used]);
        buffer.drain(..used);
    }
}

fn breaks(bytes: &[u8]) -> usize {
    bytes.iter().filter(|byte| **byte == b'\n').count()
}

/// Cuts the line around the found text, so the list can show it.
fn hit(bytes: &[u8], found: std::ops::Range<usize>, first_line: usize) -> Hit {
    const BEFORE: usize = 20;
    const AFTER: usize = 200;
    let line = first_line + breaks(&bytes[..found.start]);
    let start = bytes[..found.start]
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    let near = start.max(found.start.saturating_sub(BEFORE));
    let rest = &bytes[found.end..bytes.len().min(found.end + AFTER)];
    let rest = rest.split(|byte| *byte == b'\n').next().unwrap_or_default();
    let clean =
        |bytes: &[u8]| String::from_utf8_lossy(bytes).replace(|c: char| c.is_control(), " ");
    let mut text = clean(&bytes[near..found.start]).trim_start().to_owned();
    if near > start {
        text.insert(0, '…');
    }
    let from = text.len();
    text += &clean(&bytes[found]);
    let mark = from..text.len();
    text += clean(rest).trim_end();
    Hit { line, text, mark }
}

impl Browser {
    pub(super) fn toggle_scope(&mut self, scope: Scope, w: &mut Window, cx: &mut Context<Self>) {
        let on = self.tab().scope == scope;
        self.set_scope(if on { Scope::Folder } else { scope }, w, cx);
    }

    pub(super) fn set_scope(&mut self, scope: Scope, w: &mut Window, cx: &mut Context<Self>) {
        let tab = self.current();
        if tab.scope != scope {
            tab.scope = scope;
            // These answered a different question.
            tab.search = None;
        }
        self.label_filter(w, cx);
        self.query_changed(cx);
        self.filter.update(cx, |input, cx| input.focus(w, cx));
        cx.notify();
    }

    pub(super) fn label_filter(&self, w: &mut Window, cx: &mut Context<Self>) {
        let label = match self.tab().scope {
            Scope::Folder => tr!("Filter files"),
            Scope::Names => tr!("Search subfolders"),
            Scope::Contents => tr!("Search in files"),
        };
        self.filter
            .update(cx, |input, cx| input.set_placeholder(label, w, cx));
    }

    /// Start, restart or end the search to match the active tab's text and scope.
    pub(super) fn query_changed(&mut self, cx: &mut Context<Self>) {
        let hidden = self.hidden;
        let page = &mut self.tabs[self.active];
        if page.tab.wants_search() {
            self.search_page(self.active, false, cx);
        } else {
            page.tab.search = None;
        }
        let page = &mut self.tabs[self.active];
        page.tab.rebuild(hidden);
        page.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    /// A quiet search keeps the current results until the new ones are complete.
    pub(super) fn search_page(&mut self, index: usize, quiet: bool, cx: &mut Context<Self>) {
        let hidden = self.hidden;
        let tab = &mut self.tabs[index].tab;
        if !tab.wants_search() {
            return;
        }
        let query = tab.query.to_lowercase();
        let contents = tab.scope == Scope::Contents;
        let progress = Arc::<Progress>::default();
        // Show what is already known while the first folders are read.
        let results = match tab.search.take() {
            Some(mut search) => std::mem::take(&mut search.results),
            None if contents => Vec::new(),
            None => tab
                .entries
                .iter()
                .filter(|entry| entry.matches(&query))
                .cloned()
                .collect(),
        };
        tab.search = Some(Search {
            results,
            progress: progress.clone(),
            running: true,
        });
        let root = tab.path.clone();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| {
            // Let a burst of typing settle.
            executor.timer(Duration::from_millis(120)).await;
            if progress.cancel.load(Ordering::Relaxed) {
                return;
            }
            executor
                .spawn({
                    let progress = progress.clone();
                    async move {
                        if contents {
                            run_contents(&root, &query, hidden, &progress);
                        } else {
                            run(root, &query, hidden, &progress);
                        }
                    }
                })
                .detach();
            let mut waiting = Vec::new();
            let mut first = true;
            loop {
                executor.timer(Duration::from_millis(80)).await;
                // Read before taking, so nothing found in between is lost.
                let done = progress.done.load(Ordering::Acquire);
                waiting.append(&mut lock(&progress.found));
                let finished = weak.update(cx, |this, cx| {
                    let hidden = this.hidden;
                    let gesture = this.marquee.is_some() || cx.has_active_drag();
                    let Some(tab) = this.tabs.iter_mut().map(|page| &mut page.tab).find(|tab| {
                        tab.search
                            .as_ref()
                            .is_some_and(|search| Arc::ptr_eq(&search.progress, &progress))
                    }) else {
                        return true;
                    };
                    cx.notify();
                    // Rows must not move under a gesture.
                    if gesture || (!done && (quiet || waiting.is_empty())) {
                        return false;
                    }
                    if let Some(search) = &mut tab.search {
                        if std::mem::take(&mut first) {
                            search.results.clear();
                        }
                        search.results.append(&mut waiting);
                        sort_entries(&mut search.results);
                        search.running = !done;
                    }
                    tab.rebuild(hidden);
                    done
                });
                if finished.unwrap_or(true) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn show_in_folder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.tab().selected.first().cloned() else {
            return;
        };
        let Some(folder) = path.parent().map(Path::to_owned) else {
            return;
        };
        self.navigate(folder, w, cx);
        self.current().select([path]);
    }
}

// GPUI exports its own `test`.
#[core::prelude::v1::test]
fn search_finds_nested_names_without_following_links() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let deep = dir.path().join("a/b/.git");
    fs::create_dir_all(&deep)?;
    fs::write(dir.path().join("Main.rs"), "")?;
    fs::write(dir.path().join("a/b/main.rs"), "")?;
    fs::write(deep.join("main"), "")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink("..", dir.path().join("a/loop"))?;
    for (hidden, expected) in [(true, 3), (false, 2)] {
        let progress = Progress::default();
        run(dir.path().into(), "main", hidden, &progress);
        assert_eq!(lock(&progress.found).len(), expected);
        assert!(progress.done.load(Ordering::Relaxed));
    }
    Ok(())
}

#[core::prelude::v1::test]
fn search_finds_text_in_files_git_does_not_ignore() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let write = |name: &str, bytes: &[u8]| fs::write(dir.path().join(name), bytes);
    fs::create_dir(dir.path().join(".git"))?;
    fs::create_dir(dir.path().join("src"))?;
    write(".gitignore", b"*.log")?;
    write("build.log", b"needle")?;
    write("binary", b"\0needle")?;
    write("src/a.rs", "one\n\tlet x = \"Żółw Needle\";\r\n".as_bytes())?;
    let wide: Vec<_> = "\u{feff}wide needle"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    write("wide.txt", &wide)?;
    // The text lies across the first two pieces.
    let mut long = b"0123456\n".repeat(131_072);
    long.truncate(1024 * 1024 - 3);
    long.extend(b"needle");
    write("long.txt", &long)?;
    let progress = Arc::<Progress>::default();
    run_contents(dir.path(), "needle", false, &progress);
    let mut found = std::mem::take(&mut *lock(&progress.found));
    sort_entries(&mut found);
    let lines: Vec<_> = found
        .iter()
        .filter_map(|entry| Some((entry.name.as_str(), entry.hit.as_ref()?)))
        .map(|(name, hit)| (name, hit.line, &hit.text[hit.mark.clone()]))
        .collect();
    assert_eq!(
        lines,
        [
            ("a.rs", 2, "Needle"),
            ("long.txt", 131_072, "needle"),
            ("wide.txt", 1, "needle")
        ]
    );
    let shown = found[0].hit.as_ref().map(|hit| hit.text.as_str());
    assert_eq!(shown, Some("let x = \"Żółw Needle\";"));
    Ok(())
}
