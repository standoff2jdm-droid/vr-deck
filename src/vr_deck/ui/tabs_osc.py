"""OSC Telemetry, VRChat Chatbox designer, and Mi Band 7 / HR source setup tab."""
from __future__ import annotations

import asyncio
from typing import Callable

from PySide6.QtCore import QThread, Signal
from PySide6.QtWidgets import (
    QCheckBox,
    QComboBox,
    QDoubleSpinBox,
    QFormLayout,
    QGroupBox,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPlainTextEdit,
    QPushButton,
    QSpinBox,
    QVBoxLayout,
    QWidget,
)

from ..config import AppConfig, normalize_hex_key
from ..miband7_ble import scan_miband_devices
from ..osc_service import BridgeSnapshot
from .widgets import HeartRateChart, MetricCard


class _BleScanThread(QThread):
    finished_scan = Signal(list, str)

    def run(self) -> None:
        try:
            devices = asyncio.run(scan_miband_devices(timeout=6.0))
            self.finished_scan.emit(devices, "")
        except Exception as exc:
            self.finished_scan.emit([], str(exc))


class OscTelemetryTab(QWidget):
    """Live telemetry dashboard, VRChat Chatbox preview/controls, and HR source settings."""

    def __init__(
        self,
        get_config: Callable[[], AppConfig],
        on_save_config: Callable[[AppConfig], None],
        on_toggle_osc: Callable[[], None],
        on_toggle_debug: Callable[[bool], None],
        on_log: Callable[[str], None],
        parent: QWidget | None = None,
    ) -> None:
        super().__init__(parent)
        self._get_config = get_config
        self._on_save_config = on_save_config
        self._on_log = on_log
        self._scan_thread: _BleScanThread | None = None

        root = QVBoxLayout(self)
        root.setContentsMargins(14, 14, 14, 14)
        root.setSpacing(10)

        cards_row = QHBoxLayout()
        cards_row.setSpacing(10)
        self.card_hr = MetricCard("HEART RATE", "#fb7185")
        self.card_hmd = MetricCard("HEADSET", "#38bdf8")
        self.card_cpu = MetricCard("CPU", "#34d399")
        self.card_gpu = MetricCard("GPU", "#a78bfa")
        for c in (self.card_hr, self.card_hmd, self.card_cpu, self.card_gpu):
            cards_row.addWidget(c, 1)
        root.addLayout(cards_row)

        self.chart = HeartRateChart()
        root.addWidget(self.chart)

        ctrl_row = QHBoxLayout()
        ctrl_row.setSpacing(10)
        self.btn_osc_toggle = QPushButton("Start OSC Bridge")
        self.btn_osc_toggle.setObjectName("Success")
        self.btn_osc_toggle.clicked.connect(on_toggle_osc)

        cfg = self._get_config()
        self.chk_chatbox = QCheckBox("Send Chatbox")
        self.chk_chatbox.setChecked(cfg.enable_chatbox)
        self.chk_params = QCheckBox("Avatar Params")
        self.chk_params.setChecked(cfg.enable_params)
        self.chk_stats = QCheckBox("PC / HMD Stats")
        self.chk_stats.setChecked(cfg.enable_stats)
        self.chk_ble_debug = QCheckBox("Debug BLE")
        self.chk_ble_debug.toggled.connect(on_toggle_debug)

        for w in (self.chk_chatbox, self.chk_params, self.chk_stats):
            w.toggled.connect(self._apply_live_settings)

        ctrl_row.addWidget(self.btn_osc_toggle)
        ctrl_row.addWidget(self.chk_chatbox)
        ctrl_row.addWidget(self.chk_params)
        ctrl_row.addWidget(self.chk_stats)
        ctrl_row.addWidget(self.chk_ble_debug)
        ctrl_row.addStretch(1)
        root.addLayout(ctrl_row)

        mid_row = QHBoxLayout()
        mid_row.setSpacing(10)

        chat_box = QGroupBox("VRChat Chatbox Composer & Live Preview")
        chat_v = QVBoxLayout(chat_box)
        toggles = QHBoxLayout()
        self.chk_show_hr = QCheckBox("HR")
        self.chk_show_hr.setChecked(cfg.chatbox_show_hr)
        self.chk_show_hmd = QCheckBox("HMD %")
        self.chk_show_hmd.setChecked(cfg.chatbox_show_hmd)
        self.chk_show_cpu = QCheckBox("CPU")
        self.chk_show_cpu.setChecked(cfg.chatbox_show_cpu)
        self.chk_show_gpu = QCheckBox("GPU")
        self.chk_show_gpu.setChecked(cfg.chatbox_show_gpu)
        for chk in (self.chk_show_hr, self.chk_show_hmd, self.chk_show_cpu, self.chk_show_gpu):
            chk.toggled.connect(self._apply_live_settings)
            toggles.addWidget(chk)
        toggles.addStretch(1)
        chat_v.addLayout(toggles)

        self.ed_note = QLineEdit(cfg.chatbox_custom_note)
        self.ed_note.setPlaceholderText("Optional custom status top line (e.g. Chilling / Dev mode)...")
        self.ed_note.textChanged.connect(self._apply_live_settings)
        chat_v.addWidget(self.ed_note)

        self.preview_box = QPlainTextEdit()
        self.preview_box.setObjectName("PreviewBox")
        self.preview_box.setReadOnly(True)
        self.preview_box.setMaximumHeight(92)
        self.preview_len_lbl = QLabel("0 / 144 chars · 0 OSC packets")
        self.preview_len_lbl.setObjectName("Muted")
        chat_v.addWidget(self.preview_box)
        chat_v.addWidget(self.preview_len_lbl)
        mid_row.addWidget(chat_box, 1)

        src_box = QGroupBox("Heart Rate Source & OSC Target")
        s_form = QFormLayout(src_box)
        s_form.setSpacing(8)

        self.cmb_source = QComboBox()
        self.cmb_source.addItem("Mi Band 7 (Direct BLE)", "miband7")
        self.cmb_source.addItem("Pulsoid API", "pulsoid")
        self.cmb_source.addItem("Local HTTP (/hr?bpm=72)", "http")
        self.cmb_source.addItem("Simulated Sine (Test)", "fake")
        idx = self.cmb_source.findData(cfg.hr_source)
        if idx >= 0:
            self.cmb_source.setCurrentIndex(idx)

        osc_row = QHBoxLayout()
        self.ed_host = QLineEdit(cfg.vrchat_host)
        self.sp_port = QSpinBox()
        self.sp_port.setRange(1, 65535)
        self.sp_port.setValue(cfg.vrchat_port)
        self.sp_interval = QDoubleSpinBox()
        self.sp_interval.setRange(1.5, 30.0)
        self.sp_interval.setSingleStep(0.5)
        self.sp_interval.setSuffix("s")
        self.sp_interval.setValue(cfg.osc_interval_sec)
        osc_row.addWidget(self.ed_host, 2)
        osc_row.addWidget(self.sp_port, 1)
        osc_row.addWidget(self.sp_interval, 1)

        scan_row = QHBoxLayout()
        self.cmb_scan = QComboBox()
        self.cmb_scan.currentIndexChanged.connect(self._on_scan_selected)
        self.btn_scan = QPushButton("Scan BLE")
        self.btn_scan.clicked.connect(self._start_ble_scan)
        scan_row.addWidget(self.cmb_scan, 1)
        scan_row.addWidget(self.btn_scan)

        self.ed_mac = QLineEdit(cfg.miband7_mac)
        self.ed_mac.setPlaceholderText("AA:BB:CC:DD:EE:FF (optional auto-detect)")

        auth_row = QHBoxLayout()
        self.ed_auth = QLineEdit(cfg.miband7_auth_key)
        self.ed_auth.setEchoMode(QLineEdit.EchoMode.Password)
        self.ed_auth.setPlaceholderText("32-char hex Huami Auth Key")
        btn_eye = QPushButton("Show")
        btn_eye.setCheckable(True)
        btn_eye.toggled.connect(
            lambda vis: self.ed_auth.setEchoMode(
                QLineEdit.EchoMode.Normal if vis else QLineEdit.EchoMode.Password
            )
        )
        auth_row.addWidget(self.ed_auth, 1)
        auth_row.addWidget(btn_eye)

        self.ed_pulsoid = QLineEdit(cfg.pulsoid_token)
        self.ed_pulsoid.setEchoMode(QLineEdit.EchoMode.Password)
        self.ed_pulsoid.setPlaceholderText("Pulsoid Bearer token (when using Pulsoid)")

        btn_save = QPushButton("Save OSC & HR Settings")
        btn_save.setObjectName("Primary")
        btn_save.clicked.connect(self._save_all)

        s_form.addRow("Source:", self.cmb_source)
        s_form.addRow("VRChat UDP / Rate:", osc_row)
        s_form.addRow("Nearby BLE:", scan_row)
        s_form.addRow("Band MAC:", self.ed_mac)
        s_form.addRow("Auth Key:", auth_row)
        s_form.addRow("Pulsoid Token:", self.ed_pulsoid)
        s_form.addRow("", btn_save)
        mid_row.addWidget(src_box, 1)

        root.addLayout(mid_row)

    def _collect_config(self) -> AppConfig:
        cfg = self._get_config()
        cfg.hr_source = str(self.cmb_source.currentData())
        cfg.vrchat_host = self.ed_host.text().strip() or "127.0.0.1"
        cfg.vrchat_port = self.sp_port.value()
        cfg.osc_interval_sec = float(self.sp_interval.value())
        cfg.enable_chatbox = self.chk_chatbox.isChecked()
        cfg.enable_params = self.chk_params.isChecked()
        cfg.enable_stats = self.chk_stats.isChecked()
        cfg.chatbox_show_hr = self.chk_show_hr.isChecked()
        cfg.chatbox_show_hmd = self.chk_show_hmd.isChecked()
        cfg.chatbox_show_cpu = self.chk_show_cpu.isChecked()
        cfg.chatbox_show_gpu = self.chk_show_gpu.isChecked()
        cfg.chatbox_custom_note = self.ed_note.text()
        cfg.miband7_mac = self.ed_mac.text().strip().upper()
        if self.ed_auth.text().strip():
            cfg.miband7_auth_key = normalize_hex_key(self.ed_auth.text())
        else:
            cfg.miband7_auth_key = ""
        cfg.pulsoid_token = self.ed_pulsoid.text().strip()
        return cfg

    def _apply_live_settings(self) -> None:
        self._on_save_config(self._collect_config())

    def _save_all(self) -> None:
        cfg = self._collect_config()
        self._on_save_config(cfg)
        self._on_log("[osc] saved HR & OSC configuration")

    def _start_ble_scan(self) -> None:
        if self._scan_thread is not None and self._scan_thread.isRunning():
            return
        self.btn_scan.setEnabled(False)
        self.btn_scan.setText("Scanning...")
        self._on_log("[ble] scanning nearby BLE advertisers for 6s (disconnect phone BT from band)...")
        self._scan_thread = _BleScanThread(self)
        self._scan_thread.finished_scan.connect(self._on_scan_finished)
        self._scan_thread.start()

    def _on_scan_finished(self, devices: list, err: str) -> None:
        self.btn_scan.setEnabled(True)
        self.btn_scan.setText("Scan BLE")
        if err:
            self._on_log(f"[ble] scan error: {err}")
            return
        self.cmb_scan.blockSignals(True)
        self.cmb_scan.clear()
        for is_huami, rssi, addr, name, _uuids in devices:
            tag = "[Mi Band]" if is_huami else "[Other]"
            self.cmb_scan.addItem(f"{tag} {name} ({addr}) RSSI={rssi}", addr)
        self.cmb_scan.blockSignals(False)
        if devices:
            self._on_log(f"[ble] found {len(devices)} device(s); top match={devices[0][2]}")
            if devices[0][0]:
                self.ed_mac.setText(devices[0][2])
        else:
            self._on_log("[ble] no BLE advertisers found")

    def _on_scan_selected(self, idx: int) -> None:
        addr = self.cmb_scan.itemData(idx)
        if addr:
            self.ed_mac.setText(str(addr))

    def update_snapshot(self, snap: BridgeSnapshot) -> None:
        if snap.running:
            self.btn_osc_toggle.setText("Stop OSC Bridge")
            self.btn_osc_toggle.setObjectName("Danger")
        else:
            self.btn_osc_toggle.setText("Start OSC Bridge")
            self.btn_osc_toggle.setObjectName("Success")
        self.btn_osc_toggle.style().unpolish(self.btn_osc_toggle)
        self.btn_osc_toggle.style().polish(self.btn_osc_toggle)

        self.card_hr.set_metric(
            f"{snap.bpm} BPM" if snap.hr_connected and snap.bpm > 0 else "--",
            f"source: {snap.source} · {'connected' if snap.hr_connected else 'waiting'}",
        )
        if snap.running:
            self.chart.push(snap.bpm if snap.hr_connected else 0)

        st = snap.telemetry
        if st is not None:
            hmd_val = f"{st.hmd_battery_pct}%{'+' if st.hmd_charging else ''}" if st.hmd_battery_pct is not None else "--"
            self.card_hmd.set_metric(
                hmd_val,
                "charging via USB" if st.hmd_charging else ("WiVRn active" if st.hmd_battery_pct is not None else "headset offline"),
            )
            cpu_val = f"{st.cpu_pct}%" if st.cpu_pct is not None else "--"
            cpu_w = f"{int(round(st.cpu_power_w))}W" if st.cpu_power_w is not None else ("RAPL locked" if snap.rapl_denied else "--W")
            cpu_t = f"{st.cpu_temp_c}°C" if st.cpu_temp_c is not None else "--°C"
            self.card_cpu.set_metric(cpu_val, f"{cpu_w} · {cpu_t}")

            gpu_val = f"{st.gpu_pct}%" if st.gpu_pct is not None else "--"
            gpu_w = f"{int(round(st.gpu_power_w))}W" if st.gpu_power_w is not None else "--W"
            gpu_t = f"{st.gpu_temp_c}°C" if st.gpu_temp_c is not None else "--°C"
            self.card_gpu.set_metric(gpu_val, f"{gpu_w} · {gpu_t}")
        else:
            self.card_hmd.set_metric("--", "telemetry paused" if not snap.running else "stats disabled")
            self.card_cpu.set_metric("--", "--")
            self.card_gpu.set_metric("--", "--")

        self.preview_box.setPlainText(snap.chatbox_preview)
        self.preview_len_lbl.setText(f"{len(snap.chatbox_preview)} / 144 chars · {snap.packets_sent} OSC packets sent")
