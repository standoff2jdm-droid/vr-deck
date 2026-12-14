"""Friendly first-run Setup Wizard: components, heart rate, system check, install."""
from __future__ import annotations

import shutil
from typing import Callable

from PySide6.QtCore import Qt
from PySide6.QtGui import QCloseEvent
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QComboBox,
    QDialog,
    QFrame,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QMessageBox,
    QPlainTextEdit,
    QPushButton,
    QScrollArea,
    QStackedWidget,
    QVBoxLayout,
    QWidget,
)

from ..config import AppConfig, normalize_hex_key
from ..fork_builder import build_deps_supported, find_missing_build_deps, is_immutable_distro
from ..i18n import detect_language, tr
from ..preflight import detect_distro_id, detect_gpu_vendor, detect_installed_software, resolve_wayvr_bin
from .theme import theme_tokens
from .workers import BleScanThread, DepsWorker, HrTestThread, SetupWorker, plan_components

PAGES = 4


class _StepItem(QFrame):
    """One numbered item in the wizard sidebar."""

    def __init__(self, number: int, text: str, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setObjectName("WizardStep")
        row = QHBoxLayout(self)
        row.setContentsMargins(6, 4, 6, 4)
        row.setSpacing(10)
        self.num = QLabel(str(number))
        self.num.setFixedSize(24, 24)
        self.num.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.text = QLabel(text)
        self.text.setWordWrap(True)
        row.addWidget(self.num, 0, Qt.AlignmentFlag.AlignTop)
        row.addWidget(self.text, 1)
        self.set_state("todo")

    def set_state(self, state: str) -> None:
        t = theme_tokens()
        if state == "current":
            self.num.setStyleSheet(
                f"background: {t['accent']}; color: {t['accent_text']}; border-radius: 12px; font-weight: 700;"
            )
            self.text.setStyleSheet(f"color: {t['text']}; font-weight: 700;")
        elif state == "done":
            self.num.setStyleSheet(
                f"background: {t['ok_bg']}; color: {t['ok_fg']}; border: 1px solid {t['ok_bd']}; border-radius: 12px; font-weight: 700;"
            )
            self.text.setStyleSheet(f"color: {t['muted']};")
        else:
            self.num.setStyleSheet(
                f"background: {t['btn']}; color: {t['muted']}; border-radius: 12px; font-weight: 600;"
            )
            self.text.setStyleSheet(f"color: {t['muted']};")


class SetupWizard(QDialog):
    """Four-step onboarding dialog shown on first launch and reopenable from the tray."""

    def __init__(
        self,
        get_config: Callable[[], AppConfig],
        on_save_config: Callable[[AppConfig], None],
        on_log: Callable[[str], None],
        parent: QWidget | None = None,
        on_pause_osc: Callable[[], None] | None = None,
    ) -> None:
        super().__init__(parent)
        self._get_config = get_config
        self._on_save_config = on_save_config
        self._on_log = on_log
        self._on_pause_osc = on_pause_osc
        self._flow_language = detect_language(get_config().language)

        self._worker: SetupWorker | None = None
        self._deps_worker: DepsWorker | None = None
        self._scan_thread: BleScanThread | None = None
        self._test_thread: HrTestThread | None = None
        self._install_ok = False
        self._deps_missing: list[str] = []
        self._deps_hint = ""
        self._components: tuple[str, ...] = ()
        self._do_wivrn = False
        self._do_wayvr = False

        cfg = self._get_config()
        self.setWindowTitle(tr(self._flow_language, "wiz.title"))
        self.setModal(True)
        self.resize(980, 700)
        self.setMinimumSize(860, 600)

        root = QVBoxLayout(self)
        root.setContentsMargins(0, 0, 0, 0)
        root.setSpacing(0)

        header = QFrame()
        header.setObjectName("WizardHeader")
        head = QHBoxLayout(header)
        head.setContentsMargins(26, 18, 26, 14)
        head.setSpacing(12)
        head_col = QVBoxLayout()
        head_col.setSpacing(2)
        self.lbl_title = QLabel()
        self.lbl_title.setObjectName("WizardTitle")
        self.lbl_subtitle = QLabel()
        self.lbl_subtitle.setObjectName("Muted")
        self.lbl_subtitle.setWordWrap(True)
        head_col.addWidget(self.lbl_title)
        head_col.addWidget(self.lbl_subtitle)
        head.addLayout(head_col, 1)
        self.lbl_step = QLabel()
        self.lbl_step.setObjectName("WizardBadge")
        head.addWidget(self.lbl_step, 0, Qt.AlignmentFlag.AlignTop)
        root.addWidget(header)

        body = QHBoxLayout()
        body.setContentsMargins(0, 0, 0, 0)
        body.setSpacing(0)

        side = QFrame()
        side.setObjectName("WizardSide")
        side.setFixedWidth(230)
        side_col = QVBoxLayout(side)
        side_col.setContentsMargins(16, 20, 16, 16)
        side_col.setSpacing(6)
        self._steps = [_StepItem(i + 1, "") for i in range(PAGES)]
        for step in self._steps:
            side_col.addWidget(step)
        side_col.addStretch(1)
        self.lbl_side_hint = QLabel()
        self.lbl_side_hint.setObjectName("Muted")
        self.lbl_side_hint.setWordWrap(True)
        side_col.addWidget(self.lbl_side_hint)
        body.addWidget(side)

        self.stack = QStackedWidget()
        self._build_welcome_page()
        self._build_components_page()
        self._build_hr_page()
        self._build_install_page()
        body.addWidget(self.stack, 1)
        root.addLayout(body, 1)

        footer = QFrame()
        footer.setObjectName("WizardFooter")
        foot = QHBoxLayout(footer)
        foot.setContentsMargins(20, 12, 20, 12)
        foot.setSpacing(8)
        self.lbl_status = QLabel()
        self.lbl_status.setObjectName("Muted")
        self.lbl_status.setWordWrap(True)
        foot.addWidget(self.lbl_status, 1)
        self.btn_skip = QPushButton()
        self.btn_skip.clicked.connect(self._skip)
        self.btn_back = QPushButton()
        self.btn_back.clicked.connect(self._go_back)
        self.btn_next = QPushButton()
        self.btn_next.setObjectName("Primary")
        self.btn_next.clicked.connect(self._go_next)
        foot.addWidget(self.btn_skip)
        foot.addWidget(self.btn_back)
        foot.addWidget(self.btn_next)
        root.addWidget(footer)

        self._init_defaults(cfg)
        self.stack.currentChanged.connect(self._on_page_changed)
        self.retranslate(self._flow_language)
        self._on_page_changed(0)

    # ------------------------------------------------------------------ pages
    def _blank_page(self) -> tuple[QScrollArea, QVBoxLayout]:
        content = QWidget()
        content.setObjectName("WizardPageBody")
        lay = QVBoxLayout(content)
        lay.setContentsMargins(30, 24, 30, 20)
        lay.setSpacing(14)
        scroll = QScrollArea()
        scroll.setObjectName("WizardPage")
        scroll.setFrameShape(QFrame.Shape.NoFrame)
        scroll.setWidgetResizable(True)
        scroll.setWidget(content)
        return scroll, lay

    def _build_welcome_page(self) -> None:
        page, lay = self._blank_page()
        self.lbl_welcome_hero = QLabel()
        self.lbl_welcome_hero.setObjectName("WizardHero")
        self.lbl_welcome_hero.setWordWrap(True)
        lay.addWidget(self.lbl_welcome_hero)
        self.lbl_welcome_body = QLabel()
        self.lbl_welcome_body.setWordWrap(True)
        lay.addWidget(self.lbl_welcome_body)
        self._bullet_labels: list[QLabel] = []
        for _ in range(3):
            lbl = QLabel()
            lbl.setWordWrap(True)
            lbl.setObjectName("Muted")
            self._bullet_labels.append(lbl)
            lay.addWidget(lbl)
        lay.addSpacing(8)
        lang_row = QHBoxLayout()
        self.lbl_lang = QLabel()
        self.cmb_lang = QComboBox()
        self.cmb_lang.addItem("Русский", "ru")
        self.cmb_lang.addItem("English", "en")
        idx = 0 if self._flow_language == "ru" else 1
        self.cmb_lang.setCurrentIndex(idx)
        self.cmb_lang.currentIndexChanged.connect(self._on_language_changed)
        lang_row.addWidget(self.lbl_lang)
        lang_row.addWidget(self.cmb_lang)
        lang_row.addStretch(1)
        lay.addLayout(lang_row)
        lay.addStretch(1)
        self.stack.addWidget(page)

    def _component_card(
        self, lay: QVBoxLayout
    ) -> tuple[QLabel, QLabel, QComboBox]:
        card = QFrame()
        card.setObjectName("Card")
        row = QHBoxLayout(card)
        row.setContentsMargins(16, 12, 14, 12)
        row.setSpacing(16)
        col = QVBoxLayout()
        col.setSpacing(3)
        title = QLabel()
        title.setStyleSheet("font-weight: 700;")
        title.setWordWrap(True)
        desc = QLabel()
        desc.setObjectName("Muted")
        desc.setWordWrap(True)
        col.addWidget(title)
        col.addWidget(desc)
        combo = QComboBox()
        combo.setMinimumWidth(250)
        row.addLayout(col, 1)
        row.addWidget(combo, 0, Qt.AlignmentFlag.AlignVCenter)
        lay.addWidget(card)
        return title, desc, combo

    def _build_components_page(self) -> None:
        page, lay = self._blank_page()
        self.lbl_comp_title = QLabel()
        self.lbl_comp_title.setObjectName("WizardHero")
        self.lbl_comp_title.setWordWrap(True)
        self.lbl_comp_body = QLabel()
        self.lbl_comp_body.setWordWrap(True)
        self.lbl_comp_body.setObjectName("Muted")
        lay.addWidget(self.lbl_comp_title)
        lay.addWidget(self.lbl_comp_body)

        self.lbl_c_wivrn, self.lbl_c_wivrn_desc, self.cmb_wivrn = self._component_card(lay)
        self.cmb_wivrn.addItem("", "patched")
        self.cmb_wivrn.addItem("", "stock")
        self.cmb_wivrn.addItem("", "skip")

        self.lbl_c_wayvr, self.lbl_c_wayvr_desc, self.cmb_wayvr = self._component_card(lay)
        self.cmb_wayvr.addItem("", "patched")
        self.cmb_wayvr.addItem("", "stock")
        self.cmb_wayvr.addItem("", "skip")

        self.lbl_c_slimevr, self.lbl_c_slimevr_desc, self.cmb_slimevr = self._component_card(lay)
        self.cmb_slimevr.addItem("", "skip")
        self.cmb_slimevr.addItem("", "appimage")
        self.cmb_slimevr.addItem("", "flatpak")
        self.cmb_slimevr.addItem("", "aur")

        self.lbl_c_vrcx, self.lbl_c_vrcx_desc, self.cmb_vrcx = self._component_card(lay)
        self.cmb_vrcx.addItem("", "skip")
        self.cmb_vrcx.addItem("", "appimage")
        self.cmb_vrcx.addItem("", "build_src")
        lay.addStretch(1)
        self.stack.addWidget(page)

    def _build_hr_page(self) -> None:
        page, lay = self._blank_page()
        self.lbl_hr_title = QLabel()
        self.lbl_hr_title.setObjectName("WizardHero")
        self.lbl_hr_title.setWordWrap(True)
        self.lbl_hr_body = QLabel()
        self.lbl_hr_body.setObjectName("Muted")
        self.lbl_hr_body.setWordWrap(True)
        lay.addWidget(self.lbl_hr_title)
        lay.addWidget(self.lbl_hr_body)

        self.cmb_hr = QComboBox()
        for data in ("none", "ble_hr", "miband7", "pulsoid"):
            self.cmb_hr.addItem("", data)
        self.cmb_hr.currentIndexChanged.connect(self._update_hr_visibility)
        lay.addWidget(self.cmb_hr)

        self.lbl_hr_hint = QLabel()
        self.lbl_hr_hint.setWordWrap(True)
        self.lbl_hr_hint.setObjectName("HintText")
        lay.addWidget(self.lbl_hr_hint)

        # Scan row
        self.scan_widget = QWidget()
        scan_row = QHBoxLayout(self.scan_widget)
        scan_row.setContentsMargins(0, 0, 0, 0)
        self.cmb_ble = QComboBox()
        self.cmb_ble.currentIndexChanged.connect(self._on_pick_ble)
        self.btn_scan = QPushButton()
        self.btn_scan.clicked.connect(self._start_scan)
        scan_row.addWidget(self.cmb_ble, 1)
        scan_row.addWidget(self.btn_scan)
        lay.addWidget(self.scan_widget)

        # MAC row
        self.mac_widget = QWidget()
        mac_row = QHBoxLayout(self.mac_widget)
        mac_row.setContentsMargins(0, 0, 0, 0)
        self.lbl_mac = QLabel("MAC:")
        self.ed_mac = QLineEdit()
        mac_row.addWidget(self.lbl_mac)
        mac_row.addWidget(self.ed_mac, 1)
        lay.addWidget(self.mac_widget)

        # Auth key row
        self.auth_widget = QWidget()
        auth_row = QHBoxLayout(self.auth_widget)
        auth_row.setContentsMargins(0, 0, 0, 0)
        self.lbl_auth = QLabel()
        self.ed_auth = QLineEdit()
        self.ed_auth.setEchoMode(QLineEdit.EchoMode.Password)
        self.btn_show_auth = QPushButton()
        self.btn_show_auth.setCheckable(True)
        self.btn_show_auth.toggled.connect(
            lambda vis: self.ed_auth.setEchoMode(
                QLineEdit.EchoMode.Normal if vis else QLineEdit.EchoMode.Password
            )
        )
        auth_row.addWidget(self.lbl_auth)
        auth_row.addWidget(self.ed_auth, 1)
        auth_row.addWidget(self.btn_show_auth)
        lay.addWidget(self.auth_widget)

        # Pulsoid row
        self.pulsoid_widget = QWidget()
        tok_row = QHBoxLayout(self.pulsoid_widget)
        tok_row.setContentsMargins(0, 0, 0, 0)
        self.lbl_tok = QLabel()
        self.ed_pulsoid = QLineEdit()
        self.ed_pulsoid.setEchoMode(QLineEdit.EchoMode.Password)
        tok_row.addWidget(self.lbl_tok)
        tok_row.addWidget(self.ed_pulsoid, 1)
        lay.addWidget(self.pulsoid_widget)

        # Test row
        self.test_widget = QWidget()
        test_row = QHBoxLayout(self.test_widget)
        test_row.setContentsMargins(0, 0, 0, 0)
        self.btn_test = QPushButton()
        self.btn_test.clicked.connect(self._start_test)
        self.lbl_test = QLabel()
        self.lbl_test.setObjectName("Muted")
        self.lbl_test.setWordWrap(True)
        test_row.addWidget(self.btn_test)
        test_row.addWidget(self.lbl_test, 1)
        lay.addWidget(self.test_widget)
        lay.addStretch(1)
        self.stack.addWidget(page)

    def _build_install_page(self) -> None:
        page, lay = self._blank_page()
        self.lbl_install_title = QLabel()
        self.lbl_install_title.setObjectName("WizardHero")
        self.lbl_install_title.setWordWrap(True)
        self.lbl_install_body = QLabel()
        self.lbl_install_body.setObjectName("Muted")
        self.lbl_install_body.setWordWrap(True)
        lay.addWidget(self.lbl_install_title)
        lay.addWidget(self.lbl_install_body)

        self.lbl_system = QLabel()
        self.lbl_system.setObjectName("Muted")
        self.lbl_system.setWordWrap(True)
        lay.addWidget(self.lbl_system)

        self.lbl_plan = QLabel()
        self.lbl_plan.setWordWrap(True)
        self.lbl_plan.setObjectName("CmdPreview")
        lay.addWidget(self.lbl_plan)

        deps_card = QFrame()
        deps_card.setObjectName("Card")
        deps_col = QVBoxLayout(deps_card)
        deps_col.setContentsMargins(16, 12, 16, 12)
        deps_col.setSpacing(6)
        self.lbl_deps_title = QLabel()
        self.lbl_deps_title.setStyleSheet("font-weight: 700;")
        self.lbl_deps = QLabel()
        self.lbl_deps.setWordWrap(True)
        self.lbl_deps.setObjectName("Muted")
        dep_buttons = QHBoxLayout()
        self.btn_install_deps = QPushButton()
        self.btn_install_deps.clicked.connect(self._install_deps)
        self.btn_copy_deps = QPushButton()
        self.btn_copy_deps.clicked.connect(self._copy_deps)
        dep_buttons.addWidget(self.btn_install_deps)
        dep_buttons.addWidget(self.btn_copy_deps)
        dep_buttons.addStretch(1)
        deps_col.addWidget(self.lbl_deps_title)
        deps_col.addWidget(self.lbl_deps)
        deps_col.addLayout(dep_buttons)
        lay.addWidget(deps_card)

        self.chk_rapl = QCheckBox()
        self.chk_rapl.setChecked(True)
        self.chk_hook = QCheckBox()
        self.chk_hook.setChecked(True)
        lay.addWidget(self.chk_rapl)
        lay.addWidget(self.chk_hook)

        self.btn_install = QPushButton()
        self.btn_install.setObjectName("Success")
        self.btn_install.clicked.connect(self._start_install)
        lay.addWidget(self.btn_install)

        self.console = QPlainTextEdit()
        self.console.setObjectName("LogView")
        self.console.setReadOnly(True)
        self.console.setMinimumHeight(150)
        self.console.setVisible(False)
        lay.addWidget(self.console)

        self.lbl_result = QLabel()
        self.lbl_result.setWordWrap(True)
        lay.addWidget(self.lbl_result)
        lay.addStretch(1)
        self.stack.addWidget(page)

    # --------------------------------------------------------------- defaults
    def _init_defaults(self, cfg: AppConfig) -> None:
        wivrn_installed = shutil.which("wivrn-server") is not None
        wayvr_installed = resolve_wayvr_bin(cfg) is not None

        wivrn_mode = "skip" if wivrn_installed else cfg.wivrn_build_mode
        wivrn_idx = self.cmb_wivrn.findData(wivrn_mode)
        self.cmb_wivrn.setCurrentIndex(max(0, wivrn_idx))

        wayvr_mode = "skip" if wayvr_installed else cfg.wayvr_build_mode
        wayvr_idx = self.cmb_wayvr.findData(wayvr_mode)
        self.cmb_wayvr.setCurrentIndex(max(0, wayvr_idx))

        idx = self.cmb_slimevr.findData(cfg.slimevr_mode)
        self.cmb_slimevr.setCurrentIndex(max(0, idx))
        idx = self.cmb_vrcx.findData(cfg.vrcx_mode)
        self.cmb_vrcx.setCurrentIndex(max(0, idx))

        hr = cfg.hr_source if cfg.hr_source in ("none", "ble_hr", "miband7", "pulsoid", "http") else "miband7"
        if hr == "http" and self.cmb_hr.findData("http") < 0:
            self.cmb_hr.addItem("HTTP (/hr?bpm=72)", "http")
        idx = self.cmb_hr.findData(hr)
        self.cmb_hr.setCurrentIndex(max(0, idx))
        self.ed_mac.setText(cfg.miband7_mac or cfg.ble_hr_mac)
        self.ed_auth.setText(cfg.miband7_auth_key)
        self.ed_pulsoid.setText(cfg.pulsoid_token)

        self._update_hr_visibility()
        self._update_summary()
        self._refresh_deps()

    # ------------------------------------------------------------- navigation
    def _go(self, index: int) -> None:
        self.stack.setCurrentIndex(index)

    def _go_back(self) -> None:
        if self.stack.currentIndex() > 0:
            self._go(self.stack.currentIndex() - 1)

    def _go_next(self) -> None:
        index = self.stack.currentIndex()
        if index == 0:
            self._go(1)
        elif index == 1:
            self._save_components()
            self._update_summary()
            self._go(2)
        elif index == 2:
            self._save_hr()
            self._refresh_deps()
            self._go(3)
        else:
            if self._install_ok:
                self._finish()
            elif self._worker is not None and self._worker.isRunning():
                return
            else:
                self._start_install()

    def _on_page_changed(self, index: int) -> None:
        self.lbl_step.setText(tr(self._flow_language, "wiz.step_of", n=index + 1, total=PAGES))
        for i, step in enumerate(self._steps):
            step.set_state("current" if i == index else ("done" if i < index else "todo"))
        self.btn_back.setVisible(index > 0)
        self.btn_skip.setVisible(index < PAGES - 1)
        if index == PAGES - 1:
            self._refresh_deps()
            self._update_summary()
        self._update_footer()

    def _update_footer(self) -> None:
        index = self.stack.currentIndex()
        busy = (
            (self._worker is not None and self._worker.isRunning())
            or (self._deps_worker is not None and self._deps_worker.isRunning())
        )
        if index == PAGES - 1:
            if self._install_ok:
                self.btn_next.setText(tr(self._flow_language, "wiz.finish"))
            elif self._worker is not None and self._worker.isRunning():
                self.btn_next.setText(tr(self._flow_language, "wiz.installing"))
            else:
                self.btn_next.setText(tr(self._flow_language, "wiz.install_btn"))
        else:
            self.btn_next.setText(tr(self._flow_language, "wiz.next"))
        self.btn_next.setEnabled(not busy)
        self.btn_back.setEnabled(not busy)
        self.btn_skip.setEnabled(not busy)
        self.btn_install_deps.setEnabled(not busy and bool(self._deps_missing))
        self.btn_install.setEnabled(not busy)

    def _skip(self) -> None:
        cfg = self._get_config()
        cfg.onboarding_completed = True
        self._on_save_config(cfg)
        self._on_log("[setup] wizard skipped; it can be reopened from Getting Started")
        self.accept()

    def _finish(self) -> None:
        cfg = self._get_config()
        cfg.onboarding_completed = True
        self._on_save_config(cfg)
        self.accept()

    # ---------------------------------------------------------------- language
    def _on_language_changed(self) -> None:
        lang = str(self.cmb_lang.currentData())
        if lang == self._flow_language:
            return
        self._flow_language = lang
        cfg = self._get_config()
        cfg.language = lang
        self._on_save_config(cfg)
        self.retranslate(lang)

    # ------------------------------------------------------------------ state
    def _save_components(self) -> None:
        cfg = self._get_config()
        wivrn = str(self.cmb_wivrn.currentData())
        self._do_wivrn = wivrn != "skip"
        if wivrn in ("patched", "stock"):
            cfg.wivrn_build_mode = wivrn
        wayvr = str(self.cmb_wayvr.currentData())
        self._do_wayvr = wayvr != "skip"
        if wayvr in ("patched", "stock"):
            cfg.wayvr_build_mode = wayvr
        cfg.vrcx_mode = str(self.cmb_vrcx.currentData())
        cfg.slimevr_mode = str(self.cmb_slimevr.currentData())
        if cfg.slimevr_mode != "skip":
            cfg.auto_start_slimevr = True
        self._on_save_config(cfg)

    def _save_hr(self) -> AppConfig:
        cfg = self._get_config()
        source = str(self.cmb_hr.currentData())
        cfg.hr_source = source
        mac = self.ed_mac.text().strip().upper()
        if source == "ble_hr":
            cfg.ble_hr_mac = mac
        elif source == "miband7":
            cfg.miband7_mac = mac
            cfg.miband7_auth_key = (
                normalize_hex_key(self.ed_auth.text()) if self.ed_auth.text().strip() else ""
            )
        elif source == "pulsoid":
            token = self.ed_pulsoid.text().strip()
            cfg.pulsoid_token = token
            if not token:
                cfg.hr_source = "http"
        self._on_save_config(cfg)
        return cfg

    def _selected_components(self) -> tuple[str, ...]:
        cfg = self._get_config()
        self._do_wivrn = str(self.cmb_wivrn.currentData()) != "skip"
        self._do_wayvr = str(self.cmb_wayvr.currentData()) != "skip"
        return plan_components(cfg, self._do_wivrn, self._do_wayvr)

    def _update_summary(self) -> None:
        lang = self._flow_language
        parts: list[str] = []
        for combo, name_key in (
            (self.cmb_wivrn, "wiz.name_wivrn"),
            (self.cmb_wayvr, "wiz.name_wayvr"),
            (self.cmb_slimevr, "wiz.name_slimevr"),
            (self.cmb_vrcx, "wiz.name_vrcx"),
        ):
            if str(combo.currentData()) != "skip":
                parts.append(
                    tr(lang, "wiz.plan_item", name=tr(lang, name_key), choice=combo.currentText())
                )
        parts.append(
            tr(
                lang,
                "wiz.plan_item",
                name=tr(lang, "wiz.name_hr"),
                choice=self.cmb_hr.currentText(),
            )
        )
        self.lbl_plan.setText(tr(lang, "wiz.plan", plan="\n• " + "\n• ".join(parts)))

    def _update_hr_visibility(self) -> None:
        lang = self._flow_language
        source = str(self.cmb_hr.currentData())
        ble = source in ("ble_hr", "miband7")
        self.scan_widget.setVisible(ble)
        self.mac_widget.setVisible(ble)
        self.auth_widget.setVisible(source == "miband7")
        self.test_widget.setVisible(ble)
        self.pulsoid_widget.setVisible(source == "pulsoid")
        if source == "miband7":
            self.lbl_hr_hint.setText(tr(lang, "wiz.hr_hint_miband"))
        elif source == "ble_hr":
            self.lbl_hr_hint.setText(tr(lang, "wiz.hr_hint_ble"))
        elif source == "pulsoid":
            self.lbl_hr_hint.setText(tr(lang, "wiz.hr_hint_pulsoid"))
        else:
            self.lbl_hr_hint.setText(tr(lang, "wiz.hr_hint_none"))

    # --------------------------------------------------------------- deps
    def _refresh_deps(self) -> None:
        lang = self._flow_language
        components = self._selected_components()
        self._components = components
        self._deps_missing = []
        self._deps_hint = ""
        distro = detect_distro_id()
        gpu = detect_gpu_vendor().upper()
        self.lbl_system.setText(tr(lang, "wiz.system_line", distro=distro, gpu=gpu))

        supported = build_deps_supported(distro)
        immutable = is_immutable_distro()
        if not components:
            self.lbl_deps.setText(tr(lang, "wiz.deps_none"))
            self.btn_install_deps.setVisible(False)
            self.btn_copy_deps.setVisible(False)
        elif not supported:
            self.lbl_deps.setText(tr(lang, "wiz.deps_unsupported"))
            self.btn_install_deps.setVisible(False)
            self.btn_copy_deps.setVisible(False)
        else:
            missing, hint = find_missing_build_deps(components, distro)
            self._deps_missing = missing
            self._deps_hint = hint
            if missing:
                self.lbl_deps.setText(
                    tr(lang, "wiz.deps_missing", pkgs=", ".join(missing))
                    + ("\n" + tr(lang, "wiz.deps_immutable") if immutable else "")
                )
                self.btn_install_deps.setVisible(not immutable)
                self.btn_copy_deps.setVisible(bool(hint))
            else:
                self.lbl_deps.setText(tr(lang, "wiz.deps_ok"))
                self.btn_install_deps.setVisible(False)
                self.btn_copy_deps.setVisible(False)
        self._update_summary()

    def _copy_deps(self) -> None:
        if self._deps_hint:
            QApplication.clipboard().setText(self._deps_hint)
            self.lbl_status.setText(tr(self._flow_language, "wiz.deps_copied"))

    def _install_deps(self) -> None:
        if not self._components:
            return
        if self._deps_worker is not None and self._deps_worker.isRunning():
            return
        if is_immutable_distro():
            QMessageBox.warning(
                self,
                tr(self._flow_language, "wiz.deps_title"),
                tr(self._flow_language, "wiz.deps_immutable") + "\n\n" + self._deps_hint,
            )
            return
        self.console.setVisible(True)
        self.console.clear()
        self.btn_install_deps.setEnabled(False)
        self.lbl_status.setText(tr(self._flow_language, "wiz.deps_installing"))
        self._deps_worker = DepsWorker(self._components, self)
        self._deps_worker.log_line.connect(self._append_log)
        self._deps_worker.done.connect(self._on_deps_done)
        self._deps_worker.start()

    def _on_deps_done(self, ok: bool, msg: str) -> None:
        self.btn_install_deps.setEnabled(True)
        self.lbl_status.setText(msg)
        self._on_log(f"[deps] {msg}")
        self._refresh_deps()

    # ------------------------------------------------------------- install
    def _start_install(self) -> None:
        if self._worker is not None and self._worker.isRunning():
            return
        lang = self._flow_language
        self._save_components()
        cfg = self._save_hr()
        self._refresh_deps()
        auto_deps = False
        if self._deps_missing:
            if is_immutable_distro() or not build_deps_supported():
                QMessageBox.warning(
                    self,
                    tr(lang, "wiz.deps_title"),
                    tr(lang, "wiz.ask_deps_manual", cmd=self._deps_hint),
                )
                return
            answer = QMessageBox.question(
                self,
                tr(lang, "wiz.ask_deps_title"),
                tr(lang, "wiz.ask_deps", pkgs=", ".join(self._deps_missing)),
                QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
                QMessageBox.StandardButton.Yes,
            )
            if answer != QMessageBox.StandardButton.Yes:
                return
            auto_deps = True

        self._install_ok = False
        self.console.setVisible(True)
        self.console.clear()
        self.lbl_result.setText("")
        self.btn_install.setEnabled(False)
        self._update_footer()
        self._worker = SetupWorker(
            cfg,
            do_wivrn=self._do_wivrn,
            do_wayvr=self._do_wayvr,
            do_vrcx=(cfg.vrcx_mode != "skip"),
            do_slimevr=(cfg.slimevr_mode != "skip"),
            do_rapl=self.chk_rapl.isChecked(),
            do_hook=self.chk_hook.isChecked(),
            auto_install_deps=auto_deps,
            parent=self,
        )
        self._worker.log_line.connect(self._append_log)
        self._worker.done.connect(self._on_install_done)
        self._worker.start()

    def _append_log(self, line: str) -> None:
        self.console.appendPlainText(line)
        self._on_log(line)

    def _on_install_done(self, ok: bool, msg: str) -> None:
        lang = self._flow_language
        self.btn_install.setEnabled(True)
        t = theme_tokens()
        if ok:
            self._install_ok = True
            cfg = self._get_config()
            cfg.onboarding_completed = True
            self._on_save_config(cfg)
            self.lbl_result.setText(tr(lang, "wiz.done_ok"))
            self.lbl_result.setStyleSheet(f"color: {t['ok_fg']}; font-weight: 700;")
        else:
            self.lbl_result.setText(tr(lang, "wiz.done_err", msg=msg))
            self.lbl_result.setStyleSheet(f"color: {t['err_fg']};")
            self.btn_install.setText(tr(lang, "wiz.retry"))
        self._append_log(self.lbl_result.text())
        self._refresh_deps()
        self._update_footer()

    # -------------------------------------------------------------- BLE test
    def _start_scan(self) -> None:
        if self._scan_thread is not None and self._scan_thread.isRunning():
            return
        self.btn_scan.setEnabled(False)
        self.btn_scan.setText(tr(self._flow_language, "gs.scanning"))
        self._scan_thread = BleScanThread(self)
        self._scan_thread.finished_scan.connect(self._on_scan_done)
        self._scan_thread.start()

    def _on_scan_done(self, devices: list, err: str) -> None:
        self.btn_scan.setEnabled(True)
        self.btn_scan.setText(tr(self._flow_language, "gs.scan_btn"))
        if err:
            self.lbl_test.setText(err)
            return
        self.cmb_ble.blockSignals(True)
        self.cmb_ble.clear()
        for kind, rssi, addr, name, _uuids in devices:
            tag = "[Mi Band]" if kind == "miband7" else ("[HR 0x180D]" if kind == "ble_hr" else "[BLE]")
            self.cmb_ble.addItem(f"{tag} {name} ({addr}) {rssi}dBm", addr)
        self.cmb_ble.blockSignals(False)
        if devices:
            self.ed_mac.setText(devices[0][2])

    def _on_pick_ble(self, index: int) -> None:
        addr = self.cmb_ble.itemData(index)
        if addr:
            self.ed_mac.setText(str(addr))

    def _start_test(self) -> None:
        if self._test_thread is not None and self._test_thread.isRunning():
            return
        cfg = self._save_hr()
        source = cfg.hr_source
        if source not in ("ble_hr", "miband7"):
            return
        lang = self._flow_language
        t = theme_tokens()
        if source == "miband7" and len(cfg.miband7_auth_key) != 32:
            self.lbl_test.setStyleSheet(f"color: {t['err_fg']};")
            self.lbl_test.setText(tr(lang, "gs.hr_test_need_key"))
            return
        if self._on_pause_osc is not None:
            self._on_pause_osc()
        mac = cfg.miband7_mac if source == "miband7" else cfg.ble_hr_mac
        self.btn_test.setEnabled(False)
        self.btn_test.setText(tr(lang, "gs.testing"))
        self.lbl_test.setStyleSheet(f"color: {t['muted']};")
        self.lbl_test.setText(tr(lang, "gs.hr_test_wait"))
        self._test_thread = HrTestThread(source, mac, cfg.miband7_auth_key, self)
        self._test_thread.progress.connect(self.lbl_test.setText)
        self._test_thread.finished_test.connect(self._on_test_done)
        self._test_thread.start()

    def _on_test_done(self, ok: bool, msg: str) -> None:
        lang = self._flow_language
        self.btn_test.setEnabled(True)
        self.btn_test.setText(tr(lang, "gs.test_btn"))
        if not ok and msg == "__TIMEOUT__":
            msg = tr(lang, "gs.hr_test_timeout")
        t = theme_tokens()
        self.lbl_test.setStyleSheet(f"color: {t['ok_fg'] if ok else t['err_fg']};")
        self.lbl_test.setText(msg)

    # ------------------------------------------------------------ translation
    def retranslate(self, lang: str) -> None:
        self._flow_language = lang
        self.setWindowTitle(tr(lang, "wiz.title"))
        self.lbl_title.setText(tr(lang, "wiz.title"))
        self.lbl_subtitle.setText(tr(lang, "wiz.subtitle"))
        self.lbl_side_hint.setText(tr(lang, "wiz.side_hint"))
        for step, key in zip(
            self._steps,
            ("wiz.step_welcome", "wiz.step_components", "wiz.step_hr", "wiz.step_install"),
        ):
            step.text.setText(tr(lang, key))
        self.btn_skip.setText(tr(lang, "wiz.skip"))
        self.btn_back.setText(tr(lang, "wiz.back"))

        self.lbl_welcome_hero.setText(tr(lang, "wiz.welcome_title"))
        self.lbl_welcome_body.setText(tr(lang, "wiz.welcome_body"))
        for lbl, key in zip(
            self._bullet_labels,
            ("wiz.welcome_b1", "wiz.welcome_b2", "wiz.welcome_b3"),
        ):
            lbl.setText("•  " + tr(lang, key))
        self.lbl_lang.setText(tr(lang, "wiz.lang_label"))

        self.lbl_comp_title.setText(tr(lang, "wiz.components_title"))
        self.lbl_comp_body.setText(tr(lang, "wiz.components_body"))
        self.lbl_c_wivrn.setText(tr(lang, "wiz.wivrn"))
        self.lbl_c_wivrn_desc.setText(tr(lang, "wiz.wivrn_desc"))
        self.cmb_wivrn.setItemText(0, tr(lang, "wiz.wivrn_patched"))
        self.cmb_wivrn.setItemText(1, tr(lang, "wiz.wivrn_stock"))
        self.cmb_wivrn.setItemText(2, tr(lang, "wiz.wivrn_skip"))
        self.lbl_c_wayvr.setText(tr(lang, "wiz.wayvr"))
        self.lbl_c_wayvr_desc.setText(tr(lang, "wiz.wayvr_desc"))
        self.cmb_wayvr.setItemText(0, tr(lang, "wiz.wayvr_patched"))
        self.cmb_wayvr.setItemText(1, tr(lang, "wiz.wayvr_stock"))
        self.cmb_wayvr.setItemText(2, tr(lang, "wiz.wayvr_skip"))
        self.lbl_c_slimevr.setText(tr(lang, "wiz.slimevr"))
        self.lbl_c_slimevr_desc.setText(tr(lang, "wiz.slimevr_desc"))
        self.cmb_slimevr.setItemText(0, tr(lang, "gs.slimevr_skip"))
        self.cmb_slimevr.setItemText(1, tr(lang, "gs.slimevr_appimage"))
        self.cmb_slimevr.setItemText(2, tr(lang, "gs.slimevr_flatpak"))
        self.cmb_slimevr.setItemText(3, tr(lang, "gs.slimevr_aur"))
        self.lbl_c_vrcx.setText(tr(lang, "wiz.vrcx"))
        self.lbl_c_vrcx_desc.setText(tr(lang, "wiz.vrcx_desc"))
        self.cmb_vrcx.setItemText(0, tr(lang, "gs.vrcx_skip"))
        self.cmb_vrcx.setItemText(1, tr(lang, "gs.vrcx_appimage"))
        self.cmb_vrcx.setItemText(2, tr(lang, "gs.vrcx_src"))

        self.lbl_hr_title.setText(tr(lang, "wiz.hr_title"))
        self.lbl_hr_body.setText(tr(lang, "wiz.hr_body"))
        self.cmb_hr.setItemText(0, tr(lang, "gs.hr_none"))
        self.cmb_hr.setItemText(1, tr(lang, "gs.hr_ble"))
        self.cmb_hr.setItemText(2, tr(lang, "gs.hr_miband7"))
        self.cmb_hr.setItemText(3, tr(lang, "gs.hr_pulsoid"))
        self.lbl_mac.setText(tr(lang, "osc.mac_lbl"))
        self.ed_mac.setPlaceholderText(tr(lang, "gs.mac_ph"))
        self.lbl_auth.setText(tr(lang, "osc.auth_lbl"))
        self.ed_auth.setPlaceholderText(tr(lang, "gs.auth_ph"))
        self.lbl_tok.setText(tr(lang, "osc.tok_lbl"))
        self.ed_pulsoid.setPlaceholderText(tr(lang, "gs.pulsoid_ph"))
        self.btn_scan.setText(tr(lang, "gs.scan_btn"))
        self.btn_test.setText(tr(lang, "gs.test_btn"))
        self.btn_show_auth.setText(tr(lang, "osc.show"))

        self.lbl_install_title.setText(tr(lang, "wiz.install_title"))
        self.lbl_install_body.setText(tr(lang, "wiz.install_body"))
        self.lbl_deps_title.setText(tr(lang, "wiz.deps_title"))
        self.btn_install_deps.setText(tr(lang, "wiz.deps_install"))
        self.btn_copy_deps.setText(tr(lang, "wiz.deps_copy"))
        self.chk_rapl.setText(tr(lang, "wiz.rapl"))
        self.chk_hook.setText(tr(lang, "wiz.hook"))
        self.btn_install.setText(tr(lang, "wiz.install_btn"))
        self.lbl_step.setText(
            tr(lang, "wiz.step_of", n=self.stack.currentIndex() + 1, total=PAGES)
        )
        self._update_hr_visibility()
        self._update_summary()
        self._refresh_deps()
        self._update_footer()

    # ---------------------------------------------------------------- cleanup
    def shutdown(self) -> None:
        for worker in (self._worker, self._deps_worker):
            if worker is not None and worker.isRunning():
                worker.stop_ev.set()
                worker.wait(5000)
        if self._scan_thread is not None and self._scan_thread.isRunning():
            self._scan_thread.wait(7000)
        if self._test_thread is not None and self._test_thread.isRunning():
            self._test_thread.wait(2000)

    def closeEvent(self, event: QCloseEvent) -> None:
        self.shutdown()
        super().closeEvent(event)
