use crate::rename::try_rename;
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    time::SystemTime,
};

fn bin() -> &'static str {
    if cfg!(windows) {
        tr!("Recycle Bin")
    } else {
        tr!("Trash")
    }
}

/// Shared between the worker and the status bar.
#[derive(Default)]
pub struct Control {
    pub cancel: AtomicBool,
    /// Bytes to copy. Stays 0 when renaming is enough.
    pub total: AtomicU64,
    pub copied: AtomicU64,
    /// Files, folders and links to copy.
    pub items: AtomicU64,
    pub items_done: AtomicU64,
}

impl Control {
    /// None while there is nothing to measure.
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.load(Relaxed);
        (total > 0).then(|| (self.copied.load(Relaxed) as f64 / total as f64).min(1.) as f32)
    }
}

/// What to do when the destination already has an item with the same name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Conflict {
    Stop,
    KeepBoth,
    Skip,
    /// The existing item goes to the system Trash.
    Replace,
}

/// What an operation finished, even if it then failed or was canceled.
#[derive(Default)]
pub struct Report {
    /// Source and resulting path of each completed item.
    pub done: Vec<(PathBuf, PathBuf)>,
    pub skipped: usize,
    pub error: Option<anyhow::Error>,
}

impl Report {
    pub fn collect(work: impl FnOnce(&mut Vec<(PathBuf, PathBuf)>) -> Result<()>) -> Self {
        let mut report = Self::default();
        report.error = work(&mut report.done).err();
        report
    }
}

/// Move each item to an exact path, never replacing anything.
pub fn move_pairs(pairs: Vec<(PathBuf, PathBuf)>, control: &Control) -> Report {
    let jobs = pairs
        .into_iter()
        .map(|(source, target)| Job {
            source,
            target,
            duplicate: false,
        })
        .collect();
    let mut report = Report::default();
    report.error = run(jobs, true, Conflict::Stop, control, &mut report).err();
    report
}

#[derive(Default)]
pub struct Conflicts {
    /// Items the destination already has.
    pub existing: Vec<PathBuf>,
    /// A name that several sources share.
    pub shared: Option<PathBuf>,
}

/// What a transfer would collide with. Items already in the destination are
/// not conflicts: copying duplicates them, moving ignores them.
pub fn conflicts(sources: &[PathBuf], destination: &Path) -> Result<Conflicts> {
    let mut found = Conflicts::default();
    let mut targets = HashSet::new();
    for job in plan(sources, destination, false, &AtomicBool::new(false))? {
        if job.duplicate {
            continue;
        }
        if !targets.insert(job.target.clone()) {
            found.shared = Some(job.target);
        } else if job.taken()? {
            found.existing.push(job.target);
        }
    }
    Ok(found)
}

pub fn transfer(
    sources: &[PathBuf],
    destination: &Path,
    moving: bool,
    conflict: Conflict,
    control: &Control,
) -> Report {
    let mut report = Report::default();
    report.error = plan(sources, destination, moving, &control.cancel)
        .and_then(|jobs| {
            preflight(&jobs, conflict)?;
            run(jobs, moving, conflict, control, &mut report)
        })
        .err();
    report
}

struct Job {
    source: PathBuf,
    /// The wanted path. The final one can differ for duplicates and KeepBoth.
    target: PathBuf,
    /// Copied within its own folder.
    duplicate: bool,
}

impl Job {
    fn taken(&self) -> io::Result<bool> {
        Ok(!self.duplicate && occupied(&self.target)?)
    }

    fn folder(&self) -> Result<&Path> {
        self.target.parent().context(tr!("Missing parent folder"))
    }
}

fn plan(
    sources: &[PathBuf],
    destination: &Path,
    moving: bool,
    cancel: &AtomicBool,
) -> Result<Vec<Job>> {
    let folder = destination.canonicalize()?;
    ensure!(folder.is_dir(), tr!("Choose a destination folder"));
    let mut seen = HashSet::new();
    let mut jobs = Vec::new();
    for source in sources {
        check(cancel)?;
        // Clipboard folder URLs may have a trailing slash, which would make
        // symlink_metadata follow a link to a directory.
        let source = source.components().as_path();
        if !seen.insert(source) {
            continue;
        }
        let name = source
            .file_name()
            .context(tr!("Cannot transfer a volume root"))?;
        if source.symlink_metadata()?.is_dir() {
            ensure!(
                !folder.starts_with(source.canonicalize()?),
                tr!("Cannot transfer a folder into itself or a subfolder")
            );
        }
        let duplicate = source
            .parent()
            .context(tr!("Missing parent folder"))?
            .canonicalize()?
            == folder;
        if duplicate && moving {
            continue;
        }
        jobs.push(Job {
            source: source.to_owned(),
            target: destination.join(name),
            duplicate,
        });
    }
    Ok(jobs)
}

