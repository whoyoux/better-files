//! Disks in the sidebar: USB drives, disk images and network shares.
use super::*;
use objc2::runtime::AnyObject;
use objc2_foundation::{
    NSFileManager, NSFileManagerUnmountOptions, NSNumber, NSString, NSURL, NSURLResourceKey,
    NSURLVolumeIsEjectableKey, NSURLVolumeIsLocalKey, NSURLVolumeIsRemovableKey,
    NSURLVolumeLocalizedNameKey, NSVolumeEnumerationOptions,
};
use std::path::Path;

pub(super) const FOLDER: &str = "/Volumes";

pub(super) struct Volume {
    pub(super) name: String,
    pub(super) path: PathBuf,
    /// Internal disks stay.
    pub(super) ejectable: bool,
}

/// Every visible disk except the one macOS runs from. A lost share can block.
fn list() -> Vec<Volume> {
    let urls = NSFileManager::defaultManager()
        .mountedVolumeURLsIncludingResourceValuesForKeys_options(
            None,
            NSVolumeEnumerationOptions::SkipHiddenVolumes,
        );
    let mut found: Vec<_> = urls
        .into_iter()
        .flatten()
        .filter_map(|url| {
            let path = url.to_file_path().filter(|path| path != Path::new("/"))?;
            let value = |key: &NSURLResourceKey| {
                let mut value = None::<objc2::rc::Retained<AnyObject>>;
                // SAFETY: The type of the value is checked below.
                unsafe { url.getResourceValue_forKey_error(&mut value, key) }.ok()?;
                value
            };
            let yes = |key| Some(value(key)?.downcast_ref::<NSNumber>()?.as_bool());
            // SAFETY: These are constants of the system.
            let [ejectable, removable, local, name] = unsafe {
                [
                    NSURLVolumeIsEjectableKey,
                    NSURLVolumeIsRemovableKey,
                    NSURLVolumeIsLocalKey,
                    NSURLVolumeLocalizedNameKey,
                ]
            };
            let name =
                value(name).and_then(|name| Some(name.downcast_ref::<NSString>()?.to_string()));
            Some(Volume {
                name: name.unwrap_or_else(|| {
                    let name = path.file_name().unwrap_or(path.as_os_str());
                    name.to_string_lossy().into_owned()
                }),
                ejectable: yes(ejectable) == Some(true)
                    || yes(removable) == Some(true)
                    || yes(local) == Some(false),
                path,
            })
        })
        .collect();
    found.sort_by_key(|volume| volume.name.to_lowercase());
    found
}

/// Ejects the whole disk, including its other volumes.
async fn eject(path: PathBuf) -> anyhow::Result<()> {
    let (tx, rx) = async_channel::bounded(1);
    {
        let url = NSURL::from_directory_path(&path)
            .ok_or_else(|| anyhow::anyhow!(tr!("Path is not absolute")))?;
        let done = block2::RcBlock::new(move |error: *mut objc2_foundation::NSError| {
            // SAFETY: The system passes either nothing or a valid error.
            let error = unsafe { error.as_ref() };
            let _ = tx.try_send(error.map(|error| error.localizedDescription().to_string()));
        });
        let options = NSFileManagerUnmountOptions::AllPartitionsAndEjectDisk
            | NSFileManagerUnmountOptions::WithoutUI;
        // SAFETY: The block owns a channel, which any thread can use.
        unsafe {
            NSFileManager::defaultManager()
                .unmountVolumeAtURL_options_completionHandler(&url, options, &done);
        }
    }
    match rx.recv().await? {
        None => Ok(()),
        Some(error) => anyhow::bail!(error),
    }
}

impl Browser {
    pub(super) fn load_volumes(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| {
            // Its folder appears a moment before the disk itself.
            for wait in [0, 1500] {
                let pause = std::time::Duration::from_millis(wait);
                cx.background_executor().timer(pause).await;
                let volumes = cx.background_executor().spawn(async { list() }).await;
                let _ = weak.update(cx, |this, cx| {
                    this.volumes = volumes;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn eject(&mut self, path: &Path, w: &mut Window, cx: &mut Context<Self>) {
        let Some(volume) = self.volumes.iter().find(|volume| volume.path == path) else {
            return;
        };
        if self.busy || self.converter.running() {
            self.message = Some(tr!("Wait for the current operation").into());
            cx.notify();
            return;
        }
        let name = volume.name.clone();
        self.message = Some(tr!("Ejecting “{}”…", name));
        let path = path.to_owned();
        let task = cx.background_executor().spawn(eject(path.clone()));
        cx.spawn_in(w, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                match result {
                    Ok(()) => {
                        this.volumes.retain(|volume| volume.path != path);
                        this.leave(&path, w, cx);
                        this.message = Some(tr!("“{}” can be unplugged", name));
                    }
                    // The system only says that it did not work.
                    Err(_) => {
                        this.message = Some(tr!(
                            "Could not eject “{}”. Another app may be using it.",
                            name
                        ));
                    }
                }
                this.load_volumes(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Takes tabs out of a disk that is gone.
    fn leave(&mut self, volume: &Path, w: &mut Window, cx: &mut Context<Self>) {
        let home = self.home.clone();
        for i in 0..self.tabs.len() {
            if !self.tabs[i].tab.path.starts_with(volume) {
                continue;
            }
            if i == self.active {
                self.navigate(home.clone(), w, cx);
            } else {
                let tab = &mut self.tabs[i].tab;
                tab.path = home.clone();
                tab.entries.clear();
                tab.visible.clear();
                tab.select([]);
                self.reload_page(i, cx);
            }
        }
    }
}
