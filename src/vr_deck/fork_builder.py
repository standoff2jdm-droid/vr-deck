"""Automatic installer/builder orchestration for Getting Started (WiVRn, WayVR, VRCX-0, deps)."""
from __future__ import annotations

import importlib.resources
import json
import os
import platform
import re
import shutil
import subprocess
import threading
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path, PurePosixPath
from typing import Callable, Optional

from .config import AppConfig
from .preflight import _pkg_hint, apply_rapl_permission_fix, detect_distro_id, detect_gpu_vendor
from .vr_session import write_compact_wivrn_session_sh

# (check_kind, probe_key, arch_pkg, debian_pkg)
_WIVRN_BUILD_DEPS: tuple[tuple[str, str, str, str], ...] = (
    ("tool", "git", "git", "git"),
    ("tool", "cmake", "cmake", "cmake"),
    ("tool", "ninja", "ninja", "ninja-build"),
    ("tool", "pkg-config", "pkgconf", "pkg-config"),
    ("tool", "glslangValidator", "glslang", "glslang-tools"),
    ("tool", "gdbus-codegen", "glib2-devel", "libglib2.0-dev-bin"),
    ("tool", "msgfmt", "gettext", "gettext"),
    ("tool", "adb", "android-tools", "adb"),
    ("path", "/usr/include/vulkan/vulkan.h", "vulkan-headers", "libvulkan-dev"),
    ("pc", "vulkan", "vulkan-icd-loader", "libvulkan-dev"),
    ("pc", "openssl", "openssl", "libssl-dev"),
    ("pc", "libavcodec", "ffmpeg", "libavcodec-dev"),
    ("pc", "libdrm", "libdrm", "libdrm-dev"),
    ("pc", "x264", "x264", "libx264-dev"),
    ("pc", "avahi-client", "avahi", "libavahi-client-dev"),
    ("pc", "avahi-glib", "avahi", "libavahi-glib-dev"),
    ("pc", "libnotify", "libnotify", "libnotify-dev"),
    ("pc", "librsvg-2.0", "librsvg", "librsvg2-dev"),
    ("pc", "libarchive", "libarchive", "libarchive-dev"),
    ("pc", "libpng", "libpng", "libpng-dev"),
    ("pc", "libpipewire-0.3", "libpipewire", "libpipewire-0.3-dev"),
    ("pc", "libsystemd", "systemd-libs", "libsystemd-dev"),
    ("pc", "hidapi-libusb", "hidapi", "libhidapi-dev"),
    ("pc", "libusb-1.0", "libusb", "libusb-1.0-0-dev"),
    ("pc", "libva", "libva", "libva-dev"),
    ("pc", "xcb-randr", "libxcb", "libxcb-randr0-dev"),
    ("pc", "x11-xcb", "libx11", "libx11-xcb-dev"),
    ("pc", "egl", "libglvnd", "libegl-dev"),
    ("path", "/usr/include/boost/version.hpp", "boost", "libboost-all-dev"),
    ("path", "/usr/include/eigen3/Eigen/Core", "eigen", "libeigen3-dev"),
    ("path", "/usr/include/nlohmann/json.hpp", "nlohmann-json", "nlohmann-json3-dev"),
    ("path", "/usr/include/CLI/CLI.hpp", "cli11", "libcli11-dev"),
    ("cmake", "ECM", "extra-cmake-modules", "extra-cmake-modules"),
    ("cmake", "QCoro6", "qcoro", "qcoro-qt6-dev"),
    ("cmake", "KF6Kirigami", "kirigami", "libkirigami-dev"),
    ("cmake", "KF6I18n", "ki18n", "libkf6i18n-dev"),
    ("cmake", "KF6CoreAddons", "kcoreaddons", "libkf6coreaddons-dev"),
    ("cmake", "KF6QQC2DesktopStyle", "qqc2-desktop-style", "libkf6qqc2desktopstyle-dev"),
    ("cmake", "KF6IconThemes", "kiconthemes", "libkf6iconthemes-dev"),
    ("cmake", "Qt6Core", "qt6-base", "qt6-base-dev"),
    ("cmake", "Qt6QuickControls2", "qt6-declarative", "qt6-declarative-dev"),
    ("qml", "org/kde/kirigamiaddons/formcard/qmldir", "kirigami-addons", "qml6-module-org-kde-kirigamiaddons-formcard"),
)

