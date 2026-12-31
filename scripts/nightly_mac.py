#!/usr/bin/env python3
"""Local Apple Silicon nightly. Run from a dedicated detached build worktree."""
import argparse
import ctypes
import fcntl
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile

REPO = "asheptunov/spiteroom"
LIVE = Path("/Applications/Spiteroom.app")
STATE = Path.home() / "Library/Application Support/SpiteroomNightly"


def require(ok, why):
    if not ok:
        raise RuntimeError(why)


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def version(value):
    require(re.fullmatch(r"\d+\.\d+\.\d+", value), "unknown app version")
    return tuple(map(int, value.split(".")))


def formats(sha):
    store = run("git", "show", sha + ":crates/rpe-catalog/src/store.rs")
    def constant(key):
        match = re.search(rf"^pub const {key}: i32 = (\d+);", store, re.M)
        require(match, "unknown catalog compatibility")
        return int(match[1])
    return constant("SCHEMA_VERSION"), constant("MAX_READABLE_SCHEMA")


def verified_main():
    remote = run("git", "remote", "get-url", "origin")
    require(remote.removesuffix(".git") in (
        "https://github.com/" + REPO, "git@github.com:" + REPO), "wrong origin")
    run("git", "fetch", "origin", "main")
    sha = run("git", "rev-parse", "FETCH_HEAD")
    require(sha == run("git", "rev-parse", "origin/main"), "main moved")
    data = json.loads(run("gh", "api",
        f"repos/{REPO}/actions/workflows/ci.yml/runs?branch=main&event=push&head_sha={sha}&per_page=1"))
    runs = data["workflow_runs"]
    require(runs and runs[0]["head_sha"] == sha and runs[0]["conclusion"] == "success",
            f"waiting for successful push CI on main {sha}")
    return sha


def inspect(app):
    require(app.is_dir() and not app.is_symlink(), "expected a real app directory")
    run("codesign", "--verify", "--strict", "--deep", app)
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    require(info["CFBundleIdentifier"] == "io.github.asheptunov.Spiteroom" and
            info["CFBundleExecutable"] in ("Spiteroom", "rpe-gui"), "unexpected app")
    exe = app / "Contents/MacOS" / info["CFBundleExecutable"]
    markers = set(re.findall(rb"rpe-git-sha:([a-f0-9]{40})", exe.read_bytes()))
    require(len(markers) == 1, "missing or ambiguous build SHA")
    sha = markers.pop().decode()
    require(info.get("SpiteroomNightlySHA", sha) == sha, "plist SHA mismatch")
    return sha, info["CFBundleShortVersionString"], info.get("SpiteroomNightlySHA")


def build(app, sha, ver):
    require(not os.environ.get("RPE_OFFICIAL_TAG"), "official tag in environment")
    subprocess.run(["cargo", "build", "--locked", "--release", "-p", "rpe-gui",
                    "-p", "rpe-agent"], check=True)
    target = Path(json.loads(run("cargo", "metadata", "--no-deps", "--format-version",
                                 "1"))["target_directory"]) / "release"
    mac = app / "Contents/MacOS"
    resources = app / "Contents/Resources"
    mac.mkdir(parents=True)
    resources.mkdir()
    for src, dst in (("rpe-gui", "Spiteroom"), ("rpe-mcp", "rpe-mcp")):
        require(run("lipo", "-archs", target / src) == "arm64", "expected arm64")
        shutil.copy2(target / src, mac / dst)
    # Seed a private cache. The packaging helper verifies both pinned digests.
    cache = STATE / "models"
    cache.mkdir(exist_ok=True)
    for name in ("scunet_color_real_psnr.onnx", "scunet_color_real_psnr.onnx.data"):
        src = LIVE / "Contents/Resources" / name
        if src.is_file() and not (cache / name).exists():
            shutil.copyfile(src, cache / name)
    run(sys.executable, "scripts/prepare_denoise_bundle.py", "--source", cache,
        "--base-only", resources)
    for name in ("SCUNet-Apache-2.0.txt", "SCUNet-NOTICE.txt"):
        shutil.copyfile(Path("assets/licenses") / name, resources / name)
    shutil.copyfile("assets/brand/Spiteroom.icns", resources / "Spiteroom.icns")
    plist = app / "Contents/Info.plist"
    run(sys.executable, "scripts/brand.py", "--render-plist", "macos/Info.plist",
        "--version", ver, "--out", plist)
    info = plistlib.loads(plist.read_bytes())
    info.update(SpiteroomNightlySHA=sha, SpiteroomNightlyVersion=f"{ver}-nightly+{sha}",
                CFBundleVersion=run("git", "rev-list", "--count", sha))
    plist.write_bytes(plistlib.dumps(info))
    run("codesign", "--force", "--sign", "-", mac / "rpe-mcp")
    run("codesign", "--force", "--sign", "-", app)
    require(inspect(app) == (sha, ver, sha), "wrong staged build")
    with tempfile.TemporaryDirectory() as home:
        result = subprocess.run([mac / "Spiteroom", "--print-keybindings"], timeout=30,
                                env=dict(os.environ, HOME=home, RPE_CONFIG_DIR=home),
                                stdout=subprocess.PIPE, check=True)
        require(result.stdout.strip(), "GUI startup probe failed")


