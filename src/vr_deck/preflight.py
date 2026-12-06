"""System preflight checks and Getting Started remediation actions for vr-deck."""
from __future__ import annotations

import json
import os
import shutil
import subprocess
from dataclasses import dataclass
from pathlib import Path
from typing import Optional

from .config import AppConfig, WIVRN_CONFIG_FILE, xdg_config_home


@dataclass
class CheckResult:
    check_id: str
    title: str
    status: str  # "ok" | "warn" | "error"
    summary: str
    detail: str
    action_id: Optional[str] = None
    action_label: Optional[str] = None
    command_hint: Optional[str] = None


def detect_distro_id() -> str:
    try:
        text = Path("/etc/os-release").read_text(encoding="utf-8")
    except OSError:
        return "linux"
    info: dict[str, str] = {}
    for line in text.splitlines():
        if "=" in line and not line.startswith("#"):
            k, v = line.split("=", 1)
            info[k.strip()] = v.strip().strip('"').lower()
    combined = f"{info.get('ID', '')} {info.get('ID_LIKE', '')}"
    if "arch" in combined or "steamos" in combined:
        return "arch"
    if "fedora" in combined or "rhel" in combined:
        return "fedora"
    if "debian" in combined or "ubuntu" in combined:
        return "debian"
    return info.get("ID", "linux")


def _pkg_hint(distro: str, arch_pkgs: str, fedora_pkgs: str, deb_pkgs: str) -> str:
    if distro == "arch":
        return f"sudo pacman -S --needed {arch_pkgs}"
    if distro == "fedora":
        return f"sudo dnf install {fedora_pkgs}"
    if distro == "debian":
        return f"sudo apt install {deb_pkgs}"
    return f"Install packages: {arch_pkgs}"


def resolve_wayvr_bin(cfg: AppConfig) -> Optional[Path]:
    configured = Path(os.path.expanduser(cfg.wayvr_bin))
    if configured.is_file() and os.access(configured, os.X_OK):
        return configured
    in_path = shutil.which("wayvr")
    return Path(in_path) if in_path else None


def _read_active_openxr_runtime() -> Optional[str]:
    candidates = [
        xdg_config_home() / "openxr" / "1" / "active_runtime.json",
        Path("/etc/xdg/openxr/1/active_runtime.json"),
    ]
    for p in candidates:
        if p.exists():
            try:
                resolved = p.resolve()
                return str(resolved)
            except OSError:
                return str(p)
    return None


def _check_wivrn(distro: str) -> CheckResult:
    srv = shutil.which("wivrn-server")
    dash = shutil.which("wivrn-dashboard")
    runtime = _read_active_openxr_runtime()
    if srv and dash:
        rt_note = f"OpenXR runtime: {runtime}" if runtime else "active_runtime.json not found yet"
        status = "ok" if (not runtime or "wivrn" in runtime.lower()) else "warn"
        return CheckResult(
            check_id="wivrn",
            title="WiVRn Server & Dashboard",
            status=status,
            summary="Installed" + (" (active OpenXR runtime)" if status == "ok" else " (check OpenXR runtime)"),
            detail=f"wivrn-server: {srv}\nwivrn-dashboard: {dash}\n{rt_note}",
            command_hint=None if status == "ok" else "Open wivrn-dashboard once to register WiVRn as active OpenXR runtime.",
        )
    hint = _pkg_hint(distro, "wivrn-server wivrn-dashboard (AUR / Envision)", "wivrn (COPR)", "wivrn")
    return CheckResult(
        check_id="wivrn",
        title="WiVRn Server & Dashboard",
        status="error",
        summary="WiVRn not found in PATH",
        detail="VR streaming requires wivrn-server and wivrn-dashboard.",
        command_hint=hint,
    )