_WAYVR_BUILD_DEPS: tuple[tuple[str, str, str, str], ...] = (
    ("tool", "git", "git", "git"),
    ("tool", "cargo", "rust", "cargo"),
    ("tool", "clang", "clang", "clang"),
    ("tool", "cmake", "cmake", "cmake"),
    ("tool", "pkg-config", "pkgconf", "pkg-config"),
    ("tool", "glslc", "shaderc", "glslc"),
    ("path", "/usr/include/vulkan/vulkan.h", "vulkan-headers", "libvulkan-dev"),
    ("pc", "xkbcommon", "libxkbcommon", "libxkbcommon-dev"),
    ("pc", "xkbcommon-x11", "libxkbcommon-x11", "libxkbcommon-x11-dev"),
    ("pc", "libpipewire-0.3", "libpipewire", "libpipewire-0.3-dev"),
    ("pc", "dbus-1", "dbus", "libdbus-1-dev"),
    ("pc", "openxr", "openxr", "libopenxr-dev"),
    ("pc", "openvr", "openvr", "libopenvr-dev"),
    ("pc", "dav1d", "dav1d", "libdav1d-dev"),
    ("pc", "alsa", "alsa-lib", "libasound2-dev"),
    ("pc", "fontconfig", "fontconfig", "libfontconfig-dev"),
    ("pc", "libinput", "libinput", "libinput-dev"),
    ("pc", "libudev", "systemd-libs", "libudev-dev"),
    ("pc", "xrandr", "libxrandr", "libxrandr-dev"),
    ("pc", "xcb", "libxcb", "libxcb-glx0-dev"),
    ("pc", "x11", "libx11", "libx11-dev"),
    ("pc", "xext", "libxext", "libxext-dev"),
    ("pc", "wayland-client", "wayland", "libwayland-dev"),
    ("pc", "egl", "libglvnd", "libegl-dev"),
    ("tool", "xwayland-satellite", "xwayland-satellite", "xwayland-satellite"),
)

_VRCX0_BUILD_DEPS: tuple[tuple[str, str, str, str], ...] = (
    ("tool", "git", "git", "git"),
    ("tool", "node", "nodejs", "nodejs"),
    ("tool", "npm", "npm", "npm"),
    ("tool", "cargo", "rust", "cargo"),
    ("tool", "clang", "clang", "clang"),
    ("pc", "webkit2gtk-4.1", "webkit2gtk-4.1", "libwebkit2gtk-4.1-dev"),
    ("pc", "gtk+-3.0", "gtk3", "libgtk-3-dev"),
    ("pc", "ayatana-appindicator3-0.1", "libayatana-appindicator", "libayatana-appindicator3-dev"),
    ("pc", "librsvg-2.0", "librsvg", "librsvg2-dev"),
    ("pc", "openssl", "openssl", "libssl-dev"),
)

_BUILD_DEPS_BY_COMPONENT = {
    "wivrn": _WIVRN_BUILD_DEPS,
    "wayvr": _WAYVR_BUILD_DEPS,
    "vrcx0": _VRCX0_BUILD_DEPS,
}

# Arch package name -> Fedora package name (only where they differ).
# Fedora covers Bazzite/Nobara/Ultramarine through ID_LIKE=fedora.
_FEDORA_PKG_OVERRIDES: dict[str, str] = {
    "ninja": "ninja-build",
    "pkgconf": "pkgconf-pkg-config",
    "vulkan-icd-loader": "vulkan-loader-devel",
    "openssl": "openssl-devel",
    "ffmpeg": "ffmpeg-free-devel",
    "libdrm": "libdrm-devel",
    "x264": "x264-devel",
    "avahi": "avahi-devel",
    "libnotify": "libnotify-devel",
    "librsvg": "librsvg2-devel",
    "libarchive": "libarchive-devel",
    "libpng": "libpng-devel",
    "libpipewire": "pipewire-devel",
    "systemd-libs": "systemd-devel",
    "hidapi": "hidapi-devel",
    "libusb": "libusbx-devel",
    "libva": "libva-devel",
    "libxcb": "libxcb-devel",
    "libx11": "libX11-devel",
    "libglvnd": "mesa-libEGL-devel",
    "boost": "boost-devel",
    "eigen": "eigen3-devel",
    "nlohmann-json": "nlohmann-json-devel",
    "cli11": "cli11-devel",
    "qcoro": "qcoro-qt6-devel",
    "kirigami": "kf6-kirigami-devel",
    "ki18n": "kf6-ki18n-devel",
    "kcoreaddons": "kf6-kcoreaddons-devel",
    "qqc2-desktop-style": "kf6-qqc2-desktop-style",
    "kiconthemes": "kf6-kiconthemes-devel",
    "qt6-base": "qt6-qtbase-devel",
    "qt6-declarative": "qt6-qtdeclarative-devel",
    "kirigami-addons": "kf6-kirigami-addons",
    "rust": "rust",
    "clang": "clang",
    "shaderc": "glslc",
    "libxkbcommon": "libxkbcommon-devel",
    "libxkbcommon-x11": "libxkbcommon-x11-devel",
    "dbus": "dbus-devel",
    "openxr": "openxr-devel",
    "openvr": "openvr-devel",
    "dav1d": "dav1d-devel",
    "alsa-lib": "alsa-lib-devel",
    "fontconfig": "fontconfig-devel",
    "libinput": "libinput-devel",
    "libxrandr": "libXrandr-devel",
    "libxext": "libXext-devel",
    "wayland": "wayland-devel",
    "nodejs": "nodejs",
    "npm": "npm",
    "webkit2gtk-4.1": "webkit2gtk4.1-devel",
    "android-tools": "android-tools",
    "gtk3": "gtk3-devel",
    "libayatana-appindicator": "libayatana-appindicator-gtk3-devel",
}


