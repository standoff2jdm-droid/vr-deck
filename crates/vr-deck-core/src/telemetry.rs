//! Local PC hardware (Intel + AMD CPU/GPU/temps/power) and WiVRn headset battery telemetry.

use crate::paths::{home_dir, xdg_runtime_dir};
use libloading::{Library, Symbol};
use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[repr(C)]
#[derive(Default)]
struct NvmlUtilization {
    gpu: c_uint,
    memory: c_uint,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SystemTelemetry {
    pub cpu_pct: Option<u8>,
    pub cpu_temp_c: Option<i32>,
    pub cpu_power_w: Option<f64>,
    pub gpu_pct: Option<u8>,
    pub gpu_temp_c: Option<i32>,
    pub gpu_power_w: Option<f64>,
    pub gpu_vendor: String,
    pub hmd_battery_pct: Option<u8>,
    pub hmd_charging: bool,
}

fn read_text(path: &Path) -> String {
    fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn read_i64_file(path: &Path) -> Option<i64> {
    read_text(path).parse::<i64>().ok()
}

pub fn detect_cpu_vendor() -> &'static str {
    let txt = read_text(Path::new("/proc/cpuinfo")).to_ascii_lowercase();
    if txt.contains("authenticamd") {
        "amd"
    } else if txt.contains("genuineintel") {
        "intel"
    } else {
        "unknown"
    }
}

/// Locate WiVRn's `libmonado_wivrn` shared library dynamically across local and system dirs.
pub fn find_monado_library() -> Option<PathBuf> {
    let home = home_dir();
    let dirs = [
        home.join(".local/lib/wivrn"),
        home.join(".local/lib64/wivrn"),
        PathBuf::from("/usr/local/lib/wivrn"),
        PathBuf::from("/usr/local/lib64/wivrn"),
        PathBuf::from("/usr/lib/wivrn"),
        PathBuf::from("/usr/lib64/wivrn"),
    ];
    for d in dirs {
        if !d.is_dir() {
            continue;
        }
        for exact in ["libmonado_wivrn.so.25", "libmonado_wivrn.so"] {
            let cand = d.join(exact);
            if cand.exists() {
                return Some(cand);
            }
        }
        if let Ok(rd) = fs::read_dir(&d) {
            let mut cands: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("libmonado_wivrn.so"))
                })
                .collect();
            cands.sort();
            if let Some(first) = cands.into_iter().next() {
                return Some(first);
            }
        }
    }
    None
}

fn find_hwmon_sensor(
    drivers: &[&str],
    file_prefix: &str,
    preferred_labels: &[&str],
) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir("/sys/class/hwmon")
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    dirs.sort();

    for hwmon_dir in dirs {
        let name = read_text(&hwmon_dir.join("name"));
        if !drivers.contains(&name.as_str()) {
            continue;
        }
        let mut entries: Vec<PathBuf> = fs::read_dir(&hwmon_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        entries.sort();

        for label_path in &entries {
            let fname = label_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if fname.starts_with(file_prefix) && fname.ends_with("_label") {
                let label = read_text(label_path).to_ascii_lowercase();
                if preferred_labels.iter().any(|k| label.contains(k)) {
                    let base = &fname[..fname.len() - 6];
                    for sfx in ["_input", "_average"] {
                        let cand = hwmon_dir.join(format!("{base}{sfx}"));
                        if cand.exists() {
                            return Some(cand);
                        }
                    }
                }
            }
        }

        for fallback in &entries {
            let fname = fallback
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if fname.starts_with(&format!("{file_prefix}1_"))
                && (fname.ends_with("_input") || fname.ends_with("_average"))
            {
                return Some(fallback.clone());
            }
        }
    }
    None
}

