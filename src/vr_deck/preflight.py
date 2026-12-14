"""System preflight checks (Intel + AMD, NVIDIA + AMD, WiVRn, WayVR) and remediation helpers."""
from __future__ import annotations

import json
import os
import shutil
import subprocess
from dataclasses import dataclass
from pathlib import Path
from typing import Optional

from .config import AppConfig, WIVRN_CONFIG_FILE, WIVRN_SESSION_SCRIPT, xdg_config_home
from .telemetry import detect_cpu_vendor, find_amd_gpu_sysfs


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


def detect_gpu_vendor() -> str:
    """Detect active GPU vendor ('nvidia' | 'amd' | 'intel' | 'unknown')."""
    try:
        import ctypes

        ctypes.CDLL("libnvidia-ml.so.1")
        return "nvidia"
    except OSError:
        pass
    if find_amd_gpu_sysfs() is not None:
        return "amd"
    for card in sorted(Path("/sys/class/drm").glob("card[0-9]*/device/vendor")):
        try:
            v = card.read_text(encoding="utf-8").strip().lower()
            if v == "0x10de":
                return "nvidia"
            if v == "0x1002":
                return "amd"
            if v == "0x8086":
                return "intel"
        except OSError:
            pass
    return "unknown"


def _pkg_hint(distro: str, arch_pkgs: str, fedora_pkgs: str, deb_pkgs: str) -> str:
    if distro == "arch":
        return f"sudo pacman -S --needed {arch_pkgs}"
    if distro == "fedora":
        try:
            from .fork_builder import is_immutable_distro

            if is_immutable_distro():
                return f"sudo rpm-ostree install {fedora_pkgs} && sudo systemctl reboot"
        except Exception:
            pass
        return f"sudo dnf install {fedora_pkgs}"
    if distro == "debian":
        return f"sudo apt install {deb_pkgs}"
    return f"Install packages: {arch_pkgs}"


def resolve_bin(name: str) -> Optional[str]:
    """Resolve a binary in PATH or ~/.local/bin (important for .desktop launches)."""
    found = shutil.which(name)
    if found:
        return found
    local = Path.home() / ".local" / "bin" / name
    if local.is_file() and os.access(local, os.X_OK):
        return str(local)
    return None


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
                resolved = str(p.resolve())
            except OSError:
                resolved = str(p)
            if "wivrn" in resolved.lower():
                return resolved
            try:
                txt = p.read_text(encoding="utf-8", errors="ignore")
                if "wivrn" in txt.lower():
                    return f"{resolved} (wivrn)"
            except OSError:
                pass
            return resolved
    return None


def _check_wivrn(distro: str) -> CheckResult:
    srv = resolve_bin("wivrn-server")
    dash = resolve_bin("wivrn-dashboard")
    runtime = _read_active_openxr_runtime()
    if srv and dash:
        rt_note = f"OpenXR runtime: {runtime}" if runtime else "active_runtime.json not set yet"
        status = "ok" if (runtime and "wivrn" in runtime.lower()) else "warn"
        return CheckResult(
            check_id="wivrn",
            title="WiVRn Server & Dashboard",
            status=status,
            summary="Installed" + (" (OpenXR runtime active)" if status == "ok" else " (active_runtime.json missing)"),
            detail=f"wivrn-server: {srv}\nwivrn-dashboard: {dash}\n{rt_note}",
        )
    hint = _pkg_hint(distro, "wivrn-server wivrn-dashboard", "wivrn", "wivrn")
    return CheckResult(
        check_id="wivrn",
        title="WiVRn Server & Dashboard",
        status="error",
        summary="WiVRn not found in PATH",
        detail="VR streaming requires wivrn-server and wivrn-dashboard (select WiVRn install above).",
        command_hint=hint,
    )


