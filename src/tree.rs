//! Folders expanded in the sidebar.
use super::*;
use gpui_kit::{
    assets::IconName as L,
    component::{
        Icon, IconName as I,
        menu::{ContextMenuExt, PopupMenu, PopupMenuItem},
    },
    prelude::FluentBuilder,
};
use places::FavoriteLabel;
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
};
use view::{Colors, glyph, line, tool};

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
            .filter(|e| e.directory && !e.name.ends_with(".app"))
            .map(|e| Branch {
                name: e.name.clone(),
                path: e.path.clone(),
                hidden: e.hidden,
            })
            .collect();
        self.branches.insert(folder.to_owned(), branches);
    }
}

/// What a sidebar row stands for, which decides its menu.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Place {
    Folder,
    Favorite,
    /// A disk that can be ejected.
    Disk,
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

    fn place_menu(
        &self,
        path: &Path,
        place: Place,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        type Act = fn(&mut Browser, &Path, &mut Window, &mut Context<Browser>);
        let weak = cx.weak_entity();
        let path = path.to_owned();
        let known = self.favorites.contains(&path);
        move |menu, _, _| {
            let item = |label: &'static str, icon: L, act: Act| {
                let (weak, path) = (weak.clone(), path.clone());
                PopupMenuItem::new(label)
                    .icon(glyph(icon, c))
                    .on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |this, cx| act(this, &path, w, cx));
                    })
            };
            let menu = menu.item(item(
                tr!("Open in New Tab"),
                L::SquarePlus,
                |this, path, w, cx| this.open_tab(path.to_owned(), w, cx),
            ));
            let menu = menu.when(place == Place::Disk, |menu| {
                menu.item(item(tr!("Eject"), L::Eject, |this, path, w, cx| {
                    this.eject(path, w, cx)
                }))
            });
            if place == Place::Favorite {
                menu.item(item(
                    tr!("Remove from Favorites"),
                    L::StarOff,
                    |this, path, _, cx| this.remove_favorite(path, cx),
                ))
            } else if !known {
                menu.item(item(
                    tr!("Add to Favorites"),
                    L::Star,
                    |this, path, _, cx| this.add_favorites([path.to_owned()], cx),
                ))
            } else {
                menu
            }
        }
    }

    /// One sidebar row followed by its expanded subfolders.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn branch(
        &self,
        rail: Stateful<Div>,
        label: String,
        path: &Path,
        icon: I,
        place: Place,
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
        let menu = self.place_menu(&path, place, c, cx);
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
            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
            .when(place == Place::Disk, |s| {
                let disk = path.clone();
                s.child(
                    tool(tr!("Eject"), L::Eject, c)
                        .size(px(22.))
                        .flex_shrink_0()
                        .text_color(c.low)
                        .on_click(cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.eject(&disk, w, cx);
                        })),
                )
            })
            .on_click(cx.listener(move |this, _, w, cx| this.navigate(target.clone(), w, cx)));
        let row = if place == Place::Favorite {
            let onto = path.clone();
            row.on_drag(path.clone(), move |_, _, _, cx| {
                cx.new(|_| FavoriteLabel(label.clone()))
            })
            .drag_over::<PathBuf>(move |s, _, _, _| s.bg(c.pick))
            .on_drop(cx.listener(move |this, path: &PathBuf, _, cx| {
                cx.stop_propagation();
                this.move_favorite(path, &onto, cx);
            }))
        } else {
            row
        };
        let mut rail = rail.child(row.context_menu(menu));
        let Some(children) = children else {
            return rail;
        };
        let total = children.iter().filter(shown).count();
        for child in children.iter().filter(shown).take(SHOWN) {
            rail = self.branch(
                rail,
                child.name.clone(),
                &child.path,
                I::Folder,
                Place::Folder,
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
