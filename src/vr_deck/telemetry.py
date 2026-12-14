"""Local PC hardware (Intel + AMD CPU/GPU/temps/power) and WiVRn headset battery telemetry."""
from __future__ import annotations

import ctypes
import glob
import os
import time
from dataclasses import dataclass
from pathlib import Path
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
    gpu_vendor: str = "unknown"
    hmd_battery_pct: Optional[int] = None
    hmd_charging: bool = False


def _read_int_file(path: str) -> Optional[int]:
    try:
        with open(path, "r", encoding="utf-8") as fh:
            return int(fh.read().strip())
    except (OSError, ValueError):
        return None


def _read_text(path: str) -> str:
    try:
        with open(path, "r", encoding="utf-8") as fh:
            return fh.read().strip()
    except OSError:
        return ""


def detect_cpu_vendor() -> str:
    txt = _read_text("/proc/cpuinfo").lower()
    if "authenticamd" in txt:
        return "amd"
    if "genuineintel" in txt:
        return "intel"
    return "unknown"


def _find_hwmon_sensor(drivers: tuple[str, ...], file_prefix: str, preferred_labels: tuple[str, ...]) -> Optional[str]:
    """Locate a sysfs hwmon sensor matching driver names and optional *_label substrings."""
    for name_path in sorted(glob.glob("/sys/class/hwmon/hwmon*/name")):
        if _read_text(name_path) not in drivers:
            continue
        hwmon_dir = os.path.dirname(name_path)
        for label_path in sorted(glob.glob(os.path.join(hwmon_dir, f"{file_prefix}*_label"))):
            label = _read_text(label_path).lower()
            if any(key in label for key in preferred_labels):
                base = label_path[:-6]
                for suffix in ("_input", "_average"):
                    cand = base + suffix
                    if os.path.exists(cand):
                        return cand
        for fallback in sorted(glob.glob(os.path.join(hwmon_dir, f"{file_prefix}1_*"))):
            if fallback.endswith(("_input", "_average")):
                return fallback
    return None


class CPUMonitor:
    """Track CPU load % (/proc/stat), temp (coretemp/k10temp/zenpower), and power (RAPL or AMD hwmon)."""

    RAPL_DIR = "/sys/class/powercap/intel-rapl:0"

    def __init__(self) -> None:
        self.vendor = detect_cpu_vendor()
        self._prev_total: Optional[int] = None
        self._prev_idle: Optional[int] = None
        self._temp_path = _find_hwmon_sensor(
            ("coretemp", "k10temp", "zenpower", "zenergy"),
            "temp",
            ("package", "tctl", "tdie"),
        )
        self._hwmon_power_path = _find_hwmon_sensor(
            ("zenpower", "zenergy", "amd_energy", "fam15h_power"),
            "power",
            ("package", "core", "soc", "svi"),
        )
        self._rapl_energy_path = os.path.join(self.RAPL_DIR, "energy_uj")
        self._rapl_max_range = _read_int_file(os.path.join(self.RAPL_DIR, "max_energy_range_uj"))
        self._prev_uj: Optional[int] = None
        self._prev_uj_time: Optional[float] = None
        self.rapl_denied = False
        self._sample_cpu_pct()
        self._sample_rapl_watts()

    def _sample_cpu_pct(self) -> Optional[int]:
        if not os.path.exists("/proc/stat"):
            return None
        lines = _read_text("/proc/stat").splitlines()
        if not lines:
            return None
        parts = lines[0].split()
        if len(parts) < 5 or parts[0] != "cpu":
            return None
        try:
            nums = [int(x) for x in parts[1:]]
        except ValueError:
            return None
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
        return int(round(max(0.0, min(100.0, 100.0 * (dt_total - dt_idle) / dt_total))))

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
        except (OSError, ValueError):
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
        return round(watts, 1) if watts <= 600.0 else None

    def _sample_hwmon_watts(self) -> Optional[float]:
        if not self._hwmon_power_path:
            return None
        uw = _read_int_file(self._hwmon_power_path)
        if uw is None or uw < 0:
            return None
        watts = uw / 1_000_000.0
        return round(watts, 1) if watts <= 600.0 else None

    def read(self) -> tuple[Optional[int], Optional[int], Optional[float]]:
        pwr = self._sample_rapl_watts()
        if pwr is None:
            pwr = self._sample_hwmon_watts()
        return self._sample_cpu_pct(), self._sample_temp_c(), pwr


