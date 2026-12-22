use super::*;
use std::path::Path;

pub(super) enum NameAction {
    File,
    Folder,
    Rename(PathBuf),
}

impl Browser {
    pub(super) fn selected_files(&self) -> Vec<(PathBuf, bool)> {
        let tab = self.tab();
        tab.entries
            .iter()
            .filter(|e| tab.selected.contains(&e.path))
            .map(|e| (e.path.clone(), e.directory))
            .collect()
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
                    format!("Cut {} · Paste to move", files.len())
                } else {
                    "Could not track clipboard · Copied instead".into()
                }
            }
            Ok(()) => format!("Copied {} to clipboard", files.len()),
            Err(e) => e.to_string(),
        });
        cx.notify();
    }
    pub(super) fn paste(&mut self, destination: PathBuf, cx: &mut Context<Self>) {
        let sequence = clipboard::sequence();
        match clipboard::read() {
            Ok(paths) if paths.is_empty() => {
                self.message = Some("No files on the clipboard".into())
            }
            Ok(_) if sequence != clipboard::sequence() => {
                self.message = Some("Clipboard changed, paste again".into())
            }
            Ok(paths) => {
                let moving = self.cut.as_ref().is_some_and(|(seq, files)| {
                    *seq == sequence
                        && files.len() == paths.len()
                        && paths.iter().all(|p| files.contains(p))
                });
                if !self.busy && !self.restarting {
                    self.cut = None;
                    self.transfer(paths, destination, moving, cx);
                }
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
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.restarting || paths.is_empty() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel_transfer = Some(cancel.clone());
        let mut folders = vec![destination.clone()];
        let mut redirects = Vec::new();
        if moving {
            for path in &paths {
                if let Some(name) = path.file_name()
                    && self.tabs.iter().any(|page| page.tab.path.starts_with(path))
                {
                    redirects.push((path.clone(), destination.join(name)));
                }
                if let Some(parent) = path.parent()
                    && !folders.iter().any(|p| p == parent)
                {
                    folders.push(parent.to_owned());
                }
            }
        }
        self.run_job(
            if moving { "Moving…" } else { "Copying…" },
            Some(format!(
                "{} to {}",
                if moving { "Moved" } else { "Copied" },
                destination.display()
            )),
            folders,
            redirects,
            move || transfer::transfer(&paths, &destination, moving, &cancel),
            cx,
        );
    }

    pub(super) fn trash(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let selection = &self.tab().selected;
        if selection.is_empty() || self.busy || self.restarting {
            return;
        }
        let items = if selection.len() == 1 {
            format!(
                "“{}”",
                selection
                    .first()
                    .unwrap()
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            )
        } else {
            format!("{} items", selection.len())
        };
        let bin = if cfg!(windows) {
            "the Recycle Bin"
        } else {
            "the Trash"
        };
        let paths = selection.clone();
        let folder = self.tab().path.clone();
        let answer = w.prompt(
            PromptLevel::Warning,
            &format!("Move {items} to {bin}?"),
            None,
            &["Cancel", "Move"],
            cx,
        );
        cx.spawn(async move |weak, cx| {
            if answer.await == Ok(1) {
                let _ = weak.update(cx, |this, cx| {
                    this.run_job(
                        "Moving to Trash…",
                        None,
                        vec![folder.clone()],
                        paths
                            .iter()
                            .filter(|p| this.tabs.iter().any(|page| page.tab.path.starts_with(p)))
                            .map(|p| (p.clone(), folder.clone()))
                            .collect(),
                        move || {
                            let context = trash::TrashContext::new();
                            #[cfg(target_os = "macos")]
                            let context = {
                                use trash::macos::{DeleteMethod, TrashContextExtMacos};
                                let mut native = context;
                                native.set_delete_method(DeleteMethod::NsFileManager);
                                native
                            };
                            context.delete_all(paths)?;
                            Ok(vec![])
                        },
                        cx,
                    )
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
            NameAction::File => "Untitled.txt".into(),
            NameAction::Folder => "New folder".into(),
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
        if Path::new(&name).file_name() != Some(name.as_ref())
            || name.contains('\0')
            || cfg!(windows)
                && (name.contains([':', '*', '?', '"', '<', '>', '|'])
                    || name.ends_with([' ', '.']))
        {
            self.message = Some("Enter a single valid name".into());
            cx.notify();
            return;
        }
        let folder = self.tab().path.clone();
        let target = folder.join(name);
        let action = self.naming.take().unwrap();
        self.focus.focus(w, cx);
        self.run_job(
            match action {
                NameAction::File => "Creating file…",
                NameAction::Folder => "Creating folder…",
                NameAction::Rename(_) => "Renaming…",
            },
            None,
            vec![folder],
            match &action {
                NameAction::Rename(source) => vec![(source.clone(), target.clone())],
                _ => vec![],
            },
            move || {
                match action {
                    NameAction::File => {
                        std::fs::File::create_new(&target)?;
                    }
                    NameAction::Folder => std::fs::create_dir(&target)?,
                    NameAction::Rename(source) if source != target => {
                        rename::rename(&source, &target)?
                    }
                    NameAction::Rename(_) => {}
                }
                Ok(vec![target])
            },
            cx,
        );
    }

    fn run_job(
        &mut self,
        label: &'static str,
        done: Option<String>,
        folders: Vec<PathBuf>,
        redirects: Vec<(PathBuf, PathBuf)>,
        task: impl FnOnce() -> anyhow::Result<Vec<PathBuf>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.restarting {
            return;
        }
        self.busy = true;
        self.message = Some(label.into());
        let generation = self.tab().generation;
        let worker = cx.background_executor().spawn(async move { task() });
        cx.spawn(async move |weak, cx| {
            let result = worker.await;
            let _ = weak.update(cx, |this, cx| {
                this.busy = false;
                this.cancel_transfer = None;
                this.message = match &result {
                    Ok(items) if items.is_empty() => None,
                    Ok(items) => done.map(|done| match items.as_slice() {
                        [item] => format!(
                            "“{}” · {done}",
                            item.file_name().unwrap_or_default().to_string_lossy()
                        ),
                        _ => format!("{} items · {done}", items.len()),
                    }),
                    Err(e) => Some(format!("{e:#}")),
                };
                for i in 0..this.tabs.len() {
                    let tab = &mut this.tabs[i].tab;
                    if let Ok(created) = &result
                        && let Some((from, to)) = redirects
                            .iter()
                            .find(|(from, _)| tab.path.starts_with(from))
                    {
                        // Deleting an ancestor returns its open tabs to the surviving parent.
                        tab.path = if created.is_empty() || tab.path == *from {
                            to.clone()
                        } else {
                            to.join(tab.path.strip_prefix(from).unwrap())
                        };
                        tab.entries.clear();
                        tab.visible.clear();
                        tab.select([]);
                        this.reload_page(i, cx);
                        continue;
                    }
                    if !folders.contains(&tab.path) {
                        continue;
                    }
                    if tab.generation == generation
                        && let Ok(created) = &result
                        && created
                            .first()
                            .is_some_and(|p| p.parent() == Some(&tab.path))
                    {
                        tab.select(created.iter().cloned());
                    }
                    this.reload_page(i, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
