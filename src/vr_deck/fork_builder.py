"""Automatic installer/builder orchestration for Getting Started (WiVRn, WayVR, VRCX-0, deps)."""
from __future__ import annotations

import importlib.resources
import json
import os
import platform
import shutil
import subprocess
import threading
import urllib.request
from pathlib import Path
from typing import Callable, Optional

from .config import AppConfig
from .preflight import apply_rapl_permission_fix, detect_distro_id, detect_gpu_vendor
from .vr_session import write_compact_wivrn_session_sh


def get_bundled_patches(component: str) -> list[Path]:
    """Return sorted .patch files shipped inside vr_deck/assets/patches/<component>."""
    try:
        root = importlib.resources.files("vr_deck").joinpath(f"assets/patches/{component}")
        patches = [Path(str(entry)) for entry in root.iterdir() if str(entry).endswith(".patch")]
        return sorted(patches, key=lambda p: p.name)
    except Exception:
        return []


def get_bundled_wayvr_patches() -> list[Path]:
    return get_bundled_patches("wayvr")


def get_bundled_wivrn_patches() -> list[Path]:
    return get_bundled_patches("wivrn")


def _run_stream(
    cmd: list[str],
    cwd: Optional[Path],
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> int:
    log_cb(f"$ {' '.join(cmd)}")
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


def _clone_or_update(
    url: str,
    branch_or_tag: str,
    dest: Path,
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event],
) -> bool:
    dest.parent.mkdir(parents=True, exist_ok=True)
    if not (dest / ".git").exists():
        rc = _run_stream(
            ["git", "clone", "--depth", "25", "--branch", branch_or_tag, url, str(dest)],
            None,
            log_cb,
            stop_ev,
        )
        return rc == 0
    _run_stream(["git", "am", "--abort"], dest, lambda _m: None, None)
    if _run_stream(["git", "fetch", "--depth", "25", "origin", branch_or_tag], dest, log_cb, stop_ev) != 0:
        return False
    return _run_stream(["git", "checkout", "-B", "main", "FETCH_HEAD"], dest, log_cb, stop_ev) == 0


def _apply_patches(repo_dir: Path, patches: list[Path], log_cb: Callable[[str], None], stop_ev: Optional[threading.Event]) -> bool:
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
            log_cb(f"[error] patch failed: {patch.name}")
            return False
    return True