/// Track CPU load % (`/proc/stat`), temp (`coretemp`/`k10temp`/`zenpower`), and power (RAPL or AMD hwmon).
pub struct CPUMonitor {
    pub vendor: &'static str,
    prev_total: Option<u64>,
    prev_idle: Option<u64>,
    temp_path: Option<PathBuf>,
    hwmon_power_path: Option<PathBuf>,
    rapl_energy_path: PathBuf,
    rapl_max_range_path: PathBuf,
    rapl_max_range: Option<i64>,
    prev_uj: Option<i64>,
    prev_uj_time: Option<Instant>,
    pub rapl_denied: bool,
}

impl Default for CPUMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl CPUMonitor {
    pub fn new() -> Self {
        let rapl_dir = PathBuf::from("/sys/class/powercap/intel-rapl:0");
        let rapl_max_range_path = rapl_dir.join("max_energy_range_uj");
        let rapl_max_range = read_i64_file(&rapl_max_range_path);
        let mut this = Self {
            vendor: detect_cpu_vendor(),
            prev_total: None,
            prev_idle: None,
            temp_path: find_hwmon_sensor(
                &["coretemp", "k10temp", "zenpower", "zenergy"],
                "temp",
                &["package", "tctl", "tdie"],
            ),
            hwmon_power_path: find_hwmon_sensor(
                &["zenpower", "zenergy", "amd_energy", "fam15h_power"],
                "power",
                &["package", "core", "soc", "svi"],
            ),
            rapl_energy_path: rapl_dir.join("energy_uj"),
            rapl_max_range_path,
            rapl_max_range,
            prev_uj: None,
            prev_uj_time: None,
            rapl_denied: false,
        };
        let _ = this.sample_cpu_pct();
        let _ = this.sample_rapl_watts();
        this
    }

    fn sample_cpu_pct(&mut self) -> Option<u8> {
        let text = fs::read_to_string("/proc/stat").ok()?;
        let first_line = text.lines().next()?;
        let mut parts = first_line.split_whitespace();
        if parts.next()? != "cpu" {
            return None;
        }
        let nums: Vec<u64> = parts.filter_map(|p| p.parse::<u64>().ok()).collect();
        if nums.len() < 4 {
            return None;
        }
        let idle = nums[3] + nums.get(4).copied().unwrap_or(0);
        let total: u64 = nums.iter().sum();
        let (prev_t, prev_i) = match (self.prev_total, self.prev_idle) {
            (Some(pt), Some(pi)) => (pt, pi),
            _ => {
                self.prev_total = Some(total);
                self.prev_idle = Some(idle);
                return None;
            }
        };
        self.prev_total = Some(total);
        self.prev_idle = Some(idle);
        let dt_total = total.saturating_sub(prev_t);
        let dt_idle = idle.saturating_sub(prev_i);
        if dt_total == 0 {
            return None;
        }
        let pct = (100.0 * dt_total.saturating_sub(dt_idle) as f64 / dt_total as f64)
            .clamp(0.0, 100.0)
            .round() as u8;
        Some(pct)
    }

    fn sample_temp_c(&self) -> Option<i32> {
        let p = self.temp_path.as_ref()?;
        let milli = read_i64_file(p)?;
        if milli <= -100_000 {
            return None;
        }
        Some((milli as f64 / 1000.0).round() as i32)
    }

    fn sample_rapl_watts(&mut self) -> Option<f64> {
        if !self.rapl_energy_path.exists() {
            return None;
        }
        let curr_uj = match fs::read_to_string(&self.rapl_energy_path) {
            Ok(txt) => {
                if self.rapl_denied || self.rapl_max_range.is_none() {
                    self.rapl_max_range = read_i64_file(&self.rapl_max_range_path);
                }
                self.rapl_denied = false;
                txt.trim().parse::<i64>().ok()?
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                self.rapl_denied = true;
                self.prev_uj = None;
                self.prev_uj_time = None;
                return None;
            }
            Err(_) => return None,
        };

        let now = Instant::now();
        let (prev_uj, prev_t) = match (self.prev_uj, self.prev_uj_time) {
            (Some(u), Some(t)) => (u, t),
            _ => {
                self.prev_uj = Some(curr_uj);
                self.prev_uj_time = Some(now);
                return None;
            }
        };
        let dt = now.duration_since(prev_t).as_secs_f64();
        let mut duj = curr_uj - prev_uj;
        if duj < 0 {
            if let Some(max_r) = self.rapl_max_range {
                duj += max_r;
            }
        }
        self.prev_uj = Some(curr_uj);
        self.prev_uj_time = Some(now);
        if dt <= 0.05 || duj < 0 {
            return None;
        }
        let watts = (duj as f64 / 1_000_000.0) / dt;
        if watts <= 600.0 {
            Some((watts * 10.0).round() / 10.0)
        } else {
            None
        }
    }

