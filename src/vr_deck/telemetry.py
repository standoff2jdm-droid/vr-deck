"""Local PC hardware (CPU/GPU/temps/RAPL power) and WiVRn/Monado headset battery telemetry."""
from __future__ import annotations

import ctypes
import glob
import os
import time
from dataclasses import dataclass
from typing import Optional


class _NvmlUtilization(ctypes.Structure):
    _fields_ = [("gpu", ctypes.c_uint), ("memory", ctypes.c_uint)]


@dataclass
class SystemTelemetry:
    cpu_pct: Optional[int] = None
    cpu_temp_c: Optional[int] = None
    cpu_power_w: Optional[float] = None
    gpu_pct: Optional[int] = None
    gpu_temp_c: Optional[int] = None
    gpu_power_w: Optional[float] = None
    hmd_battery_pct: Optional[int] = None
    hmd_charging: bool = False


def _read_int_file(path: str) -> Optional[int]:
    try:
        with open(path, "r", encoding="utf-8") as fh:
            return int(fh.read().strip())
    except OSError:
        return None


def _find_coretemp_sensor() -> Optional[str]:
    """Locate Intel/AMD CPU package temperature sysfs file, preferring Package/Tctl/Tdie."""
    for name_path in sorted(glob.glob("/sys/class/hwmon/hwmon*/name")):
        try:
            with open(name_path, "r", encoding="utf-8") as fh:
                name = fh.read().strip()
        except OSError:
            continue
        if name not in ("coretemp", "k10temp", "zenpower"):
            continue
        hwmon_dir = os.path.dirname(name_path)
        for label_path in sorted(glob.glob(os.path.join(hwmon_dir, "temp*_label"))):
            try:
                with open(label_path, "r", encoding="utf-8") as fh:
                    label = fh.read().strip().lower()
            except OSError:
                continue
            if "package" in label or "tctl" in label or "tdie" in label:
                inp = label_path[:-6] + "_input"
                if os.path.exists(inp):
                    return inp
        t1 = os.path.join(hwmon_dir, "temp1_input")
        if os.path.exists(t1):
            return t1
    return None


class CPUMonitor:
    """Track CPU load % (/proc/stat), package temp (hwmon), and RAPL power (if readable)."""

    RAPL_DIR = "/sys/class/powercap/intel-rapl:0"

    def __init__(self) -> None:
        self._prev_total: Optional[int] = None
        self._prev_idle: Optional[int] = None
        self._temp_path = _find_coretemp_sensor()
        self._rapl_energy_path = os.path.join(self.RAPL_DIR, "energy_uj")
        self._rapl_max_range = _read_int_file(os.path.join(self.RAPL_DIR, "max_energy_range_uj"))
        self._prev_uj: Optional[int] = None
        self._prev_uj_time: Optional[float] = None
        self.rapl_denied = False
        self._sample_cpu_pct()
        self._sample_rapl_watts()

    def _sample_cpu_pct(self) -> Optional[int]:
        try:
            with open("/proc/stat", "r", encoding="utf-8") as fh:
                line = fh.readline()
        except OSError:
            return None
        parts = line.split()
        if len(parts) < 5 or parts[0] != "cpu":
            return None
        nums = [int(x) for x in parts[1:]]
        idle = nums[3] + (nums[4] if len(nums) > 4 else 0)
        total = sum(nums)
        if self._prev_total is None or self._prev_idle is None:
            self._prev_total, self._prev_idle = total, idle
            return None
        dt_total = total - self._prev_total
        dt_idle = idle - self._prev_idle
        self._prev_total, self._prev_idle = total, idle
        if dt_total <= 0:
            return None
        busy = max(0.0, min(100.0, 100.0 * (dt_total - dt_idle) / dt_total))
        return int(round(busy))

    def _sample_temp_c(self) -> Optional[int]:
        if not self._temp_path:
            return None
        milli = _read_int_file(self._temp_path)
        if milli is None or milli <= -100000:
            return None
        return int(round(milli / 1000.0))

    def _sample_rapl_watts(self) -> Optional[float]:
        if not os.path.exists(self._rapl_energy_path):
            return None
        try:
            with open(self._rapl_energy_path, "r", encoding="utf-8") as fh:
                curr_uj = int(fh.read().strip())
            self.rapl_denied = False
        except PermissionError:
            self.rapl_denied = True
            self._prev_uj = None
            return None
        except OSError:
            return None

        now = time.monotonic()
        if self._prev_uj is None or self._prev_uj_time is None:
            self._prev_uj, self._prev_uj_time = curr_uj, now
            return None
        dt = now - self._prev_uj_time
        duj = curr_uj - self._prev_uj
        if duj < 0 and self._rapl_max_range:
            duj += self._rapl_max_range
        self._prev_uj, self._prev_uj_time = curr_uj, now
        if dt <= 0.05 or duj < 0:
            return None
        watts = (duj / 1_000_000.0) / dt
        if watts > 600.0:
            return None
        return round(watts, 1)

    def read(self) -> tuple[Optional[int], Optional[int], Optional[float]]:
        return self._sample_cpu_pct(), self._sample_temp_c(), self._sample_rapl_watts()


