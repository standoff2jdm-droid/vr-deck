"""Unified live log viewer tab (OSC/BLE, WayVR, WiVRn, Session & Builds)."""
from __future__ import annotations

import datetime as dt
import subprocess
from collections import deque
from pathlib import Path

from PySide6.QtCore import QThread, Signal
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QComboBox,
    QFileDialog,
    QHBoxLayout,
    QLineEdit,
    QPlainTextEdit,
    QPushButton,
    QVBoxLayout,
    QWidget,
)

from ..vr_session import IncrementalFileTailer, osc_log_path, state_dir, wayvr_log_path


class _JournalTailThread(QThread):
    """Non-blocking follower for user systemd WiVRn journal entries."""

    line_ready = Signal(str, str)

    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._proc: subprocess.Popen[str] | None = None
        self._stop = False

    def stop(self) -> None:
        self._stop = True
        if self._proc is not None and self._proc.poll() is None:
            self._proc.terminate()

    def run(self) -> None:
        cmd = [
            "journalctl",
            "--user",
            "-u",
            "wivrn.service",
            "-u",
            "wayvr-overlay.service",
            "-n",
            "30",
            "-f",
            "-o",
            "short-iso",
        ]
        try:
            self._proc = subprocess.Popen(
                cmd,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                text=True,
                bufsize=1,
            )
            assert self._proc.stdout is not None
            for line in self._proc.stdout:
                if self._stop:
                    break
                text = line.rstrip("\r\n")
                if not text:
                    continue
                cat = "WiVRn" if "wivrn" in text.lower() else "WayVR"
                self.line_ready.emit(cat, text)
        except Exception:
            pass


class LogsTab(QWidget):
    """Aggregated filterable log viewer across VR Deck, WayVR, WiVRn, and OSC/BLE."""

    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._entries: deque[tuple[str, str]] = deque(maxlen=5000)
        self._wayvr_tailer = IncrementalFileTailer(wayvr_log_path())
        self._ext_osc_tailer = IncrementalFileTailer(osc_log_path())
        self._legacy_osc_tailer = IncrementalFileTailer(state_dir() / "hr-osc-bridge.log")

        root = QVBoxLayout(self)
        root.setContentsMargins(14, 14, 14, 14)
        root.setSpacing(10)

        bar = QHBoxLayout()
        self.cmb_cat = QComboBox()
        self.cmb_cat.addItems(["All", "OSC / BLE", "WayVR", "WiVRn", "Session & Build"])
        self.cmb_cat.currentIndexChanged.connect(self._rebuild_view)

        self.ed_search = QLineEdit()
        self.ed_search.setPlaceholderText("Filter log lines...")
        self.ed_search.textChanged.connect(self._rebuild_view)

        self.chk_autoscroll = QCheckBox("Auto-scroll")
        self.chk_autoscroll.setChecked(True)

        btn_copy = QPushButton("Copy Visible")
        btn_copy.clicked.connect(self._copy_visible)
        btn_export = QPushButton("Save Bundle...")
        btn_export.clicked.connect(self._export_bundle)
        btn_clear = QPushButton("Clear")
        btn_clear.clicked.connect(self._clear)

        bar.addWidget(self.cmb_cat)
        bar.addWidget(self.ed_search, 1)
        bar.addWidget(self.chk_autoscroll)
        bar.addWidget(btn_copy)
        bar.addWidget(btn_export)
        bar.addWidget(btn_clear)
        root.addLayout(bar)

        self.view = QPlainTextEdit()
        self.view.setObjectName("LogView")
        self.view.setReadOnly(True)
        self.view.setMaximumBlockCount(5000)
        root.addWidget(self.view, 1)

        self._journal_thread = _JournalTailThread(self)
        self._journal_thread.line_ready.connect(self.append_entry)
        self._journal_thread.start()

    def shutdown(self) -> None:
        self._journal_thread.stop()
        self._journal_thread.wait(1500)

    def poll_files(self) -> None:
        for line in self._wayvr_tailer.poll():
            self.append_entry("WayVR", line)
        for line in self._ext_osc_tailer.poll():
            self.append_entry("OSC / BLE", line)
        for line in self._legacy_osc_tailer.poll():
            self.append_entry("OSC / BLE", line)

    def _matches(self, cat: str, formatted: str) -> bool:
        selected = self.cmb_cat.currentText()
        if selected != "All" and cat != selected:
            return False
        needle = self.ed_search.text().strip().lower()
        return not needle or needle in formatted.lower()

    def append_entry(self, category: str, message: str) -> None:
        ts = dt.datetime.now().strftime("%H:%M:%S")
        formatted = f"[{ts}] [{category}] {message}"
        self._entries.append((category, formatted))
        if self._matches(category, formatted):
            self.view.appendPlainText(formatted)
            if self.chk_autoscroll.isChecked():
                sb = self.view.verticalScrollBar()
                sb.setValue(sb.maximum())

    def _rebuild_view(self) -> None:
        lines = [line for cat, line in self._entries if self._matches(cat, line)]
        self.view.setPlainText("\n".join(lines))
        if self.chk_autoscroll.isChecked():
            sb = self.view.verticalScrollBar()
            sb.setValue(sb.maximum())

    def _clear(self) -> None:
        self._entries.clear()
        self.view.clear()

    def _copy_visible(self) -> None:
        QApplication.clipboard().setText(self.view.toPlainText())

    def _export_bundle(self) -> None:
        default_name = str(Path.home() / f"vr-deck-logs-{dt.datetime.now():%Y%m%d-%H%M%S}.log")
        path, _ = QFileDialog.getSaveFileName(self, "Save Diagnostic Logs", default_name, "Log Files (*.log *.txt)")
        if path:
            content = "\n".join(line for _, line in self._entries)
            Path(path).write_text(content + "\n", encoding="utf-8")
