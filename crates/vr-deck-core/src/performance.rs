//! Automatic VR performance tuning: WiVRn encoder, CAP_SYS_NICE, Proton VR env vars, and laptop power profile.

use crate::config::AppConfig;
use crate::paths::{atomic_write_text, which, wivrn_config_file, xdg_config_home};
use crate::preflight::{detect_gpu_vendor, resolve_bin};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const MANAGED_PERF_ENV_KEYS: &[&str] = &[
    "LD_PRELOAD",
    "PROTON_USE_NTSYNC",
    "PROTON_ENABLE_NVAPI",
    "__GL_SHADER_DISK_CACHE",
    "__GL_SHADER_DISK_CACHE_SKIP_CLEANUP",
    "__GL_SYNC_TO_VBLANK",
    "MESA_SHADER_CACHE_MAX_SIZE",
    "RADV_PERFTEST",
];

pub const MANAGED_PERF_WRAPPERS: &[&str] = &["gamemoderun"];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PerfSnapshot {
    pub gpu_vendor: String,
    pub gpu_name: String,
    pub ntsync_available: bool,
    pub cap_sys_nice_ok: bool,
    pub wivrn_server_path: String,
    pub gamemode_available: bool,
    pub power_profile: String,
    pub power_profiles_available: bool,
    pub env_d_configured: bool,
}

/// Systemd user `environment.d` drop-in so WiVRn inherits NVENC/parallel perf vars even from app menus.
pub fn wivrn_env_d_file() -> PathBuf {
    xdg_config_home()
        .join("environment.d")
        .join("60-vr-deck-wivrn.conf")
}

/// Apply a curated VR performance preset onto `cfg` in place.
pub fn apply_perf_profile_preset(cfg: &mut AppConfig, profile: &str) {
    match profile {
        "max_fps" => {
            cfg.perf_profile = "max_fps".into();
            cfg.wivrn_codec = "hevc".into();
            cfg.wivrn_bit_depth = 8;
            cfg.wivrn_nvenc_preset = "P1".into();
            cfg.wivrn_nvenc_multipass = "0".into();
            cfg.wivrn_nvenc_aq = false;
            cfg.wivrn_parallel_encode = true;
            cfg.vr_disable_steam_overlay = true;
            cfg.vr_use_ntsync = true;
            cfg.vr_enable_nvapi = true;
            cfg.vr_shader_cache = true;
            cfg.vr_disable_vblank = true;
            cfg.vr_auto_power_profile = true;
        }
        "balanced" => {
            cfg.perf_profile = "balanced".into();
            cfg.wivrn_codec = "hevc".into();
            cfg.wivrn_bit_depth = 10;
            cfg.wivrn_nvenc_preset = "P2".into();
            cfg.wivrn_nvenc_multipass = "0".into();
            cfg.wivrn_nvenc_aq = false;
            cfg.wivrn_parallel_encode = true;
            cfg.vr_disable_steam_overlay = true;
            cfg.vr_use_ntsync = true;
            cfg.vr_enable_nvapi = true;
            cfg.vr_shader_cache = true;
            cfg.vr_disable_vblank = true;
            cfg.vr_auto_power_profile = true;
        }
        "quality" => {
            cfg.perf_profile = "quality".into();
            cfg.wivrn_codec = "hevc".into();
            cfg.wivrn_bit_depth = 10;
            cfg.wivrn_nvenc_preset = "P4".into();
            cfg.wivrn_nvenc_multipass = "1".into();
            cfg.wivrn_nvenc_aq = true;
            cfg.wivrn_parallel_encode = true;
            cfg.vr_disable_steam_overlay = true;
            cfg.vr_use_ntsync = true;
            cfg.vr_enable_nvapi = true;
            cfg.vr_shader_cache = true;
            cfg.vr_disable_vblank = true;
            cfg.vr_auto_power_profile = true;
        }
        _ => {
            cfg.perf_profile = "custom".into();
        }
    }
}