    fn sample_hwmon_watts(&self) -> Option<f64> {
        let p = self.hwmon_power_path.as_ref()?;
        let uw = read_i64_file(p)?;
        if uw < 0 {
            return None;
        }
        let watts = uw as f64 / 1_000_000.0;
        if watts <= 600.0 {
            Some((watts * 10.0).round() / 10.0)
        } else {
            None
        }
    }

    pub fn read(&mut self) -> (Option<u8>, Option<i32>, Option<f64>) {
        let pwr = self
            .sample_rapl_watts()
            .or_else(|| self.sample_hwmon_watts());
        (self.sample_cpu_pct(), self.sample_temp_c(), pwr)
    }
}

/// Return sysfs device directory for the preferred AMD Radeon GPU (discrete over iGPU).
pub fn find_amd_gpu_sysfs() -> Option<PathBuf> {
    let mut candidates: Vec<(i64, PathBuf)> = Vec::new();
    let rd = fs::read_dir("/sys/class/drm").ok()?;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let dev = entry.path().join("device");
        if read_text(&dev.join("vendor")).to_ascii_lowercase() != "0x1002" {
            continue;
        }
        let has_busy = dev.join("gpu_busy_percent").exists();
        let has_hwmon = dev.join("hwmon").is_dir();
        if !has_busy && !has_hwmon {
            continue;
        }
        let vram = read_i64_file(&dev.join("mem_info_vram_total")).unwrap_or(0);
        candidates.push((vram, dev));
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.into_iter().next().map(|(_, p)| p)
}

/// Unified GPU monitor supporting NVIDIA (NVML via dlopen) and AMD Radeon (`amdgpu` DRM/hwmon).
pub struct GPUMonitor {
    index: u32,
    nvml_lib: Option<Library>,
    nvml_handle: *mut c_void,
    initialized: bool,
    nvml_unavailable: bool,
    last_nvml_retry: Option<Instant>,
    amd_dev: Option<PathBuf>,
    amd_temp_path: Option<PathBuf>,
    amd_power_path: Option<PathBuf>,
    pub vendor: &'static str,
}

unsafe impl Send for GPUMonitor {}

impl Default for GPUMonitor {
    fn default() -> Self {
        Self::new(0)
    }
}

impl GPUMonitor {
    const NVML_TEMPERATURE_GPU: c_int = 0;

    pub fn new(device_index: u32) -> Self {
        let mut this = Self {
            index: device_index,
            nvml_lib: None,
            nvml_handle: std::ptr::null_mut(),
            initialized: false,
            nvml_unavailable: false,
            last_nvml_retry: None,
            amd_dev: None,
            amd_temp_path: None,
            amd_power_path: None,
            vendor: "unknown",
        };
        if !this.try_init_nvml() && !this.init_amd() {
            this.detect_intel_fallback();
        }
        this
    }

