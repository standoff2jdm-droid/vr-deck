"""VR runtime/process controller, compact wivrn-session.sh generator, and log tailers."""
from __future__ import annotations

import json
import os
import shlex
import shutil
import subprocess
from dataclasses import dataclass
from pathlib import Path
from typing import Optional

from .config import AppConfig, WIVRN_CONFIG_FILE, WIVRN_SESSION_SCRIPT, xdg_state_home
from .preflight import detect_gpu_vendor, resolve_wayvr_bin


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
            f'u wayvr-overlay.service; : >"$D/wayvr.log"; B={_sh_path_expr(cfg.wayvr_bin)}; [ -x "$B" ] || B=$(command -v wayvr); '
            'systemd-run --user --unit=wayvr-overlay --collect -E PATH="$HOME/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/bin" '
            '"$B" -l "$D/wayvr.log" --openxr --replace --wait'
        )
    if cfg.companion_cmd.strip():
        lines.append(
            f'C={_sh_path_expr(cfg.companion_cmd)}; [ -x "$C" ] && ! pgrep -f "$(basename "$C")" >/dev/null 2>&1 && nohup "$C" >/dev/null 2>&1 &'
        )
    if cfg.auto_start_slimevr and cfg.slimevr_cmd.strip():
        scmd = cfg.slimevr_cmd.strip()
        if scmd.startswith("flatpak "):
            lines.append(f'! pgrep -f "dev\\.slimevr\\.SlimeVR" >/dev/null 2>&1 && nohup {scmd} >/dev/null 2>&1 &')
        else:
            lines.append(
                f'S={_sh_path_expr(scmd)}; [ -x "$S" ] && ! pgrep -f "slimevr" >/dev/null 2>&1 && nohup "$S" >/dev/null 2>&1 &'
            )
    if cfg.auto_start_osc:
        lines.append(
            'if command -v vr-deck >/dev/null 2>&1; then u vr-deck-osc.service; u hr-osc-bridge.service; : >"$D/vr-deck-osc.log"; '
            'systemd-run --user --unit=vr-deck-osc --collect -p StandardOutput=append:"$D/vr-deck-osc.log" '
            '-p StandardError=append:"$D/vr-deck-osc.log" vr-deck --osc-only; fi'
        )
    if cfg.auto_launch_game:
        lines.append(f"exec {cfg.steam_launch_cmd.strip() or 'steam steam://launch/438100/VR'}")
    return "\n".join(lines) + "\n"


def write_compact_wivrn_session_sh(cfg: AppConfig, script_path: Path = WIVRN_SESSION_SCRIPT) -> tuple[bool, str]:
    """Write compact wivrn-session.sh and wire ~/.config/wivrn/config.json to launch it."""
    script_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_sh = script_path.with_suffix(".tmp")
    tmp_sh.write_text(render_compact_wivrn_session_sh(cfg), encoding="utf-8")
    os.chmod(tmp_sh, 0o755)
    tmp_sh.replace(script_path)

    WIVRN_CONFIG_FILE.parent.mkdir(parents=True, exist_ok=True)
    gpu_vendor = detect_gpu_vendor()
    default_encoder = "vaapi" if gpu_vendor == "amd" else "nvenc"
    data: dict[str, object] = {"encoder": default_encoder, "debug-gui": False}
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
    tmp_cfg = WIVRN_CONFIG_FILE.with_suffix(".tmp")
    tmp_cfg.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    tmp_cfg.replace(WIVRN_CONFIG_FILE)
    return True, f"Updated compact {script_path} and wired {WIVRN_CONFIG_FILE}"


@dataclass
class VrStatus:
    wivrn_server_active: bool = False
    wivrn_dashboard_active: bool = False
    wayvr_active: bool = False
    vrchat_active: bool = False
    slimevr_active: bool = False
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
    slimevr_active = _pgrep_exact("slimevr", full=True) or (Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}") / "SlimeVRRpc").exists()
    return VrStatus(
        wivrn_server_active=_pgrep_exact("wivrn-server"),
        wivrn_dashboard_active=_pgrep_exact("wivrn-dashboard"),
        wayvr_active=_systemd_user_active("wayvr-overlay.service") or _pgrep_exact("wayvr"),
        vrchat_active=_pgrep_exact("VRChat.exe", full=True) or _pgrep_exact("438100", full=True),
        slimevr_active=slimevr_active,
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
        return False, "WayVR binary not found. Run setup in Getting Started."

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
    parts = shlex.split(cmd_str)
    subprocess.Popen(parts, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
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
