"""Main application window with 4 clean tabs, live RU/EN toggle, and KDE system tray."""
from __future__ import annotations

import datetime as dt
import importlib.resources
import os
import socket
import sys
import threading
from pathlib import Path

from PySide6.QtCore import QSettings, QThread, QTimer, Signal
from PySide6.QtGui import QAction, QCloseEvent, QIcon
from PySide6.QtWidgets import (
    QApplication,
    QComboBox,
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
from ..config import AppConfig, load_config, save_config, xdg_config_home
from ..i18n import detect_language, tr
from ..osc_service import BridgeSnapshot, OscBridgeEngine
from ..preflight import apply_rapl_permission_fix, open_wivrn_firewall_ports
from ..vr_session import (
    VrStatus,
    gui_log_path,
    gui_pid_path,
    gui_socket_path,
    launch_companion,
    launch_slimevr,
    launch_vrchat,
    launch_wivrn_dashboard,
    probe_vr_status,
    release_gui_instance_lock,
    start_wayvr_overlay,
    stop_external_osc_units,
    stop_wayvr_overlay,
    try_activate_existing_gui,
    write_compact_wivrn_session_sh,
)
from .setup_wizard import SetupWizard
from .tabs_getting_started import GettingStartedTab
from .tabs_logs import LogsTab
from .tabs_osc import OscTelemetryTab
from .tabs_vr_session import VrSessionTab
from .theme import apply_system_theme
from .widgets import StatusPill


def _load_app_icon() -> QIcon:
    try:
        svg_path = importlib.resources.files("vr_deck").joinpath("assets/vr-deck.svg")
        if Path(str(svg_path)).is_file():
            return QIcon(str(svg_path))
    except Exception:
        pass
    return QIcon.fromTheme("applications-games")


class _StatusPoller(QThread):
    """Non-blocking background worker polling /proc and systemd units off the Qt GUI thread."""

    status_ready = Signal(object)

    def __init__(self, get_cfg, is_visible_fn, parent=None) -> None:
        super().__init__(parent)
        self._get_cfg = get_cfg
        self._is_visible = is_visible_fn
        self._wake = threading.Event()
        self._stop = False
        self._last: VrStatus | None = None

    def trigger_now(self) -> None:
        self._wake.set()

    def stop(self) -> None:
        self._stop = True
        self._wake.set()

    def run(self) -> None:
        while not self._stop:
            try:
                st = probe_vr_status(self._get_cfg())
                if st != self._last:
                    self._last = st
                    self.status_ready.emit(st)
            except Exception:
                pass
            interval = 2.5 if self._is_visible() else 6.0
            self._wake.wait(interval)
            self._wake.clear()


class _IpcActivateServer(QThread):
    """Single-instance Unix socket server waking the existing GUI window."""

    show_requested = Signal()

    def __init__(self, sock_path: Path, parent=None) -> None:
        super().__init__(parent)
        self._sock_path = sock_path
        self._stop = False
        self._srv: socket.socket | None = None

    def stop(self) -> None:
        self._stop = True
        if self._srv is not None:
            try:
                self._srv.close()
            except OSError:
                pass

    def run(self) -> None:
        try:
            if self._sock_path.exists() or self._sock_path.is_socket():
                self._sock_path.unlink()
        except OSError:
            pass
        try:
            srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            srv.bind(str(self._sock_path))
            os.chmod(self._sock_path, 0o600)
            srv.listen(4)
            srv.settimeout(0.5)
            self._srv = srv
        except OSError:
            return
        try:
            while not self._stop:
                try:
                    conn, _ = srv.accept()
                except socket.timeout:
                    continue
                except OSError:
                    break
                with conn:
                    try:
                        cmd = conn.recv(64).decode("utf-8", "ignore").strip().upper()
                        if cmd == "SHOW":
                            self.show_requested.emit()
                    except OSError:
                        pass
        finally:
            try:
                srv.close()
            except OSError:
                pass


class MainWindow(QMainWindow):
    """VR Deck top-level window hosting Setup Wizard, VR Launch, OSC/Telemetry, and Logs."""

    snapshot_signal = Signal(object)
    log_signal = Signal(str, str)

    def __init__(self, start_osc: bool = False) -> None:
        super().__init__()
        self._cfg: AppConfig = load_config()
        self._quitting = False
        self._win_visible = True
        self._last_snap = BridgeSnapshot()
        self._ipc_server: _IpcActivateServer | None = None
        self._wizard: SetupWizard | None = None
        self._gui_log_file = gui_log_path()
        try:
            if self._gui_log_file.is_file() and self._gui_log_file.stat().st_size > 524288:
                self._gui_log_file.write_text("", encoding="utf-8")
        except OSError:
            pass

        self.setWindowTitle(f"VR Deck v{__version__}")
        self.setWindowIcon(_load_app_icon())
        self.resize(1060, 790)
        self.setMinimumSize(880, 640)
        self._settings = QSettings(
            str(xdg_config_home() / "vr-deck" / "window.ini"),
            QSettings.Format.IniFormat,
        )
        geometry = self._settings.value("geometry")
        if geometry is not None:
            self.restoreGeometry(geometry)

        self._osc = OscBridgeEngine(
            self._cfg,
            on_snapshot=lambda snap: self.snapshot_signal.emit(snap),
            on_log=lambda msg: self.log_signal.emit("osc", msg),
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
        top_bar.setSpacing(8)
        self.lbl_brand = QLabel("VR Deck")
        self.lbl_brand.setObjectName("BrandTitle")
        self.lbl_sub = QLabel()
        self.lbl_sub.setObjectName("Muted")
        top_bar.addWidget(self.lbl_brand)
        top_bar.addWidget(self.lbl_sub)
        top_bar.addStretch(1)

        self.hdr_wivrn = StatusPill("--", "muted")
        self.hdr_wayvr = StatusPill("--", "muted")
        self.hdr_osc = StatusPill("--", "muted")
        self.hdr_hr = StatusPill("--", "muted")
        for pill in (self.hdr_wivrn, self.hdr_wayvr, self.hdr_osc, self.hdr_hr):
            top_bar.addWidget(pill)

        self.cmb_lang = QComboBox()
        self.cmb_lang.addItem("RU", "ru")
        self.cmb_lang.addItem("EN", "en")
        cur_lang = detect_language(self._cfg.language)
        self.cmb_lang.setCurrentIndex(0 if cur_lang == "ru" else 1)
        self.cmb_lang.currentIndexChanged.connect(self._on_language_changed)
        top_bar.addWidget(self.cmb_lang)
        root_layout.addLayout(top_bar)

        self.tabs = QTabWidget()
        self.tab_osc = OscTelemetryTab(
            self._get_cfg,
            self._save_cfg,
            self.toggle_osc,
            self._osc.set_ble_debug,
            lambda m: self._append_log("osc", m),
            self._test_osc,
        )
        self.tab_started = GettingStartedTab(
            self._get_cfg,
            self._save_cfg,
            self._handle_action,
            lambda m: self._append_log("session", m),
            self.tab_osc.sync_from_config,
            self._pause_osc_for_test,
            self.open_setup_wizard,
        )
        self.tab_session = VrSessionTab(
            self._get_cfg,
            self._save_cfg,
            self.start_vr_suite,
            self.start_or_restart_wayvr,
            self.stop_overlays_and_osc,
            self.launch_vrchat_action,
            self.launch_slimevr_action,
            self.open_wivrn_dashboard,
            self._wire_hook_action,
            lambda m: self._append_log("session", m),
        )
        self.tab_logs = LogsTab(self._get_cfg)

        self.tabs.addTab(self.tab_started, "")
        self.tabs.addTab(self.tab_session, "")
        self.tabs.addTab(self.tab_osc, "")
        self.tabs.addTab(self.tab_logs, "")

        if self._cfg.onboarding_completed:
            self.tabs.setCurrentWidget(self.tab_session)
        self.tabs.currentChanged.connect(self._on_tab_changed)

        root_layout.addWidget(self.tabs, 1)

        self._setup_tray()
        self._retranslate_all()

        self._status_poller = _StatusPoller(self._get_cfg, lambda: self._win_visible, self)
        self._status_poller.setObjectName("StatusPoller")
        self._status_poller.status_ready.connect(self._on_status_ready)
        self._status_poller.start()

        self._log_poll_timer = QTimer(self)
        self._log_poll_timer.setInterval(1500)
        self._log_poll_timer.timeout.connect(self._poll_visible_logs)
        self._log_poll_timer.start()

        if start_osc:
            self.start_osc()

    def _lang(self) -> str:
        return detect_language(self._cfg.language)

    def _on_language_changed(self) -> None:
        self._cfg.language = str(self.cmb_lang.currentData())
        save_config(self._cfg)
        self._retranslate_all()

    def _retranslate_all(self) -> None:
        lang = self._lang()
        self.lbl_sub.setText(tr(lang, "app.subtitle"))
        self.tabs.setTabText(0, tr(lang, "tab.started"))
        self.tabs.setTabText(1, tr(lang, "tab.session"))
        self.tabs.setTabText(2, tr(lang, "tab.osc"))
        self.tabs.setTabText(3, tr(lang, "tab.logs"))

        self.tab_started.retranslate(lang)
        self.tab_session.retranslate(lang)
        self.tab_osc.retranslate(lang)
        self.tab_logs.retranslate(lang)

        self.act_show.setText(tr(lang, "tray.show"))
        self.act_setup.setText(tr(lang, "tray.setup"))
        self.act_tray_osc.setText(tr(lang, "tray.stop_osc" if self._last_snap.running else "tray.start_osc"))
        self.act_chat.setText(tr(lang, "tray.toggle_chat"))
        self.act_suite.setText(tr(lang, "tray.start_suite"))
        self.act_quit.setText(tr(lang, "tray.quit"))
        self._on_snapshot(self._last_snap, push_chart=False)
        self._on_status_ready(self.tab_session._last_status)

    def _get_cfg(self) -> AppConfig:
        return self._cfg

    def _save_cfg(self, cfg: AppConfig) -> None:
        self._cfg = cfg
        save_config(cfg)
        self._osc.update_config(cfg)

    def _append_log(self, category: str, msg: str) -> None:
        self.tab_logs.append_entry(category, msg)
        if category in ("osc", "session"):
            try:
                ts = dt.datetime.now().strftime("%H:%M:%S")
                with self._gui_log_file.open("a", encoding="utf-8") as fh:
                    fh.write(f"[{ts}] [{category.upper()}] {msg}\n")
            except OSError:
                pass

    def _on_snapshot(self, snap: BridgeSnapshot, *, push_chart: bool = True) -> None:
        self._last_snap = snap
        lang = self._lang()
        self.tab_osc.update_snapshot(snap, push_chart=push_chart)
        self.hdr_osc.set_state("ok" if snap.running else "muted", tr(lang, "pill.osc_live" if snap.running else "pill.osc_off"))
        self.hdr_hr.set_state(
            "info" if snap.hr_connected and snap.bpm > 0 else "muted",
            tr(lang, "pill.hr_fmt", bpm=snap.bpm) if snap.hr_connected and snap.bpm > 0 else tr(lang, "pill.hr_none"),
        )
        self.act_tray_osc.setText(tr(lang, "tray.stop_osc" if snap.running else "tray.start_osc"))

    def _on_status_ready(self, st: VrStatus) -> None:
        lang = self._lang()
        self.tab_session.update_status(st)
        self.hdr_wivrn.set_state("ok" if st.wivrn_server_active else "muted", tr(lang, "pill.wivrn_on" if st.wivrn_server_active else "pill.wivrn_off"))
        self.hdr_wayvr.set_state("ok" if st.wayvr_active else "muted", tr(lang, "pill.wayvr_on" if st.wayvr_active else "pill.wayvr_off"))

    def _poll_visible_logs(self) -> None:
        if self.isVisible() and self.tabs.currentWidget() is self.tab_logs:
            self.tab_logs.poll_files()

    def _on_tab_changed(self, _idx: int) -> None:
        if self.tabs.currentWidget() is self.tab_logs:
            self.tab_logs.poll_files()
        elif self.tabs.currentWidget() is self.tab_session:
            self._status_poller.trigger_now()

    def start_ipc_server(self) -> None:
        if self._ipc_server is None:
            self._ipc_server = _IpcActivateServer(gui_socket_path(), self)
            self._ipc_server.show_requested.connect(self._restore_from_tray)
            self._ipc_server.start()

    def showEvent(self, event) -> None:  # type: ignore[override]
        self._win_visible = True
        super().showEvent(event)
        self._status_poller.trigger_now()

    def hideEvent(self, event) -> None:  # type: ignore[override]
        self._win_visible = False
        super().hideEvent(event)

    def _setup_tray(self) -> None:
        self.tray = QSystemTrayIcon(_load_app_icon(), self)
        menu = QMenu(self)

        self.act_show = QAction(self)
        self.act_show.triggered.connect(self._restore_from_tray)
        self.act_setup = QAction(self)
        self.act_setup.triggered.connect(self.open_setup_wizard)
        self.act_tray_osc = QAction(self)
        self.act_tray_osc.triggered.connect(self.toggle_osc)
        self.act_chat = QAction(self)
        self.act_chat.triggered.connect(self._toggle_chatbox_quick)
        self.act_suite = QAction(self)
        self.act_suite.triggered.connect(self.start_vr_suite)
        self.act_quit = QAction(self)
        self.act_quit.triggered.connect(self.force_quit)

        for act in (self.act_show, self.act_setup, self.act_tray_osc, self.act_chat, self.act_suite):
            menu.addAction(act)
        menu.addSeparator()
        menu.addAction(self.act_quit)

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
        self._append_log("osc", f"Chatbox {'enabled' if new_state else 'paused'}")

    def toggle_osc(self) -> None:
        if self._osc.is_running:
            self._osc.stop()
        else:
            self.start_osc()

    def start_osc(self) -> None:
        stop_external_osc_units()
        self._osc.start(self._cfg)
        self._append_log("osc", "Started OSC & telemetry engine")

    def _test_osc(self) -> tuple[bool, str]:
        return self._osc.send_test_message()

    def open_setup_wizard(self) -> None:
        """Open the guided first-run wizard (also reachable from the tray)."""
        if self._wizard is not None:
            self._wizard.raise_()
            self._wizard.activateWindow()
            return
        dialog = SetupWizard(
            self._get_cfg,
            self._save_cfg,
            lambda msg: self._append_log("session", msg),
            self,
            on_pause_osc=self._pause_osc_for_test,
        )
        self._wizard = dialog
        try:
            dialog.exec()
        finally:
            dialog.shutdown()
            self._wizard = None
            cur_lang = detect_language(self._cfg.language)
            self.cmb_lang.blockSignals(True)
            self.cmb_lang.setCurrentIndex(0 if cur_lang == "ru" else 1)
            self.cmb_lang.blockSignals(False)
            self.tab_started.sync_from_config()
            self.tab_started.refresh_checks()
            self.tab_osc.sync_from_config()
            self._retranslate_all()
            self._status_poller.trigger_now()

    def start_or_restart_wayvr(self) -> None:
        ok, msg = start_wayvr_overlay(self._cfg)
        self._append_log("session", msg)
        self._status_poller.trigger_now()
        if not ok:
            QMessageBox.warning(self, "WayVR", msg)

    def stop_overlays_and_osc(self) -> None:
        _, msg = stop_wayvr_overlay()
        self._append_log("session", msg)
        stop_external_osc_units()
        if self._osc.is_running:
            self._osc.stop()
        self._status_poller.trigger_now()

    def _pause_osc_for_test(self) -> None:
        stop_external_osc_units()
        if self._osc.is_running:
            self._osc.stop()
        self._status_poller.trigger_now()

    def launch_vrchat_action(self) -> None:
        ok, msg = launch_vrchat(self._cfg)
        self._append_log("session", msg)
        self._status_poller.trigger_now()
        if not ok:
            QMessageBox.warning(self, "VRChat", msg)

    def launch_slimevr_action(self) -> None:
        ok, msg = launch_slimevr(self._cfg)
        self._append_log("session", msg)
        self._status_poller.trigger_now()
        if not ok:
            QMessageBox.warning(self, "SlimeVR", msg)

    def open_wivrn_dashboard(self) -> None:
        ok, msg = launch_wivrn_dashboard()
        self._append_log("session", msg)
        self._status_poller.trigger_now()
        if not ok:
            QMessageBox.warning(self, "WiVRn", msg)

    def start_vr_suite(self) -> None:
        self._append_log("session", "Starting VR suite...")
        launch_wivrn_dashboard()
        if self._cfg.auto_start_wayvr:
            _, msg = start_wayvr_overlay(self._cfg)
            self._append_log("session", msg)
        if self._cfg.companion_cmd.strip():
            _, cmsg = launch_companion(self._cfg)
            self._append_log("session", cmsg)
        if self._cfg.auto_start_slimevr:
            _, smsg = launch_slimevr(self._cfg)
            self._append_log("session", smsg)
        if self._cfg.auto_start_osc and not self._osc.is_running:
            self.start_osc()
        if self._cfg.auto_launch_game:
            _, vmsg = launch_vrchat(self._cfg)
            self._append_log("session", vmsg)
        self._status_poller.trigger_now()

    def _wire_hook_action(self) -> None:
        ok, msg = write_compact_wivrn_session_sh(self._cfg)
        self._append_log("session", msg)
        self.tab_started.refresh_checks()
        if ok:
            QMessageBox.information(self, "WiVRn", msg)
        else:
            QMessageBox.warning(self, "WiVRn", msg)

    def _handle_action(self, action_id: str) -> None:
        if action_id == "fix_rapl":
            ok, msg = apply_rapl_permission_fix()
            self._append_log("session", msg)
            self.tab_started.refresh_checks()
            if not ok:
                QMessageBox.warning(self, "RAPL", msg)
        elif action_id == "wire_wivrn_hook":
            self._wire_hook_action()
        elif action_id == "open_wivrn_ports":
            ok, msg = open_wivrn_firewall_ports()
            self._append_log("session", msg)
            self.tab_started.refresh_checks()
            if ok:
                QMessageBox.information(self, "Firewall", msg)
            else:
                QMessageBox.warning(self, "Firewall", msg)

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
        self._log_poll_timer.stop()
        self._status_poller.stop()
        self._status_poller.wait(3000)
        if self._ipc_server is not None:
            self._ipc_server.stop()
            self._ipc_server.wait(1500)
        if self._wizard is not None:
            self._wizard.shutdown()
            self._wizard.close()
            self._wizard = None
        self.tab_started.shutdown()
        self.tab_osc.shutdown()
        if self._osc.is_running:
            self._osc.stop()
        self.tab_logs.shutdown()
        try:
            self._settings.setValue("geometry", self.saveGeometry())
            self._settings.sync()
        except Exception:
            pass
        self.tray.hide()
        QApplication.quit()


def run_gui(minimized: bool = False, start_osc: bool = False) -> int:
    """Launch the PySide6 desktop GUI (single instance; wakes existing tray window)."""
    if try_activate_existing_gui(show=not minimized):
        return 0

    pid_file = gui_pid_path()
    pid_file.write_text(str(os.getpid()), encoding="utf-8")

    app = QApplication(sys.argv)
    app.setApplicationName("VR Deck")
    app.setOrganizationName("vr-deck")
    apply_system_theme(app)
    app.setQuitOnLastWindowClosed(False)

    cfg = load_config()
    auto_osc = start_osc or (
        cfg.onboarding_completed
        and cfg.auto_start_osc
        and cfg.hr_source != "none"
        and not probe_vr_status(cfg).external_osc_active
    )
    win = MainWindow(start_osc=auto_osc)
    win.start_ipc_server()
    if minimized or cfg.start_minimized:
        win.hide()
    else:
        win.show()
        if not cfg.onboarding_completed:
            QTimer.singleShot(350, win.open_setup_wizard)
    try:
        return app.exec()
    finally:
        release_gui_instance_lock()