def find_amd_gpu_sysfs() -> Optional[Path]:
    """Return sysfs device directory for the first AMD discrete/integrated Radeon GPU."""
    for card in sorted(Path("/sys/class/drm").glob("card[0-9]*/device")):
        if _read_text(str(card / "vendor")).lower() == "0x1002":
            if (card / "gpu_busy_percent").exists() or list((card / "hwmon").glob("hwmon*")):
                return card
    return None


class GPUMonitor:
    """Unified GPU monitor supporting NVIDIA (NVML) and AMD Radeon (amdgpu DRM/hwmon sysfs)."""

    NVML_TEMPERATURE_GPU = 0

    def __init__(self, device_index: int = 0) -> None:
        self._index = device_index
        self._nvml = None
        self._handle = None
        self._initialized = False
        self._nvml_unavailable = False
        self._amd_dev: Optional[Path] = None
        self._amd_temp_path: Optional[str] = None
        self._amd_power_path: Optional[str] = None
        self.vendor = "unknown"

        if not self._try_init_nvml():
            self._init_amd()

    def _try_init_nvml(self) -> bool:
        if self._initialized and self._handle is not None:
            return True
        if self._nvml_unavailable:
            return False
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
                nv.nvmlDeviceGetPowerUsage.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_uint)]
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
                try:
                    self._nvml.nvmlShutdown()
                except Exception:
                    pass
                self._nvml_unavailable = True
                return False
            self._handle = handle
            self._initialized = True
            self.vendor = "nvidia"
            return True
        except Exception:
            self._handle = None
            self._initialized = False
            self._nvml_unavailable = True
            return False

    def _init_amd(self) -> bool:
        dev = find_amd_gpu_sysfs()
        if dev is None:
            return False
        self._amd_dev = dev
        self.vendor = "amd"
        hwmons = sorted((dev / "hwmon").glob("hwmon*"))
        if hwmons:
            hm = hwmons[0]
            for idx in ("1", "2", "3"):
                label = _read_text(str(hm / f"temp{idx}_label")).lower()
                cand = hm / f"temp{idx}_input"
                if cand.exists() and ("edge" in label or "junction" in label or idx == "1"):
                    self._amd_temp_path = str(cand)
                    if "edge" in label:
                        break
            for pfile in ("power1_average", "power1_input"):
                pcand = hm / pfile
                if pcand.exists():
                    self._amd_power_path = str(pcand)
                    break
        return True

    def read(self) -> tuple[Optional[int], Optional[int], Optional[float]]:
        if self.vendor == "nvidia":
            if self._try_init_nvml():
                return self._read_nvml()
            return None, None, None
        if self._amd_dev is not None or (self.vendor == "unknown" and self._init_amd()):
            return self._read_amd()
        return None, None, None

    def _read_nvml(self) -> tuple[Optional[int], Optional[int], Optional[float]]:
        if self._nvml is None or self._handle is None:
            return None, None, None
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
            try:
                self._nvml.nvmlShutdown()
            except Exception:
                pass
            self._initialized = False
            self._handle = None
        return gpu_pct, temp_c, power_w

    def _read_amd(self) -> tuple[Optional[int], Optional[int], Optional[float]]:
        assert self._amd_dev is not None
        busy = _read_int_file(str(self._amd_dev / "gpu_busy_percent"))
        temp_milli = _read_int_file(self._amd_temp_path) if self._amd_temp_path else None
        temp_c = int(round(temp_milli / 1000.0)) if temp_milli is not None else None
        pwr_uw = _read_int_file(self._amd_power_path) if self._amd_power_path else None
        power_w = round(pwr_uw / 1_000_000.0, 1) if pwr_uw is not None else None
        return busy, temp_c, power_w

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
        os.path.expanduser("~/.local/lib/wivrn/libmonado_wivrn.so.25"),
        os.path.expanduser("~/.local/lib/wivrn/libmonado_wivrn.so"),
        os.path.expanduser("~/.local/lib64/wivrn/libmonado_wivrn.so.25"),
        os.path.expanduser("~/.local/lib64/wivrn/libmonado_wivrn.so"),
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
    """Unified collector for Intel/AMD CPU, NVIDIA/AMD GPU, and WiVRn headset battery."""

    def __init__(self) -> None:
        self.cpu = CPUMonitor()
        self.gpu = GPUMonitor()
        self.hmd = HeadsetBatteryMonitor()

    @property
    def rapl_denied(self) -> bool:
        return self.cpu.rapl_denied

    @property
    def gpu_vendor(self) -> str:
        return self.gpu.vendor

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
            gpu_vendor=self.gpu.vendor,
            hmd_battery_pct=hmd[0] if hmd is not None else None,
            hmd_charging=hmd[1] if hmd is not None else False,
        )

    def close(self) -> None:
        self.gpu.close()
        self.hmd.close()


