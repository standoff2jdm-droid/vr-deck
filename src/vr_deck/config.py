"""Configuration persistence and legacy hr-osc migration for vr-deck."""
from __future__ import annotations

import json
import os
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

from miband7_ble_hr import miband7_ble as _ble_mod, save_miband7_config


def xdg_config_home() -> Path:
    return Path(os.environ.get("XDG_CONFIG_HOME") or (Path.home() / ".config"))


def xdg_state_home() -> Path:
    return Path(os.environ.get("XDG_STATE_HOME") or (Path.home() / ".local" / "state"))


def xdg_data_home() -> Path:
    return Path(os.environ.get("XDG_DATA_HOME") or (Path.home() / ".local" / "share"))


CONFIG_DIR = xdg_config_home() / "vr-deck"
CONFIG_FILE = CONFIG_DIR / "config.json"
LEGACY_HR_OSC_DIR = xdg_config_home() / "hr-osc"
LEGACY_MIBAND7_FILE = LEGACY_HR_OSC_DIR / "miband7.json"
LEGACY_PULSOID_FILE = LEGACY_HR_OSC_DIR / "pulsoid_token"
WIVRN_CONFIG_FILE = xdg_config_home() / "wivrn" / "config.json"
WAYVR_CONFIG_DIR = xdg_config_home() / "wayvr"
WIVRN_SESSION_SCRIPT = Path.home() / ".local" / "bin" / "wivrn-session.sh"


@dataclass
class AppConfig:
    """Persistent user preferences for vr-deck."""

    language: str = "auto"  # auto | ru | en
    hr_source: str = "miband7"  # none | ble_hr | miband7 | pulsoid | http | fake
    vrchat_host: str = "127.0.0.1"
    vrchat_port: int = 9000
    http_bind: str = "127.0.0.1"
    http_port: int = 8787
    ble_hr_mac: str = ""
    miband7_mac: str = ""
    miband7_auth_key: str = ""
    pulsoid_token: str = ""
    osc_interval_sec: float = 3.0
    hr_timeout_sec: float = 15.0

    enable_params: bool = True
    enable_chatbox: bool = True
    enable_stats: bool = True
    chatbox_compact: bool = False
    chatbox_show_hr: bool = True
    chatbox_show_hmd: bool = True
    chatbox_show_cpu: bool = True
    chatbox_show_gpu: bool = True
    chatbox_custom_note: str = ""

    auto_start_wayvr: bool = True
    auto_start_osc: bool = True
    auto_start_slimevr: bool = False
    auto_launch_game: bool = True
    steam_launch_cmd: str = "steam steam://launch/438100/VR"
    companion_cmd: str = ""
    slimevr_cmd: str = ""

    wayvr_bin: str = "~/.local/bin/wayvr"
    wivrn_build_mode: str = "patched"  # patched | stock
    wayvr_build_mode: str = "patched"  # patched | stock
    vrcx_mode: str = "skip"  # skip | build_src | appimage
    slimevr_mode: str = "skip"  # skip | appimage | flatpak | aur

    minimize_to_tray: bool = True
    start_minimized: bool = False
    onboarding_completed: bool = False


def normalize_hex_key(raw: str) -> str:
    cleaned = raw.strip().lower().removeprefix("0x")
    return "".join(ch for ch in cleaned if ch in "0123456789abcdef")


def _read_json(path: Path) -> dict[str, Any]:
    if not path.is_file():
        return {}
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else {}
    except (OSError, json.JSONDecodeError):
        return {}


def load_config(path: Path = CONFIG_FILE) -> AppConfig:
    """Load config.json, migrating any existing hr-osc Mi Band 7 / Pulsoid / VRCX-0 paths."""
    raw = _read_json(path)
    cfg = AppConfig()
    for field_name in AppConfig.__dataclass_fields__:
        if field_name in raw:
            expected_type = type(getattr(cfg, field_name))
            val = raw[field_name]
            try:
                if expected_type is bool:
                    setattr(cfg, field_name, bool(val))
                elif expected_type is int:
                    setattr(cfg, field_name, int(val))
                elif expected_type is float:
                    setattr(cfg, field_name, float(val))
                else:
                    setattr(cfg, field_name, str(val))
            except (TypeError, ValueError):
                pass

    if not cfg.miband7_auth_key or not cfg.miband7_mac:
        for cand in (_ble_mod.CONFIG_FILE, LEGACY_MIBAND7_FILE):
            legacy = _read_json(cand)
            if not cfg.miband7_mac and legacy.get("mac"):
                cfg.miband7_mac = str(legacy["mac"]).strip().upper()
            if not cfg.miband7_auth_key and legacy.get("auth_key"):
                cfg.miband7_auth_key = normalize_hex_key(str(legacy["auth_key"]))
            if cfg.miband7_auth_key and cfg.miband7_mac:
                break

    if not cfg.pulsoid_token and LEGACY_PULSOID_FILE.is_file():
        try:
            cfg.pulsoid_token = LEGACY_PULSOID_FILE.read_text(encoding="utf-8").strip()
        except OSError:
            pass

    if not cfg.companion_cmd and not raw:
        vrcx_candidates = [Path("/usr/bin/vrcx-0"), Path.home() / ".local" / "bin" / "vrcx-0"]
        vrcx_candidates += sorted((Path.home() / "Загрузки").glob("VRCX-0*.AppImage"))
        vrcx_candidates += sorted((Path.home() / "Downloads").glob("VRCX-0*.AppImage"))
        for candidate in vrcx_candidates:
            if candidate.is_file() and os.access(candidate, os.X_OK):
                cfg.companion_cmd = str(candidate)
                cfg.vrcx_mode = "appimage"
                break

    if not cfg.slimevr_cmd:
        for candidate in (Path.home() / ".local" / "bin" / "slimevr", Path("/usr/bin/slimevr"), Path("/opt/slimevr/slimevr")):
            if candidate.is_file() and os.access(candidate, os.X_OK):
                cfg.slimevr_cmd = str(candidate)
                cfg.slimevr_mode = "appimage"
                break

    return cfg


def save_config(cfg: AppConfig, path: Path = CONFIG_FILE) -> None:
    """Persist vr-deck config and sync legacy hr-osc miband7.json for CLI interop."""
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(asdict(cfg), indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    os.chmod(tmp, 0o600)
    tmp.replace(path)

    if cfg.miband7_auth_key:
        save_miband7_config(cfg.miband7_auth_key, cfg.miband7_mac or None)
        if LEGACY_HR_OSC_DIR.exists():
            os.chmod(LEGACY_HR_OSC_DIR, 0o700)
            payload = {"auth_key": normalize_hex_key(cfg.miband7_auth_key)}
            if cfg.miband7_mac:
                payload["mac"] = cfg.miband7_mac.strip().upper()
            mb_tmp = LEGACY_MIBAND7_FILE.with_suffix(".tmp")
            mb_tmp.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
            os.chmod(mb_tmp, 0o600)
            mb_tmp.replace(LEGACY_MIBAND7_FILE)
