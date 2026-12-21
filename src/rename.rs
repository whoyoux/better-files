use anyhow::{Result, bail};
use std::{io, path::Path};

/// Reserve the destination in the rename itself, even if a concurrent writer
/// creates a file or dangling link there after the UI checked the name.
pub fn rename(source: &Path, destination: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    let error = {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let from = CString::new(source.as_os_str().as_bytes())?;
        let to = CString::new(destination.as_os_str().as_bytes())?;
        // SAFETY: Both NUL-terminated strings live through the synchronous call.
        unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) != 0 }
            .then(io::Error::last_os_error)
    };
    #[cfg(windows)]
    let error = {
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
        let from = wide(source)?;
        let to = wide(destination)?;
        // SAFETY: Both paths are NUL-terminated. Zero flags forbid replacement
        // and disable the cross-volume copy-and-delete fallback.
        unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) == 0 }.then(io::Error::last_os_error)
    };
    if let Some(error) = error {
        match error.kind() {
            io::ErrorKind::AlreadyExists => bail!("{} already exists", destination.display()),
            io::ErrorKind::CrossesDevices => {
                bail!("Cannot move between volumes. Copy the item first.")
            }
            _ => return Err(error.into()),
        }
    }
    Ok(())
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
