//! Folder change notifications: reports which watched folders had their direct
//! contents (or the folder itself) changed by someone else.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use notify::{EventKind, RecursiveMode, WatchPathConfig, Watcher as _};

/// Quiet time after the last event before a folder is reported.
const DEBOUNCE: Duration = Duration::from_millis(250);
/// A folder with continuous activity is reported at least this often.
const MAX_DELAY: Duration = Duration::from_secs(2);
const CHANNEL_CAPACITY: usize = 64;

type Ids = Arc<Mutex<HashMap<u64, PathBuf>>>;

enum Msg {
    Folder(u64),
    All,
}

pub struct Watcher {
    commands: Sender<Vec<PathBuf>>,
    last: Mutex<Vec<PathBuf>>,
}

impl Watcher {
    /// Returns the watcher and a receiver of folders whose direct contents changed.
    pub fn new() -> Option<(Self, async_channel::Receiver<PathBuf>)> {
        let (event_tx, event_rx) = mpsc::channel::<Msg>();
        let ids: Ids = Arc::default();
        let handler_ids = Arc::clone(&ids);
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let msg = match res {
                Ok(event) if event.need_rescan() => Msg::All,
                Ok(event) if matches!(event.kind, EventKind::Access(_)) => return,
                Ok(event) => match event.user_data() {
                    Some(id) => Msg::Folder(id),
                    None => Msg::All,
                },
                Err(err) => match err.user_data() {
                    Some(id) => Msg::Folder(id),
                    None => Msg::All,
                },
            };
            let _ = event_tx.send(msg);
        })
        .ok()?;

        let (out_tx, out_rx) = async_channel::bounded(CHANNEL_CAPACITY);
        let (cmd_tx, cmd_rx) = mpsc::channel::<Vec<PathBuf>>();

        thread::Builder::new()
            .name("watch-debounce".into())
            .spawn({
                let ids = Arc::clone(&ids);
                move || debounce_loop(&event_rx, &ids, &out_tx)
            })
            .ok()?;
        thread::Builder::new()
            .name("watch-manage".into())
            .spawn(move || manage_loop(watcher, &cmd_rx, &handler_ids))
            .ok()?;

        Some((
            Self {
                commands: cmd_tx,
                last: Mutex::default(),
            },
            out_rx,
        ))
    }

    /// Watches exactly these folders. Never blocks: the work happens on a worker thread.
    pub fn set(&self, mut folders: Vec<PathBuf>) {
        folders.sort();
        folders.dedup();
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if *last != folders {
            last.clone_from(&folders);
            let _ = self.commands.send(folders);
        }
    }
}

fn manage_loop(
    mut watcher: notify::RecommendedWatcher,
    commands: &mpsc::Receiver<Vec<PathBuf>>,
    ids: &Ids,
) {
    let mut watched: HashMap<PathBuf, u64> = HashMap::new();
    let mut next_id = 0u64;
    while let Ok(mut wanted) = commands.recv() {
        // A slow path may have queued several requests; only the newest matters.
        while let Ok(newer) = commands.try_recv() {
            wanted = newer;
        }
        let wanted: HashSet<PathBuf> = wanted.into_iter().collect();

        let gone: Vec<PathBuf> = watched
            .keys()
            .filter(|p| !wanted.contains(*p))
            .cloned()
            .collect();
        for path in gone {
            if let Some(id) = watched.remove(&path) {
                ids.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
            }
            let _ = watcher.unwatch(&path);
        }
        for path in wanted {
            if watched.contains_key(&path) {
                continue;
            }
            next_id += 1;
            let id = next_id;
            // Registered first so an event racing with watch() is not dropped.
            ids.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(id, path.clone());
            let config = WatchPathConfig::new(RecursiveMode::NonRecursive).with_user_data(id);
            if watcher.watch_with(&path, config).is_ok() {
                watched.insert(path, id);
            } else {
                ids.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
            }
        }
    }
}

fn debounce_loop(events: &mpsc::Receiver<Msg>, ids: &Ids, out: &async_channel::Sender<PathBuf>) {
    // folder -> (first event of the burst, latest event)
    let mut pending: HashMap<PathBuf, (Instant, Instant)> = HashMap::new();
    loop {
        let timeout = pending
            .values()
            .map(|&(first, last)| (last + DEBOUNCE).min(first + MAX_DELAY))
            .min()
            .map_or(Duration::from_secs(3600), |due| {
                due.saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(5))
            });
        let msg = match events.recv_timeout(timeout) {
            Ok(msg) => Some(msg),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let now = Instant::now();
        if let Some(msg) = msg {
            let map = ids.lock().unwrap_or_else(PoisonError::into_inner);
            let mut mark = |path: &PathBuf| {
                pending
                    .entry(path.clone())
                    .and_modify(|e| e.1 = now)
                    .or_insert((now, now));
            };
            match msg {
                Msg::Folder(id) => map.get(&id).into_iter().for_each(&mut mark),
                Msg::All => map.values().for_each(&mut mark),
            }
            drain_queued(events, &map, &mut mark);
        }
        let due: Vec<PathBuf> = pending
            .iter()
            .filter(|&(_, &(first, last))| {
                now.duration_since(last) >= DEBOUNCE || now.duration_since(first) >= MAX_DELAY
            })
            .map(|(path, _)| path.clone())
            .collect();
        for path in due {
            match out.try_send(path.clone()) {
                Ok(()) => {
                    pending.remove(&path);
                }
                Err(async_channel::TrySendError::Closed(_)) => return,
                // Consumer is behind: keep it pending and retry on a later tick.
                Err(async_channel::TrySendError::Full(_)) => {
                    if let Some(e) = pending.get_mut(&path) {
                        *e = (now - MAX_DELAY, now - DEBOUNCE);
                    }
                }
            }
        }
    }
}

/// Drains already-queued events under one lock so a 2000-file burst costs one wakeup.
fn drain_queued(
    events: &mpsc::Receiver<Msg>,
    map: &HashMap<u64, PathBuf>,
    mark: &mut impl FnMut(&PathBuf),
) {
    while let Ok(msg) = events.try_recv() {
        match msg {
            Msg::Folder(id) => map.get(&id).into_iter().for_each(&mut *mark),
            Msg::All => map.values().for_each(&mut *mark),
        }
    }
}
