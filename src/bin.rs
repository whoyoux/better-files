//! Sending items to the system Trash and taking them back.
use crate::transfer::{Control, Report};
use std::path::PathBuf;

/// Pairs each original path with where the item is now.
pub fn send(paths: &[PathBuf]) -> Report {
    use anyhow::Context;
    use objc2_foundation::{NSFileManager, NSURL};
    Report::collect(|done| {
        for path in paths {
            let url = NSURL::from_file_path(path).context(tr!("Not a file path"))?;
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

/// Puts items back without replacing anything. Takes what `send` reported.
pub fn restore(pairs: Vec<(PathBuf, PathBuf)>, control: &Control) -> Report {
    let back = pairs
        .into_iter()
        .rev()
        .map(|(from, place)| (place, from))
        .collect();
    crate::transfer::move_pairs(back, control)
}
