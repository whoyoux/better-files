//! The default icon bundle, plus the few icons it leaves out.
use gpui_kit::{
    assets::{Assets, icon_assets},
    gpui::{AssetSource, Result, SharedString},
};
use std::borrow::Cow;

// An icon that is in neither bundle draws nothing, without any error.
icon_assets!(
    Extra,
    [
        AppWindow,
        ChartPie,
        ClipboardPaste,
        CodeXml,
        Columns2,
        Eject,
        FilePlus,
        FolderArchive,
        FolderPlus,
        FolderSearch,
        FolderTree,
        GitBranch,
        LayoutGrid,
        Link,
        List,
        ListChecks,
        PackageOpen,
        Pencil,
        RefreshCw,
        Scissors,
        SquarePlus,
        Star,
        StarOff,
        TextSearch,
        Trash
    ]
);

pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match Extra.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => Assets.load(path),
        }
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut icons = Assets.list(path)?;
        icons.extend(Extra.list(path)?);
        Ok(icons)
    }
}
