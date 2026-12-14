"""OSC Telemetry dashboard, Chatbox composer, and BLE/Mi Band 7 / HR settings tab."""
from __future__ import annotations

import asyncio
from typing import Callable

from PySide6.QtCore import Qt, QThread, QTimer, Signal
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
from ..i18n import detect_language, tr
from miband7_ble_hr import scan_ble_hr_devices
from ..osc_service import BridgeSnapshot
from ..preflight import detect_gpu_vendor
from .rssi_window import RssiMonitorDialog
from .theme import theme_tokens
from .widgets import HeartRateChart, MetricCard


class _BleScanThread(QThread):
    finished_scan = Signal(list, str)

    def run(self) -> None:
        try:
            self.finished_scan.emit(asyncio.run(scan_ble_hr_devices(timeout=6.0)), "")
        except Exception as exc:
            self.finished_scan.emit([], str(exc))


class OscTelemetryTab(QWidget):
    """Live telemetry cards, VRChat Chatbox preview/controls, and HR source settings."""

    def __init__(
        self,
        get_config: Callable[[], AppConfig],
        on_save_config: Callable[[AppConfig], None],
        on_toggle_osc: Callable[[], None],
        on_toggle_debug: Callable[[bool], None],
        on_log: Callable[[str], None],
        on_test_osc: Callable[[], tuple[bool, str]],
        parent: QWidget | None = None,
    ) -> None:
        super().__init__(parent)
        self._get_config = get_config
        self._on_save_config = on_save_config
        self._on_log = on_log
        self._on_test_osc = on_test_osc
        self._scan_thread: _BleScanThread | None = None
        self._gpu_vendor = detect_gpu_vendor().upper()
        self._last_snap = BridgeSnapshot()
        self._last_toggle_state: tuple[bool, str] | None = None
        self._last_preview: str | None = None
        self._last_len_text: str | None = None
        self._last_gpu_title: str | None = None
        self._last_test_result: tuple[bool, str] | None = None
        self._save_timer = QTimer(self)
        self._save_timer.setSingleShot(True)
        self._save_timer.setInterval(250)
        self._save_timer.timeout.connect(self._flush_live_settings)

        root = QVBoxLayout(self)
        root.setContentsMargins(14, 14, 14, 14)
        root.setSpacing(10)

        cards_row = QHBoxLayout()
        cards_row.setSpacing(10)
        self.card_hr = MetricCard("HEART RATE", "#fb7185")
        self.card_hmd = MetricCard("HEADSET", "#38bdf8")
        self.card_cpu = MetricCard("CPU", "#34d399")
        self.card_gpu = MetricCard(f"GPU ({self._gpu_vendor})", "#a78bfa")
        for c in (self.card_hr, self.card_hmd, self.card_cpu, self.card_gpu):
            cards_row.addWidget(c, 1)
        root.addLayout(cards_row)

        self.chart = HeartRateChart()
        root.addWidget(self.chart)

        ctrl_row = QHBoxLayout()
        ctrl_row.setSpacing(10)
        self.btn_osc_toggle = QPushButton()
        self.btn_osc_toggle.setObjectName("Success")
        self.btn_osc_toggle.clicked.connect(on_toggle_osc)

        cfg = self._get_config()
        self.chk_chatbox = QCheckBox()
        self.chk_chatbox.setChecked(cfg.enable_chatbox)
        self.chk_params = QCheckBox()
        self.chk_params.setChecked(cfg.enable_params)
        self.chk_stats = QCheckBox()
        self.chk_stats.setChecked(cfg.enable_stats)
        self.chk_compact = QCheckBox()
        self.chk_compact.setChecked(cfg.chatbox_compact)
        self.chk_ble_debug = QCheckBox()
        self.chk_ble_debug.toggled.connect(on_toggle_debug)

        for w in (self.chk_chatbox, self.chk_params, self.chk_stats, self.chk_compact):
            w.toggled.connect(self._apply_live_settings)

        ctrl_row.addWidget(self.btn_osc_toggle)
        ctrl_row.addWidget(self.chk_chatbox)
        ctrl_row.addWidget(self.chk_params)
        ctrl_row.addWidget(self.chk_stats)
        ctrl_row.addWidget(self.chk_compact)
        ctrl_row.addWidget(self.chk_ble_debug)
        ctrl_row.addStretch(1)
        root.addLayout(ctrl_row)

        mid_row = QHBoxLayout()
        mid_row.setSpacing(12)

        self.chat_box = QGroupBox()
        chat_v = QVBoxLayout(self.chat_box)
        chat_v.setSpacing(8)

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
        self.ed_note.textChanged.connect(self._apply_live_settings)
        chat_v.addWidget(self.ed_note)

        self.preview_box = QPlainTextEdit()
        self.preview_box.setObjectName("PreviewBox")
        self.preview_box.setReadOnly(True)
        self.preview_box.setMinimumHeight(96)
        self.preview_len_lbl = QLabel()
        self.preview_len_lbl.setObjectName("Muted")
        chat_v.addWidget(self.preview_box, 1)
        chat_v.addWidget(self.preview_len_lbl)
        mid_row.addWidget(self.chat_box, 1)

        self.src_box = QGroupBox()
        s_form = QFormLayout(self.src_box)
        s_form.setFieldGrowthPolicy(QFormLayout.FieldGrowthPolicy.ExpandingFieldsGrow)
        s_form.setLabelAlignment(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
        s_form.setSpacing(8)

        self.cmb_source = QComboBox()
        self.cmb_source.addItem("Mi Band 7 (Direct BLE)", "miband7")
        self.cmb_source.addItem("Standard BLE HR (0x180D)", "ble_hr")
        self.cmb_source.addItem("Pulsoid API", "pulsoid")
        self.cmb_source.addItem("HTTP (/hr?bpm=72)", "http")
        self.cmb_source.addItem("Simulated (Test)", "fake")
        self.cmb_source.addItem("Disabled (Hardware Only)", "none")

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
        self.btn_scan = QPushButton()
        self.btn_scan.clicked.connect(self._start_ble_scan)
        self.btn_rssi = QPushButton()
        self.btn_rssi.clicked.connect(self._open_rssi_dialog)
        scan_row.addWidget(self.cmb_scan, 1)
        scan_row.addWidget(self.btn_scan)
        scan_row.addWidget(self.btn_rssi)

        self.ed_mac = QLineEdit(cfg.miband7_mac or cfg.ble_hr_mac)
        self.ed_mac.setPlaceholderText("AA:BB:CC:DD:EE:FF")

        auth_row = QHBoxLayout()
        self.ed_auth = QLineEdit(cfg.miband7_auth_key)
        self.ed_auth.setEchoMode(QLineEdit.EchoMode.Password)
        self.btn_eye = QPushButton()
        self.btn_eye.setCheckable(True)
        self.btn_eye.toggled.connect(
            lambda vis: self.ed_auth.setEchoMode(
                QLineEdit.EchoMode.Normal if vis else QLineEdit.EchoMode.Password
            )
        )
        auth_row.addWidget(self.ed_auth, 1)
        auth_row.addWidget(self.btn_eye)

        tok_row = QHBoxLayout()
        self.ed_pulsoid = QLineEdit(cfg.pulsoid_token)
        self.ed_pulsoid.setEchoMode(QLineEdit.EchoMode.Password)
        self.sp_http_port = QSpinBox()
        self.sp_http_port.setRange(1024, 65535)
        self.sp_http_port.setValue(cfg.http_port)
        tok_row.addWidget(self.ed_pulsoid, 2)
        tok_row.addWidget(self.sp_http_port, 1)

        self.btn_save = QPushButton()
        self.btn_save.setObjectName("Primary")
        self.btn_save.clicked.connect(self._save_all)

        self.btn_test_osc = QPushButton()
        self.btn_test_osc.clicked.connect(self._test_osc)
        self.lbl_test_osc = QLabel()
        self.lbl_test_osc.setObjectName("Muted")
        self.lbl_test_osc.setWordWrap(True)
        test_row = QHBoxLayout()
        test_row.addWidget(self.btn_test_osc)
        test_row.addWidget(self.lbl_test_osc, 1)

        self.lbl_src = QLabel()
        self.lbl_target = QLabel()
        self.lbl_ble = QLabel("BLE:")
        self.lbl_mac = QLabel()
        self.lbl_auth = QLabel()
        self.lbl_tok = QLabel()

        s_form.addRow(self.lbl_src, self.cmb_source)
        s_form.addRow(self.lbl_target, osc_row)
        s_form.addRow(self.lbl_ble, scan_row)
        s_form.addRow(self.lbl_mac, self.ed_mac)
        s_form.addRow(self.lbl_auth, auth_row)
        s_form.addRow(self.lbl_tok, tok_row)
        s_form.addRow("", self.btn_save)
        s_form.addRow("", test_row)
        mid_row.addWidget(self.src_box, 1)

        root.addLayout(mid_row, 1)
        self.sync_from_config()
        self.retranslate(detect_language(cfg.language))

    def sync_from_config(self) -> None:
        cfg = self._get_config()
        self.blockSignals(True)
        idx = self.cmb_source.findData(cfg.hr_source)
        if idx >= 0:
            self.cmb_source.setCurrentIndex(idx)
        self.ed_mac.setText(cfg.miband7_mac if cfg.hr_source != "ble_hr" else (cfg.ble_hr_mac or cfg.miband7_mac))
        self.ed_auth.setText(cfg.miband7_auth_key)
        self.ed_pulsoid.setText(cfg.pulsoid_token)
        self.sp_http_port.setValue(cfg.http_port)
        self.blockSignals(False)

    def retranslate(self, lang: str) -> None:
        self.card_hr.title_lbl.setText(tr(lang, "osc.card_hr"))
        self.card_hmd.title_lbl.setText(tr(lang, "osc.card_hmd"))
        self.card_cpu.title_lbl.setText(tr(lang, "osc.card_cpu"))
        self.card_gpu.title_lbl.setText(tr(lang, "osc.card_gpu", vendor=self._gpu_vendor))

        self.chk_chatbox.setText(tr(lang, "osc.send_chat"))
        self.chk_params.setText(tr(lang, "osc.send_params"))
        self.chk_stats.setText(tr(lang, "osc.stats"))
        self.chk_compact.setText(tr(lang, "osc.compact"))
        self.chk_ble_debug.setText(tr(lang, "osc.debug_ble"))

        self.chat_box.setTitle(tr(lang, "osc.composer"))
        self.ed_note.setPlaceholderText(tr(lang, "osc.note_ph"))
        self.src_box.setTitle(tr(lang, "osc.source_grp"))
        self.lbl_src.setText(tr(lang, "osc.src_lbl"))
        self.lbl_target.setText(tr(lang, "osc.target_lbl"))
        self.lbl_mac.setText(tr(lang, "osc.mac_lbl"))
        self.lbl_auth.setText(tr(lang, "osc.auth_lbl"))
        self.lbl_tok.setText(tr(lang, "osc.tok_lbl"))
        self.btn_scan.setText(tr(lang, "gs.scan_btn"))
        self.btn_rssi.setText(tr(lang, "osc.rssi_btn"))
        self.btn_eye.setText(tr(lang, "osc.show"))
        self.btn_save.setText(tr(lang, "osc.save_osc"))
        self.btn_test_osc.setText(tr(lang, "osc.test_btn"))
        self.chart.set_waiting_text(tr(lang, "osc.waiting_hr"))
        if self._last_test_result is not None:
            self._render_test_result(*self._last_test_result)
        self.update_snapshot(self._last_snap)

    def _collect_config(self) -> AppConfig:
        cfg = self._get_config()
        cfg.hr_source = str(self.cmb_source.currentData())
        cfg.vrchat_host = self.ed_host.text().strip() or "127.0.0.1"
        cfg.vrchat_port = self.sp_port.value()
        cfg.http_port = self.sp_http_port.value()
        cfg.osc_interval_sec = float(self.sp_interval.value())
        cfg.enable_chatbox = self.chk_chatbox.isChecked()
        cfg.enable_params = self.chk_params.isChecked()
        cfg.enable_stats = self.chk_stats.isChecked()
        cfg.chatbox_compact = self.chk_compact.isChecked()
        cfg.chatbox_show_hr = self.chk_show_hr.isChecked()
        cfg.chatbox_show_hmd = self.chk_show_hmd.isChecked()
        cfg.chatbox_show_cpu = self.chk_show_cpu.isChecked()
        cfg.chatbox_show_gpu = self.chk_show_gpu.isChecked()
        cfg.chatbox_custom_note = self.ed_note.text()
        mac = self.ed_mac.text().strip().upper()
        if cfg.hr_source == "ble_hr":
            cfg.ble_hr_mac = mac
        else:
            cfg.miband7_mac = mac
        cfg.miband7_auth_key = normalize_hex_key(self.ed_auth.text()) if self.ed_auth.text().strip() else ""
        cfg.pulsoid_token = self.ed_pulsoid.text().strip()
        return cfg

    def _apply_live_settings(self) -> None:
        self._save_timer.start()

    def _flush_live_settings(self) -> None:
        self._on_save_config(self._collect_config())

    def _save_all(self) -> None:
        self._on_save_config(self._collect_config())
        self._on_log("[osc] saved HR & OSC configuration")

    def _test_osc(self) -> None:
        ok, msg = self._on_test_osc()
        self._last_test_result = (ok, msg)
        self._render_test_result(ok, msg)
        self._on_log(f"[osc] {msg}")

    def _render_test_result(self, ok: bool, msg: str) -> None:
        lang = detect_language(self._get_config().language)
        prefix = tr(lang, "osc.test_ok" if ok else "osc.test_fail")
        t = theme_tokens()
        self.lbl_test_osc.setText(f"{prefix} — {msg}")
        self.lbl_test_osc.setStyleSheet(f"color: {t['ok_fg'] if ok else t['err_fg']};")

    def _open_rssi_dialog(self) -> None:
        lang = detect_language(self._get_config().language)
        mac = self.ed_mac.text().strip().upper()
        dlg = RssiMonitorDialog(initial_mac=mac, lang=lang, parent=self, auto_start=True)
        dlg.exec()
        dlg.shutdown()

    def _start_ble_scan(self) -> None:
        if self._scan_thread is not None and self._scan_thread.isRunning():
            return
        lang = detect_language(self._get_config().language)
        self.btn_scan.setEnabled(False)
        self.btn_scan.setText(tr(lang, "gs.scanning"))
        self._scan_thread = _BleScanThread(self)
        self._scan_thread.finished_scan.connect(self._on_scan_finished)
        self._scan_thread.start()

    def _on_scan_finished(self, devices: list, err: str) -> None:
        lang = detect_language(self._get_config().language)
        self.btn_scan.setEnabled(True)
        self.btn_scan.setText(tr(lang, "gs.scan_btn"))
        if err:
            self._on_log(f"[ble] scan error: {err}")
            return
        self.cmb_scan.blockSignals(True)
        self.cmb_scan.clear()
        for kind, rssi, addr, name, _uuids in devices:
            tag = "[Mi Band]" if kind == "miband7" else ("[HR 0x180D]" if kind == "ble_hr" else "[BLE]")
            self.cmb_scan.addItem(f"{tag} {name} ({addr}) {rssi}dBm", addr)
        self.cmb_scan.blockSignals(False)
        if devices:
            self.ed_mac.setText(devices[0][2])

    def _on_scan_selected(self, idx: int) -> None:
        addr = self.cmb_scan.itemData(idx)
        if addr:
            self.ed_mac.setText(str(addr))

    def shutdown(self) -> None:
        if self._scan_thread is not None and self._scan_thread.isRunning():
            self._scan_thread.wait(7000)

    def update_snapshot(self, snap: BridgeSnapshot, *, push_chart: bool = True) -> None:
        self._last_snap = snap
        lang = detect_language(self._get_config().language)
        toggle_state = (snap.running, lang)
        if toggle_state != self._last_toggle_state:
            self._last_toggle_state = toggle_state
            if snap.running:
                self.btn_osc_toggle.setText(tr(lang, "osc.stop"))
                self.btn_osc_toggle.setObjectName("Danger")
            else:
                self.btn_osc_toggle.setText(tr(lang, "osc.start"))
                self.btn_osc_toggle.setObjectName("Success")
            self.btn_osc_toggle.style().unpolish(self.btn_osc_toggle)
            self.btn_osc_toggle.style().polish(self.btn_osc_toggle)

        if snap.hr_connected and snap.bpm > 0:
            hr_sub = f"{snap.source} · {tr(lang, 'osc.st_ok')}"
        elif snap.hr_status:
            st_key = f"osc.st_{snap.hr_status}"
            st_lbl = tr(lang, st_key)
            hr_sub = f"{snap.source} · {snap.hr_status if st_lbl == st_key else st_lbl}"
        else:
            hr_sub = f"{snap.source} · --"
        self.card_hr.set_metric(
            f"{snap.bpm} BPM" if snap.hr_connected and snap.bpm > 0 else "--",
            hr_sub,
        )
        if snap.running and push_chart:
            self.chart.push(snap.bpm if snap.hr_connected else 0)

        st = snap.telemetry
        if st is not None:
            if st.gpu_vendor != "unknown":
                self._gpu_vendor = st.gpu_vendor.upper()
                gpu_title = tr(lang, "osc.card_gpu", vendor=self._gpu_vendor)
                if gpu_title != self._last_gpu_title:
                    self._last_gpu_title = gpu_title
                    self.card_gpu.title_lbl.setText(gpu_title)
            hmd_val = f"{st.hmd_battery_pct}%{'+' if st.hmd_charging else ''}" if st.hmd_battery_pct is not None else "--"
            self.card_hmd.set_metric(hmd_val, "WiVRn USB+" if st.hmd_charging else ("WiVRn" if st.hmd_battery_pct is not None else "--"))
            cpu_val = f"{st.cpu_pct}%" if st.cpu_pct is not None else "--"
            cpu_w = f"{int(round(st.cpu_power_w))}W" if st.cpu_power_w is not None else ("RAPL" if snap.rapl_denied else "--W")
            cpu_t = f"{st.cpu_temp_c}°C" if st.cpu_temp_c is not None else "--°C"
            self.card_cpu.set_metric(cpu_val, f"{cpu_w} · {cpu_t}")

            gpu_val = f"{st.gpu_pct}%" if st.gpu_pct is not None else "--"
            gpu_w = f"{int(round(st.gpu_power_w))}W" if st.gpu_power_w is not None else "--W"
            gpu_t = f"{st.gpu_temp_c}°C" if st.gpu_temp_c is not None else "--°C"
            self.card_gpu.set_metric(gpu_val, f"{gpu_w} · {gpu_t}")
        else:
            self.card_hmd.set_metric("--", "--")
            self.card_cpu.set_metric("--", "--")
            self.card_gpu.set_metric("--", "--")

        if snap.chatbox_preview != self._last_preview:
            self._last_preview = snap.chatbox_preview
            self.preview_box.setPlainText(snap.chatbox_preview)
        len_text = tr(lang, "osc.chars_pkts", n=len(snap.chatbox_preview), pkts=snap.packets_sent)
        if len_text != self._last_len_text:
            self._last_len_text = len_text
            self.preview_len_lbl.setText(len_text)