/// Refuse what is known to fail before touching anything.
fn preflight(jobs: &[Job], conflict: Conflict) -> Result<()> {
    if !matches!(conflict, Conflict::Stop | Conflict::Replace) {
        return Ok(());
    }
    let protected = protected(jobs, conflict);
    let mut targets = HashSet::new();
    for job in jobs.iter().filter(|job| !job.duplicate) {
        ensure!(
            targets.insert(&job.target),
            tr!(
                "More than one item is named “{}”",
                job.target.file_name().unwrap_or_default().display()
            )
        );
        if job.taken()? {
            refuse(&job.target, conflict, &protected)?;
        }
    }
    Ok(())
}

/// Volume and file number, which also match through aliases and letter case.
type Identity = (u64, u64);

/// Everything Replace must not put in the Trash: the sources and their parents.
/// An unreadable parent can be left out, since `refuse` cannot read it either.
fn protected(jobs: &[Job], conflict: Conflict) -> HashSet<Identity> {
    let mut found = HashSet::new();
    if conflict == Conflict::Replace {
        let mut folders = HashSet::new();
        for job in jobs {
            found.extend(identity(&job.source));
            if let Some(parent) = job.source.parent()
                && folders.insert(parent)
                && let Ok(parent) = parent.canonicalize()
            {
                found.extend(parent.ancestors().flat_map(identity));
            }
        }
    }
    found
}

fn refuse(target: &Path, conflict: Conflict, protected: &HashSet<Identity>) -> Result<()> {
    match conflict {
        Conflict::Stop => bail!(tr!("{} already exists", target.display())),
        Conflict::Replace => ensure!(
            !protected.contains(&identity(target)?),
            tr!(
                "Cannot replace {} because it is, or contains, an item being transferred",
                target.display()
            )
        ),
        Conflict::KeepBoth | Conflict::Skip => {}
    }
    Ok(())
}

#[cfg(unix)]
fn identity(path: &Path) -> io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let meta = path.symlink_metadata()?;
    Ok((meta.dev(), meta.ino()))
}

#[cfg(windows)]
fn identity(path: &Path) -> io::Result<Identity> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        GetFileInformationByHandle,
    };
    let file = fs::File::options()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The handle is open and the structure is writable during the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        info.dwVolumeSerialNumber.into(),
        u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
    ))
}

fn run(
    jobs: Vec<Job>,
    moving: bool,
    conflict: Conflict,
    control: &Control,
    report: &mut Report,
) -> Result<()> {
    let mut protected = protected(&jobs, conflict);
    let mut sizes = VecDeque::new();
    let mut finished = (0, 0);
    if !moving {
        sizes = measure(&jobs, control)?;
    }
    for (i, job) in jobs.iter().enumerate() {
        check(&control.cancel)?;
        let taken = job.taken()?;
        if taken {
            refuse(&job.target, conflict, &protected)?;
        }
        let placed = if taken && conflict == Conflict::Skip {
            None
        } else {
            let replacing = taken && conflict == Conflict::Replace;
            let renamed = if !moving || (replacing && !can_rename(job)?) {
                None
            } else {
                match publish(&job.source, job, conflict, &protected, control) {
                    Err(error) if !replacing && crosses_volumes(&error) => None,
                    result => Some(result?),
                }
            };
            match renamed {
                Some(placed) => placed,
                None => {
                    if sizes.is_empty() {
                        sizes = measure(&jobs[i..], control)?;
                    }
                    copy_item(job, moving, conflict, &protected, control)?
                }
            }
        };
        match placed {
            Some(target) => {
                report.done.push((job.source.clone(), target.clone()));
                if conflict == Conflict::Replace {
                    protected.insert(identity(&target)?);
                }
            }
            None => report.skipped += 1,
        }
        // Clones, skipped items and plain renames report no bytes themselves.
        if let Some((bytes, items)) = sizes.pop_front() {
            finished = (finished.0 + bytes, finished.1 + items);
            control.copied.store(finished.0, Relaxed);
            control.items_done.store(finished.1, Relaxed);
        }
    }
    Ok(())
}

