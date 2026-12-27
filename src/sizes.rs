//! Sizes of the folders in a list, counted when the user asks.
use super::*;
use files::Column;
use properties::Totals;
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::AtomicUsize,
};

const AT_ONCE: usize = 4;

pub struct Sizes {
    pub found: HashMap<PathBuf, u64>,
    /// Some of their contents could not be read.
    pub partial: HashSet<PathBuf>,
    pub total: usize,
    pub running: bool,
    /// The order of the list before, for the next folder.
    pub before: (Column, bool),
    cancel: Arc<AtomicBool>,
}

impl Drop for Sizes {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
impl Sizes {
    pub fn known(found: HashMap<PathBuf, u64>) -> Self {
        Self {
            found,
            partial: HashSet::new(),
            total: 0,
            running: false,
            before: (Column::Name, false),
            cancel: Default::default(),
        }
    }
}

impl Browser {
    pub(super) fn measure_folders(&mut self, cx: &mut Context<Self>) {
        let hidden = self.hidden;
        let tab = self.current();
        let folders: Arc<[PathBuf]> = tab
            .rows()
            .iter()
            // Other disks are not a part of this one.
            .filter(|entry| entry.directory && !entry.link)
            .filter(|entry| entry.path != std::path::Path::new(volumes::FOLDER))
            .map(|entry| entry.path.clone())
            .collect();
        let before = match &tab.sizes {
            Some(sizes) => sizes.before,
            None => (tab.column, tab.descending),
        };
        let cancel = Arc::<AtomicBool>::default();
        tab.sizes = Some(Sizes {
            found: HashMap::new(),
            partial: HashSet::new(),
            total: folders.len(),
            running: true,
            before,
            cancel: cancel.clone(),
        });
        tab.rebuild(hidden);
        let (tx, rx) = async_channel::unbounded();
        let next = Arc::<AtomicUsize>::default();
        for _ in 0..AT_ONCE {
            let (folders, cancel, next, tx) =
                (folders.clone(), cancel.clone(), next.clone(), tx.clone());
            cx.background_executor()
                .spawn(async move {
                    while let Some(path) = folders.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let totals = Totals {
                            cancel: cancel.clone(),
                            ..Default::default()
                        };
                        properties::measure(std::slice::from_ref(path), &totals);
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let _ = tx.try_send((path.clone(), totals));
                    }
                })
                .detach();
        }
        drop(tx);
        cx.spawn(async move |weak, cx| {
            loop {
                let result = rx.recv().await.ok();
                let done = result.is_none();
                let open = weak.update(cx, |this, cx| {
                    let hidden = this.hidden;
                    // Gone when the tab shows another folder or measures again.
                    let tab = this.tabs.iter_mut().map(|page| &mut page.tab).find(|tab| {
                        let sizes = tab.sizes.as_ref();
                        sizes.is_some_and(|sizes| Arc::ptr_eq(&sizes.cancel, &cancel))
                    });
                    let Some(tab) = tab else { return false };
                    let Some(sizes) = &mut tab.sizes else {
                        return false;
                    };
                    if let Some((path, totals)) = result {
                        if totals.unreadable.load(Ordering::Relaxed) > 0 {
                            sizes.partial.insert(path.clone());
                        }
                        let bytes = totals.bytes.load(Ordering::Relaxed);
                        sizes.found.insert(path, bytes);
                    } else {
                        // Rows move only once, when all sizes are known.
                        sizes.running = false;
                        tab.column = Column::Size;
                        tab.descending = true;
                    }
                    tab.rebuild(hidden);
                    cx.notify();
                    true
                });
                if done || !open.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }
}
