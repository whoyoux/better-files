//! Making and unpacking ZIP files.
use crate::{rename::try_rename, transfer::Control};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs::{self, File, Metadata},
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::Ordering::Relaxed,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn check(control: &Control) -> Result<()> {
    ensure!(!control.cancel.load(Relaxed), tr!("Canceled"));
    Ok(())
}

/// Work goes on in a hidden folder beside the result, so a failure leaves nothing behind.
pub fn stage(folder: &Path) -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new()
        .prefix(".better-files-")
        .tempdir_in(folder)?)
}

/// Moves the finished item into the folder under the first free name.
pub fn place(
    item: &Path,
    folder: &Path,
    stem: &OsStr,
    extension: Option<&OsStr>,
) -> Result<PathBuf> {
    for n in 1.. {
        let mut name = stem.to_owned();
        if n > 1 {
            name.push(format!(" {n}"));
        }
        if let Some(extension) = extension {
            name.push(".");
            name.push(extension);
        }
        let target = folder.join(name);
        match try_rename(item, &target) {
            Ok(()) => return Ok(target),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    unreachable!()
}

fn pump(mut from: impl Read, mut to: impl Write, limit: u64, control: &Control) -> Result<()> {
    let mut buffer = vec![0; 128 * 1024];
    let mut seen = 0;
    loop {
        check(control)?;
        let n = from.read(&mut buffer)?;
        if n == 0 {
            return Ok(());
        }
        seen += n as u64;
        ensure!(seen <= limit, tr!("The file is larger than it should be"));
        to.write_all(&buffer[..n])?;
        control.copied.fetch_add(n as u64, Relaxed);
    }
}

type Found = Vec<(PathBuf, String, Metadata)>;

fn collect(path: PathBuf, name: String, control: &Control, found: &mut Found) -> Result<()> {
    check(control)?;
    let meta = path.symlink_metadata()?;
    if meta.is_dir() {
        found.push((path.clone(), name.clone(), meta));
        for entry in fs::read_dir(&path)? {
            let entry = entry?;
            let file = entry.file_name();
            // Finder's window settings mean nothing to whoever gets the archive.
            if file == ".DS_Store" {
                continue;
            }
            let file = file
                .to_str()
                .with_context(|| tr!("ZIP cannot store the name of {}", entry.path().display()))?;
            collect(entry.path(), format!("{name}/{file}"), control, found)?;
        }
    } else {
        ensure!(
            meta.is_file() || meta.is_symlink(),
            tr!("ZIP cannot store {}", path.display())
        );
        control.total.fetch_add(meta.len(), Relaxed);
        found.push((path, name, meta));
    }
    Ok(())
}

/// Packs the items into a new archive beside the first one.
pub fn compress(paths: &[PathBuf], control: &Control) -> Result<PathBuf> {
    let first = paths.first().context(tr!("Nothing selected"))?;
    let folder = first
        .parent()
        .context(tr!("Cannot compress a whole drive"))?;
    let mut found = Found::new();
    let mut names = HashSet::new();
    for path in paths {
        let name = path
            .file_name()
            .and_then(OsStr::to_str)
            .with_context(|| tr!("ZIP cannot store the name of {}", path.display()))?;
        ensure!(
            names.insert(name),
            tr!("Several items are named “{}”", name)
        );
        collect(path.clone(), name.to_owned(), control, &mut found)?;
    }
    let stage = stage(folder)?;
    let draft = stage.path().join("archive.zip");
    let mut zip = ZipWriter::new(BufWriter::new(File::create_new(&draft)?));
    for (path, name, meta) in found {
        check(control)?;
        let mut options = SimpleFileOptions::default().large_file(meta.len() > u32::MAX.into());
        if let Ok(time) = meta.modified()
            && let Ok(time) = chrono::DateTime::<chrono::Local>::from(time)
                .naive_local()
                .try_into()
        {
            options = options.last_modified_time(time);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            options = options.unix_permissions(meta.permissions().mode() & 0o777);
        }
        if meta.is_dir() {
            zip.add_directory(name, options)?;
        } else if meta.is_symlink() {
            let target = fs::read_link(&path)?;
            zip.add_symlink(name, target.to_string_lossy(), options)?;
        } else {
            zip.start_file(name, options)?;
            let file = File::open(&path).with_context(|| path.display().to_string())?;
            pump(file, &mut zip, u64::MAX, control).with_context(|| path.display().to_string())?;
        }
    }
    zip.finish()?
        .into_inner()
        .map_err(|error| error.into_error())?
        .sync_all()?;
    let stem = match paths {
        [one] if one.is_dir() => one.file_name(),
        [one] => one.file_stem(),
        _ => None,
    };
    let stem = stem.unwrap_or(OsStr::new(tr!("Archive")));
    place(&draft, folder, stem, Some(OsStr::new("zip")))
}

/// Unpacks beside the archive. Several items get a folder named after it.
pub fn extract(path: &Path, control: &Control) -> Result<PathBuf> {
    let folder = path.parent().context(tr!("Missing folder"))?;
    let mut zip = ZipArchive::new(BufReader::new(File::open(path)?))
        .context(tr!("This is not a readable ZIP file"))?;
    let mut entries = Vec::new();
    for index in 0..zip.len() {
        let file = zip.by_index_raw(index)?;
        ensure!(
            !file.encrypted(),
            tr!("ZIP files with a password are not supported")
        );
        // Never write outside the new folder.
        let name = file
            .enclosed_name()
            .filter(|name| !name.as_os_str().is_empty() && valid(name))
            .with_context(|| tr!("Unsafe name in the archive: {}", file.name()))?;
        // Extra data macOS adds, useless as separate files.
        if name.starts_with("__MACOSX") {
            continue;
        }
        control.total.fetch_add(file.size(), Relaxed);
        entries.push((index, name));
    }
    ensure!(!entries.is_empty(), tr!("This archive is empty"));
    let origin = Origin::of(path);
    let stage = stage(folder)?;
    let root = stage.path().join("content");
    fs::create_dir(&root)?;
    let mut links = Vec::new();
    let mut folders = Vec::new();
    for (index, name) in entries {
        check(control)?;
        let target = root.join(&name);
        let mut file = zip.by_index(index)?;
        if file.is_dir() {
            fs::create_dir_all(&target)?;
            folders.push((target, file.unix_mode()));
            continue;
        }
        // Folders for links come first too, so nothing is ever written through a link.
        fs::create_dir_all(target.parent().context(tr!("Missing folder"))?)?;
        if file.is_symlink() {
            let mut link = String::new();
            file.by_ref().take(4096).read_to_string(&mut link)?;
            links.push((target, link));
            continue;
        }
        let output =
            File::create_new(&target).with_context(|| tr!("Could not unpack {}", file.name()))?;
        let (size, time, mode) = (file.size(), file.last_modified(), file.unix_mode());
        pump(&mut file, &output, size, control)
            .with_context(|| tr!("Could not unpack {}", name.display()))?;
        let time = time
            .and_then(|time| chrono::NaiveDateTime::try_from(time).ok())
            .and_then(|time| time.and_local_timezone(chrono::Local).earliest());
        if let Some(time) = time {
            let _ = output.set_modified(time.into());
        }
        drop(output);
        origin.mark(&target)?;
        permit(&target, mode, 0o600)?;
    }
    for (target, link) in links {
        make_link(&link, &target).with_context(|| tr!("Could not unpack {}", target.display()))?;
    }
    for (target, mode) in folders.into_iter().rev() {
        origin.mark(&target)?;
        permit(&target, mode, 0o700)?;
    }
    let top: Vec<_> = fs::read_dir(&root)?.collect::<io::Result<_>>()?;
    let [only] = top.as_slice() else {
        let stem = path.file_stem().context(tr!("Missing file name"))?;
        return place(&root, folder, stem, None);
    };
    let name = PathBuf::from(only.file_name());
    let (stem, extension): (OsString, _) = if only.file_type()?.is_dir() {
        (only.file_name(), None)
    } else {
        let stem = name.file_stem().context(tr!("Missing file name"))?;
        (stem.to_owned(), name.extension())
    };
    place(&only.path(), folder, &stem, extension)
}

/// Windows gives some characters a meaning, such as a colon for hidden streams.
fn valid(name: &Path) -> bool {
    !cfg!(windows)
        || name.components().all(|part| {
            let part = part.as_os_str().to_string_lossy();
            !part.contains([':', '*', '?', '"', '<', '>', '|']) && !part.ends_with([' ', '.'])
        })
}

#[cfg(unix)]
fn permit(path: &Path, mode: Option<u32>, least: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(mode) = mode {
        fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o777 | least))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn permit(_: &Path, _: Option<u32>, _: u32) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn make_link(link: &str, target: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(link, target)
}

/// Links need special rights on Windows, so keep the text, as other tools do.
#[cfg(not(unix))]
fn make_link(link: &str, target: &Path) -> io::Result<()> {
    File::create_new(target)?.write_all(link.as_bytes())
}

/// The system's note that a file was downloaded. Everything unpacked inherits it,
/// so programs inside still get checked before their first start.
struct Origin(Option<Vec<u8>>);

#[cfg(target_os = "macos")]
impl Origin {
    const NAME: &std::ffi::CStr = c"com.apple.quarantine";

    fn path(path: &Path) -> Result<std::ffi::CString> {
        use std::os::unix::ffi::OsStrExt;
        Ok(std::ffi::CString::new(path.as_os_str().as_bytes())?)
    }

    fn of(path: &Path) -> Self {
        let read = || {
            let path = Self::path(path).ok()?;
            let mut value = vec![0u8; 1024];
            // SAFETY: both strings end with NUL and the buffer has the given length.
            let length = unsafe {
                libc::getxattr(
                    path.as_ptr(),
                    Self::NAME.as_ptr(),
                    value.as_mut_ptr().cast(),
                    value.len(),
                    0,
                    0,
                )
            };
            value.truncate(usize::try_from(length).ok()?);
            Some(value)
        };
        Self(read())
    }

    fn mark(&self, path: &Path) -> Result<()> {
        let Some(value) = &self.0 else { return Ok(()) };
        let path = Self::path(path)?;
        // SAFETY: both strings end with NUL and the value has the given length.
        let result = unsafe {
            libc::setxattr(
                path.as_ptr(),
                Self::NAME.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        if result != 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Origin {
    fn stream(path: &Path) -> PathBuf {
        let mut name = path.as_os_str().to_owned();
        name.push(":Zone.Identifier");
        name.into()
    }

    fn of(path: &Path) -> Self {
        Self(fs::read(Self::stream(path)).ok())
    }

    fn mark(&self, path: &Path) -> Result<()> {
        match &self.0 {
            Some(value) if path.is_file() => fs::write(Self::stream(path), value)
                .context(tr!("Could not mark a downloaded file")),
            _ => Ok(()),
        }
    }
}

#[test]
fn an_archive_unpacks_to_the_same_tree_and_cannot_write_outside() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    fs::create_dir_all(project.join("empty"))?;
    fs::write(project.join("Zażółć.txt"), "hello")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink("Zażółć.txt", project.join("link"))?;
    let control = Control::default();
    let archive = compress(std::slice::from_ref(&project), &control)?;
    assert_eq!(archive, dir.path().join("project.zip"));
    let copy = extract(&archive, &control)?;
    assert_eq!(copy, dir.path().join("project 2"));
    assert_eq!(fs::read_to_string(copy.join("Zażółć.txt"))?, "hello");
    assert!(copy.join("empty").is_dir());
    #[cfg(unix)]
    assert!(copy.join("link").is_symlink());

    for bad in [&["../out.txt"][..], &["way", "way/out.txt"]] {
        let path = dir.path().join("bad.zip");
        let mut zip = ZipWriter::new(File::create(&path)?);
        for name in bad {
            if *name == "way" {
                zip.add_symlink(*name, "..", SimpleFileOptions::default())?;
            } else {
                zip.start_file(*name, SimpleFileOptions::default())?;
            }
        }
        zip.finish()?;
        let before = fs::read_dir(dir.path())?.count();
        assert!(extract(&path, &control).is_err());
        assert_eq!(fs::read_dir(dir.path())?.count(), before);
    }
    Ok(())
}
