use chrono::{DateTime, Datelike, Local};
use std::{
    fs::Metadata,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::SystemTime,
};

pub struct Properties {
    pub rows: Vec<(&'static str, String)>,
}

#[derive(Default)]
pub struct Totals {
    pub bytes: AtomicU64,
    /// Everything that is not a folder; links count as files.
    pub files: AtomicU64,
    /// Folders found inside the given paths, not the paths themselves.
    pub folders: AtomicU64,
    pub unreadable: AtomicU64,
    pub cancel: Arc<AtomicBool>,
}

fn date(time: std::io::Result<SystemTime>) -> String {
    time.map(|t| {
        let date = DateTime::<Local>::from(t);
        let format = crate::lang::date_format("%d %b %Y  %H:%M", date.month0());
        date.format(&format).to_string()
    })
    .unwrap_or_else(|_| tr!("Unknown").into())
}

pub fn read(paths: &[PathBuf]) -> anyhow::Result<Properties> {
    let (first, rest) = paths
        .split_first()
        .ok_or_else(|| anyhow::anyhow!(tr!("Nothing selected")))?;
    let mut rows = Vec::new();
    if !rest.is_empty() {
        rows.push((
            "Items",
            crate::lang::count(paths.len() as u64, crate::lang::Noun::Item),
        ));
        let parent = first.parent();
        let same = paths.iter().all(|p| p.parent() == parent);
        let location = match parent {
            Some(p) if same => p.display().to_string(),
            _ => tr!("Several locations").into(),
        };
        rows.push(("Location", location));
        return Ok(Properties { rows });
    }
    let meta = std::fs::symlink_metadata(first)?;
    let is_link = meta.file_type().is_symlink();
    // Follows a link, as the list does.
    let kind = if crate::files::is_app(first, first.is_dir()) {
        tr!("Application").to_owned()
    } else if is_link {
        tr!("Link").to_owned()
    } else if meta.is_dir() {
        tr!("Folder").to_owned()
    } else {
        match first.extension().and_then(|e| e.to_str()) {
            Some(ext) => tr!("{} file", ext.to_uppercase()),
            None => tr!("File").to_owned(),
        }
    };
    rows.push((
        "Name",
        first
            .file_name()
            .unwrap_or(first.as_os_str())
            .to_string_lossy()
            .into_owned(),
    ));
    rows.push(("Kind", kind));
    if let Some(parent) = first.parent() {
        rows.push(("Location", parent.display().to_string()));
    }
    if meta.is_file() {
        rows.push((
            "Size",
            tr!("{} ({} bytes)", crate::files::bytes(meta.len()), meta.len()),
        ));
    }
    rows.push(("Created", date(meta.created())));
    rows.push(("Modified", date(meta.modified())));
    platform(&meta, &mut rows);
    if is_link && let Ok(target) = std::fs::read_link(first) {
        rows.push(("Link target", target.display().to_string()));
    }
    Ok(Properties { rows })
}

fn platform(meta: &Metadata, rows: &mut Vec<(&'static str, String)>) {
    use std::os::unix::fs::MetadataExt;
    let mode = meta.mode() & 0o777;
    let mut text = String::new();
    for shift in [6, 3, 0] {
        let bits = mode >> shift;
        for (bit, ch) in [(4, 'r'), (2, 'w'), (1, 'x')] {
            text.push(if bits & bit != 0 { ch } else { '-' });
        }
    }
    rows.push(("Permissions", format!("{text}  ({mode:03o})")));
    if let Some(owner) = owner(meta.uid()) {
        rows.push(("Owner", owner));
    }
}

fn owner(uid: u32) -> Option<String> {
    // SAFETY: passwd is plain data, buf outlives the call and pw_name points into it.
    unsafe {
        let mut pw: libc::passwd = std::mem::zeroed();
        let mut buf = vec![0 as libc::c_char; 4096];
        let mut out = std::ptr::null_mut();
        let rc = libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut out);
        if rc != 0 || out.is_null() {
            return None;
        }
        Some(
            std::ffi::CStr::from_ptr(pw.pw_name)
                .to_string_lossy()
                .into_owned(),
        )
    }
}

pub fn measure(paths: &[PathBuf], totals: &Totals) {
    let mut stack: Vec<PathBuf> = Vec::new();
    for root in paths {
        match std::fs::symlink_metadata(root) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => stack.push(root.clone()),
            Ok(meta) => count_file(&meta, totals),
            Err(_) => {
                totals.unreadable.fetch_add(1, Relaxed);
            }
        }
    }
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            totals.unreadable.fetch_add(1, Relaxed);
            continue;
        };
        for entry in entries {
            if totals.cancel.load(Relaxed) {
                return;
            }
            let Ok(entry) = entry else {
                totals.unreadable.fetch_add(1, Relaxed);
                continue;
            };
            // DirEntry::metadata does not follow links.
            let Ok(meta) = entry.metadata() else {
                totals.unreadable.fetch_add(1, Relaxed);
                continue;
            };
            if meta.is_dir() && !meta.file_type().is_symlink() {
                // The same files again: the system shows this disk at "/".
                if entry.path() == std::path::Path::new("/System/Volumes") {
                    continue;
                }
                totals.folders.fetch_add(1, Relaxed);
                stack.push(entry.path());
            } else {
                count_file(&meta, totals);
            }
        }
    }
}

fn count_file(meta: &Metadata, totals: &Totals) {
    totals.files.fetch_add(1, Relaxed);
    totals.bytes.fetch_add(meta.len(), Relaxed);
}

#[test]
fn apps_have_their_own_kind() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let at = |name: &str| dir.path().join(name);
    std::fs::create_dir(at("X.app"))?;
    std::fs::create_dir(at("plain"))?;
    std::fs::create_dir(at("file"))?;
    std::fs::write(at("file/x.app"), "")?;
    std::os::unix::fs::symlink("X.app", at("Linked.app"))?;
    std::os::unix::fs::symlink("plain", at("linked"))?;
    for (name, kind, target) in [
        ("X.app", tr!("Application").to_owned(), None),
        ("Linked.app", tr!("Application").to_owned(), Some("X.app")),
        ("plain", tr!("Folder").to_owned(), None),
        ("linked", tr!("Link").to_owned(), Some("plain")),
        ("file/x.app", tr!("{} file", "APP"), None),
    ] {
        let rows = read(&[at(name)])?.rows;
        let value = |label| rows.iter().find(|row| row.0 == label).map(|row| &*row.1);
        assert_eq!(value("Kind"), Some(&*kind), "{name}");
        assert_eq!(value("Link target"), target, "{name}");
    }
    Ok(())
}
