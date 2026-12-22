use super::*;
use std::path::Path;

impl Browser {
    pub(super) fn launch(
        &mut self,
        command: fn(&Path) -> anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        let path = self
            .tab()
            .selected
            .first()
            .unwrap_or(&self.tab().path)
            .clone();
        let task = cx
            .background_executor()
            .spawn(async move { command(&path) });
        cx.spawn(async move |weak, cx| {
            if let Err(e) = task.await {
                let _ = weak.update(cx, |this, cx| {
                    this.message = Some(tr!("Open failed: {}", e));
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

#[cfg(target_os = "macos")]
pub(super) fn open_with(path: &Path) -> anyhow::Result<()> {
    use std::process::Command;
    let choice = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            &format!(
                r#"POSIX path of (choose application with prompt "{}" as alias)"#,
                tr!("Open with")
            ),
        ])
        .output()?;
    if !choice.status.success() && String::from_utf8_lossy(&choice.stderr).contains("(-128)") {
        return Ok(());
    }
    anyhow::ensure!(
        choice.status.success(),
        tr!("Could not open the application picker")
    );
    let app = String::from_utf8(choice.stdout)?;
    let status = Command::new("/usr/bin/open")
        .arg("-a")
        .arg(app.trim_end_matches('\n'))
        .arg(path)
        .status()?;
    anyhow::ensure!(
        status.success(),
        tr!("Could not open this item with the selected application")
    );
    Ok(())
}

#[cfg(windows)]
pub(super) fn open_with(path: &Path) -> anyhow::Result<()> {
    use windows_sys::Win32::{
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::Shell::{OAIF_EXEC, OPENASINFO, SHOpenWithDialog},
    };
    let file = rename::wide(path)?;
    // The shell picker requires an STA. Use a fresh thread independent of GPUI's worker pool.
    let result = std::thread::spawn(move || unsafe {
        let init = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        if init < 0 {
            return init;
        }
        let info = OPENASINFO {
            pcszFile: file.as_ptr(),
            oaifInFlags: OAIF_EXEC,
            ..Default::default()
        };
        let result = SHOpenWithDialog(std::ptr::null_mut(), &info);
        CoUninitialize();
        result
    })
    .join()
    .map_err(|_| anyhow::anyhow!("Picker thread failed"))?;
    anyhow::ensure!(
        result >= 0 || result as u32 == 0x800704c7,
        tr!(
            "Could not open the application picker ({})",
            format!("{result:#x}")
        )
    );
    Ok(())
}

fn tool(key: &str) -> Option<String> {
    let bytes = std::fs::read(settings::folder()?.join("tools.json")).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let name = value.get(key)?.as_str()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

// Absolute paths cannot be mistaken for command-line options.
fn checked(path: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(path.is_absolute(), tr!("Path is not absolute"));
    Ok(())
}

fn directory(path: &Path) -> std::path::PathBuf {
    if path.is_dir() {
        path.to_owned()
    } else {
        path.parent().unwrap_or(path).to_owned()
    }
}

#[cfg(target_os = "macos")]
fn open_app(app: &str, path: &Path) -> anyhow::Result<()> {
    let out = std::process::Command::new("/usr/bin/open")
        .arg("-a")
        .arg(app)
        .arg(path)
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        tr!(
            "Could not open {}: {}",
            app,
            String::from_utf8_lossy(&out.stderr).trim()
        )
    );
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) fn open_in_terminal(path: &Path) -> anyhow::Result<()> {
    checked(path)?;
    let app = tool("terminal").unwrap_or_else(|| "Terminal".into());
    open_app(&app, &directory(path))
}

#[cfg(target_os = "macos")]
pub(super) fn open_in_editor(path: &Path) -> anyhow::Result<()> {
    checked(path)?;
    if let Some(app) = tool("editor") {
        return open_app(&app, path);
    }
    let mut roots = vec![std::path::PathBuf::from("/Applications")];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(std::path::PathBuf::from(home).join("Applications"));
    }
    for name in [
        "Visual Studio Code.app",
        "Cursor.app",
        "Zed.app",
        "Sublime Text.app",
    ] {
        if let Some(app) = roots.iter().map(|r| r.join(name)).find(|p| p.is_dir()) {
            return open_app(&app.to_string_lossy(), path);
        }
    }
    anyhow::ensure!(
        !path.is_dir(),
        tr!("No code editor found. Set \"editor\" in tools.json")
    );
    let status = std::process::Command::new("/usr/bin/open")
        .arg("-t")
        .arg(path)
        .status()?;
    anyhow::ensure!(
        status.success(),
        tr!("Could not open this file in a text editor")
    );
    Ok(())
}

#[cfg(windows)]
fn custom(exe: &str, dir: &Path, path: Option<&Path>) -> anyhow::Result<()> {
    let ext = Path::new(exe).extension().map(|e| e.to_ascii_lowercase());
    anyhow::ensure!(
        !matches!(ext.as_deref().and_then(|e| e.to_str()), Some("cmd" | "bat")),
        tr!("Scripts are not supported in tools.json: {}", exe)
    );
    let mut command = std::process::Command::new(exe);
    if let Some(path) = path {
        command.arg(path);
    }
    command
        .current_dir(dir)
        .spawn()
        .map_err(|e| anyhow::anyhow!(tr!("Could not start {}: {}", exe, e)))?;
    Ok(())
}

// wt.exe splits its command line on ';' unless it is written "\;".
#[cfg(windows)]
fn wt_arg(dir: &Path) -> std::ffi::OsString {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let mut units = Vec::new();
    for u in dir.as_os_str().encode_wide() {
        if u == b';' as u16 {
            units.push(b'\\' as u16);
        }
        units.push(u);
    }
    std::ffi::OsString::from_wide(&units)
}

#[cfg(windows)]
fn is_wt(exe: &str) -> bool {
    Path::new(exe)
        .file_stem()
        .is_some_and(|s| s.eq_ignore_ascii_case("wt"))
}

#[cfg(windows)]
pub(super) fn open_in_terminal(path: &Path) -> anyhow::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NEW_CONSOLE: u32 = 0x10;
    checked(path)?;
    let dir = directory(path);
    if let Some(exe) = tool("terminal") {
        if is_wt(&exe) {
            anyhow::ensure!(
                Path::new(&exe)
                    .extension()
                    .is_none_or(|e| e.eq_ignore_ascii_case("exe")),
                tr!("Scripts are not supported in tools.json: {}", exe)
            );
            Command::new(&exe)
                .arg("-d")
                .arg(wt_arg(&dir))
                .current_dir(&dir)
                .spawn()
                .map_err(|e| anyhow::anyhow!(tr!("Could not start {}: {}", exe, e)))?;
            return Ok(());
        }
        return custom(&exe, &dir, None);
    }
    match Command::new("wt.exe")
        .arg("-d")
        .arg(wt_arg(&dir))
        .current_dir(&dir)
        .spawn()
    {
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => anyhow::bail!(tr!("Could not start {}: {}", "Windows Terminal", e)),
    }
    Command::new("powershell.exe")
        .current_dir(&dir)
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map_err(|e| anyhow::anyhow!(tr!("Could not start {}: {}", "PowerShell", e)))?;
    Ok(())
}

#[cfg(windows)]
pub(super) fn open_in_editor(path: &Path) -> anyhow::Result<()> {
    use std::{env::var_os, path::PathBuf};
    checked(path)?;
    let dir = directory(path);
    if let Some(exe) = tool("editor") {
        return custom(&exe, &dir, Some(path));
    }
    let local = var_os("LOCALAPPDATA").map(PathBuf::from);
    let system: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(|k| var_os(k).map(PathBuf::from))
        .collect();
    let candidates = [
        (
            "Programs\\Microsoft VS Code\\Code.exe",
            "Microsoft VS Code\\Code.exe",
        ),
        ("Programs\\cursor\\Cursor.exe", "Cursor\\Cursor.exe"),
        ("Programs\\Zed\\Zed.exe", "Zed\\Zed.exe"),
    ];
    for (user, shared) in candidates {
        let found = local
            .iter()
            .map(|l| l.join(user))
            .chain(system.iter().map(|s| s.join(shared)))
            .find(|p| p.is_file());
        if let Some(exe) = found {
            std::process::Command::new(&exe)
                .arg(path)
                .current_dir(&dir)
                .spawn()
                .map_err(|e| anyhow::anyhow!(tr!("Could not start {}: {}", exe.display(), e)))?;
            return Ok(());
        }
    }
    anyhow::ensure!(
        !path.is_dir(),
        tr!("No code editor found. Set \"editor\" in tools.json")
    );
    std::process::Command::new("notepad.exe")
        .arg(path)
        .spawn()
        .map_err(|e| anyhow::anyhow!(tr!("Could not start {}: {}", "Notepad", e)))?;
    Ok(())
}
