//! Runs one file operation at a time and remembers how to reverse it.
use super::*;
use std::path::Path;
use transfer::{Control, Report};

const UNDO_LIMIT: usize = 50;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Create,
    Copy,
    /// Renames count as moves.
    Move,
    Trash,
}

pub(super) enum Undo {
    /// Original and current path of each item.
    Move(Vec<(PathBuf, PathBuf)>),
    /// Copies and new items. Undo sends them to the Trash.
    Create(Vec<PathBuf>),
    /// The system Trash keeps these. Holds a place so undo never skips to an older action.
    Trash,
}

pub(super) struct Job {
    pub label: &'static str,
    /// Status text after success, following the item name or count.
    pub done: Option<String>,
    pub kind: Kind,
    /// Folders to refresh even if the operation fails.
    pub folders: Vec<PathBuf>,
    /// The action this job reverses.
    pub undoing: Option<Undo>,
}

pub(super) fn send_to_trash(paths: &[PathBuf]) -> anyhow::Result<()> {
    let context = trash::TrashContext::new();
    #[cfg(target_os = "macos")]
    let context = {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut native = context;
        native.set_delete_method(DeleteMethod::NsFileManager);
        native
    };
    Ok(context.delete_all(paths)?)
}

fn describe(done: &[(PathBuf, PathBuf)]) -> String {
    match done {
        [(_, item)] => format!(
            "“{}”",
            item.file_name().unwrap_or_default().to_string_lossy()
        ),
        _ => format!("{} items", done.len()),
    }
}

pub(super) fn parents<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Vec<PathBuf> {
    let set: std::collections::BTreeSet<_> =
        paths.into_iter().filter_map(|path| path.parent()).collect();
    set.into_iter().map(Path::to_owned).collect()
}

