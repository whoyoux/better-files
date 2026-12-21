#!/usr/bin/env python3
"""Verify native builds and sign the two update indexes on the release runner."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import zipfile

PRODUCT = "dev.whxx.betterfiles"
DIST = Path("dist")
VERSION = re.search(r'^version = "(\d+\.\d+\.\d+)"$', Path("Cargo.toml").read_text(), re.M)[1]
OPENSSL = os.getenv("OPENSSL", "openssl")


def run(*args):
    return subprocess.check_output(args)


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def verify_feed(folder, channel):
    index = folder / f"releases.{channel}.json"
    assets = json.loads(index.read_bytes())["Assets"]
    require(len(assets) == 1, "Expected one full package per platform")
    item = assets[0]
    name = f"{PRODUCT}-{VERSION}-{channel}-full.nupkg"
    require(item["Type"] == "Full" and item["FileName"] == name and
            item["PackageId"] == PRODUCT and item["Version"] == VERSION,
            f"Wrong release identity for {channel}")
    package = folder / name
    require(not package.is_symlink() and package.stat().st_size == item["Size"]
            and 0 < item["Size"] <= 512 * 1024**2, "Invalid package size")
    require(hashlib.sha256(package.read_bytes()).hexdigest() == item["SHA256"].lower(),
            f"Corrupt package for {channel}")
    return index, package


def verify_mac(package, app):
    # Compare every file in the update with the extracted, signed application.
    run("codesign", "--verify", "--strict", "--deep", app)
    with zipfile.ZipFile(package) as archive:
        contents = {entry.filename for entry in archive.infolist()
                    if entry.filename.startswith("lib/app/") and not entry.is_dir()}
        for path in (app / "Contents").rglob("*"):
            if path.is_dir():
                continue
            name = "lib/app/" + path.relative_to(app).as_posix()
            if path.is_symlink():
                name += ".__symlink"
                data = os.readlink(path).encode()
            else:
                data = path.read_bytes()
            require(archive.read(name) == data, f"Update differs from app at {name}")
            contents.remove(name)
        require(not contents, "Unexpected files in the macOS update")


def sign(index, key):
    public = run(OPENSSL, "pkey", "-in", key, "-pubout", "-outform", "DER")
    require(public[-32:] == Path("assets/update.pub").read_bytes(),
            "Signing key does not match the public key in the application")
    signature = index.with_name(index.name + ".sig")
    run(OPENSSL, "pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", index, "-out", signature)
    with tempfile.NamedTemporaryFile() as pub:
        pub.write(public)
        pub.flush()
        run(OPENSSL, "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER",
            "-inkey", pub.name, "-in", index, "-sigfile", signature)
    return signature


def verify_windows(folder):
    index, package = verify_feed(folder, "win-x64")
    setup = folder / f"{PRODUCT}-win-x64-Setup.exe"
    require(setup.is_file() and not setup.is_symlink(), "Missing Windows installer")
    with setup.open("rb") as installer:
        require(installer.read(2) == b"MZ", "Invalid Windows installer")
        installer.seek(-package.stat().st_size, os.SEEK_END)
        require(installer.read() == package.read_bytes(), "Installer and update package differ")
    return index


def assemble():
    secret = os.environ.pop("BF_UPDATE_SIGNING_KEY", "")
    require(secret, "Missing update signing key")
    mac, package = verify_feed(DIST, "osx-arm64")
    win = verify_windows(DIST)
    archive = DIST / f"Better-Files-{VERSION}-arm64.zip"
    with tempfile.TemporaryDirectory() as temp:
        run("ditto", "-x", "-k", archive, temp)
        app = Path(temp) / "Better Files.app"
        verify_mac(package, app)
        run("xcrun", "stapler", "validate", app)
        run("spctl", "--assess", "--type", "execute", app)
    with tempfile.NamedTemporaryFile() as key:
        key.write(secret.encode())
        key.flush()
        for index in (mac, win):
            sign(index, key.name)
    print("Verified both installers and signed both update indexes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--assemble", action="store_true", help="Verify and sign dist on the release runner")
    modes.add_argument("--windows", type=Path, help="Verify an existing Windows artifact directory")
    args = parser.parse_args()
    if args.assemble:
        assemble()
    else:
        _, package = verify_feed(DIST, "osx-arm64")
        verify_mac(package, DIST / "Better Files.app")
        print("Verified local macOS package")
        if args.windows:
            verify_windows(args.windows)
            print("Verified Windows package")
