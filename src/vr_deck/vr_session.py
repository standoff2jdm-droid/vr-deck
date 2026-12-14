"""VR runtime/process controller, compact wivrn-session.sh generator, and log tailers."""
from __future__ import annotations

import fcntl
import json
import os
import shlex
import shutil
import socket
import subprocess
from dataclasses import dataclass
from pathlib import Path
from typing import Optional

from .config import AppConfig, WAYVR_CONFIG_DIR, WIVRN_CONFIG_FILE, WIVRN_SESSION_SCRIPT, xdg_state_home
from .preflight import detect_gpu_vendor, resolve_bin, resolve_wayvr_bin

_GUI_LOCK_FD: Optional[int] = None
_BLE_LOCK_FD: Optional[int] = None


def state_dir() -> Path:
    d = xdg_state_home() / "wivrn"
    d.mkdir(parents=True, exist_ok=True)
    return d


def wayvr_log_path() -> Path:
    return state_dir() / "wayvr.log"


def osc_log_path() -> Path:
    return state_dir() / "vr-deck-osc.log"


def gui_log_path() -> Path:
    return state_dir() / "vr-deck-gui.log"


def gui_pid_path() -> Path:
    return state_dir() / "vr-deck-gui.pid"


def gui_lock_path() -> Path:
    return state_dir() / "vr-deck-gui.lock"


def gui_socket_path() -> Path:
    return state_dir() / "vr-deck-gui.sock"


