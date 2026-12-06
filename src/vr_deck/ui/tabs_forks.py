"""WayVR & WiVRn custom fork builder tab for VR Deck."""
from __future__ import annotations

import threading
from typing import Callable

from PySide6.QtCore import Qt, QThread, Signal
from PySide6.QtWidgets import (
    QComboBox,
    QFormLayout,
    QGroupBox,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPlainTextEdit,
    QPushButton,
    QVBoxLayout,
    QWidget,
)

from ..config import AppConfig
from ..fork_builder import build_and_install_wayvr, build_wivrn_from_fork, get_bundled_wayvr_patches


class _BuildThread(QThread):
    log_line = Signal(str)
    finished_build = Signal(bool, str)

    def __init__(self, target: str, cfg: AppConfig, parent: QWidget | None = None) -> None:
        super().__init__(parent)
        self.target = target
        self.cfg = cfg
        self.stop_ev = threading.Event()

    def run(self) -> None:
        try:
            if self.target == "wayvr":
                ok, msg = build_and_install_wayvr(self.cfg, self.log_line.emit, self.stop_ev)
            else:
                ok, msg = build_wivrn_from_fork(self.cfg, self.log_line.emit, self.stop_ev)
            self.finished_build.emit(ok, msg)
        except Exception as exc:
            self.finished_build.emit(False, str(exc))