class GPUMonitor:
    """In-process NVIDIA NVML telemetry via ctypes (libnvidia-ml.so.1)."""

    NVML_TEMPERATURE_GPU = 0

    def __init__(self, device_index: int = 0) -> None:
        self._index = device_index
        self._nvml = None
        self._handle = None
        self._initialized = False
        self._try_init()

    def _try_init(self) -> bool:
        if self._initialized and self._handle is not None:
            return True
        try:
            if self._nvml is None:
                nv = ctypes.CDLL("libnvidia-ml.so.1")
                nv.nvmlInit_v2.restype = ctypes.c_int
                nv.nvmlShutdown.restype = ctypes.c_int
                nv.nvmlDeviceGetHandleByIndex_v2.argtypes = [
                    ctypes.c_uint,
                    ctypes.POINTER(ctypes.c_void_p),
                ]
                nv.nvmlDeviceGetHandleByIndex_v2.restype = ctypes.c_int
                nv.nvmlDeviceGetUtilizationRates.argtypes = [
                    ctypes.c_void_p,
                    ctypes.POINTER(_NvmlUtilization),
                ]
                nv.nvmlDeviceGetUtilizationRates.restype = ctypes.c_int
                nv.nvmlDeviceGetPowerUsage.argtypes = [
                    ctypes.c_void_p,
                    ctypes.POINTER(ctypes.c_uint),
                ]
                nv.nvmlDeviceGetPowerUsage.restype = ctypes.c_int
                nv.nvmlDeviceGetTemperature.argtypes = [
                    ctypes.c_void_p,
                    ctypes.c_int,
                    ctypes.POINTER(ctypes.c_uint),
                ]
                nv.nvmlDeviceGetTemperature.restype = ctypes.c_int
                self._nvml = nv
            if self._nvml.nvmlInit_v2() != 0:
                return False
            handle = ctypes.c_void_p()
            if (
                self._nvml.nvmlDeviceGetHandleByIndex_v2(self._index, ctypes.byref(handle)) != 0
                or not handle.value
            ):
                return False
            self._handle = handle
            self._initialized = True
            return True
        except Exception:
            self._handle = None
            self._initialized = False
            return False

    def read(self) -> tuple[Optional[int], Optional[int], Optional[float]]:
        if not self._try_init():
            return None, None, None
        assert self._nvml is not None and self._handle is not None

        gpu_pct: Optional[int] = None
        temp_c: Optional[int] = None
        power_w: Optional[float] = None

        util = _NvmlUtilization()
        rc_u = self._nvml.nvmlDeviceGetUtilizationRates(self._handle, ctypes.byref(util))
        if rc_u == 0:
            gpu_pct = int(util.gpu)

        temp = ctypes.c_uint()
        rc_t = self._nvml.nvmlDeviceGetTemperature(
            self._handle, self.NVML_TEMPERATURE_GPU, ctypes.byref(temp)
        )
        if rc_t == 0:
            temp_c = int(temp.value)

        pwr_mw = ctypes.c_uint()
        rc_p = self._nvml.nvmlDeviceGetPowerUsage(self._handle, ctypes.byref(pwr_mw))
        if rc_p == 0:
            power_w = round(pwr_mw.value / 1000.0, 1)

        if rc_u != 0 and rc_t != 0 and rc_p != 0:
            self._initialized = False
            self._handle = None
        return gpu_pct, temp_c, power_w

    def close(self) -> None:
        if self._nvml is not None and self._initialized:
            try:
                self._nvml.nvmlShutdown()
            except Exception:
                pass
        self._handle = None
        self._initialized = False


