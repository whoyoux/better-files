//! The signed channel index is the manifest. Only verified local files reach Velopack.
use anyhow::{Context as _, Result, ensure};
use ring::{digest, signature};
use semver::Version;
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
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

pub fn check() -> Result<Option<Ready>> {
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
        .timeout_global(Some(Duration::from_secs(180)))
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
    let temp = tempfile::tempdir()?;
    fs::write(temp.path().join(index), bytes)?;
    let path = temp.path().join(&asset.FileName);
    let mut response = agent
        .get(format!(
            "{RELEASES}/download/v{}/{}",
            asset.Version, asset.FileName
        ))
        .call()?;
    io::copy(
        &mut response.body_mut().as_reader().take(asset.Size + 1),
        &mut fs::File::create(&path)?,
    )?;
    verify_file(&path, &asset)?;
    let manager = UpdateManager::new(
        FileSource::new(temp.path()),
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
    let package = locator.get_packages_dir().join(&asset.FileName);
    // Velopack skips existing packages, even if a previous download was damaged.
    if fs::symlink_metadata(&package).is_ok() && verify_file(&package, &asset).is_err() {
        fs::remove_file(&package)?;
    }
    manager.download_updates(&info, None)?;
    verify_file(&package, &asset)?;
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
