use crate::transfer::Report;
use anyhow::{Result, anyhow};
use std::{
    io,
    path::{Path, PathBuf},
};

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

/// Renames many items, also when some take names that others give up. Never
/// replaces anything else.
pub fn rename_all(pairs: Vec<(PathBuf, PathBuf)>) -> Report {
    // Where each item is now, where it was and where it goes.
    let mut waiting: Vec<_> = pairs
        .into_iter()
        .map(|(from, to)| (from.clone(), from, to))
        .collect();
    // Disks usually ignore the case of letters in names.
    let same = |a: &Path, b: &Path| {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    };
    let mut report = Report::collect(|done| {
        while !waiting.is_empty() {
            let free = |i: &usize| {
                let to = &waiting[*i].2;
                !waiting.iter().any(|(now, ..)| same(now, to))
            };
            if let Some(i) = (0..waiting.len()).find(free) {
                let (now, from, to) = &waiting[i];
                rename(now, to)?;
                done.push((from.clone(), to.clone()));
                waiting.remove(i);
            } else {
                // The rest wait for each other, so one steps aside.
                let (now, _, to) = &mut waiting[0];
                let folder = to.parent().unwrap_or(to);
                let aside = tempfile::Builder::new()
                    .prefix(std::str::from_utf8(crate::files::STAGE)?)
                    .make_in(folder, |path| try_rename(now, path))?;
                *now = aside.into_temp_path().keep()?;
            }
        }
        Ok(())
    });
    for (now, from, _) in waiting.iter().filter(|(now, from, _)| now != from) {
        if let Err(error) = rename(now, from) {
            report.error = Some(error.context(tr!(
                "Could not put {} back. It is now at {}",
                from.display(),
                now.display()
            )));
        }
    }
    report
}

/// exFAT, FAT and some network volumes have no exclusive rename. Claim the name
/// with an exclusive create, then replace only that empty placeholder.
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

#[test]
fn many_items_exchange_names_and_nothing_else_is_replaced() -> Result<()> {
    use std::fs;
    let dir = tempfile::tempdir()?;
    let path = |name: &str| dir.path().join(name);
    let names = ["1", "2", "3", "Case", "4"];
    for name in names {
        fs::write(path(name), name)?;
    }
    let pairs: Vec<_> = [
        ("1", "2"),
        ("2", "1"),
        ("3", "5"),
        ("Case", "case"),
        ("4", "3"),
    ]
    .map(|(from, to)| (path(from), path(to)))
    .into();
    let report = rename_all(pairs.clone());
    assert!(report.error.is_none());
    assert_eq!(report.done.len(), 5);
    for (from, to) in &pairs {
        assert_eq!(fs::read(to)?, from.file_name().unwrap().as_encoded_bytes());
    }
    let back = pairs.iter().map(|(from, to)| (to.clone(), from.clone()));
    assert!(rename_all(back.collect()).error.is_none());
    fs::write(path("other"), "other")?;
    let swap = [("1", "2"), ("2", "other")];
    let swap = swap.map(|(from, to)| (path(from), path(to)));
    assert!(rename_all(swap.into()).error.is_some());
    for name in names.into_iter().chain(["other"]) {
        assert_eq!(fs::read(path(name))?, name.as_bytes());
    }
    assert_eq!(fs::read_dir(dir.path())?.count(), 6);
    Ok(())
}