class HeadsetBatteryMonitor:
    """Query live HMD battery status from WiVRn via libmonado_wivrn.so.25."""

    LIB_CANDIDATES = (
        "/usr/lib/wivrn/libmonado_wivrn.so.25",
        "/usr/lib/wivrn/libmonado_wivrn.so",
        "libmonado.so",
    )

    def __init__(self) -> None:
        self._lib = None
        self._root = ctypes.c_void_p()
        self._last_connect_try = 0.0
        runtime_dir = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
        self._socket_path = os.path.join(runtime_dir, "wivrn", "comp_ipc")
        self._load_lib()

    def _load_lib(self) -> None:
        for path in self.LIB_CANDIDATES:
            if path.startswith("/") and not os.path.exists(path):
                continue
            try:
                lib = ctypes.CDLL(path)
                lib.mnd_root_create.argtypes = [ctypes.POINTER(ctypes.c_void_p)]
                lib.mnd_root_create.restype = ctypes.c_int
                lib.mnd_root_destroy.argtypes = [ctypes.POINTER(ctypes.c_void_p)]
                lib.mnd_root_destroy.restype = None
                lib.mnd_root_get_device_count.argtypes = [
                    ctypes.c_void_p,
                    ctypes.POINTER(ctypes.c_uint32),
                ]
                lib.mnd_root_get_device_count.restype = ctypes.c_int
                lib.mnd_root_get_device_from_role.argtypes = [
                    ctypes.c_void_p,
                    ctypes.c_char_p,
                    ctypes.POINTER(ctypes.c_int32),
                ]
                lib.mnd_root_get_device_from_role.restype = ctypes.c_int
                lib.mnd_root_get_device_info_string.argtypes = [
                    ctypes.c_void_p,
                    ctypes.c_uint32,
                    ctypes.c_int32,
                    ctypes.POINTER(ctypes.c_char_p),
                ]
                lib.mnd_root_get_device_info_string.restype = ctypes.c_int
                lib.mnd_root_get_device_battery_status.argtypes = [
                    ctypes.c_void_p,
                    ctypes.c_uint32,
                    ctypes.POINTER(ctypes.c_bool),
                    ctypes.POINTER(ctypes.c_bool),
                    ctypes.POINTER(ctypes.c_float),
                ]
                lib.mnd_root_get_device_battery_status.restype = ctypes.c_int
                self._lib = lib
                return
            except Exception:
                continue

    def _ensure_connected(self) -> bool:
        if self._lib is None:
            return False
        if self._root.value:
            if os.path.exists(self._socket_path):
                return True
            self.close()
            return False
        now = time.monotonic()
        if (now - self._last_connect_try) < 5.0:
            return False
        self._last_connect_try = now
        if not os.path.exists(self._socket_path):
            return False
        root = ctypes.c_void_p()
        if self._lib.mnd_root_create(ctypes.byref(root)) == 0 and root.value:
            self._root = root
            return True
        return False

    def _read_dev_battery(self, index: int) -> Optional[tuple[int, bool]]:
        assert self._lib is not None and self._root.value
        present = ctypes.c_bool()
        charging = ctypes.c_bool()
        charge = ctypes.c_float()
        rc = self._lib.mnd_root_get_device_battery_status(
            self._root,
            index,
            ctypes.byref(present),
            ctypes.byref(charging),
            ctypes.byref(charge),
        )
        if rc != 0 or not present.value:
            return None
        val = float(charge.value)
        if 0.0 <= val <= 1.0:
            pct = int(round(val * 100.0))
        elif 1.0 < val <= 100.0:
            pct = int(round(val))
        else:
            return None
        return max(0, min(100, pct)), bool(charging.value)

    def read(self) -> Optional[tuple[int, bool]]:
        if not self._ensure_connected():
            return None
        assert self._lib is not None and self._root.value

        head_idx = ctypes.c_int32(-1)
        if (
            self._lib.mnd_root_get_device_from_role(self._root, b"head", ctypes.byref(head_idx)) == 0
            and head_idx.value >= 0
        ):
            res = self._read_dev_battery(head_idx.value)
            if res is not None:
                return res

        count = ctypes.c_uint32(0)
        if self._lib.mnd_root_get_device_count(self._root, ctypes.byref(count)) != 0:
            self.close()
            return None

        for idx in range(count.value):
            name_ptr = ctypes.c_char_p()
            name = ""
            if (
                self._lib.mnd_root_get_device_info_string(
                    self._root, idx, 0, ctypes.byref(name_ptr)
                )
                == 0
                and name_ptr.value
            ):
                name = name_ptr.value.decode("utf-8", "replace").lower()
            if "controller" in name or "hand" in name:
                continue
            res = self._read_dev_battery(idx)
            if res is not None:
                return res
        return None

    def close(self) -> None:
        if self._lib is not None and self._root.value:
            try:
                self._lib.mnd_root_destroy(ctypes.byref(self._root))
            except Exception:
                pass
        self._root = ctypes.c_void_p()


