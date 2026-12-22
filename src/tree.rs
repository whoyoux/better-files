//! Folders expanded in the sidebar.
use super::*;
use gpui_kit::{
    component::{Icon, IconName as I, tooltip::Tooltip},
    prelude::FluentBuilder,
};
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
};
use view::{Colors, line};

/// The sidebar is not a virtual list, so a huge folder shows only its start.
const SHOWN: usize = 200;

struct Branch {
    name: String,
    path: PathBuf,
    hidden: bool,
}

#[derive(Default)]
pub(super) struct Tree {
    expanded: BTreeSet<PathBuf>,
    /// Subfolders of expanded folders. Missing while the first read runs.
    branches: HashMap<PathBuf, Vec<Branch>>,
}

impl Tree {
    pub(super) fn folders(&self) -> impl Iterator<Item = &PathBuf> {
        self.expanded.iter()
    }

    /// Take subfolders from a listing that was read anyway.
    pub(super) fn update(&mut self, folder: &Path, entries: &[files::Entry]) {
        if !self.expanded.contains(folder) {
            return;
        }
        let branches = entries
            .iter()
            // Mac apps are folders that open as files.
            .filter(|e| e.directory && !(cfg!(target_os = "macos") && e.name.ends_with(".app")))
            .map(|e| Branch {
                name: e.name.clone(),
                path: e.path.clone(),
                hidden: e.hidden,
            })
            .collect();
        self.branches.insert(folder.to_owned(), branches);
    }
}

impl Browser {
    fn toggle_branch(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.tree.expanded.remove(path) {
            self.tree.branches.remove(path);
        } else {
            self.tree.expanded.insert(path.to_owned());
            self.load_branch(path.to_owned(), cx);
        }
        self.sync_watcher();
        cx.notify();
    }

    /// Does nothing unless the folder is expanded.
    pub(super) fn load_branch(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.tree.expanded.contains(&path) {
            return;
        }
        let task = cx.background_executor().spawn({
            let path = path.clone();
            async move { files::scan(&path, |_| {}, || false) }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                // An unreadable or removed folder shows as having no subfolders.
                this.tree.update(&path, &result.unwrap_or_default());
                cx.notify();
            });
        })
        .detach();
    }

    /// One sidebar row followed by its expanded subfolders.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn branch(
        &self,
        rail: Stateful<Div>,
        label: &str,
        path: &Path,
        icon: I,
        depth: usize,
        serial: &mut usize,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        *serial += 1;
        let expanded = self.tree.expanded.contains(path);
        let children = self.tree.branches.get(path);
        let shown = |branch: &&Branch| self.hidden || !branch.hidden;
        let empty = children.is_some_and(|list| !list.iter().any(|b| shown(&b)));
        let path = path.to_owned();
        let (toggle, target) = (path.clone(), path.clone());
        let hint = path.display().to_string();
        let row = line()
            .id(("location", *serial))
            .map(|s| self.drop_target(s, path.clone(), c, cx))
            .rounded_md()
            .gap(px(7.))
            .h(px(if depth == 0 { 33. } else { 27. }))
            .pl(px(2. + 13. * depth.min(12) as f32))
            .pr(px(6.))
            .flex_shrink_0()
            .cursor_pointer()
            .hover(move |s| s.bg(c.hover))
            .when(path == self.tab().path, |s| s.bg(c.pick).text_color(c.ink))
            .child(
                line()
                    .id(("toggle", *serial))
                    .size(px(16.))
                    .flex_shrink_0()
                    .justify_center()
                    .rounded_sm()
                    .text_color(c.low)
                    .when(!empty, |s| {
                        s.hover(move |s| s.bg(c.pick)).child(
                            Icon::new(if expanded {
                                I::ChevronDown
                            } else {
                                I::ChevronRight
                            })
                            .size(px(12.)),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_branch(&toggle, cx);
                    })),
            )
            .child(
                Icon::new(icon)
                    .size(px(if depth == 0 { 16. } else { 14. }))
                    .flex_shrink_0()
                    .text_color(c.ink),
            )
            .child(div().min_w_0().truncate().child(lang::t(label).to_owned()))
            .when(cfg!(windows) && depth == 0, |s| {
                s.tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
            })
            .on_click(cx.listener(move |this, _, w, cx| this.navigate(target.clone(), w, cx)));
        let mut rail = rail.child(row);
        let Some(children) = children else {
            return rail;
        };
        let total = children.iter().filter(shown).count();
        for child in children.iter().filter(shown).take(SHOWN) {
            rail = self.branch(
                rail,
                &child.name,
                &child.path,
                I::Folder,
                depth + 1,
                serial,
                c,
                cx,
            );
        }
        if total > SHOWN {
            *serial += 1;
            rail = rail.child(
                line()
                    .id(("location", *serial))
                    .h(px(27.))
                    .flex_shrink_0()
                    .pl(px(25. + 13. * (depth + 1).min(12) as f32))
                    .text_color(c.low)
                    .cursor_pointer()
                    .child(tr!("{} more…", total - SHOWN))
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.navigate(path.clone(), w, cx)),
                    ),
            );
        }
        rail
    }
}
