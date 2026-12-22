//! Finds names below the open folder.
use super::*;
use crate::files::{Entry, Search, sort_entries};
use std::{
    collections::VecDeque,
    fs,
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

impl Browser {
    pub(super) fn toggle_deep(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let deep = !self.tab().deep;
        self.set_deep(deep, w, cx);
    }

    pub(super) fn set_deep(&mut self, deep: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.current().deep = deep;
        self.label_filter(w, cx);
        self.query_changed(cx);
        self.filter.update(cx, |input, cx| input.focus(w, cx));
        cx.notify();
    }

    pub(super) fn label_filter(&self, w: &mut Window, cx: &mut Context<Self>) {
        let label = if self.tab().deep {
            "Search subfolders"
        } else {
            "Filter files"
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
        let progress = Arc::<Progress>::default();
        // Show what is already known while the first folders are read.
        let results = match tab.search.take() {
            Some(mut search) => std::mem::take(&mut search.results),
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
                    async move { run(root, &query, hidden, &progress) }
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
