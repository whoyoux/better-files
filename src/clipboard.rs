//! GPUI 0.3.16 ignores ExternalPaths when writing the clipboard.
use std::path::PathBuf;

use anyhow::{Result, ensure};

pub use platform::{read, sequence};

pub fn write(paths: &[(PathBuf, bool)]) -> Result<()> {
    ensure!(!paths.is_empty(), tr!("No files selected"));
    ensure!(
        paths
            .iter()
            .all(|(p, _)| p.is_absolute() && !p.as_os_str().as_encoded_bytes().contains(&0)),
        "Expected absolute file paths"
    );
    platform::write(paths)
}

mod platform {
    use super::*;
    use anyhow::Context;
    use objc2::{ClassType, runtime::ProtocolObject};
    use objc2_app_kit::{NSPasteboard, NSPasteboardWriting};
    use objc2_foundation::{NSArray, NSURL};

    pub fn sequence() -> u64 {
        NSPasteboard::generalPasteboard().changeCount() as u64
    }

    pub(super) fn write(paths: &[(PathBuf, bool)]) -> Result<()> {
        let mut urls = Vec::with_capacity(paths.len());
        for (path, directory) in paths {
            let url = NSURL::from_path(path, *directory, None).context("Invalid file URL")?;
            urls.push(ProtocolObject::<dyn NSPasteboardWriting>::from_retained(
                url,
            ));
        }
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        ensure!(
            board.writeObjects(&NSArray::from_retained_slice(&urls)),
            tr!("Could not copy files to the clipboard")
        );
        Ok(())
    }

    pub fn read() -> Result<Vec<PathBuf>> {
        let board = NSPasteboard::generalPasteboard();
        let classes = NSArray::from_slice(&[NSURL::class()]);
        // SAFETY: NSURL conforms to NSPasteboardReading and we supply no options.
        let items = unsafe { board.readObjectsForClasses_options(&classes, None) };
        let mut paths = Vec::new();
        if let Some(items) = items {
            for item in items {
                if let Some(url) = item.downcast_ref::<NSURL>()
                    && url.isFileURL()
                {
                    paths.push(
                        url.to_file_path()
                            .context("Invalid file URL on clipboard")?,
                    );
                }
            }
        }
        Ok(paths)
    }
}