def exchange(a, b):
    # Darwin RENAME_SWAP. No remove/rename fallback or missing-app interval.
    swap = ctypes.CDLL(None, use_errno=True).renamex_np
    if swap(os.fsencode(a), os.fsencode(b), 2):
        raise OSError(ctypes.get_errno(), "atomic app exchange failed")


def idle():
    result = subprocess.run(["pgrep", "-ix", "Spiteroom|rpe-gui|rpe-mcp"],
                            stdout=subprocess.DEVNULL)
    require(result.returncode in (0, 1), "cannot determine running apps")
    return result.returncode == 1


def clean():
    require(run("git", "rev-parse", "--abbrev-ref", "HEAD") == "HEAD" and
            not run("git", "status", "--porcelain"), "need a clean detached worktree")


def nightly(mode, accepted):
    clean()
    old = inspect(LIVE)
    print("installed", *old[:2], flush=True)
    sha = verified_main()
    print("verified main", sha, flush=True)
    run("git", "merge-base", "--is-ancestor", old[0], sha)
    run("git", "merge-base", "--is-ancestor", "HEAD", sha)
    if old[2] == sha:
        print("already current")
        return
    run("git", "switch", "--detach", sha)
    ver = re.search(r'^version = "([\d.]+)"', Path("Cargo.toml").read_text(), re.M)[1]
    require(version(ver) >= version(old[1]), "version downgrade")
    before, after = formats(old[0]), formats(sha)
    print("catalog (base, maximum)", before, "->", after, flush=True)
    require(after[0] >= before[0] and after[1] >= before[1], "reader downgrade")
    if mode == "update":
        require(old[2] and before == after, "first switch or format change needs opt-in")
    if mode == "enable":
        require(accepted == after, "confirm both formats after backing up")
    slot = Path(tempfile.mkdtemp(prefix="swap-", dir=STATE))
    app = slot / LIVE.name
    print("staging", app, flush=True)
    build(app, sha, ver)
    clean()
    require(run("git", "rev-parse", "HEAD") == sha == verified_main(), "main changed")
    if mode == "stage" or not idle():
        print("staged only, rerun after closing Spiteroom and MCP")
        return
    require(inspect(LIVE) == old and inspect(app) == (sha, ver, sha), "app changed")
    require(idle(), "app started, deferred")
    exchange(app, LIVE)
    print("previous bundle retained at", app, flush=True)
    require(inspect(LIVE) == (sha, ver, sha), "post-install verification failed")
    print("installed nightly", sha)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["stage", "enable", "update"])
    parser.add_argument("--backed-up-accept-formats", type=int, nargs=2)
    args = parser.parse_args()
    require(platform.system() == "Darwin" and platform.machine() == "arm64", "Apple Silicon only")
    STATE.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (STATE / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        try:
            nightly(args.mode, tuple(args.backed_up_accept_formats or ()))
        except RuntimeError as error:
            sys.exit(str(error))