class TelemetryCollector:
    """Unified collector for CPU, GPU, and WiVRn headset battery."""

    def __init__(self) -> None:
        self.cpu = CPUMonitor()
        self.gpu = GPUMonitor()
        self.hmd = HeadsetBatteryMonitor()

    @property
    def rapl_denied(self) -> bool:
        return self.cpu.rapl_denied

    def sample(self) -> SystemTelemetry:
        cpu_pct, cpu_temp, cpu_power = self.cpu.read()
        gpu_pct, gpu_temp, gpu_power = self.gpu.read()
        hmd = self.hmd.read()
        return SystemTelemetry(
            cpu_pct=cpu_pct,
            cpu_temp_c=cpu_temp,
            cpu_power_w=cpu_power,
            gpu_pct=gpu_pct,
            gpu_temp_c=gpu_temp,
            gpu_power_w=gpu_power,
            hmd_battery_pct=hmd[0] if hmd is not None else None,
            hmd_charging=hmd[1] if hmd is not None else False,
        )

    def close(self) -> None:
        self.gpu.close()
        self.hmd.close()


def _format_hw_line(label: str, pct: Optional[int], watts: Optional[float], temp_c: Optional[int]) -> str:
    parts = [f"{label} {pct}%" if pct is not None else f"{label} --"]
    if watts is not None:
        parts.append(f"{int(round(watts))}W")
    if temp_c is not None:
        parts.append(f"{temp_c}\u00b0C")
    return " \u00b7 ".join(parts)


def format_vrchat_chatbox(
    bpm: Optional[int],
    stats: Optional[SystemTelemetry],
    *,
    show_hr: bool = True,
    show_hmd: bool = True,
    show_cpu: bool = True,
    show_gpu: bool = True,
    custom_note: str = "",
) -> str:
    """Format compact multi-line VRChat Chatbox text (<= 144 chars, BMP glyphs only)."""
    lines: list[str] = []
    if custom_note.strip():
        lines.append(custom_note.strip())

    top_parts: list[str] = []
    if show_hr:
        top_parts.append(f"\u2665 {bpm} BPM" if bpm and bpm > 0 else "\u2665 --")
    if show_hmd:
        if stats is not None and stats.hmd_battery_pct is not None:
            chg = "+" if stats.hmd_charging else ""
            top_parts.append(f"VR {stats.hmd_battery_pct}%{chg}")
        else:
            top_parts.append("VR --")
    if top_parts:
        lines.append("  |  ".join(top_parts))

    if stats is not None:
        if show_cpu:
            lines.append(_format_hw_line("CPU", stats.cpu_pct, stats.cpu_power_w, stats.cpu_temp_c))
        if show_gpu:
            lines.append(_format_hw_line("GPU", stats.gpu_pct, stats.gpu_power_w, stats.gpu_temp_c))

    return "\n".join(lines)[:144]
