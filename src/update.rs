//! The signed channel index is the manifest. Only verified local files reach Velopack.
use anyhow::{Context as _, Result, ensure};
use ring::{digest, signature};
use semver::Version;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering::Relaxed},
    time::Duration,
};
use velopack::{
    UpdateCheck, UpdateManager, UpdateOptions, VelopackAsset, VelopackAssetFeed,
    locator::{LocationContext, auto_locate_app_manifest},
    sources::FileSource,
};

const PUBLIC_KEY: &[u8; 32] = include_bytes!("../assets/update.pub");
const PRODUCT: &str = "dev.whxx.betterfiles";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const CHANNEL: &str = if cfg!(windows) {
    "win-x64"
} else {
    "osx-arm64"
};
const RELEASES: &str = "https://github.com/whoyoux/better-files/releases";

pub struct Ready {
    manager: UpdateManager,
    asset: VelopackAsset,
    package: PathBuf,
}

impl Ready {
    pub fn restart(self, folders: Vec<PathBuf>) -> Result<()> {
        verify_file(&self.package, &self.asset)?;
        self.manager
            .wait_exit_then_apply_updates(&self.asset, false, true, folders)?;
        Ok(())
    }
}

fn verify_file(path: &Path, asset: &VelopackAsset) -> Result<()> {
    ensure!(
        fs::symlink_metadata(path)?.is_file(),
        "Expected a regular package"
    );
    let mut file = fs::File::open(path)?;
    ensure!(file.metadata()?.len() == asset.Size, "Wrong package length");
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let actual = hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<String>();
    ensure!(
        actual == asset.SHA256.to_ascii_uppercase(),
        "Package checksum mismatch"
    );
    Ok(())
}

fn authenticate(bytes: &[u8], sig: &[u8], key: &[u8]) -> Result<VelopackAsset> {
    signature::UnparsedPublicKey::new(&signature::ED25519, key)
        .verify(bytes, sig)
        .map_err(|_| anyhow::anyhow!("Untrusted channel index"))?;
    let feed: VelopackAssetFeed = serde_json::from_slice(bytes)?;
    ensure!(feed.Assets.len() == 1, "Expected one full release");
    let asset = feed.Assets.into_iter().next().context("Missing release")?;
    let version = Version::parse(&asset.Version)?;
    ensure!(
        version.pre.is_empty() && version.build.is_empty(),
        "Not a stable update"
    );
    ensure!(
        asset.PackageId == PRODUCT
            && asset.Type == "Full"
            && asset.FileName == format!("{PRODUCT}-{version}-{CHANNEL}-full.nupkg"),
        "Wrong product or platform"
    );
    ensure!(
        (1..=512 * 1024 * 1024).contains(&asset.Size) && asset.SHA256.len() == 64,
        "Invalid package details"
    );
    Ok(asset)
}

/// Gets the package into the folder, going on where an earlier run of the app stopped.
fn download(url: &str, folder: &Path, asset: &VelopackAsset, percent: &AtomicU32) -> Result<()> {
    let path = folder.join(&asset.FileName);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    // Another open copy of the app may be writing the same file.
    file.try_lock()?;
    let mut have = file.metadata()?.len();
    if have > asset.Size {
        file.set_len(0)?;
        have = 0;
    }
    if have < asset.Size {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            // Long enough for a slow connection. What arrived until then is kept.
            .timeout_global(Some(Duration::from_secs(3600)))
            .build()
            .into();
        let mut response = agent
            .get(url)
            .header("Range", format!("bytes={have}-"))
            .call()?;
        if response.status() != 206 {
            file.set_len(0)?;
            have = 0;
        }
        let mut body = response.body_mut().as_reader().take(asset.Size - have);
        let mut buffer = [0; 65536];
        loop {
            percent.store((have * 100 / asset.Size) as u32, Relaxed);
            let n = body.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            file.write_all(&buffer[..n])?;
            have += n as u64;
        }
    }
    let good = verify_file(&path, asset);
    // A complete but wrong file would fail forever. A short one can still grow.
    if good.is_err() && have >= asset.Size {
        fs::remove_file(&path)?;
    }
    good
}

