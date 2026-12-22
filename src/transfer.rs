use crate::rename::rename;
use anyhow::{Context, Result, ensure};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

/// Shared between the worker and the status bar.
#[derive(Default)]
pub struct Control {
    pub cancel: AtomicBool,
}

/// What an operation finished, even if it then failed or was canceled.
#[derive(Default)]
pub struct Report {
    /// Source and resulting path of each completed item.
    pub done: Vec<(PathBuf, PathBuf)>,
    pub error: Option<anyhow::Error>,
}

impl Report {
    pub fn collect(work: impl FnOnce(&mut Vec<(PathBuf, PathBuf)>) -> Result<()>) -> Self {
        let mut done = Vec::new();
        let error = work(&mut done).err();
        Self { done, error }
    }
}

/// Move each item to an exact path, never replacing anything.
pub fn move_pairs(pairs: Vec<(PathBuf, PathBuf)>, control: &Control) -> Report {
    Report::collect(|done| {
        for (from, to) in pairs {
            check(&control.cancel)?;
            rename(&from, &to)?;
            done.push((from, to));
        }
        Ok(())
    })
}

pub fn transfer(
    sources: &[PathBuf],
    destination: &Path,
    moving: bool,
    control: &Control,
) -> Report {
    Report::collect(|done| run(sources, destination, moving, &control.cancel, done))
}

fn run(
    sources: &[PathBuf],
    destination: &Path,
    moving: bool,
    cancel: &AtomicBool,
    completed: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<()> {
    let folder = destination.canonicalize()?;
    ensure!(folder.is_dir(), "Choose a destination folder");
    let mut jobs = Vec::new();
    for source in sources {
        check(cancel)?;
        // Clipboard folder URLs may have a trailing slash, which would make
        // symlink_metadata follow a link to a directory.
        let source = source.components().as_path();
        let name = source
            .file_name()
            .context("Cannot transfer a volume root")?;
        let meta = source.symlink_metadata()?;
        if meta.is_dir() {
            ensure!(
                !folder.starts_with(source.canonicalize()?),
                "Cannot transfer a folder into itself or a subfolder"
            );
        }
        let same_folder = source
            .parent()
            .context("Missing parent folder")?
            .canonicalize()?
            == folder;
        if same_folder && moving {
            continue;
        }
        let target = if same_folder {
            duplicate_name(source, destination, meta.is_dir(), cancel)?
        } else {
            let path = destination.join(name);
            ensure!(!occupied(&path)?, "{} already exists", path.display());
            path
        };
        jobs.push((source, target));
    }

    for (source, target) in jobs {
        check(cancel)?;
        if moving {
            rename(source, &target)?;
        } else {
            // Publish only complete trees. Dropping the private staging folder
            // on error or cancellation leaves previously committed items alone.
            let mut builder = tempfile::Builder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                builder.permissions(fs::Permissions::from_mode(0o700));
            }
            let stage = builder.prefix(".better-files-").tempdir_in(&folder)?;
            let item = stage.path().join("item");
            copy_tree(source, &item, cancel)?;
            check(cancel)?;
            rename(&item, &target)?;
        }
        completed.push((source.to_owned(), target));
    }
    Ok(())
}

fn check(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Relaxed), "Transfer canceled");
    Ok(())
}

