"""Main application window with 3 clean beginner-friendly tabs, live RU/EN toggle, and system tray."""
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
    QDialog,
    QHBoxLayout,
    QLabel,
    QMainWindow,
    QMenu,
    QProgressBar,
    QPushButton,
    QSystemTrayIcon,
    QTabWidget,
    QVBoxLayout,
    QWidget,
)

from .. import __version__
from ..config import AppConfig, load_config, save_config, xdg_config_home
from ..i18n import detect_language, tr
from ..osc_service import BridgeSnapshot, OscBridgeEngine
from ..vr_session import (
    AudioStandbyGuard,
    VrStatus,
    gui_log_path,
    gui_pid_path,
    gui_socket_path,
    is_headset_connected,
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
)
from .setup_wizard import SetupWizard
from .tabs_home import HomeTab
from .tabs_osc import OscTelemetryTab
from .tabs_settings import SettingsTab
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
        self._audio_guard = AudioStandbyGuard()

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
                self._audio_guard.tick(st.wivrn_server_active)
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


class _HeadsetProbeThread(QThread):
    connected = Signal(bool)

    def run(self) -> None:
        try:
            self.connected.emit(is_headset_connected())
        except Exception:
            self.connected.emit(False)


class _WaitHeadsetDialog(QDialog):
    """Non-blocking popup waiting for WiVRn headset connection with a Cancel button."""

    headset_ready = Signal()

    def __init__(self, lang: str, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setModal(False)
        self.setMinimumWidth(400)
        self.setWindowTitle(tr(lang, "wait_hmd.title"))
        lay = QVBoxLayout(self)
        lay.setContentsMargins(20, 18, 20, 18)
        lay.setSpacing(12)

        lbl_title = QLabel(tr(lang, "wait_hmd.title"))
        lbl_title.setObjectName("SectionTitle")
        lbl_body = QLabel(tr(lang, "wait_hmd.body"))
        lbl_body.setObjectName("Muted")
        lbl_body.setWordWrap(True)
        bar = QProgressBar()
        bar.setRange(0, 0)
        btn_cancel = QPushButton(tr(lang, "wait_hmd.cancel"))
        btn_cancel.clicked.connect(self.reject)

        lay.addWidget(lbl_title)
        lay.addWidget(lbl_body)
        lay.addWidget(bar)
        lay.addWidget(btn_cancel)

        self._probe: _HeadsetProbeThread | None = None
        self._timer = QTimer(self)
        self._timer.setInterval(1200)
        self._timer.timeout.connect(self._tick)
        self._timer.start()
        QTimer.singleShot(150, self._tick)

    def _tick(self) -> None:
        if self._probe is not None and self._probe.isRunning():
            return
        self._probe = _HeadsetProbeThread(self)
        self._probe.connected.connect(self._on_probe)
        self._probe.start()

    def _on_probe(self, ok: bool) -> None:
        if ok:
            self._timer.stop()
            self.headset_ready.emit()
            self.accept()

    def closeEvent(self, event: QCloseEvent) -> None:  # type: ignore[override]
        self._timer.stop()
        if self._probe is not None and self._probe.isRunning():
            self._probe.wait(500)
        super().closeEvent(event)

    def reject(self) -> None:
        self._timer.stop()
        if self._probe is not None and self._probe.isRunning():
            self._probe.wait(500)
        super().reject()


class MainWindow(QMainWindow):
    """VR Deck top-level window hosting Home, Heart Rate & Chatbox, and Settings."""

    osc_snapshot_ready = Signal(object)

    def __init__(self, start_osc: bool = False) -> None:
        super().__init__()
        self.cfg: AppConfig = load_config()
        self._lang = detect_language(self.cfg.language)
        self._force_quit = False
        self._vr_status = VrStatus()
        self._osc_snap = BridgeSnapshot()
        self._engine: OscBridgeEngine | None = None
        self._wizard: SetupWizard | None = None
        self._wait_hmd_dlg: _WaitHeadsetDialog | None = None

        self.setWindowIcon(_load_app_icon())
        self.setMinimumSize(780, 560)
        self.resize(880, 640)

        root = QWidget()
        root.setObjectName("CentralRoot")
        self.setCentralWidget(root)
        main_lay = QVBoxLayout(root)
        main_lay.setContentsMargins(16, 12, 16, 12)
        main_lay.setSpacing(10)

        # --- Compact Top Bar ---
        hdr = QHBoxLayout()
        hdr.setSpacing(10)
        self.lbl_brand = QLabel(f"VR Deck {__version__}")
        self.lbl_brand.setObjectName("BrandTitle")
        hdr.addWidget(self.lbl_brand)
        hdr.addStretch(1)

        self.cmb_lang = QComboBox()
        self.cmb_lang.addItem("RU", "ru")
        self.cmb_lang.addItem("EN", "en")
        self.cmb_lang.setFixedWidth(64)
        self.cmb_lang.currentIndexChanged.connect(self._on_top_lang_changed)
        hdr.addWidget(self.cmb_lang)
        main_lay.addLayout(hdr)

        # --- 3 Clean Tabs ---
        self.tabs = QTabWidget()
        self.tab_home = HomeTab(self._get_cfg, lambda m: self._log("session", m), self)
        self.tab_osc = OscTelemetryTab(self._get_cfg, self._save_cfg, self._get_engine, lambda m: self._log("osc", m), self)
        self.tab_settings = SettingsTab(self._get_cfg, self._save_cfg, lambda m: self._log("session", m), self)

        self.tabs.addTab(self.tab_home, "")
        self.tabs.addTab(self.tab_osc, "")
        self.tabs.addTab(self.tab_settings, "")
        main_lay.addWidget(self.tabs, 1)

        # Connect signals
        self.tab_home.launch_suite_requested.connect(self._on_launch_suite)
        self.tab_home.launch_wivrn_requested.connect(self._on_launch_wivrn)
        self.tab_home.launch_vrchat_requested.connect(self._on_launch_vrchat)
        self.tab_home.toggle_wayvr_requested.connect(self._on_toggle_wayvr)
        self.tab_home.toggle_osc_requested.connect(self._on_toggle_osc)
        self.tab_home.open_hr_tab_requested.connect(lambda: self.tabs.setCurrentIndex(1))
        self.tab_home.open_wizard_requested.connect(self._open_wizard)

        self.tab_osc.config_changed.connect(self._on_osc_config_changed)
        self.tab_osc.pause_osc_for_test.connect(lambda pause: self._on_toggle_osc(not pause))
        self.tab_settings.language_changed.connect(self._set_language)
        self.tab_settings.open_wizard_requested.connect(self._open_wizard)

        # Sync top language combo
        lang_idx = self.cmb_lang.findData(self._lang)
        if lang_idx >= 0:
            self.cmb_lang.setCurrentIndex(lang_idx)

        self._setup_tray()
        self.retranslate(self._lang)
        self._restore_geometry()

        # Pollers & IPC
        self._poller = _StatusPoller(self._get_cfg, self.isVisible, self)
        self._poller.status_ready.connect(self._on_vr_status)
        self._poller.start()

        self._ipc = _IpcActivateServer(gui_socket_path(), self)
        self._ipc.show_requested.connect(self._wake_window)
        self._ipc.start()

        self._osc_timer = QTimer(self)
        self._osc_timer.setInterval(750)
        self._osc_timer.timeout.connect(self._poll_osc_snapshot)
        self._osc_timer.start()
        self.osc_snapshot_ready.connect(self._on_osc_snapshot)

        QTimer.singleShot(250, self.tab_home.run_checks)
        if start_osc or self.cfg.auto_start_osc:
            QTimer.singleShot(400, lambda: self._on_toggle_osc(True))

        if not self.cfg.onboarding_completed:
            QTimer.singleShot(350, self._open_wizard)

    def _get_cfg(self) -> AppConfig:
        return self.cfg

    def _save_cfg(self, cfg: AppConfig) -> None:
        self.cfg = cfg
        save_config(cfg)

    def _get_engine(self) -> OscBridgeEngine | None:
        return self._engine

    def _log(self, source: str, msg: str) -> None:
        ts = dt.datetime.now().strftime("%H:%M:%S")
        self.tab_settings.append_log_line(source, f"{ts} {msg}")

    def _on_top_lang_changed(self) -> None:
        lang = str(self.cmb_lang.currentData() or "ru")
        self._set_language(lang)

    def _set_language(self, lang: str) -> None:
        if lang not in ("ru", "en"):
            return
        self._lang = lang
        self.cfg.language = lang
        save_config(self.cfg)
        idx = self.cmb_lang.findData(lang)
        if idx >= 0 and self.cmb_lang.currentIndex() != idx:
            self.cmb_lang.blockSignals(True)
            self.cmb_lang.setCurrentIndex(idx)
            self.cmb_lang.blockSignals(False)
        self.retranslate(lang)

    def retranslate(self, lang: str) -> None:
        self._lang = lang
        self.setWindowTitle(tr(lang, "app.title"))
        self.tabs.setTabText(0, tr(lang, "tab.home"))
        self.tabs.setTabText(1, tr(lang, "tab.hr"))
        self.tabs.setTabText(2, tr(lang, "tab.settings"))
        self.tab_home.retranslate(lang)
        self.tab_osc.retranslate(lang)
        self.tab_settings.retranslate(lang)
        self._retranslate_tray()
        self._update_top_pills()

    def _on_vr_status(self, st: VrStatus) -> None:
        self._vr_status = st
        self.tab_home.update_status(st, self._osc_snap)
        self._update_top_pills()

    def _poll_osc_snapshot(self) -> None:
        if self._engine is None:
            self._osc_snap = BridgeSnapshot(running=False)
            self.tab_home.update_status(self._vr_status, self._osc_snap)
            self.tab_osc.update_snapshot(self._osc_snap)

    def _on_osc_snapshot(self, snap: BridgeSnapshot) -> None:
        self._osc_snap = snap
        self.tab_home.update_status(self._vr_status, snap)
        self.tab_osc.update_snapshot(snap)

    def _update_top_pills(self) -> None:
        pass

    def _on_launch_suite(self) -> None:
        cfg = self.cfg
        self._log("session", "Launching VR Suite...")
        launch_wivrn_dashboard()
        if cfg.auto_start_wayvr:
            threading.Thread(target=lambda: start_wayvr_overlay(cfg), daemon=True).start()
        if cfg.auto_start_osc:
            self._on_toggle_osc(True)
        if cfg.auto_start_slimevr and cfg.slimevr_cmd:
            launch_slimevr(cfg)
        if cfg.companion_cmd:
            launch_companion(cfg)
        if cfg.auto_launch_game:
            self._on_launch_vrchat()
        self._poller.trigger_now()

    def _on_launch_wivrn(self) -> None:
        ok, msg = launch_wivrn_dashboard()
        self._log("session", f"WiVRn: {msg}")
        self._poller.trigger_now()

    def _on_launch_vrchat(self) -> None:
        if is_headset_connected():
            ok, msg = launch_vrchat(self.cfg)
            self._log("session", f"VRChat: {msg}")
            return
        if self._wait_hmd_dlg is not None and self._wait_hmd_dlg.isVisible():
            self._wait_hmd_dlg.raise_()
            return
        self._log("session", "Waiting for headset in WiVRn before launching VRChat...")
        dlg = _WaitHeadsetDialog(self._lang, self)
        dlg.headset_ready.connect(lambda: self._log("session", f"VRChat: {launch_vrchat(self.cfg)[1]}"))
        self._wait_hmd_dlg = dlg
        dlg.show()

    def _on_toggle_wayvr(self, enable: bool) -> None:
        if enable:
            ok, msg = start_wayvr_overlay(self.cfg)
        else:
            ok, msg = stop_wayvr_overlay()
        self._log("wayvr", msg)
        self._poller.trigger_now()

    def _on_toggle_osc(self, enable: bool) -> None:
        if enable:
            if self._engine is None:
                stop_external_osc_units()
                self._engine = OscBridgeEngine(
                    self.cfg,
                    on_snapshot=self.osc_snapshot_ready.emit,
                    on_log=lambda m: self._log("osc", m),
                )
                self._engine.start()
        else:
            if self._engine is not None:
                self._engine.stop()
                self._engine = None
        self._poll_osc_snapshot()

    def _on_osc_config_changed(self) -> None:
        if self._engine is not None:
            self._engine.update_config(self.cfg)

    def _open_wizard(self) -> None:
        if self._wizard is None:
            self._wizard = SetupWizard(self._get_cfg, self._save_cfg, lambda m: self._log("session", m), self)
            self._wizard.completed.connect(self._on_wizard_completed)
        self._wizard.retranslate(self._lang)
        self._wizard.show()
        self._wizard.raise_()

    def _on_wizard_completed(self) -> None:
        self.tab_osc.load_from_config()
        self.tab_settings.load_from_config()
        self.tab_settings.refresh_detected_software()
        self.tab_home.run_checks()

    def _setup_tray(self) -> None:
        self.tray = QSystemTrayIcon(_load_app_icon(), self)
        self._tray_menu = QMenu()
        self.act_show = QAction(self)
        self.act_show.triggered.connect(self._wake_window)
        self.act_launch = QAction(self)
        self.act_launch.triggered.connect(self._on_launch_suite)
        self.act_quit = QAction(self)
        self.act_quit.triggered.connect(self.force_quit)
        self._tray_menu.addAction(self.act_show)
        self._tray_menu.addAction(self.act_launch)
        self._tray_menu.addSeparator()
        self._tray_menu.addAction(self.act_quit)
        self.tray.setContextMenu(self._tray_menu)
        self.tray.activated.connect(self._on_tray_activated)
        if QSystemTrayIcon.isSystemTrayAvailable():
            self.tray.show()

    def _retranslate_tray(self) -> None:
        self.act_show.setText(tr(self._lang, "tray.show"))
        self.act_launch.setText(tr(self._lang, "home.launch_vr"))
        self.act_quit.setText(tr(self._lang, "tray.quit"))

    def _on_tray_activated(self, reason) -> None:
        if reason in (QSystemTrayIcon.ActivationReason.Trigger, QSystemTrayIcon.ActivationReason.DoubleClick):
            self._wake_window()

    def _wake_window(self) -> None:
        self.showNormal()
        self.raise_()
        self.activateWindow()

    def _save_geometry(self) -> None:
        s = QSettings(str(xdg_config_home() / "vr-deck" / "ui.ini"), QSettings.Format.IniFormat)
        s.setValue("geometry", self.saveGeometry())

    def _restore_geometry(self) -> None:
        s = QSettings(str(xdg_config_home() / "vr-deck" / "ui.ini"), QSettings.Format.IniFormat)
        geom = s.value("geometry")
        if geom is not None:
            self.restoreGeometry(geom)

    def closeEvent(self, event: QCloseEvent) -> None:  # type: ignore[override]
        if not self._force_quit and self.cfg.minimize_to_tray and QSystemTrayIcon.isSystemTrayAvailable():
            event.ignore()
            self.hide()
            return
        self._shutdown()
        event.accept()

    def force_quit(self) -> None:
        self._force_quit = True
        self._shutdown()
        self.close()

    def _shutdown(self) -> None:
        self._save_geometry()
        self._osc_timer.stop()
        if self._engine is not None:
            self._engine.stop()
            self._engine = None
        self._poller.stop()
        self._poller.wait(1000)
        self._ipc.stop()
        self._ipc.wait(1000)
        self.tab_home.shutdown()
        self.tab_osc.shutdown()
        if self._wait_hmd_dlg is not None:
            self._wait_hmd_dlg.reject()
        if self._wizard is not None:
            self._wizard.shutdown()
        self.tray.hide()
        release_gui_instance_lock()


def run_gui(minimized: bool = False, start_osc: bool = False) -> int:
    if try_activate_existing_gui(show=not minimized):
        return 0
    app = QApplication.instance() or QApplication(sys.argv)
    apply_system_theme(app)
    app.setApplicationName("vr-deck")
    app.setApplicationVersion(__version__)

    gui_log_path().parent.mkdir(parents=True, exist_ok=True)
    gui_pid_path().write_text(str(os.getpid()), encoding="utf-8")

    win = MainWindow(start_osc=start_osc)
    if not minimized:
        win.show()
    return app.exec()
