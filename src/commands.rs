use super::*;
use jobs::{Job, Kind};
use std::path::Path;
use transfer::{Conflict, Conflicts, Report};

pub(super) enum NameAction {
    File,
    Folder,
    Rename(PathBuf),
}

fn ask_about_shared_name(
    found: &Conflicts,
    w: &mut Window,
    cx: &mut Context<Browser>,
) -> impl Future<Output = Option<usize>> + use<> {
    let name = found.shared.as_ref().and_then(|path| path.file_name());
    let answer = w.prompt(
        PromptLevel::Warning,
        &tr!(
            "Several items are named “{}”",
            name.unwrap_or_default().to_string_lossy()
        ),
        Some(tr!(
            "Keep Both adds numbers to repeated names and to names the folder already has."
        )),
        &[
            PromptButton::new(tr!("Keep Both")),
            PromptButton::cancel(tr!("Cancel")),
        ],
        cx,
    );
    async move { answer.await.ok() }
}

fn ask_about_conflicts(
    found: &[PathBuf],
    paths: &[PathBuf],
    destination: &Path,
    w: &mut Window,
    cx: &mut Context<Browser>,
) -> impl Future<Output = Option<usize>> + use<> {
    let name = |path: &Path| {
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned()
    };
    let folder = name(destination);
    let title = match found {
        [item] => tr!("“{}” already exists in {}", name(item), folder),
        _ => tr!(
            "{} of {} items already exist in {}",
            found.len(),
            paths.len(),
            folder
        ),
    };
    let detail = tr!(
        "Keep Both adds a number to the new name. Replace moves the existing item to the Trash. Folders are replaced whole, not merged."
    );
    let answer = w.prompt(
        PromptLevel::Warning,
        &title,
        Some(detail),
        &[
            PromptButton::new(tr!("Keep Both")),
            PromptButton::new(tr!("Replace")),
            PromptButton::new(tr!("Skip")),
            PromptButton::cancel(tr!("Cancel")),
        ],
        cx,
    );
    async move { answer.await.ok() }
}

