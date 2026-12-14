"""VR Session launcher, runtime status pills, and compact wivrn-session.sh tab."""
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
    QScrollArea,
    QVBoxLayout,
    QWidget,
)

from ..config import AppConfig, WAYVR_CONFIG_DIR, autostart_enabled, set_autostart
from ..i18n import detect_language, tr
from ..vr_session import VrStatus
from .widgets import StatusPill


class VrSessionTab(QWidget):
    """Control WiVRn, WayVR overlay, VRChat, Companion app, and compact wivrn-session.sh."""

    def __init__(
        self,
        get_config: Callable[[], AppConfig],
        on_save_config: Callable[[AppConfig], None],
        on_start_suite: Callable[[], None],
        on_start_wayvr: Callable[[], None],
        on_stop_overlays: Callable[[], None],
        on_launch_vrchat: Callable[[], None],
        on_launch_slimevr: Callable[[], None],
        on_launch_dashboard: Callable[[], None],
        on_wire_hook: Callable[[], None],
        on_log: Callable[[str], None],
        parent: QWidget | None = None,
    ) -> None:
        super().__init__(parent)
        self._get_config = get_config
        self._on_save_config = on_save_config
        self._on_log = on_log
        self._last_status = VrStatus()
        self._last_status_key: tuple[VrStatus, str] | None = None

        outer = QVBoxLayout(self)
        outer.setContentsMargins(10, 10, 10, 10)
        scroll = QScrollArea()
        scroll.setWidgetResizable(True)
        body = QWidget()
        root = QVBoxLayout(body)
        root.setContentsMargins(6, 4, 8, 8)
        root.setSpacing(12)

        self.status_box = QGroupBox()
        grid = QGridLayout(self.status_box)
        grid.setHorizontalSpacing(14)
        grid.setVerticalSpacing(10)

        self._pills: dict[str, StatusPill] = {}
        self._pill_labels: dict[str, QLabel] = {}
        for idx, key in enumerate(("wivrn_server", "wivrn_dash", "wayvr", "vrchat", "slimevr", "companion", "ext_osc")):
            r, c = divmod(idx, 3)
            cell = QHBoxLayout()
            lbl = QLabel()
            lbl.setStyleSheet("font-weight: 600;")
            pill = StatusPill("--", "muted")
            pill.setFixedWidth(96)
            self._pill_labels[key] = lbl
            self._pills[key] = pill
            cell.addWidget(lbl)
            cell.addStretch(1)
            cell.addWidget(pill)
            wrap = QWidget()
            wrap.setLayout(cell)
            grid.addWidget(wrap, r, c)
        root.addWidget(self.status_box)

        self.actions_box = QGroupBox()
        a_layout = QHBoxLayout(self.actions_box)
        a_layout.setSpacing(8)

        self.btn_start_all = QPushButton()
        self.btn_start_all.setObjectName("Success")
        self.btn_start_all.clicked.connect(on_start_suite)

        self.btn_wayvr = QPushButton()
        self.btn_wayvr.setObjectName("Primary")
        self.btn_wayvr.clicked.connect(on_start_wayvr)

        self.btn_vrc = QPushButton()
        self.btn_vrc.clicked.connect(on_launch_vrchat)

        self.btn_slimevr = QPushButton()
        self.btn_slimevr.clicked.connect(on_launch_slimevr)

        self.btn_dash = QPushButton()
        self.btn_dash.clicked.connect(on_launch_dashboard)

        self.btn_stop = QPushButton()
        self.btn_stop.setObjectName("Danger")
        self.btn_stop.clicked.connect(on_stop_overlays)

        for b in (self.btn_start_all, self.btn_wayvr, self.btn_vrc, self.btn_slimevr, self.btn_dash, self.btn_stop):
            a_layout.addWidget(b, 1)
        root.addWidget(self.actions_box)

        self.cfg_box = QGroupBox()
        form = QFormLayout(self.cfg_box)
        form.setFieldGrowthPolicy(QFormLayout.FieldGrowthPolicy.ExpandingFieldsGrow)
        form.setLabelAlignment(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
        form.setSpacing(10)

        cfg = self._get_config()
        self.chk_wayvr = QCheckBox()
        self.chk_wayvr.setChecked(cfg.auto_start_wayvr)
        self.chk_osc = QCheckBox()
        self.chk_osc.setChecked(cfg.auto_start_osc)
        self.chk_slimevr = QCheckBox()
        self.chk_slimevr.setChecked(cfg.auto_start_slimevr)
        self.chk_game = QCheckBox()
        self.chk_game.setChecked(cfg.auto_launch_game)
        self.chk_autostart = QCheckBox()
        self.chk_autostart.setChecked(autostart_enabled())
        self.chk_autostart.toggled.connect(self._toggle_autostart)

        self.ed_steam = QLineEdit(cfg.steam_launch_cmd)
        comp_row = QHBoxLayout()
        self.ed_comp = QLineEdit(cfg.companion_cmd)
        self.btn_browse = QPushButton()
        self.btn_browse.clicked.connect(self._browse_companion)
        comp_row.addWidget(self.ed_comp, 1)
        comp_row.addWidget(self.btn_browse)

        self.ed_slimevr = QLineEdit(cfg.slimevr_cmd)

        self.lbl_game_cmd = QLabel()
        self.lbl_comp_cmd = QLabel()
        self.lbl_slimevr_cmd = QLabel()
        form.addRow("", self.chk_wayvr)
        form.addRow("", self.chk_osc)
        form.addRow("", self.chk_slimevr)
        form.addRow("", self.chk_game)
        form.addRow("", self.chk_autostart)
        form.addRow(self.lbl_game_cmd, self.ed_steam)
        form.addRow(self.lbl_comp_cmd, comp_row)
        form.addRow(self.lbl_slimevr_cmd, self.ed_slimevr)

        btn_row = QHBoxLayout()
        self.btn_save = QPushButton()
        self.btn_save.setObjectName("Primary")
        self.btn_save.clicked.connect(self._save)
        self.btn_hook = QPushButton()
        self.btn_hook.clicked.connect(on_wire_hook)
        btn_row.addWidget(self.btn_save)
        btn_row.addWidget(self.btn_hook)
        btn_row.addStretch(1)
        form.addRow("", btn_row)
        root.addWidget(self.cfg_box)

        self.tweaks_box = QGroupBox()
        t_form = QFormLayout(self.tweaks_box)
        t_form.setFieldGrowthPolicy(QFormLayout.FieldGrowthPolicy.ExpandingFieldsGrow)
        t_form.setLabelAlignment(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
        t_form.setSpacing(10)

        self.ed_tz = QLineEdit("Europe/Moscow, Asia/Vladivostok")
        self.ed_kbd = QLineEdit("us, ru")
        self._load_wayvr_tweaks()
        self.lbl_tz = QLabel()
        self.lbl_kbd = QLabel()
        self.btn_apply_tweaks = QPushButton()
        self.btn_apply_tweaks.clicked.connect(lambda: self._save_wayvr_tweaks(on_start_wayvr))

        t_form.addRow(self.lbl_tz, self.ed_tz)
        t_form.addRow(self.lbl_kbd, self.ed_kbd)
        t_form.addRow("", self.btn_apply_tweaks)
        root.addWidget(self.tweaks_box)
        root.addStretch(1)

        scroll.setWidget(body)
        outer.addWidget(scroll)
        self.retranslate(detect_language(cfg.language))

    def retranslate(self, lang: str) -> None:
        self.status_box.setTitle(tr(lang, "vr.status_group"))
        title_map = {
            "wivrn_server": "vr.srv",
            "wivrn_dash": "vr.dash",
            "wayvr": "vr.wayvr",
            "vrchat": "vr.vrc",
            "slimevr": "vr.slimevr",
            "companion": "vr.comp",
            "ext_osc": "vr.ext_osc",
        }
        for k, tkey in title_map.items():
            self._pill_labels[k].setText(tr(lang, tkey))

        self.actions_box.setTitle(tr(lang, "vr.controls_group"))
        self.btn_start_all.setText(tr(lang, "vr.btn_start_all"))
        self.btn_wayvr.setText(tr(lang, "vr.btn_wayvr"))
        self.btn_vrc.setText(tr(lang, "vr.btn_vrc"))
        self.btn_slimevr.setText(tr(lang, "vr.btn_slimevr"))
        self.btn_dash.setText(tr(lang, "vr.btn_dash"))
        self.btn_stop.setText(tr(lang, "vr.btn_stop"))

        self.cfg_box.setTitle(tr(lang, "vr.hook_group"))
        self.chk_wayvr.setText(tr(lang, "vr.auto_wayvr"))
        self.chk_osc.setText(tr(lang, "vr.auto_osc"))
        self.chk_slimevr.setText(tr(lang, "vr.auto_slimevr"))
        self.chk_game.setText(tr(lang, "vr.auto_vrc"))
        self.chk_autostart.setText(tr(lang, "vr.autostart"))
        self.lbl_game_cmd.setText(tr(lang, "vr.game_cmd"))
        self.lbl_comp_cmd.setText(tr(lang, "vr.comp_cmd"))
        self.ed_comp.setPlaceholderText(tr(lang, "vr.comp_ph"))
        self.lbl_slimevr_cmd.setText(tr(lang, "vr.slimevr_cmd"))
        self.ed_slimevr.setPlaceholderText(tr(lang, "vr.slimevr_ph"))
        self.btn_browse.setText(tr(lang, "vr.browse"))
        self.btn_save.setText(tr(lang, "vr.save_session"))
        self.btn_hook.setText(tr(lang, "vr.write_compact"))

        self.tweaks_box.setTitle(tr(lang, "vr.tweaks_group"))
        self.lbl_tz.setText(tr(lang, "vr.tz_lbl"))
        self.lbl_kbd.setText(tr(lang, "vr.kbd_lbl"))
        self.btn_apply_tweaks.setText(tr(lang, "vr.apply_tweaks"))
        self.update_status(self._last_status)

    def _toggle_autostart(self, checked: bool) -> None:
        ok, msg = set_autostart(checked)
        self._on_log(f"[session] {msg}")
        if not ok:
            self.chk_autostart.blockSignals(True)
            self.chk_autostart.setChecked(not checked)
            self.chk_autostart.blockSignals(False)

    def _browse_companion(self) -> None:
        path, _ = QFileDialog.getOpenFileName(self, "VRCX-0 / Companion", str(Path.home()))
        if path:
            self.ed_comp.setText(path)

    def _save(self) -> None:
        cfg = self._get_config()
        cfg.auto_start_wayvr = self.chk_wayvr.isChecked()
        cfg.auto_start_osc = self.chk_osc.isChecked()
        cfg.auto_start_slimevr = self.chk_slimevr.isChecked()
        cfg.auto_launch_game = self.chk_game.isChecked()
        cfg.steam_launch_cmd = self.ed_steam.text().strip() or "steam steam://launch/438100/VR"
        cfg.companion_cmd = self.ed_comp.text().strip()
        cfg.slimevr_cmd = self.ed_slimevr.text().strip()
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
        try:
            p.parent.mkdir(parents=True, exist_ok=True)
        except OSError as exc:
            self._on_log(f"[wayvr-cfg] mkdir error {p}: {exc}")
            return
        data: dict[str, object] = {}
        if p.is_file():
            try:
                loaded = json.loads(p.read_text(encoding="utf-8"))
                if isinstance(loaded, dict):
                    data = loaded
            except Exception as exc:
                self._on_log(f"[wayvr-cfg] parse error {p}: {exc}")
                return
        tz = [x.strip() for x in self.ed_tz.text().split(",") if x.strip()]
        kbd = [x.strip() for x in self.ed_kbd.text().split(",") if x.strip()]
        if tz:
            data["timezones"] = tz
        if kbd:
            data["keyboard_layouts"] = kbd
        try:
            tmp = p.with_suffix(".tmp")
            tmp.write_text(json.dumps(data, indent=2), encoding="utf-8")
            os.chmod(tmp, 0o644)
            tmp.replace(p)
        except OSError as exc:
            self._on_log(f"[wayvr-cfg] write error {p}: {exc}")
            return
        self._on_log(f"[wayvr-cfg] updated timezones={tz}, keyboard_layouts={kbd}")
        if self._last_status.wayvr_active:
            on_restart_wayvr()

    def update_status(self, st: VrStatus) -> None:
        self._last_status = st
        lang = detect_language(self._get_config().language)
        key = (st, lang)
        if key == self._last_status_key:
            return
        self._last_status_key = key
        mapping = {
            "wivrn_server": (st.wivrn_server_active, "vr.on", "vr.off", "ok", "muted"),
            "wivrn_dash": (st.wivrn_dashboard_active, "vr.open", "vr.closed", "info", "muted"),
            "wayvr": (st.wayvr_active, "vr.running", "vr.stopped", "ok", "muted"),
            "vrchat": (st.vrchat_active, "vr.ingame", "vr.idle", "ok", "muted"),
            "slimevr": (st.slimevr_active, "vr.running", "vr.stopped", "ok", "muted"),
            "companion": (st.companion_active, "vr.active", "vr.idle", "info", "muted"),
            "ext_osc": (st.external_osc_active, "vr.external", "vr.none", "warn", "muted"),
        }
        for key, (flag, on_k, off_k, on_st, off_st) in mapping.items():
            self._pills[key].set_state(on_st if flag else off_st, tr(lang, on_k if flag else off_k))