def install_wayvr(
    mode: str,
    cfg: AppConfig,
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> tuple[bool, str]:
    """Install WayVR: 'patched' (local ~/.local/src/wayvr or upstream + patches) or 'stock'."""
    for tool in ("git", "cargo"):
        if not shutil.which(tool):
            return False, f"Missing build tool: {tool}"

    local_repo = Path.home() / ".local" / "src" / "wayvr"
    if mode == "patched" and (local_repo / "Cargo.toml").exists():
        repo_dir = local_repo
        log_cb(f"[wayvr] building patched local repo {repo_dir}...")
    else:
        repo_dir = Path.home() / ".local" / "src" / ("wayvr-patched" if mode == "patched" else "wayvr-stock")
        if not _clone_or_update("https://github.com/wayvr-org/wayvr.git", "main", repo_dir, log_cb, stop_ev):
            return False, "Failed to clone WayVR upstream"
        if mode == "patched":
            patches = get_bundled_wayvr_patches()
            if not _apply_patches(repo_dir, patches, log_cb, stop_ev):
                return False, "Failed to apply WayVR patches"

    if _run_stream(["cargo", "build", "--release", "--all-features"], repo_dir, log_cb, stop_ev) != 0:
        return False, "WayVR cargo build failed"

    built = repo_dir / "target" / "release" / "wayvr"
    dest = Path(os.path.expanduser(cfg.wayvr_bin))
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_name(dest.name + ".tmp")
    shutil.copy2(built, tmp)
    os.chmod(tmp, 0o755)
    tmp.replace(dest)
    log_cb(f"[wayvr] installed -> {dest}")
    return True, str(dest)


def install_wivrn(
    mode: str,
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> tuple[bool, str]:
    """Install WiVRn: 'patched' (nvenc singlepass + parallel eye encode) or 'stock'."""
    distro = detect_distro_id()
    if mode == "stock":
        if shutil.which("wivrn-server") and shutil.which("wivrn-dashboard"):
            log_cb("[wivrn] system package already installed")
            return True, "wivrn already present"
        if distro == "arch" and shutil.which("yay"):
            rc = _run_stream(["yay", "-S", "--needed", "--noconfirm", "wivrn-server", "wivrn-dashboard"], None, log_cb, stop_ev)
            return (rc == 0), "Installed stock WiVRn via yay" if rc == 0 else "yay failed"
        return False, "Install wivrn-server & wivrn-dashboard via your distro package manager or switch to Patched build."

    for tool in ("git", "cmake", "ninja"):
        if not shutil.which(tool):
            return False, f"Missing build tool: {tool}"

    repo_dir = Path.home() / ".local" / "src" / "wivrn"
    if not (repo_dir / "CMakeLists.txt").exists():
        if not _clone_or_update("https://github.com/WiVRn/WiVRn.git", "v26.11", repo_dir, log_cb, stop_ev):
            return False, "Failed to clone WiVRn"
        patches = get_bundled_wivrn_patches()
        if not _apply_patches(repo_dir, patches, log_cb, stop_ev):
            return False, "Failed to apply WiVRn patches"
    else:
        log_cb(f"[wivrn] using prepared patched repo {repo_dir}")

    gpu_vendor = detect_gpu_vendor()
    nvenc_flag = "ON" if gpu_vendor in ("nvidia", "unknown") else "OFF"
    build_dir = repo_dir / "build"
    prefix = Path.home() / ".local"
    rc = _run_stream(
        [
            "cmake",
            "-B",
            str(build_dir),
            "-G",
            "Ninja",
            "-DCMAKE_BUILD_TYPE=RelWithDebInfo",
            "-DGIT_TAG=v26.11",
            "-DWIVRN_BUILD_CLIENT=OFF",
            "-DWIVRN_BUILD_SERVER=ON",
            "-DWIVRN_BUILD_WIVRNCTL=ON",
            "-DWIVRN_BUILD_DASHBOARD=ON",
            "-DWIVRN_USE_VAAPI=ON",
            "-DWIVRN_USE_X264=ON",
            f"-DWIVRN_USE_NVENC={nvenc_flag}",
            "-DWIVRN_USE_VULKAN_ENCODE=ON",
            "-DWIVRN_FEATURE_SOLARXR=ON",
            f"-DCMAKE_INSTALL_PREFIX={prefix}",
        ],
        repo_dir,
        log_cb,
        stop_ev,
    )
    if rc != 0:
        return False, "WiVRn cmake configure failed"
    if _run_stream(["cmake", "--build", str(build_dir)], repo_dir, log_cb, stop_ev) != 0:
        return False, "WiVRn cmake build failed"
    if _run_stream(["cmake", "--install", str(build_dir)], repo_dir, log_cb, stop_ev) != 0:
        return False, "WiVRn cmake install failed"
    return True, f"Installed patched WiVRn into {prefix}"


def install_vrcx0(
    mode: str,
    cfg: AppConfig,
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> tuple[bool, str]:
    """Install/build VRCX-0 from local src/vrcx-0 (or GitHub) or detect existing binary."""
    if mode == "skip":
        return True, "Skipped VRCX-0"
    if mode == "appimage":
        if cfg.companion_cmd and Path(cfg.companion_cmd).exists():
            log_cb(f"[vrcx-0] using existing {cfg.companion_cmd}")
            return True, cfg.companion_cmd
        found = shutil.which("vrcx-0")
        if found:
            cfg.companion_cmd = found
            return True, found
        return False, "No local VRCX-0 binary/AppImage found"

    src_dir = Path.home() / ".local" / "src" / "vrcx-0"
    if not (src_dir / "package.json").exists():
        if not shutil.which("git"):
            return False, "git not installed"
        if not _clone_or_update("https://github.com/Map1en/VRCX-0.git", "v2.36.0", src_dir, log_cb, stop_ev):
            return False, "Failed to clone VRCX-0"
    for tool in ("npm", "cargo"):
        if not shutil.which(tool):
            return False, f"Missing build tool for VRCX-0: {tool}"

    log_cb(f"[vrcx-0] building from {src_dir}...")
    if not (src_dir / "node_modules").exists():
        if _run_stream(["npm", "ci"], src_dir, log_cb, stop_ev) != 0:
            return False, "VRCX-0 npm ci failed"
    env_cmd = [
        "env",
        "VRCX_0_DISABLE_UPDATE_CHECK=1",
        "VRCX_0_WEBKIT_BUILD_TARGET=safari18.2",
        "npm",
        "run",
        "tauri:build",
        "--",
        "--ci",
        "--no-bundle",
        "--config",
        "src-tauri/tauri.linux.conf.json",
    ]
    if _run_stream(env_cmd, src_dir, log_cb, stop_ev) != 0:
        return False, "VRCX-0 tauri:build failed"

    built = src_dir / "target" / "release" / "vrcx-0"
    if not built.is_file():
        return False, f"Built vrcx-0 binary not found at {built}"
    dest = Path.home() / ".local" / "bin" / "vrcx-0"
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(built, dest)
    os.chmod(dest, 0o755)
    cfg.companion_cmd = str(dest)
    return True, str(dest)


def install_slimevr(
    mode: str,
    cfg: AppConfig,
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> tuple[bool, str]:
    """Install SlimeVR Server via official GitHub AppImage, Flatpak, or Arch AUR."""
    if mode == "skip":
        return True, "Skipped SlimeVR"

    if mode == "flatpak":
        if not shutil.which("flatpak"):
            return False, "flatpak is not installed"
        rc = _run_stream(
            ["flatpak", "install", "-y", "flathub", "dev.slimevr.SlimeVR"],
            None,
            log_cb,
            stop_ev,
        )
        if rc != 0:
            return False, f"flatpak install failed (exit {rc})"
        cfg.slimevr_cmd = "flatpak run dev.slimevr.SlimeVR"
        return True, cfg.slimevr_cmd

    if mode == "aur":
        for helper in ("yay", "paru"):
            if shutil.which(helper):
                rc = _run_stream([helper, "-S", "--needed", "--noconfirm", "slimevr-bin"], None, log_cb, stop_ev)
                if rc == 0:
                    cfg.slimevr_cmd = shutil.which("slimevr") or "slimevr-bin"
                    return True, cfg.slimevr_cmd
                return False, f"{helper} install slimevr-bin failed (exit {rc})"
        return False, "No AUR helper (yay/paru) found; choose AppImage or Flatpak instead."

    arch = platform.machine().lower()
    asset_name = "SlimeVR-aarch64.AppImage" if arch in ("aarch64", "arm64") else "SlimeVR-amd64.AppImage"
    api_url = "https://api.github.com/repos/SlimeVR/SlimeVR-Server/releases/latest"
    log_cb(f"[slimevr] checking latest release ({asset_name})...")
    try:
        req = urllib.request.Request(api_url, headers={"User-Agent": "vr-deck"})
        with urllib.request.urlopen(req, timeout=15) as resp:
            release = json.load(resp)
        dl_url = next(
            (a["browser_download_url"] for a in release.get("assets", []) if a.get("name") == asset_name),
            None,
        )
        if not dl_url:
            return False, f"Asset {asset_name} not found in latest SlimeVR release"
        dest = Path.home() / ".local" / "bin" / "slimevr"
        dest.parent.mkdir(parents=True, exist_ok=True)
        tmp = dest.with_name("slimevr.tmp")
        log_cb(f"[slimevr] downloading {dl_url}...")
        dl_req = urllib.request.Request(dl_url, headers={"User-Agent": "vr-deck"})
        with urllib.request.urlopen(dl_req, timeout=120) as src, tmp.open("wb") as dst:
            total = int(src.headers.get("Content-Length") or 0)
            read_bytes = 0
            last_pct = -1
            while True:
                if stop_ev is not None and stop_ev.is_set():
                    tmp.unlink(missing_ok=True)
                    return False, "Download cancelled"
                chunk = src.read(262144)
                if not chunk:
                    break
                dst.write(chunk)
                read_bytes += len(chunk)
                if total > 0:
                    pct = int(read_bytes * 100 / total)
                    if pct // 10 != last_pct // 10:
                        last_pct = pct
                        log_cb(f"[slimevr] downloaded {pct}% ({read_bytes // (1024 * 1024)} MB)")
        os.chmod(tmp, 0o755)
        tmp.replace(dest)

        app_dir = Path.home() / ".local" / "share" / "applications"
        app_dir.mkdir(parents=True, exist_ok=True)
        desktop = app_dir / "slimevr.desktop"
        desktop.write_text(
            "[Desktop Entry]\n"
            "Type=Application\n"
            "Name=SlimeVR\n"
            "Comment=SlimeVR Full-Body Tracking Server\n"
            f"Exec={dest}\n"
            "Terminal=false\n"
            "Categories=Game;Utility;\n",
            encoding="utf-8",
        )
        cfg.slimevr_cmd = str(dest)
        log_cb(f"[slimevr] installed AppImage -> {dest}")
        return True, str(dest)
    except Exception as exc:
        return False, f"SlimeVR download failed: {exc}"


def run_auto_setup(
    cfg: AppConfig,
    *,
    do_wivrn: bool,
    do_wayvr: bool,
    do_vrcx: bool,
    do_slimevr: bool = False,
    do_rapl: bool,
    do_hook: bool,
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> tuple[bool, str]:
    """Execute the Getting Started one-click setup plan cleanly in sequence."""
    if do_rapl:
        ok, msg = apply_rapl_permission_fix()
        log_cb(f"[rapl] {msg}")
        if not ok:
            return False, msg

    if do_wivrn:
        ok, msg = install_wivrn(cfg.wivrn_build_mode, log_cb, stop_ev)
        if not ok:
            return False, msg

    if do_wayvr:
        ok, msg = install_wayvr(cfg.wayvr_build_mode, cfg, log_cb, stop_ev)
        if not ok:
            return False, msg

    if do_vrcx and cfg.vrcx_mode != "skip":
        ok, msg = install_vrcx0(cfg.vrcx_mode, cfg, log_cb, stop_ev)
        if not ok:
            return False, msg

    if do_slimevr and cfg.slimevr_mode != "skip":
        ok, msg = install_slimevr(cfg.slimevr_mode, cfg, log_cb, stop_ev)
        if not ok:
            return False, msg

    if do_hook:
        ok, msg = write_compact_wivrn_session_sh(cfg)
        log_cb(f"[hook] {msg}")
        if not ok:
            return False, msg

    return True, "Completed"
