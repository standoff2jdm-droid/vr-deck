"""Main application window and KDE system tray controller for VR Deck."""
from __future__ import annotations

import importlib.resources
import os
import sys
from pathlib import Path

from PySide6.QtCore import QTimer, Signal
from PySide6.QtGui import QAction, QCloseEvent, QIcon
from PySide6.QtWidgets import (
    QApplication,
    QHBoxLayout,
    QLabel,
    QMainWindow,
    QMenu,
    QMessageBox,
    QSystemTrayIcon,
    QTabWidget,
    QVBoxLayout,
    QWidget,
)

from .. import __version__
from ..config import AppConfig, load_config, save_config
from ..osc_service import BridgeSnapshot, OscBridgeEngine
from ..preflight import apply_rapl_permission_fix, wire_wivrn_session_hook
from ..vr_session import (
    gui_pid_path,
    launch_companion,
    launch_vrchat,
    launch_wivrn_dashboard,
    probe_vr_status,
    start_wayvr_overlay,
    stop_external_osc_units,
    stop_wayvr_overlay,
)
from .tabs_forks import ForksBuildTab
from .tabs_getting_started import GettingStartedTab
from .tabs_logs import LogsTab
from .tabs_osc import OscTelemetryTab
from .tabs_vr_session import VrSessionTab
from .theme import DARK_STYLESHEET
from .widgets import StatusPill


def _load_app_icon() -> QIcon:
    try:
        svg_path = importlib.resources.files("vr_deck").joinpath("assets/vr-deck.svg")
        if Path(str(svg_path)).is_file():
            return QIcon(str(svg_path))
    except Exception:
        pass
    return QIcon.fromTheme("applications-games")