fn crosses_volumes(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<io::Error>()
        .is_some_and(|error| error.kind() == io::ErrorKind::CrossesDevices)
}

/// Bytes and items of each job. Only informs the progress bar, so an unreadable
/// folder is left for the copy to report.
fn measure(jobs: &[Job], control: &Control) -> Result<VecDeque<(u64, u64)>> {
    let mut sizes = VecDeque::new();
    for job in jobs {
        let mut size = (0, 0);
        let _ = walk(&job.source, &control.cancel, &mut |_, meta| {
            size.0 += if meta.is_file() { meta.len() } else { 0 };
            size.1 += 1;
            Ok(())
        });
        check(&control.cancel)?;
        control.total.fetch_add(size.0, Relaxed);
        control.items.fetch_add(size.1, Relaxed);
        sizes.push_back(size);
    }
    Ok(sizes)
}

fn walk(
    path: &Path,
    cancel: &AtomicBool,
    visit: &mut impl FnMut(&Path, &fs::Metadata) -> Result<()>,
) -> Result<()> {
    check(cancel)?;
    let meta = path.symlink_metadata()?;
    visit(path, &meta)?;
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            walk(&entry?.path(), cancel, visit)?;
        }
    }
    Ok(())
}

/// Private folder on the destination volume. It never holds an original for
/// longer than `can_rename` needs to move one in and back out.
struct Stage(tempfile::TempDir);

impl Stage {
    fn new(folder: &Path) -> Result<Self> {
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        Ok(Self(builder.prefix(".better-files-").tempdir_in(folder)?))
    }
}

#[cfg(target_os = "macos")]
impl Drop for Stage {
    fn drop(&mut self) {
        use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
        // Copied read-only folders and locked files would block the cleanup.
        fn unlock(path: &Path) -> io::Result<()> {
            let meta = path.symlink_metadata()?;
            let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
            // SAFETY: The string outlives the call, which does not follow links.
            unsafe { libc::lchflags(name.as_ptr(), 0) };
            if meta.is_dir() {
                fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
                for entry in fs::read_dir(path)? {
                    unlock(&entry?.path())?;
                }
            }
            Ok(())
        }
        if fs::remove_dir_all(self.0.path()).is_err() {
            let _ = unlock(self.0.path());
        }
    }
}