/// Downloads a newer version if there is one. The percentage stays at `IDLE` until then.
pub fn check(percent: &AtomicU32) -> Result<Option<Ready>> {
    let result = prepare(percent);
    percent.store(IDLE, Relaxed);
    result
}

/// Nothing is being downloaded.
pub const IDLE: u32 = u32::MAX;

fn prepare(percent: &AtomicU32) -> Result<Option<Ready>> {
    let Ok(locator) = auto_locate_app_manifest(LocationContext::FromCurrentExe) else {
        return Ok(None);
    };
    ensure!(
        locator.get_manifest_id() == PRODUCT
            && locator.get_manifest_channel() == CHANNEL
            && locator.get_manifest_version() == Version::parse(VERSION)?,
        "Unexpected installation"
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into();
    let index = format!("releases.{CHANNEL}.json");
    let fetch = |name: &str| -> Result<Vec<u8>> {
        Ok(agent
            .get(format!("{RELEASES}/latest/download/{name}"))
            .call()?
            .body_mut()
            .with_config()
            .limit(65536)
            .read_to_vec()?)
    };
    let bytes = fetch(&index)?;
    let asset = authenticate(&bytes, &fetch(&format!("{index}.sig"))?, PUBLIC_KEY)?;
    if Version::parse(&asset.Version)? <= locator.get_manifest_version() {
        return Ok(None);
    }
    let package = locator.get_packages_dir().join(&asset.FileName);
    let ready = verify_file(&package, &asset).is_ok();
    // Velopack skips existing packages, even if a previous download was damaged.
    if !ready && fs::symlink_metadata(&package).is_ok() {
        fs::remove_file(&package)?;
    }
    let folder = directories::ProjectDirs::from("dev", "whxx", "betterfiles")
        .context("No cache folder")?
        .cache_dir()
        .join("update");
    fs::create_dir_all(&folder)?;
    for old in fs::read_dir(&folder)? {
        let old = old?;
        if old.file_name() != asset.FileName.as_str() {
            fs::remove_file(old.path())?;
        }
    }
    fs::write(folder.join(index), bytes)?;
    if !ready {
        let url = format!("{RELEASES}/download/v{}/{}", asset.Version, asset.FileName);
        download(&url, &folder, &asset, percent)?;
    }
    let manager = UpdateManager::new(
        FileSource::new(&folder),
        Some(UpdateOptions {
            ExplicitChannel: Some(CHANNEL.into()),
            AllowVersionDowngrade: false,
            MaximumDeltasBeforeFallback: -1,
        }),
        None,
    )?;
    let UpdateCheck::UpdateAvailable(info) = manager.check_for_updates()? else {
        return Ok(None);
    };
    ensure!(
        !info.IsDowngrade
            && info.DeltasToTarget.is_empty()
            && info.TargetFullRelease.FileName == asset.FileName,
        "Unexpected package selection"
    );
    manager.download_updates(&info, None)?;
    verify_file(&package, &asset)?;
    // Velopack has its own copy now.
    let _ = fs::remove_file(folder.join(&asset.FileName));
    Ok(Some(Ready {
        manager,
        asset,
        package,
    }))
}

#[test]
fn rejects_modified_feed_and_corrupt_package() -> Result<()> {
    use signature::{Ed25519KeyPair, KeyPair};
    let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let index = serde_json::to_vec(&serde_json::json!({"Assets":[{
        "PackageId":PRODUCT,"Type":"Full","Version":"1.0.0","Size":3,
        "FileName":format!("{PRODUCT}-1.0.0-{CHANNEL}-full.nupkg"),
        "SHA256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    }]}))?;
    let sig = pair.sign(&index);
    let key = pair.public_key().as_ref();
    let asset = authenticate(&index, sig.as_ref(), key)?;
    assert!(authenticate(&index, sig.as_ref(), PUBLIC_KEY).is_err());
    assert!(authenticate(&index[1..], sig.as_ref(), key).is_err());
    let file = tempfile::NamedTempFile::new()?;
    fs::write(file.path(), "abc")?;
    verify_file(file.path(), &asset)?;
    fs::write(file.path(), "abd")?;
    assert!(verify_file(file.path(), &asset).is_err());
    Ok(())
}
