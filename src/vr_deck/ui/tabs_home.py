"""Beginner-friendly Home tab: 1-click VR launch, 4 clean status tiles, and 1-click auto-fix."""
from __future__ import annotations

from typing import Callable

from PySide6.QtCore import Qt, QThread, Signal
from PySide6.QtWidgets import (
    QFrame,
    QGridLayout,
    QHBoxLayout,
    QLabel,
    QPushButton,
    QScrollArea,
    QVBoxLayout,
    QWidget,
)

from ..config import AppConfig
from ..fork_builder import _ensure_wivrn_openxr_runtime, configure_vrchat_steam_launch_options
from ..i18n import tr
from ..osc_service import BridgeSnapshot
from ..preflight import CheckResult, apply_rapl_permission_fix, open_wivrn_firewall_ports
from ..vr_session import VrStatus, write_compact_wivrn_session_sh
from .widgets import CollapsibleSection, StatusPill, StatusTile
from .workers import PreflightWorker


class _QuickFixWorker(QThread):
    """Apply safe 1-click system fixes (firewall, RAPL, Steam LaunchOptions, WiVRn hook)."""

    done = Signal(bool, str)

    def __init__(self, cfg: AppConfig, failed_keys: set[str], parent=None) -> None:
        super().__init__(parent)
        self.cfg = cfg
        self.failed_keys = failed_keys

    def run(self) -> None:
        msgs: list[str] = []
        all_ok = True
        if "firewall" in self.failed_keys:
            ok, msg = open_wivrn_firewall_ports()
            all_ok = all_ok and ok
            msgs.append(msg)
        if "rapl" in self.failed_keys:
            ok, msg = apply_rapl_permission_fix()
            all_ok = all_ok and ok
            msgs.append(msg)
        if "steam" in self.failed_keys:
            rt_msg = _ensure_wivrn_openxr_runtime()
            if rt_msg:
                msgs.append(rt_msg)
            ok, msg = configure_vrchat_steam_launch_options(lambda _s: None)
            all_ok = all_ok and ok
            msgs.append(msg)
        if "wivrn_hook" in self.failed_keys:
            ok, msg = write_compact_wivrn_session_sh(self.cfg)
            all_ok = all_ok and ok
            msgs.append(msg)
        self.done.emit(all_ok, " | ".join(m for m in msgs if m) or "OK")