// A dangling link occupies its name too. The final exclusive rename still
// guards against a collision after this preflight check.
fn occupied(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn duplicate_name(
    source: &Path,
    destination: &Path,
    directory: bool,
    cancel: &AtomicBool,
) -> Result<PathBuf> {
    let stem = if directory {
        source.file_name()
    } else {
        source.file_stem()
    }
    .context("Missing file name")?;
    let mut n = 1u64;
    loop {
        check(cancel)?;
        let mut name = stem.to_owned();
        name.push(" copy");
        if n > 1 {
            name.push(format!(" {n}"));
        }
        if !directory && let Some(ext) = source.extension() {
            name.push(".");
            name.push(ext);
        }
        let path = destination.join(name);
        if !occupied(&path)? {
            return Ok(path);
        }
        n += 1;
    }
}

fn copy_tree(source: &Path, target: &Path, cancel: &AtomicBool) -> Result<()> {
    check(cancel)?;
    let meta = source.symlink_metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::{FileTypeExt, MetadataExt, symlink_dir, symlink_file};
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.is_symlink() {
            let link = if meta.file_type().is_symlink_dir() {
                symlink_dir
            } else {
                symlink_file
            };
            return Ok(link(fs::read_link(source)?, target)?);
        }
        ensure!(
            meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Unsupported reparse point at {}",
            source.display()
        );
    }
    if meta.is_dir() {
        fs::create_dir(target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_tree(&entry.path(), &target.join(entry.file_name()), cancel)?;
        }
    } else {
        ensure!(
            meta.is_file() || meta.is_symlink(),
            "Unsupported file at {}",
            source.display()
        );
    }
    // Apply folder permissions and timestamps after writing the children.
    copy_native(source, target, &meta)
}

#[cfg(target_os = "macos")]
fn copy_native(source: &Path, target: &Path, meta: &fs::Metadata) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(source.as_os_str().as_bytes())?;
    let to = CString::new(target.as_os_str().as_bytes())?;
    let flags = if meta.is_dir() {
        libc::COPYFILE_METADATA
    } else {
        libc::COPYFILE_METADATA | libc::COPYFILE_DATA | libc::COPYFILE_CLONE | libc::COPYFILE_EXCL
    } | libc::COPYFILE_NOFOLLOW;
    // SAFETY: Both strings outlive copyfile. A null state selects default behavior.
    if unsafe { libc::copyfile(from.as_ptr(), to.as_ptr(), std::ptr::null_mut(), flags) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(windows)]
fn copy_native(source: &Path, target: &Path, meta: &fs::Metadata) -> Result<()> {
    use crate::rename::wide;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        CopyFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
    };
    if meta.is_dir() {
        let dir = fs::File::options()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(target)?;
        dir.set_times(
            fs::FileTimes::new()
                .set_modified(meta.modified()?)
                .set_accessed(meta.accessed()?),
        )?;
        fs::set_permissions(target, meta.permissions())?;
    } else {
        let from = wide(source)?;
        let to = wide(target)?;
        // SAFETY: Both paths live through the call. Fail if the target exists.
        if unsafe { CopyFileW(from.as_ptr(), to.as_ptr(), 1) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
    }
    Ok(())
}

#[test]
fn duplicate_folder_rejects_descendants_and_keeps_links() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("notes.v1");
    let child = source.join("child");
    fs::create_dir_all(&child)?;
    fs::write(child.join("text"), "contents")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink("missing", source.join("link"))?;
    let control = Control::default();
    let sources = std::slice::from_ref(&source);
    assert!(transfer(sources, &child, false, &control).error.is_some());
    let copy = dir.path().join("notes.v1 copy");
    let report = transfer(sources, dir.path(), false, &control);
    assert!(report.error.is_none());
    assert_eq!(report.done, [(source.clone(), copy.clone())]);
    assert_eq!(fs::read(copy.join("child/text"))?, b"contents");
    #[cfg(unix)]
    assert_eq!(fs::read_link(copy.join("link"))?, Path::new("missing"));
    Ok(())
}

#[test]
fn undoing_a_move_never_replaces_a_newer_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("folder");
    fs::create_dir(&folder)?;
    let sources = ["a", "b"].map(|name| dir.path().join(name));
    for path in &sources {
        fs::write(path, "original")?;
    }
    let control = Control::default();
    let moved = transfer(&sources, &folder, true, &control);
    assert!(moved.error.is_none());
    fs::write(&sources[1], "newer")?;
    let back = moved
        .done
        .into_iter()
        .map(|(from, to)| (to, from))
        .collect();
    let undone = move_pairs(back, &control);
    assert!(undone.error.is_some());
    assert_eq!(undone.done.len(), 1);
    assert_eq!(fs::read(&sources[0])?, b"original");
    assert_eq!(fs::read(&sources[1])?, b"newer");
    assert_eq!(fs::read(folder.join("b"))?, b"original");
    Ok(())
}
