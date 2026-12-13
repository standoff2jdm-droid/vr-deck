"""Read-only diagnostics report for bug reports and the GUI 'Copy diagnostics' action."""
from __future__ import annotations

import datetime as dt
import os
import platform
import sys
from typing import Optional, Sequence

from . import __version__
from .config import (
    CONFIG_FILE,
    WIVRN_CONFIG_FILE,
    WIVRN_SESSION_SCRIPT,
    AppConfig,
    autostart_enabled,
)
from .preflight import CheckResult, detect_distro_id, detect_gpu_vendor
from .telemetry import detect_cpu_vendor


def _qt_version() -> str:
    try:
        import PySide6  # noqa: F401

        return PySide6.__version__
    except Exception:
        return "not installed"


def build_diagnostics_report(
    cfg: AppConfig,
    results: Optional[Sequence[CheckResult]] = None,
    *,
    extra: Optional[Sequence[str]] = None,
) -> str:
    """Build a compact plain-text snapshot safe to paste into a GitHub issue."""
    session = os.environ.get("XDG_SESSION_TYPE") or ("wayland" if os.environ.get("WAYLAND_DISPLAY") else "x11")
    lines = [
        f"VR Deck {__version__}",
        f"Generated: {dt.datetime.now().isoformat(timespec='seconds')}",
        f"OS: {platform.platform()}",
        f"Distro family: {detect_distro_id()}",
        f"Python: {sys.version.split()[0]}",
        f"PySide6: {_qt_version()}",
        f"Session: {session} (desktop={os.environ.get('XDG_CURRENT_DESKTOP') or os.environ.get('DESKTOP_SESSION') or '?'})",
        f"CPU: {detect_cpu_vendor()}",
        f"GPU: {detect_gpu_vendor()}",
        "",
        "Settings:",
        f"  language={cfg.language} hr_source={cfg.hr_source} stats={cfg.enable_stats} chatbox={cfg.enable_chatbox}",
        f"  vrchat={cfg.vrchat_host}:{cfg.vrchat_port} http={cfg.http_bind}:{cfg.http_port} interval={cfg.osc_interval_sec}s",
        f"  onboarding_completed={cfg.onboarding_completed} autostart={autostart_enabled()}",
        f"  wivrn_build={cfg.wivrn_build_mode} wayvr_build={cfg.wayvr_build_mode} slimevr={cfg.slimevr_mode}",
        "",
        "Paths:",
        f"  config: {CONFIG_FILE} (exists={CONFIG_FILE.is_file()})",
        f"  wivrn config: {WIVRN_CONFIG_FILE} (exists={WIVRN_CONFIG_FILE.is_file()})",
        f"  session hook: {WIVRN_SESSION_SCRIPT} (exists={WIVRN_SESSION_SCRIPT.is_file()})",
    ]
    if results:
        lines += ["", "Environment checks:"]
        for res in results:
            lines.append(f"  [{res.status.upper():5}] {res.check_id}: {res.title} — {res.summary}")
    if extra:
        lines += ["", *extra]
    return "\n".join(lines).rstrip() + "\n"
