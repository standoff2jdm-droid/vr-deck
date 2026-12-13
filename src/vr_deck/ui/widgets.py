"""Reusable custom PySide6 widgets for VR Deck."""
from __future__ import annotations

from collections import deque

from PySide6.QtCore import Qt
from PySide6.QtGui import QColor, QLinearGradient, QPainter, QPainterPath, QPen
from PySide6.QtWidgets import QFrame, QLabel, QVBoxLayout, QWidget


class StatusPill(QLabel):
    """Compact colored status badge."""

    _PALETTE = {
        "ok": ("#064e3b", "#34d399", "#059669"),
        "warn": ("#451a03", "#fbbf24", "#d97706"),
        "error": ("#4c0519", "#fb7185", "#e11d48"),
        "muted": ("#1e293b", "#94a3b8", "#334155"),
        "info": ("#0c4a6e", "#38bdf8", "#0284c7"),
    }

    def __init__(self, text: str = "--", state: str = "muted", parent: QWidget | None = None) -> None:
        super().__init__(text, parent)
        self._cur_state: str | None = None
        self._cur_text: str | None = None
        self.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.set_state(state, text)

    def set_state(self, state: str, text: str | None = None) -> None:
        target_text = self._cur_text if text is None else text
        if state == self._cur_state and target_text == self._cur_text:
            return
        if text is not None and text != self._cur_text:
            self._cur_text = text
            self.setText(text)
        if state != self._cur_state:
            self._cur_state = state
            bg, fg, border = self._PALETTE.get(state, self._PALETTE["muted"])
            self.setStyleSheet(
                f"background-color: {bg}; color: {fg}; border: 1px solid {border}; "
                "border-radius: 10px; padding: 3px 10px; font-size: 11px; font-weight: 700;"
            )


class MetricCard(QFrame):
    """Uniform telemetry metric card with title, prominent value, and subtext."""

    def __init__(self, title: str, accent_hex: str, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._cur_value: str | None = None
        self._cur_sub: str | None = None
        self.setObjectName("Card")
        self.setStyleSheet(
            f"QFrame#Card {{ background-color: #161b22; border: 1px solid #262c36; "
            f"border-top: 3px solid {accent_hex}; border-radius: 10px; }}"
        )
        layout = QVBoxLayout(self)
        layout.setContentsMargins(14, 10, 14, 12)
        layout.setSpacing(4)

        self.title_lbl = QLabel(title)
        self.title_lbl.setObjectName("CardTitle")
        self.value_lbl = QLabel("--")
        self.value_lbl.setObjectName("CardValue")
        self.sub_lbl = QLabel("waiting...")
        self.sub_lbl.setObjectName("Muted")

        layout.addWidget(self.title_lbl)
        layout.addWidget(self.value_lbl)
        layout.addWidget(self.sub_lbl)

    def set_metric(self, value: str, sub: str) -> None:
        if value != self._cur_value:
            self._cur_value = value
            self.value_lbl.setText(value)
        if sub != self._cur_sub:
            self._cur_sub = sub
            self.sub_lbl.setText(sub)


class HeartRateChart(QWidget):
    """Smooth live BPM sparkline rendered with QPainter."""

    def __init__(self, max_points: int = 80, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._samples: deque[int] = deque(maxlen=max_points)
        self._waiting_text = "Waiting for heart rate samples..."
        self.setMinimumHeight(110)

    def set_waiting_text(self, text: str) -> None:
        self._waiting_text = text
        self.update()

    def push(self, bpm: int) -> None:
        self._samples.append(max(0, bpm))
        self.update()

    def paintEvent(self, _event) -> None:  # type: ignore[override]
        painter = QPainter(self)
        painter.setRenderHint(QPainter.RenderHint.Antialiasing)

        rect = self.rect().adjusted(4, 4, -4, -4)
        painter.setPen(QPen(QColor("#262c36"), 1))
        painter.setBrush(QColor("#0b0e14"))
        painter.drawRoundedRect(rect, 8, 8)

        valid = [v for v in self._samples if v > 0]
        if len(valid) < 2:
            painter.setPen(QColor("#64748b"))
            painter.drawText(rect, Qt.AlignmentFlag.AlignCenter, self._waiting_text)
            return

        lo = max(35, min(valid) - 8)
        hi = min(220, max(valid) + 8)
        span = max(20, hi - lo)

        plot = rect.adjusted(10, 18, -10, -14)
        points = []
        n = len(self._samples)
        for idx, val in enumerate(self._samples):
            x = plot.left() + (plot.width() * idx / max(1, n - 1))
            clamped = val if val > 0 else lo
            norm = (clamped - lo) / span
            y = plot.bottom() - norm * plot.height()
            points.append((x, y, val > 0))

        active = [(x, y) for x, y, ok in points if ok]
        if len(active) >= 2:
            fill_path = QPainterPath()
            fill_path.moveTo(active[0][0], plot.bottom())
            for x, y in active:
                fill_path.lineTo(x, y)
            fill_path.lineTo(active[-1][0], plot.bottom())
            fill_path.closeSubpath()

            grad = QLinearGradient(0, plot.top(), 0, plot.bottom())
            grad.setColorAt(0.0, QColor(251, 113, 133, 95))
            grad.setColorAt(1.0, QColor(251, 113, 133, 0))
            painter.fillPath(fill_path, grad)

            line_path = QPainterPath()
            line_path.moveTo(*active[0])
            for x, y in active[1:]:
                line_path.lineTo(x, y)
            painter.setPen(QPen(QColor("#fb7185"), 2.4))
            painter.drawPath(line_path)

        avg = sum(valid) / len(valid)
        painter.setPen(QColor("#94a3b8"))
        painter.drawText(
            rect.adjusted(10, 4, -10, -4),
            Qt.AlignmentFlag.AlignTop | Qt.AlignmentFlag.AlignRight,
            f"min {min(valid)} · avg {avg:.0f} · max {max(valid)} BPM",
        )
