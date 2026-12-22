//! Discover Windows paths that can actually be opened, without assigning drive letters.
use std::{
    collections::BTreeSet,
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{ERROR_MORE_DATA, GetLastError, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetDriveTypeW, GetLogicalDrives,
        GetVolumeInformationW, GetVolumePathNamesForVolumeNameW,
    },
    System::{
        Diagnostics::Debug::{GetThreadErrorMode, SEM_FAILCRITICALERRORS, SetThreadErrorMode},
        WindowsProgramming::{
            DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOTE, DRIVE_REMOVABLE,
        },
    },
};

use crate::rename::wide;

fn add_mounts(volume: &[u16], paths: &mut BTreeSet<PathBuf>) {
    let mut buffer = vec![0u16; 512];
    let mut needed = 0;
    loop {
        // SAFETY: volume is a terminated GUID path from Find*VolumeW.
        let ok = unsafe {
            GetVolumePathNamesForVolumeNameW(
                volume.as_ptr(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &mut needed,
            )
        };
        if ok != 0 {
            break;
        }
        if unsafe { GetLastError() } != ERROR_MORE_DATA || needed as usize <= buffer.len() {
            return; // A volume may disappear while enumerating.
        }
        buffer.resize(needed as usize, 0);
    }
    for entry in buffer
        .split(|&ch| ch == 0)
        .take_while(|part| !part.is_empty())
    {
        let path = PathBuf::from(OsString::from_wide(entry));
        // Drive roots come from the current user's DOS device namespace below.
        if path.is_absolute() && path.parent().is_some() {
            paths.insert(path);
        }
    }
}

fn mounted_folders() -> BTreeSet<PathBuf> {
    let mut paths = BTreeSet::new();
    let mut volume = [0u16; 256];
    // SAFETY: both calls receive the capacity in UTF-16 code units. The search
    // handle remains valid for the loop and is closed exactly once.
    unsafe {
        let handle = FindFirstVolumeW(volume.as_mut_ptr(), volume.len() as u32);
        if handle != INVALID_HANDLE_VALUE {
            loop {
                add_mounts(&volume, &mut paths);
                if FindNextVolumeW(handle, volume.as_mut_ptr(), volume.len() as u32) == 0 {
                    break;
                }
            }
            FindVolumeClose(handle);
        }
    }
    paths
}

fn describe(path: &Path) -> String {
    if path.parent().is_some() {
        return path.display().to_string();
    }
    let letter = path.display().to_string();
    let drive = letter.trim_end_matches('\\');
    let Ok(root) = wide(path) else { return letter };
    // SAFETY: root is NUL-terminated and the label capacity is given in WCHARs.
    let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
    let fallback = match kind {
        DRIVE_FIXED => tr!("Local disk"),
        DRIVE_REMOVABLE => tr!("Removable drive"),
        DRIVE_REMOTE => tr!("Network drive"),
        DRIVE_CDROM => tr!("Optical drive"),
        DRIVE_RAMDISK => tr!("RAM disk"),
        _ => tr!("Drive"),
    };
    // Never open a disconnected network share or spin up optical media for a label.
    if matches!(kind, DRIVE_FIXED | DRIVE_REMOVABLE) {
        let mut label = [0u16; 261];
        let ok = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                0,
            )
        };
        if ok != 0
            && let Some(n) = label.iter().position(|&c| c == 0)
            && n > 0
        {
            return format!("{drive}  {}", String::from_utf16_lossy(&label[..n]));
        }
    }
    format!("{drive}  {fallback}")
}

pub fn scan(previous: &[PathBuf]) -> Option<Vec<(String, PathBuf)>> {
    // Includes mapped network drives, SUBST aliases and removable drive letters.
    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        return None;
    }
    let letters = (b'A'..=b'Z')
        .filter(|letter| mask & (1 << (letter - b'A')) != 0)
        .map(|letter| PathBuf::from(format!("{}:\\", char::from(letter))));
    let paths: Vec<_> = letters.chain(mounted_folders()).collect();
    if paths == previous {
        return None;
    }
    // Suppress "insert a disk" dialogs on this worker only.
    let old = unsafe { GetThreadErrorMode() };
    unsafe {
        SetThreadErrorMode(old | SEM_FAILCRITICALERRORS, null_mut());
    }
    let drives = paths
        .into_iter()
        .map(|path| (describe(&path), path))
        .collect();
    unsafe {
        SetThreadErrorMode(old, null_mut());
    }
    Some(drives)
}

#[test]
fn detects_a_new_drive_and_its_removal() {
    use std::process::Command;

    let initial = scan(&[]).unwrap();
    let previous: Vec<_> = initial.into_iter().map(|(_, path)| path).collect();
    let folder = tempfile::tempdir().unwrap();
    let letter = (b'D'..=b'Z')
        .rev()
        .map(|l| format!("{}:", char::from(l)))
        .find(|l| !previous.contains(&PathBuf::from(format!("{l}\\"))))
        .unwrap();
    let root = PathBuf::from(format!("{letter}\\"));
    assert!(
        Command::new("subst.exe")
            .arg(&letter)
            .arg(folder.path())
            .status()
            .unwrap()
            .success()
    );
    let connected = scan(&previous);
    let read = std::fs::read_dir(&root);
    assert!(
        Command::new("subst.exe")
            .args([&letter, "/D"])
            .status()
            .unwrap()
            .success()
    );
    let paths: Vec<_> = connected
        .unwrap()
        .into_iter()
        .map(|(_, path)| path)
        .collect();
    assert!(read.is_ok());
    assert_eq!(paths.iter().filter(|p| **p == root).count(), 1);
    assert!(scan(&paths).unwrap().iter().all(|(_, p)| p != &root));
}
