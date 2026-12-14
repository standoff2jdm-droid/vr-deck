"""Reusable custom PySide6 widgets for VR Deck."""
from __future__ import annotations

from collections import deque

from PySide6.QtCore import Qt
from PySide6.QtGui import QColor, QLinearGradient, QPainter, QPainterPath, QPalette, QPen
from PySide6.QtWidgets import (
    QFrame,
    QHBoxLayout,
    QLabel,
    QPushButton,
    QVBoxLayout,
    QWidget,
)

from .theme import theme_tokens


class StatusPill(QLabel):
    """Compact colored status badge bound to the active system palette."""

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
            t = theme_tokens()
            palette_map = {
                "ok": (t["ok_bg"], t["ok_fg"], t["ok_bd"]),
                "warn": (t["warn_bg"], t["warn_fg"], t["warn_bd"]),
                "error": (t["err_bg"], t["err_fg"], t["err_bd"]),
                "muted": (t["side"], t["muted"], t["border"]),
                "info": (t["info_bg"], t["info_fg"], t["info_bd"]),
            }
            bg, fg, border = palette_map.get(state, palette_map["muted"])
            self.setStyleSheet(
                f"background-color: {bg}; color: {fg}; border: 1px solid {border}; "
                "border-radius: 6px; padding: 2px 8px; font-size: 11px; font-weight: 600;"
            )


class MetricCard(QFrame):
    """Uniform telemetry metric card with title, prominent value, and subtext."""

    def __init__(self, title: str, accent_hex: str, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._cur_value: str | None = None
        self._cur_sub: str | None = None
        self.setObjectName("Card")
        self.setStyleSheet(f"QFrame#Card {{ border-top: 2px solid {accent_hex}; }}")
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

        t = theme_tokens()
        rect = self.rect().adjusted(4, 4, -4, -4)
        painter.setPen(QPen(QColor(t["border"]), 1))
        painter.setBrush(QColor(t["base"]))
        painter.drawRoundedRect(rect, 6, 6)

        valid = [v for v in self._samples if v > 0]
        if len(valid) < 2:
            painter.setPen(QColor(t["muted"]))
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

        line_color = QColor(t["err_fg"])
        active = [(x, y) for x, y, ok in points if ok]
        if len(active) >= 2:
            fill_path = QPainterPath()
            fill_path.moveTo(active[0][0], plot.bottom())
            for x, y in active:
                fill_path.lineTo(x, y)
            fill_path.lineTo(active[-1][0], plot.bottom())
            fill_path.closeSubpath()

            grad = QLinearGradient(0, plot.top(), 0, plot.bottom())
            grad.setColorAt(0.0, QColor(line_color.red(), line_color.green(), line_color.blue(), 80))
            grad.setColorAt(1.0, QColor(line_color.red(), line_color.green(), line_color.blue(), 0))
            painter.fillPath(fill_path, grad)

            line_path = QPainterPath()
            line_path.moveTo(*active[0])
            for x, y in active[1:]:
                line_path.lineTo(x, y)
            painter.setPen(QPen(line_color, 2.2))
            painter.drawPath(line_path)

        avg = sum(valid) / len(valid)
        painter.setPen(QColor(t["muted"]))
        painter.drawText(
            rect.adjusted(10, 4, -10, -4),
            Qt.AlignmentFlag.AlignTop | Qt.AlignmentFlag.AlignRight,
            f"min {min(valid)} · avg {avg:.0f} · max {max(valid)} BPM",
        )


class StatusTile(QFrame):
    """Clean 2x2 grid status tile with title, status pill, big value/state, and 1-click button."""

    def __init__(self, title: str, action_text: str = "", parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.setObjectName("Card")
        root = QVBoxLayout(self)
        root.setContentsMargins(16, 14, 16, 14)
        root.setSpacing(10)

        top = QHBoxLayout()
        top.setSpacing(8)
        self.lbl_title = QLabel(title)
        self.lbl_title.setObjectName("CardTitle")
        self.pill = StatusPill("--", "muted")
        top.addWidget(self.lbl_title)
        top.addStretch(1)
        top.addWidget(self.pill)
        root.addLayout(top)

        self.lbl_value = QLabel("--")
        self.lbl_value.setObjectName("CardValue")
        self.lbl_sub = QLabel("")
        self.lbl_sub.setObjectName("Muted")
        self.lbl_sub.setWordWrap(True)
        root.addWidget(self.lbl_value)
        root.addWidget(self.lbl_sub)
        root.addStretch(1)

        self.btn_action = QPushButton(action_text)
        if not action_text:
            self.btn_action.hide()
        root.addWidget(self.btn_action)

    def set_status(self, state: str, pill_text: str, value_text: str, sub_text: str = "") -> None:
        self.pill.set_state(state, pill_text)
        self.lbl_value.setText(value_text)
        self.lbl_sub.setText(sub_text)
        self.lbl_sub.setVisible(bool(sub_text))


class CollapsibleSection(QWidget):
    """Unobtrusive expandable section so beginners never see advanced clutter."""

    def __init__(self, title: str, expanded: bool = False, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._title = title
        self._expanded = expanded
        root = QVBoxLayout(self)
        root.setContentsMargins(0, 0, 0, 0)
        root.setSpacing(6)

        self.btn_toggle = QPushButton()
        self.btn_toggle.setObjectName("GhostLink")
        self.btn_toggle.setCursor(Qt.CursorShape.PointingHandCursor)
        self.btn_toggle.clicked.connect(self.toggle)

        hdr = QHBoxLayout()
        hdr.setContentsMargins(0, 0, 0, 0)
        hdr.addWidget(self.btn_toggle)
        hdr.addStretch(1)
        root.addLayout(hdr)

        self.body = QWidget()
        self.body_layout = QVBoxLayout(self.body)
        self.body_layout.setContentsMargins(0, 0, 0, 0)
        self.body_layout.setSpacing(8)
        self.body.setVisible(expanded)
        root.addWidget(self.body)
        self._sync_label()

    def set_title(self, title: str) -> None:
        self._title = title
        self._sync_label()

    def set_expanded(self, expanded: bool) -> None:
        self._expanded = expanded
        self.body.setVisible(expanded)
        self._sync_label()

    def toggle(self) -> None:
        self.set_expanded(not self._expanded)

    def _sync_label(self) -> None:
        arrow = "▾" if self._expanded else "▸"
        self.btn_toggle.setText(f"{arrow} {self._title}")