class ForksBuildTab(QWidget):
    """Build & install patched WayVR or custom GitHub forks of WayVR and WiVRn."""

    def __init__(
        self,
        get_config: Callable[[], AppConfig],
        on_save_config: Callable[[AppConfig], None],
        on_wayvr_updated: Callable[[], None],
        on_log: Callable[[str], None],
        parent: QWidget | None = None,
    ) -> None:
        super().__init__(parent)
        self._get_config = get_config
        self._on_save_config = on_save_config
        self._on_wayvr_updated = on_wayvr_updated
        self._on_log = on_log
        self._thread: _BuildThread | None = None

        root = QVBoxLayout(self)
        root.setContentsMargins(14, 14, 14, 14)
        root.setSpacing(10)

        cfg = self._get_config()

        wayvr_box = QGroupBox("WayVR Build & Custom Fork")
        w_form = QFormLayout(wayvr_box)
        w_form.setSpacing(8)

        self.cmb_mode = QComboBox()
        self.cmb_mode.addItem("Auto (use local checkout if present, else upstream + patches)", "auto")
        self.cmb_mode.addItem("Local Source Repo (no git reset)", "local")
        self.cmb_mode.addItem("Upstream (wlx-team/wayvr) + vr-deck Patches", "upstream_patched")
        self.cmb_mode.addItem("Custom GitHub Fork URL (clone & build directly)", "custom_fork")
        m_idx = self.cmb_mode.findData(cfg.wayvr_source_mode)
        if m_idx >= 0:
            self.cmb_mode.setCurrentIndex(m_idx)

        self.ed_wayvr_url = QLineEdit(cfg.wayvr_repo_url)
        self.ed_wayvr_branch = QLineEdit(cfg.wayvr_branch)
        self.ed_wayvr_local = QLineEdit(cfg.wayvr_local_dir)
        self.ed_wayvr_bin = QLineEdit(cfg.wayvr_bin)

        patches = get_bundled_wayvr_patches()
        patch_names = ", ".join(p.name for p in patches) if patches else "none bundled yet"
        patch_lbl = QLabel(f"Bundled patches ({len(patches)}): {patch_names}")
        patch_lbl.setWordWrap(True)
        patch_lbl.setObjectName("Muted")

        w_btns = QHBoxLayout()
        self.btn_build_wayvr = QPushButton("Build & Install WayVR")
        self.btn_build_wayvr.setObjectName("Primary")
        self.btn_build_wayvr.clicked.connect(lambda: self.start_build("wayvr"))
        self.btn_cancel = QPushButton("Cancel Build")
        self.btn_cancel.setObjectName("Danger")
        self.btn_cancel.setEnabled(False)
        self.btn_cancel.clicked.connect(self._cancel_build)
        btn_save = QPushButton("Save Fork URLs")
        btn_save.clicked.connect(self._save)
        w_btns.addWidget(self.btn_build_wayvr)
        w_btns.addWidget(self.btn_cancel)
        w_btns.addWidget(btn_save)
        w_btns.addStretch(1)

        w_form.addRow("Source Mode:", self.cmb_mode)
        w_form.addRow("WayVR Git URL:", self.ed_wayvr_url)
        w_form.addRow("WayVR Branch:", self.ed_wayvr_branch)
        w_form.addRow("Local Path:", self.ed_wayvr_local)
        w_form.addRow("Install Target:", self.ed_wayvr_bin)
        w_form.addRow("Patches:", patch_lbl)
        w_form.addRow("", w_btns)
        root.addWidget(wayvr_box)

        wivrn_box = QGroupBox("WiVRn Source / Fork Builder (CMake + Ninja)")
        v_form = QFormLayout(wivrn_box)
        v_form.setSpacing(8)
        self.ed_wivrn_url = QLineEdit(cfg.wivrn_repo_url)
        self.ed_wivrn_branch = QLineEdit(cfg.wivrn_branch)
        self.ed_wivrn_local = QLineEdit(cfg.wivrn_local_dir)
        self.btn_build_wivrn = QPushButton("Clone & Build WiVRn (~/.local)")
        self.btn_build_wivrn.clicked.connect(lambda: self.start_build("wivrn"))
        v_form.addRow("WiVRn Git URL:", self.ed_wivrn_url)
        v_form.addRow("WiVRn Branch:", self.ed_wivrn_branch)
        v_form.addRow("Local Path:", self.ed_wivrn_local)
        v_form.addRow("", self.btn_build_wivrn)
        root.addWidget(wivrn_box)

        fork_hint = QLabel(
            "GitHub Fork Tip: once you create your fork on GitHub (e.g. git@github.com:<YOU>/wayvr.git), "
            "push ~/.local/src/wayvr and paste the fork HTTPS URL above with mode 'Custom GitHub Fork URL' so anyone can install it from vr-deck."
        )
        fork_hint.setWordWrap(True)
        fork_hint.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        fork_hint.setObjectName("Muted")
        root.addWidget(fork_hint)

        self.console = QPlainTextEdit()
        self.console.setObjectName("LogView")
        self.console.setReadOnly(True)
        self.console.setMaximumBlockCount(4000)
        root.addWidget(self.console, 1)

    def _save(self) -> AppConfig:
        cfg = self._get_config()
        cfg.wayvr_source_mode = str(self.cmb_mode.currentData())
        cfg.wayvr_repo_url = self.ed_wayvr_url.text().strip() or "https://github.com/wlx-team/wayvr.git"
        cfg.wayvr_branch = self.ed_wayvr_branch.text().strip() or "main"
        cfg.wayvr_local_dir = self.ed_wayvr_local.text().strip() or "~/.local/src/wayvr"
        cfg.wayvr_bin = self.ed_wayvr_bin.text().strip() or "~/.local/bin/wayvr"
        cfg.wivrn_repo_url = self.ed_wivrn_url.text().strip() or "https://github.com/WiVRn/WiVRn.git"
        cfg.wivrn_branch = self.ed_wivrn_branch.text().strip() or "master"
        cfg.wivrn_local_dir = self.ed_wivrn_local.text().strip() or "~/.local/src/wivrn"
        self._on_save_config(cfg)
        return cfg

    def start_build(self, target: str) -> None:
        if self._thread is not None and self._thread.isRunning():
            return
        cfg = self._save()
        self.console.clear()
        self.btn_build_wayvr.setEnabled(False)
        self.btn_build_wivrn.setEnabled(False)
        self.btn_cancel.setEnabled(True)
        self._on_log(f"[build] starting {target} build...")
        self._thread = _BuildThread(target, cfg, self)
        self._thread.log_line.connect(self._append_line)
        self._thread.finished_build.connect(self._on_finished)
        self._thread.start()

    def _cancel_build(self) -> None:
        if self._thread is not None and self._thread.isRunning():
            self._thread.stop_ev.set()
            self._append_line("[build] cancellation requested...")

    def _append_line(self, line: str) -> None:
        self.console.appendPlainText(line)
        self._on_log(f"[build] {line}")

    def _on_finished(self, ok: bool, msg: str) -> None:
        target = self._thread.target if self._thread else "build"
        self.btn_build_wayvr.setEnabled(True)
        self.btn_build_wivrn.setEnabled(True)
        self.btn_cancel.setEnabled(False)
        self._append_line(f"[result] {'SUCCESS' if ok else 'FAILED'}: {msg}")
        if ok and target == "wayvr":
            self._on_wayvr_updated()