    fn detect_intel_fallback(&mut self) {
        if let Ok(rd) = fs::read_dir("/sys/class/drm") {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !name.starts_with("card") || name.contains('-') {
                    continue;
                }
                let v = read_text(&entry.path().join("device/vendor")).to_ascii_lowercase();
                if v == "0x8086" {
                    self.vendor = "intel";
                    return;
                }
            }
        }
    }

    fn try_init_nvml(&mut self) -> bool {
        if self.initialized && !self.nvml_handle.is_null() {
            return true;
        }
        if self.nvml_unavailable {
            return false;
        }
        let now = Instant::now();
        if let Some(prev) = self.last_nvml_retry {
            if now.duration_since(prev).as_secs_f64() < 10.0 {
                return false;
            }
        }
        self.last_nvml_retry = Some(now);

        unsafe {
            if self.nvml_lib.is_none() {
                match Library::new("libnvidia-ml.so.1") {
                    Ok(lib) => self.nvml_lib = Some(lib),
                    Err(_) => {
                        self.nvml_unavailable = true;
                        return false;
                    }
                }
            }
            let lib = self.nvml_lib.as_ref().unwrap();
            let Ok(init_fn): Result<Symbol<unsafe extern "C" fn() -> c_int>, _> =
                lib.get(b"nvmlInit_v2\0")
            else {
                self.nvml_unavailable = true;
                return false;
            };
            if init_fn() != 0 {
                self.nvml_unavailable = true;
                return false;
            }
            let Ok(get_handle): Result<
                Symbol<unsafe extern "C" fn(c_uint, *mut *mut c_void) -> c_int>,
                _,
            > = lib.get(b"nvmlDeviceGetHandleByIndex_v2\0")
            else {
                self.nvml_unavailable = true;
                return false;
            };
            let mut handle: *mut c_void = std::ptr::null_mut();
            if get_handle(self.index, &mut handle) != 0 || handle.is_null() {
                if let Ok(shutdown) = lib.get::<unsafe extern "C" fn() -> c_int>(b"nvmlShutdown\0")
                {
                    let _ = shutdown();
                }
                self.nvml_unavailable = true;
                return false;
            }
            self.nvml_handle = handle;
            self.initialized = true;
            self.vendor = "nvidia";
            true
        }
    }

    fn init_amd(&mut self) -> bool {
        let Some(dev) = find_amd_gpu_sysfs() else {
            return false;
        };
        let hwmon_dir = fs::read_dir(dev.join("hwmon"))
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .min();
        if let Some(hm) = hwmon_dir {
            for idx in ["1", "2", "3"] {
                let label = read_text(&hm.join(format!("temp{idx}_label"))).to_ascii_lowercase();
                let cand = hm.join(format!("temp{idx}_input"));
                if cand.exists() && (label.contains("edge") || label.contains("junction") || idx == "1")
                {
                    self.amd_temp_path = Some(cand);
                    if label.contains("edge") {
                        break;
                    }
                }
            }
            for pfile in ["power1_average", "power1_input"] {
                let pcand = hm.join(pfile);
                if pcand.exists() {
                    self.amd_power_path = Some(pcand);
                    break;
                }
            }
        }
        self.amd_dev = Some(dev);
        self.vendor = "amd";
        true
    }

    pub fn read(&mut self) -> (Option<u8>, Option<i32>, Option<f64>) {
        if self.vendor == "nvidia" {
            if self.try_init_nvml() {
                return self.read_nvml();
            }
            return (None, None, None);
        }
        if self.amd_dev.is_some() || (self.vendor == "unknown" && self.init_amd()) {
            return self.read_amd();
        }
        (None, None, None)
    }

    fn read_nvml(&mut self) -> (Option<u8>, Option<i32>, Option<f64>) {
        let Some(lib) = self.nvml_lib.as_ref() else {
            return (None, None, None);
        };
        if self.nvml_handle.is_null() {
            return (None, None, None);
        }
        let mut gpu_pct = None;
        let mut temp_c = None;
        let mut power_w = None;

        unsafe {
            let rc_u = if let Ok(f) = lib.get::<unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> c_int>(
                b"nvmlDeviceGetUtilizationRates\0",
            ) {
                let mut util = NvmlUtilization::default();
                let rc = f(self.nvml_handle, &mut util);
                if rc == 0 {
                    gpu_pct = Some(util.gpu.min(100) as u8);
                }
                rc
            } else {
                -1
            };

            let rc_t = if let Ok(f) = lib.get::<unsafe extern "C" fn(*mut c_void, c_int, *mut c_uint) -> c_int>(
                b"nvmlDeviceGetTemperature\0",
            ) {
                let mut t: c_uint = 0;
                let rc = f(self.nvml_handle, Self::NVML_TEMPERATURE_GPU, &mut t);
                if rc == 0 {
                    temp_c = Some(t as i32);
                }
                rc
            } else {
                -1
            };

            let rc_p = if let Ok(f) = lib.get::<unsafe extern "C" fn(*mut c_void, *mut c_uint) -> c_int>(
                b"nvmlDeviceGetPowerUsage\0",
            ) {
                let mut mw: c_uint = 0;
                let rc = f(self.nvml_handle, &mut mw);
                if rc == 0 {
                    power_w = Some(((mw as f64 / 1000.0) * 10.0).round() / 10.0);
                }
                rc
            } else {
                -1
            };

            if rc_u != 0 && rc_t != 0 && rc_p != 0 {
                if let Ok(shutdown) = lib.get::<unsafe extern "C" fn() -> c_int>(b"nvmlShutdown\0")
                {
                    let _ = shutdown();
                }
                self.initialized = false;
                self.nvml_handle = std::ptr::null_mut();
            }
        }
        (gpu_pct, temp_c, power_w)
    }

    fn read_amd(&self) -> (Option<u8>, Option<i32>, Option<f64>) {
        let Some(dev) = self.amd_dev.as_ref() else {
            return (None, None, None);
        };
        let busy = read_i64_file(&dev.join("gpu_busy_percent")).map(|v| v.clamp(0, 100) as u8);
        let temp_c = self
            .amd_temp_path
            .as_ref()
            .and_then(|p| read_i64_file(p))
            .map(|m| (m as f64 / 1000.0).round() as i32);
        let power_w = self
            .amd_power_path
            .as_ref()
            .and_then(|p| read_i64_file(p))
            .map(|uw| ((uw as f64 / 1_000_000.0) * 10.0).round() / 10.0);
        (busy, temp_c, power_w)
    }

    pub fn close(&mut self) {
        if let Some(lib) = self.nvml_lib.as_ref() {
            if self.initialized {
                unsafe {
                    if let Ok(shutdown) =
                        lib.get::<unsafe extern "C" fn() -> c_int>(b"nvmlShutdown\0")
                    {
                        let _ = shutdown();
                    }
                }
            }
        }
        self.nvml_handle = std::ptr::null_mut();
        self.initialized = false;
    }
}

