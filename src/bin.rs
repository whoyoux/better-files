//! Sending items to the system Trash or Recycle Bin and taking them back.
use crate::transfer::{Control, Report};
use std::path::PathBuf;

/// Pairs each original path with where the item is now.
#[cfg(target_os = "macos")]
pub fn send(paths: &[PathBuf]) -> Report {
    use anyhow::Context;
    use objc2_foundation::{NSFileManager, NSURL};
    Report::collect(|done| {
        for path in paths {
            let url = NSURL::from_file_path(path).context("Not a file path")?;
            let mut place = None;
            NSFileManager::defaultManager()
                .trashItemAtURL_resultingItemURL_error(&url, Some(&mut place))
                .map_err(|error| anyhow::anyhow!("{}", error.localizedDescription()))?;
            let place = place.and_then(|url| url.to_file_path());
            // Without a known place the item is still safe, only not undoable.
            done.push((path.clone(), place.unwrap_or_else(|| path.clone())));
        }
        Ok(())
    })
}

/// The Recycle Bin finds items by their original path, so both sides are the same.
#[cfg(windows)]
pub fn send(paths: &[PathBuf]) -> Report {
    let error = trash::delete_all(paths).err();
    Report {
        // A failure can come after some items already went.
        done: paths
            .iter()
            .filter(|path| error.is_none() || path.symlink_metadata().is_err())
            .map(|path| (path.clone(), path.clone()))
            .collect(),
        skipped: 0,
        error: error.map(Into::into),
    }
}

/// Puts items back without replacing anything. Takes what `send` reported.
#[cfg(target_os = "macos")]
pub fn restore(pairs: Vec<(PathBuf, PathBuf)>, control: &Control) -> Report {
    let back = pairs
        .into_iter()
        .rev()
        .map(|(from, place)| (place, from))
        .collect();
    crate::transfer::move_pairs(back, control)
}

#[cfg(windows)]
pub fn restore(pairs: Vec<(PathBuf, PathBuf)>, _: &Control) -> Report {
    use anyhow::Context;
    use trash::os_limited::{list, restore_all};
    Report::collect(|done| {
        let mut items = list()?;
        // The same path can be there several times. The newest one is ours.
        items.sort_by_key(|item| std::cmp::Reverse(item.time_deleted));
        for (path, _) in pairs.into_iter().rev() {
            anyhow::ensure!(
                path.symlink_metadata().is_err(),
                "{} already exists",
                path.display()
            );
            let found = items
                .iter()
                .position(|item| item.original_path() == path)
                .with_context(|| format!("{} is not in the Recycle Bin", path.display()))?;
            restore_all([items.remove(found)])?;
            done.push((path.clone(), path));
        }
        Ok(())
    })
}