def _format_hw_line(
    label: str,
    pct: Optional[int],
    watts: Optional[float],
    temp_c: Optional[int],
    *,
    compact: bool = False,
) -> str:
    sep = " " if compact else " \u00b7 "
    parts = [f"{label}{pct}%" if compact and pct is not None else (f"{label} {pct}%" if pct is not None else f"{label} --")]
    if watts is not None:
        parts.append(f"{int(round(watts))}W")
    if temp_c is not None:
        parts.append(f"{temp_c}\u00b0" if compact else f"{temp_c}\u00b0C")
    return sep.join(parts)


def format_vrchat_chatbox(
    bpm: Optional[int],
    stats: Optional[SystemTelemetry],
    *,
    show_hr: bool = True,
    show_hmd: bool = True,
    show_cpu: bool = True,
    show_gpu: bool = True,
    custom_note: str = "",
    compact: bool = False,
) -> str:
    """Format compact multi-line VRChat Chatbox text (<= 144 chars, BMP glyphs only)."""
    lines: list[str] = []
    if custom_note.strip():
        lines.append(custom_note.strip())

    top_parts: list[str] = []
    if show_hr:
        if compact:
            top_parts.append(f"\u2665{bpm}" if bpm and bpm > 0 else "\u2665--")
        else:
            top_parts.append(f"\u2665 {bpm} BPM" if bpm and bpm > 0 else "\u2665 --")
    if show_hmd:
        if stats is not None and stats.hmd_battery_pct is not None:
            chg = "+" if stats.hmd_charging else ""
            top_parts.append(f"VR{stats.hmd_battery_pct}%{chg}" if compact else f"VR {stats.hmd_battery_pct}%{chg}")
        else:
            top_parts.append("VR--" if compact else "VR --")

    if compact:
        hw_inline: list[str] = []
        if stats is not None:
            if show_cpu:
                hw_inline.append(_format_hw_line("CPU", stats.cpu_pct, stats.cpu_power_w, stats.cpu_temp_c, compact=True))
            if show_gpu:
                hw_inline.append(_format_hw_line("GPU", stats.gpu_pct, stats.gpu_power_w, stats.gpu_temp_c, compact=True))
        if top_parts:
            lines.append(" ".join(top_parts))
        if hw_inline:
            lines.append(" | ".join(hw_inline))
        return "\n".join(lines)[:144]

    if top_parts:
        lines.append("  |  ".join(top_parts))

    if stats is not None:
        if show_cpu:
            lines.append(_format_hw_line("CPU", stats.cpu_pct, stats.cpu_power_w, stats.cpu_temp_c))
        if show_gpu:
            lines.append(_format_hw_line("GPU", stats.gpu_pct, stats.gpu_power_w, stats.gpu_temp_c))

    return "\n".join(lines)[:144]