def _check_wayvr(cfg: AppConfig) -> CheckResult:
    wayvr_bin = resolve_wayvr_bin(cfg)
    if wayvr_bin is None:
        return CheckResult(
            check_id="wayvr",
            title="WayVR Overlay (Custom Fork / Patched)",
            status="error",
            summary="WayVR binary not installed",
            detail="WayVR provides desktop screens, keyboard & watch in VR. You can build our patched WayVR directly below.",
            action_id="build_wayvr",
            action_label="Build & Install Patched WayVR",
            command_hint="Switch to 'Forks & Builds' or click Build & Install Patched WayVR",
        )
    try:
        out = subprocess.check_output([str(wayvr_bin), "-V"], text=True, timeout=3).strip()
    except Exception as exc:
        out = f"version probe failed ({exc})"
    is_local_custom = str(wayvr_bin).startswith(str(Path.home() / ".local" / "bin"))
    return CheckResult(
        check_id="wayvr",
        title="WayVR Overlay",
        status="ok" if is_local_custom else "warn",
        summary=f"{out} ({wayvr_bin})",
        detail=(
            "Installed in ~/.local/bin with vr-deck KDE keyboard + overlay freeze patches."
            if is_local_custom
            else "Found system WayVR. For KDE RU keyboard sync & SteamVR-like pose freeze, build the patched fork in 'Forks & Builds'."
        ),
        action_id="build_wayvr",
        action_label="Rebuild / Update Patched WayVR",
    )


def _check_bluetooth(distro: str, cfg: AppConfig) -> CheckResult:
    try:
        import bleak  # noqa: F401
        import cryptography  # noqa: F401
        deps_ok = True
    except ImportError:
        deps_ok = False

    btctl = shutil.which("bluetoothctl")
    powered = False
    bt_detail = "bluetoothctl missing"
    if btctl:
        try:
            proc = subprocess.run(
                [btctl, "show"], capture_output=True, text=True, timeout=3, check=False
            )
            bt_detail = proc.stdout.strip() or proc.stderr.strip() or "No default controller"
            powered = "Powered: yes" in proc.stdout
        except Exception as exc:
            bt_detail = str(exc)

    if deps_ok and powered:
        return CheckResult(
            check_id="bluetooth",
            title="Bluetooth & Mi Band 7 BLE Stack",
            status="ok",
            summary="bleak + cryptography ready, BT adapter powered on",
            detail=bt_detail,
        )
    if not deps_ok:
        return CheckResult(
            check_id="bluetooth",
            title="Bluetooth & Mi Band 7 BLE Stack",
            status="error" if cfg.hr_source == "miband7" else "warn",
            summary="Missing Python BLE libraries (bleak / cryptography)",
            detail="Run pip install bleak cryptography (or use the project venv).",
            command_hint=_pkg_hint(distro, "bluez bluez-utils", "bluez", "bluez") + " && pip install bleak cryptography",
        )
    return CheckResult(
        check_id="bluetooth",
        title="Bluetooth & Mi Band 7 BLE Stack",
        status="warn",
        summary="Bluetooth adapter appears powered off or missing",
        detail=bt_detail,
        command_hint="sudo systemctl enable --now bluetooth && bluetoothctl power on",
    )


def _check_rapl() -> CheckResult:
    rapl = Path("/sys/class/powercap/intel-rapl:0/energy_uj")
    if not rapl.exists():
        return CheckResult(
            check_id="rapl",
            title="CPU Package Power (Intel RAPL)",
            status="warn",
            summary="intel-rapl sysfs interface not present (AMD or unsupported kernel driver)",
            detail="CPU % and temperature will still work; CPU wattage is omitted if RAPL is absent.",
        )
    try:
        with rapl.open("r", encoding="utf-8") as fh:
            fh.read(16)
        return CheckResult(
            check_id="rapl",
            title="CPU Package Power (Intel RAPL)",
            status="ok",
            summary="Readable (/sys/class/powercap/intel-rapl:0/energy_uj)",
            detail="Live CPU package wattage (W) will be shown in VRChat chatbox & telemetry.",
        )
    except PermissionError:
        cmd = (
            "printf 'z /sys/class/powercap/intel-rapl:0/energy_uj 0444 root root -\\n' "
            "| sudo tee /etc/tmpfiles.d/rapl-read.conf && sudo systemd-tmpfiles --create /etc/tmpfiles.d/rapl-read.conf"
        )
        return CheckResult(
            check_id="rapl",
            title="CPU Package Power (Intel RAPL)",
            status="warn",
            summary="Readable only by root (CPU watts hidden)",
            detail="Kernel sets energy_uj mode 0400 by default. Granting read access via systemd-tmpfiles enables CPU watts without running vr-deck as root.",
            action_id="fix_rapl",
            action_label="Grant RAPL Read Access (pkexec)",
            command_hint=cmd,
        )
    except OSError as exc:
        return CheckResult(
            check_id="rapl",
            title="CPU Package Power (Intel RAPL)",
            status="warn",
            summary=f"RAPL check error: {exc}",
            detail=str(exc),
        )


