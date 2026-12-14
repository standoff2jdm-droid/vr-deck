"""Clean, beginner-friendly Heart Rate & VRChat Chatbox tab."""
from __future__ import annotations

from typing import Callable

from PySide6.QtCore import Qt, Signal
from PySide6.QtWidgets import (
    QCheckBox,
    QComboBox,
    QDoubleSpinBox,
    QFormLayout,
    QFrame,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPushButton,
    QScrollArea,
    QVBoxLayout,
    QWidget,
)

from ..cli import parse_host_port
from ..config import AppConfig, normalize_hex_key, normalize_mac
from ..i18n import tr
from ..osc_service import BridgeSnapshot, OscBridgeEngine
from .rssi_window import RssiMonitorDialog
from .widgets import CollapsibleSection, HeartRateChart, StatusPill
from .workers import BleScanThread, HrTestThread


class OscTelemetryTab(QWidget):
    """Visual Heart Rate & VRChat Chatbox configuration without raw networking clutter."""

    config_changed = Signal()

    pause_osc_for_test = Signal(bool)

    def __init__(
        self,
        get_cfg: Callable[[], AppConfig],
        save_cfg: Callable[[AppConfig], None],
        get_engine: Callable[[], OscBridgeEngine | None],
        append_log: Callable[[str], None],
        parent: QWidget | None = None,
    ) -> None:
        super().__init__(parent)
        self._get_cfg = get_cfg
        self._save_cfg = save_cfg
        self._get_engine = get_engine
        self._append_log = append_log
        self._lang = "ru"
        self._syncing = False
        self._scan_thread: BleScanThread | None = None
        self._test_thread: HrTestThread | None = None
        self._rssi_dlg: RssiMonitorDialog | None = None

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

        # --- Top Live Preview Card ---
        live_card = QFrame()
        live_card.setObjectName("Card")
        live_lay = QVBoxLayout(live_card)
        live_lay.setContentsMargins(16, 14, 16, 14)
        live_lay.setSpacing(12)

        self.lbl_live_title = QLabel()
        self.lbl_live_title.setObjectName("SectionTitle")
        live_lay.addWidget(self.lbl_live_title)

        split = QHBoxLayout()
        split.setSpacing(16)

        # Left: BPM + Chart + mini telemetry pills
        left = QVBoxLayout()
        left.setSpacing(8)
        bpm_row = QHBoxLayout()
        self.lbl_bpm_big = QLabel("♥ -- BPM")
        self.lbl_bpm_big.setObjectName("CardValue")
        self.pill_hr_state = StatusPill("--", "muted")
        bpm_row.addWidget(self.lbl_bpm_big)
        bpm_row.addStretch(1)
        bpm_row.addWidget(self.pill_hr_state)
        left.addLayout(bpm_row)

        self.hr_chart = HeartRateChart()
        self.hr_chart.setMinimumHeight(90)
        left.addWidget(self.hr_chart)

        mini_row = QHBoxLayout()
        mini_row.setSpacing(6)
        self.pill_hmd = StatusPill("HMD: --", "muted")
        self.pill_cpu = StatusPill("CPU: --", "muted")
        self.pill_gpu = StatusPill("GPU: --", "muted")
        mini_row.addWidget(self.pill_hmd)
        mini_row.addWidget(self.pill_cpu)
        mini_row.addWidget(self.pill_gpu)
        mini_row.addStretch(1)
        left.addLayout(mini_row)
        split.addLayout(left, 3)

        # Right: VRChat Chatbox Live Preview
        right = QVBoxLayout()
        right.setSpacing(8)
        self.lbl_preview_title = QLabel()
        self.lbl_preview_title.setObjectName("CardTitle")
        right.addWidget(self.lbl_preview_title)

        bubble = QFrame()
        bubble.setObjectName("ChatPreview")
        b_lay = QVBoxLayout(bubble)
        b_lay.setContentsMargins(14, 12, 14, 12)
        self.lbl_chat_bubble = QLabel("♥ 74 BPM | 🥽 85% | 💻 24% | 🎮 41%")
        self.lbl_chat_bubble.setWordWrap(True)
        self.lbl_chat_bubble.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.lbl_chat_bubble.setStyleSheet("font-size: 13px; font-weight: 600;")
        b_lay.addWidget(self.lbl_chat_bubble)
        right.addWidget(bubble, 1)

        self.btn_send_test = QPushButton()
        self.btn_send_test.clicked.connect(self._on_send_test)
        right.addWidget(self.btn_send_test)

        self.lbl_osc_hint = QLabel()
        self.lbl_osc_hint.setObjectName("Muted")
        self.lbl_osc_hint.setWordWrap(True)
        right.addWidget(self.lbl_osc_hint)
        split.addLayout(right, 2)

        live_lay.addLayout(split)
        layout.addWidget(live_card)

        # --- 1. Heart Rate Sensor Card ---
        src_card = QFrame()
        src_card.setObjectName("Card")
        src_lay = QVBoxLayout(src_card)
        src_lay.setContentsMargins(16, 14, 16, 14)
        src_lay.setSpacing(10)

        self.lbl_src_title = QLabel()
        self.lbl_src_title.setObjectName("SectionTitle")
        src_lay.addWidget(self.lbl_src_title)

        src_row = QHBoxLayout()
        self.lbl_src_kind = QLabel()
        self.cmb_source = QComboBox()
        self.cmb_source.addItem("Xiaomi Mi Band 7", "miband7")
        self.cmb_source.addItem("Bluetooth HR Strap", "ble_hr")
        self.cmb_source.addItem("Pulsoid / HTTP", "pulsoid")
        self.cmb_source.addItem("None", "none")
        self.cmb_source.currentIndexChanged.connect(self._on_source_changed)
        src_row.addWidget(self.lbl_src_kind)
        src_row.addWidget(self.cmb_source, 1)
        src_lay.addLayout(src_row)

        self.lbl_src_hint = QLabel()
        self.lbl_src_hint.setObjectName("Muted")
        self.lbl_src_hint.setWordWrap(True)
        src_lay.addWidget(self.lbl_src_hint)

        # BLE / Mi Band 7 panel
        self.ble_panel = QWidget()
        ble_lay = QVBoxLayout(self.ble_panel)
        ble_lay.setContentsMargins(0, 4, 0, 0)
        ble_lay.setSpacing(8)

        creds_row = QHBoxLayout()
        creds_row.setSpacing(8)
        self.ed_mac = QLineEdit()
        self.ed_mac.editingFinished.connect(self._save_fields)
        self.ed_auth = QLineEdit()
        self.ed_auth.setEchoMode(QLineEdit.EchoMode.PasswordEchoOnEdit)
        self.ed_auth.editingFinished.connect(self._save_fields)
        creds_row.addWidget(self.ed_mac, 1)
        creds_row.addWidget(self.ed_auth, 2)
        ble_lay.addLayout(creds_row)

        self.cmb_found_ble = QComboBox()
        self.cmb_found_ble.hide()
        self.cmb_found_ble.currentIndexChanged.connect(self._on_ble_picked)
        ble_lay.addWidget(self.cmb_found_ble)

        ble_btns = QHBoxLayout()
        ble_btns.setSpacing(8)
        self.btn_scan = QPushButton()
        self.btn_scan.setObjectName("Primary")
        self.btn_scan.clicked.connect(self._on_scan)
        self.btn_test_hr = QPushButton()
        self.btn_test_hr.clicked.connect(self._on_test_hr)
        self.btn_rssi = QPushButton()
        self.btn_rssi.clicked.connect(self._on_open_rssi)
        ble_btns.addWidget(self.btn_scan)
        ble_btns.addWidget(self.btn_test_hr)
        ble_btns.addWidget(self.btn_rssi)
        ble_btns.addStretch(1)
        ble_lay.addLayout(ble_btns)

        self.lbl_hr_feedback = QLabel("")
        self.lbl_hr_feedback.setObjectName("HintText")
        self.lbl_hr_feedback.setWordWrap(True)
        self.lbl_hr_feedback.hide()
        ble_lay.addWidget(self.lbl_hr_feedback)
        src_lay.addWidget(self.ble_panel)

        # Pulsoid panel
        self.pulsoid_panel = QWidget()
        pul_lay = QHBoxLayout(self.pulsoid_panel)
        pul_lay.setContentsMargins(0, 4, 0, 0)
        self.ed_pulsoid = QLineEdit()
        self.ed_pulsoid.setEchoMode(QLineEdit.EchoMode.PasswordEchoOnEdit)
        self.ed_pulsoid.editingFinished.connect(self._save_fields)
        pul_lay.addWidget(self.ed_pulsoid)
        src_lay.addWidget(self.pulsoid_panel)

        layout.addWidget(src_card)

        # --- 2. Chatbox Content Card ---
        cb_card = QFrame()
        cb_card.setObjectName("Card")
        cb_lay = QVBoxLayout(cb_card)
        cb_lay.setContentsMargins(16, 14, 16, 14)
        cb_lay.setSpacing(8)

        self.lbl_cb_title = QLabel()
        self.lbl_cb_title.setObjectName("SectionTitle")
        cb_lay.addWidget(self.lbl_cb_title)

        checks_row = QHBoxLayout()
        checks_row.setSpacing(14)
        self.chk_hr = QCheckBox()
        self.chk_hmd = QCheckBox()
        self.chk_cpu = QCheckBox()
        self.chk_gpu = QCheckBox()
        for w in (self.chk_hr, self.chk_hmd, self.chk_cpu, self.chk_gpu):
            w.stateChanged.connect(self._save_fields)
            checks_row.addWidget(w)
        checks_row.addStretch(1)
        cb_lay.addLayout(checks_row)

        self.chk_compact = QCheckBox()
        self.chk_compact.stateChanged.connect(self._save_fields)
        cb_lay.addWidget(self.chk_compact)

        self.ed_note = QLineEdit()
        self.ed_note.setMaxLength(64)
        self.ed_note.editingFinished.connect(self._save_fields)
        cb_lay.addWidget(self.ed_note)
        layout.addWidget(cb_card)

        # --- Collapsed Advanced Section ---
        self.adv_section = CollapsibleSection("", expanded=False)
        adv_card = QFrame()
        adv_card.setObjectName("Card")
        adv_form = QFormLayout(adv_card)
        adv_form.setContentsMargins(16, 12, 16, 12)
        adv_form.setSpacing(8)

        self.lbl_adv_host = QLabel()
        self.ed_vrc_addr = QLineEdit()
        self.ed_vrc_addr.editingFinished.connect(self._save_fields)
        adv_form.addRow(self.lbl_adv_host, self.ed_vrc_addr)

        self.lbl_adv_interval = QLabel()
        self.spn_interval = QDoubleSpinBox()
        self.spn_interval.setRange(1.5, 30.0)
        self.spn_interval.setSingleStep(0.5)
        self.spn_interval.valueChanged.connect(self._save_fields)
        adv_form.addRow(self.lbl_adv_interval, self.spn_interval)

        self.chk_params = QCheckBox()
        self.chk_params.stateChanged.connect(self._save_fields)
        adv_form.addRow("", self.chk_params)

        self.adv_section.body_layout.addWidget(adv_card)
        layout.addWidget(self.adv_section)
        layout.addStretch(1)

        self.load_from_config()

    def load_from_config(self) -> None:
        self._syncing = True
        try:
            cfg = self._get_cfg()
            idx = self.cmb_source.findData(cfg.hr_source)
            self.cmb_source.setCurrentIndex(idx if idx >= 0 else 0)
            mac = cfg.miband7_mac if cfg.hr_source == "miband7" else (cfg.ble_hr_mac or cfg.miband7_mac)
            self.ed_mac.setText(mac)
            self.ed_auth.setText(cfg.miband7_auth_key)
            self.ed_pulsoid.setText(cfg.pulsoid_token)
            self.chk_hr.setChecked(cfg.chatbox_show_hr)
            self.chk_hmd.setChecked(cfg.chatbox_show_hmd)
            self.chk_cpu.setChecked(cfg.chatbox_show_cpu)
            self.chk_gpu.setChecked(cfg.chatbox_show_gpu)
            self.chk_compact.setChecked(cfg.chatbox_compact)
            self.ed_note.setText(cfg.chatbox_custom_note)
            self.ed_vrc_addr.setText(f"{cfg.vrchat_host}:{cfg.vrchat_port}")
            self.spn_interval.setValue(float(cfg.osc_interval_sec))
            self.chk_params.setChecked(cfg.enable_params)
            self._update_source_visibility()
        finally:
            self._syncing = False

    def retranslate(self, lang: str) -> None:
        self._lang = lang
        self.lbl_live_title.setText(tr(lang, "hr.live_title"))
        self.lbl_preview_title.setText(tr(lang, "hr.chatbox_preview"))
        self.btn_send_test.setText(tr(lang, "hr.send_test"))
        self.lbl_osc_hint.setText(tr(lang, "hr.osc_hint"))
        self.lbl_src_title.setText(tr(lang, "hr.source_title"))
        self.lbl_src_kind.setText(tr(lang, "hr.source_lbl"))

        self._syncing = True
        try:
            cur = self.cmb_source.currentData()
            self.cmb_source.clear()
            self.cmb_source.addItem(tr(lang, "hr.src_miband7"), "miband7")
            self.cmb_source.addItem(tr(lang, "hr.src_ble"), "ble_hr")
            self.cmb_source.addItem(tr(lang, "hr.src_pulsoid"), "pulsoid")
            self.cmb_source.addItem(tr(lang, "hr.src_none"), "none")
            idx = self.cmb_source.findData(cur)
            if idx >= 0:
                self.cmb_source.setCurrentIndex(idx)
        finally:
            self._syncing = False

        self.ed_mac.setPlaceholderText(tr(lang, "gs.mac_ph"))
        self.ed_auth.setPlaceholderText(tr(lang, "gs.auth_ph"))
        self.ed_pulsoid.setPlaceholderText(tr(lang, "gs.pulsoid_ph"))
        self.btn_scan.setText(tr(lang, "hr.find_btn"))
        self.btn_test_hr.setText(tr(lang, "hr.test_btn"))
        self.btn_rssi.setText(tr(lang, "hr.rssi_btn"))

        self.lbl_cb_title.setText(tr(lang, "hr.chatbox_title"))
        self.chk_hr.setText(tr(lang, "hr.show_hr"))
        self.chk_hmd.setText(tr(lang, "hr.show_hmd"))
        self.chk_cpu.setText(tr(lang, "hr.show_cpu"))
        self.chk_gpu.setText(tr(lang, "hr.show_gpu"))
        self.chk_compact.setText(tr(lang, "hr.compact"))
        self.ed_note.setPlaceholderText(tr(lang, "hr.note_ph"))

        self.adv_section.set_title(tr(lang, "hr.adv_toggle"))
        self.lbl_adv_host.setText(tr(lang, "hr.adv_host"))
        self.lbl_adv_interval.setText(tr(lang, "hr.adv_interval"))
        self.chk_params.setText(tr(lang, "hr.adv_params"))
        self.hr_chart.set_waiting_text(tr(lang, "osc.waiting_hr"))
        self._update_source_visibility()

    def _update_source_visibility(self) -> None:
        src = str(self.cmb_source.currentData() or "none")
        self.ble_panel.setVisible(src in ("miband7", "ble_hr"))
        self.ed_auth.setVisible(src == "miband7")
        self.pulsoid_panel.setVisible(src == "pulsoid")
        hints = {
            "miband7": tr(self._lang, "hr.miband_hint"),
            "ble_hr": tr(self._lang, "hr.ble_hint"),
            "pulsoid": tr(self._lang, "hr.pulsoid_hint"),
            "none": "",
        }
        hint = hints.get(src, "")
        self.lbl_src_hint.setText(hint)
        self.lbl_src_hint.setVisible(bool(hint))

    def _on_source_changed(self) -> None:
        self._update_source_visibility()
        self._save_fields()

    def _save_fields(self) -> None:
        if self._syncing:
            return
        cfg = self._get_cfg()
        src = str(self.cmb_source.currentData() or "none")
        cfg.hr_source = src
        mac = normalize_mac(self.ed_mac.text())
        if src == "miband7":
            cfg.miband7_mac = mac
        elif src == "ble_hr":
            cfg.ble_hr_mac = mac
        cfg.miband7_auth_key = normalize_hex_key(self.ed_auth.text())
        cfg.pulsoid_token = self.ed_pulsoid.text().strip()

        cfg.chatbox_show_hr = self.chk_hr.isChecked()
        cfg.chatbox_show_hmd = self.chk_hmd.isChecked()
        cfg.chatbox_show_cpu = self.chk_cpu.isChecked()
        cfg.chatbox_show_gpu = self.chk_gpu.isChecked()
        cfg.chatbox_compact = self.chk_compact.isChecked()
        cfg.chatbox_custom_note = self.ed_note.text().strip()

        host, port = parse_host_port(self.ed_vrc_addr.text())
        cfg.vrchat_host = host
        cfg.vrchat_port = port
        cfg.osc_interval_sec = float(self.spn_interval.value())
        cfg.enable_params = self.chk_params.isChecked()

        self._save_cfg(cfg)
        self.config_changed.emit()

    def update_snapshot(self, snap: BridgeSnapshot) -> None:
        if snap.bpm > 0:
            self.lbl_bpm_big.setText(f"♥ {snap.bpm} BPM")
            self.pill_hr_state.set_state("ok", "LIVE")
            self.hr_chart.push(snap.bpm)
        else:
            self.lbl_bpm_big.setText("♥ -- BPM")
            self.pill_hr_state.set_state("muted" if not snap.running else "warn", snap.hr_status or "--")

        tel = snap.telemetry
        hmd = tel.hmd_battery_pct if tel and tel.hmd_battery_pct is not None else -1
        cpu = tel.cpu_pct if tel and tel.cpu_pct is not None else 0
        gpu = tel.gpu_pct if tel and tel.gpu_pct is not None else 0

        if hmd >= 0:
            self.pill_hmd.set_state("ok" if hmd > 20 else "warn", f"HMD {hmd}%")
        else:
            self.pill_hmd.set_state("muted", "HMD --")
        self.pill_cpu.set_state("info" if snap.running else "muted", f"CPU {cpu}%")
        self.pill_gpu.set_state("info" if snap.running else "muted", f"GPU {gpu}%")

        if snap.chatbox_preview:
            self.lbl_chat_bubble.setText(snap.chatbox_preview)

    def _on_send_test(self) -> None:
        self._save_fields()
        eng = self._get_engine()
        if eng is not None:
            ok, msg = eng.send_test_message()
            self._append_log(f"OSC test: {msg}")
            if ok:
                self.lbl_chat_bubble.setText(msg)

    def _on_scan(self) -> None:
        if self._scan_thread is not None and self._scan_thread.isRunning():
            return
        self.btn_scan.setEnabled(False)
        self.btn_scan.setText(tr(self._lang, "gs.scanning"))
        self.lbl_hr_feedback.hide()
        self._scan_thread = BleScanThread(self)
        self._scan_thread.finished_scan.connect(self._on_scan_done)
        self._scan_thread.start()

    def _on_scan_done(self, devices: list, err: str) -> None:
        self.btn_scan.setEnabled(True)
        self.btn_scan.setText(tr(self._lang, "hr.find_btn"))
        if err:
            self.lbl_hr_feedback.setText(err)
            self.lbl_hr_feedback.show()
            return
        self.cmb_found_ble.clear()
        for dev in devices:
            kind, rssi, addr, name = dev[0], dev[1], dev[2], dev[3]
            tag = "★ " if kind in ("miband7", "ble_hr") else ""
            self.cmb_found_ble.addItem(f"{tag}{name} ({addr}, {rssi} dBm)", addr)
        if devices:
            self.cmb_found_ble.show()
            self.ed_mac.setText(str(devices[0][2]))
            self._save_fields()
        else:
            self.lbl_hr_feedback.setText("No Bluetooth devices found nearby.")
            self.lbl_hr_feedback.show()

    def _on_ble_picked(self) -> None:
        addr = self.cmb_found_ble.currentData()
        if addr:
            self.ed_mac.setText(str(addr))
            self._save_fields()

    def _on_test_hr(self) -> None:
        if self._test_thread is not None and self._test_thread.isRunning():
            return
        self._save_fields()
        src = str(self.cmb_source.currentData() or "none")
        if src == "miband7" and len(normalize_hex_key(self.ed_auth.text())) != 32:
            self.lbl_hr_feedback.setText(tr(self._lang, "gs.hr_test_need_key"))
            self.lbl_hr_feedback.show()
            return
        self.btn_test_hr.setEnabled(False)
        self.btn_test_hr.setText(tr(self._lang, "gs.testing"))
        self.lbl_hr_feedback.setText(tr(self._lang, "gs.hr_test_wait"))
        self.lbl_hr_feedback.show()
        self._test_thread = HrTestThread(src, self.ed_mac.text().strip(), self.ed_auth.text().strip(), self)
        self._was_osc_running = bool(self._get_engine() is not None and self._get_engine().is_running())
        if self._was_osc_running:
            self.pause_osc_for_test.emit(True)
        self._test_thread.progress.connect(self.lbl_hr_feedback.setText)
        self._test_thread.finished_test.connect(self._on_test_done)
        self._test_thread.start()

    def _on_test_done(self, ok: bool, msg: str) -> None:
        self.btn_test_hr.setEnabled(True)
        self.btn_test_hr.setText(tr(self._lang, "hr.test_btn"))
        self.lbl_hr_feedback.setText(msg)
        self.lbl_hr_feedback.show()
        self._append_log(f"HR test ({'OK' if ok else 'FAIL'}): {msg}")
        if getattr(self, "_was_osc_running", False):
            self._was_osc_running = False
            self.pause_osc_for_test.emit(False)

    def _on_open_rssi(self) -> None:
        if self._rssi_dlg is None:
            self._rssi_dlg = RssiMonitorDialog(
                initial_mac=self.ed_mac.text().strip(),
                lang=self._lang,
                auto_start=True,
                parent=self,
            )
        else:
            self._rssi_dlg.set_language(self._lang)
        self._rssi_dlg.show()
        self._rssi_dlg.raise_()

    def shutdown(self) -> None:
        if self._rssi_dlg is not None:
            self._rssi_dlg.shutdown()
        for t in (self._scan_thread, self._test_thread):
            if t is not None and t.isRunning():
                t.wait(1000)