def try_activate_existing_gui(show: bool = True) -> bool:
    """If another VR Deck GUI holds the instance lock, ask it to show and return True."""
    global _GUI_LOCK_FD
    sock_path = gui_socket_path()
    lock_path = gui_lock_path()

    # Fast path: talk to an already-listening instance
    if sock_path.exists():
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as cli:
                cli.settimeout(0.8)
                cli.connect(str(sock_path))
                cli.sendall(b"SHOW\n" if show else b"PING\n")
            return True
        except OSError:
            pass

    fd = os.open(str(lock_path), os.O_CREAT | os.O_RDWR, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        os.close(fd)
        # Another process holds the lock; retry socket briefly in case it is starting up
        if sock_path.exists():
            try:
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as cli:
                    cli.settimeout(1.0)
                    cli.connect(str(sock_path))
                    cli.sendall(b"SHOW\n" if show else b"PING\n")
            except OSError:
                pass
        return True

    os.ftruncate(fd, 0)
    os.write(fd, f"{os.getpid()}\n".encode("ascii"))
    _GUI_LOCK_FD = fd
    return False


def release_gui_instance_lock() -> None:
    """Release the GUI instance lock and remove stale pid/socket files on clean shutdown."""
    global _GUI_LOCK_FD
    if _GUI_LOCK_FD is not None:
        try:
            fcntl.flock(_GUI_LOCK_FD, fcntl.LOCK_UN)
            os.close(_GUI_LOCK_FD)
        except OSError:
            pass
        _GUI_LOCK_FD = None
    for p in (gui_pid_path(), gui_socket_path()):
        try:
            if p.exists() or p.is_socket():
                p.unlink()
        except OSError:
            pass


def is_gui_running() -> bool:
    pid_file = gui_pid_path()
    if pid_file.is_file():
        try:
            pid = int(pid_file.read_text(encoding="utf-8").strip())
            if pid > 0 and pid != os.getpid():
                os.kill(pid, 0)
                return True
        except (OSError, ValueError):
            pass
    sock_path = gui_socket_path()
    if sock_path.exists():
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as cli:
                cli.settimeout(0.3)
                cli.connect(str(sock_path))
                cli.sendall(b"PING\n")
            return True
        except OSError:
            pass
    return False


def _sh_path_expr(raw_path: str) -> str:
    """Format a POSIX shell path expression expanding leading ~/ safely."""
    p = raw_path.strip()
    if p.startswith("~/"):
        return '"$HOME"/' + shlex.quote(p[2:])
    return shlex.quote(p)


def render_compact_wivrn_session_sh(cfg: AppConfig) -> str:
    """Render a tightly compressed POSIX wivrn-session.sh script from current config."""
    lines = [
        "#!/bin/sh",
        'D="${XDG_STATE_HOME:-$HOME/.local/state}/wivrn"; mkdir -p "$D"',
        'u(){ systemctl --user stop "$1" 2>/dev/null || true; systemctl --user reset-failed "$1" 2>/dev/null || true; }',
    ]
    if cfg.auto_start_wayvr:
        lines.append(
            '[ -n "$WAYLAND_DISPLAY" ] && command -v gdbus >/dev/null 2>&1 && '
            'gdbus call --session --dest org.freedesktop.portal.Desktop --object-path /org/freedesktop/portal/desktop '
            '--method org.freedesktop.DBus.Properties.Get org.freedesktop.portal.ScreenCast AvailableSourceTypes 2>/dev/null '
            '| grep -q "uint32 0" && systemctl --user restart xdg-desktop-portal-gnome xdg-desktop-portal 2>/dev/null || true'
        )
        lines.append(
            f'u wayvr-overlay.service; : >"$D/wayvr.log"; B={_sh_path_expr(cfg.wayvr_bin)}; [ -x "$B" ] || B=$(command -v wayvr || true); '
            '[ -n "$B" ] && [ -x "$B" ] && '
            'systemd-run --user --unit=wayvr-overlay --collect -E PATH="$HOME/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/bin" '
            '"$B" -l "$D/wayvr.log" --openxr --replace --wait'
        )
    if cfg.companion_cmd.strip():
        try:
            c_parts = shlex.split(cfg.companion_cmd.strip())
        except ValueError:
            c_parts = [cfg.companion_cmd.strip()]
        if c_parts:
            c_bin = c_parts[0]
            c_args = " ".join(shlex.quote(a) for a in c_parts[1:])
            c_args_sfx = f" {c_args}" if c_args else ""
            if "/" in c_bin or c_bin.startswith("~"):
                c_expr = _sh_path_expr(c_bin)
                c_check = f'[ -x "$C" ]'
            else:
                c_expr = shlex.quote(c_bin)
                c_check = f'command -v "$C" >/dev/null 2>&1'
            c_match = shlex.quote(Path(c_bin).name if c_bin != "flatpak" or len(c_parts) < 3 else c_parts[2])
            lines.append(
                f'C={c_expr}; {c_check} && ! pgrep -f {c_match} >/dev/null 2>&1 && nohup "$C"{c_args_sfx} >/dev/null 2>&1 &'
            )
    if cfg.auto_start_slimevr and cfg.slimevr_cmd.strip():
        scmd = cfg.slimevr_cmd.strip()
        if scmd.startswith("flatpak "):
            lines.append(f'! pgrep -f "dev\\.slimevr\\.SlimeVR" >/dev/null 2>&1 && nohup {scmd} >/dev/null 2>&1 &')
        else:
            try:
                s_parts = shlex.split(scmd)
            except ValueError:
                s_parts = [scmd]
            if s_parts:
                s_bin = s_parts[0]
                s_args = " ".join(shlex.quote(a) for a in s_parts[1:])
                s_args_sfx = f" {s_args}" if s_args else ""
                if "/" in s_bin or s_bin.startswith("~"):
                    s_expr = _sh_path_expr(s_bin)
                    s_check = '[ -x "$S" ]'
                else:
                    s_expr = shlex.quote(s_bin)
                    s_check = 'command -v "$S" >/dev/null 2>&1'
                lines.append(
                    f'S={s_expr}; {s_check} && ! pgrep -f "slimevr" >/dev/null 2>&1 && nohup "$S"{s_args_sfx} >/dev/null 2>&1 &'
                )
    if cfg.auto_start_osc:
        lines.append(
            'VD=$(command -v vr-deck || echo "$HOME/.local/bin/vr-deck"); '
            'GP=$(cat "$D/vr-deck-gui.pid" 2>/dev/null || true); '
            'if [ -x "$VD" ] && { [ -z "$GP" ] || ! kill -0 "$GP" 2>/dev/null; }; then '
            'u vr-deck-osc.service; u hr-osc-bridge.service; : >"$D/vr-deck-osc.log"; '
            'systemd-run --user --unit=vr-deck-osc --collect -p StandardOutput=append:"$D/vr-deck-osc.log" '
            '-p StandardError=append:"$D/vr-deck-osc.log" "$VD" --osc-only; fi'
        )
    if cfg.auto_launch_game:
        raw_game = cfg.steam_launch_cmd.strip() or "steam steam://launch/438100/VR"
        try:
            g_parts = shlex.split(raw_game)
            game_exec = " ".join(shlex.quote(p) for p in g_parts)
        except ValueError:
            game_exec = raw_game
        lines.append(f"exec {game_exec}")
    return "\n".join(lines) + "\n"


def write_compact_wivrn_session_sh(cfg: AppConfig, script_path: Path = WIVRN_SESSION_SCRIPT) -> tuple[bool, str]:
    """Write compact wivrn-session.sh and wire ~/.config/wivrn/config.json to launch it."""
    try:
        script_path.parent.mkdir(parents=True, exist_ok=True)
        tmp_sh = script_path.with_suffix(".tmp")
        tmp_sh.write_text(render_compact_wivrn_session_sh(cfg), encoding="utf-8")
        os.chmod(tmp_sh, 0o755)
        tmp_sh.replace(script_path)
    except OSError as exc:
        return False, f"Cannot write {script_path}: {exc}"

    WIVRN_CONFIG_FILE.parent.mkdir(parents=True, exist_ok=True)
    gpu_vendor = detect_gpu_vendor()
    default_encoder = "vaapi" if gpu_vendor == "amd" else "nvenc"
    data: dict[str, object] = {
        "encoder": default_encoder,
        "debug-gui": False,
        "hid-forwarding": False,
        "lh-stick-deadzone": 0.0,
        "use-steamvr-lh": False,
    }
    if WIVRN_CONFIG_FILE.is_file():
        try:
            loaded = json.loads(WIVRN_CONFIG_FILE.read_text(encoding="utf-8"))
            if isinstance(loaded, dict):
                data = loaded
            bak = WIVRN_CONFIG_FILE.with_suffix(".json.bak-before-vr-deck")
            if not bak.exists():
                bak.write_text(WIVRN_CONFIG_FILE.read_text(encoding="utf-8"), encoding="utf-8")
        except (OSError, json.JSONDecodeError) as exc:
            return False, f"Invalid {WIVRN_CONFIG_FILE}: {exc}"

    data["application"] = [str(script_path)]
    if "openvr-compat-path" not in data:
        for xr_dir in (
            Path.home() / ".local" / "share" / "xrizer",
            Path("/opt/xrizer"),
            Path("/usr/lib/xrizer"),
        ):
            if (xr_dir / "bin" / "linux64" / "vrclient.so").is_file():
                data["openvr-compat-path"] = str(xr_dir)
                break
    try:
        tmp_cfg = WIVRN_CONFIG_FILE.with_suffix(".tmp")
        tmp_cfg.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
        tmp_cfg.replace(WIVRN_CONFIG_FILE)
    except OSError as exc:
        return False, f"Cannot write {WIVRN_CONFIG_FILE}: {exc}"
    return True, f"Updated compact {script_path} and wired {WIVRN_CONFIG_FILE}"


@dataclass
class VrStatus:
    wivrn_server_active: bool = False
    wivrn_dashboard_active: bool = False
    headset_connected: bool = False
    wayvr_active: bool = False
    vrchat_active: bool = False
    slimevr_active: bool = False
    companion_active: bool = False
    external_osc_active: bool = False


def _pgrep_exact(pattern: str, full: bool = False) -> bool:
    cmd = ["pgrep", "-f" if full else "-x", pattern]
    return subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False).returncode == 0


