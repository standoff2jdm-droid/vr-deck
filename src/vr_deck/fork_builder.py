"""Build and install custom/forked WayVR and WiVRn binaries directly from vr-deck."""
from __future__ import annotations

import importlib.resources
import os
import shutil
import subprocess
import threading
from pathlib import Path
from typing import Callable, Optional

from .config import AppConfig


def get_bundled_wayvr_patches() -> list[Path]:
    """Return sorted .patch files shipped inside vr_deck/assets/patches/wayvr."""
    try:
        root = importlib.resources.files("vr_deck").joinpath("assets/patches/wayvr")
        patches = [Path(str(entry)) for entry in root.iterdir() if str(entry).endswith(".patch")]
        return sorted(patches, key=lambda p: p.name)
    except Exception:
        return []


def _run_stream(
    cmd: list[str],
    cwd: Optional[Path],
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> int:
    log_cb(f"$ {' '.join(cmd)}" + (f"  (in {cwd})" if cwd else ""))
    proc = subprocess.Popen(
        cmd,
        cwd=str(cwd) if cwd else None,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        bufsize=1,
    )
    assert proc.stdout is not None
    for line in proc.stdout:
        log_cb(line.rstrip("\r\n"))
        if stop_ev is not None and stop_ev.is_set():
            proc.terminate()
            proc.wait(timeout=5)
            return -1
    return proc.wait()


def resolve_wayvr_repo_dir(cfg: AppConfig) -> tuple[str, Path]:
    """Resolve effective build mode ('local' | 'upstream_patched' | 'custom_fork') and target checkout dir."""
    mode = cfg.wayvr_source_mode
    local_dir = Path(os.path.expanduser(cfg.wayvr_local_dir))
    if mode == "auto":
        if (local_dir / ".git").exists():
            return "local", local_dir
        return "upstream_patched", Path.home() / ".local" / "src" / "wayvr-vr-deck"
    if mode == "local":
        return "local", local_dir
    if mode == "custom_fork":
        return "custom_fork", Path.home() / ".local" / "src" / "wayvr-fork"
    return "upstream_patched", Path.home() / ".local" / "src" / "wayvr-vr-deck"


def build_and_install_wayvr(
    cfg: AppConfig,
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> tuple[bool, str]:
    """Clone/update WayVR, apply patches if configured, build release binary, and install to wayvr_bin."""
    for tool in ("git", "cargo"):
        if not shutil.which(tool):
            return False, f"Required build tool '{tool}' is not installed."

    mode, repo_dir = resolve_wayvr_repo_dir(cfg)
    dest_bin = Path(os.path.expanduser(cfg.wayvr_bin))
    repo_dir.parent.mkdir(parents=True, exist_ok=True)

    if mode != "local":
        url = cfg.wayvr_repo_url.strip() or "https://github.com/wlx-team/wayvr.git"
        branch = cfg.wayvr_branch.strip() or "main"
        if not (repo_dir / ".git").exists():
            rc = _run_stream(
                ["git", "clone", "--branch", branch, url, str(repo_dir)],
                None,
                log_cb,
                stop_ev,
            )
            if rc != 0:
                return False, f"git clone failed (exit {rc})"
        else:
            _run_stream(["git", "am", "--abort"], repo_dir, lambda _m: None, None)
            rc = _run_stream(["git", "fetch", "origin", branch], repo_dir, log_cb, stop_ev)
            if rc != 0:
                return False, f"git fetch failed (exit {rc})"
            rc = _run_stream(["git", "checkout", "-B", branch, f"origin/{branch}"], repo_dir, log_cb, stop_ev)
            if rc != 0:
                return False, f"git checkout failed (exit {rc})"

        if mode == "upstream_patched":
            patches = get_bundled_wayvr_patches()
            if not patches:
                return False, "No bundled WayVR patches found inside vr-deck assets."
            for patch in patches:
                rc = _run_stream(
                    [
                        "git",
                        "-c",
                        "user.name=vr-deck",
                        "-c",
                        "user.email=vr-deck@users.noreply.github.com",
                        "am",
                        "--3way",
                        str(patch),
                    ],
                    repo_dir,
                    log_cb,
                    stop_ev,
                )
                if rc != 0:
                    _run_stream(["git", "am", "--abort"], repo_dir, lambda _m: None, None)
                    return False, f"Failed applying patch {patch.name} (exit {rc})"
    elif not (repo_dir / "Cargo.toml").exists():
        return False, f"Local WayVR repo not found at {repo_dir}"

    rc = _run_stream(["cargo", "build", "--release", "--all-features"], repo_dir, log_cb, stop_ev)
    if rc != 0:
        return False, f"cargo build failed (exit {rc})"

    built_bin = repo_dir / "target" / "release" / "wayvr"
    if not built_bin.is_file():
        return False, f"Expected compiled binary missing: {built_bin}"

    dest_bin.parent.mkdir(parents=True, exist_ok=True)
    tmp_bin = dest_bin.with_name(dest_bin.name + ".tmp")
    shutil.copy2(built_bin, tmp_bin)
    os.chmod(tmp_bin, 0o755)
    tmp_bin.replace(dest_bin)

    ver = subprocess.run([str(dest_bin), "-V"], capture_output=True, text=True, check=False).stdout.strip()
    log_cb(f"[wayvr] installed {ver or dest_bin} -> {dest_bin}")
    return True, f"Installed {ver or 'wayvr'} to {dest_bin}"


def build_wivrn_from_fork(
    cfg: AppConfig,
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
    install_prefix: Optional[Path] = None,
) -> tuple[bool, str]:
    """Clone/update a WiVRn repo/fork and build wivrn-server + wivrn-dashboard with CMake + Ninja."""
    for tool in ("git", "cmake", "ninja"):
        if not shutil.which(tool):
            return False, f"Required build tool '{tool}' is not installed."

    url = cfg.wivrn_repo_url.strip() or "https://github.com/WiVRn/WiVRn.git"
    branch = cfg.wivrn_branch.strip() or "master"
    repo_dir = Path(os.path.expanduser(cfg.wivrn_local_dir))
    prefix = install_prefix or (Path.home() / ".local")
    repo_dir.parent.mkdir(parents=True, exist_ok=True)

    if not (repo_dir / ".git").exists():
        rc = _run_stream(
            ["git", "clone", "--recursive", "--branch", branch, url, str(repo_dir)],
            None,
            log_cb,
            stop_ev,
        )
        if rc != 0:
            return False, f"git clone failed (exit {rc})"
    else:
        rc = _run_stream(["git", "fetch", "origin", branch], repo_dir, log_cb, stop_ev)
        if rc == 0:
            rc = _run_stream(["git", "submodule", "update", "--init", "--recursive"], repo_dir, log_cb, stop_ev)
        if rc != 0:
            return False, f"git update failed (exit {rc})"

    build_dir = repo_dir / "build"
    rc = _run_stream(
        [
            "cmake",
            "-B",
            str(build_dir),
            "-G",
            "Ninja",
            "-DCMAKE_BUILD_TYPE=Release",
            "-DWIVRN_BUILD_CLIENT=OFF",
            "-DWIVRN_BUILD_SERVER=ON",
            "-DWIVRN_BUILD_DASHBOARD=ON",
            f"-DCMAKE_INSTALL_PREFIX={prefix}",
        ],
        repo_dir,
        log_cb,
        stop_ev,
    )
    if rc != 0:
        return False, f"cmake configure failed (exit {rc})"

    rc = _run_stream(["cmake", "--build", str(build_dir)], repo_dir, log_cb, stop_ev)
    if rc != 0:
        return False, f"cmake build failed (exit {rc})"

    rc = _run_stream(["cmake", "--install", str(build_dir)], repo_dir, log_cb, stop_ev)
    if rc != 0:
        return False, f"cmake install failed (exit {rc})"

    return True, f"Built & installed WiVRn into {prefix}"