def _check_gpu_and_hmd() -> CheckResult:
    nvml_ok = False
    try:
        import ctypes

        ctypes.CDLL("libnvidia-ml.so.1")
        nvml_ok = True
    except OSError:
        pass

    monado_lib = next(
        (
            p
            for p in ("/usr/lib/wivrn/libmonado_wivrn.so.25", "/usr/lib/wivrn/libmonado_wivrn.so")
            if Path(p).exists()
        ),
        None,
    )
    status = "ok" if (nvml_ok and monado_lib) else "warn"
    summary_parts = [
        "NVML OK" if nvml_ok else "NVML missing",
        f"Monado IPC OK" if monado_lib else "libmonado_wivrn missing",
    ]
    return CheckResult(
        check_id="telemetry_libs",
        title="GPU & Headset Battery Libraries",
        status=status,
        summary=" · ".join(summary_parts),
        detail=f"NVIDIA NVML (libnvidia-ml.so.1): {nvml_ok}\nWiVRn Monado IPC: {monado_lib or 'not found'}",
    )


def _check_wivrn_hook() -> CheckResult:
    if not WIVRN_CONFIG_FILE.is_file():
        return CheckResult(
            check_id="wivrn_hook",
            title="WiVRn Session Auto-Hook",
            status="warn",
            summary="~/.config/wivrn/config.json not found yet",
            detail="Configure WiVRn to invoke `vr-deck session-hook` when your headset connects.",
            action_id="wire_wivrn_hook",
            action_label="Wire WiVRn Autostart Hook",
        )
    try:
        data = json.loads(WIVRN_CONFIG_FILE.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        return CheckResult(
            check_id="wivrn_hook",
            title="WiVRn Session Auto-Hook",
            status="error",
            summary="Invalid wivrn config.json",
            detail=str(exc),
        )
    app = data.get("application")
    joined = " ".join(app) if isinstance(app, list) else str(app or "")
    if "vr-deck" in joined:
        return CheckResult(
            check_id="wivrn_hook",
            title="WiVRn Session Auto-Hook",
            status="ok",
            summary="Wired to vr-deck session-hook",
            detail=f"Current application hook: {joined}",
        )
    return CheckResult(
        check_id="wivrn_hook",
        title="WiVRn Session Auto-Hook",
        status="warn",
        summary=f"Currently points to: {joined or '(unset)'}",
        detail="Click below to set WiVRn's startup command to `vr-deck session-hook` (preserves encoder & settings, creates a .bak copy).",
        action_id="wire_wivrn_hook",
        action_label="Set vr-deck as WiVRn Hook",
    )


def _check_toolchain(distro: str) -> CheckResult:
    missing = [tool for tool in ("git", "cargo", "rustc", "cmake", "ninja") if not shutil.which(tool)]
    if not missing:
        return CheckResult(
            check_id="toolchain",
            title="Fork Build Toolchain (WayVR / WiVRn)",
            status="ok",
            summary="git, cargo, rustc, cmake, ninja available",
            detail="Ready to build custom WayVR or WiVRn forks directly from vr-deck.",
        )
    return CheckResult(
        check_id="toolchain",
        title="Fork Build Toolchain (WayVR / WiVRn)",
        status="warn",
        summary=f"Missing build tools: {', '.join(missing)}",
        detail="Only needed when compiling custom WayVR (git, cargo, rustc) or WiVRn (cmake, ninja) forks from source.",
        command_hint=_pkg_hint(distro, "git rust cmake ninja", "git cargo rust cmake ninja-build", "git cargo rustc cmake ninja-build"),
    )


def _check_steam_vr() -> CheckResult:
    steam = shutil.which("steam")
    openvr_paths = xdg_config_home() / "openvr" / "openvrpaths.vrpath"
    openvr_text = ""
    if openvr_paths.is_file():
        try:
            openvr_text = openvr_paths.read_text(encoding="utf-8").lower()
        except OSError:
            pass
    xrizer = (
        any(
            p.exists()
            for p in (
                Path("/opt/xrizer"),
                Path("/usr/lib/xrizer"),
                Path.home() / ".local/share/xrizer",
            )
        )
        or "xrizer" in openvr_text
    )
    opencomp = (
        any(
            p.exists()
            for p in (
                Path("/opt/opencomposite"),
                Path("/usr/lib/opencomposite"),
                Path.home() / ".local/share/opencomposite",
            )
        )
        or "opencomposite" in openvr_text
    )
    layer = "xrizer" if xrizer else ("OpenComposite" if opencomp else "none detected")
    if steam:
        return CheckResult(
            check_id="steam",
            title="Steam & OpenVR Compatibility Layer",
            status="ok" if (xrizer or opencomp) else "warn",
            summary=f"steam OK · OpenVR->OpenXR: {layer}",
            detail=f"Steam binary: {steam}\nTranslation layer for VRChat under WiVRn: {layer}",
            command_hint=None if (xrizer or opencomp) else "Install `xrizer` (recommended for VRChat) or `opencomposite`.",
        )
    return CheckResult(
        check_id="steam",
        title="Steam & OpenVR Compatibility Layer",
        status="warn",
        summary="steam binary not found in PATH",
        detail="Steam is required if you launch SteamVR / VRChat via Steam.",
    )


def run_preflight_checks(cfg: AppConfig) -> list[CheckResult]:
    """Run all Getting Started environment readiness checks."""
    distro = detect_distro_id()
    return [
        _check_wivrn(distro),
        _check_wayvr(cfg),
        _check_bluetooth(distro, cfg),
        _check_rapl(),
        _check_gpu_and_hmd(),
        _check_wivrn_hook(),
        _check_steam_vr(),
        _check_toolchain(distro),
    ]


def apply_rapl_permission_fix() -> tuple[bool, str]:
    """Install /etc/tmpfiles.d/rapl-read.conf via pkexec so CPU watts work unprivileged."""
    if not shutil.which("pkexec"):
        return False, "pkexec not available; run the tmpfiles command manually with sudo."
    script = (
        "printf 'z /sys/class/powercap/intel-rapl:0/energy_uj 0444 root root -\\n' "
        "> /etc/tmpfiles.d/rapl-read.conf && systemd-tmpfiles --create /etc/tmpfiles.d/rapl-read.conf"
    )
    proc = subprocess.run(["pkexec", "sh", "-c", script], capture_output=True, text=True, check=False)
    if proc.returncode == 0:
        return True, "Granted read access to Intel RAPL (/etc/tmpfiles.d/rapl-read.conf)."
    msg = (proc.stderr or proc.stdout or f"pkexec exited with code {proc.returncode}").strip()
    return False, msg


def wire_wivrn_session_hook(vr_deck_exe: Optional[str] = None) -> tuple[bool, str]:
    """Point ~/.config/wivrn/config.json 'application' to `vr-deck session-hook`."""
    exe = vr_deck_exe or shutil.which("vr-deck") or str(Path.home() / ".local" / "bin" / "vr-deck")
    WIVRN_CONFIG_FILE.parent.mkdir(parents=True, exist_ok=True)
    data: dict[str, object] = {"encoder": "nvenc", "debug-gui": False}
    if WIVRN_CONFIG_FILE.is_file():
        try:
            loaded = json.loads(WIVRN_CONFIG_FILE.read_text(encoding="utf-8"))
            if isinstance(loaded, dict):
                data = loaded
            bak = WIVRN_CONFIG_FILE.with_suffix(".json.bak-before-vr-deck")
            if not bak.exists():
                bak.write_text(WIVRN_CONFIG_FILE.read_text(encoding="utf-8"), encoding="utf-8")
        except (OSError, json.JSONDecodeError) as exc:
            return False, f"Could not parse existing {WIVRN_CONFIG_FILE}: {exc}"

    data["application"] = [exe, "session-hook"]
    tmp = WIVRN_CONFIG_FILE.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    tmp.replace(WIVRN_CONFIG_FILE)
    return True, f"Updated {WIVRN_CONFIG_FILE} -> application: [{exe!r}, 'session-hook']"