impl Drop for GPUMonitor {
    fn drop(&mut self) {
        self.close();
    }
}

/// Query live HMD battery status from WiVRn via `libmonado_wivrn` (with stale-socket detection).
pub struct HeadsetBatteryMonitor {
    lib: Option<Library>,
    root: *mut c_void,
    last_connect_try: Option<Instant>,
    socket_path: PathBuf,
    socket_ident: Option<(u64, i64)>,
}

unsafe impl Send for HeadsetBatteryMonitor {}

impl Default for HeadsetBatteryMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl HeadsetBatteryMonitor {
    pub fn new() -> Self {
        let mut this = Self {
            lib: None,
            root: std::ptr::null_mut(),
            last_connect_try: None,
            socket_path: xdg_runtime_dir().join("wivrn").join("comp_ipc"),
            socket_ident: None,
        };
        this.load_lib();
        this
    }

    fn load_lib(&mut self) {
        let mut candidates: Vec<String> = Vec::new();
        if let Some(found) = find_monado_library() {
            candidates.push(found.to_string_lossy().to_string());
        }
        candidates.push("libmonado.so".to_string());

        for path in candidates {
            if path.starts_with('/') && !Path::new(&path).exists() {
                continue;
            }
            if let Ok(lib) = unsafe { Library::new(&path) } {
                let has_syms = unsafe {
                    lib.get::<unsafe extern "C" fn(*mut *mut c_void) -> c_int>(b"mnd_root_create\0")
                        .is_ok()
                        && lib
                            .get::<unsafe extern "C" fn(*mut *mut c_void)>(b"mnd_root_destroy\0")
                            .is_ok()
                };
                if has_syms {
                    self.lib = Some(lib);
                    return;
                }
            }
        }
    }

