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

#[cfg(target_os = "macos")]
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

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{
        ffi::OsString,
        io,
        os::windows::ffi::{OsStrExt, OsStringExt},
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::GlobalFree,
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
                IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_HDROP,
        },
        UI::{
            Input::KeyboardAndMouse::GetActiveWindow,
            Shell::{DROPFILES, DragQueryFileW},
        },
    };

    const FILES: u32 = CF_HDROP as u32;

    pub fn sequence() -> u64 {
        unsafe { GetClipboardSequenceNumber() }.into()
    }

    struct Clipboard;

    impl Clipboard {
        fn open() -> Result<Self> {
            // EmptyClipboard requires a real owner to subsequently set data.
            let owner = unsafe { GetActiveWindow() };
            ensure!(!owner.is_null(), "No active window");
            ensure!(
                unsafe { OpenClipboard(owner) } != 0,
                io::Error::last_os_error()
            );
            Ok(Self)
        }
    }

    impl Drop for Clipboard {
        fn drop(&mut self) {
            unsafe { CloseClipboard() };
        }
    }

    pub(super) fn write(paths: &[(PathBuf, bool)]) -> Result<()> {
        // DROPFILES followed by NUL-terminated UTF-16 paths and a final NUL.
        let mut names = Vec::new();
        for (path, _) in paths {
            names.extend(path.as_os_str().encode_wide());
            names.push(0);
        }
        names.push(0);
        let offset = size_of::<DROPFILES>();
        let _clipboard = Clipboard::open()?;
        // SAFETY: The allocation holds both the header and the full UTF-16 list.
        // SetClipboardData takes ownership only on success.
        unsafe {
            let mem = GlobalAlloc(
                GMEM_MOVEABLE,
                offset + std::mem::size_of_val(names.as_slice()),
            );
            ensure!(!mem.is_null(), io::Error::last_os_error());
            let data = GlobalLock(mem);
            if !data.is_null() {
                data.cast::<DROPFILES>().write(DROPFILES {
                    pFiles: offset as u32,
                    fWide: 1,
                    ..Default::default()
                });
                ptr::copy_nonoverlapping(names.as_ptr(), data.byte_add(offset).cast(), names.len());
                GlobalUnlock(mem);
                if EmptyClipboard() != 0 && !SetClipboardData(FILES, mem).is_null() {
                    return Ok(());
                }
            }
            let error = io::Error::last_os_error();
            GlobalFree(mem);
            Err(error.into())
        }
    }

    pub fn read() -> Result<Vec<PathBuf>> {
        let _clipboard = Clipboard::open()?;
        let mut paths = Vec::new();
        // SAFETY: The clipboard owns the HDROP until the guard closes it.
        // Query each path's length first and reserve its trailing NUL.
        unsafe {
            if IsClipboardFormatAvailable(FILES) == 0 {
                return Ok(paths);
            }
            let drop = GetClipboardData(FILES);
            ensure!(!drop.is_null(), io::Error::last_os_error());
            for index in 0..DragQueryFileW(drop, u32::MAX, ptr::null_mut(), 0) {
                let len = DragQueryFileW(drop, index, ptr::null_mut(), 0);
                ensure!(len > 0 && len < u32::MAX, "Invalid clipboard path");
                let mut name = vec![0; len as usize + 1];
                ensure!(
                    DragQueryFileW(drop, index, name.as_mut_ptr(), len + 1) == len,
                    tr!("Could not read the file path")
                );
                paths.push(PathBuf::from(OsString::from_wide(&name[..len as usize])));
            }
        }
        Ok(paths)
    }
}