/// Whether a plain rename can move the source to the destination. Trying it
/// under a private name finds locked items and other volumes before Replace
/// sends anything to the Trash.
fn can_rename(job: &Job) -> Result<bool> {
    let stage = tempfile::Builder::new()
        .prefix(".better-files-")
        .disable_cleanup(true)
        .tempdir_in(job.folder()?)?;
    let item = stage.path().join("item");
    let result = match try_rename(&job.source, &item) {
        Ok(()) => {
            try_rename(&item, &job.source).with_context(|| {
                tr!(
                    "Could not put {} back. It is now at {}",
                    job.source.display(),
                    item.display()
                )
            })?;
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => Ok(false),
        Err(error) => Err(error.into()),
    };
    // Not recursive, so this can never delete the item.
    let _ = fs::remove_dir(stage.path());
    result
}

/// Give a finished item its final name. None means it was skipped.
fn publish(
    item: &Path,
    job: &Job,
    conflict: Conflict,
    protected: &HashSet<Identity>,
    control: &Control,
) -> Result<Option<PathBuf>> {
    let mut attempts = 0;
    loop {
        let taken = job.taken()?;
        let any_name = job.duplicate || conflict == Conflict::KeepBoth;
        let target = if job.duplicate || (taken && any_name) {
            free_name(job, &control.cancel)?
        } else {
            job.target.clone()
        };
        let replacing = taken && conflict == Conflict::Replace;
        if replacing {
            refuse(&target, conflict, protected)?;
            crate::bin::send(std::slice::from_ref(&target))
                .error
                .map_or(Ok(()), Err)
                .with_context(|| tr!("Could not move {} to the {}", target.display(), bin()))?;
        }
        let Err(error) = try_rename(item, &target) else {
            return Ok(Some(target));
        };
        let exists = error.kind() == io::ErrorKind::AlreadyExists;
        attempts += 1;
        if exists && any_name && attempts < 100 {
            continue;
        }
        if exists && conflict == Conflict::Skip {
            return Ok(None);
        }
        let error = if exists {
            anyhow::anyhow!(tr!("{} already exists", target.display()))
        } else {
            error.into()
        };
        return Err(if replacing {
            error.context(tr!(
                "The old {} is in the {}, but the new one could not take its place",
                target.display(),
                bin()
            ))
        } else {
            error
        });
    }
}

/// Copy into a private folder on the destination volume and publish only the
/// complete tree. A move then removes the source.
fn copy_item(
    job: &Job,
    moving: bool,
    conflict: Conflict,
    protected: &HashSet<Identity>,
    control: &Control,
) -> Result<Option<PathBuf>> {
    let before = moving
        .then(|| snapshot(&job.source, &control.cancel))
        .transpose()?;
    let stage = Stage::new(job.folder()?)?;
    let draft = stage.0.path().join("draft");
    fs::create_dir(&draft)?;
    let copy = draft.join("item");
    copy_tree(&job.source, &copy, control)?;
    if let Some(before) = &before {
        verify(before, &copy, &control.cancel)?;
        ensure!(
            snapshot(&job.source, &control.cancel)? == *before,
            tr!("{} changed while it was being copied", job.source.display())
        );
    }
    // Items that cannot change folders, such as locked ones, must fail here and
    // not after Replace has emptied the place.
    let item = stage.0.path().join("item");
    try_rename(&copy, &item)
        .with_context(|| tr!("Could not place the copy of {}", job.source.display()))?;
    check(&control.cancel)?;
    let Some(target) = publish(&item, job, conflict, protected, control)? else {
        return Ok(None);
    };
    if let Some(before) = before {
        flush(&target)
            .map_err(anyhow::Error::from)
            .and_then(|()| remove(&job.source, &before))
            .with_context(|| {
                tr!(
                    "The complete copy is at {}, but the original at {} could not be fully removed",
                    target.display(),
                    job.source.display()
                )
            })?;
    }
    Ok(Some(target))
}

#[derive(PartialEq)]
enum Kind {
    Folder,
    File(u64),
    Link(PathBuf),
}

impl Kind {
    fn read(path: &Path, meta: &fs::Metadata) -> Result<Self> {
        Ok(if meta.is_symlink() {
            Self::Link(fs::read_link(path)?)
        } else if meta.is_dir() {
            Self::Folder
        } else {
            Self::File(meta.len())
        })
    }
}

/// Every item by relative path, parents first. The root has an empty path.
type Tree = BTreeMap<PathBuf, (Kind, SystemTime)>;

fn snapshot(root: &Path, cancel: &AtomicBool) -> Result<Tree> {
    let mut tree = Tree::new();
    walk(root, cancel, &mut |path, meta| {
        tree.insert(
            path.strip_prefix(root)?.to_owned(),
            (Kind::read(path, meta)?, meta.modified()?),
        );
        Ok(())
    })?;
    Ok(tree)
}

fn inside(root: &Path, relative: &Path) -> PathBuf {
    // Joining an empty path would add a separator and follow a link.
    if relative.as_os_str().is_empty() {
        root.to_owned()
    } else {
        root.join(relative)
    }
}

fn verify(expected: &Tree, copy: &Path, cancel: &AtomicBool) -> Result<()> {
    // Look names up instead of comparing them: HFS+ and FAT return another
    // Unicode form than they were given.
    for (relative, (kind, _)) in expected {
        check(cancel)?;
        let path = inside(copy, relative);
        let same = match path.symlink_metadata() {
            Ok(meta) => Kind::read(&path, &meta)? == *kind,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        ensure!(
            same,
            tr!("The copy of {} is incomplete", relative.display())
        );
    }
    let count = |tree: &Tree| tree.keys().filter(|path| !is_sidecar(path)).count();
    ensure!(
        count(expected) == count(&snapshot(copy, cancel)?),
        tr!("The copy does not match the original")
    );
    Ok(())
}

/// macOS stores extended attributes in "._name" files on volumes without them.
fn is_sidecar(path: &Path) -> bool {
    cfg!(target_os = "macos")
        && path
            .file_name()
            .is_some_and(|name| name.as_encoded_bytes().starts_with(b"._"))
}

/// Remove exactly what was copied. Anything new or changed stays, and so do the
/// folders around it.
fn remove(source: &Path, copied: &Tree) -> Result<()> {
    for (relative, expected) in copied.iter().rev() {
        let path = inside(source, relative);
        let meta = match path.symlink_metadata() {
            // Removing a file also removes its "._name" sidecar.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        let removed = if expected.0 == Kind::Folder {
            fs::remove_dir(&path)
        } else {
            ensure!(
                (Kind::read(&path, &meta)?, meta.modified()?) == *expected,
                tr!("{} changed after it was copied", path.display())
            );
            unlink(&path, &meta)
        };
        removed.with_context(|| path.display().to_string())?;
    }
    Ok(())
}

#[cfg(windows)]
fn unlink(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    use std::os::windows::fs::FileTypeExt;
    if meta.file_type().is_symlink_dir() {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(not(windows))]
fn unlink(path: &Path, _: &fs::Metadata) -> io::Result<()> {
    fs::remove_file(path)
}

/// Get the copy onto the disk before its original goes away, in case the drive
/// is unplugged.
#[cfg(target_os = "macos")]
fn flush(path: &Path) -> io::Result<()> {
    use std::{
        ffi::{CString, c_char, c_int},
        os::unix::ffi::OsStrExt,
    };
    unsafe extern "C" {
        fn sync_volume_np(path: *const c_char, flags: c_int) -> c_int;
    }
    const FULLSYNC_AND_WAIT: c_int = 3;
    // The item itself can be a link to another volume.
    let folder = path.parent().unwrap_or(path);
    let folder = CString::new(folder.as_os_str().as_bytes())?;
    // SAFETY: The string outlives the synchronous call.
    if unsafe { sync_volume_np(folder.as_ptr(), FULLSYNC_AND_WAIT) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        // Some network volumes offer no such call.
        Some(libc::ENOTSUP | libc::EINVAL | libc::ENOTTY) => Ok(()),
        _ => Err(error),
    }
}

/// Windows needs administrator rights to flush a volume. Removable drives are
/// written through by default.
#[cfg(windows)]
fn flush(_: &Path) -> io::Result<()> {
    Ok(())
}

fn check(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Relaxed), tr!("Transfer canceled"));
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

/// "name copy.ext" for a duplicate, "name 2.ext" next to an unrelated item.
fn free_name(job: &Job, cancel: &AtomicBool) -> Result<PathBuf> {
    let directory = job.source.symlink_metadata()?.is_dir();
    let stem = if directory {
        job.target.file_name()
    } else {
        job.target.file_stem()
    }
    .context(tr!("Missing file name"))?;
    let mut n = 1u64;
    loop {
        check(cancel)?;
        let mut name = stem.to_owned();
        name.push(match (job.duplicate, n) {
            (true, 1) => tr!(" copy").into(),
            (true, n) => format!("{} {n}", tr!(" copy")),
            (false, n) => format!(" {}", n + 1),
        });
        if !directory && let Some(ext) = job.target.extension() {
            name.push(".");
            name.push(ext);
        }
        let path = job.target.with_file_name(name);
        if !occupied(&path)? {
            return Ok(path);
        }
        n += 1;
    }
}

fn copy_tree(source: &Path, target: &Path, control: &Control) -> Result<()> {
    check(&control.cancel)?;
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
            link(fs::read_link(source)?, target)?;
            control.items_done.fetch_add(1, Relaxed);
            return Ok(());
        }
        ensure!(
            meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            tr!("Unsupported reparse point at {}", source.display())
        );
    }
    if meta.is_dir() {
        fs::create_dir(target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let path = target.join(entry.file_name());
            // Copying "name" may already have written its "._name".
            if is_sidecar(&path) && occupied(&path)? {
                continue;
            }
            copy_tree(&entry.path(), &path, control)?;
        }
    } else {
        ensure!(
            meta.is_file() || meta.is_symlink(),
            tr!("Unsupported file at {}", source.display())
        );
    }
    let progress = Progress {
        control,
        before: control.copied.load(Relaxed),
        size: if meta.is_file() { meta.len() } else { 0 },
    };
    // Apply folder permissions and timestamps after writing the children.
    if let Err(error) = copy_native(source, target, &meta, &progress) {
        check(&control.cancel)?;
        return Err(error);
    }
    // A clone finishes without any callback.
    progress.set(progress.size);
    control.items_done.fetch_add(1, Relaxed);
    Ok(())
}

