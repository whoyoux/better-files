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
                    this.message = Some(format!("Open failed: {e}"));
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
            r#"POSIX path of (choose application with prompt "Open with" as alias)"#,
        ])
        .output()?;
    if !choice.status.success() && String::from_utf8_lossy(&choice.stderr).contains("(-128)") {
        return Ok(());
    }
    anyhow::ensure!(
        choice.status.success(),
        "Could not open the application picker"
    );
    let app = String::from_utf8(choice.stdout)?;
    let status = Command::new("/usr/bin/open")
        .arg("-a")
        .arg(app.trim_end_matches('\n'))
        .arg(path)
        .status()?;
    anyhow::ensure!(
        status.success(),
        "Could not open this item with the selected application"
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
        "Could not open the application picker ({result:#x})"
    );
    Ok(())
}
