"""Clean Settings & Logs tab: simple toggles, detected software, wizard launcher, and collapsible logs."""
from __future__ import annotations

from typing import Callable

from PySide6.QtCore import Qt, Signal
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QComboBox,
    QFormLayout,
    QFrame,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPlainTextEdit,
    QPushButton,
    QScrollArea,
    QVBoxLayout,
    QWidget,
)

from ..config import AppConfig, autostart_enabled, set_autostart
from ..diagnostics import build_diagnostics_report
from ..i18n import tr
from ..preflight import detect_installed_software, run_preflight_checks
from .widgets import CollapsibleSection, StatusPill


class SettingsTab(QWidget):
    """Minimal, jargon-free Settings tab with embedded collapsible activity logs."""

    language_changed = Signal(str)
    open_wizard_requested = Signal()

    def __init__(
        self,
        get_cfg: Callable[[], AppConfig],
        save_cfg: Callable[[AppConfig], None],
        append_log: Callable[[str], None],
        parent: QWidget | None = None,
    ) -> None:
        super().__init__(parent)
        self._get_cfg = get_cfg
        self._save_cfg = save_cfg
        self._append_log = append_log
        self._lang = "ru"
        self._syncing = False
        self._log_lines: list[tuple[str, str]] = []  # (source, line)

        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)

        scroll = QScrollArea()
        scroll.setWidgetResizable(True)
        body = QWidget()
        body.setObjectName("ScrollBody")
        layout = QVBoxLayout(body)
        layout.setContentsMargins(20, 16, 20, 20)
        layout.setSpacing(16)
        scroll.setWidget(body)
        outer.addWidget(scroll)

        # --- 1. What to start with Launch VR ---
        launch_card = QFrame()
        launch_card.setObjectName("Card")
        lc_lay = QVBoxLayout(launch_card)
        lc_lay.setContentsMargins(16, 14, 16, 14)
        lc_lay.setSpacing(8)

        self.lbl_launch_title = QLabel()
        self.lbl_launch_title.setObjectName("SectionTitle")
        lc_lay.addWidget(self.lbl_launch_title)

        self.chk_wayvr = QCheckBox()
        self.chk_osc = QCheckBox()
        self.chk_vrchat = QCheckBox()
        self.chk_slimevr = QCheckBox()
        for w in (self.chk_wayvr, self.chk_osc, self.chk_vrchat, self.chk_slimevr):
            w.stateChanged.connect(self._save_fields)
            lc_lay.addWidget(w)

        self.cmd_section = CollapsibleSection("", expanded=False)
        cmd_form = QFormLayout()
        cmd_form.setSpacing(8)
        self.ed_steam_cmd = QLineEdit()
        self.ed_slimevr_cmd = QLineEdit()
        self.ed_companion_cmd = QLineEdit()
        for ed in (self.ed_steam_cmd, self.ed_slimevr_cmd, self.ed_companion_cmd):
            ed.editingFinished.connect(self._save_fields)
        cmd_form.addRow("VRChat:", self.ed_steam_cmd)
        cmd_form.addRow("SlimeVR:", self.ed_slimevr_cmd)
        cmd_form.addRow("Companion:", self.ed_companion_cmd)
        cmd_wrap = QWidget()
        cmd_wrap.setLayout(cmd_form)
        self.cmd_section.body_layout.addWidget(cmd_wrap)
        lc_lay.addWidget(self.cmd_section)
        layout.addWidget(launch_card)

        # --- 2. App & System ---
        app_card = QFrame()
        app_card.setObjectName("Card")
        ac_lay = QVBoxLayout(app_card)
        ac_lay.setContentsMargins(16, 14, 16, 14)
        ac_lay.setSpacing(10)

        self.lbl_app_title = QLabel()
        self.lbl_app_title.setObjectName("SectionTitle")
        ac_lay.addWidget(self.lbl_app_title)

        lang_row = QHBoxLayout()
        self.lbl_lang = QLabel()
        self.cmb_lang = QComboBox()
        self.cmb_lang.addItem("Русский", "ru")
        self.cmb_lang.addItem("English", "en")
        self.cmb_lang.currentIndexChanged.connect(self._on_lang_picked)
        lang_row.addWidget(self.lbl_lang)
        lang_row.addWidget(self.cmb_lang)
        lang_row.addStretch(1)
        ac_lay.addLayout(lang_row)

        self.chk_tray = QCheckBox()
        self.chk_tray.stateChanged.connect(self._save_fields)
        self.chk_autostart = QCheckBox()
        self.chk_autostart.stateChanged.connect(self._on_autostart_toggled)
        ac_lay.addWidget(self.chk_tray)
        ac_lay.addWidget(self.chk_autostart)

        self.lbl_sw_title = QLabel()
        self.lbl_sw_title.setObjectName("CardTitle")
        ac_lay.addWidget(self.lbl_sw_title)

        self.sw_row = QHBoxLayout()
        self.sw_row.setSpacing(6)
        self._sw_pills: dict[str, StatusPill] = {}
        for key, label in (("wivrn", "WiVRn"), ("wayvr", "WayVR"), ("xrizer", "xrizer"), ("steam", "VRChat"), ("slimevr", "SlimeVR")):
            p = StatusPill(label, "muted")
            self._sw_pills[key] = p
            self.sw_row.addWidget(p)
        self.sw_row.addStretch(1)
        ac_lay.addLayout(self.sw_row)

        btns_row = QHBoxLayout()
        btns_row.setSpacing(8)
        self.btn_wizard = QPushButton()
        self.btn_wizard.setObjectName("Primary")
        self.btn_wizard.clicked.connect(self.open_wizard_requested.emit)
        self.btn_diag = QPushButton()
        self.btn_diag.clicked.connect(self._on_copy_diag)
        btns_row.addWidget(self.btn_wizard)
        btns_row.addWidget(self.btn_diag)
        btns_row.addStretch(1)
        ac_lay.addLayout(btns_row)
        layout.addWidget(app_card)

        # --- 3. Collapsible Activity Logs ---
        self.logs_section = CollapsibleSection("", expanded=False)
        log_card = QFrame()
        log_card.setObjectName("Card")
        log_lay = QVBoxLayout(log_card)
        log_lay.setContentsMargins(14, 12, 14, 12)
        log_lay.setSpacing(8)

        ctrl = QHBoxLayout()
        ctrl.setSpacing(8)
        self.cmb_log_src = QComboBox()
        self.cmb_log_src.addItem("All", "all")
        self.cmb_log_src.addItem("VR Deck", "session")
        self.cmb_log_src.addItem("OSC", "osc")
        self.cmb_log_src.addItem("WayVR", "wayvr")
        self.cmb_log_src.currentIndexChanged.connect(self._render_logs)

        self.btn_copy_logs = QPushButton()
        self.btn_copy_logs.clicked.connect(self._on_copy_logs)
        self.btn_clear_logs = QPushButton()
        self.btn_clear_logs.clicked.connect(self._on_clear_logs)

        ctrl.addWidget(self.cmb_log_src)
        ctrl.addStretch(1)
        ctrl.addWidget(self.btn_copy_logs)
        ctrl.addWidget(self.btn_clear_logs)
        log_lay.addLayout(ctrl)

        self.txt_logs = QPlainTextEdit()
        self.txt_logs.setObjectName("LogView")
        self.txt_logs.setReadOnly(True)
        self.txt_logs.setMinimumHeight(200)
        log_lay.addWidget(self.txt_logs)

        self.logs_section.body_layout.addWidget(log_card)
        layout.addWidget(self.logs_section)
        layout.addStretch(1)

        self.load_from_config()
        self.refresh_detected_software()

    def load_from_config(self) -> None:
        self._syncing = True
        try:
            cfg = self._get_cfg()
            self.chk_wayvr.setChecked(cfg.auto_start_wayvr)
            self.chk_osc.setChecked(cfg.auto_start_osc)
            self.chk_vrchat.setChecked(cfg.auto_launch_game)
            self.chk_slimevr.setChecked(cfg.auto_start_slimevr)
            self.ed_steam_cmd.setText(cfg.steam_launch_cmd)
            self.ed_slimevr_cmd.setText(cfg.slimevr_cmd)
            self.ed_companion_cmd.setText(cfg.companion_cmd)
            self.chk_tray.setChecked(cfg.minimize_to_tray)
            self.chk_autostart.setChecked(autostart_enabled())
            lang_idx = self.cmb_lang.findData(self._lang)
            if lang_idx >= 0:
                self.cmb_lang.setCurrentIndex(lang_idx)
        finally:
            self._syncing = False

    def retranslate(self, lang: str) -> None:
        self._lang = lang
        self._syncing = True
        try:
            idx = self.cmb_lang.findData(lang)
            if idx >= 0:
                self.cmb_lang.setCurrentIndex(idx)
        finally:
            self._syncing = False

        self.lbl_launch_title.setText(tr(lang, "settings.launch_title"))
        self.chk_wayvr.setText(tr(lang, "settings.do_wayvr"))
        self.chk_osc.setText(tr(lang, "settings.do_osc"))
        self.chk_vrchat.setText(tr(lang, "settings.do_vrchat"))
        self.chk_slimevr.setText(tr(lang, "settings.do_slimevr"))
        self.cmd_section.set_title(tr(lang, "settings.cmd_toggle"))

        self.lbl_app_title.setText(tr(lang, "settings.app_title"))
        self.lbl_lang.setText(tr(lang, "settings.lang"))
        self.chk_tray.setText(tr(lang, "settings.tray"))
        self.chk_autostart.setText(tr(lang, "settings.autostart"))
        self.lbl_sw_title.setText(tr(lang, "settings.software"))
        self.btn_wizard.setText(tr(lang, "settings.wizard_btn"))
        self.btn_diag.setText(tr(lang, "settings.diag_btn"))

        self.logs_section.set_title(tr(lang, "settings.logs_toggle"))
        self.btn_copy_logs.setText(tr(lang, "logs.copy"))
        self.btn_clear_logs.setText(tr(lang, "logs.clear"))

    def refresh_detected_software(self) -> None:
        try:
            sw = detect_installed_software(self._get_cfg())
        except Exception:
            sw = {}
        names = {"wivrn": "WiVRn", "wayvr": "WayVR", "xrizer": "xrizer", "steam": "VRChat", "slimevr": "SlimeVR"}
        for key, pill in self._sw_pills.items():
            found = bool(sw.get(key))
            pill.set_state("ok" if found else "muted", f"{names[key]} {'✓' if found else '—'}")

    def append_log_line(self, source: str, line: str) -> None:
        self._log_lines.append((source, line))
        if len(self._log_lines) > 1500:
            self._log_lines = self._log_lines[-1000:]
        cur = str(self.cmb_log_src.currentData() or "all")
        if cur in ("all", source):
            self.txt_logs.appendPlainText(f"[{source}] {line}")

    def _render_logs(self) -> None:
        cur = str(self.cmb_log_src.currentData() or "all")
        lines = [f"[{src}] {ln}" for src, ln in self._log_lines if cur in ("all", src)]
        self.txt_logs.setPlainText("\n".join(lines[-500:]))

    def _on_copy_logs(self) -> None:
        cb = QApplication.clipboard()
        if cb is not None:
            cb.setText(self.txt_logs.toPlainText())

    def _on_clear_logs(self) -> None:
        self._log_lines.clear()
        self.txt_logs.clear()

    def _on_lang_picked(self) -> None:
        if self._syncing:
            return
        lang = str(self.cmb_lang.currentData() or "ru")
        self.language_changed.emit(lang)

    def _on_autostart_toggled(self) -> None:
        if self._syncing:
            return
        set_autostart(self.chk_autostart.isChecked())

    def _on_copy_diag(self) -> None:
        cfg = self._get_cfg()
        report = build_diagnostics_report(cfg, run_preflight_checks(cfg))
        cb = QApplication.clipboard()
        if cb is not None:
            cb.setText(report)
        self._append_log("Diagnostics copied to clipboard.")

    def _save_fields(self) -> None:
        if self._syncing:
            return
        cfg = self._get_cfg()
        cfg.auto_start_wayvr = self.chk_wayvr.isChecked()
        cfg.auto_start_osc = self.chk_osc.isChecked()
        cfg.auto_launch_game = self.chk_vrchat.isChecked()
        cfg.auto_start_slimevr = self.chk_slimevr.isChecked()
        cfg.steam_launch_cmd = self.ed_steam_cmd.text().strip() or cfg.steam_launch_cmd
        cfg.slimevr_cmd = self.ed_slimevr_cmd.text().strip()
        cfg.companion_cmd = self.ed_companion_cmd.text().strip()
        cfg.minimize_to_tray = self.chk_tray.isChecked()
        self._save_cfg(cfg)