/// Environment variables applied to `wivrn-dashboard` / `wivrn-server` for low-latency VR streaming.
pub fn build_wivrn_server_env(
    cfg: &AppConfig,
    gpu_vendor: Option<&str>,
) -> BTreeMap<String, String> {
    let vendor = gpu_vendor
        .map(|s| s.to_string())
        .unwrap_or_else(|| detect_gpu_vendor().to_string());
    let mut env = BTreeMap::new();
    env.insert(
        "WIVRN_PARALLEL_ENCODE".into(),
        if cfg.wivrn_parallel_encode { "1" } else { "0" }.into(),
    );
    if vendor == "nvidia" {
        env.insert("WIVRN_NVENC_PRESET".into(), cfg.wivrn_nvenc_preset.clone());
        env.insert(
            "WIVRN_NVENC_MULTIPASS".into(),
            cfg.wivrn_nvenc_multipass.clone(),
        );
        env.insert(
            "WIVRN_NVENC_AQ".into(),
            if cfg.wivrn_nvenc_aq { "1" } else { "0" }.into(),
        );
        if cfg.vr_disable_vblank {
            env.insert("__GL_SYNC_TO_VBLANK".into(), "0".into());
        }
    }
    env
}

/// Per-game Proton / Vulkan / GPU performance env vars applied ONLY to configured VR games.
pub fn build_vr_game_perf_env(
    cfg: &AppConfig,
    gpu_vendor: Option<&str>,
) -> BTreeMap<String, String> {
    let vendor = gpu_vendor
        .map(|s| s.to_string())
        .unwrap_or_else(|| detect_gpu_vendor().to_string());
    let mut env = BTreeMap::new();

    if cfg.vr_disable_steam_overlay {
        env.insert("LD_PRELOAD".into(), String::new());
    }
    if cfg.vr_use_ntsync && Path::new("/dev/ntsync").exists() {
        env.insert("PROTON_USE_NTSYNC".into(), "1".into());
    }
    match vendor.as_str() {
        "nvidia" => {
            if cfg.vr_enable_nvapi {
                env.insert("PROTON_ENABLE_NVAPI".into(), "1".into());
            }
            if cfg.vr_shader_cache {
                env.insert("__GL_SHADER_DISK_CACHE".into(), "1".into());
                env.insert("__GL_SHADER_DISK_CACHE_SKIP_CLEANUP".into(), "1".into());
            }
            if cfg.vr_disable_vblank {
                env.insert("__GL_SYNC_TO_VBLANK".into(), "0".into());
            }
        }
        "amd" => {
            if cfg.vr_shader_cache {
                env.insert("MESA_SHADER_CACHE_MAX_SIZE".into(), "12G".into());
                env.insert("RADV_PERFTEST".into(), "gpl".into());
            }
        }
        "intel" => {
            if cfg.vr_shader_cache {
                env.insert("MESA_SHADER_CACHE_MAX_SIZE".into(), "12G".into());
            }
        }
        _ => {}
    }
    env
}

/// Optional command wrappers (e.g. `gamemoderun`) placed right before `%command%` for VR games.
pub fn build_vr_game_perf_wrappers(cfg: &AppConfig) -> Vec<String> {
    if cfg.vr_use_gamemode && which("gamemoderun").is_some() {
        vec!["gamemoderun".into()]
    } else {
        Vec::new()
    }
}