def is_immutable_distro() -> bool:
    """True on rpm-ostree/bootc systems (Bazzite, Silverblue, Kinoite...)."""
    return Path("/run/ostree-booted").exists()


def build_deps_supported(distro: Optional[str] = None) -> bool:
    """Whether we know the package names for this distribution."""
    return (distro or detect_distro_id()) in ("arch", "debian", "fedora")


def _pkg_for_distro(distro: str, arch_pkg: str, deb_pkg: str) -> str:
    if distro == "arch":
        return arch_pkg
    if distro == "debian":
        return deb_pkg
    return _FEDORA_PKG_OVERRIDES.get(arch_pkg, arch_pkg)


def _pkg_config_exists(mod: str) -> bool:
    if not shutil.which("pkg-config"):
        return False
    proc = subprocess.run(["pkg-config", "--exists", mod], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
    return proc.returncode == 0


def _cmake_pkg_present(name: str) -> bool:
    roots = (
        "/usr/lib/cmake",
        "/usr/lib64/cmake",
        "/usr/share/cmake",
        "/usr/share",
        "/usr/lib/x86_64-linux-gnu/cmake",
        "/usr/lib/aarch64-linux-gnu/cmake",
    )
    return any(Path(r, name).exists() for r in roots)


def _qml_mod_present(rel_path: str) -> bool:
    roots = (
        "/usr/lib/qt6/qml",
        "/usr/lib64/qt6/qml",
        "/usr/lib/x86_64-linux-gnu/qt6/qml",
        "/usr/lib/aarch64-linux-gnu/qt6/qml",
    )
    return any(Path(r, rel_path).exists() for r in roots)


def _dep_present(kind: str, key: str) -> bool:
    if kind == "tool":
        return shutil.which(key) is not None
    if kind == "path":
        return Path(key).exists()
    if kind == "pc":
        return _pkg_config_exists(key)
    if kind == "cmake":
        return _cmake_pkg_present(key)
    if kind == "qml":
        return _qml_mod_present(key)
    return True


def find_missing_build_deps(components: str | tuple[str, ...], distro: Optional[str] = None) -> tuple[list[str], str]:
    """Return (missing_packages, install_command_hint) for 'wivrn', 'wayvr', or both."""
    dist = distro or detect_distro_id()
    if not build_deps_supported(dist) or os.environ.get("CMAKE_PREFIX_PATH"):
        return [], ""
    names = (components,) if isinstance(components, str) else components
    missing: list[str] = []
    for name in names:
        table = _BUILD_DEPS_BY_COMPONENT.get(name, ())
        for kind, key, arch_pkg, deb_pkg in table:
            if not _dep_present(kind, key):
                pkg = _pkg_for_distro(dist, arch_pkg, deb_pkg)
                if pkg not in missing:
                    missing.append(pkg)
    if not missing:
        return [], ""
    joined = " ".join(missing)
    hint = _pkg_hint(dist, joined, joined, joined)
    if dist == "fedora" and is_immutable_distro():
        hint = f"sudo rpm-ostree install {joined} && sudo systemctl reboot"
    return missing, hint


def install_build_deps(
    components: str | tuple[str, ...],
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> tuple[bool, str]:
    """Install missing build packages with the distro package manager (via pkexec)."""
    dist = detect_distro_id()
    missing, hint = find_missing_build_deps(components, dist)
    if not missing:
        if not build_deps_supported(dist):
            return True, "Automatic package checks are not available on this distribution; see the README for build packages."
        return True, "All build dependencies are already installed."
    if is_immutable_distro():
        return False, f"Immutable system detected. Install the packages, then reboot:\n{hint}"
    if not build_deps_supported(dist):
        return False, f"Automatic installation is not available on {dist}. Install manually:\n{hint}"
    if not shutil.which("pkexec"):
        return False, f"pkexec is not installed. Run this command manually:\n{hint}"
    if dist == "arch":
        cmd = ["pkexec", "pacman", "-S", "--needed", "--noconfirm", *missing]
    elif dist == "debian":
        cmd = [
            "pkexec",
            "env",
            "DEBIAN_FRONTEND=noninteractive",
            "apt-get",
            "install",
            "-y",
            "--no-install-recommends",
            *missing,
        ]
    else:
        cmd = ["pkexec", "dnf", "install", "-y", *missing]

    log_cb(f"[deps] installing {len(missing)} package(s): {' '.join(missing)}")
    tail: list[str] = []
    rc = _run_stream(cmd, None, log_cb, stop_ev, tail=tail)
    if rc != 0:
        return False, (
            f"Package installation failed (exit {rc}).{_tail_hint(tail)}\n"
            f"Run this command manually:\n{hint}"
        )
    remaining, _ = find_missing_build_deps(components, dist)
    if remaining:
        return False, f"Still missing after installation: {', '.join(remaining)}"
    return True, "Build dependencies installed."


def _require_build_deps(components: tuple[str, ...], log_cb: Callable[[str], None]) -> tuple[bool, str]:
    missing, hint = find_missing_build_deps(components)
    if not missing:
        return True, ""
    label = "+".join(components)
    log_cb(f"[deps] missing {label} build packages: {', '.join(missing)}")
    log_cb(f"[deps] install command: {hint}")
    return False, f"Missing build packages ({', '.join(missing)}). Run:\n{hint}"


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
    tail: Optional[list[str]] = None,
) -> int:
    log_cb(f"$ {' '.join(cmd)}")
    env = dict(os.environ)
    env.setdefault("CARGO_NET_GIT_FETCH_WITH_CLI", "true")
    env.setdefault("GIT_TERMINAL_PROMPT", "0")
    env.setdefault("CMAKE_POLICY_VERSION_MINIMUM", "3.5")
    if Path("/usr/lib/libshaderc_combined.a").exists() or Path("/usr/lib/libshaderc_shared.so").exists():
        env.setdefault("SHADERC_LIB_DIR", "/usr/lib")
    try:
        proc = subprocess.Popen(
            cmd,
            cwd=str(cwd) if cwd else None,
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            bufsize=1,
        )
    except OSError as exc:
        msg = f"cannot execute {cmd[0]}: {exc}"
        log_cb(f"[error] {msg}")
        if tail is not None:
            tail.append(msg)
        return 127
    assert proc.stdout is not None
    for line in proc.stdout:
        clean = line.rstrip("\r\n")
        log_cb(clean)
        if tail is not None:
            tail.append(clean)
            if len(tail) > 60:
                del tail[: len(tail) - 60]
        if stop_ev is not None and stop_ev.is_set():
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=2)
            return -1
    return proc.wait()