impl Browser {
    pub(super) fn selected_files(&self) -> Vec<(PathBuf, bool)> {
        let tab = self.tab();
        tab.rows()
            .iter()
            .filter(|e| tab.selected.contains(&e.path))
            .map(|e| (e.path.clone(), e.directory))
            .collect()
    }
    /// The first selected item, unless it is an app, which does not act as a folder.
    pub(super) fn selected_place(&self) -> Option<PathBuf> {
        let tab = self.tab();
        let first = tab.selected.first()?;
        let app = tab.rows().iter().any(|e| e.app && e.path == *first);
        (!app).then(|| first.clone())
    }
    /// Goes inside the selected app, when nothing else is selected.
    pub(super) fn show_contents(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab();
        if tab.selected.len() == 1
            && let Some(app) = tab
                .rows()
                .iter()
                .find(|e| e.app && tab.selected.contains(&e.path))
        {
            self.navigate(app.path.clone(), w, cx);
        }
    }
    pub(super) fn copy_items(&mut self, cut: bool, cx: &mut Context<Self>) {
        let files = self.selected_files();
        if files.is_empty() {
            return;
        }
        self.cut = None;
        self.message = Some(match clipboard::write(&files) {
            Ok(()) if cut => {
                let seq = clipboard::sequence();
                if seq != 0 {
                    self.cut = Some((seq, self.tab().selected.clone()));
                    tr!("Cut {} · Paste to move", files.len())
                } else {
                    tr!("Could not track clipboard · Copied instead").into()
                }
            }
            Ok(()) => tr!("Copied {} to clipboard", files.len()),
            Err(e) => e.to_string(),
        });
        cx.notify();
    }
    pub(super) fn paste(&mut self, destination: PathBuf, w: &mut Window, cx: &mut Context<Self>) {
        let sequence = clipboard::sequence();
        match clipboard::read() {
            Ok(paths) if paths.is_empty() => {
                self.message = Some(tr!("No files on the clipboard").into())
            }
            Ok(_) if sequence != clipboard::sequence() => {
                self.message = Some(tr!("Clipboard changed, paste again").into())
            }
            Ok(paths) => {
                let moving = self.cut.as_ref().is_some_and(|(seq, files)| {
                    *seq == sequence
                        && files.len() == paths.len()
                        && paths.iter().all(|p| files.contains(p))
                });
                self.transfer(paths, destination, moving, w, cx);
            }
            Err(e) => self.message = Some(e.to_string()),
        }
        cx.notify();
    }
    pub(super) fn transfer(
        &mut self,
        paths: Vec<PathBuf>,
        destination: PathBuf,
        moving: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.restarting || paths.is_empty() {
            return;
        }
        // Hold the slot while checking names and waiting for an answer.
        self.busy = true;
        let check = cx.background_executor().spawn({
            let (paths, destination) = (paths.clone(), destination.clone());
            async move { transfer::conflicts(&paths, &destination) }
        });
        cx.spawn_in(w, async move |weak, cx| {
            let found = check.await;
            let choice = match &found {
                Ok(found) if found.shared.is_some() => {
                    let answer = weak.update_in(cx, |_, w, cx| ask_about_shared_name(found, w, cx));
                    match answer {
                        Ok(answer) => (answer.await == Some(0)).then_some(Conflict::KeepBoth),
                        Err(_) => None,
                    }
                }
                Ok(found) if !found.existing.is_empty() => {
                    let answer = weak.update_in(cx, |_, w, cx| {
                        ask_about_conflicts(&found.existing, &paths, &destination, w, cx)
                    });
                    match answer {
                        Ok(answer) => match answer.await {
                            Some(0) => Some(Conflict::KeepBoth),
                            Some(1) => Some(Conflict::Replace),
                            Some(2) => Some(Conflict::Skip),
                            _ => None,
                        },
                        Err(_) => None,
                    }
                }
                _ => Some(Conflict::Stop),
            };
            let _ = weak.update(cx, |this, cx| {
                this.busy = false;
                match (found, choice) {
                    (Err(error), _) => this.message = Some(format!("{error:#}")),
                    (_, None) => {}
                    (Ok(_), Some(conflict)) => {
                        this.start_transfer(paths, destination, moving, conflict, cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_transfer(
        &mut self,
        paths: Vec<PathBuf>,
        destination: PathBuf,
        moving: bool,
        conflict: Conflict,
        cx: &mut Context<Self>,
    ) {
        if moving
            && self
                .cut
                .as_ref()
                .is_some_and(|(_, cut)| paths.iter().all(|path| cut.contains(path)))
        {
            self.cut = None;
        }
        let mut folders = vec![destination.clone()];
        if moving {
            // A move that fails halfway can still have changed the source folder.
            folders.extend(jobs::parents(paths.iter().map(PathBuf::as_path)));
        }
        self.run_job(
            Job {
                label: if moving {
                    tr!("Moving…")
                } else {
                    tr!("Copying…")
                },
                done: Some(if moving {
                    tr!("Moved to {}", destination.display())
                } else {
                    tr!("Copied to {}", destination.display())
                }),
                kind: if moving { Kind::Move } else { Kind::Copy },
                folders,
                undoing: None,
            },
            Arc::default(),
            move |control| transfer::transfer(&paths, &destination, moving, conflict, control),
            cx,
        );
    }

    pub(super) fn compress(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<_> = self.tab().selected.iter().cloned().collect();
        if !paths.is_empty() {
            self.run_archive(
                tr!("Compressing…"),
                tr!("Created"),
                paths,
                archive::compress,
                cx,
            );
        }
    }

    pub(super) fn extract(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.tab().selected.first().cloned() else {
            return;
        };
        let task =
            |paths: &[PathBuf], control: &transfer::Control| archive::extract(&paths[0], control);
        self.run_archive(tr!("Extracting…"), tr!("Extracted"), vec![path], task, cx);
    }

    fn run_archive(
        &mut self,
        label: &'static str,
        done: &str,
        paths: Vec<PathBuf>,
        task: fn(&[PathBuf], &transfer::Control) -> anyhow::Result<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let job = Job {
            label,
            done: Some(done.into()),
            // Shows progress, and Undo sends the result to the Trash.
            kind: Kind::Copy,
            folders: jobs::parents(paths.iter().map(PathBuf::as_path)),
            undoing: None,
        };
        let run = move |control: &transfer::Control| {
            Report::collect(|done| {
                let result = task(&paths, control)?;
                done.push((paths[0].clone(), result));
                Ok(())
            })
        };
        self.run_job(job, Arc::default(), run, cx);
    }

    pub(super) fn trash(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let selection = &self.tab().selected;
        if selection.is_empty() || self.busy || self.restarting {
            return;
        }
        let items = if selection.len() == 1 {
            tr!(
                "“{}”",
                selection
                    .first()
                    .unwrap()
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            )
        } else {
            lang::count(selection.len() as u64, lang::Noun::Item)
        };
        let question = tr!("Move {} to the Trash?", items);
        let done = tr!("Moved to the Trash");
        let paths = selection.clone();
        let answer = w.prompt(
            PromptLevel::Warning,
            &question,
            None,
            &[
                PromptButton::cancel(tr!("Cancel")),
                PromptButton::new(tr!("Move")),
            ],
            cx,
        );
        cx.spawn(async move |weak, cx| {
            if answer.await == Ok(1) {
                let _ = weak.update(cx, |this, cx| {
                    this.trash_paths(paths.into_iter().collect(), Some(done.into()), None, cx)
                });
            }
        })
        .detach();
    }

    pub(super) fn rename_selected(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.tab().selected.len() == 1
            && let Some(path) = self.tab().selected.first()
        {
            self.begin_name(NameAction::Rename(path.clone()), w, cx);
        } else {
            self.begin_batch(w, cx);
        }
    }
    pub(super) fn begin_name(
        &mut self,
        action: NameAction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.restarting {
            return;
        }
        self.message = None;
        let value = match &action {
            NameAction::File => tr!("Untitled.txt").into(),
            NameAction::Folder => tr!("New folder").into(),
            NameAction::Rename(source) => source
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        };
        self.naming = Some(action);
        self.name.update(cx, |input, cx| {
            input.set_value(value, w, cx);
            input.focus(w, cx);
            input.select_all(w, cx);
        });
        cx.notify();
    }

    pub(super) fn submit_name(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.naming.is_none() || self.busy {
            return;
        }
        let name = self.name.read(cx).value().to_string();
        if Path::new(&name).file_name() != Some(name.as_ref()) || name.contains('\0') {
            self.message = Some(tr!("Enter a single valid name").into());
            cx.notify();
            return;
        }
        let action = self.naming.take().unwrap();
        // A search result can live below the open folder.
        let folder = match &action {
            NameAction::Rename(source) => source.parent().map(Path::to_owned),
            _ => None,
        }
        .unwrap_or_else(|| self.tab().path.clone());
        let target = folder.join(name);
        self.focus.focus(w, cx);
        self.run_job(
            Job {
                label: match action {
                    NameAction::File => tr!("Creating file…"),
                    NameAction::Folder => tr!("Creating folder…"),
                    NameAction::Rename(_) => tr!("Renaming…"),
                },
                done: match &action {
                    NameAction::Rename(source) => source
                        .file_name()
                        .map(|name| tr!("Renamed from “{}”", name.to_string_lossy())),
                    _ => Some(tr!("Created").into()),
                },
                kind: match action {
                    NameAction::Rename(_) => Kind::Move,
                    _ => Kind::Create,
                },
                folders: vec![folder],
                undoing: None,
            },
            Arc::default(),
            move |_| {
                Report::collect(|done| {
                    let source = match action {
                        NameAction::File => {
                            std::fs::File::create_new(&target)?;
                            target.clone()
                        }
                        NameAction::Folder => {
                            std::fs::create_dir(&target)?;
                            target.clone()
                        }
                        NameAction::Rename(source) => {
                            if source == target {
                                return Ok(());
                            }
                            rename::rename(&source, &target)?;
                            source
                        }
                    };
                    done.push((source, target));
                    Ok(())
                })
            },
            cx,
        );
    }
}
