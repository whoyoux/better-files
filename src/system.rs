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

pub(super) fn open_in_terminal(path: &Path) -> anyhow::Result<()> {
    checked(path)?;
    let app = tool("terminal").unwrap_or_else(|| "Terminal".into());
    open_app(&app, &directory(path))
}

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
