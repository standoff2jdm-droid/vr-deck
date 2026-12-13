"""Background workers shared by the setup wizard and the Getting Started tab."""
from __future__ import annotations

import asyncio
import threading
from typing import Callable

from PySide6.QtCore import QThread, Signal
from miband7_ble_hr import scan_ble_hr_devices, test_hr_sensor_once

from ..config import AppConfig
from ..fork_builder import install_build_deps, run_auto_setup
from ..preflight import CheckResult, detect_gpu_vendor, run_preflight_checks
from ..vr_session import stop_external_osc_units


class PreflightWorker(QThread):
    results_ready = Signal(list, str)

    def __init__(self, cfg: AppConfig, gpu_vendor: str, parent=None) -> None:
        super().__init__(parent)
        self.cfg = cfg
        self.gpu_vendor = gpu_vendor

    def run(self) -> None:
        try:
            gpu = self.gpu_vendor or detect_gpu_vendor().upper()
            res: list[CheckResult] = run_preflight_checks(self.cfg)
            self.results_ready.emit(res, gpu)
        except Exception:
            self.results_ready.emit([], "UNKNOWN")


class SetupWorker(QThread):
    log_line = Signal(str)
    done = Signal(bool, str)

    def __init__(
        self,
        cfg: AppConfig,
        do_wivrn: bool,
        do_wayvr: bool,
        do_vrcx: bool,
        do_slimevr: bool,
        do_rapl: bool,
        do_hook: bool,
        auto_install_deps: bool = False,
        parent=None,
    ) -> None:
        super().__init__(parent)
        self.cfg = cfg
        self.do_wivrn = do_wivrn
        self.do_wayvr = do_wayvr
        self.do_vrcx = do_vrcx
        self.do_slimevr = do_slimevr
        self.do_rapl = do_rapl
        self.do_hook = do_hook
        self.auto_install_deps = auto_install_deps
        self.stop_ev = threading.Event()

    def run(self) -> None:
        try:
            ok, msg = run_auto_setup(
                self.cfg,
                do_wivrn=self.do_wivrn,
                do_wayvr=self.do_wayvr,
                do_vrcx=self.do_vrcx,
                do_slimevr=self.do_slimevr,
                do_rapl=self.do_rapl,
                do_hook=self.do_hook,
                log_cb=self.log_line.emit,
                stop_ev=self.stop_ev,
                auto_install_deps=self.auto_install_deps,
            )
            self.done.emit(ok, msg)
        except Exception as exc:
            self.done.emit(False, str(exc))


class DepsWorker(QThread):
    log_line = Signal(str)
    done = Signal(bool, str)

    def __init__(self, components: tuple[str, ...], parent=None) -> None:
        super().__init__(parent)
        self.components = components
        self.stop_ev = threading.Event()

    def run(self) -> None:
        try:
            ok, msg = install_build_deps(self.components, self.log_line.emit, self.stop_ev)
            self.done.emit(ok, msg)
        except Exception as exc:
            self.done.emit(False, str(exc))


class BleScanThread(QThread):
    finished_scan = Signal(list, str)

    def run(self) -> None:
        try:
            self.finished_scan.emit(asyncio.run(scan_ble_hr_devices(timeout=6.0)), "")
        except Exception as exc:
            self.finished_scan.emit([], str(exc))


class HrTestThread(QThread):
    progress = Signal(str)
    finished_test = Signal(bool, str)

    def __init__(self, source: str, mac: str, auth_key: str, parent=None) -> None:
        super().__init__(parent)
        self.source = source
        self.mac = mac
        self.auth_key = auth_key

    def run(self) -> None:
        try:
            stop_external_osc_units()
            ok, msg = asyncio.run(
                test_hr_sensor_once(
                    self.source,
                    self.mac,
                    self.auth_key,
                    timeout_sec=25.0,
                    progress_cb=self.progress.emit,
                )
            )
            self.finished_test.emit(ok, msg)
        except Exception as exc:
            self.finished_test.emit(False, str(exc))


def plan_components(cfg: AppConfig, do_wivrn: bool, do_wayvr: bool) -> tuple[str, ...]:
    """Build the list of source-built components implied by the current selection."""
    components: list[str] = []
    if do_wivrn and cfg.wivrn_build_mode == "patched":
        components.append("wivrn")
    if do_wayvr:
        components.append("wayvr")
    if cfg.vrcx_mode == "build_src":
        components.append("vrcx0")
    return tuple(components)