class HomeTab(QWidget):
    """Clean, zero-jargon home screen for launching and monitoring VR in 1 click."""

    launch_suite_requested = Signal()
    launch_wivrn_requested = Signal()
    launch_vrchat_requested = Signal()
    toggle_wayvr_requested = Signal(bool)
    toggle_osc_requested = Signal(bool)
    open_hr_tab_requested = Signal()
    open_wizard_requested = Signal()

    def __init__(
        self,
        get_cfg: Callable[[], AppConfig],
        append_log: Callable[[str], None],
        parent: QWidget | None = None,
    ) -> None:
        super().__init__(parent)
        self._get_cfg = get_cfg
        self._append_log = append_log
        self._lang = "ru"
        self._checks: list[CheckResult] = []
        self._gpu = ""
        self._preflight_worker: PreflightWorker | None = None
        self._fix_worker: _QuickFixWorker | None = None
        self._last_vr = VrStatus()
        self._last_osc = BridgeSnapshot()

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

        # --- Hero Card ---
        hero = QFrame()
        hero.setObjectName("HeroCard")
        hero_lay = QVBoxLayout(hero)
        hero_lay.setContentsMargins(20, 18, 20, 18)
        hero_lay.setSpacing(12)

        hero_top = QHBoxLayout()
        hero_top.setSpacing(10)
        self.lbl_hero_title = QLabel()
        self.lbl_hero_title.setObjectName("WizardHero")
        self.hero_pill = StatusPill("...", "muted")
        hero_top.addWidget(self.lbl_hero_title)
        hero_top.addStretch(1)
        hero_top.addWidget(self.hero_pill)
        hero_lay.addLayout(hero_top)

        self.lbl_hero_sub = QLabel()
        self.lbl_hero_sub.setObjectName("Muted")
        self.lbl_hero_sub.setWordWrap(True)
        hero_lay.addWidget(self.lbl_hero_sub)

        hero_btns = QHBoxLayout()
        hero_btns.setSpacing(10)
        self.btn_launch_vr = QPushButton()
        self.btn_launch_vr.setObjectName("HeroPrimary")
        self.btn_launch_vr.setCursor(Qt.CursorShape.PointingHandCursor)
        self.btn_launch_vr.clicked.connect(self.launch_suite_requested.emit)

        self.btn_open_wivrn = QPushButton()
        self.btn_open_wivrn.clicked.connect(self.launch_wivrn_requested.emit)

        self.btn_launch_vrchat = QPushButton()
        self.btn_launch_vrchat.clicked.connect(self.launch_vrchat_requested.emit)

        hero_btns.addWidget(self.btn_launch_vr)
        hero_btns.addWidget(self.btn_open_wivrn)
        hero_btns.addWidget(self.btn_launch_vrchat)
        hero_btns.addStretch(1)
        hero_lay.addLayout(hero_btns)
        layout.addWidget(hero)

        # --- 1-Click Fix Banner (only shown when something is broken) ---
        self.warn_banner = QFrame()
        self.warn_banner.setObjectName("WarnBanner")
        wb_lay = QHBoxLayout(self.warn_banner)
        wb_lay.setContentsMargins(16, 12, 16, 12)
        wb_lay.setSpacing(12)
        wb_text = QVBoxLayout()
        wb_text.setSpacing(2)
        self.lbl_warn_title = QLabel()
        self.lbl_warn_title.setStyleSheet("font-weight: 700;")
        self.lbl_warn_sub = QLabel()
        self.lbl_warn_sub.setObjectName("Muted")
        self.lbl_warn_sub.setWordWrap(True)
        wb_text.addWidget(self.lbl_warn_title)
        wb_text.addWidget(self.lbl_warn_sub)
        wb_lay.addLayout(wb_text, 1)

        self.btn_fix_all = QPushButton()
        self.btn_fix_all.setObjectName("Primary")
        self.btn_fix_all.clicked.connect(self._on_fix_clicked)
        wb_lay.addWidget(self.btn_fix_all)
        self.warn_banner.hide()
        layout.addWidget(self.warn_banner)

        # --- 2x2 Status Tiles ---
        grid = QGridLayout()
        grid.setSpacing(12)

        self.tile_wivrn = StatusTile("", "")
        self.tile_wivrn.btn_action.clicked.connect(self._on_wivrn_tile_action)
        self.tile_wayvr = StatusTile("", "")
        self.tile_wayvr.btn_action.clicked.connect(
            lambda: self.toggle_wayvr_requested.emit(not self._last_vr.wayvr_active)
        )
        self.tile_hr = StatusTile("", "")
        self.tile_hr.btn_action.clicked.connect(self.open_hr_tab_requested.emit)
        self.tile_osc = StatusTile("", "")
        self.tile_osc.btn_action.clicked.connect(
            lambda: self.toggle_osc_requested.emit(not self._last_osc.running)
        )

        grid.addWidget(self.tile_wivrn, 0, 0)
        grid.addWidget(self.tile_wayvr, 0, 1)
        grid.addWidget(self.tile_hr, 1, 0)
        grid.addWidget(self.tile_osc, 1, 1)
        layout.addLayout(grid)

        # --- Collapsible System Checks (hidden by default) ---
        self.checks_section = CollapsibleSection("", expanded=False)
        checks_card = QFrame()
        checks_card.setObjectName("Card")
        cc_lay = QVBoxLayout(checks_card)
        cc_lay.setContentsMargins(14, 12, 14, 12)
        cc_lay.setSpacing(6)
        self.checks_list_layout = QVBoxLayout()
        self.checks_list_layout.setSpacing(6)
        cc_lay.addLayout(self.checks_list_layout)

        chk_foot = QHBoxLayout()
        self.btn_recheck = QPushButton()
        self.btn_recheck.clicked.connect(self.run_checks)
        chk_foot.addStretch(1)
        chk_foot.addWidget(self.btn_recheck)
        cc_lay.addLayout(chk_foot)

        self.checks_section.body_layout.addWidget(checks_card)
        layout.addWidget(self.checks_section)
        layout.addStretch(1)

    def retranslate(self, lang: str) -> None:
        self._lang = lang
        self.btn_launch_vr.setText(f"▶  {tr(lang, 'home.launch_vr')}")
        self.btn_open_wivrn.setText(tr(lang, "home.open_wivrn"))
        self.btn_launch_vrchat.setText(tr(lang, "home.launch_vrchat"))
        self.btn_fix_all.setText(tr(lang, "home.fix_one_click"))
        self.btn_recheck.setText(tr(lang, "home.recheck"))

        self.tile_wivrn.lbl_title.setText(tr(lang, "home.tile_headset"))
        self.tile_wayvr.lbl_title.setText(tr(lang, "home.tile_overlay"))
        self.tile_hr.lbl_title.setText(tr(lang, "home.tile_hr"))
        self.tile_hr.btn_action.setText(tr(lang, "home.btn_configure"))
        self.tile_osc.lbl_title.setText(tr(lang, "home.tile_osc"))

        self._render_checks()
        self.update_status(self._last_vr, self._last_osc)

    def run_checks(self) -> None:
        if self._preflight_worker is not None and self._preflight_worker.isRunning():
            return
        self._preflight_worker = PreflightWorker(self._get_cfg(), self._gpu, self)
        self._preflight_worker.results_ready.connect(self._on_checks_ready)
        self._preflight_worker.start()

    def _on_checks_ready(self, results: list, gpu: str) -> None:
        self._checks = results
        if gpu:
            self._gpu = gpu
        self._render_checks()
        self.update_status(self._last_vr, self._last_osc)

    def _render_checks(self) -> None:
        while self.checks_list_layout.count():
            item = self.checks_list_layout.takeAt(0)
            if item.widget():
                item.widget().deleteLater()

        ok_count = sum(1 for c in self._checks if c.status == "ok")
        total = len(self._checks)
        self.checks_section.set_title(tr(self._lang, "home.checks_toggle", ok=ok_count, total=total))

        for c in self._checks:
            row = QHBoxLayout()
            row.setSpacing(8)
            is_ok = c.status == "ok"
            badge = StatusPill("OK" if is_ok else "!", "ok" if is_ok else "warn")
            badge.setFixedWidth(40)
            lbl = QLabel(f"<b>{c.title}</b> — {c.summary}")
            lbl.setWordWrap(True)
            row.addWidget(badge)
            row.addWidget(lbl, 1)
            wrap = QWidget()
            wrap.setLayout(row)
            self.checks_list_layout.addWidget(wrap)

        failed = [c for c in self._checks if c.status != "ok"]
        if not self._checks:
            self.lbl_hero_title.setText(tr(self._lang, "home.ready_title"))
            self.lbl_hero_sub.setText(tr(self._lang, "home.ready_sub"))
            self.hero_pill.set_state("muted", "...")
            self.warn_banner.hide()
        elif not failed:
            self.lbl_hero_title.setText(tr(self._lang, "home.ready_title"))
            self.lbl_hero_sub.setText(tr(self._lang, "home.ready_sub"))
            self.hero_pill.set_state("ok", f"{ok_count}/{total} OK")
            self.warn_banner.hide()
        else:
            self.lbl_hero_title.setText(tr(self._lang, "home.need_setup_title", n=len(failed)))
            self.lbl_hero_sub.setText(tr(self._lang, "home.need_setup_sub"))
            self.hero_pill.set_state("warn", f"{ok_count}/{total}")
            self.lbl_warn_title.setText(tr(self._lang, "home.need_setup_title", n=len(failed)))
            self.lbl_warn_sub.setText(", ".join(c.title for c in failed[:3]))
            self.warn_banner.show()

    def update_status(self, vr: VrStatus, osc: BridgeSnapshot) -> None:
        self._last_vr = vr
        self._last_osc = osc
        lang = self._lang

        # 1. WiVRn tile
        wivrn_check = next((c for c in self._checks if c.check_id == "wivrn"), None)
        wivrn_missing = wivrn_check is not None and wivrn_check.status != "ok"
        if vr.headset_connected:
            self.tile_wivrn.set_status("ok", tr(lang, "home.st_connected"), tr(lang, "home.st_connected"))
            self.tile_wivrn.btn_action.setText(tr(lang, "home.btn_open"))
        elif vr.wivrn_server_active:
            self.tile_wivrn.set_status("info", tr(lang, "home.st_waiting"), tr(lang, "home.st_waiting"))
            self.tile_wivrn.btn_action.setText(tr(lang, "home.btn_open"))
        elif wivrn_missing:
            self.tile_wivrn.set_status("warn", tr(lang, "home.st_missing"), tr(lang, "home.st_missing"))
            self.tile_wivrn.btn_action.setText(tr(lang, "home.btn_install"))
        else:
            self.tile_wivrn.set_status("info", tr(lang, "home.st_ready"), tr(lang, "home.st_ready"))
            self.tile_wivrn.btn_action.setText(tr(lang, "home.btn_open"))

        # 2. WayVR tile
        if vr.wayvr_active:
            self.tile_wayvr.set_status("ok", tr(lang, "home.st_on"), tr(lang, "home.st_on"))
            self.tile_wayvr.btn_action.setText(tr(lang, "home.btn_turn_off"))
        else:
            self.tile_wayvr.set_status("muted", tr(lang, "home.st_off"), tr(lang, "home.st_off"))
            self.tile_wayvr.btn_action.setText(tr(lang, "home.btn_turn_on"))

        # 3. Heart Rate tile
        cfg = self._get_cfg()
        if cfg.hr_source == "none":
            self.tile_hr.set_status("muted", tr(lang, "home.st_off"), "--", tr(lang, "hr.src_none"))
        elif osc.bpm > 0:
            self.tile_hr.set_status("ok", "LIVE", f"♥ {osc.bpm} BPM", osc.hr_status)
        else:
            self.tile_hr.set_status("warn" if osc.running else "muted", tr(lang, "home.st_waiting"), "-- BPM", osc.hr_status or cfg.hr_source)

        # 4. OSC / Chatbox tile
        if osc.running:
            sub = f"{osc.packets_sent} msg" if osc.packets_sent else tr(lang, "home.st_on")
            self.tile_osc.set_status("ok", "LIVE", tr(lang, "home.st_on"), sub)
            self.tile_osc.btn_action.setText(tr(lang, "home.btn_turn_off"))
        else:
            self.tile_osc.set_status("muted", tr(lang, "home.st_off"), tr(lang, "home.st_off"))
            self.tile_osc.btn_action.setText(tr(lang, "home.btn_turn_on"))

    def _on_wivrn_tile_action(self) -> None:
        wivrn_check = next((c for c in self._checks if c.check_id == "wivrn"), None)
        if wivrn_check is not None and wivrn_check.status != "ok":
            self.open_wizard_requested.emit()
        else:
            self.launch_wivrn_requested.emit()

    def _on_fix_clicked(self) -> None:
        failed_keys = {c.check_id for c in self._checks if c.status != "ok"}
        fixable = {"firewall", "rapl", "steam", "wivrn_hook"}
        if not (failed_keys & fixable):
            self.open_wizard_requested.emit()
            return
        self.btn_fix_all.setEnabled(False)
        self.btn_fix_all.setText(tr(self._lang, "home.fixing"))
        self._fix_worker = _QuickFixWorker(self._get_cfg(), failed_keys & fixable, self)
        self._fix_worker.done.connect(self._on_fix_done)
        self._fix_worker.start()

    def _on_fix_done(self, ok: bool, msg: str) -> None:
        self.btn_fix_all.setEnabled(True)
        self.btn_fix_all.setText(tr(self._lang, "home.fix_one_click"))
        self._append_log(f"QuickFix ({'OK' if ok else 'WARN'}): {msg}")
        if not ok:
            self.open_wizard_requested.emit()
        self.run_checks()

    def shutdown(self) -> None:
        for w in (self._preflight_worker, self._fix_worker):
            if w is not None and w.isRunning():
                w.wait(1000)