struct Progress<'a> {
    control: &'a Control,
    before: u64,
    size: u64,
}

impl Progress<'_> {
    fn set(&self, bytes: u64) {
        let copied = self.before + bytes.min(self.size);
        self.control.copied.store(copied, Relaxed);
    }
}

#[cfg(target_os = "macos")]
fn copy_native(
    source: &Path,
    target: &Path,
    meta: &fs::Metadata,
    progress: &Progress,
) -> Result<()> {
    use std::{
        ffi::{CString, c_char, c_int, c_void},
        os::unix::ffi::OsStrExt,
    };
    extern "C" fn report(
        what: c_int,
        stage: c_int,
        state: libc::copyfile_state_t,
        _: *const c_char,
        _: *const c_char,
        context: *mut c_void,
    ) -> c_int {
        // SAFETY: The context is the Progress borrowed for the whole copy.
        let progress = unsafe { &*context.cast::<Progress>() };
        // Continuing after an error, such as a full disk, would retry it forever.
        if stage == libc::COPYFILE_ERR || progress.control.cancel.load(Relaxed) {
            return libc::COPYFILE_QUIT;
        }
        let mut copied: libc::off_t = 0;
        if what == libc::COPYFILE_COPY_DATA
            // SAFETY: copyfile passes its live state, and this value is an off_t.
            && unsafe {
                libc::copyfile_state_get(
                    state,
                    libc::COPYFILE_STATE_COPIED as u32,
                    (&raw mut copied).cast(),
                )
            } == 0
        {
            progress.set(copied.max(0) as u64);
        }
        libc::COPYFILE_CONTINUE
    }
    let from = CString::new(source.as_os_str().as_bytes())?;
    let to = CString::new(target.as_os_str().as_bytes())?;
    let flags = if meta.is_dir() {
        libc::COPYFILE_METADATA
    } else {
        libc::COPYFILE_METADATA | libc::COPYFILE_DATA | libc::COPYFILE_CLONE | libc::COPYFILE_EXCL
    } | libc::COPYFILE_NOFOLLOW;
    // SAFETY: The strings, the state and the progress outlive copyfile, and the
    // callback has the signature copyfile expects.
    let error = unsafe {
        let state = libc::copyfile_state_alloc();
        ensure!(!state.is_null(), "Out of memory");
        let set = |flag: c_int, value| libc::copyfile_state_set(state, flag as u32, value) == 0;
        let ready = set(libc::COPYFILE_STATE_STATUS_CB, report as *const c_void)
            && set(
                libc::COPYFILE_STATE_STATUS_CTX,
                std::ptr::from_ref(progress).cast(),
            );
        let failed = !ready || libc::copyfile(from.as_ptr(), to.as_ptr(), state, flags) != 0;
        let error = failed.then(io::Error::last_os_error);
        libc::copyfile_state_free(state);
        error
    };
    error.map_or(Ok(()), |error| Err(error.into()))
}

