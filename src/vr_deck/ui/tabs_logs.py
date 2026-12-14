"""Unified bilingual live log viewer tab."""
from __future__ import annotations

import datetime as dt
import subprocess
from collections import deque
from pathlib import Path
from typing import Callable

from PySide6.QtCore import QThread, QTimer, QUrl, Signal
from PySide6.QtGui import QDesktopServices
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

from ..config import AppConfig
from ..i18n import detect_language, tr
from ..vr_session import IncrementalFileTailer, osc_log_path, state_dir, wayvr_log_path


class _JournalTailThread(QThread):
    line_ready = Signal(str, str)

    def __init__(self, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._proc: subprocess.Popen[str] | None = None
        self._stop = False

    def stop(self) -> None:
        self._stop = True
        proc = self._proc
        if proc is not None and proc.poll() is None:
            try:
                proc.terminate()
            except OSError:
                pass
            if proc.stdout is not None:
                try:
                    proc.stdout.close()
                except OSError:
                    pass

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
                cat = "wivrn" if "wivrn" in text.lower() else "wayvr"
                self.line_ready.emit(cat, text)
        except Exception:
            pass


class LogsTab(QWidget):
    """Filterable live log console across OSC/BLE, WayVR, WiVRn, and Setup/Session."""

    def __init__(self, get_config: Callable[[], AppConfig], parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self._get_config = get_config
        self._entries: deque[tuple[str, str]] = deque(maxlen=5000)
        self._pending_lines: list[str] = []
        self._wayvr_tailer = IncrementalFileTailer(wayvr_log_path())
        self._ext_osc_tailer = IncrementalFileTailer(osc_log_path())
        self._legacy_osc_tailer = IncrementalFileTailer(state_dir() / "hr-osc-bridge.log")
        self._flush_timer = QTimer(self)
        self._flush_timer.setSingleShot(True)
        self._flush_timer.setInterval(150)
        self._flush_timer.timeout.connect(self._flush_pending)
        self._filter_timer = QTimer(self)
        self._filter_timer.setSingleShot(True)
        self._filter_timer.setInterval(180)
        self._filter_timer.timeout.connect(self._rebuild_view)

        root = QVBoxLayout(self)
        root.setContentsMargins(14, 14, 14, 14)
        root.setSpacing(10)

        bar = QHBoxLayout()
        bar.setSpacing(8)
        self.cmb_cat = QComboBox()
        self.cmb_cat.addItem("", "all")
        self.cmb_cat.addItem("", "osc")
        self.cmb_cat.addItem("", "wayvr")
        self.cmb_cat.addItem("", "wivrn")
        self.cmb_cat.addItem("", "session")
        self.cmb_cat.currentIndexChanged.connect(self._rebuild_view)

        self.ed_search = QLineEdit()
        self.ed_search.textChanged.connect(lambda _t: self._filter_timer.start())

        self.chk_autoscroll = QCheckBox()
        self.chk_autoscroll.setChecked(True)

        self.btn_copy = QPushButton()
        self.btn_copy.clicked.connect(self._copy_visible)
        self.btn_export = QPushButton()
        self.btn_export.clicked.connect(self._export_bundle)
        self.btn_clear = QPushButton()
        self.btn_clear.clicked.connect(self._clear)
        self.btn_open_dir = QPushButton()
        self.btn_open_dir.clicked.connect(self._open_logs_dir)

        bar.addWidget(self.cmb_cat)
        bar.addWidget(self.ed_search, 1)
        bar.addWidget(self.chk_autoscroll)
        bar.addWidget(self.btn_copy)
        bar.addWidget(self.btn_export)
        bar.addWidget(self.btn_open_dir)
        bar.addWidget(self.btn_clear)
        root.addLayout(bar)

        self.view = QPlainTextEdit()
        self.view.setObjectName("LogView")
        self.view.setReadOnly(True)
        self.view.setMaximumBlockCount(5000)
        root.addWidget(self.view, 1)

        self._journal_thread = _JournalTailThread(self)
        self._journal_thread.line_ready.connect(self.append_entry)
        self._journal_thread.start()

        self.retranslate(detect_language(self._get_config().language))

    def retranslate(self, lang: str) -> None:
        self.cmb_cat.setItemText(0, tr(lang, "logs.all"))
        self.cmb_cat.setItemText(1, tr(lang, "logs.osc"))
        self.cmb_cat.setItemText(2, tr(lang, "logs.wayvr"))
        self.cmb_cat.setItemText(3, tr(lang, "logs.wivrn"))
        self.cmb_cat.setItemText(4, tr(lang, "logs.session"))
        self.ed_search.setPlaceholderText(tr(lang, "logs.filter_ph"))
        self.chk_autoscroll.setText(tr(lang, "logs.autoscroll"))
        self.btn_copy.setText(tr(lang, "logs.copy"))
        self.btn_export.setText(tr(lang, "logs.save"))
        self.btn_open_dir.setText(tr(lang, "logs.open_dir"))
        self.btn_clear.setText(tr(lang, "logs.clear"))

    def shutdown(self) -> None:
        self._flush_timer.stop()
        self._filter_timer.stop()
        self._journal_thread.stop()
        if not self._journal_thread.wait(1500):
            if self._journal_thread._proc is not None:
                try:
                    self._journal_thread._proc.kill()
                except OSError:
                    pass
            self._journal_thread.wait(1500)

    def poll_files(self) -> None:
        for line in self._wayvr_tailer.poll():
            self.append_entry("wayvr", line)
        for line in self._ext_osc_tailer.poll():
            self.append_entry("osc", line)
        for line in self._legacy_osc_tailer.poll():
            self.append_entry("osc", line)

    def _matches(self, cat: str, formatted: str) -> bool:
        selected = str(self.cmb_cat.currentData())
        if selected != "all" and cat != selected:
            return False
        needle = self.ed_search.text().strip().lower()
        return not needle or needle in formatted.lower()

    def append_entry(self, category: str, message: str) -> None:
        ts = dt.datetime.now().strftime("%H:%M:%S")
        formatted = f"[{ts}] [{category.upper()}] {message}"
        self._entries.append((category, formatted))
        if self._matches(category, formatted):
            self._pending_lines.append(formatted)
            if len(self._pending_lines) >= 100:
                self._flush_pending()
            elif not self._flush_timer.isActive():
                self._flush_timer.start()

    def _flush_pending(self) -> None:
        if not self._pending_lines:
            return
        chunk = "\n".join(self._pending_lines)
        self._pending_lines.clear()
        self.view.appendPlainText(chunk)
        if self.chk_autoscroll.isChecked():
            sb = self.view.verticalScrollBar()
            sb.setValue(sb.maximum())

    def _rebuild_view(self) -> None:
        self._pending_lines.clear()
        lines = [line for cat, line in self._entries if self._matches(cat, line)]
        self.view.setPlainText("\n".join(lines))
        if self.chk_autoscroll.isChecked():
            sb = self.view.verticalScrollBar()
            sb.setValue(sb.maximum())

    def _clear(self) -> None:
        self._entries.clear()
        self._pending_lines.clear()
        self.view.clear()

    def _open_logs_dir(self) -> None:
        QDesktopServices.openUrl(QUrl.fromLocalFile(str(state_dir())))

    def _copy_visible(self) -> None:
        QApplication.clipboard().setText(self.view.toPlainText())

    def _export_bundle(self) -> None:
        default_name = str(Path.home() / f"vr-deck-logs-{dt.datetime.now():%Y%m%d-%H%M%S}.log")
        path, _ = QFileDialog.getSaveFileName(self, "Save Diagnostic Logs", default_name, "Log Files (*.log *.txt)")
        if path:
            try:
                Path(path).write_text("\n".join(line for _, line in self._entries) + "\n", encoding="utf-8")
            except OSError:
                pass