def _tail_hint(tail: Optional[list[str]], lines: int = 8) -> str:
    """Format the last build lines so GUI errors show the real cause."""
    if not tail:
        return ""
    picked = [ln for ln in tail[-lines:] if ln.strip()]
    if not picked:
        return ""
    return "\nLast output:\n  " + "\n  ".join(picked)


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


def _ensure_rust_toolchain(
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> tuple[bool, str]:
    """Ensure cargo is runnable, initializing `rustup default stable` when rustup has no default."""
    if not shutil.which("cargo"):
        return False, "Missing build tool: cargo (install rust or rustup)"
    probe = subprocess.run(["cargo", "--version"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
    if probe.returncode == 0:
        return True, ""
    if shutil.which("rustup"):
        log_cb("[rust] no default toolchain configured; running: rustup default stable")
        if _run_stream(["rustup", "default", "stable"], None, log_cb, stop_ev) == 0:
            probe2 = subprocess.run(["cargo", "--version"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
            if probe2.returncode == 0:
                return True, ""
        return False, "Failed to initialize rustup toolchain (run: rustup default stable)"
    return False, "cargo is present but not runnable (run: rustup default stable)"


def install_wayvr(
    mode: str,
    cfg: AppConfig,
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> tuple[bool, str]:
    """Install WayVR: 'patched' (local ~/.local/src/wayvr or upstream + patches) or 'stock'."""
    ok_deps, msg_deps = _require_build_deps(("wayvr",), log_cb)
    if not ok_deps:
        return False, msg_deps
    if not shutil.which("git"):
        return False, "Missing build tool: git"
    ok_rust, msg_rust = _ensure_rust_toolchain(log_cb, stop_ev)
    if not ok_rust:
        return False, msg_rust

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

    log_cb("[wayvr] Cargo fetching & compiling (first build fetches ~530 MB ValveSoftware/openvr.git; wait a few minutes)...")
    tail: list[str] = []
    if _run_stream(["cargo", "build", "--release", "--all-features"], repo_dir, log_cb, stop_ev, tail=tail) != 0:
        return False, "WayVR cargo build failed." + _tail_hint(tail)

    built = repo_dir / "target" / "release" / "wayvr"
    if not built.is_file():
        return False, f"WayVR build finished but the binary is missing at {built}"
    dest = Path(os.path.expanduser(cfg.wayvr_bin))
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_name(dest.name + ".tmp")
    try:
        shutil.copy2(built, tmp)
        os.chmod(tmp, 0o755)
        tmp.replace(dest)
    except OSError as exc:
        return False, f"Cannot install WayVR to {dest}: {exc}"
    log_cb(f"[wayvr] installed -> {dest}")
    return True, str(dest)


def _ensure_wivrn_openxr_runtime() -> str:
    """Ensure ~/.config/openxr/1/active_runtime.json points to WiVRn's OpenXR manifest."""
    candidates = [
        Path.home() / ".local" / "share" / "openxr" / "1" / "openxr_wivrn.json",
        Path("/usr/share/openxr/1/openxr_wivrn.json"),
    ]
    target = next((p for p in candidates if p.is_file()), None)
    if target is None:
        return ""
    active = Path.home() / ".config" / "openxr" / "1" / "active_runtime.json"
    active.parent.mkdir(parents=True, exist_ok=True)
    if active.is_symlink() or active.exists():
        try:
            if active.resolve() == target.resolve():
                return ""
        except OSError:
            pass
        active.unlink(missing_ok=True)
    active.symlink_to(target)
    return f"Linked {active} -> {target}"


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

    ok_deps, msg_deps = _require_build_deps(("wivrn",), log_cb)
    if not ok_deps:
        return False, msg_deps
    for tool in ("git", "cmake", "ninja"):
        if not shutil.which(tool):
            return False, f"Missing build tool: {tool}"

    repo_dir = Path.home() / ".local" / "src" / "wivrn"
    patched_marker = repo_dir / ".vr-deck-patched"
    if not (repo_dir / "CMakeLists.txt").exists() or not patched_marker.exists():
        if not _clone_or_update("https://github.com/WiVRn/WiVRn.git", "v26.11", repo_dir, log_cb, stop_ev):
            return False, "Failed to clone WiVRn"
        patches = get_bundled_wivrn_patches()
        if not _apply_patches(repo_dir, patches, log_cb, stop_ev):
            return False, "Failed to apply WiVRn patches"
        patched_marker.write_text("ok\n", encoding="utf-8")
    else:
        log_cb(f"[wivrn] using prepared patched repo {repo_dir}")

    gpu_vendor = detect_gpu_vendor()
    nvenc_flag = "ON" if gpu_vendor in ("nvidia", "unknown") else "OFF"
    build_dir = repo_dir / "build"
    if (build_dir / "CMakeCache.txt").exists() and not (build_dir / "build.ninja").exists():
        (build_dir / "CMakeCache.txt").unlink(missing_ok=True)
        shutil.rmtree(build_dir / "CMakeFiles", ignore_errors=True)
    prefix = Path.home() / ".local"
    tail: list[str] = []
    ovr_compat = (
        f"{Path.home() / '.local' / 'share' / 'xrizer'}:"
        "/opt/xrizer:/usr/local/lib/OpenComposite:/usr/lib/OpenComposite:"
        "/opt/OpenComposite:/opt/opencomposite:/opt/VapoR:/usr/local/lib/VapoR"
    )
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
            f"-DOVR_COMPAT_SEARCH_PATH={ovr_compat}",
            f"-DCMAKE_INSTALL_PREFIX={prefix}",
        ],
        repo_dir,
        log_cb,
        stop_ev,
        tail=tail,
    )
    if rc != 0:
        return False, "WiVRn cmake configure failed." + _tail_hint(tail)
    tail = []
    if _run_stream(["cmake", "--build", str(build_dir)], repo_dir, log_cb, stop_ev, tail=tail) != 0:
        return False, "WiVRn cmake build failed." + _tail_hint(tail)
    tail = []
    if _run_stream(["cmake", "--install", str(build_dir)], repo_dir, log_cb, stop_ev, tail=tail) != 0:
        return False, "WiVRn cmake install failed." + _tail_hint(tail)
    linked = _ensure_wivrn_openxr_runtime()
    if linked:
        log_cb(f"[openxr] {linked}")
    return True, f"Installed patched WiVRn into {prefix}"


def find_aur_helper() -> Optional[str]:
    """Return the first installed Arch AUR helper (yay, paru, etc.), or None."""
    for helper in ("yay", "paru", "trizen", "pikaur", "aura"):
        if shutil.which(helper):
            return helper
    return None


def check_aur_package(pkg_name: str = "vrcx-0-bin") -> tuple[bool, str]:
    """Check whether an AUR package exists via the official AUR RPC v5 API."""
    url = f"https://aur.archlinux.org/rpc/v5/info?arg[]={urllib.parse.quote(pkg_name)}"
    try:
        with urllib.request.urlopen(url, timeout=6.0) as resp:
            data = json.loads(resp.read().decode("utf-8", "replace"))
        results = data.get("results") or []
        if data.get("resultcount", 0) > 0 and results:
            ver = str(results[0].get("Version") or "")
            return True, ver or "available"
        return False, f"AUR package '{pkg_name}' not found"
    except Exception as exc:
        return False, f"AUR check failed for '{pkg_name}': {exc}"


def _download_github_asset(
    repo: str,
    asset_match: Callable[[str], bool],
    dest: Path,
    tag_label: str,
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> tuple[bool, str]:
    """Download a matching release asset from GitHub Releases to `dest` atomically."""
    api_url = f"https://api.github.com/repos/{repo}/releases/latest"
    log_cb(f"[{tag_label}] checking latest GitHub release...")
    try:
        req = urllib.request.Request(api_url, headers={"User-Agent": "vr-deck"})
        with urllib.request.urlopen(req, timeout=15) as resp:
            release = json.load(resp)
        dl_url = next(
            (a["browser_download_url"] for a in release.get("assets", []) if asset_match(str(a.get("name") or ""))),
            None,
        )
        if not dl_url:
            return False, f"Matching asset not found in latest {repo} release"
        dest.parent.mkdir(parents=True, exist_ok=True)
        tmp = dest.with_name(f"{dest.name}.tmp")
        log_cb(f"[{tag_label}] downloading {dl_url}...")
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
                        log_cb(f"[{tag_label}] downloaded {pct}% ({read_bytes // (1024 * 1024)} MB)")
        os.chmod(tmp, 0o755)
        tmp.replace(dest)
        return True, str(dest)
    except Exception as exc:
        return False, f"{tag_label} download failed: {exc}"


def install_vrcx0(
    mode: str,
    cfg: AppConfig,
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> tuple[bool, str]:
    """Install VRCX-0 from AUR (vrcx-0-bin), AppImage (auto-download), or build from source."""
    if mode == "skip":
        return True, "Skipped VRCX-0"
    if mode == "aur":
        if detect_distro_id() != "arch":
            return False, "AUR package vrcx-0-bin is only supported on Arch-based distros"
        helper = find_aur_helper()
        if not helper:
            return False, "No AUR helper (yay/paru) found"
        ok_aur, aur_info = check_aur_package("vrcx-0-bin")
        if not ok_aur:
            return False, aur_info
        log_cb(f"[vrcx-0] installing vrcx-0-bin ({aur_info}) via {helper}...")
        rc = _run_stream([helper, "-S", "--needed", "--noconfirm", "vrcx-0-bin"], None, log_cb, stop_ev)
        if rc != 0:
            return False, f"{helper} failed to install vrcx-0-bin (exit {rc})"
        cfg.companion_cmd = shutil.which("vrcx-0") or "vrcx-0"
        return True, cfg.companion_cmd
    if mode == "appimage":
        if cfg.companion_cmd.strip():
            first_tok = os.path.expanduser(cfg.companion_cmd.strip().split()[0])
            if Path(first_tok).is_file() or shutil.which(first_tok):
                log_cb(f"[vrcx-0] using existing {cfg.companion_cmd}")
                return True, cfg.companion_cmd
        found = shutil.which("vrcx-0")
        if found:
            cfg.companion_cmd = found
            return True, found
        dest = Path.home() / ".local" / "bin" / "vrcx-0"
        arch = platform.machine().lower()
        arch_tag = "aarch64" if arch in ("aarch64", "arm64") else "x86_64"
        ok_dl, res_dl = _download_github_asset(
            "Map1en/VRCX-0",
            lambda n: n.endswith(".AppImage") and arch_tag in n,
            dest,
            "vrcx-0",
            log_cb,
            stop_ev,
        )
        if not ok_dl:
            return False, res_dl
        app_dir = Path.home() / ".local" / "share" / "applications"
        app_dir.mkdir(parents=True, exist_ok=True)
        (app_dir / "vrcx-0.desktop").write_text(
            "[Desktop Entry]\n"
            "Type=Application\n"
            "Name=VRCX-0\n"
            "Comment=VRChat Companion (Tauri)\n"
            f"Exec={dest}\n"
            "Terminal=false\n"
            "Categories=Game;Utility;\n",
            encoding="utf-8",
        )
        cfg.companion_cmd = str(dest)
        return True, str(dest)

    ok_deps, msg_deps = _require_build_deps(("vrcx0",), log_cb)
    if not ok_deps:
        return False, msg_deps
    src_dir = Path.home() / ".local" / "src" / "vrcx-0"
    if not (src_dir / "package.json").exists():
        if not shutil.which("git"):
            return False, "git not installed"
        if not _clone_or_update("https://github.com/Map1en/VRCX-0.git", "v2.36.0", src_dir, log_cb, stop_ev):
            return False, "Failed to clone VRCX-0"
    if not shutil.which("npm"):
        return False, "Missing build tool for VRCX-0: npm"
    ok_rust, msg_rust = _ensure_rust_toolchain(log_cb, stop_ev)
    if not ok_rust:
        return False, msg_rust

    log_cb(f"[vrcx-0] building from {src_dir} (Cargo compiles silently for 1-2 min after generate-third-party-licenses.ts)...")
    tail: list[str] = []
    if not (src_dir / "node_modules").exists():
        if _run_stream(["npm", "ci"], src_dir, log_cb, stop_ev, tail=tail) != 0:
            return False, "VRCX-0 npm ci failed." + _tail_hint(tail)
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
    tail = []
    if _run_stream(env_cmd, src_dir, log_cb, stop_ev, tail=tail) != 0:
        return False, "VRCX-0 tauri:build failed." + _tail_hint(tail)

    built = src_dir / "target" / "release" / "vrcx-0"
    if not built.is_file():
        return False, f"Built vrcx-0 binary not found at {built}"
    dest = Path.home() / ".local" / "bin" / "vrcx-0"
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp_dest = dest.with_name("vrcx-0.tmp")
    try:
        shutil.copy2(built, tmp_dest)
        os.chmod(tmp_dest, 0o755)
        tmp_dest.replace(dest)
    except OSError as exc:
        tmp_dest.unlink(missing_ok=True)
        return False, f"Cannot install VRCX-0 to {dest}: {exc}"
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


def _find_installed_xrizer() -> Optional[Path]:
    for candidate in (
        Path("/opt/xrizer"),
        Path("/usr/lib/xrizer"),
        Path.home() / ".local" / "share" / "xrizer",
    ):
        if (candidate / "bin" / "linux64" / "vrclient.so").is_file():
            return candidate
    return None


def register_openvr_runtime(runtime_dir: Path, openvr_dir: Optional[Path] = None) -> Path:
    """Register runtime_dir as the primary OpenVR runtime in openvrpaths.vrpath."""
    cfg_dir = openvr_dir or (Path(os.environ.get("XDG_CONFIG_HOME") or (Path.home() / ".config")) / "openvr")
    cfg_dir.mkdir(parents=True, exist_ok=True)
    vrpath = cfg_dir / "openvrpaths.vrpath"

    data: dict[str, object] = {}
    if vrpath.is_file():
        try:
            loaded = json.loads(vrpath.read_text(encoding="utf-8"))
            if isinstance(loaded, dict):
                data = loaded
        except Exception:
            data = {}

    steam_dir = Path.home() / ".local" / "share" / "Steam"
    data.setdefault("config", [str(steam_dir / "config")])
    data.setdefault("external_drivers", None)
    data.setdefault("jsonid", "vrpathreg")
    data.setdefault("log", [str(steam_dir / "logs")])
    data["version"] = 1
    data["runtime"] = [str(runtime_dir)]

    vrpath.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    return vrpath


def install_xrizer(
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
) -> tuple[bool, str]:
    """Install Supreeeme/xrizer into ~/.local/share/xrizer and register openvrpaths.vrpath."""
    existing = _find_installed_xrizer()
    if existing is not None:
        vrpath = register_openvr_runtime(existing)
        log_cb(f"[xrizer] already installed at {existing}; registered in {vrpath}")
        return True, str(existing)

    api_url = "https://api.github.com/repos/Supreeeme/xrizer/releases/latest"
    log_cb("[xrizer] checking latest Supreeeme/xrizer release...")
    try:
        req = urllib.request.Request(api_url, headers={"User-Agent": "vr-deck"})
        with urllib.request.urlopen(req, timeout=15) as resp:
            release = json.load(resp)
        dl_url = next(
            (
                a["browser_download_url"]
                for a in release.get("assets", [])
                if a.get("name", "").startswith("xrizer-") and a.get("name", "").endswith(".zip")
            ),
            None,
        )
        if not dl_url:
            return False, "No xrizer-*.zip asset found in latest Supreeeme/xrizer release"

        dest = Path.home() / ".local" / "share" / "xrizer"
        tmp_zip = dest.parent / "xrizer.zip.tmp"
        dest.parent.mkdir(parents=True, exist_ok=True)
        log_cb(f"[xrizer] downloading {dl_url}...")
        dl_req = urllib.request.Request(dl_url, headers={"User-Agent": "vr-deck"})
        with urllib.request.urlopen(dl_req, timeout=120) as src, tmp_zip.open("wb") as dst:
            while True:
                if stop_ev is not None and stop_ev.is_set():
                    tmp_zip.unlink(missing_ok=True)
                    return False, "Download cancelled"
                chunk = src.read(262144)
                if not chunk:
                    break
                dst.write(chunk)

        if dest.exists():
            shutil.rmtree(dest)
        dest.mkdir(parents=True, exist_ok=True)
        dest_resolved = dest.resolve()
        with zipfile.ZipFile(tmp_zip) as zf:
            for info in zf.infolist():
                parts = PurePosixPath(info.filename).parts
                if len(parts) <= 1 or ".." in parts:
                    continue
                rel = Path(*parts[1:])
                target = (dest / rel).resolve()
                if dest_resolved not in target.parents and target != dest_resolved:
                    continue
                if info.is_dir():
                    target.mkdir(parents=True, exist_ok=True)
                else:
                    target.parent.mkdir(parents=True, exist_ok=True)
                    with zf.open(info) as src_f, target.open("wb") as dst_f:
                        shutil.copyfileobj(src_f, dst_f)
        tmp_zip.unlink(missing_ok=True)

        vrpath = register_openvr_runtime(dest)
        log_cb(f"[xrizer] installed -> {dest} (registered in {vrpath})")
        return True, str(dest)
    except Exception as exc:
        return False, f"xrizer install failed: {exc}"


def set_vrchat_launch_options_in_vdf(
    text: str,
    required_env: str = "PRESSURE_VESSEL_IMPORT_OPENXR_1_RUNTIMES=1",
) -> tuple[str, bool]:
    """Ensure VRChat (AppID 438100) has required_env + %command% in a Steam localconfig.vdf."""
    search_start = 0
    search_end = len(text)
    apps_match = re.search(r'^([ \t]*)"apps"\s*\n\1\{', text, flags=re.MULTILINE)
    if apps_match:
        apps_indent = apps_match.group(1)
        apps_close = re.search(rf"^{re.escape(apps_indent)}\}}", text[apps_match.end():], flags=re.MULTILINE)
        if apps_close:
            search_start = apps_match.end()
            search_end = apps_match.end() + apps_close.start()

    app_match = re.search(r'^([ \t]*)"438100"\s*\n\1\{', text[search_start:search_end], flags=re.MULTILINE)
    if not app_match:
        return text, False

    indent = app_match.group(1)
    inner_indent = indent + "\t"
    block_start = search_start + app_match.end()
    close_match = re.search(rf"^{re.escape(indent)}\}}", text[block_start:search_end], flags=re.MULTILINE)
    if not close_match:
        return text, False

    block_end = block_start + close_match.start()
    block = text[block_start:block_end]

    launch_re = re.compile(r'^([ \t]*)"LaunchOptions"[ \t]+"((?:[^"\\]|\\.)*)"', flags=re.MULTILINE)
    launch_match = launch_re.search(block)
    if launch_match:
        existing = launch_match.group(2).strip()
        if required_env in existing:
            return text, False
        if "%command%" in existing:
            updated_val = f"{required_env} {existing}"
        elif existing:
            updated_val = f"{required_env} %command% {existing}"
        else:
            updated_val = f"{required_env} %command%"
        new_block = (
            block[:launch_match.start(2)]
            + updated_val
            + block[launch_match.end(2):]
        )
    else:
        insert_line = f'\n{inner_indent}"LaunchOptions"\t\t"{required_env} %command%"'
        new_block = block.rstrip("\n") + insert_line + "\n"

    return text[:block_start] + new_block + text[block_end:], True


def configure_vrchat_steam_launch_options(log_cb: Callable[[str], None]) -> tuple[bool, str]:
    """Set VRChat (438100) LaunchOptions in Steam localconfig.vdf for WiVRn/xrizer."""
    steam_userdata = Path.home() / ".local" / "share" / "Steam" / "userdata"
    vdf_files = sorted(steam_userdata.glob("*/config/localconfig.vdf"))
    if not vdf_files:
        log_cb("[vrchat] Steam localconfig.vdf not found; skipping LaunchOptions")
        return True, "localconfig.vdf not found"

    updated_any = False
    for vdf in vdf_files:
        try:
            raw = vdf.read_text(encoding="utf-8", errors="replace")
            new_text, changed = set_vrchat_launch_options_in_vdf(raw)
            if changed:
                vdf.write_text(new_text, encoding="utf-8")
                updated_any = True
                log_cb(f"[vrchat] updated LaunchOptions in {vdf}")
        except Exception as exc:
            log_cb(f"[vrchat] warning: could not update {vdf}: {exc}")

    if updated_any:
        return True, "VRChat LaunchOptions updated (restart Steam if running)"
    log_cb("[vrchat] LaunchOptions already configured or AppID 438100 not present")
    return True, "LaunchOptions unchanged"


def run_auto_setup(
    cfg: AppConfig,
    *,
    do_wivrn: bool,
    do_wayvr: bool,
    do_vrcx: bool,
    do_slimevr: bool = False,
    do_rapl: bool,
    do_hook: bool,
    do_xrizer: bool = True,
    do_vrchat_launch: bool = True,
    log_cb: Callable[[str], None],
    stop_ev: Optional[threading.Event] = None,
    auto_install_deps: bool = False,
) -> tuple[bool, str]:
    """Execute the Getting Started one-click setup plan cleanly in sequence."""
    needed_builds: list[str] = []
    if do_wivrn and cfg.wivrn_build_mode == "patched":
        needed_builds.append("wivrn")
    if do_wayvr:
        needed_builds.append("wayvr")
    if do_vrcx and cfg.vrcx_mode not in ("skip", "appimage", "aur"):
        needed_builds.append("vrcx0")
    if needed_builds:
        ok_deps, msg_deps = _require_build_deps(tuple(needed_builds), log_cb)
        if not ok_deps:
            if not auto_install_deps:
                return False, msg_deps
            ok_inst, msg_inst = install_build_deps(tuple(needed_builds), log_cb, stop_ev)
            log_cb(f"[deps] {msg_inst}")
            if not ok_inst:
                return False, msg_inst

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

    if do_xrizer:
        linked = _ensure_wivrn_openxr_runtime()
        if linked:
            log_cb(f"[openxr] {linked}")
        ok, msg = install_xrizer(log_cb, stop_ev)
        if not ok:
            return False, msg

    if do_vrchat_launch:
        ok, msg = configure_vrchat_steam_launch_options(log_cb)
        if not ok:
            return False, msg

    return True, "Completed"