def _check_wayvr(cfg: AppConfig) -> CheckResult:
    wayvr_bin = resolve_wayvr_bin(cfg)
    if wayvr_bin is None:
        return CheckResult(
            check_id="wayvr",
            title="WayVR Overlay",
            status="error",
            summary="WayVR binary not installed",
            detail="WayVR renders desktop monitors, watch & RU/US keyboard inside VR.",
        )
    try:
        out = subprocess.check_output([str(wayvr_bin), "-V"], text=True, timeout=3).strip()
    except Exception as exc:
        out = f"version probe failed ({exc})"
    is_local_custom = str(wayvr_bin).startswith(str(Path.home() / ".local" / "bin"))
    ok_mode = is_local_custom or cfg.wayvr_build_mode == "stock"
    return CheckResult(
        check_id="wayvr",
        title="WayVR Overlay",
        status="ok" if ok_mode else "warn",
        summary=f"{out} ({wayvr_bin})",
        detail="Patched WayVR installed in ~/.local/bin." if is_local_custom else (
            "Stock WayVR found." if cfg.wayvr_build_mode == "stock"
            else "Stock WayVR found; select Patched build above for KDE keyboard sync & pose freeze."
        ),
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
            proc = subprocess.run([btctl, "show"], capture_output=True, text=True, timeout=3, check=False)
            bt_detail = proc.stdout.strip() or proc.stderr.strip() or "No default controller"
            powered = "Powered: yes" in proc.stdout
        except Exception as exc:
            bt_detail = str(exc)

    if deps_ok and powered:
        return CheckResult(
            check_id="bluetooth",
            title="Bluetooth & BLE HR Stack",
            status="ok",
            summary="bleak + cryptography ready, Bluetooth powered on",
            detail=bt_detail,
        )
    if not deps_ok:
        return CheckResult(
            check_id="bluetooth",
            title="Bluetooth & BLE HR Stack",
            status="error" if cfg.hr_source in ("miband7", "ble_hr") else "warn",
            summary="Missing bleak / cryptography packages",
            detail="Install bleak and cryptography.",
            command_hint=_pkg_hint(distro, "bluez bluez-utils", "bluez", "bluez"),
        )
    return CheckResult(
        check_id="bluetooth",
        title="Bluetooth & BLE HR Stack",
        status="warn",
        summary="Bluetooth adapter powered off or missing",
        detail=bt_detail,
        command_hint="sudo systemctl enable --now bluetooth && bluetoothctl power on",
    )


def _check_rapl() -> CheckResult:
    cpu_vendor = detect_cpu_vendor()
    rapl = Path("/sys/class/powercap/intel-rapl:0/energy_uj")
    if not rapl.exists():
        # Check AMD hwmon wattage sensors (zenpower / zenergy / amd_energy / fam15h_power)
        amd_pwr = False
        for p in Path("/sys/class/hwmon").glob("hwmon*/name"):
            try:
                if p.read_text(encoding="utf-8", errors="ignore").strip() in ("zenpower", "zenergy", "amd_energy", "fam15h_power"):
                    amd_pwr = True
                    break
            except OSError:
                continue
        if amd_pwr:
            return CheckResult(
                check_id="rapl",
                title=f"CPU Power Telemetry ({cpu_vendor.upper()})",
                status="ok",
                summary="AMD hwmon energy/power sensor available",
                detail="CPU wattage will be read from AMD hwmon.",
            )
        return CheckResult(
            check_id="rapl",
            title=f"CPU Power Telemetry ({cpu_vendor.upper()})",
            status="warn",
            summary="RAPL/hwmon power sysfs not exposed (CPU % and temp still work)",
            detail="On AMD Ryzen kernels without zenpower/zenergy, CPU wattage may be omitted while load % and Tctl temp work normally.",
        )
    try:
        with rapl.open("r", encoding="utf-8") as fh:
            fh.read(16)
        return CheckResult(
            check_id="rapl",
            title=f"CPU Power Telemetry ({cpu_vendor.upper()})",
            status="ok",
            summary="RAPL energy_uj readable",
            detail="Live CPU package wattage (W) enabled.",
        )
    except PermissionError:
        cmd = (
            "printf 'z /sys/class/powercap/intel-rapl:0/energy_uj 0444 root root -\\n' "
            "| sudo tee /etc/tmpfiles.d/rapl-read.conf && sudo systemd-tmpfiles --create /etc/tmpfiles.d/rapl-read.conf"
        )
        return CheckResult(
            check_id="rapl",
            title=f"CPU Power Telemetry ({cpu_vendor.upper()})",
            status="warn",
            summary="RAPL readable only by root (CPU watts hidden)",
            detail="Click below to allow non-root read access via systemd-tmpfiles.",
            action_id="fix_rapl",
            action_label="Grant RAPL Access",
            command_hint=cmd,
        )
    except OSError as exc:
        return CheckResult(
            check_id="rapl",
            title="CPU Power Telemetry",
            status="warn",
            summary=str(exc),
            detail=str(exc),
        )


def _check_gpu_and_hmd(distro: str) -> CheckResult:
    gpu_vendor = detect_gpu_vendor()
    if gpu_vendor == "nvidia":
        gpu_note = "NVIDIA NVML OK (encoder: nvenc)"
        gpu_ok = True
        hint = None
    elif gpu_vendor == "amd":
        amd_dev = find_amd_gpu_sysfs()
        has_radv = any(
            "radeon" in p.name for p in Path("/usr/share/vulkan/icd.d").glob("*.json")
        )
        gpu_ok = amd_dev is not None
        gpu_note = f"AMD Radeon sysfs OK · Mesa RADV: {'OK' if has_radv else 'missing'} (encoder: vaapi/vulkan)"
        hint = None if has_radv else _pkg_hint(distro, "vulkan-radeon libva-mesa-driver", "mesa-vulkan-drivers", "mesa-vulkan-drivers mesa-va-drivers")
    else:
        gpu_ok = False
        gpu_note = f"GPU vendor: {gpu_vendor}"
        hint = None

    home_lib = Path.home() / ".local" / "lib" / "wivrn"
    home_lib64 = Path.home() / ".local" / "lib64" / "wivrn"
    monado_lib = next(
        (
            p
            for p in (
                "/usr/lib/wivrn/libmonado_wivrn.so.25",
                "/usr/lib/wivrn/libmonado_wivrn.so",
                "/usr/lib64/wivrn/libmonado_wivrn.so.25",
                "/usr/lib64/wivrn/libmonado_wivrn.so",
                "/usr/local/lib/wivrn/libmonado_wivrn.so.25",
                "/usr/local/lib/wivrn/libmonado_wivrn.so",
                str(home_lib / "libmonado_wivrn.so.25"),
                str(home_lib / "libmonado_wivrn.so"),
                str(home_lib64 / "libmonado_wivrn.so.25"),
                str(home_lib64 / "libmonado_wivrn.so"),
            )
            if Path(p).exists()
        ),
        None,
    )
    return CheckResult(
        check_id="telemetry_libs",
        title="GPU & Headset Battery",
        status="ok" if (gpu_ok and monado_lib) else "warn",
        summary=f"{gpu_note} · Monado IPC: {'OK' if monado_lib else 'missing'}",
        detail=f"Detected GPU vendor: {gpu_vendor}\nWiVRn Monado IPC: {monado_lib or 'not found'}",
        command_hint=hint,
    )


def _check_wivrn_hook() -> CheckResult:
    if not WIVRN_CONFIG_FILE.is_file():
        return CheckResult(
            check_id="wivrn_hook",
            title="WiVRn Session Auto-Hook",
            status="warn",
            summary="~/.config/wivrn/config.json not configured",
            detail="Wire compact wivrn-session.sh into WiVRn autostart.",
            action_id="wire_wivrn_hook",
            action_label="Wire Hook",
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
    ok = str(WIVRN_SESSION_SCRIPT) in joined or "vr-deck" in joined
    return CheckResult(
        check_id="wivrn_hook",
        title="WiVRn Session Auto-Hook",
        status="ok" if ok else "warn",
        summary=f"Wired: {joined or '(unset)'}",
        detail="Configured to run compact VR session launcher when headset connects.",
        action_id=None if ok else "wire_wivrn_hook",
        action_label=None if ok else "Wire Hook",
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
            (p / "bin" / "linux64" / "vrclient.so").is_file()
            for p in (Path("/opt/xrizer"), Path("/usr/lib/xrizer"), Path.home() / ".local/share/xrizer")
        )
        or "xrizer" in openvr_text
    )
    opencomp = (
        any(p.exists() for p in (Path("/opt/opencomposite"), Path("/usr/lib/opencomposite"), Path.home() / ".local/share/opencomposite"))
        or "opencomposite" in openvr_text
    )
    layer = "xrizer" if xrizer else ("OpenComposite" if opencomp else "none detected")
    runtime = _read_active_openxr_runtime()
    rt_ok = bool(runtime and "wivrn" in runtime.lower())
    return CheckResult(
        check_id="steam",
        title="Steam & OpenVR->OpenXR",
        status="ok" if (steam and (xrizer or opencomp) and rt_ok) else "warn",
        summary=f"steam: {'OK' if steam else 'missing'} · Layer: {layer}" + ("" if rt_ok else " · OpenXR runtime unset"),
        detail=f"Steam: {steam or 'not found'}\nTranslation layer: {layer}\nOpenXR runtime: {runtime or 'not set'}",
    )


def _check_slimevr(cfg: AppConfig) -> CheckResult:
    candidates = [
        Path.home() / ".local" / "bin" / "slimevr",
        Path("/usr/bin/slimevr"),
        Path("/usr/bin/slimevr-server"),
        Path("/opt/slimevr/slimevr"),
    ]
    found_bin = next((str(p) for p in candidates if p.is_file() and os.access(p, os.X_OK)), None) or shutil.which("slimevr")
    has_flatpak = False
    if not found_bin and shutil.which("flatpak"):
        try:
            proc = subprocess.run(
                ["flatpak", "info", "dev.slimevr.SlimeVR"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=2,
                check=False,
            )
            has_flatpak = proc.returncode == 0
        except Exception:
            has_flatpak = False
    runtime_dir = Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}")
    ipc_active = (runtime_dir / "SlimeVRRpc").exists() or (runtime_dir / "SlimeVRInput").exists()
    cfg_cmd = cfg.slimevr_cmd.strip()
    cfg_cmd_ok = False
    if cfg_cmd:
        first = os.path.expanduser(cfg_cmd.split()[0])
        cfg_cmd_ok = bool(shutil.which(first) or (Path(first).is_file() and os.access(first, os.X_OK)))
    installed = bool(found_bin or has_flatpak or cfg_cmd_ok)
    wanted = (cfg.slimevr_mode != "skip") or cfg.auto_start_slimevr
    return CheckResult(
        check_id="slimevr",
        title="SlimeVR FBT Server",
        status="ok" if (installed or not wanted) else "warn",
        summary=(
            f"Installed ({found_bin or ('Flatpak dev.slimevr.SlimeVR' if has_flatpak else cfg.slimevr_cmd)})"
            + (" · SolarXR IPC live" if ipc_active else "")
            if installed
            else "Optional (not installed)"
        ),
        detail="WiVRn includes SolarXR driver support and connects automatically via SlimeVR IPC sockets.",
    )


def detect_installed_software(cfg: AppConfig) -> dict[str, str]:
    """Auto-detect already installed VR software paths on the host."""
    found: dict[str, str] = {}
    srv = resolve_bin("wivrn-server")
    dash = resolve_bin("wivrn-dashboard")
    if srv and dash:
        found["wivrn"] = srv
    wayvr = resolve_wayvr_bin(cfg)
    if wayvr is not None:
        found["wayvr"] = str(wayvr)
    steam = shutil.which("steam")
    if steam:
        found["steam"] = steam
    for p in (Path("/opt/xrizer"), Path("/usr/lib/xrizer"), Path.home() / ".local/share/xrizer"):
        if (p / "bin" / "linux64" / "vrclient.so").is_file():
            found["xrizer"] = str(p)
            break
    for p in (Path("/usr/bin/vrcx-0"), Path.home() / ".local" / "bin" / "vrcx-0"):
        if p.is_file() and os.access(p, os.X_OK):
            found["vrcx0"] = str(p)
            break
    for p in (
        Path.home() / ".local" / "bin" / "slimevr",
        Path("/usr/bin/slimevr"),
        Path("/usr/bin/slimevr-server"),
        Path("/usr/bin/slimevr-bin"),
        Path("/opt/slimevr/slimevr"),
    ):
        if p.is_file() and os.access(p, os.X_OK):
            found["slimevr"] = str(p)
            break
    if "slimevr" not in found and shutil.which("flatpak"):
        try:
            proc = subprocess.run(
                ["flatpak", "info", "dev.slimevr.SlimeVR"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=2,
                check=False,
            )
            if proc.returncode == 0:
                found["slimevr"] = "flatpak run dev.slimevr.SlimeVR"
        except Exception:
            pass
    return found


def _check_build_deps(cfg: AppConfig) -> CheckResult:
    components: list[str] = []
    if cfg.wivrn_build_mode == "patched":
        components.append("wivrn")
    if cfg.wayvr_build_mode in ("patched", "stock"):
        components.append("wayvr")
    if cfg.vrcx_mode == "build_src":
        components.append("vrcx0")
    if not components:
        return CheckResult(
            check_id="build_deps",
            title="Source Build Packages",
            status="ok",
            summary="No source builds selected",
            detail="Nothing to compile: WiVRn/WayVR will be left as they are.",
        )

    from .fork_builder import build_deps_supported, find_missing_build_deps, is_immutable_distro

    distro = detect_distro_id()
    if not build_deps_supported(distro):
        return CheckResult(
            check_id="build_deps",
            title="Source Build Packages",
            status="warn",
            summary=f"Automatic package check is unavailable on {distro}",
            detail="See the README section 'System Build Dependencies' for the package list. The build will fail with a cmake error when a package is missing.",
        )
    missing, hint = find_missing_build_deps(tuple(components), distro)
    if not missing:
        return CheckResult(
            check_id="build_deps",
            title="Source Build Packages",
            status="ok",
            summary="All build packages found",
            detail="WiVRn/WayVR source builds have the required headers, tools and CMake modules.",
        )
    immutable = is_immutable_distro()
    note = " Immutable system: install with rpm-ostree and reboot." if immutable else ""
    return CheckResult(
        check_id="build_deps",
        title="Source Build Packages",
        status="warn",
        summary=f"Missing {len(missing)} package(s) for source builds",
        detail="Missing: " + ", ".join(missing) + note,
        command_hint=hint,
    )


def _systemd_unit_active(unit: str) -> bool:
    try:
        proc = subprocess.run(
            ["systemctl", "is-active", "--quiet", unit],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=2,
            check=False,
        )
        return proc.returncode == 0
    except Exception:
        return False


def _ufw_allows_wivrn() -> tuple[bool, list[str]]:
    """Inspect /etc/ufw/user.rules for 9757/tcp, 9757/udp, and 5353/udp ACCEPT rules."""
    rules_path = Path("/etc/ufw/user.rules")
    if not rules_path.is_file():
        return False, ["9757/tcp", "9757/udp", "5353/udp"]
    try:
        text = rules_path.read_text(encoding="utf-8", errors="ignore")
    except OSError:
        return False, ["9757/tcp", "9757/udp", "5353/udp"]

    needed = [
        ("9757/tcp", ("allow tcp 9757", "-p tcp --dport 9757 -j ACCEPT")),
        ("9757/udp", ("allow udp 9757", "-p udp --dport 9757 -j ACCEPT")),
        ("5353/udp", ("allow udp 5353", "-p udp --dport 5353 -j ACCEPT")),
    ]
    missing: list[str] = []
    for label, needles in needed:
        if not any(n in text for n in needles):
            missing.append(label)
    return len(missing) == 0, missing


def _check_firewall() -> CheckResult:
    if _systemd_unit_active("ufw"):
        ok, missing = _ufw_allows_wivrn()
        if ok:
            return CheckResult(
                check_id="firewall",
                title="Firewall (WiVRn Ports)",
                status="ok",
                summary="UFW allows WiVRn (9757) and mDNS (5353)",
                detail="Verified in /etc/ufw/user.rules: 9757/tcp, 9757/udp, 5353/udp are ACCEPT.",
            )
        missing_str = ", ".join(missing)
        return CheckResult(
            check_id="firewall",
            title="Firewall (WiVRn Ports)",
            status="warn",
            summary=f"UFW active — missing rule(s): {missing_str}",
            detail="Headset Wi-Fi connection and mDNS discovery require TCP/UDP 9757 and UDP 5353.",
            command_hint="sudo ufw allow 9757/tcp && sudo ufw allow 9757/udp && sudo ufw allow 5353/udp",
            action_id="open_wivrn_ports",
            action_label="Open WiVRn Ports",
        )
    if _systemd_unit_active("firewalld"):
        try:
            ports = subprocess.check_output(["firewall-cmd", "--list-ports"], text=True, timeout=2)
            svcs = subprocess.check_output(["firewall-cmd", "--list-services"], text=True, timeout=2)
            if "9757/tcp" in ports and "9757/udp" in ports and "mdns" in svcs:
                return CheckResult(
                    check_id="firewall",
                    title="Firewall (WiVRn Ports)",
                    status="ok",
                    summary="firewalld allows WiVRn (9757) and mDNS (5353)",
                    detail=f"Ports: {ports.strip()}\nServices: {svcs.strip()}",
                )
        except Exception:
            pass
        return CheckResult(
            check_id="firewall",
            title="Firewall (WiVRn Ports)",
            status="warn",
            summary="firewalld active — open 9757/tcp, 9757/udp, and mdns",
            detail="Headset Wi-Fi connection and mDNS discovery require TCP/UDP 9757 and mDNS.",
            command_hint="sudo firewall-cmd --permanent --add-port=9757/tcp --add-port=9757/udp --add-service=mdns && sudo firewall-cmd --reload",
            action_id="open_wivrn_ports",
            action_label="Open WiVRn Ports",
        )
    return CheckResult(
        check_id="firewall",
        title="Firewall (WiVRn Ports)",
        status="ok",
        summary="No blocking UFW/firewalld service active",
        detail="WiVRn (9757/tcp, 9757/udp) and mDNS (5353/udp) are not blocked by UFW or firewalld.",
    )


def run_preflight_checks(cfg: AppConfig) -> list[CheckResult]:
    """Run all environment readiness checks cleanly across Intel/AMD CPUs and NVIDIA/AMD GPUs."""
    distro = detect_distro_id()
    return [
        _check_wivrn(distro),
        _check_wayvr(cfg),
        _check_slimevr(cfg),
        _check_bluetooth(distro, cfg),
        _check_rapl(),
        _check_gpu_and_hmd(distro),
        _check_wivrn_hook(),
        _check_steam_vr(),
        _check_firewall(),
        _check_build_deps(cfg),
    ]


def open_wivrn_firewall_ports() -> tuple[bool, str]:
    """Open WiVRn (9757/tcp, 9757/udp) and mDNS (5353/udp) ports via pkexec."""
    if not shutil.which("pkexec"):
        return False, "pkexec not found; open ports 9757/tcp, 9757/udp, 5353/udp with sudo."
    if _systemd_unit_active("ufw"):
        script = "ufw allow 9757/tcp && ufw allow 9757/udp && ufw allow 5353/udp"
    elif _systemd_unit_active("firewalld"):
        script = "firewall-cmd --permanent --add-port=9757/tcp --add-port=9757/udp --add-service=mdns && firewall-cmd --reload"
    else:
        return True, "No active UFW or firewalld service detected."
    proc = subprocess.run(["pkexec", "sh", "-c", script], capture_output=True, text=True, check=False)
    if proc.returncode == 0:
        return True, "Opened WiVRn ports (9757/tcp, 9757/udp, 5353/udp)."
    return False, (proc.stderr or proc.stdout or f"pkexec exit {proc.returncode}").strip()


def apply_rapl_permission_fix() -> tuple[bool, str]:
    """Grant unprivileged read access to Intel/AMD RAPL energy_uj via pkexec."""
    if not Path("/sys/class/powercap/intel-rapl:0/energy_uj").exists():
        return True, "RAPL sysfs not present on this CPU (nothing to patch)."
    if not shutil.which("pkexec"):
        return False, "pkexec not found; configure /etc/tmpfiles.d/rapl-read.conf with sudo."
    script = (
        "printf 'z /sys/class/powercap/intel-rapl:0/energy_uj 0444 root root -\\n' "
        "> /etc/tmpfiles.d/rapl-read.conf && systemd-tmpfiles --create /etc/tmpfiles.d/rapl-read.conf"
    )
    proc = subprocess.run(["pkexec", "sh", "-c", script], capture_output=True, text=True, check=False)
    if proc.returncode == 0:
        return True, "Granted read access to RAPL (/etc/tmpfiles.d/rapl-read.conf)."
    return False, (proc.stderr or proc.stdout or f"pkexec exit {proc.returncode}").strip()
