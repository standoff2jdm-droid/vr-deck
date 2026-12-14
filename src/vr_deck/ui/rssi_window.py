"""Compact real-time low-latency BLE RSSI meter window for antenna/distance tuning."""
from __future__ import annotations

import asyncio
import sys
import threading
from collections import deque
from typing import Optional

from miband7_ble_hr import RssiSample, rssi_quality, stream_ble_rssi
from PySide6.QtCore import Qt, QThread, Signal
from PySide6.QtGui import QCloseEvent, QColor, QLinearGradient, QPainter, QPainterPath, QPen
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QDialog,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QProgressBar,
    QPushButton,
    QVBoxLayout,
    QWidget,
)

from ..config import load_config
from ..i18n import detect_language, tr
from .theme import apply_system_theme, theme_tokens


class _RssiStreamThread(QThread):
    sample_ready = Signal(object)

    def __init__(self, mac: Optional[str], parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.mac = mac
        self._stop_ev = threading.Event()
        self.setObjectName("RssiStreamThread")

    def stop(self) -> None:
        self._stop_ev.set()

    def run(self) -> None:
        try:
            asyncio.run(stream_ble_rssi(self.mac, self.sample_ready.emit, stop_event=self._stop_ev))
        except Exception:
            pass


class _RssiChart(QWidget):
    """Low-latency QPainter sparkline for dBm history (-95..-35 dBm)."""

    def __init__(self, max_points: int = 120, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._samples: deque[int] = deque(maxlen=max_points)
        self._waiting_text = "Waiting for BLE packets (~100ms)..."
        self.setMinimumHeight(96)

    def set_waiting_text(self, text: str) -> None:
        self._waiting_text = text
        self.update()

    def push(self, rssi: int) -> None:
        self._samples.append(max(-100, min(-30, rssi)))
        self.update()

    def clear_samples(self) -> None:
        self._samples.clear()
        self.update()

    def paintEvent(self, _event) -> None:  # type: ignore[override]
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        t = theme_tokens()
        rect = self.rect().adjusted(2, 2, -2, -2)
        p.setPen(QPen(QColor(t["border"]), 1))
        p.setBrush(QColor(t["base"]))
        p.drawRoundedRect(rect, 6, 6)

        if len(self._samples) < 2:
            p.setPen(QColor(t["muted"]))
            p.drawText(rect, Qt.AlignmentFlag.AlignCenter, self._waiting_text)
            return

        lo, hi = -95.0, -35.0
        plot = rect.adjusted(8, 10, -8, -10)
        n = len(self._samples)
        pts = [
            (
                plot.left() + plot.width() * i / max(1, n - 1),
                plot.bottom() - ((max(lo, min(hi, float(v))) - lo) / (hi - lo)) * plot.height(),
            )
            for i, v in enumerate(self._samples)
        ]

        latest = self._samples[-1]
        col = QColor(t["ok_fg"]) if latest >= -65 else (QColor(t["warn_fg"]) if latest >= -78 else QColor(t["err_fg"]))

        fill = QPainterPath()
        fill.moveTo(pts[0][0], plot.bottom())
        for x, y in pts:
            fill.lineTo(x, y)
        fill.lineTo(pts[-1][0], plot.bottom())
        fill.closeSubpath()

        grad = QLinearGradient(0, plot.top(), 0, plot.bottom())
        grad.setColorAt(0.0, QColor(col.red(), col.green(), col.blue(), 80))
        grad.setColorAt(1.0, QColor(col.red(), col.green(), col.blue(), 0))
        p.fillPath(fill, grad)

        line = QPainterPath()
        line.moveTo(*pts[0])
        for x, y in pts[1:]:
            line.lineTo(x, y)
        p.setPen(QPen(col, 2.2))
        p.drawPath(line)


class RssiMonitorDialog(QDialog):
    """Compact real-time BLE RSSI meter with dBm readout, quality bar, and live sparkline."""

    def __init__(self, initial_mac: str = "", lang: str = "ru", parent: QWidget | None = None, auto_start: bool = True) -> None:
        super().__init__(parent)
        self._lang = lang
        self._thread: _RssiStreamThread | None = None
        self._history: deque[int] = deque(maxlen=60)
        self._pkt_times: deque[float] = deque(maxlen=40)

        self.setWindowTitle(tr(lang, "rssi.title"))
        self.resize(470, 310)

        root = QVBoxLayout(self)
        root.setContentsMargins(14, 12, 14, 12)
        root.setSpacing(10)

        top = QHBoxLayout()
        self.ed_mac = QLineEdit(initial_mac.strip().upper())
        self.ed_mac.setPlaceholderText(tr(lang, "rssi.mac_ph"))
        self.btn_apply = QPushButton(tr(lang, "rssi.apply"))
        self.btn_apply.setObjectName("Primary")
        self.btn_apply.clicked.connect(self.restart_stream)
        self.chk_ontop = QCheckBox(tr(lang, "rssi.ontop"))
        self.chk_ontop.toggled.connect(self._toggle_ontop)
        top.addWidget(self.ed_mac, 1)
        top.addWidget(self.btn_apply)
        top.addWidget(self.chk_ontop)
        root.addLayout(top)

        val_row = QHBoxLayout()
        self.lbl_dbm = QLabel("-- dBm")
        self.lbl_dbm.setStyleSheet("font-size: 28px; font-weight: 700;")
        self.lbl_dev = QLabel("--")
        self.lbl_dev.setObjectName("Muted")
        val_row.addWidget(self.lbl_dbm)
        val_row.addStretch(1)
        val_row.addWidget(self.lbl_dev)
        root.addLayout(val_row)

        self.bar = QProgressBar()
        self.bar.setRange(0, 100)
        self.bar.setTextVisible(True)
        self.bar.setFixedHeight(20)
        root.addWidget(self.bar)

        self.lbl_stats = QLabel(tr(lang, "rssi.waiting"))
        self.lbl_stats.setObjectName("Muted")
        root.addWidget(self.lbl_stats)

        self.chart = _RssiChart()
        self.chart.set_waiting_text(tr(lang, "rssi.chart_wait"))
        root.addWidget(self.chart, 1)

        if auto_start:
            self.restart_stream()

    def _toggle_ontop(self, checked: bool) -> None:
        self.setWindowFlag(Qt.WindowType.WindowStaysOnTopHint, checked)
        self.show()

    def restart_stream(self) -> None:
        self.shutdown()
        self._history.clear()
        self._pkt_times.clear()
        self.chart.clear_samples()
        self.lbl_dbm.setText("-- dBm")
        self.lbl_stats.setText(tr(self._lang, "rssi.waiting"))

        mac = self.ed_mac.text().strip().upper() or None
        self._thread = _RssiStreamThread(mac, self)
        self._thread.sample_ready.connect(self._on_sample)
        self._thread.start()

    def _on_sample(self, sample: RssiSample) -> None:
        self._history.append(sample.rssi)
        self._pkt_times.append(sample.ts)
        label, pct = rssi_quality(sample.rssi)
        t = theme_tokens()
        color = t["ok_fg"] if sample.rssi >= -65 else (t["warn_fg"] if sample.rssi >= -78 else t["err_fg"])

        self.lbl_dbm.setStyleSheet(f"font-size: 28px; font-weight: 700; color: {color};")
        self.lbl_dbm.setText(f"{sample.rssi} dBm")
        self.lbl_dev.setText(f"{sample.name} ({sample.mac})")
        self.bar.setValue(pct)
        self.bar.setFormat(f"{pct}% · {label}")

        avg = sum(self._history) / len(self._history)
        rate = (
            (len(self._pkt_times) - 1) / max(0.05, self._pkt_times[-1] - self._pkt_times[0])
            if len(self._pkt_times) >= 2
            else 0.0
        )
        dt_txt = tr(self._lang, "rssi.connected") if sample.connected else (f"{sample.dt_ms:.0f} ms" if sample.dt_ms is not None else "--")
        self.lbl_stats.setText(
            f"min {min(self._history)} · avg {avg:.1f} · max {max(self._history)} dBm  |  dt: {dt_txt} · {rate:.1f} pkt/s"
        )
        self.chart.push(sample.rssi)

    def shutdown(self) -> None:
        if self._thread is not None:
            self._thread.stop()
            self._thread.wait(2000)
            self._thread = None

    def closeEvent(self, event: QCloseEvent) -> None:
        self.shutdown()
        super().closeEvent(event)


def run_rssi_gui(mac: str = "") -> int:
    """Launch standalone compact BLE RSSI meter window."""
    cfg = load_config()
    resolved_mac = mac.strip().upper() or cfg.miband7_mac or cfg.ble_hr_mac
    lang = detect_language(cfg.language)

    app = QApplication(sys.argv)
    app.setApplicationName("VR Deck BLE RSSI")
    apply_system_theme(app)

    dlg = RssiMonitorDialog(initial_mac=resolved_mac, lang=lang, auto_start=True)
    dlg.show()
    return app.exec()