/// Write optimal encoder/codec/bit-depth to `~/.config/wivrn/config.json` and export NVENC/parallel env vars.
pub fn apply_wivrn_performance_config(cfg: &AppConfig) -> (bool, String) {
    let vendor = detect_gpu_vendor();
    let enc_name = if vendor == "amd" || vendor == "intel" {
        "vaapi"
    } else {
        "nvenc"
    };

    let wivrn_cfg = wivrn_config_file();
    let mut data: serde_json::Map<String, serde_json::Value> = serde_json::json!({
        "debug-gui": false,
        "hid-forwarding": false,
        "lh-stick-deadzone": 0.0,
        "use-steamvr-lh": false,
    })
    .as_object()
    .unwrap()
    .clone();

    if wivrn_cfg.is_file() {
        match fs::read_to_string(&wivrn_cfg)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        {
            Some(serde_json::Value::Object(map)) => data = map,
            _ => {
                return (false, format!("Invalid {}", wivrn_cfg.display()));
            }
        }
    }

    if cfg.wivrn_codec == "auto" {
        data.insert("encoder".into(), serde_json::Value::String(enc_name.into()));
        data.remove("bit-depth");
    } else {
        data.insert(
            "encoder".into(),
            serde_json::json!({
                "encoder": enc_name,
                "codec": cfg.wivrn_codec,
            }),
        );
        data.insert(
            "bit-depth".into(),
            serde_json::Value::from(if cfg.wivrn_bit_depth >= 10 { 10 } else { 8 }),
        );
    }

    if cfg.per_game_vr_isolation {
        data.insert("openvr-compat-path".into(), serde_json::Value::Null);
    }

    let serialized = match serde_json::to_string_pretty(&data) {
        Ok(s) => format!("{s}\n"),
        Err(e) => return (false, format!("Cannot serialize wivrn config: {e}")),
    };
    if let Err(e) = atomic_write_text(&wivrn_cfg, &serialized, 0o644, None) {
        return (false, format!("Cannot write {}: {e}", wivrn_cfg.display()));
    }

    let env_vars = build_wivrn_server_env(cfg, Some(vendor));
    let mut env_lines =
        vec!["# Auto-generated by VR Deck — WiVRn low-latency encoder settings".to_string()];
    for (k, v) in &env_vars {
        env_lines.push(format!("{k}={v}"));
    }
    env_lines.push(String::new());
    let _ = atomic_write_text(&wivrn_env_d_file(), &env_lines.join("\n"), 0o644, None);

    if which("systemctl").is_some() && !env_vars.is_empty() {
        let mut cmd = Command::new("systemctl");
        cmd.args(["--user", "set-environment"]);
        for (k, v) in &env_vars {
            cmd.arg(format!("{k}={v}"));
        }
        let _ = cmd
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    let codec_lbl = if cfg.wivrn_codec != "auto" {
        cfg.wivrn_codec.to_ascii_uppercase()
    } else {
        "AUTO".into()
    };
    let bits_lbl = if cfg.wivrn_codec != "auto" {
        format!(" {}-bit", cfg.wivrn_bit_depth)
    } else {
        String::new()
    };
    let extra = if vendor == "nvidia" {
        format!(" · {}", cfg.wivrn_nvenc_preset)
    } else {
        String::new()
    };
    (
        true,
        format!("WiVRn perf applied ({enc_name}/{codec_lbl}{bits_lbl}{extra})"),
    )
}

/// Return `(true, path)` if `wivrn-server` has `cap_sys_nice` for real-time Vulkan/compositor priority.
pub fn has_wivrn_cap_sys_nice() -> (bool, String) {
    let Some(srv) = resolve_bin("wivrn-server") else {
        return (false, String::new());
    };
    if which("getcap").is_none() {
        return (false, srv);
    }
    let ok = Command::new("getcap")
        .arg(&srv)
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .to_ascii_lowercase()
                .contains("cap_sys_nice")
        })
        .unwrap_or(false);
    (ok, srv)
}

/// Grant `cap_sys_nice=eip` to `wivrn-server` via `pkexec`.
pub fn grant_wivrn_cap_sys_nice(log_cb: Option<&dyn Fn(&str)>) -> (bool, String) {
    let (ok_now, srv) = has_wivrn_cap_sys_nice();
    if srv.is_empty() {
        return (false, "wivrn-server binary not found".into());
    }
    if ok_now {
        return (true, format!("cap_sys_nice already granted on {srv}"));
    }
    let setcap = which("setcap")
        .map(|p| p.to_string_lossy().to_string())
        .or_else(|| {
            if Path::new("/usr/sbin/setcap").exists() {
                Some("/usr/sbin/setcap".into())
            } else if Path::new("/usr/bin/setcap").exists() {
                Some("/usr/bin/setcap".into())
            } else {
                None
            }
        });
    let Some(setcap) = setcap else {
        return (false, "setcap tool not found (install libcap)".into());
    };
    if which("pkexec").is_none() {
        return (
            false,
            format!("pkexec not found; run: sudo {setcap} cap_sys_nice=eip {srv}"),
        );
    }
    if let Some(cb) = log_cb {
        cb(&format!("[perf] granting cap_sys_nice=eip to {srv}..."));
    }
    match Command::new("pkexec")
        .args([&setcap, "cap_sys_nice=eip", &srv])
        .output()
    {
        Ok(out) if out.status.success() => (
            true,
            format!("Granted cap_sys_nice=eip to {srv} (real-time VR frame pacing enabled)"),
        ),
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let msg = if err.is_empty() {
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            } else {
                err
            };
            (
                false,
                format!(
                    "Could not set cap_sys_nice: {}",
                    if msg.is_empty() {
                        format!("exit {:?}", out.status.code())
                    } else {
                        msg
                    }
                ),
            )
        }
        Err(e) => (false, format!("pkexec setcap failed: {e}")),
    }
}