class MainWindow(QMainWindow):
    """VR Deck top-level window hosting Getting Started, VR Launch, OSC, Forks, and Logs."""

    snapshot_signal = Signal(object)
    log_signal = Signal(str, str)

    def __init__(self, start_osc: bool = False) -> None:
        super().__init__()
        self._cfg: AppConfig = load_config()
        self._quitting = False

        self.setWindowTitle(f"VR Deck v{__version__}")
        self.setWindowIcon(_load_app_icon())
        self.resize(1040, 760)
        self.setMinimumSize(860, 620)

        self._osc = OscBridgeEngine(
            self._cfg,
            on_snapshot=lambda snap: self.snapshot_signal.emit(snap),
            on_log=lambda msg: self.log_signal.emit("OSC / BLE", msg),
        )
        self.snapshot_signal.connect(self._on_snapshot)
        self.log_signal.connect(self._append_log)

        root_widget = QWidget()
        root_widget.setObjectName("CentralRoot")
        self.setCentralWidget(root_widget)
        root_layout = QVBoxLayout(root_widget)
        root_layout.setContentsMargins(12, 10, 12, 12)
        root_layout.setSpacing(10)

        top_bar = QHBoxLayout()
        brand = QLabel("VR Deck")
        brand.setStyleSheet("font-size: 18px; font-weight: 800; color: #38bdf8;")
        sub = QLabel("WiVRn · WayVR · Mi Band 7 OSC · Logs")
        sub.setObjectName("Muted")
        top_bar.addWidget(brand)
        top_bar.addWidget(sub)
        top_bar.addStretch(1)

        self.hdr_wivrn = StatusPill("WiVRn: --", "muted")
        self.hdr_wayvr = StatusPill("WayVR: --", "muted")
        self.hdr_osc = StatusPill("OSC: OFF", "muted")
        self.hdr_hr = StatusPill("HR: --", "muted")
        for pill in (self.hdr_wivrn, self.hdr_wayvr, self.hdr_osc, self.hdr_hr):
            top_bar.addWidget(pill)
        root_layout.addLayout(top_bar)

        self.tabs = QTabWidget()
        self.tab_started = GettingStartedTab(self._get_cfg, self._save_cfg, self._handle_action)
        self.tab_session = VrSessionTab(
            self._get_cfg,
            self._save_cfg,
            self.start_vr_suite,
            self.start_or_restart_wayvr,
            self.stop_overlays_and_osc,
            self.launch_vrchat_action,
            self.open_wivrn_dashboard,
            self._wire_hook_action,
            lambda m: self._append_log("Session & Build", m),
        )
        self.tab_osc = OscTelemetryTab(
            self._get_cfg,
            self._save_cfg,
            self.toggle_osc,
            self._osc.set_ble_debug,
            lambda m: self._append_log("OSC / BLE", m),
        )
        self.tab_forks = ForksBuildTab(
            self._get_cfg,
            self._save_cfg,
            self._on_wayvr_built,
            lambda m: self._append_log("Session & Build", m),
        )
        self.tab_logs = LogsTab()

        self.tabs.addTab(self.tab_started, "Getting Started")
        self.tabs.addTab(self.tab_session, "VR & Launch")
        self.tabs.addTab(self.tab_osc, "OSC & Telemetry")
        self.tabs.addTab(self.tab_forks, "Forks & Builds")
        self.tabs.addTab(self.tab_logs, "Logs")

        if self._cfg.onboarding_completed:
            self.tabs.setCurrentWidget(self.tab_session)

        root_layout.addWidget(self.tabs, 1)

        self._setup_tray()

        self._poll_timer = QTimer(self)
        self._poll_timer.setInterval(1200)
        self._poll_timer.timeout.connect(self._tick)
        self._poll_timer.start()
        self._tick()

        if start_osc:
            self.start_osc()

    def _get_cfg(self) -> AppConfig:
        return self._cfg

    def _save_cfg(self, cfg: AppConfig) -> None:
        self._cfg = cfg
        save_config(cfg)
        self._osc.update_config(cfg)

    def _append_log(self, category: str, msg: str) -> None:
        self.tab_logs.append_entry(category, msg)

    def _on_snapshot(self, snap: BridgeSnapshot) -> None:
        self.tab_osc.update_snapshot(snap)
        self.hdr_osc.set_state("ok" if snap.running else "muted", "OSC: LIVE" if snap.running else "OSC: OFF")
        self.hdr_hr.set_state(
            "info" if snap.hr_connected and snap.bpm > 0 else "muted",
            f"HR: {snap.bpm} BPM" if snap.hr_connected and snap.bpm > 0 else "HR: --",
        )
        self.act_tray_osc.setText("Stop OSC Bridge" if snap.running else "Start OSC Bridge")

    def _tick(self) -> None:
        st = probe_vr_status(self._cfg)
        self.tab_session.update_status(st)
        self.hdr_wivrn.set_state("ok" if st.wivrn_server_active else "muted", "WiVRn: ON" if st.wivrn_server_active else "WiVRn: OFF")
        self.hdr_wayvr.set_state("ok" if st.wayvr_active else "muted", "WayVR: ON" if st.wayvr_active else "WayVR: OFF")
        self.tab_logs.poll_files()

    def _setup_tray(self) -> None:
        self.tray = QSystemTrayIcon(_load_app_icon(), self)
        menu = QMenu(self)

        act_show = QAction("Show VR Deck", self)
        act_show.triggered.connect(self._restore_from_tray)
        self.act_tray_osc = QAction("Start OSC Bridge", self)
        self.act_tray_osc.triggered.connect(self.toggle_osc)
        act_chat = QAction("Toggle Chatbox Output", self)
        act_chat.triggered.connect(self._toggle_chatbox_quick)
        act_suite = QAction("Start Full VR Suite", self)
        act_suite.triggered.connect(self.start_vr_suite)
        act_quit = QAction("Quit VR Deck", self)
        act_quit.triggered.connect(self.force_quit)

        for act in (act_show, self.act_tray_osc, act_chat, act_suite):
            menu.addAction(act)
        menu.addSeparator()
        menu.addAction(act_quit)

        self.tray.setContextMenu(menu)
        self.tray.activated.connect(self._on_tray_activated)
        self.tray.show()

    def _restore_from_tray(self) -> None:
        self.showNormal()
        self.raise_()
        self.activateWindow()

    def _on_tray_activated(self, reason: QSystemTrayIcon.ActivationReason) -> None:
        if reason in (QSystemTrayIcon.ActivationReason.Trigger, QSystemTrayIcon.ActivationReason.DoubleClick):
            if self.isVisible():
                self.hide()
            else:
                self._restore_from_tray()

    def _toggle_chatbox_quick(self) -> None:
        new_state = not self.tab_osc.chk_chatbox.isChecked()
        self.tab_osc.chk_chatbox.setChecked(new_state)
        self._append_log("OSC / BLE", f"Chatbox {'enabled' if new_state else 'paused'}")

    def toggle_osc(self) -> None:
        if self._osc.is_running:
            self._osc.stop()
        else:
            self.start_osc()

    def start_osc(self) -> None:
        stop_external_osc_units()
        self._osc.start(self._cfg)
        self._append_log("OSC / BLE", "Started in-process OSC & telemetry engine")

    def start_or_restart_wayvr(self) -> None:
        ok, msg = start_wayvr_overlay(self._cfg)
        self._append_log("Session & Build", msg)
        if not ok:
            QMessageBox.warning(self, "WayVR Launch Failed", msg)

    def stop_overlays_and_osc(self) -> None:
        _, msg = stop_wayvr_overlay()
        self._append_log("Session & Build", msg)
        stop_external_osc_units()
        if self._osc.is_running:
            self._osc.stop()

    def launch_vrchat_action(self) -> None:
        ok, msg = launch_vrchat(self._cfg)
        self._append_log("Session & Build", msg)
        if not ok:
            QMessageBox.warning(self, "VRChat Launch", msg)

    def open_wivrn_dashboard(self) -> None:
        ok, msg = launch_wivrn_dashboard()
        self._append_log("Session & Build", msg)
        if not ok:
            QMessageBox.warning(self, "WiVRn Dashboard", msg)

    def start_vr_suite(self) -> None:
        self._append_log("Session & Build", "Starting VR suite...")
        launch_wivrn_dashboard()
        if self._cfg.auto_start_wayvr:
            _, msg = start_wayvr_overlay(self._cfg)
            self._append_log("Session & Build", msg)
        if self._cfg.companion_cmd.strip():
            _, cmsg = launch_companion(self._cfg)
            self._append_log("Session & Build", cmsg)
        if self._cfg.auto_start_osc and not self._osc.is_running:
            self.start_osc()
        if self._cfg.auto_launch_game:
            _, vmsg = launch_vrchat(self._cfg)
            self._append_log("Session & Build", vmsg)

    def _wire_hook_action(self) -> None:
        ok, msg = wire_wivrn_session_hook()
        self._append_log("Session & Build", msg)
        self.tab_started.refresh_checks()
        if ok:
            QMessageBox.information(self, "WiVRn Hook Configured", msg)
        else:
            QMessageBox.warning(self, "WiVRn Hook Error", msg)

    def _handle_action(self, action_id: str) -> None:
        if action_id == "fix_rapl":
            ok, msg = apply_rapl_permission_fix()
            self._append_log("Session & Build", msg)
            self.tab_started.refresh_checks()
            if not ok:
                QMessageBox.warning(self, "RAPL Permission", msg)
        elif action_id == "wire_wivrn_hook":
            self._wire_hook_action()
        elif action_id == "build_wayvr":
            self.tabs.setCurrentWidget(self.tab_forks)
            self.tab_forks.start_build("wayvr")

    def _on_wayvr_built(self) -> None:
        self.tab_started.refresh_checks()
        st = probe_vr_status(self._cfg)
        if st.wayvr_active:
            self.start_or_restart_wayvr()

    def closeEvent(self, event: QCloseEvent) -> None:
        if not self._quitting and self._cfg.minimize_to_tray and QSystemTrayIcon.isSystemTrayAvailable():
            event.ignore()
            self.hide()
            return
        self.force_quit()
        event.accept()

    def force_quit(self) -> None:
        if self._quitting:
            return
        self._quitting = True
        self._poll_timer.stop()
        if self._osc.is_running:
            self._osc.stop()
        self.tab_logs.shutdown()
        self.tray.hide()
        QApplication.quit()


def run_gui(minimized: bool = False, start_osc: bool = False) -> int:
    """Launch the PySide6 desktop GUI."""
    pid_file = gui_pid_path()
    pid_file.write_text(str(os.getpid()), encoding="utf-8")

    app = QApplication(sys.argv)
    app.setApplicationName("VR Deck")
    app.setOrganizationName("vr-deck")
    app.setStyleSheet(DARK_STYLESHEET)
    app.setQuitOnLastWindowClosed(False)

    win = MainWindow(start_osc=start_osc)
    if minimized or load_config().start_minimized:
        win.hide()
    else:
        win.show()
    try:
        return app.exec()
    finally:
        try:
            if pid_file.is_file() and pid_file.read_text(encoding="utf-8").strip() == str(os.getpid()):
                pid_file.unlink()
        except OSError:
            pass
