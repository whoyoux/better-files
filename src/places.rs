//! Folders the user keeps at hand: favorites in the sidebar.
use super::*;
use dragging::DraggedFiles;
use gpui_kit::{assets::IconName as L, component::Icon, prelude::FluentBuilder};
use std::path::Path;
use view::{Colors, line};

/// A favorite being moved to another position.
pub(super) struct FavoriteLabel(pub(super) String);

impl Render for FavoriteLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = Colors::new(Theme::global(cx).is_dark());
        line()
            .h(px(30.))
            .px_3()
            .rounded_md()
            .shadow_md()
            .bg(c.bg)
            .text_size(px(13.))
            .text_color(c.fg)
            .child(self.0.clone())
    }
}

/// The user's own folders with names the interface translates.
pub(super) fn standard(home: &Path) -> Vec<(&'static str, PathBuf)> {
    let mut found = vec![("Home", home.to_owned())];
    if let Some(dirs) = directories::UserDirs::new() {
        for (name, dir) in [
            ("Desktop", dirs.desktop_dir()),
            ("Downloads", dirs.download_dir()),
            ("Documents", dirs.document_dir()),
            ("Pictures", dirs.picture_dir()),
        ] {
            found.extend(dir.map(|dir| (name, dir.to_owned())));
        }
    }
    found
}

/// Where a path is after a folder above it moved.
pub(super) fn moved(path: &Path, pairs: &[(PathBuf, PathBuf)]) -> Option<PathBuf> {
    let (rest, to) = pairs
        .iter()
        .find_map(|(from, to)| Some((path.strip_prefix(from).ok()?, to)))?;
    // Joining an empty remainder would leave a trailing separator.
    Some(to.join(rest).components().collect())
}

impl Browser {
    /// The name shown for a folder, translated if it is a standard one.
    pub(super) fn place_name(&self, path: &Path) -> String {
        match self.standard.iter().find(|(_, known)| known == path) {
            Some((name, _)) => lang::t(name).to_owned(),
            None => path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
        }
    }

    fn save_favorites(&self, cx: &App) {
        // A path JSON cannot hold drops this save and keeps the previous one.
        if let Ok(value) = serde_json::to_value(&self.favorites) {
            settings::save("favorites.json", value, cx);
        }
    }

    pub(super) fn add_favorites(
        &mut self,
        paths: impl IntoIterator<Item = PathBuf>,
        cx: &mut Context<Self>,
    ) {
        for path in paths {
            if !self.favorites.contains(&path) {
                self.favorites.push(path);
            }
        }
        self.save_favorites(cx);
        cx.notify();
    }

    pub(super) fn remove_favorite(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.favorites.retain(|favorite| favorite != path);
        self.save_favorites(cx);
        cx.notify();
    }

    /// Puts a favorite in the place of another one, which makes room for it.
    pub(super) fn move_favorite(&mut self, path: &Path, onto: &Path, cx: &mut Context<Self>) {
        let place = |wanted: &Path| self.favorites.iter().position(|path| path == wanted);
        if let (Some(from), Some(to)) = (place(path), place(onto)) {
            let favorite = self.favorites.remove(from);
            self.favorites.insert(to, favorite);
            self.save_favorites(cx);
            cx.notify();
        }
    }

    /// Favorites and recent folders follow folders that were renamed or moved here.
    pub(super) fn follow_moves(&mut self, pairs: &[(PathBuf, PathBuf)], cx: &App) {
        let mut changed = false;
        for favorite in &mut self.favorites {
            if let Some(path) = moved(favorite, pairs) {
                *favorite = path;
                changed = true;
            }
        }
        if changed {
            self.save_favorites(cx);
        }
        let mut changed = false;
        for recent in &mut self.recent {
            if let Some(path) = moved(recent, pairs) {
                *recent = path;
                changed = true;
            }
        }
        if changed {
            self.save_recent(cx);
        }
    }

    /// Appears below the favorites while a folder is being dragged.
    pub(super) fn favorite_zone(&self, c: Colors, cx: &mut Context<Self>) -> impl IntoElement {
        let over = self.drag.as_ref().is_some_and(|drag| drag.favorite);
        line()
            .id("add-favorite")
            .h(px(33.))
            .flex_shrink_0()
            .px(px(8.))
            .gap(px(7.))
            .rounded_md()
            .border_1()
            .border_dashed()
            .border_color(if over { c.ink } else { c.low })
            .text_color(if over { c.ink } else { c.low })
            .when(over, |s| s.bg(c.pick))
            .child(Icon::new(L::Star).size(px(14.)).flex_shrink_0())
            .child(div().min_w_0().truncate().child(tr!("Add to Favorites")))
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                if cx.has_active_drag()
                    && let Some(drag) = &mut this.drag
                {
                    drag.favorite = true;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, files: &DraggedFiles, _, cx| {
                cx.stop_propagation();
                this.drag = None;
                let files = files.0.get().map(FileDragPaths::entries);
                let folders = files
                    .into_iter()
                    .flatten()
                    .filter(|(path, folder)| *folder && !files::is_app(path, true));
                let folders: Vec<_> = folders.map(|(path, _)| path.clone()).collect();
                this.add_favorites(folders, cx);
            }))
            .on_drop(cx.listener(|this, files: &ExternalPaths, _, cx| {
                cx.stop_propagation();
                this.drag = None;
                let folders = files.paths().iter();
                let folders = folders.filter(|path| path.is_dir() && !files::is_app(path, true));
                this.add_favorites(folders.cloned().collect::<Vec<_>>(), cx);
            }))
    }
}
