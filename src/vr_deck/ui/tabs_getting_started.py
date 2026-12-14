"""First-Run Auto-Setup Wizard (WiVRn/WayVR/VRCX-0/Watches) & System Readiness tab."""
from __future__ import annotations

from typing import Callable

from PySide6.QtCore import Qt, QTimer
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QComboBox,
    QFormLayout,
    QFrame,
    QGroupBox,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QMessageBox,
    QPlainTextEdit,
    QPushButton,
    QScrollArea,
    QVBoxLayout,
    QWidget,
)

from ..config import AppConfig, normalize_hex_key
from ..diagnostics import build_diagnostics_report
from ..fork_builder import build_deps_supported, find_missing_build_deps, is_immutable_distro
from ..i18n import detect_language, tr
from ..preflight import CheckResult
from .theme import theme_tokens
from .widgets import StatusPill
from .workers import BleScanThread, HrTestThread, PreflightWorker, SetupWorker, plan_components


class GettingStartedTab(QWidget):
    """Guided one-click auto-installer for WiVRn, WayVR, SlimeVR, VRCX-0, BLE Watch/HR, and system checks."""

    def __init__(
        self,
        get_config: Callable[[], AppConfig],
        on_save_config: Callable[[AppConfig], None],
        on_action: Callable[[str], None],
        on_log: Callable[[str], None],
        on_sync_osc_ui: Callable[[], None],
        on_pause_osc: Callable[[], None],
        on_open_wizard: Callable[[], None],
        parent: QWidget | None = None,
    ) -> None:
        super().__init__(parent)
        self._get_config = get_config
        self._on_save_config = on_save_config
        self._on_action = on_action
        self._on_log = on_log
        self._on_sync_osc_ui = on_sync_osc_ui
        self._on_pause_osc = on_pause_osc
        self._on_open_wizard = on_open_wizard

        self._worker: SetupWorker | None = None
        self._scan_thread: BleScanThread | None = None
        self._test_thread: HrTestThread | None = None
        self._preflight_thread: PreflightWorker | None = None
        self._preflight_pending = False
        self._shutting_down = False
        self._last_results: list[CheckResult] = []
        self._gpu_vendor = ""
        self._init_check_timer = QTimer(self)
        self._init_check_timer.setSingleShot(True)
        self._init_check_timer.setInterval(50)
        self._init_check_timer.timeout.connect(self.refresh_checks)
        self._diag_timer = QTimer(self)
        self._diag_timer.setSingleShot(True)
        self._diag_timer.setInterval(1500)
        self._diag_timer.timeout.connect(self._reset_diag_button)

        outer = QVBoxLayout(self)
        outer.setContentsMargins(10, 10, 10, 10)

        scroll = QScrollArea()
        scroll.setWidgetResizable(True)
        body = QWidget()
        body.setObjectName("ScrollBody")
        root = QVBoxLayout(body)
        root.setContentsMargins(6, 4, 8, 8)
        root.setSpacing(12)

        cfg = self._get_config()

        # Header card
        header = QFrame()
        header.setObjectName("Card")
        h_layout = QHBoxLayout(header)
        h_layout.setContentsMargins(16, 12, 16, 12)
        h_layout.setSpacing(12)

        title_col = QVBoxLayout()
        title_col.setSpacing(3)
        title_row = QHBoxLayout()
        title_row.setSpacing(8)
        self.lbl_title = QLabel()
        self.lbl_title.setObjectName("SectionTitle")
        self.ready_pill = StatusPill("--", "muted")
        title_row.addWidget(self.lbl_title)
        title_row.addWidget(self.ready_pill)
        title_row.addStretch(1)
        self.lbl_subtitle = QLabel()
        self.lbl_subtitle.setObjectName("Muted")
        self.lbl_subtitle.setWordWrap(True)
        title_col.addLayout(title_row)
        title_col.addWidget(self.lbl_subtitle)
        h_layout.addLayout(title_col, 1)

        self.chk_complete = QCheckBox()
        self.chk_complete.setChecked(cfg.onboarding_completed)
        self.chk_complete.toggled.connect(self._toggle_completed)
        h_layout.addWidget(self.chk_complete)

        self.btn_wizard = QPushButton()
        self.btn_wizard.setObjectName("Primary")
        self.btn_wizard.clicked.connect(self._on_open_wizard)
        h_layout.addWidget(self.btn_wizard)
        self.btn_refresh = QPushButton()
        self.btn_refresh.clicked.connect(self.refresh_checks)
        h_layout.addWidget(self.btn_refresh)
        self.btn_diag = QPushButton()
        self.btn_diag.clicked.connect(self._copy_diagnostics)
        h_layout.addWidget(self.btn_diag)
        root.addWidget(header)

        self.btn_advanced = QPushButton()
        self.btn_advanced.setCheckable(True)
        self.btn_advanced.toggled.connect(self._toggle_advanced)
        root.addWidget(self.btn_advanced, 0, Qt.AlignmentFlag.AlignLeft)

        # Group 1: Components & Auto-Installer (optional manual path)
        self.stack_box = QGroupBox()
        s_form = QFormLayout(self.stack_box)
        s_form.setFieldGrowthPolicy(QFormLayout.FieldGrowthPolicy.ExpandingFieldsGrow)
        s_form.setLabelAlignment(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
        s_form.setSpacing(10)

        wivrn_row = QHBoxLayout()
        self.chk_do_wivrn = QCheckBox()
        self.chk_do_wivrn.setChecked(True)
        self.cmb_wivrn_mode = QComboBox()
        self.cmb_wivrn_mode.addItem("", "patched")
        self.cmb_wivrn_mode.addItem("", "stock")
        if cfg.wivrn_build_mode == "stock":
            self.cmb_wivrn_mode.setCurrentIndex(1)
        wivrn_row.addWidget(self.chk_do_wivrn)
        wivrn_row.addWidget(self.cmb_wivrn_mode, 1)

        wayvr_row = QHBoxLayout()
        self.chk_do_wayvr = QCheckBox()
        self.chk_do_wayvr.setChecked(True)
        self.cmb_wayvr_mode = QComboBox()
        self.cmb_wayvr_mode.addItem("", "patched")
        self.cmb_wayvr_mode.addItem("", "stock")
        if cfg.wayvr_build_mode == "stock":
            self.cmb_wayvr_mode.setCurrentIndex(1)
        wayvr_row.addWidget(self.chk_do_wayvr)
        wayvr_row.addWidget(self.cmb_wayvr_mode, 1)

        vrcx_row = QHBoxLayout()
        self.cmb_vrcx_mode = QComboBox()
        self.cmb_vrcx_mode.addItem("", "skip")
        self.cmb_vrcx_mode.addItem("", "build_src")
        self.cmb_vrcx_mode.addItem("", "appimage")
        v_idx = self.cmb_vrcx_mode.findData(cfg.vrcx_mode)
        if v_idx >= 0:
            self.cmb_vrcx_mode.setCurrentIndex(v_idx)
        vrcx_row.addWidget(self.cmb_vrcx_mode, 1)

        slime_row = QHBoxLayout()
        self.cmb_slimevr_mode = QComboBox()
        self.cmb_slimevr_mode.addItem("", "skip")
        self.cmb_slimevr_mode.addItem("", "appimage")
        self.cmb_slimevr_mode.addItem("", "flatpak")
        self.cmb_slimevr_mode.addItem("", "aur")
        s_idx = self.cmb_slimevr_mode.findData(cfg.slimevr_mode)
        if s_idx >= 0:
            self.cmb_slimevr_mode.setCurrentIndex(s_idx)
        slime_row.addWidget(self.cmb_slimevr_mode, 1)

        self.chk_rapl = QCheckBox()
        self.chk_rapl.setChecked(True)
        self.chk_hook = QCheckBox()
        self.chk_hook.setChecked(True)

        self.lbl_wivrn = QLabel()
        self.lbl_wayvr = QLabel()
        self.lbl_vrcx = QLabel()
        self.lbl_slimevr = QLabel()
        s_form.addRow(self.lbl_wivrn, wivrn_row)
        s_form.addRow(self.lbl_wayvr, wayvr_row)
        s_form.addRow(self.lbl_vrcx, vrcx_row)
        s_form.addRow(self.lbl_slimevr, slime_row)
        s_form.addRow("", self.chk_rapl)
        s_form.addRow("", self.chk_hook)
        root.addWidget(self.stack_box)

        # Group 2: Guided Watch / HR First-Time Setup
        self.hr_box = QGroupBox()
        hr_v = QVBoxLayout(self.hr_box)
        hr_v.setSpacing(10)

        self.cmb_hr_type = QComboBox()
        self.cmb_hr_type.addItem("", "none")
        self.cmb_hr_type.addItem("", "ble_hr")
        self.cmb_hr_type.addItem("", "miband7")
        self.cmb_hr_type.addItem("", "pulsoid")
        self.cmb_hr_type.addItem("HTTP (/hr?bpm=72)", "http")
        h_idx = self.cmb_hr_type.findData(cfg.hr_source if cfg.hr_source in ("none", "ble_hr", "miband7", "pulsoid", "http") else "miband7")
        if h_idx >= 0:
            self.cmb_hr_type.setCurrentIndex(h_idx)
        self.cmb_hr_type.currentIndexChanged.connect(self._update_hr_visibility)
        hr_v.addWidget(self.cmb_hr_type)

        self.lbl_hr_guide = QLabel()
        self.lbl_hr_guide.setWordWrap(True)
        self.lbl_hr_guide.setObjectName("HintText")
        hr_v.addWidget(self.lbl_hr_guide)

        self.hr_form_wrap = QWidget()
        hr_form = QFormLayout(self.hr_form_wrap)
        hr_form.setContentsMargins(0, 0, 0, 0)
        hr_form.setFieldGrowthPolicy(QFormLayout.FieldGrowthPolicy.ExpandingFieldsGrow)
        hr_form.setLabelAlignment(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
        hr_form.setSpacing(8)

        scan_row = QHBoxLayout()
        self.cmb_ble_found = QComboBox()
        self.cmb_ble_found.currentIndexChanged.connect(self._on_pick_ble)
        self.btn_scan_ble = QPushButton()
        self.btn_scan_ble.clicked.connect(self._start_scan)
        scan_row.addWidget(self.cmb_ble_found, 1)
        scan_row.addWidget(self.btn_scan_ble)

        mac_test_row = QHBoxLayout()
        self.ed_mac = QLineEdit(cfg.miband7_mac or cfg.ble_hr_mac)
        self.btn_test_hr = QPushButton()
        self.btn_test_hr.clicked.connect(self._start_hr_test)
        mac_test_row.addWidget(self.ed_mac, 1)
        mac_test_row.addWidget(self.btn_test_hr)

        auth_row = QHBoxLayout()
        self.ed_auth = QLineEdit(cfg.miband7_auth_key)
        self.ed_auth.setEchoMode(QLineEdit.EchoMode.Password)
        self.btn_show_auth = QPushButton()
        self.btn_show_auth.setCheckable(True)
        self.btn_show_auth.toggled.connect(
            lambda vis: self.ed_auth.setEchoMode(
                QLineEdit.EchoMode.Normal if vis else QLineEdit.EchoMode.Password
            )
        )
        auth_row.addWidget(self.ed_auth, 1)
        auth_row.addWidget(self.btn_show_auth)

        self.ed_pulsoid = QLineEdit(cfg.pulsoid_token)
        self.ed_pulsoid.setEchoMode(QLineEdit.EchoMode.Password)

        self.lbl_scan_row = QLabel("BLE:")
        self.lbl_mac_row = QLabel("MAC:")
        self.lbl_auth_row = QLabel("Auth Key:")
        self.lbl_tok_row = QLabel("Token:")

        hr_form.addRow(self.lbl_scan_row, scan_row)
        hr_form.addRow(self.lbl_mac_row, mac_test_row)
        hr_form.addRow(self.lbl_auth_row, auth_row)
        hr_form.addRow(self.lbl_tok_row, self.ed_pulsoid)

        self.lbl_hr_test_status = QLabel("")
        self.lbl_hr_test_status.setWordWrap(True)
        hr_v.addWidget(self.hr_form_wrap)
        hr_v.addWidget(self.lbl_hr_test_status)
        root.addWidget(self.hr_box)
        self.hr_box.setVisible(False)
        self.stack_box.setVisible(False)

        # Install Action Row + Compact Console
        act_row = QHBoxLayout()
        self.btn_install_all = QPushButton()
        self.btn_install_all.setObjectName("Success")
        self.btn_install_all.clicked.connect(self._run_install)
        self.btn_cancel = QPushButton()
        self.btn_cancel.setObjectName("Danger")
        self.btn_cancel.setVisible(False)
        self.btn_cancel.clicked.connect(self._cancel_install)
        act_row.addWidget(self.btn_install_all)
        act_row.addWidget(self.btn_cancel)
        act_row.addStretch(1)
        self.btn_install_all.setVisible(False)
        root.addLayout(act_row)

        self.install_console = QPlainTextEdit()
        self.install_console.setObjectName("LogView")
        self.install_console.setReadOnly(True)
        self.install_console.setMaximumHeight(160)
        self.install_console.setVisible(False)
        root.addWidget(self.install_console)

        # Environment Readiness Checklist
        checks_hdr_row = QHBoxLayout()
        self.checks_hdr = QLabel()
        self.checks_hdr.setObjectName("SectionTitle")
        self.btn_toggle_ok_checks = QPushButton()
        self.btn_toggle_ok_checks.setCheckable(True)
        self.btn_toggle_ok_checks.setChecked(False)
        self.btn_toggle_ok_checks.toggled.connect(
            lambda _on: self._render_checks(self._last_results, self._gpu_vendor)
        )
        checks_hdr_row.addWidget(self.checks_hdr, 1)
        checks_hdr_row.addWidget(self.btn_toggle_ok_checks)
        root.addLayout(checks_hdr_row)

        self._checks_box = QVBoxLayout()
        self._checks_box.setSpacing(6)
        root.addLayout(self._checks_box)
        root.addStretch(1)

        scroll.setWidget(body)
        outer.addWidget(scroll)

        self.retranslate(detect_language(cfg.language))
        self._update_hr_visibility()
        self._init_check_timer.start()

    def _lang(self) -> str:
        return detect_language(self._get_config().language)

    def retranslate(self, lang: str) -> None:
        self.lbl_title.setText(tr(lang, "gs.title"))
        self.lbl_subtitle.setText(tr(lang, "gs.subtitle"))
        self.chk_complete.setText(tr(lang, "gs.hide_startup"))
        self.btn_wizard.setText(tr(lang, "gs.open_wizard"))
        self.btn_refresh.setText(tr(lang, "gs.recheck"))
        self.btn_diag.setText(tr(lang, "gs.copy_diag"))
        self.btn_advanced.setText(tr(lang, "gs.advanced_hide" if self.btn_advanced.isChecked() else "gs.advanced"))
        self.stack_box.setTitle(tr(lang, "gs.stack_group"))
        self.lbl_wivrn.setText(tr(lang, "gs.wivrn_lbl"))
        self.cmb_wivrn_mode.setItemText(0, tr(lang, "gs.wivrn_patched"))
        self.cmb_wivrn_mode.setItemText(1, tr(lang, "gs.wivrn_stock"))
        self.lbl_wayvr.setText(tr(lang, "gs.wayvr_lbl"))
        self.cmb_wayvr_mode.setItemText(0, tr(lang, "gs.wayvr_patched"))
        self.cmb_wayvr_mode.setItemText(1, tr(lang, "gs.wayvr_stock"))
        self.lbl_vrcx.setText(tr(lang, "gs.vrcx_lbl"))
        self.cmb_vrcx_mode.setItemText(0, tr(lang, "gs.vrcx_skip"))
        self.cmb_vrcx_mode.setItemText(1, tr(lang, "gs.vrcx_src"))
        self.cmb_vrcx_mode.setItemText(2, tr(lang, "gs.vrcx_appimage"))
        self.lbl_slimevr.setText(tr(lang, "gs.slimevr_lbl"))
        self.cmb_slimevr_mode.setItemText(0, tr(lang, "gs.slimevr_skip"))
        self.cmb_slimevr_mode.setItemText(1, tr(lang, "gs.slimevr_appimage"))
        self.cmb_slimevr_mode.setItemText(2, tr(lang, "gs.slimevr_flatpak"))
        self.cmb_slimevr_mode.setItemText(3, tr(lang, "gs.slimevr_aur"))
        self.chk_rapl.setText(tr(lang, "gs.sys_rapl"))
        self.chk_hook.setText(tr(lang, "gs.sys_hook"))

        self.hr_box.setTitle(tr(lang, "gs.hr_group"))
        self.cmb_hr_type.setItemText(0, tr(lang, "gs.hr_none"))
        self.cmb_hr_type.setItemText(1, tr(lang, "gs.hr_ble"))
        self.cmb_hr_type.setItemText(2, tr(lang, "gs.hr_miband7"))
        self.cmb_hr_type.setItemText(3, tr(lang, "gs.hr_pulsoid"))
        self.btn_scan_ble.setText(tr(lang, "gs.scan_btn"))
        self.btn_test_hr.setText(tr(lang, "gs.test_btn"))
        self.btn_show_auth.setText(tr(lang, "osc.show"))
        self.ed_mac.setPlaceholderText(tr(lang, "gs.mac_ph"))
        self.ed_auth.setPlaceholderText(tr(lang, "gs.auth_ph"))
        self.ed_pulsoid.setPlaceholderText(tr(lang, "gs.pulsoid_ph"))
        self.btn_install_all.setText(tr(lang, "gs.install_all"))
        self.btn_cancel.setText(tr(lang, "gs.cancel_install"))
        self._update_hr_visibility()
        if self._last_results:
            self._render_checks(self._last_results, self._gpu_vendor or "UNKNOWN")

    def _update_hr_visibility(self) -> None:
        lang = self._lang()
        src = str(self.cmb_hr_type.currentData())
        is_ble = src in ("ble_hr", "miband7")
        is_mb = src == "miband7"
        is_pulsoid = src == "pulsoid"

        self.hr_form_wrap.setVisible(src != "none")
        self.lbl_hr_guide.setVisible(src in ("ble_hr", "miband7"))
        if is_mb:
            self.lbl_hr_guide.setText(tr(lang, "gs.miband_guide"))
        elif src == "ble_hr":
            self.lbl_hr_guide.setText(tr(lang, "gs.ble_hint"))

        for w in (self.lbl_scan_row, self.cmb_ble_found, self.btn_scan_ble, self.lbl_mac_row, self.ed_mac, self.btn_test_hr):
            w.setVisible(is_ble)
        for w in (self.lbl_auth_row, self.ed_auth, self.btn_show_auth):
            w.setVisible(is_mb)
        for w in (self.lbl_tok_row, self.ed_pulsoid):
            w.setVisible(is_pulsoid)

    def _toggle_advanced(self, checked: bool) -> None:
        self.stack_box.setVisible(checked)
        self.hr_box.setVisible(checked)
        self.btn_install_all.setVisible(checked)
        running = self._worker is not None and self._worker.isRunning()
        self.btn_cancel.setVisible(checked and running)
        self.install_console.setVisible(checked and bool(self.install_console.toPlainText()))
        self.btn_advanced.setText(
            tr(self._lang(), "gs.advanced_hide" if checked else "gs.advanced")
        )

    def _toggle_completed(self, checked: bool) -> None:
        cfg = self._get_config()
        cfg.onboarding_completed = checked
        self._on_save_config(cfg)

    def _copy_diagnostics(self) -> None:
        lang = self._lang()
        report = build_diagnostics_report(self._get_config(), self._last_results)
        QApplication.clipboard().setText(report)
        self._on_log("[session] diagnostics copied to clipboard")
        self.btn_diag.setText(tr(lang, "gs.copied"))
        self._diag_timer.start()

    def _reset_diag_button(self) -> None:
        self.btn_diag.setText(tr(self._lang(), "gs.copy_diag"))

    def sync_from_config(self) -> None:
        cfg = self._on_get_config()
        self.chk_complete.blockSignals(True)
        self.chk_complete.setChecked(cfg.onboarding_completed)
        self.chk_complete.blockSignals(False)
        h_idx = self.cmb_hr_type.findData(cfg.hr_source if cfg.hr_source in ("none", "ble_hr", "miband7", "pulsoid", "http") else "miband7")
        if h_idx >= 0:
            self.cmb_hr_type.setCurrentIndex(h_idx)
        self.ed_mac.setText(cfg.miband7_mac if cfg.hr_source == "miband7" else cfg.ble_hr_mac)
        self.ed_auth.setText(cfg.miband7_auth_key)
        self.ed_pulsoid.setText(cfg.pulsoid_token)
        v_idx = self.cmb_vrcx_mode.findData(cfg.vrcx_mode)
        if v_idx >= 0:
            self.cmb_vrcx_mode.setCurrentIndex(v_idx)
        s_idx = self.cmb_slimevr_mode.findData(cfg.slimevr_mode)
        if s_idx >= 0:
            self.cmb_slimevr_mode.setCurrentIndex(s_idx)

    def _save_wizard_choices(self) -> AppConfig:
        cfg = self._get_config()
        cfg.wivrn_build_mode = str(self.cmb_wivrn_mode.currentData())
        cfg.wayvr_build_mode = str(self.cmb_wayvr_mode.currentData())
        cfg.vrcx_mode = str(self.cmb_vrcx_mode.currentData())
        cfg.slimevr_mode = str(self.cmb_slimevr_mode.currentData())
        if cfg.slimevr_mode != "skip":
            cfg.auto_start_slimevr = True

        src = str(self.cmb_hr_type.currentData())
        cfg.hr_source = src
        mac = self.ed_mac.text().strip().upper()
        if src == "ble_hr":
            cfg.ble_hr_mac = mac
        elif src == "miband7":
            cfg.miband7_mac = mac
            cfg.miband7_auth_key = normalize_hex_key(self.ed_auth.text()) if self.ed_auth.text().strip() else ""
        elif src == "pulsoid":
            tok = self.ed_pulsoid.text().strip()
            cfg.pulsoid_token = tok
            if not tok:
                cfg.hr_source = "http"

        self._on_save_config(cfg)
        self._on_sync_osc_ui()
        return cfg

    def _start_scan(self) -> None:
        if self._scan_thread is not None and self._scan_thread.isRunning():
            return
        self.btn_scan_ble.setEnabled(False)
        self.btn_scan_ble.setText(tr(self._lang(), "gs.scanning"))
        self._scan_thread = BleScanThread(self)
        self._scan_thread.finished_scan.connect(self._on_scan_done)
        self._scan_thread.start()

    def _on_scan_done(self, devices: list, err: str) -> None:
        self.btn_scan_ble.setEnabled(True)
        self.btn_scan_ble.setText(tr(self._lang(), "gs.scan_btn"))
        if err:
            self.lbl_hr_test_status.setText(err)
            return
        self.cmb_ble_found.blockSignals(True)
        self.cmb_ble_found.clear()
        for kind, rssi, addr, name, _uuids in devices:
            tag = "[Mi Band]" if kind == "miband7" else ("[HR 0x180D]" if kind == "ble_hr" else "[BLE]")
            self.cmb_ble_found.addItem(f"{tag} {name} ({addr}) {rssi}dBm", addr)
        self.cmb_ble_found.blockSignals(False)
        if devices:
            self.ed_mac.setText(devices[0][2])

    def _on_pick_ble(self, idx: int) -> None:
        addr = self.cmb_ble_found.itemData(idx)
        if addr:
            self.ed_mac.setText(str(addr))

    def _start_hr_test(self) -> None:
        if self._test_thread is not None and self._test_thread.isRunning():
            return
        lang = self._lang()
        cfg = self._save_wizard_choices()
        src = cfg.hr_source
        mac = cfg.miband7_mac if src == "miband7" else cfg.ble_hr_mac
        t = theme_tokens()
        if src == "miband7" and len(cfg.miband7_auth_key) != 32:
            self.lbl_hr_test_status.setStyleSheet(f"color: {t['err_fg']};")
            self.lbl_hr_test_status.setText(tr(lang, "gs.hr_test_need_key"))
            return
        self._on_pause_osc()
        self.btn_test_hr.setEnabled(False)
        self.btn_test_hr.setText(tr(lang, "gs.testing"))
        self.lbl_hr_test_status.setStyleSheet(f"color: {t['muted']};")
        self.lbl_hr_test_status.setText(tr(lang, "gs.hr_test_wait"))
        self._test_thread = HrTestThread(src, mac, cfg.miband7_auth_key, self)
        self._test_thread.progress.connect(lambda m: self.lbl_hr_test_status.setText(m))
        self._test_thread.finished_test.connect(self._on_hr_test_done)
        self._test_thread.start()

    def _on_hr_test_done(self, ok: bool, msg: str) -> None:
        lang = self._lang()
        self.btn_test_hr.setEnabled(True)
        self.btn_test_hr.setText(tr(lang, "gs.test_btn"))
        if not ok and msg == "__TIMEOUT__":
            msg = tr(lang, "gs.hr_test_timeout")
        t = theme_tokens()
        self.lbl_hr_test_status.setStyleSheet(f"color: {t['ok_fg'] if ok else t['err_fg']};")
        self.lbl_hr_test_status.setText(msg)

    def _run_install(self) -> None:
        if self._worker is not None and self._worker.isRunning():
            return
        cfg = self._save_wizard_choices()
        do_wivrn = self.chk_do_wivrn.isChecked()
        do_wayvr = self.chk_do_wayvr.isChecked()
        auto_deps = False
        components = plan_components(cfg, do_wivrn, do_wayvr)
        if components:
            missing, hint = find_missing_build_deps(components)
            if missing:
                lang = self._lang()
                if not build_deps_supported() or is_immutable_distro():
                    QMessageBox.warning(
                        self,
                        tr(lang, "wiz.deps_title"),
                        tr(lang, "wiz.ask_deps_manual", cmd=hint),
                    )
                    return
                answer = QMessageBox.question(
                    self,
                    tr(lang, "wiz.ask_deps_title"),
                    tr(lang, "wiz.ask_deps", pkgs=", ".join(missing)),
                    QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
                    QMessageBox.StandardButton.Yes,
                )
                if answer != QMessageBox.StandardButton.Yes:
                    return
                auto_deps = True
        self.install_console.setVisible(True)
        self.install_console.clear()
        self.btn_install_all.setEnabled(False)
        self.btn_cancel.setVisible(True)
        self._worker = SetupWorker(
            cfg,
            do_wivrn=do_wivrn,
            do_wayvr=do_wayvr,
            do_vrcx=(cfg.vrcx_mode != "skip"),
            do_slimevr=(cfg.slimevr_mode != "skip"),
            do_rapl=self.chk_rapl.isChecked(),
            do_hook=self.chk_hook.isChecked(),
            auto_install_deps=auto_deps,
            parent=self,
        )
        self._worker.log_line.connect(self._append_setup_log)
        self._worker.done.connect(self._on_install_done)
        self._worker.start()

    def _cancel_install(self) -> None:
        if self._worker is not None and self._worker.isRunning():
            self._worker.stop_ev.set()

    def _append_setup_log(self, line: str) -> None:
        self.install_console.appendPlainText(line)
        self._on_log(line)

    def _on_install_done(self, ok: bool, msg: str) -> None:
        lang = self._lang()
        self.btn_install_all.setEnabled(True)
        self.btn_cancel.setVisible(False)
        if ok:
            cfg = self._get_config()
            cfg.onboarding_completed = True
            self.chk_complete.setChecked(True)
            self._on_save_config(cfg)
            self._append_setup_log(tr(lang, "gs.install_done_ok"))
        else:
            self._append_setup_log(tr(lang, "gs.install_done_err", msg=msg))
        self.refresh_checks()

    def shutdown(self) -> None:
        self._shutting_down = True
        self._preflight_pending = False
        self._init_check_timer.stop()
        self._diag_timer.stop()
        if self._worker is not None and self._worker.isRunning():
            self._worker.stop_ev.set()
        for t in (self._preflight_thread, self._scan_thread, self._test_thread, self._worker):
            if t is not None and t.isRunning():
                t.wait(5000)

    def refresh_checks(self) -> None:
        if self._shutting_down:
            return
        if self._preflight_thread is not None and self._preflight_thread.isRunning():
            self._preflight_pending = True
            return
        self._preflight_pending = False
        self.btn_refresh.setEnabled(False)
        self._preflight_thread = PreflightWorker(self._get_config(), self._gpu_vendor, self)
        self._preflight_thread.setObjectName("PreflightWorker")
        self._preflight_thread.results_ready.connect(self._on_checks_ready)
        self._preflight_thread.start()

    def _on_checks_ready(self, results: list, gpu: str) -> None:
        self._last_results = list(results)
        self._gpu_vendor = gpu
        self.btn_refresh.setEnabled(True)
        self._render_checks(self._last_results, gpu)
        if self._preflight_pending:
            self.refresh_checks()

    def _render_checks(self, results: list[CheckResult], gpu: str) -> None:
        lang = self._lang()
        while self._checks_box.count() > 0:
            item = self._checks_box.takeAt(0)
            if item.widget() is not None:
                item.widget().deleteLater()

        ok_count = sum(1 for r in results if r.status == "ok")
        issues = [r for r in results if r.status != "ok"]
        passed = [r for r in results if r.status == "ok"]
        if results and not issues:
            self.ready_pill.set_state("ok", tr(lang, "gs.ready_ok"))
        elif results:
            self.ready_pill.set_state("warn" if all(r.status != "error" for r in issues) else "error", tr(lang, "gs.ready_issues"))

        self.checks_hdr.setText(
            f"{tr(lang, 'gs.checks_title')} — {tr(lang, 'gs.checks_summary', ok=ok_count, total=len(results), gpu=gpu)}"
        )
        show_ok = self.btn_toggle_ok_checks.isChecked()
        self.btn_toggle_ok_checks.setVisible(bool(passed))
        self.btn_toggle_ok_checks.setText(
            tr(lang, "gs.hide_ok_checks" if show_ok else "gs.show_ok_checks", n=len(passed))
        )

        badge_keys = {"ok": "gs.status_ok", "warn": "gs.status_warn", "error": "gs.status_error"}
        order = {"error": 0, "warn": 1, "ok": 2}
        visible = issues + (passed if show_ok else [])
        for res in sorted(visible, key=lambda r: order.get(r.status, 3)):
            card = QFrame()
            card.setObjectName("Card")
            row = QHBoxLayout(card)
            row.setContentsMargins(12, 8, 12, 8)
            row.setSpacing(12)

            pill = StatusPill(tr(lang, badge_keys.get(res.status, "gs.status_warn")), res.status)
            pill.setFixedWidth(96)
            row.addWidget(pill, 0, Qt.AlignmentFlag.AlignTop)

            col = QVBoxLayout()
            col.setSpacing(2)
            head = QLabel(f"{res.title}  —  {res.summary}")
            head.setWordWrap(True)
            head.setStyleSheet("font-weight: 700;")
            detail = QLabel(res.detail)
            detail.setObjectName("Muted")
            detail.setWordWrap(True)
            col.addWidget(head)
            col.addWidget(detail)
            if res.command_hint:
                cmd_wrap = QWidget()
                cmd_row = QHBoxLayout(cmd_wrap)
                cmd_row.setContentsMargins(0, 0, 0, 0)
                cmd_row.setSpacing(6)
                cmd = QLabel(res.command_hint)
                cmd.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
                cmd.setWordWrap(True)
                cmd.setObjectName("CmdPreview")
                btn_copy = QPushButton(tr(lang, "gs.copy_cmd"))
                btn_copy.clicked.connect(
                    lambda _=False, text=res.command_hint: QApplication.clipboard().setText(text)
                )
                cmd_row.addWidget(cmd, 1)
                cmd_row.addWidget(btn_copy, 0, Qt.AlignmentFlag.AlignTop)
                col.addWidget(cmd_wrap)
            row.addLayout(col, 1)

            if res.action_id and res.action_label:
                btn = QPushButton(res.action_label)
                btn.setObjectName("Primary")
                act = res.action_id
                btn.clicked.connect(lambda _=False, a=act: self._on_action(a))
                row.addWidget(btn, 0, Qt.AlignmentFlag.AlignVCenter)

            self._checks_box.addWidget(card)