#[cfg(windows)]
fn copy_native(
    source: &Path,
    target: &Path,
    meta: &fs::Metadata,
    progress: &Progress,
) -> Result<()> {
    use crate::rename::wide;
    use std::{ffi::c_void, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            COPY_FILE_FAIL_IF_EXISTS, CopyFileExW, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_WRITE_ATTRIBUTES, PROGRESS_CANCEL, PROGRESS_CONTINUE,
        },
    };
    unsafe extern "system" fn report(
        _: i64,
        copied: i64,
        _: i64,
        _: i64,
        _: u32,
        _: u32,
        _: HANDLE,
        _: HANDLE,
        context: *const c_void,
    ) -> u32 {
        // SAFETY: The context is the Progress borrowed for the whole copy.
        let progress = unsafe { &*context.cast::<Progress>() };
        if progress.control.cancel.load(Relaxed) {
            return PROGRESS_CANCEL;
        }
        progress.set(copied.max(0) as u64);
        PROGRESS_CONTINUE
    }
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
        // SAFETY: Both paths and the progress live through the call, and the
        // callback has the signature it expects.
        let copied = unsafe {
            CopyFileExW(
                from.as_ptr(),
                to.as_ptr(),
                Some(report),
                std::ptr::from_ref(progress).cast(),
                std::ptr::null_mut(),
                COPY_FILE_FAIL_IF_EXISTS,
            )
        };
        if copied == 0 {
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
    assert!(
        transfer(sources, &child, false, Conflict::Stop, &control)
            .error
            .is_some()
    );
    let copy = dir.path().join("notes.v1 copy");
    let report = transfer(sources, dir.path(), false, Conflict::Stop, &control);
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
    let moved = transfer(&sources, &folder, true, Conflict::Stop, &control);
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

#[test]
fn replace_refuses_to_trash_what_it_transfers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // Moving x/x up would replace the folder that holds it.
    let outer = dir.path().join("x");
    let inner = outer.join("x");
    fs::create_dir(&outer)?;
    fs::write(&inner, "contents")?;
    // Two sources with one name must not replace each other either.
    let other = dir.path().join("other");
    fs::create_dir(&other)?;
    fs::write(other.join("x"), "second")?;
    let out = dir.path().join("out");
    fs::create_dir(&out)?;
    let control = Control::default();
    for moving in [false, true] {
        let up = std::slice::from_ref(&inner);
        let report = transfer(up, dir.path(), moving, Conflict::Replace, &control);
        assert!(report.error.is_some());
        let pair = [inner.clone(), other.join("x")];
        let report = transfer(&pair, &out, moving, Conflict::Replace, &control);
        assert!(report.error.is_some());
    }
    assert_eq!(fs::read(&inner)?, b"contents");
    assert_eq!(fs::read(other.join("x"))?, b"second");
    assert_eq!(fs::read_dir(&out)?.count(), 0);
    Ok(())
}

