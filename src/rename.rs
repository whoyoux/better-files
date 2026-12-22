use anyhow::{Result, anyhow};
use std::{io, path::Path};

/// Reserve the destination in the rename itself, even if a concurrent writer
/// creates a file or dangling link there after the UI checked the name.
pub fn rename(source: &Path, destination: &Path) -> Result<()> {
    try_rename(source, destination).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => anyhow!(tr!("{} already exists", destination.display())),
        io::ErrorKind::CrossesDevices => {
            anyhow!(tr!("Cannot move between volumes. Copy the item first."))
        }
        _ => error.into(),
    })
}

/// The same exclusive rename, keeping the system error for callers that handle it.
pub(crate) fn try_rename(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let from = CString::new(source.as_os_str().as_bytes())?;
        let to = CString::new(destination.as_os_str().as_bytes())?;
        // SAFETY: Both NUL-terminated strings live through the synchronous call.
        if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ENOTSUP) {
            return rename_over_placeholder(source, destination);
        }
        Err(error)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
        let from = wide(source).map_err(io::Error::other)?;
        let to = wide(destination).map_err(io::Error::other)?;
        // SAFETY: Both paths are NUL-terminated. Zero flags forbid replacement
        // and disable the cross-volume copy-and-delete fallback.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// exFAT, FAT and some network volumes have no exclusive rename. Claim the name
/// with an exclusive create, then replace only that empty placeholder.
#[cfg(target_os = "macos")]
fn rename_over_placeholder(source: &Path, destination: &Path) -> io::Result<()> {
    use std::fs;
    let directory = source.symlink_metadata()?.is_dir();
    if directory {
        fs::create_dir(destination)?;
    } else {
        fs::File::create_new(destination)?;
    }
    // A folder that gained contents meanwhile makes this fail.
    fs::rename(source, destination).inspect_err(|_| {
        if directory {
            let _ = fs::remove_dir(destination);
        } else if destination
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() == 0)
        {
            let _ = fs::remove_file(destination);
        }
    })
}

#[cfg(windows)]
pub(crate) fn wide(path: &Path) -> Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut units: Vec<_> = path.as_os_str().encode_wide().collect();
    anyhow::ensure!(!units.contains(&0), "Invalid path");
    units.push(0);
    Ok(units)
}

#[test]
fn collision_preserves_both_files() -> Result<()> {
    use std::fs;
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    fs::write(&a, "new")?;
    fs::write(&b, "old")?;
    assert!(rename(&a, &b).is_err());
    assert_eq!(fs::read(&a)?, b"new");
    assert_eq!(fs::read(&b)?, b"old");
    Ok(())
}