impl Browser {
    pub(super) fn run_job(
        &mut self,
        job: Job,
        control: Arc<Control>,
        task: impl FnOnce(&Control) -> Report + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.restarting {
            return;
        }
        self.busy = true;
        self.undo_offer = None;
        self.message = Some(job.label.into());
        self.transfer = matches!(job.kind, Kind::Copy | Kind::Move).then(|| control.clone());
        let generation = self.tab().generation;
        let worker = cx
            .background_executor()
            .spawn(async move { task(&control) });
        cx.spawn(async move |weak, cx| {
            let report = worker.await;
            let _ = weak.update(cx, |this, cx| {
                this.finish_job(job, report, generation, cx);
            });
        })
        .detach();
        if self.transfer.is_some() {
            cx.spawn(async move |weak, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(100))
                        .await;
                    let running = weak.update(cx, |this, cx| {
                        cx.notify();
                        this.transfer.is_some()
                    });
                    if !running.unwrap_or(false) {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn finish_job(&mut self, job: Job, report: Report, generation: u64, cx: &mut Context<Self>) {
        self.busy = false;
        self.transfer = None;
        let Report {
            done,
            skipped,
            error,
        } = report;
        self.message = match &error {
            Some(error) if done.is_empty() => Some(format!("{error:#}")),
            Some(error) => Some(format!("{} done · {error:#}", describe(&done))),
            None if done.is_empty() => (skipped > 0).then(|| format!("Skipped {skipped}")),
            None => job.done.as_ref().map(|text| {
                let skipped = if skipped > 0 {
                    format!(" · Skipped {skipped}")
                } else {
                    String::new()
                };
                format!("{} · {text}{skipped}", describe(&done))
            }),
        };

        let undo = match job.undoing {
            // Keep whatever could not be put back, so it can be tried again.
            Some(Undo::Move(mut pairs)) if error.is_some() => {
                pairs.retain(|(_, current)| !done.iter().any(|(from, _)| from == current));
                Some(Undo::Move(pairs))
            }
            Some(Undo::Create(mut paths)) if error.is_some() => {
                paths.retain(|path| path.symlink_metadata().is_ok());
                Some(Undo::Create(paths))
            }
            Some(_) => None,
            None if done.is_empty() => None,
            None => Some(match job.kind {
                Kind::Move => Undo::Move(done.clone()),
                Kind::Copy | Kind::Create => {
                    Undo::Create(done.iter().map(|(_, to)| to.clone()).collect())
                }
                Kind::Trash => Undo::Trash,
            }),
        };
        if let Some(undo) = undo {
            if !matches!(undo, Undo::Trash) && self.message.is_some() {
                self.undo_offer = self.message.clone();
            }
            self.undo.push(undo);
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
        }

        let mut folders = job.folders;
        folders.extend(parents(
            done.iter()
                .flat_map(|(from, to)| [from.as_path(), to.as_path()]),
        ));
        for i in 0..self.tabs.len() {
            let tab = &mut self.tabs[i].tab;
            let moved = match job.kind {
                Kind::Move => done
                    .iter()
                    .find_map(|(from, to)| Some(to.join(tab.path.strip_prefix(from).ok()?))),
                // Deleting an ancestor returns its open tabs to the surviving parent.
                Kind::Trash => done
                    .iter()
                    .find(|(from, _)| tab.path.starts_with(from))
                    .and_then(|(from, _)| from.parent().map(Path::to_owned)),
                _ => None,
            };
            if let Some(path) = moved {
                // Joining an empty remainder would leave a trailing separator.
                tab.path = path.components().collect();
                tab.entries.clear();
                tab.visible.clear();
                tab.select([]);
                self.reload_page(i, cx);
                continue;
            }
            if !folders.contains(&tab.path) && tab.search.is_none() {
                continue;
            }
            if tab.generation == generation && job.kind != Kind::Trash {
                let here: Vec<_> = done
                    .iter()
                    .filter(|(_, to)| tab.search.is_some() || to.parent() == Some(&tab.path))
                    .map(|(_, to)| to.clone())
                    .collect();
                if !here.is_empty() {
                    tab.select(here);
                }
            }
            self.reload_page(i, cx);
        }
        for i in 0..self.tabs.len() {
            self.search_page(i, true, cx);
        }
        cx.notify();
    }

    pub(super) fn trash_paths(
        &mut self,
        paths: Vec<PathBuf>,
        done: Option<String>,
        undoing: Option<Undo>,
        cx: &mut Context<Self>,
    ) {
        let job = Job {
            label: "Moving to Trash…",
            done,
            kind: Kind::Trash,
            folders: parents(paths.iter().map(PathBuf::as_path)),
            undoing,
        };
        self.run_job(
            job,
            Arc::default(),
            move |_| {
                let error = send_to_trash(&paths).err();
                Report {
                    // A failure can come after some items already went.
                    done: paths
                        .into_iter()
                        .filter(|path| error.is_none() || path.symlink_metadata().is_err())
                        .map(|path| (path.clone(), path))
                        .collect(),
                    skipped: 0,
                    error,
                }
            },
            cx,
        );
    }

    pub(super) fn undo(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.restarting || self.naming.is_some() {
            return;
        }
        self.undo_offer = None;
        match self.undo.pop() {
            None => self.message = Some("Nothing to undo".into()),
            Some(Undo::Trash) => {
                self.message = Some(
                    if cfg!(windows) {
                        "Restore deleted items from the Recycle Bin"
                    } else {
                        "Restore deleted items from the Trash"
                    }
                    .into(),
                )
            }
            Some(Undo::Create(mut paths)) => {
                paths.retain(|path| path.symlink_metadata().is_ok());
                if paths.is_empty() {
                    self.message = Some("Those items are already gone".into());
                } else {
                    let bin = if cfg!(windows) {
                        "Undone, now in the Recycle Bin"
                    } else {
                        "Undone, now in the Trash"
                    };
                    self.trash_paths(
                        paths.clone(),
                        Some(bin.into()),
                        Some(Undo::Create(paths)),
                        cx,
                    );
                }
            }
            Some(Undo::Move(pairs)) => {
                let back: Vec<_> = pairs
                    .iter()
                    .rev()
                    .map(|(from, to)| (to.clone(), from.clone()))
                    .collect();
                self.run_job(
                    Job {
                        label: "Undoing…",
                        done: Some("Undone".into()),
                        kind: Kind::Move,
                        folders: vec![],
                        undoing: Some(Undo::Move(pairs)),
                    },
                    Arc::default(),
                    move |control| transfer::move_pairs(back, control),
                    cx,
                );
            }
        }
        cx.notify();
    }
}
