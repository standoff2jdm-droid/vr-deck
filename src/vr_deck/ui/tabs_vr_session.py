"""VR Session launcher, service control, and WiVRn/WayVR quick settings tab."""
from __future__ import annotations

import json
import os
from pathlib import Path
from typing import Callable

from PySide6.QtCore import Qt
from PySide6.QtWidgets import (
    QCheckBox,
    QFileDialog,
    QFormLayout,
    QGridLayout,
    QGroupBox,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPushButton,
    QVBoxLayout,
    QWidget,
)

from ..config import AppConfig, WAYVR_CONFIG_DIR
from ..vr_session import VrStatus
from .widgets import StatusPill


class VrSessionTab(QWidget):
    """Control WiVRn, WayVR overlay, VRChat launch, Companion app, and Watch presets."""

    def __init__(
        self,
        get_config: Callable[[], AppConfig],
        on_save_config: Callable[[AppConfig], None],
        on_start_suite: Callable[[], None],
        on_start_wayvr: Callable[[], None],
        on_stop_overlays: Callable[[], None],
        on_launch_vrchat: Callable[[], None],
        on_launch_dashboard: Callable[[], None],
        on_wire_hook: Callable[[], None],
        on_log: Callable[[str], None],
        parent: QWidget | None = None,
    ) -> None:
        super().__init__(parent)
        self._get_config = get_config
        self._on_save_config = on_save_config
        self._on_log = on_log

        root = QVBoxLayout(self)
        root.setContentsMargins(14, 14, 14, 14)
        root.setSpacing(12)

        status_box = QGroupBox("Live VR Runtime Status")
        grid = QGridLayout(status_box)
        grid.setHorizontalSpacing(14)
        grid.setVerticalSpacing(10)

        self._pills: dict[str, StatusPill] = {}
        labels = [
            ("wivrn_server", "WiVRn Server"),
            ("wivrn_dash", "WiVRn Dashboard"),
            ("wayvr", "WayVR Overlay"),
            ("vrchat", "VRChat"),
            ("companion", "Companion (VRCX-0)"),
            ("ext_osc", "External OSC Unit"),
        ]
        for idx, (key, title) in enumerate(labels):
            r, c = divmod(idx, 3)
            cell = QHBoxLayout()
            lbl = QLabel(title)
            lbl.setStyleSheet("font-weight: 600;")
            pill = StatusPill("OFFLINE", "muted")
            self._pills[key] = pill
            cell.addWidget(lbl)
            cell.addStretch(1)
            cell.addWidget(pill)
            wrap = QWidget()
            wrap.setLayout(cell)
            grid.addWidget(wrap, r, c)
        root.addWidget(status_box)

        actions_box = QGroupBox("Launch & Session Control")
        a_layout = QHBoxLayout(actions_box)
        a_layout.setSpacing(10)

        btn_start_all = QPushButton("Start Full VR Suite")
        btn_start_all.setObjectName("Success")
        btn_start_all.clicked.connect(on_start_suite)

        btn_wayvr = QPushButton("Start / Restart WayVR")
        btn_wayvr.setObjectName("Primary")
        btn_wayvr.clicked.connect(on_start_wayvr)

        btn_vrc = QPushButton("Launch VRChat")
        btn_vrc.clicked.connect(on_launch_vrchat)

        btn_dash = QPushButton("Open WiVRn Dashboard")
        btn_dash.clicked.connect(on_launch_dashboard)

        btn_stop = QPushButton("Stop WayVR & OSC")
        btn_stop.setObjectName("Danger")
        btn_stop.clicked.connect(on_stop_overlays)

        for b in (btn_start_all, btn_wayvr, btn_vrc, btn_dash, btn_stop):
            a_layout.addWidget(b)
        root.addWidget(actions_box)

        cfg_box = QGroupBox("WiVRn Headset-Connect Hook & Companion Settings")
        form = QFormLayout(cfg_box)
        form.setSpacing(10)

        cfg = self._get_config()
        self.chk_wayvr = QCheckBox("Automatically start/restart WayVR overlay")
        self.chk_wayvr.setChecked(cfg.auto_start_wayvr)
        self.chk_osc = QCheckBox("Automatically start OSC telemetry & heart rate bridge")
        self.chk_osc.setChecked(cfg.auto_start_osc)
        self.chk_game = QCheckBox("Automatically launch VRChat (Steam AppID 438100)")
        self.chk_game.setChecked(cfg.auto_launch_game)

        self.ed_steam = QLineEdit(cfg.steam_launch_cmd)
        comp_row = QHBoxLayout()
        self.ed_comp = QLineEdit(cfg.companion_cmd)
        self.ed_comp.setPlaceholderText("Optional: path to VRCX-0 AppImage or script")
        btn_browse = QPushButton("Browse...")
        btn_browse.clicked.connect(self._browse_companion)
        comp_row.addWidget(self.ed_comp, 1)
        comp_row.addWidget(btn_browse)

        self.ed_wayvr_bin = QLineEdit(cfg.wayvr_bin)

        form.addRow("", self.chk_wayvr)
        form.addRow("", self.chk_osc)
        form.addRow("", self.chk_game)
        form.addRow("VR Game Command:", self.ed_steam)
        form.addRow("Companion App:", comp_row)
        form.addRow("WayVR Binary:", self.ed_wayvr_bin)

        btn_row = QHBoxLayout()
        btn_save = QPushButton("Save Session Settings")
        btn_save.setObjectName("Primary")
        btn_save.clicked.connect(self._save)
        btn_hook = QPushButton("Write `vr-deck session-hook` into WiVRn config.json")
        btn_hook.clicked.connect(on_wire_hook)
        btn_row.addWidget(btn_save)
        btn_row.addWidget(btn_hook)
        btn_row.addStretch(1)
        form.addRow("", btn_row)
        root.addWidget(cfg_box)

        wayvr_tweaks = QGroupBox("WayVR Watch & Input Tweaks (~/.config/wayvr/conf.d)")
        t_form = QFormLayout(wayvr_tweaks)
        self.ed_tz = QLineEdit("Europe/Moscow, Asia/Vladivostok")
        self.ed_kbd = QLineEdit("us, ru")
        self._load_wayvr_tweaks()
        t_form.addRow("Watch Timezones (comma):", self.ed_tz)
        t_form.addRow("Keyboard Layouts (comma):", self.ed_kbd)
        btn_apply_tweaks = QPushButton("Apply to WayVR Config & Restart Overlay if Active")
        btn_apply_tweaks.clicked.connect(lambda: self._save_wayvr_tweaks(on_start_wayvr))
        t_form.addRow("", btn_apply_tweaks)
        root.addWidget(wayvr_tweaks)
        root.addStretch(1)

    def _browse_companion(self) -> None:
        path, _ = QFileDialog.getOpenFileName(
            self, "Select Companion Executable (e.g., VRCX-0 AppImage)", str(Path.home())
        )
        if path:
            self.ed_comp.setText(path)

    def _save(self) -> None:
        cfg = self._get_config()
        cfg.auto_start_wayvr = self.chk_wayvr.isChecked()
        cfg.auto_start_osc = self.chk_osc.isChecked()
        cfg.auto_launch_game = self.chk_game.isChecked()
        cfg.steam_launch_cmd = self.ed_steam.text().strip() or "steam steam://launch/438100/VR"
        cfg.companion_cmd = self.ed_comp.text().strip()
        cfg.wayvr_bin = self.ed_wayvr_bin.text().strip() or "~/.local/bin/wayvr"
        self._on_save_config(cfg)
        self._on_log("[session] saved VR launch settings")

    def _wayvr_saved_cfg_path(self) -> Path:
        return WAYVR_CONFIG_DIR / "conf.d" / "zz-saved-config.json5"

    def _load_wayvr_tweaks(self) -> None:
        p = self._wayvr_saved_cfg_path()
        if not p.is_file():
            return
        try:
            data = json.loads(p.read_text(encoding="utf-8"))
            if isinstance(data.get("timezones"), list):
                self.ed_tz.setText(", ".join(str(x) for x in data["timezones"]))
            if isinstance(data.get("keyboard_layouts"), list):
                self.ed_kbd.setText(", ".join(str(x) for x in data["keyboard_layouts"]))
        except Exception:
            pass

    def _save_wayvr_tweaks(self, on_restart_wayvr: Callable[[], None]) -> None:
        p = self._wayvr_saved_cfg_path()
        p.parent.mkdir(parents=True, exist_ok=True)
        data: dict[str, object] = {}
        if p.is_file():
            try:
                loaded = json.loads(p.read_text(encoding="utf-8"))
                if isinstance(loaded, dict):
                    data = loaded
            except Exception as exc:
                self._on_log(f"[wayvr-cfg] cannot parse {p}: {exc}")
                return
        tz = [x.strip() for x in self.ed_tz.text().split(",") if x.strip()]
        kbd = [x.strip() for x in self.ed_kbd.text().split(",") if x.strip()]
        if tz:
            data["timezones"] = tz
        if kbd:
            data["keyboard_layouts"] = kbd
        tmp = p.with_suffix(".tmp")
        tmp.write_text(json.dumps(data, indent=2), encoding="utf-8")
        os.chmod(tmp, 0o644)
        tmp.replace(p)
        self._on_log(f"[wayvr-cfg] updated {p} (timezones={tz}, keyboard_layouts={kbd})")
        if self._pills["wayvr"].text() == "RUNNING":
            on_restart_wayvr()

    def update_status(self, st: VrStatus) -> None:
        mapping = {
            "wivrn_server": (st.wivrn_server_active, "ONLINE", "OFFLINE", "ok", "muted"),
            "wivrn_dash": (st.wivrn_dashboard_active, "OPEN", "CLOSED", "info", "muted"),
            "wayvr": (st.wayvr_active, "RUNNING", "STOPPED", "ok", "muted"),
            "vrchat": (st.vrchat_active, "IN GAME", "NOT RUNNING", "ok", "muted"),
            "companion": (st.companion_active, "ACTIVE", "IDLE", "info", "muted"),
            "ext_osc": (st.external_osc_active, "EXTERNAL", "NONE", "warn", "muted"),
        }
        for key, (flag, on_txt, off_txt, on_st, off_st) in mapping.items():
            self._pills[key].set_state(on_st if flag else off_st, on_txt if flag else off_txt)