pub fn get_current_power_profile() -> String {
    if which("powerprofilesctl").is_none() {
        return String::new();
    }
    Command::new("powerprofilesctl")
        .arg("get")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

pub fn set_power_profile(profile: &str) -> (bool, String) {
    if which("powerprofilesctl").is_none() {
        return (false, "powerprofilesctl unavailable".into());
    }
    match Command::new("powerprofilesctl")
        .args(["set", profile])
        .output()
    {
        Ok(o) if o.status.success() => (true, format!("Power profile -> {profile}")),
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            (
                false,
                if err.is_empty() {
                    format!("exit {:?}", o.status.code())
                } else {
                    err
                },
            )
        }
        Err(e) => (false, e.to_string()),
    }
}

/// Automatically switches system power profile to `'performance'` while VR headset is active.
#[derive(Debug, Default)]
pub struct PowerProfileGuard {
    saved_profile: Option<String>,
    active: bool,
}

impl PowerProfileGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn tick(&mut self, headset_connected: bool) -> Option<String> {
        which("powerprofilesctl")?;
        if headset_connected && !self.active {
            let cur = get_current_power_profile();
            if !cur.is_empty() && cur != "performance" {
                let (ok, msg) = set_power_profile("performance");
                if ok {
                    self.saved_profile = Some(cur.clone());
                    self.active = true;
                    return Some(format!("{msg} (saved {cur})"));
                }
            } else {
                self.active = true;
            }
        } else if !headset_connected && self.active {
            self.active = false;
            if let Some(prev) = self.saved_profile.take() {
                let (ok, msg) = set_power_profile(&prev);
                if ok {
                    return Some(msg);
                }
            }
        }
        None
    }
}

fn detect_gpu_name(vendor: &str) -> String {
    if vendor == "nvidia" && which("nvidia-smi").is_some() {
        if let Ok(out) = Command::new("nvidia-smi")
            .args(["--query-gpu=name", "--format=csv,noheader"])
            .output()
        {
            if out.status.success() {
                if let Some(line) = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                {
                    return line.to_string();
                }
            }
        }
    }
    if which("lspci").is_some() {
        if let Ok(out) = Command::new("lspci").output() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let low = line.to_ascii_lowercase();
                if low.contains("vga compatible controller") || low.contains("3d controller") {
                    if let Some((_, rest)) = line.split_once(": ") {
                        return rest.trim().to_string();
                    }
                }
            }
        }
    }
    vendor.to_ascii_uppercase()
}

pub fn probe_performance_snapshot(_cfg: &AppConfig) -> PerfSnapshot {
    let vendor = detect_gpu_vendor();
    let (cap_ok, srv_path) = has_wivrn_cap_sys_nice();
    let pp = get_current_power_profile();
    PerfSnapshot {
        gpu_vendor: vendor.to_string(),
        gpu_name: detect_gpu_name(vendor),
        ntsync_available: Path::new("/dev/ntsync").exists(),
        cap_sys_nice_ok: cap_ok,
        wivrn_server_path: srv_path,
        gamemode_available: which("gamemoderun").is_some(),
        power_profile: pp,
        power_profiles_available: which("powerprofilesctl").is_some(),
        env_d_configured: wivrn_env_d_file().is_file(),
    }
}