def _read_proc_entries() -> list[tuple[str, str]]:
    """Scan /proc/<pid> once in pure Python (zero subprocess forks)."""
    entries: list[tuple[str, str]] = []
    my_pid = str(os.getpid())
    try:
        with os.scandir("/proc") as it:
            for de in it:
                name = de.name
                if not name.isdigit() or name == my_pid:
                    continue
                base = de.path
                try:
                    with open(f"{base}/comm", "rb") as fc:
                        comm = fc.read().rstrip(b"\n\r").decode("utf-8", "replace")
                    with open(f"{base}/cmdline", "rb") as fa:
                        cmdline = fa.read().replace(b"\x00", b" ").decode("utf-8", "replace").strip()
                    entries.append((comm, cmdline))
                except OSError:
                    continue
    except OSError:
        pass
    return entries


def _systemd_units_active(units: tuple[str, ...]) -> dict[str, bool]:
    """Query multiple systemd user units in a single subprocess call."""
    res = {u: False for u in units}
    try:
        proc = subprocess.run(
            ["systemctl", "--user", "is-active", *units],
            capture_output=True,
            text=True,
            timeout=2,
            check=False,
        )
        for u, line in zip(units, proc.stdout.splitlines()):
            res[u] = line.strip() == "active"
    except Exception:
        pass
    return res


