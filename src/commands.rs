use super::*;
use std::path::Path;

impl Browser {
    pub(super) fn begin_name(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.restarting {
            return;
        }
        self.message = None;
        self.naming = true;
        self.name.update(cx, |input, cx| {
            input.set_value("New folder", w, cx);
            input.focus(w, cx);
            input.select_all(w, cx);
        });
        cx.notify();
    }

    pub(super) fn submit_name(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.naming {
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
        self.naming = false;
        self.focus.focus(w, cx);
        self.run_job(
            "Creating folder…",
            vec![folder],
            move || {
                std::fs::create_dir(&target)?;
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
