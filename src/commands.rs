use super::*;
use std::path::Path;

pub(super) enum NameAction {
    Folder,
    Rename(PathBuf),
}

impl Browser {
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
                        vec![folder],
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
                NameAction::Folder => "Creating folder…",
                NameAction::Rename(_) => "Renaming…",
            },
            vec![folder],
            move || {
                match action {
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

    pub(super) fn run_job(
        &mut self,
        label: &'static str,
        folders: Vec<PathBuf>,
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
                this.message = result.as_ref().err().map(|e| format!("{e:#}"));
                for i in 0..this.tabs.len() {
                    let tab = &mut this.tabs[i].tab;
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