def _systemd_user_active(unit: str) -> bool:
    return _systemd_units_active((unit,)).get(unit, False)


def probe_vr_status(cfg: AppConfig) -> VrStatus:
    procs = _read_proc_entries()
    comms = {c for c, _ in procs}
    cmdlines = [cmd for _, cmd in procs]
    cmdlines_low = [cmd.lower() for cmd in cmdlines]

    procs_low = [(comm.lower(), cmd.lower()) for comm, cmd in procs]

    companion_active = False
    if cfg.companion_cmd.strip():
        parts = shlex.split(cfg.companion_cmd.strip())
        if parts:
            exe = Path(parts[0]).name.lower()
            companion_active = any(exe in comm or exe in cmd for comm, cmd in procs_low)

    runtime_dir = Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}")
    slimevr_active = any("slimevr" in comm or "slimevr" in cmd for comm, cmd in procs_low) or (
        runtime_dir / "SlimeVRRpc"
    ).exists()

    # Only invoke systemctl if we might have systemd-managed units or need authoritative state
    units = _systemd_units_active(("wayvr-overlay.service", "vr-deck-osc.service", "hr-osc-bridge.service"))
    wivrn_srv = "wivrn-server" in comms
    return VrStatus(
        wivrn_server_active=wivrn_srv,
        wivrn_dashboard_active="wivrn-dashboard" in comms or any("wivrn-dashboard" in c for c in cmdlines_low),
        headset_connected=is_headset_connected() if wivrn_srv else False,
        wayvr_active=units["wayvr-overlay.service"] or "wayvr" in comms,
        vrchat_active=any("vrchat.exe" in c or "438100" in c for c in cmdlines_low),
        slimevr_active=slimevr_active,
        companion_active=companion_active,
        external_osc_active=units["vr-deck-osc.service"] or units["hr-osc-bridge.service"],
    )


