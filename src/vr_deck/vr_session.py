"""VR runtime/process controller, WiVRn session hook, and incremental log tailers."""
from __future__ import annotations

import os
import shlex
import shutil
import subprocess
from dataclasses import dataclass
from pathlib import Path
from typing import Optional

from .config import AppConfig, xdg_state_home
from .preflight import resolve_wayvr_bin


def state_dir() -> Path:
    d = xdg_state_home() / "wivrn"
    d.mkdir(parents=True, exist_ok=True)
    return d


def wayvr_log_path() -> Path:
    return state_dir() / "wayvr.log"


def osc_log_path() -> Path:
    return state_dir() / "vr-deck-osc.log"


def gui_pid_path() -> Path:
    return state_dir() / "vr-deck-gui.pid"


def is_gui_running() -> bool:
    pid_file = gui_pid_path()
    if not pid_file.is_file():
        return False
    try:
        pid = int(pid_file.read_text(encoding="utf-8").strip())
        if pid <= 0 or pid == os.getpid():
            return False
        os.kill(pid, 0)
        return True
    except (OSError, ValueError):
        return False


@dataclass
class VrStatus:
    wivrn_server_active: bool = False
    wivrn_dashboard_active: bool = False
    wayvr_active: bool = False
    vrchat_active: bool = False
    companion_active: bool = False
    external_osc_active: bool = False


def _pgrep_exact(pattern: str, full: bool = False) -> bool:
    cmd = ["pgrep", "-f" if full else "-x", pattern]
    return subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False).returncode == 0


def _systemd_user_active(unit: str) -> bool:
    proc = subprocess.run(
        ["systemctl", "--user", "is-active", "--quiet", unit],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        check=False,
    )
    return proc.returncode == 0


def probe_vr_status(cfg: AppConfig) -> VrStatus:
    companion_active = False
    if cfg.companion_cmd.strip():
        exe = Path(shlex.split(cfg.companion_cmd.strip())[0]).name
        companion_active = _pgrep_exact(exe, full=True)
    return VrStatus(
        wivrn_server_active=_pgrep_exact("wivrn-server"),
        wivrn_dashboard_active=_pgrep_exact("wivrn-dashboard"),
        wayvr_active=_systemd_user_active("wayvr-overlay.service") or _pgrep_exact("wayvr"),
        vrchat_active=_pgrep_exact("VRChat.exe", full=True) or _pgrep_exact("438100", full=True),
        companion_active=companion_active,
        external_osc_active=(
            _systemd_user_active("vr-deck-osc.service") or _systemd_user_active("hr-osc-bridge.service")
        ),
    )


def _systemd_reset_stop(unit: str) -> None:
    subprocess.run(["systemctl", "--user", "stop", unit], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
    subprocess.run(["systemctl", "--user", "reset-failed", unit], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)


def start_wayvr_overlay(cfg: AppConfig) -> tuple[bool, str]:
    wayvr_bin = resolve_wayvr_bin(cfg)
    if wayvr_bin is None:
        return False, "WayVR binary not found. Install it from 'Getting Started' or 'Forks & Builds'."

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
    proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if proc.returncode == 0:
        return True, f"Started wayvr-overlay.service ({wayvr_bin})"
    return False, (proc.stderr or proc.stdout or f"systemd-run exited {proc.returncode}").strip()


def stop_wayvr_overlay() -> tuple[bool, str]:
    _systemd_reset_stop("wayvr-overlay.service")
    return True, "Stopped wayvr-overlay.service"


def stop_external_osc_units() -> None:
    for unit in ("vr-deck-osc.service", "hr-osc-bridge.service"):
        if _systemd_user_active(unit):
            _systemd_reset_stop(unit)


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
    proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if proc.returncode == 0:
        return True, "Started vr-deck-osc.service"
    return False, (proc.stderr or proc.stdout or f"systemd-run exited {proc.returncode}").strip()


def launch_wivrn_dashboard() -> tuple[bool, str]:
    if _pgrep_exact("wivrn-dashboard"):
        return True, "wivrn-dashboard is already running"
    dash = shutil.which("wivrn-dashboard")
    if not dash:
        return False, "wivrn-dashboard binary not found"
    subprocess.Popen([dash], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    return True, "Launched wivrn-dashboard"


def launch_companion(cfg: AppConfig) -> tuple[bool, str]:
    cmd_str = cfg.companion_cmd.strip()
    if not cmd_str:
        return True, "No companion app configured"
    parts = shlex.split(cmd_str)
    exe_name = Path(parts[0]).name
    if _pgrep_exact(exe_name, full=True):
        return True, f"{exe_name} is already running"
    subprocess.Popen(parts, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    return True, f"Launched {exe_name}"


def launch_vrchat(cfg: AppConfig) -> tuple[bool, str]:
    cmd_str = cfg.steam_launch_cmd.strip() or "steam steam://launch/438100/VR"
    parts = shlex.split(cmd_str)
    if not shutil.which(parts[0]):
        return False, f"Executable '{parts[0]}' not found in PATH"
    subprocess.Popen(parts, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    return True, f"Triggered: {cmd_str}"


def run_wivrn_session_hook(cfg: AppConfig, vr_deck_exe: Optional[str] = None) -> int:
    """Invoked by WiVRn config.json when the headset connects."""
    if cfg.auto_start_wayvr:
        ok, msg = start_wayvr_overlay(cfg)
        print(f"[session-hook] wayvr: {ok} - {msg}", flush=True)
    if cfg.companion_cmd.strip():
        ok, msg = launch_companion(cfg)
        print(f"[session-hook] companion: {ok} - {msg}", flush=True)
    if cfg.auto_start_osc:
        # Avoid fighting an already running GUI instance with an active BLE connection.
        if not is_gui_running():
            ok, msg = start_external_osc_unit(vr_deck_exe)
            print(f"[session-hook] osc: {ok} - {msg}", flush=True)
    if cfg.auto_launch_game:
        cmd_str = cfg.steam_launch_cmd.strip() or "steam steam://launch/438100/VR"
        parts = shlex.split(cmd_str)
        os.execvp(parts[0], parts)
    return 0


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
                raw = self.path.read_text(encoding="utf-8", errors="replace")
                self._offset = self.path.stat().st_size
                lines = raw.splitlines()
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
