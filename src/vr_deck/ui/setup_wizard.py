"""Clean 3-step beginner-friendly Setup Wizard for VR Deck."""
from __future__ import annotations

import shutil
from typing import Callable

from PySide6.QtCore import Qt, Signal
from PySide6.QtWidgets import (
    QComboBox,
    QDialog,
    QFrame,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QProgressBar,
    QPushButton,
    QStackedWidget,
    QVBoxLayout,
    QWidget,
)

from ..config import AppConfig, normalize_hex_key, normalize_mac
from ..fork_builder import find_aur_helper
from ..i18n import detect_language, tr
from ..preflight import detect_distro_id, detect_installed_software
from .widgets import StatusPill
from .workers import BleScanThread, HrTestThread, SetupWorker


class SetupWizard(QDialog):
    """3-step click-click-click onboarding wizard."""

    completed = Signal()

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
        cfg = get_cfg()
        self._lang = detect_language(cfg.language)
        self._syncing = False
        self._setup_worker: SetupWorker | None = None
        self._scan_thread: BleScanThread | None = None
        self._test_thread: HrTestThread | None = None
        self._installed: dict[str, str] = {}

        self.setModal(True)
        self.setMinimumSize(600, 440)
        self.resize(640, 480)

        root = QVBoxLayout(self)
        root.setContentsMargins(0, 0, 0, 0)
        root.setSpacing(0)

        # Header
        hdr = QFrame()
        hdr.setObjectName("WizardHeader")
        hdr_lay = QHBoxLayout(hdr)
        hdr_lay.setContentsMargins(20, 14, 20, 14)
        self.lbl_title = QLabel()
        self.lbl_title.setObjectName("WizardTitle")
        self.lbl_step_badge = QLabel("1 / 3")
        self.lbl_step_badge.setObjectName("WizardBadge")
        self.cmb_lang = QComboBox()
        self.cmb_lang.addItem("Русский", "ru")
        self.cmb_lang.addItem("English", "en")
        self.cmb_lang.currentIndexChanged.connect(self._on_lang_changed)
        hdr_lay.addWidget(self.lbl_title)
        hdr_lay.addStretch(1)
        hdr_lay.addWidget(self.lbl_step_badge)
        hdr_lay.addWidget(self.cmb_lang)
        root.addWidget(hdr)

        # Body stack (3 steps)
        self.stack = QStackedWidget()
        self.stack.addWidget(self._build_step1())
        self.stack.addWidget(self._build_step2())
        self.stack.addWidget(self._build_step3())
        root.addWidget(self.stack, 1)

        # Footer
        foot = QFrame()
        foot.setObjectName("WizardFooter")
        foot_lay = QHBoxLayout(foot)
        foot_lay.setContentsMargins(20, 12, 20, 12)
        self.btn_back = QPushButton()
        self.btn_back.clicked.connect(self._go_back)
        self.btn_skip = QPushButton()
        self.btn_skip.setObjectName("GhostLink")
        self.btn_skip.clicked.connect(self._on_skip)
        self.btn_next = QPushButton()
        self.btn_next.setObjectName("HeroPrimary")
        self.btn_next.clicked.connect(self._go_next)
        foot_lay.addWidget(self.btn_back)
        foot_lay.addWidget(self.btn_skip)
        foot_lay.addStretch(1)
        foot_lay.addWidget(self.btn_next)
        root.addWidget(foot)

        self._load_from_cfg()
        self.retranslate(self._lang)
        self._refresh_detected()
        self._sync_nav()

    def _build_step1(self) -> QWidget:
        page = QWidget()
        lay = QVBoxLayout(page)
        lay.setContentsMargins(28, 24, 28, 24)
        lay.setSpacing(14)

        self.lbl_s1_title = QLabel()
        self.lbl_s1_title.setObjectName("WizardHero")
        self.lbl_s1_sub = QLabel()
        self.lbl_s1_sub.setObjectName("Muted")
        self.lbl_s1_sub.setWordWrap(True)
        lay.addWidget(self.lbl_s1_title)
        lay.addWidget(self.lbl_s1_sub)

        card = QFrame()
        card.setObjectName("Card")
        c_lay = QVBoxLayout(card)
        c_lay.setContentsMargins(16, 14, 16, 14)
        c_lay.setSpacing(8)
        self._s1_pills: dict[str, StatusPill] = {}
        for key, label in (("wivrn", "WiVRn"), ("wayvr", "WayVR"), ("xrizer", "xrizer (OpenVR)"), ("steam", "VRChat (Steam)")):
            row = QHBoxLayout()
            lbl = QLabel(label)
            lbl.setStyleSheet("font-weight: 600;")
            pill = StatusPill("...", "muted")
            self._s1_pills[key] = pill
            row.addWidget(lbl)
            row.addStretch(1)
            row.addWidget(pill)
            c_lay.addLayout(row)
        lay.addWidget(card)
        lay.addStretch(1)
        return page

    def _build_step2(self) -> QWidget:
        page = QWidget()
        lay = QVBoxLayout(page)
        lay.setContentsMargins(28, 24, 28, 24)
        lay.setSpacing(12)

        self.lbl_s2_title = QLabel()
        self.lbl_s2_title.setObjectName("WizardHero")
        self.lbl_s2_sub = QLabel()
        self.lbl_s2_sub.setObjectName("Muted")
        self.lbl_s2_sub.setWordWrap(True)
        lay.addWidget(self.lbl_s2_title)
        lay.addWidget(self.lbl_s2_sub)

        self.cmb_hr = QComboBox()
        self.cmb_hr.addItem("None", "none")
        self.cmb_hr.addItem("Xiaomi Mi Band 7", "miband7")
        self.cmb_hr.addItem("Bluetooth HR", "ble_hr")
        self.cmb_hr.addItem("Pulsoid", "pulsoid")
        self.cmb_hr.currentIndexChanged.connect(self._on_hr_changed)
        lay.addWidget(self.cmb_hr)

        self.w_ble = QFrame()
        self.w_ble.setObjectName("Card")
        ble_lay = QVBoxLayout(self.w_ble)
        ble_lay.setContentsMargins(14, 12, 14, 12)
        ble_lay.setSpacing(8)

        self.lbl_hr_hint = QLabel()
        self.lbl_hr_hint.setObjectName("Muted")
        self.lbl_hr_hint.setWordWrap(True)
        ble_lay.addWidget(self.lbl_hr_hint)

        self.ed_mac = QLineEdit()
        self.ed_auth = QLineEdit()
        self.ed_auth.setEchoMode(QLineEdit.EchoMode.PasswordEchoOnEdit)
        ble_lay.addWidget(self.ed_mac)
        ble_lay.addWidget(self.ed_auth)

        btns = QHBoxLayout()
        self.btn_scan = QPushButton()
        self.btn_scan.setObjectName("Primary")
        self.btn_scan.clicked.connect(self._on_scan)
        self.btn_test = QPushButton()
        self.btn_test.clicked.connect(self._on_test)
        btns.addWidget(self.btn_scan)
        btns.addWidget(self.btn_test)
        btns.addStretch(1)
        ble_lay.addLayout(btns)

        self.lbl_hr_status = QLabel("")
        self.lbl_hr_status.setObjectName("HintText")
        self.lbl_hr_status.setWordWrap(True)
        self.lbl_hr_status.hide()
        ble_lay.addWidget(self.lbl_hr_status)
        lay.addWidget(self.w_ble)

        self.ed_pulsoid = QLineEdit()
        self.ed_pulsoid.setEchoMode(QLineEdit.EchoMode.PasswordEchoOnEdit)
        lay.addWidget(self.ed_pulsoid)
        lay.addStretch(1)
        return page

    def _build_step3(self) -> QWidget:
        page = QWidget()
        lay = QVBoxLayout(page)
        lay.setContentsMargins(28, 24, 28, 24)
        lay.setSpacing(14)

        self.lbl_s3_title = QLabel()
        self.lbl_s3_title.setObjectName("WizardHero")
        self.lbl_s3_sub = QLabel()
        self.lbl_s3_sub.setObjectName("Muted")
        self.lbl_s3_sub.setWordWrap(True)
        lay.addWidget(self.lbl_s3_title)
        lay.addWidget(self.lbl_s3_sub)

        card = QFrame()
        card.setObjectName("Card")
        c_lay = QVBoxLayout(card)
        c_lay.setContentsMargins(16, 14, 16, 14)
        c_lay.setSpacing(10)
        self.lbl_summary = QLabel()
        self.lbl_summary.setWordWrap(True)
        c_lay.addWidget(self.lbl_summary)

        self._aur_helper = find_aur_helper() if detect_distro_id() == "arch" else None

        self.w_slimevr = QWidget()
        sl_row = QHBoxLayout(self.w_slimevr)
        sl_row.setContentsMargins(0, 0, 0, 0)
        self.lbl_slimevr = QLabel()
        self.cmb_slimevr = QComboBox()
        sl_row.addWidget(self.lbl_slimevr)
        sl_row.addWidget(self.cmb_slimevr, 1)
        c_lay.addWidget(self.w_slimevr)

        self.w_vrcx = QWidget()
        vx_row = QHBoxLayout(self.w_vrcx)
        vx_row.setContentsMargins(0, 0, 0, 0)
        self.lbl_vrcx = QLabel()
        self.cmb_vrcx = QComboBox()
        vx_row.addWidget(self.lbl_vrcx)
        vx_row.addWidget(self.cmb_vrcx, 1)
        self.w_vrcx.setVisible(not shutil.which("vrcx-0"))
        c_lay.addWidget(self.w_vrcx)

        self.progress = QProgressBar()
        self.progress.setRange(0, 0)
        self.progress.hide()
        c_lay.addWidget(self.progress)

        self.lbl_setup_status = QLabel("")
        self.lbl_setup_status.setObjectName("Muted")
        self.lbl_setup_status.setWordWrap(True)
        c_lay.addWidget(self.lbl_setup_status)
        lay.addWidget(card)
        lay.addStretch(1)
        return page

    def _load_from_cfg(self) -> None:
        self._syncing = True
        try:
            cfg = self._get_cfg()
            idx = self.cmb_lang.findData(self._lang)
            if idx >= 0:
                self.cmb_lang.setCurrentIndex(idx)
            hr_idx = self.cmb_hr.findData(cfg.hr_source)
            self.cmb_hr.setCurrentIndex(hr_idx if hr_idx >= 0 else 0)
            self.ed_mac.setText(cfg.miband7_mac or cfg.ble_hr_mac)
            self.ed_auth.setText(cfg.miband7_auth_key)
            self.ed_pulsoid.setText(cfg.pulsoid_token)
            self._on_hr_changed()
        finally:
            self._syncing = False

    def retranslate(self, lang: str) -> None:
        self._lang = lang
        self.setWindowTitle(tr(lang, "wiz.title"))
        self.lbl_title.setText(tr(lang, "wiz.title"))

        self.lbl_s1_title.setText(tr(lang, "wiz2.welcome_title"))
        self.lbl_s1_sub.setText(tr(lang, "wiz2.welcome_sub"))

        self.lbl_s2_title.setText(tr(lang, "wiz2.hr_title"))
        self.lbl_s2_sub.setText(tr(lang, "wiz2.hr_sub"))
        self._syncing = True
        try:
            cur = self.cmb_hr.currentData()
            self.cmb_hr.clear()
            self.cmb_hr.addItem(tr(lang, "hr.src_none"), "none")
            self.cmb_hr.addItem(tr(lang, "hr.src_miband7"), "miband7")
            self.cmb_hr.addItem(tr(lang, "hr.src_ble"), "ble_hr")
            self.cmb_hr.addItem(tr(lang, "hr.src_pulsoid"), "pulsoid")
            idx = self.cmb_hr.findData(cur)
            if idx >= 0:
                self.cmb_hr.setCurrentIndex(idx)
        finally:
            self._syncing = False

        self.ed_mac.setPlaceholderText(tr(lang, "gs.mac_ph"))
        self.ed_auth.setPlaceholderText(tr(lang, "gs.auth_ph"))
        self.ed_pulsoid.setPlaceholderText(tr(lang, "gs.pulsoid_ph"))
        self.btn_scan.setText(tr(lang, "hr.find_btn"))
        self.btn_test.setText(tr(lang, "hr.test_btn"))

        self.lbl_s3_title.setText(tr(lang, "wiz2.setup_title"))
        self.lbl_s3_sub.setText(tr(lang, "wiz2.setup_sub"))
        self.btn_back.setText(tr(lang, "wiz2.back_btn"))
        self.btn_skip.setText(tr(lang, "wiz2.skip_btn"))

        self.lbl_slimevr.setText(tr(lang, "wiz2.slimevr_lbl"))
        cur_sl = self.cmb_slimevr.currentData() or "skip"
        self.cmb_slimevr.clear()
        self.cmb_slimevr.addItem(tr(lang, "wiz2.slimevr_skip"), "skip")
        self.cmb_slimevr.addItem(tr(lang, "wiz2.slimevr_appimage"), "appimage")
        self.cmb_slimevr.addItem(tr(lang, "wiz2.slimevr_flatpak"), "flatpak")
        if self._aur_helper:
            self.cmb_slimevr.addItem(tr(lang, "wiz2.slimevr_aur", helper=self._aur_helper), "aur")
        idx_sl = self.cmb_slimevr.findData(cur_sl)
        if idx_sl >= 0:
            self.cmb_slimevr.setCurrentIndex(idx_sl)

        self.lbl_vrcx.setText(tr(lang, "wiz2.vrcx_lbl"))
        cur_vx = self.cmb_vrcx.currentData() or "skip"
        self.cmb_vrcx.clear()
        self.cmb_vrcx.addItem(tr(lang, "wiz2.vrcx_skip"), "skip")
        if self._aur_helper:
            self.cmb_vrcx.addItem(tr(lang, "wiz2.vrcx_aur", helper=self._aur_helper), "aur")
        self.cmb_vrcx.addItem(tr(lang, "wiz2.vrcx_appimage"), "appimage")
        idx_vx = self.cmb_vrcx.findData(cur_vx)
        if idx_vx >= 0:
            self.cmb_vrcx.setCurrentIndex(idx_vx)

        self._on_hr_changed()
        self._sync_nav()

    def _refresh_detected(self) -> None:
        try:
            self._installed = detect_installed_software(self._get_cfg())
        except Exception:
            self._installed = {}
        for k, pill in self._s1_pills.items():
            ok = bool(self._installed.get(k))
            pill.set_state("ok" if ok else "warn", "✓" if ok else "—")
        self.w_slimevr.setVisible(not bool(self._installed.get("slimevr")))

    def _on_lang_changed(self) -> None:
        if self._syncing:
            return
        lang = str(self.cmb_lang.currentData() or "ru")
        cfg = self._get_cfg()
        cfg.language = lang
        self._save_cfg(cfg)
        self.retranslate(lang)

    def _on_hr_changed(self) -> None:
        src = str(self.cmb_hr.currentData() or "none")
        self.w_ble.setVisible(src in ("miband7", "ble_hr"))
        self.ed_auth.setVisible(src == "miband7")
        self.ed_pulsoid.setVisible(src == "pulsoid")
        if src == "miband7":
            self.lbl_hr_hint.setText(tr(self._lang, "hr.miband_hint"))
        elif src == "ble_hr":
            self.lbl_hr_hint.setText(tr(self._lang, "hr.ble_hint"))

    def _save_step_fields(self) -> None:
        cfg = self._get_cfg()
        src = str(self.cmb_hr.currentData() or "none")
        cfg.hr_source = src
        mac = normalize_mac(self.ed_mac.text())
        if src == "miband7":
            cfg.miband7_mac = mac
        elif src == "ble_hr":
            cfg.ble_hr_mac = mac
        cfg.miband7_auth_key = normalize_hex_key(self.ed_auth.text())
        cfg.pulsoid_token = self.ed_pulsoid.text().strip()
        self._save_cfg(cfg)

    def _sync_nav(self) -> None:
        idx = self.stack.currentIndex()
        self.lbl_step_badge.setText(f"{idx + 1} / 3")
        self.btn_back.setVisible(idx > 0)
        self.btn_skip.setVisible(idx == 1)
        if idx < 2:
            self.btn_next.setText(tr(self._lang, "wiz2.next_btn"))
        elif self.progress.isVisible():
            self.btn_next.setText(tr(self._lang, "home.fixing"))
        elif self._setup_worker is not None and not self._setup_worker.isRunning() and self.lbl_setup_status.text() == "OK":
            self.btn_next.setText(tr(self._lang, "wiz2.done_btn"))
        else:
            self.btn_next.setText(tr(self._lang, "wiz2.setup_btn"))

        if idx == 2:
            need_wivrn = not bool(self._installed.get("wivrn"))
            need_wayvr = not bool(self._installed.get("wayvr"))
            parts = []
            if need_wivrn:
                parts.append("• WiVRn")
            if need_wayvr:
                parts.append("• WayVR")
            parts.append("• xrizer + Steam VRChat")
            parts.append("• Firewall & Telemetry")
            self.lbl_summary.setText("\n".join(parts))

    def _go_back(self) -> None:
        idx = self.stack.currentIndex()
        if idx > 0:
            self.stack.setCurrentIndex(idx - 1)
            self._sync_nav()

    def _on_skip(self) -> None:
        idx = self.cmb_hr.findData("none")
        if idx >= 0:
            self.cmb_hr.setCurrentIndex(idx)
        self._save_step_fields()
        self.stack.setCurrentIndex(2)
        self._sync_nav()

    def _go_next(self) -> None:
        idx = self.stack.currentIndex()
        if idx == 0:
            self.stack.setCurrentIndex(1)
            self._sync_nav()
        elif idx == 1:
            self._save_step_fields()
            self.stack.setCurrentIndex(2)
            self._sync_nav()
        elif idx == 2:
            if self.lbl_setup_status.text() == "OK":
                cfg = self._get_cfg()
                cfg.onboarding_completed = True
                self._save_cfg(cfg)
                self.completed.emit()
                self.accept()
                return
            self._run_setup()

    def _run_setup(self) -> None:
        if self._setup_worker is not None and self._setup_worker.isRunning():
            return
        cfg = self._get_cfg()
        do_wivrn = not bool(self._installed.get("wivrn"))
        do_wayvr = not bool(self._installed.get("wayvr"))
        sl_mode = str(self.cmb_slimevr.currentData() or "skip") if self.w_slimevr.isVisible() else "skip"
        vx_mode = str(self.cmb_vrcx.currentData() or "skip") if self.w_vrcx.isVisible() else "skip"
        do_slimevr = sl_mode != "skip"
        do_vrcx = vx_mode != "skip"
        if do_slimevr:
            cfg.slimevr_mode = sl_mode
        if do_vrcx:
            cfg.vrcx_mode = vx_mode
        if do_slimevr or do_vrcx:
            self._save_cfg(cfg)
        self.progress.show()
        self.btn_next.setEnabled(False)
        self.btn_back.setEnabled(False)
        self.lbl_setup_status.setText(tr(self._lang, "home.fixing"))
        self._sync_nav()

        self._setup_worker = SetupWorker(
            cfg,
            do_wivrn=do_wivrn,
            do_wayvr=do_wayvr,
            do_vrcx=do_vrcx,
            do_slimevr=do_slimevr,
            do_rapl=True,
            do_hook=True,
            auto_install_deps=True,
            parent=self,
        )
        self._setup_worker.log_line.connect(self._on_setup_log)
        self._setup_worker.done.connect(self._on_setup_done)
        self._setup_worker.start()

    def _on_setup_log(self, line: str) -> None:
        self._append_log(line)
        self.lbl_setup_status.setText(line[:110])

    def _on_setup_done(self, ok: bool, msg: str) -> None:
        self.progress.hide()
        self.btn_next.setEnabled(True)
        self.btn_back.setEnabled(True)
        if ok:
            self.lbl_setup_status.setText("OK")
            cfg = self._get_cfg()
            cfg.onboarding_completed = True
            self._save_cfg(cfg)
        else:
            self.lbl_setup_status.setText(msg)
        self._sync_nav()

    def _on_scan(self) -> None:
        if self._scan_thread is not None and self._scan_thread.isRunning():
            return
        self.btn_scan.setEnabled(False)
        self.btn_scan.setText(tr(self._lang, "gs.scanning"))
        self._scan_thread = BleScanThread(self)
        self._scan_thread.finished_scan.connect(self._on_scan_done)
        self._scan_thread.start()

    def _on_scan_done(self, devices: list, err: str) -> None:
        self.btn_scan.setEnabled(True)
        self.btn_scan.setText(tr(self._lang, "hr.find_btn"))
        if err:
            self.lbl_hr_status.setText(err)
            self.lbl_hr_status.show()
        elif devices:
            _kind, rssi, addr, name = devices[0][0], devices[0][1], devices[0][2], devices[0][3]
            self.ed_mac.setText(str(addr))
            self.lbl_hr_status.setText(f"{name} ({addr}, {rssi} dBm)")
            self.lbl_hr_status.show()
        else:
            self.lbl_hr_status.setText("No Bluetooth devices found.")
            self.lbl_hr_status.show()

    def _on_test(self) -> None:
        if self._test_thread is not None and self._test_thread.isRunning():
            return
        src = str(self.cmb_hr.currentData() or "none")
        if src == "miband7" and len(normalize_hex_key(self.ed_auth.text())) != 32:
            self.lbl_hr_status.setText(tr(self._lang, "gs.hr_test_need_key"))
            self.lbl_hr_status.show()
            return
        self.btn_test.setEnabled(False)
        self.btn_test.setText(tr(self._lang, "gs.testing"))
        self.lbl_hr_status.setText(tr(self._lang, "gs.hr_test_wait"))
        self.lbl_hr_status.show()
        self._test_thread = HrTestThread(src, self.ed_mac.text().strip(), self.ed_auth.text().strip(), self)
        self._test_thread.progress.connect(self.lbl_hr_status.setText)
        self._test_thread.finished_test.connect(self._on_test_done)
        self._test_thread.start()

    def _on_test_done(self, _ok: bool, msg: str) -> None:
        self.btn_test.setEnabled(True)
        self.btn_test.setText(tr(self._lang, "hr.test_btn"))
        self.lbl_hr_status.setText(msg)
        self.lbl_hr_status.show()

    def shutdown(self) -> None:
        if self._setup_worker is not None and self._setup_worker.isRunning():
            self._setup_worker.stop_ev.set()
            self._setup_worker.wait(1000)
        for t in (self._scan_thread, self._test_thread):
            if t is not None and t.isRunning():
                t.wait(1000)