def _systemd_reset_stop(unit: str) -> None:
    subprocess.run(["systemctl", "--user", "stop", unit], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
    subprocess.run(["systemctl", "--user", "reset-failed", unit], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)


def _ensure_screencast_portal() -> None:
    """Restart xdg-desktop-portal if ScreenCast reports AvailableSourceTypes == 0 on Wayland."""
    if not os.environ.get("WAYLAND_DISPLAY") or not shutil.which("gdbus"):
        return
    try:
        probe = subprocess.run(
            [
                "gdbus",
                "call",
                "--session",
                "--dest",
                "org.freedesktop.portal.Desktop",
                "--object-path",
                "/org/freedesktop/portal/desktop",
                "--method",
                "org.freedesktop.DBus.Properties.Get",
                "org.freedesktop.portal.ScreenCast",
                "AvailableSourceTypes",
            ],
            capture_output=True,
            text=True,
            timeout=3,
            check=False,
        )
        if probe.returncode == 0 and "uint32 0" in (probe.stdout or ""):
            subprocess.run(
                ["systemctl", "--user", "restart", "xdg-desktop-portal-gnome", "xdg-desktop-portal"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=8,
                check=False,
            )
    except Exception:
        pass


def ensure_wayvr_default_settings(cfg: AppConfig) -> None:
    """Seed ~/.config/wayvr/conf.d/zz-saved-config.json5 from bundled defaults if missing."""
    conf_dir = WAYVR_CONFIG_DIR / "conf.d"
    target = conf_dir / "zz-saved-config.json5"
    if target.exists():
        return
    asset = Path(__file__).resolve().parent / "assets" / "wayvr-default-config.json5"
    if not asset.is_file():
        return
    try:
        conf_dir.mkdir(parents=True, exist_ok=True)
        raw = asset.read_text(encoding="utf-8")
        lang = (cfg.language or "auto").strip().lower()
        if lang == "auto":
            lang = "ru" if os.environ.get("LANG", "").lower().startswith("ru") else "en"
        if lang != "ru":
            raw = raw.replace('"language": "Russian"', '"language": "English"')
        target.write_text(raw, encoding="utf-8")
    except OSError:
        pass


def start_wayvr_overlay(cfg: AppConfig) -> tuple[bool, str]:
    wayvr_bin = resolve_wayvr_bin(cfg)
    if wayvr_bin is None:
        return False, "WayVR binary not found. Run setup in Getting Started."

    ensure_wayvr_default_settings(cfg)
    _ensure_screencast_portal()
    log_file = wayvr_log_path()
    _systemd_reset_stop("wayvr-overlay.service")
    try:
        log_file.write_text("", encoding="utf-8")
    except OSError:
        pass

    env_path = f"{Path.home() / '.local' / 'bin'}:/usr/local/sbin:/usr/local/bin:/usr/bin"
    cmd = [
        "systemd-run",
        "--user",
        "--unit=wayvr-overlay",
        "--collect",
        "-E",
        f"PATH={env_path}",
        str(wayvr_bin),
        "-l",
        str(log_file),
        "--openxr",
        "--replace",
        "--wait",
    ]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    except OSError as exc:
        return False, f"Cannot run systemd-run: {exc}"
    if proc.returncode == 0:
        return True, f"Started wayvr-overlay.service ({wayvr_bin})"
    return False, (proc.stderr or proc.stdout or f"systemd-run exited {proc.returncode}").strip()


def stop_wayvr_overlay() -> tuple[bool, str]:
    _systemd_reset_stop("wayvr-overlay.service")
    return True, "Stopped wayvr-overlay.service"


def ble_lock_path() -> Path:
    return state_dir() / "vr-deck-ble.lock"


def try_acquire_ble_lock() -> bool:
    """Acquire an exclusive non-blocking lock for BLE HR polling across processes."""
    global _BLE_LOCK_FD
    if _BLE_LOCK_FD is not None:
        return True
    fd = os.open(str(ble_lock_path()), os.O_CREAT | os.O_RDWR, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        os.close(fd)
        return False
    os.ftruncate(fd, 0)
    os.write(fd, f"{os.getpid()}\n".encode("ascii"))
    _BLE_LOCK_FD = fd
    return True


def release_ble_lock() -> None:
    """Release the cross-process BLE HR lock."""
    global _BLE_LOCK_FD
    if _BLE_LOCK_FD is not None:
        try:
            fcntl.flock(_BLE_LOCK_FD, fcntl.LOCK_UN)
            os.close(_BLE_LOCK_FD)
        except OSError:
            pass
        _BLE_LOCK_FD = None


def stop_external_osc_units() -> None:
    for unit in ("vr-deck-osc.service", "hr-osc-bridge.service"):
        if _systemd_user_active(unit):
            _systemd_reset_stop(unit)
    # Also stop any stray headless --osc-only / vr-deck-osc processes not managed by systemd
    my_pid = os.getpid()
    try:
        out = subprocess.run(
            ["pgrep", "-f", r"vr-deck.*--osc-only|vr-deck-osc"],
            capture_output=True,
            text=True,
            check=False,
        ).stdout
        for line in out.splitlines():
            try:
                pid = int(line.strip())
            except ValueError:
                continue
            if pid > 0 and pid != my_pid:
                try:
                    os.kill(pid, 15)
                except OSError:
                    pass
    except OSError:
        pass


def start_external_osc_unit(vr_deck_exe: Optional[str] = None) -> tuple[bool, str]:
    exe = vr_deck_exe or shutil.which("vr-deck") or str(Path.home() / ".local" / "bin" / "vr-deck")
    log_file = osc_log_path()
    stop_external_osc_units()
    try:
        log_file.write_text("", encoding="utf-8")
    except OSError:
        pass
    cmd = [
        "systemd-run",
        "--user",
        "--unit=vr-deck-osc",
        "--collect",
        f"--property=StandardOutput=append:{log_file}",
        f"--property=StandardError=append:{log_file}",
        exe,
        "--osc-only",
    ]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    except OSError as exc:
        return False, f"Cannot run systemd-run: {exc}"
    if proc.returncode == 0:
        return True, "Started vr-deck-osc.service"
    return False, (proc.stderr or proc.stdout or f"systemd-run exited {proc.returncode}").strip()


def launch_wivrn_dashboard() -> tuple[bool, str]:
    if _pgrep_exact("wivrn-dashboard"):
        return True, "wivrn-dashboard is already running"
    dash = resolve_bin("wivrn-dashboard")
    if not dash:
        return False, "wivrn-dashboard binary not found"
    try:
        subprocess.Popen([dash], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    except OSError as exc:
        return False, f"Cannot launch wivrn-dashboard: {exc}"
    return True, "Launched wivrn-dashboard"


def _resolve_command(parts: list[str]) -> bool:
    """True when the first shlex token is an executable path or found in PATH."""
    if not parts:
        return False
    exe = os.path.expanduser(parts[0])
    if "/" in exe:
        return os.path.isfile(exe) and os.access(exe, os.X_OK)
    return shutil.which(exe) is not None


def launch_companion(cfg: AppConfig) -> tuple[bool, str]:
    cmd_str = cfg.companion_cmd.strip()
    if not cmd_str:
        return True, "No companion app configured"
    try:
        parts = shlex.split(cmd_str)
    except ValueError as exc:
        return False, f"Invalid companion command: {exc}"
    if not _resolve_command(parts):
        return False, f"Executable '{parts[0]}' not found"
    parts[0] = os.path.expanduser(parts[0])
    exe_name = Path(parts[0]).name
    pgrep_target = parts[2] if (exe_name == "flatpak" and len(parts) >= 3 and parts[1] == "run") else exe_name
    if _pgrep_exact(pgrep_target, full=True):
        return True, f"{pgrep_target} is already running"
    try:
        subprocess.Popen(parts, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    except OSError as exc:
        return False, f"Cannot launch {exe_name}: {exc}"
    return True, f"Launched {exe_name}"


def _ensure_wivrn_openxr_runtime_file() -> None:
    """Ensure ~/.config/openxr/1/active_runtime.json points to WiVRn before launching VRChat."""
    candidates = [
        Path.home() / ".local" / "share" / "openxr" / "1" / "openxr_wivrn.json",
        Path("/usr/share/openxr/1/openxr_wivrn.json"),
    ]
    target = next((p for p in candidates if p.is_file()), None)
    if target is None:
        return
    active = Path.home() / ".config" / "openxr" / "1" / "active_runtime.json"
    active.parent.mkdir(parents=True, exist_ok=True)
    if active.is_symlink() or active.exists():
        try:
            if active.resolve() == target.resolve():
                return
        except OSError:
            pass
        active.unlink(missing_ok=True)
    active.symlink_to(target)


def _ensure_vrchat_prereqs() -> None:
    """Ensure OpenXR active_runtime.json, OpenVR xrizer path, and Steam LaunchOptions before VRChat."""
    _ensure_wivrn_openxr_runtime_file()
    try:
        from .fork_builder import _find_installed_xrizer, configure_vrchat_steam_launch_options, register_openvr_runtime

        xr = _find_installed_xrizer()
        if xr is not None:
            register_openvr_runtime(xr)
        configure_vrchat_steam_launch_options(lambda _m: None)
    except Exception:
        pass


def is_headset_connected() -> bool:
    """Return True when WiVRn reports HeadsetConnected=true over D-Bus (io.github.wivrn.Server)."""
    if not _pgrep_exact("wivrn-server"):
        return False
    if shutil.which("gdbus"):
        try:
            proc = subprocess.run(
                [
                    "gdbus",
                    "call",
                    "--session",
                    "--dest",
                    "io.github.wivrn.Server",
                    "--object-path",
                    "/io/github/wivrn/Server",
                    "--method",
                    "org.freedesktop.DBus.Properties.Get",
                    "io.github.wivrn.Server",
                    "HeadsetConnected",
                ],
                capture_output=True,
                text=True,
                timeout=2,
                check=False,
            )
            if proc.returncode == 0:
                return "true" in (proc.stdout or "").lower()
        except Exception:
            pass
    return False


def launch_vrchat(cfg: AppConfig) -> tuple[bool, str]:
    if not _pgrep_exact("wivrn-server"):
        return False, "WiVRn is not running — open WiVRn and connect your headset first."
    if not is_headset_connected():
        return False, "Headset is not connected in WiVRn yet — connect your headset before launching VRChat (xrizer requires an active headset)."
    _ensure_vrchat_prereqs()
    cmd_str = cfg.steam_launch_cmd.strip() or "steam steam://launch/438100/VR"
    try:
        parts = shlex.split(cmd_str)
    except ValueError as exc:
        return False, f"Invalid VR game command: {exc}"
    if not _resolve_command(parts):
        return False, f"Executable '{parts[0]}' not found in PATH"
    parts[0] = os.path.expanduser(parts[0])
    try:
        subprocess.Popen(parts, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    except OSError as exc:
        return False, f"Cannot launch VRChat: {exc}"
    return True, f"Triggered: {cmd_str}"


def launch_slimevr(cfg: AppConfig) -> tuple[bool, str]:
    cmd_str = cfg.slimevr_cmd.strip()
    if not cmd_str:
        for cand in (Path.home() / ".local" / "bin" / "slimevr", Path("/usr/bin/slimevr"), Path("/opt/slimevr/slimevr")):
            if cand.is_file() and os.access(cand, os.X_OK):
                cmd_str = str(cand)
                break
        if not cmd_str and shutil.which("flatpak"):
            if subprocess.run(["flatpak", "info", "dev.slimevr.SlimeVR"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False).returncode == 0:
                cmd_str = "flatpak run dev.slimevr.SlimeVR"
    if not cmd_str:
        return False, "SlimeVR not found. Install it in Getting Started."
    try:
        parts = shlex.split(cmd_str)
    except ValueError as exc:
        return False, f"Invalid SlimeVR command: {exc}"
    if not _resolve_command(parts):
        return False, f"Executable '{parts[0]}' not found"
    parts[0] = os.path.expanduser(parts[0])
    try:
        subprocess.Popen(parts, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    except OSError as exc:
        return False, f"Cannot launch SlimeVR: {exc}"
    return True, f"Launched {cmd_str}"


def run_wivrn_session_hook(cfg: AppConfig, vr_deck_exe: Optional[str] = None) -> int:
    """Invoked directly by WiVRn config.json or wivrn-session.sh on headset connect."""
    if cfg.auto_start_wayvr:
        ok, msg = start_wayvr_overlay(cfg)
        print(f"[session-hook] wayvr: {ok} - {msg}", flush=True)
    if cfg.companion_cmd.strip():
        ok, msg = launch_companion(cfg)
        print(f"[session-hook] companion: {ok} - {msg}", flush=True)
    if cfg.auto_start_slimevr:
        ok, msg = launch_slimevr(cfg)
        print(f"[session-hook] slimevr: {ok} - {msg}", flush=True)
    if cfg.auto_start_osc and not is_gui_running():
        ok, msg = start_external_osc_unit(vr_deck_exe)
        print(f"[session-hook] osc: {ok} - {msg}", flush=True)
    if cfg.auto_launch_game:
        cmd_str = cfg.steam_launch_cmd.strip() or "steam steam://launch/438100/VR"
        try:
            parts = shlex.split(cmd_str)
            if not parts:
                return 1
            parts[0] = os.path.expanduser(parts[0])
            os.execvp(parts[0], parts)
        except (ValueError, OSError) as exc:
            print(f"[session-hook] game launch failed: {exc}", flush=True)
            return 1
    return 0


class AudioStandbyGuard:
    """Switch PipeWire default sink/source to WiVRn when active and restore PC audio on standby/disconnect."""

    def __init__(self) -> None:
        self._saved_sink: Optional[str] = None
        self._saved_source: Optional[str] = None
        self._suspend_streak: int = 0
        self._switched_to_wivrn: bool = False

    @staticmethod
    def _pactl_out(*args: str) -> str:
        if not shutil.which("pactl"):
            return ""
        try:
            p = subprocess.run(["pactl", *args], capture_output=True, text=True, timeout=2, check=False)
            return (p.stdout or "").strip() if p.returncode == 0 else ""
        except Exception:
            return ""

    @staticmethod
    def _parse_short(text: str) -> dict[str, str]:
        out: dict[str, str] = {}
        for line in text.splitlines():
            parts = line.split("\t")
            if len(parts) >= 5:
                out[parts[1].strip()] = parts[4].strip().upper()
        return out

    @staticmethod
    def _pick_pc_sink(sinks: dict[str, str]) -> Optional[str]:
        for name in sinks:
            if name != "wivrn.sink" and "alsa_output" in name:
                return name
        return next((n for n in sinks if n != "wivrn.sink"), None)

    @staticmethod
    def _pick_pc_source(sources: dict[str, str]) -> Optional[str]:
        for name in sources:
            if name != "wivrn.source" and not name.endswith(".monitor") and "alsa_input" in name:
                return name
        return next((n for n in sources if n != "wivrn.source" and not n.endswith(".monitor")), None)

    @classmethod
    def _move_active_streams(cls, kind: str, target: str) -> None:
        """Move active client audio streams (skipping internal virtual/filter nodes) to target."""
        list_cmd = "sink-inputs" if kind == "sink" else "source-outputs"
        move_cmd = "move-sink-input" if kind == "sink" else "move-source-output"
        for line in cls._pactl_out("list", "short", list_cmd).splitlines():
            parts = line.split("\t")
            if len(parts) >= 3 and parts[0].strip().isdigit() and parts[2].strip() not in ("", "-"):
                cls._pactl_out(move_cmd, parts[0].strip(), target)

    def tick(self, wivrn_active: bool) -> list[str]:
        """Auto-switch PipeWire defaults to WiVRn on connect and restore PC devices on standby/disconnect."""
        if not shutil.which("pactl"):
            return []
        cur_sink = self._pactl_out("get-default-sink")
        cur_source = self._pactl_out("get-default-source")
        if cur_sink and cur_sink != "wivrn.sink":
            self._saved_sink = cur_sink
        if cur_source and cur_source != "wivrn.source" and not cur_source.endswith(".monitor"):
            self._saved_source = cur_source

        sinks = self._parse_short(self._pactl_out("list", "short", "sinks"))
        sources = self._parse_short(self._pactl_out("list", "short", "sources"))

        wivrn_sink_idle = sinks.get("wivrn.sink", "MISSING") in ("SUSPENDED", "MISSING")
        wivrn_src_idle = sources.get("wivrn.source", "MISSING") in ("SUSPENDED", "MISSING")

        if wivrn_active and not (wivrn_sink_idle and wivrn_src_idle):
            self._suspend_streak = 0
            switched: list[str] = []
            if not self._switched_to_wivrn:
                self._switched_to_wivrn = True
                if not wivrn_sink_idle and cur_sink != "wivrn.sink":
                    self._pactl_out("set-default-sink", "wivrn.sink")
                    self._move_active_streams("sink", "wivrn.sink")
                    switched.append("sink -> wivrn.sink")
                if not wivrn_src_idle and cur_source != "wivrn.source":
                    self._pactl_out("set-default-source", "wivrn.source")
                    self._move_active_streams("source", "wivrn.source")
                    switched.append("source -> wivrn.source")
            return switched

        if cur_sink != "wivrn.sink" and cur_source != "wivrn.source":
            self._suspend_streak = 0
            if not wivrn_active:
                self._switched_to_wivrn = False
            return []

        if wivrn_active:
            self._suspend_streak += 1
            if self._suspend_streak < 2:
                return []

        self._switched_to_wivrn = False
        restored: list[str] = []
        if cur_sink == "wivrn.sink" and (not wivrn_active or wivrn_sink_idle):
            target_sink = self._saved_sink if (self._saved_sink and self._saved_sink in sinks) else self._pick_pc_sink(sinks)
            if target_sink:
                self._pactl_out("set-default-sink", target_sink)
                self._move_active_streams("sink", target_sink)
                restored.append(f"sink -> {target_sink}")
        if cur_source == "wivrn.source" and (not wivrn_active or wivrn_src_idle):
            target_src = self._saved_source if (self._saved_source and self._saved_source in sources) else self._pick_pc_source(sources)
            if target_src:
                self._pactl_out("set-default-source", target_src)
                self._move_active_streams("source", target_src)
                restored.append(f"source -> {target_src}")
        return restored


class IncrementalFileTailer:
    """Non-blocking incremental tailer for rotating/truncated log files."""

    def __init__(self, path: Path, initial_lines: int = 120) -> None:
        self.path = path
        self._offset = 0
        self._initial_lines = initial_lines
        self._primed = False

    def poll(self) -> list[str]:
        if not self.path.is_file():
            self._offset = 0
            self._primed = False
            return []
        try:
            size = self.path.stat().st_size
            if size < self._offset:
                self._offset = 0
            if not self._primed:
                self._primed = True
                max_tail = 65536
                with self.path.open("rb") as fh:
                    if size > max_tail:
                        fh.seek(size - max_tail)
                        fh.readline()  # discard partial first line
                    chunk = fh.read()
                    self._offset = fh.tell()
                lines = chunk.decode("utf-8", errors="replace").splitlines()
                return lines[-self._initial_lines :] if lines else []
            if size == self._offset:
                return []
            with self.path.open("rb") as fh:
                fh.seek(self._offset)
                chunk = fh.read()
                self._offset = fh.tell()
            return chunk.decode("utf-8", errors="replace").splitlines()
        except OSError:
            return []