    fn stat_socket(&self) -> Option<(u64, i64)> {
        let md = fs::metadata(&self.socket_path).ok()?;
        Some((md.ino(), md.mtime_nsec()))
    }

    fn ensure_connected(&mut self) -> bool {
        if self.lib.is_none() {
            return false;
        }
        let ident = self.stat_socket();
        if !self.root.is_null() {
            if ident.is_some() && ident == self.socket_ident {
                return true;
            }
            self.close();
        }
        let Some(ident) = ident else {
            return false;
        };
        let now = Instant::now();
        if let Some(prev) = self.last_connect_try {
            if now.duration_since(prev).as_secs_f64() < 5.0 {
                return false;
            }
        }
        self.last_connect_try = Some(now);
        let lib = self.lib.as_ref().unwrap();
        let mut root: *mut c_void = std::ptr::null_mut();
        let ok = unsafe {
            if let Ok(f) = lib
                .get::<unsafe extern "C" fn(*mut *mut c_void) -> c_int>(b"mnd_root_create\0")
            {
                f(&mut root) == 0 && !root.is_null()
            } else {
                false
            }
        };
        if ok {
            self.root = root;
            self.socket_ident = Some(ident);
            true
        } else {
            false
        }
    }

    fn read_dev_battery(&self, index: u32) -> Option<(u8, bool)> {
        let lib = self.lib.as_ref()?;
        if self.root.is_null() {
            return None;
        }
        unsafe {
            let f = lib.get::<unsafe extern "C" fn(
                *mut c_void,
                u32,
                *mut bool,
                *mut bool,
                *mut f32,
            ) -> c_int>(b"mnd_root_get_device_battery_status\0")
            .ok()?;
            let mut present = false;
            let mut charging = false;
            let mut charge = 0.0f32;
            let rc = f(self.root, index, &mut present, &mut charging, &mut charge);
            if rc != 0 || !present {
                return None;
            }
            let val = charge as f64;
            let pct = if (0.0..=1.0).contains(&val) {
                (val * 100.0).round() as i32
            } else if val > 1.0 && val <= 100.0 {
                val.round() as i32
            } else {
                return None;
            };
            Some((pct.clamp(0, 100) as u8, charging))
        }
    }

    pub fn read(&mut self) -> Option<(u8, bool)> {
        if !self.ensure_connected() {
            return None;
        }
        let lib = self.lib.as_ref()?;

        unsafe {
            if let Ok(get_role) = lib.get::<unsafe extern "C" fn(
                *mut c_void,
                *const c_char,
                *mut i32,
            ) -> c_int>(b"mnd_root_get_device_from_role\0")
            {
                let mut head_idx: i32 = -1;
                if get_role(self.root, c"head".as_ptr(), &mut head_idx) == 0 && head_idx >= 0 {
                    if let Some(res) = self.read_dev_battery(head_idx as u32) {
                        return Some(res);
                    }
                }
            }

            let mut count: u32 = 0;
            let rc_cnt = if let Ok(get_cnt) = lib
                .get::<unsafe extern "C" fn(*mut c_void, *mut u32) -> c_int>(
                    b"mnd_root_get_device_count\0",
                ) {
                get_cnt(self.root, &mut count)
            } else {
                -1
            };
            if rc_cnt != 0 {
                self.close();
                return None;
            }

            let get_str = lib
                .get::<unsafe extern "C" fn(*mut c_void, u32, i32, *mut *const c_char) -> c_int>(
                    b"mnd_root_get_device_info_string\0",
                )
                .ok();
            for idx in 0..count {
                let mut name = String::new();
                if let Some(ref f) = get_str {
                    let mut ptr: *const c_char = std::ptr::null();
                    if f(self.root, idx, 0, &mut ptr) == 0 && !ptr.is_null() {
                        name = CStr::from_ptr(ptr)
                            .to_string_lossy()
                            .to_ascii_lowercase();
                    }
                }
                if name.contains("controller") || name.contains("hand") {
                    continue;
                }
                if let Some(res) = self.read_dev_battery(idx) {
                    return Some(res);
                }
            }
        }
        None
    }

