#!/usr/bin/env python3
"""Verify both native builds and assemble a draft GitHub Release on the signing Mac."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import zipfile

REPO = "whoyoux/better-files"
PRODUCT = "dev.whxx.betterfiles"
DIST = Path("dist")
VERSION = re.search(r'^version = "(\d+\.\d+\.\d+)"$', Path("Cargo.toml").read_text(), re.M)[1]
TAG = "v" + VERSION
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


def draft():
    require(not run("git", "status", "--porcelain"), "Use a clean checkout")
    head = run("git", "rev-parse", "HEAD").decode().strip()
    require(run("git", "rev-parse", TAG + "^{commit}").decode().strip() == head,
            "Check out the release tag")
    runs = json.loads(run("gh", "run", "list", "-R", REPO, "--workflow", "check.yml",
                          "--event", "push", "--commit", head, "--json",
                          "databaseId,headBranch,conclusion"))
    tagged = [r for r in runs if r["headBranch"] == TAG]
    require(tagged and tagged[0]["conclusion"] == "success", "Wait for green tag builds")
    key = Path(os.getenv("UPDATE_KEY", "~/.config/whxx/better-files/update.pem")).expanduser()
    require(key.is_file() and not key.stat().st_mode & 0o077, "Expected a private signing key")
    run("bash", "scripts/macos.sh", "--release")
    with tempfile.TemporaryDirectory() as temp:
        staging = Path(temp)
        run("gh", "run", "download", str(tagged[0]["databaseId"]), "-R", REPO,
            "-n", "windows-x64", "-D", staging)
        archive = DIST / f"Better-Files-{VERSION}-arm64.zip"
        setup = staging / f"{PRODUCT}-win-x64-Setup.exe"
        require(setup.is_file() and not setup.is_symlink(), "Missing Windows installer")
        files = [archive, setup]
        for folder, channel in [(DIST, "osx-arm64"), (staging, "win-x64")]:
            index, package = verify_feed(folder, channel)
            if channel == "osx-arm64":
                verify_mac(package, DIST / "Better Files.app")
            files.extend([index, package])
        for index in [f for f in files if f.suffix == ".json"]:
            files.append(sign(index, key))
        notes = (f"macOS Apple Silicon: {archive.name} (Developer ID, notarized).\n\n"
                 f"Windows x64: {setup.name} (unsigned, SmartScreen may warn).\n\n"
                 "Other assets are for automatic updates.")
        print(run("gh", "release", "create", TAG, "-R", REPO, "--draft", "--verify-tag",
                  "--title", f"Better Files {VERSION}", "--notes", notes, *files).decode())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--draft", action="store_true", help="Build and upload a draft from a green tag")
    parser.add_argument("--windows", type=Path, help="Verify an existing Windows artifact directory")
    args = parser.parse_args()
    if args.draft:
        draft()
    else:
        _, package = verify_feed(DIST, "osx-arm64")
        verify_mac(package, DIST / "Better Files.app")
        print("Verified local macOS package")
        if args.windows:
            verify_feed(args.windows, "win-x64")
            print("Verified Windows package")