#[test]
fn keep_both_and_skip_leave_the_existing_item() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut sources = Vec::new();
    for name in ["a", "b", "out"] {
        let folder = dir.path().join(name);
        fs::create_dir(&folder)?;
        fs::write(folder.join("file.txt"), name)?;
        sources.push(folder.join("file.txt"));
    }
    let existing = sources.pop().unwrap();
    let out = existing.parent().unwrap();
    let control = Control::default();
    let found = conflicts(&sources, out)?;
    assert_eq!(found.existing, std::slice::from_ref(&existing));
    assert_eq!(found.shared.as_ref(), Some(&existing));
    let skipped = transfer(&sources, out, true, Conflict::Skip, &control);
    assert!(skipped.error.is_none() && skipped.done.is_empty());
    assert_eq!(skipped.skipped, 2);
    let kept = transfer(&sources, out, true, Conflict::KeepBoth, &control);
    assert!(kept.error.is_none());
    assert_eq!(fs::read(&existing)?, b"out");
    assert_eq!(fs::read(out.join("file 2.txt"))?, b"a");
    assert_eq!(fs::read(out.join("file 3.txt"))?, b"b");
    Ok(())
}

#[test]
fn copying_move_removes_only_what_it_copied() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("source");
    fs::create_dir_all(source.join("sub"))?;
    fs::write(source.join("sub/text"), "contents")?;
    let out = dir.path().join("out");
    fs::create_dir(&out)?;
    let job = Job {
        source: source.clone(),
        target: out.join("source"),
        duplicate: false,
    };
    // The path taken when a rename reports another volume.
    let move_it =
        |control: &Control| copy_item(&job, true, Conflict::Stop, &HashSet::new(), control);
    let canceled = Control::default();
    canceled.cancel.store(true, Relaxed);
    assert!(move_it(&canceled).is_err());
    assert_eq!(fs::read_dir(&out)?.count(), 0);

    let copied = snapshot(&source, &AtomicBool::new(false))?;
    fs::write(source.join("sub/new"), "late")?;
    assert!(remove(&source, &copied).is_err());
    assert_eq!(fs::read(source.join("sub/new"))?, b"late");

    fs::write(source.join("sub/text"), "contents")?;
    assert_eq!(move_it(&Control::default())?, Some(job.target.clone()));
    assert!(!occupied(&source)?);
    assert_eq!(fs::read(job.target.join("sub/text"))?, b"contents");
    assert_eq!(fs::read(job.target.join("sub/new"))?, b"late");
    assert_eq!(fs::read_dir(&out)?.count(), 1);
    Ok(())
}
