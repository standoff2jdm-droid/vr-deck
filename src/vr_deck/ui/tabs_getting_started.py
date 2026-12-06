"""Getting Started / System Readiness onboarding tab for VR Deck."""
from __future__ import annotations

from typing import Callable

from PySide6.QtCore import Qt
from PySide6.QtWidgets import (
    QCheckBox,
    QFrame,
    QHBoxLayout,
    QLabel,
    QPushButton,
    QScrollArea,
    QVBoxLayout,
    QWidget,
)

from ..config import AppConfig
from ..preflight import CheckResult, run_preflight_checks
from .widgets import StatusPill


class GettingStartedTab(QWidget):
    """Guides new users through dependencies, RAPL permissions, Mi Band 7 setup, and WayVR fork."""

    def __init__(
        self,
        get_config: Callable[[], AppConfig],
        on_save_config: Callable[[AppConfig], None],
        on_action: Callable[[str], None],
        parent: QWidget | None = None,
    ) -> None:
        super().__init__(parent)
        self._get_config = get_config
        self._on_save_config = on_save_config
        self._on_action = on_action

        root = QVBoxLayout(self)
        root.setContentsMargins(14, 14, 14, 14)
        root.setSpacing(12)

        header = QFrame()
        header.setObjectName("Card")
        h_layout = QHBoxLayout(header)
        h_layout.setContentsMargins(16, 12, 16, 12)

        title_box = QVBoxLayout()
        title = QLabel("Getting Started & Environment Checks")
        title.setStyleSheet("font-size: 16px; font-weight: 700; color: #f8fafc;")
        self.summary_lbl = QLabel("Scanning system prerequisites...")
        self.summary_lbl.setObjectName("Muted")
        title_box.addWidget(title)
        title_box.addWidget(self.summary_lbl)

        h_layout.addLayout(title_box, 1)

        self.chk_complete = QCheckBox("Hide setup reminder on startup")
        self.chk_complete.setChecked(self._get_config().onboarding_completed)
        self.chk_complete.toggled.connect(self._toggle_completed)
        h_layout.addWidget(self.chk_complete)

        self.btn_refresh = QPushButton("Re-run Checks")
        self.btn_refresh.setObjectName("Primary")
        self.btn_refresh.clicked.connect(self.refresh_checks)
        h_layout.addWidget(self.btn_refresh)
        root.addWidget(header)

        guide = QFrame()
        guide.setObjectName("Card")
        g_layout = QVBoxLayout(guide)
        g_layout.setContentsMargins(16, 12, 16, 12)
        g_title = QLabel("Quick Setup for New Users")
        g_title.setStyleSheet("font-weight: 700; color: #38bdf8;")
        g_text = QLabel(
            "1. Ensure WiVRn (`wivrn-server`, `wivrn-dashboard`) and Steam (`xrizer` or `OpenComposite`) are installed.\n"
            "2. Click 'Grant RAPL Read Access' below if Intel CPU wattage says root-only.\n"
            "3. Install our patched WayVR (KDE RU/US keyboard sync + overlay pose freeze) from 'Forks & Builds'.\n"
            "4. In 'OSC & Telemetry', scan for your Mi Band 7 (disable phone Bluetooth temporarily so the band advertises) "
            "and paste your 32-char Huami Auth Key (or switch HR source to Pulsoid / HTTP / Simulated).\n"
            "5. Click 'Set vr-deck as WiVRn Hook' so connecting your headset launches WayVR + OSC automatically."
        )
        g_text.setWordWrap(True)
        g_text.setStyleSheet("color: #cbd5e1; line-height: 1.4;")
        g_layout.addWidget(g_title)
        g_layout.addWidget(g_text)
        root.addWidget(guide)

        self._scroll = QScrollArea()
        self._scroll.setWidgetResizable(True)
        self._container = QWidget()
        self._list_layout = QVBoxLayout(self._container)
        self._list_layout.setContentsMargins(0, 0, 4, 0)
        self._list_layout.setSpacing(8)
        self._list_layout.addStretch(1)
        self._scroll.setWidget(self._container)
        root.addWidget(self._scroll, 1)

        self.refresh_checks()

    def _toggle_completed(self, checked: bool) -> None:
        cfg = self._get_config()
        cfg.onboarding_completed = checked
        self._on_save_config(cfg)

    def refresh_checks(self) -> list[CheckResult]:
        while self._list_layout.count() > 1:
            item = self._list_layout.takeAt(0)
            widget = item.widget()
            if widget is not None:
                widget.deleteLater()

        results = run_preflight_checks(self._get_config())
        ok_count = sum(1 for r in results if r.status == "ok")
        err_count = sum(1 for r in results if r.status == "error")
        self.summary_lbl.setText(
            f"{ok_count} / {len(results)} checks optimal"
            + (f" · {err_count} required action(s)" if err_count else " · System ready")
        )

        for res in results:
            card = QFrame()
            card.setObjectName("Card")
            row = QHBoxLayout(card)
            row.setContentsMargins(14, 10, 14, 10)
            row.setSpacing(12)

            badge_label = {"ok": "READY", "warn": "OPTIONAL / ACTION", "error": "MISSING"}.get(
                res.status, res.status.upper()
            )
            pill = StatusPill(badge_label, res.status)
            pill.setFixedWidth(135)
            row.addWidget(pill, 0, Qt.AlignmentFlag.AlignTop)

            text_col = QVBoxLayout()
            text_col.setSpacing(3)
            head = QLabel(f"{res.title}  —  {res.summary}")
            head.setStyleSheet("font-weight: 700; color: #f1f5f9;")
            head.setWordWrap(True)
            detail = QLabel(res.detail)
            detail.setObjectName("Muted")
            detail.setWordWrap(True)
            text_col.addWidget(head)
            text_col.addWidget(detail)
            if res.command_hint:
                cmd_lbl = QLabel(res.command_hint)
                cmd_lbl.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
                cmd_lbl.setWordWrap(True)
                cmd_lbl.setStyleSheet(
                    "background: #0b0e14; color: #7dd3fc; border: 1px solid #262c36; "
                    "border-radius: 5px; padding: 5px 8px; font-family: monospace; font-size: 11px;"
                )
                text_col.addWidget(cmd_lbl)
            row.addLayout(text_col, 1)

            if res.action_id and res.action_label:
                btn = QPushButton(res.action_label)
                btn.setObjectName("Primary" if res.status != "ok" else "")
                action_id = res.action_id
                btn.clicked.connect(lambda _=False, a=action_id: self._on_action(a))
                row.addWidget(btn, 0, Qt.AlignmentFlag.AlignVCenter)

            self._list_layout.insertWidget(self._list_layout.count() - 1, card)

        return results