    pub fn close(&mut self) {
        if let Some(lib) = self.lib.as_ref() {
            if !self.root.is_null() {
                unsafe {
                    if let Ok(destroy) =
                        lib.get::<unsafe extern "C" fn(*mut *mut c_void)>(b"mnd_root_destroy\0")
                    {
                        destroy(&mut self.root);
                    }
                }
            }
        }
        self.root = std::ptr::null_mut();
        self.socket_ident = None;
    }
}

impl Drop for HeadsetBatteryMonitor {
    fn drop(&mut self) {
        self.close();
    }
}

/// Unified collector for Intel/AMD CPU, NVIDIA/AMD GPU, and WiVRn headset battery.
pub struct TelemetryCollector {
    pub cpu: CPUMonitor,
    pub gpu: GPUMonitor,
    pub hmd: HeadsetBatteryMonitor,
}

impl Default for TelemetryCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl TelemetryCollector {
    pub fn new() -> Self {
        Self {
            cpu: CPUMonitor::new(),
            gpu: GPUMonitor::new(0),
            hmd: HeadsetBatteryMonitor::new(),
        }
    }

    pub fn rapl_denied(&self) -> bool {
        self.cpu.rapl_denied
    }

    pub fn gpu_vendor(&self) -> &'static str {
        self.gpu.vendor
    }

    pub fn sample(&mut self) -> SystemTelemetry {
        let (cpu_pct, cpu_temp_c, cpu_power_w) = self.cpu.read();
        let (gpu_pct, gpu_temp_c, gpu_power_w) = self.gpu.read();
        let hmd = self.hmd.read();
        SystemTelemetry {
            cpu_pct,
            cpu_temp_c,
            cpu_power_w,
            gpu_pct,
            gpu_temp_c,
            gpu_power_w,
            gpu_vendor: self.gpu.vendor.to_string(),
            hmd_battery_pct: hmd.map(|(p, _)| p),
            hmd_charging: hmd.map(|(_, c)| c).unwrap_or(false),
        }
    }

    pub fn close(&mut self) {
        self.gpu.close();
        self.hmd.close();
    }
}

fn format_hw_line(
    label: &str,
    pct: Option<u8>,
    watts: Option<f64>,
    temp_c: Option<i32>,
    compact: bool,
) -> String {
    let sep = if compact { " " } else { " \u{00b7} " };
    let head = match pct {
        Some(p) if compact => format!("{label}{p}%"),
        Some(p) => format!("{label} {p}%"),
        None => format!("{label} --"),
    };
    let mut parts = vec![head];
    if let Some(w) = watts {
        parts.push(format!("{}W", w.round() as i64));
    }
    if let Some(t) = temp_c {
        if compact {
            parts.push(format!("{t}\u{00b0}"));
        } else {
            parts.push(format!("{t}\u{00b0}C"));
        }
    }
    parts.join(sep)
}

#[derive(Debug, Clone, Copy)]
pub struct ChatboxFormatOptions<'a> {
    pub show_hr: bool,
    pub show_hmd: bool,
    pub show_cpu: bool,
    pub show_gpu: bool,
    pub custom_note: &'a str,
    pub compact: bool,
}

impl Default for ChatboxFormatOptions<'static> {
    fn default() -> Self {
        Self {
            show_hr: true,
            show_hmd: true,
            show_cpu: true,
            show_gpu: true,
            custom_note: "",
            compact: false,
        }
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

/// Format VRChat Chatbox text (<= 144 chars, <= 9 lines, BMP glyphs only).
pub fn format_vrchat_chatbox(
    bpm: Option<u16>,
    stats: Option<&SystemTelemetry>,
    opts: ChatboxFormatOptions<'_>,
) -> String {
    let mut metric_lines: Vec<String> = Vec::new();
    let mut top_parts: Vec<String> = Vec::new();

    if opts.show_hr {
        let valid_bpm = bpm.filter(|&b| b > 0);
        if opts.compact {
            top_parts.push(match valid_bpm {
                Some(b) => format!("\u{2665}{b}"),
                None => "\u{2665}--".into(),
            });
        } else {
            top_parts.push(match valid_bpm {
                Some(b) => format!("\u{2665} {b} BPM"),
                None => "\u{2665} --".into(),
            });
        }
    }

    if opts.show_hmd {
        if let Some(s) = stats {
            if let Some(pct) = s.hmd_battery_pct {
                let chg = if s.hmd_charging { "+" } else { "" };
                if opts.compact {
                    top_parts.push(format!("VR{pct}%{chg}"));
                } else {
                    top_parts.push(format!("VR {pct}%{chg}"));
                }
            } else {
                top_parts.push(if opts.compact { "VR--" } else { "VR --" }.into());
            }
        } else {
            top_parts.push(if opts.compact { "VR--" } else { "VR --" }.into());
        }
    }

    if opts.compact {
        let mut hw_inline = Vec::new();
        if let Some(s) = stats {
            if opts.show_cpu {
                hw_inline.push(format_hw_line("CPU", s.cpu_pct, s.cpu_power_w, s.cpu_temp_c, true));
            }
            if opts.show_gpu {
                hw_inline.push(format_hw_line("GPU", s.gpu_pct, s.gpu_power_w, s.gpu_temp_c, true));
            }
        }
        if !top_parts.is_empty() {
            metric_lines.push(top_parts.join(" "));
        }
        if !hw_inline.is_empty() {
            metric_lines.push(hw_inline.join(" | "));
        }
    } else {
        if !top_parts.is_empty() {
            metric_lines.push(top_parts.join("  |  "));
        }
        if let Some(s) = stats {
            if opts.show_cpu {
                metric_lines.push(format_hw_line("CPU", s.cpu_pct, s.cpu_power_w, s.cpu_temp_c, false));
            }
            if opts.show_gpu {
                metric_lines.push(format_hw_line("GPU", s.gpu_pct, s.gpu_power_w, s.gpu_temp_c, false));
            }
        }
    }

    let clean_note: String = opts
        .custom_note
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .chars()
        .filter(|&ch| ch == '\n' || (ch as u32) >= 32)
        .collect();
    let max_note_lines = 9usize.saturating_sub(metric_lines.len());
    let note_lines: Vec<&str> = clean_note
        .lines()
        .filter(|ln| !ln.trim().is_empty())
        .take(max_note_lines)
        .collect();

    let metrics_text = metric_lines.join("\n");
    if note_lines.is_empty() {
        return truncate_chars(&metrics_text, 144);
    }

    let mut note_text = note_lines.join("\n");
    if metrics_text.is_empty() {
        return truncate_chars(&note_text, 144);
    }

    let metrics_len = metrics_text.chars().count();
    let budget = 144isize - metrics_len as isize - 1;
    if budget <= 0 {
        return truncate_chars(&metrics_text, 144);
    }
    let budget = budget as usize;
    if note_text.chars().count() > budget {
        if budget > 1 {
            let trimmed: String = note_text.chars().take(budget - 1).collect();
            note_text = format!("{}\u{2026}", trimmed.trim_end());
        } else {
            note_text = truncate_chars(&note_text, budget);
        }
    }
    truncate_chars(&format!("{note_text}\n{metrics_text}"), 144)
}
