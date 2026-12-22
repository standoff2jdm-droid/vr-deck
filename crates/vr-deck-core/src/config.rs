//! Configuration persistence, validation, sanitization, and XDG login autostart for VR Deck.

use crate::paths::{
    atomic_write_text, autostart_file, config_file, home_dir, is_executable, is_isolated_config,
    legacy_hr_osc_dir, legacy_miband7_file, legacy_pulsoid_file, which,
};
use anyhow::Result;
use miband7_ble_hr::{miband7_config_file, save_miband7_config};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const HR_SOURCES: &[&str] = &["none", "ble_hr", "miband7", "pulsoid", "http", "fake"];
pub const BUILD_MODES: &[&str] = &["patched", "stock"];
pub const VRCX_MODES: &[&str] = &["skip", "aur", "build_src", "appimage"];
pub const SLIMEVR_MODES: &[&str] = &["skip", "appimage", "flatpak", "aur"];
pub const LANGUAGES: &[&str] = &["auto", "ru", "en"];
pub const THEME_MODES: &[&str] = &["auto", "dark", "light"];
pub const PERF_PROFILES: &[&str] = &["max_fps", "balanced", "quality", "custom"];
pub const WIVRN_CODECS: &[&str] = &["auto", "hevc", "h264", "av1"];
pub const NVENC_PRESETS: &[&str] = &["P1", "P2", "P3", "P4", "P5", "P6", "P7"];
pub const NVENC_MULTIPASS_MODES: &[&str] = &["0", "1", "2"];
pub const MIRROR_CROPS: &[&str] = &["widescreen", "square", "full"];
pub const MIRROR_EYES: &[&str] = &["left", "right"];
pub const MIRROR_CODECS: &[&str] = &["h265", "h264"];

fn mac_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?:[0-9A-F]{2}:){5}[0-9A-F]{2}$").unwrap())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppConfig {
    pub language: String,
    pub theme_mode: String,
    pub hr_source: String,
    pub vrchat_host: String,
    pub vrchat_port: u16,
    pub http_bind: String,
    pub http_port: u16,
    pub ble_hr_mac: String,
    pub miband7_mac: String,
    pub miband7_auth_key: String,
    pub pulsoid_token: String,
    pub osc_interval_sec: f64,
    pub hr_timeout_sec: f64,

    pub enable_params: bool,
    pub enable_chatbox: bool,
    pub enable_stats: bool,
    pub ble_debug: bool,
    pub chatbox_compact: bool,
    pub chatbox_show_hr: bool,
    pub chatbox_show_hmd: bool,
    pub chatbox_show_cpu: bool,
    pub chatbox_show_gpu: bool,
    pub chatbox_custom_note: String,

    pub auto_start_wayvr: bool,
    pub auto_start_osc: bool,
    pub auto_start_slimevr: bool,
    pub auto_launch_game: bool,
    pub auto_launch_game_id: String,
    pub audio_auto_switch: bool,
    pub per_game_vr_isolation: bool,
    pub steam_launch_cmd: String,
    pub companion_cmd: String,
    pub slimevr_cmd: String,

    pub wayvr_bin: String,
    pub wivrn_build_mode: String,
    pub wayvr_build_mode: String,
    pub vrcx_mode: String,
    pub slimevr_mode: String,

    // VR Performance & WiVRn Encoder Auto-Tuning
    pub perf_profile: String,
    pub wivrn_codec: String,
    pub wivrn_bit_depth: u8,
    pub wivrn_nvenc_preset: String,
    pub wivrn_nvenc_multipass: String,
    pub wivrn_nvenc_aq: bool,
    pub wivrn_parallel_encode: bool,
    pub vr_disable_steam_overlay: bool,
    pub vr_use_ntsync: bool,
    pub vr_enable_nvapi: bool,
    pub vr_shader_cache: bool,
    pub vr_disable_vblank: bool,
    pub vr_use_gamemode: bool,
    pub vr_auto_power_profile: bool,

    // Standalone Headset Mirroring (ADB + scrcpy -> OBS window + audio)
    pub headset_wifi_ip: String,
    pub mirror_crop: String,
    pub mirror_eye: String,
    pub mirror_fps: u16,
    pub mirror_bitrate_mbps: u16,
    pub mirror_codec: String,
    pub mirror_audio: bool,
    pub mirror_angle: i32,
    pub mirror_no_control: bool,

    pub minimize_to_tray: bool,
    pub start_minimized: bool,
    pub onboarding_completed: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            language: "auto".into(),
            theme_mode: "auto".into(),
            hr_source: "miband7".into(),
            vrchat_host: "127.0.0.1".into(),
            vrchat_port: 9000,
            http_bind: "127.0.0.1".into(),
            http_port: 8787,
            ble_hr_mac: String::new(),
            miband7_mac: String::new(),
            miband7_auth_key: String::new(),
            pulsoid_token: String::new(),
            osc_interval_sec: 3.0,
            hr_timeout_sec: 15.0,

            enable_params: true,
            enable_chatbox: true,
            enable_stats: true,
            ble_debug: false,
            chatbox_compact: false,
            chatbox_show_hr: true,
            chatbox_show_hmd: true,
            chatbox_show_cpu: true,
            chatbox_show_gpu: true,
            chatbox_custom_note: String::new(),

            auto_start_wayvr: true,
            auto_start_osc: true,
            auto_start_slimevr: false,
            auto_launch_game: false,
            auto_launch_game_id: String::new(),
            audio_auto_switch: true,
            per_game_vr_isolation: true,
            steam_launch_cmd: String::new(),
            companion_cmd: String::new(),
            slimevr_cmd: String::new(),

            wayvr_bin: "~/.local/bin/wayvr".into(),
            wivrn_build_mode: "patched".into(),
            wayvr_build_mode: "patched".into(),
            vrcx_mode: "skip".into(),
            slimevr_mode: "skip".into(),

            perf_profile: "max_fps".into(),
            wivrn_codec: "hevc".into(),
            wivrn_bit_depth: 8,
            wivrn_nvenc_preset: "P1".into(),
            wivrn_nvenc_multipass: "0".into(),
            wivrn_nvenc_aq: false,
            wivrn_parallel_encode: true,
            vr_disable_steam_overlay: true,
            vr_use_ntsync: true,
            vr_enable_nvapi: true,
            vr_shader_cache: true,
            vr_disable_vblank: true,
            vr_use_gamemode: false,
            vr_auto_power_profile: true,

            headset_wifi_ip: String::new(),
            mirror_crop: "widescreen".into(),
            mirror_eye: "left".into(),
            mirror_fps: 60,
            mirror_bitrate_mbps: 16,
            mirror_codec: "h265".into(),
            mirror_audio: true,
            mirror_angle: 0,
            mirror_no_control: true,

            minimize_to_tray: true,
            start_minimized: false,
            onboarding_completed: false,
        }
    }
}

pub fn normalize_hex_key(raw: &str) -> String {
    let cleaned = raw.trim().to_ascii_lowercase();
    let cleaned = cleaned.strip_prefix("0x").unwrap_or(&cleaned);
    cleaned
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect()
}

pub fn normalize_mac(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_uppercase();
    let value = trimmed.replace('-', ":");
    if mac_regex().is_match(&value) {
        value
    } else {
        trimmed
    }
}

pub fn is_valid_mac(raw: &str) -> bool {
    mac_regex().is_match(&normalize_mac(raw))
}

pub fn sanitize_config(cfg: &mut AppConfig) {
    if !LANGUAGES.contains(&cfg.language.as_str()) {
        cfg.language = "auto".into();
    }
    if !THEME_MODES.contains(&cfg.theme_mode.as_str()) {
        cfg.theme_mode = "auto".into();
    }
    if !HR_SOURCES.contains(&cfg.hr_source.as_str()) {
        cfg.hr_source = "miband7".into();
    }
    if !BUILD_MODES.contains(&cfg.wivrn_build_mode.as_str()) {
        cfg.wivrn_build_mode = "patched".into();
    }
    if !BUILD_MODES.contains(&cfg.wayvr_build_mode.as_str()) {
        cfg.wayvr_build_mode = "patched".into();
    }
    if !VRCX_MODES.contains(&cfg.vrcx_mode.as_str()) {
        cfg.vrcx_mode = "skip".into();
    }
    if !SLIMEVR_MODES.contains(&cfg.slimevr_mode.as_str()) {
        cfg.slimevr_mode = "skip".into();
    }
    if !PERF_PROFILES.contains(&cfg.perf_profile.as_str()) {
        cfg.perf_profile = "max_fps".into();
    }
    if !WIVRN_CODECS.contains(&cfg.wivrn_codec.as_str()) {
        cfg.wivrn_codec = "hevc".into();
    }
    cfg.wivrn_bit_depth = if cfg.wivrn_bit_depth >= 10 { 10 } else { 8 };

    cfg.wivrn_nvenc_preset = cfg.wivrn_nvenc_preset.trim().to_ascii_uppercase();
    if !NVENC_PRESETS.contains(&cfg.wivrn_nvenc_preset.as_str()) {
        cfg.wivrn_nvenc_preset = "P1".into();
    }
    if !NVENC_MULTIPASS_MODES.contains(&cfg.wivrn_nvenc_multipass.as_str()) {
        cfg.wivrn_nvenc_multipass = "0".into();
    }

    cfg.headset_wifi_ip = cfg.headset_wifi_ip.trim().to_string();
    if !MIRROR_CROPS.contains(&cfg.mirror_crop.as_str()) {
        cfg.mirror_crop = "widescreen".into();
    }
    if !MIRROR_EYES.contains(&cfg.mirror_eye.as_str()) {
        cfg.mirror_eye = "left".into();
    }
    if !MIRROR_CODECS.contains(&cfg.mirror_codec.as_str()) {
        cfg.mirror_codec = "h265".into();
    }
    cfg.mirror_fps = cfg.mirror_fps.clamp(24, 120);
    cfg.mirror_bitrate_mbps = cfg.mirror_bitrate_mbps.clamp(4, 50);
    cfg.mirror_angle = cfg.mirror_angle.clamp(-30, 30);

    let host = cfg.vrchat_host.trim().to_string();
    cfg.vrchat_host = if host.is_empty() {
        "127.0.0.1".into()
    } else {
        host
    };
    let bind = cfg.http_bind.trim().to_string();
    cfg.http_bind = if bind.is_empty() {
        "127.0.0.1".into()
    } else {
        bind
    };
    if cfg.vrchat_port == 0 {
        cfg.vrchat_port = 9000;
    }
    cfg.http_port = cfg.http_port.clamp(1024, 65535);

    if !cfg.osc_interval_sec.is_finite() {
        cfg.osc_interval_sec = 3.0;
    }
    cfg.osc_interval_sec = cfg.osc_interval_sec.clamp(1.5, 60.0);

    if !cfg.hr_timeout_sec.is_finite() {
        cfg.hr_timeout_sec = 15.0;
    }
    cfg.hr_timeout_sec = cfg.hr_timeout_sec.clamp(3.0, 120.0);

    cfg.ble_hr_mac = normalize_mac(&cfg.ble_hr_mac);
    cfg.miband7_mac = normalize_mac(&cfg.miband7_mac);
    cfg.miband7_auth_key = normalize_hex_key(&cfg.miband7_auth_key);
    if cfg.miband7_auth_key.len() != 32 {
        cfg.miband7_auth_key.clear();
    }

    cfg.pulsoid_token = cfg.pulsoid_token.trim().to_string();
    let note: String = cfg
        .chatbox_custom_note
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|&ch| ch == '\n' || (ch as u32) >= 32)
        .take(200)
        .collect();
    cfg.chatbox_custom_note = note;

    cfg.auto_launch_game_id = cfg.auto_launch_game_id.trim().to_string();
    cfg.steam_launch_cmd = cfg.steam_launch_cmd.trim().to_string();
    cfg.companion_cmd = cfg.companion_cmd.trim().to_string();
    cfg.slimevr_cmd = cfg.slimevr_cmd.trim().to_string();
    let wayvr = cfg.wayvr_bin.trim().to_string();
    cfg.wayvr_bin = if wayvr.is_empty() {
        "~/.local/bin/wayvr".into()
    } else {
        wayvr
    };
}

fn read_json_object(
    path: &Path,
    backup_corrupt: bool,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    if !path.is_file() {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(serde_json::Value::Object(map)) => Some(map),
        Ok(_) => None,
        Err(_) => {
            if backup_corrupt {
                let mut corrupt_name = path.as_os_str().to_os_string();
                corrupt_name.push(".corrupt");
                let _ = fs::copy(path, PathBuf::from(corrupt_name));
            }
            None
        }
    }
}

fn json_as_bool(v: &serde_json::Value) -> Option<bool> {
    match v {
        serde_json::Value::Bool(b) => Some(*b),
        serde_json::Value::Number(n) => n.as_f64().map(|f| f.is_finite() && f != 0.0),
        serde_json::Value::String(s) => {
            let low = s.trim().to_ascii_lowercase();
            Some(matches!(low.as_str(), "1" | "true" | "yes" | "on" | "да"))
        }
        _ => None,
    }
}

fn apply_raw_json_tolerant(cfg: &mut AppConfig, raw: &serde_json::Map<String, serde_json::Value>) {
    // First try clean serde merge for matching types, then fallback per-field for hand-edited configs.
    if let Ok(parsed) = serde_json::from_value::<AppConfig>(serde_json::Value::Object(raw.clone()))
    {
        *cfg = parsed;
        return;
    }

    let get_str = |k: &str| -> Option<String> {
        raw.get(k).map(|v| match v {
            serde_json::Value::Null => String::new(),
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        })
    };
    let get_u16 = |k: &str| -> Option<u16> {
        raw.get(k).and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
                .map(|n| n.clamp(0, u16::MAX as i64) as u16)
        })
    };
    let get_i32 = |k: &str| -> Option<i32> {
        raw.get(k).and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
                .map(|n| n.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
        })
    };
    let get_f64 = |k: &str| -> Option<f64> {
        raw.get(k).and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
    };
    let get_bool = |k: &str| -> Option<bool> { raw.get(k).and_then(json_as_bool) };

    if let Some(v) = get_str("language") { cfg.language = v; }
    if let Some(v) = get_str("theme_mode") { cfg.theme_mode = v; }
    if let Some(v) = get_str("hr_source") { cfg.hr_source = v; }
    if let Some(v) = get_str("vrchat_host") { cfg.vrchat_host = v; }
    if let Some(v) = get_u16("vrchat_port") { cfg.vrchat_port = v; }
    if let Some(v) = get_str("http_bind") { cfg.http_bind = v; }
    if let Some(v) = get_u16("http_port") { cfg.http_port = v; }
    if let Some(v) = get_str("ble_hr_mac") { cfg.ble_hr_mac = v; }
    if let Some(v) = get_str("miband7_mac") { cfg.miband7_mac = v; }
    if let Some(v) = get_str("miband7_auth_key") { cfg.miband7_auth_key = v; }
    if let Some(v) = get_str("pulsoid_token") { cfg.pulsoid_token = v; }
    if let Some(v) = get_f64("osc_interval_sec") { cfg.osc_interval_sec = v; }
    if let Some(v) = get_f64("hr_timeout_sec") { cfg.hr_timeout_sec = v; }
    if let Some(v) = get_bool("enable_params") { cfg.enable_params = v; }
    if let Some(v) = get_bool("enable_chatbox") { cfg.enable_chatbox = v; }
    if let Some(v) = get_bool("enable_stats") { cfg.enable_stats = v; }
    if let Some(v) = get_bool("ble_debug") { cfg.ble_debug = v; }
    if let Some(v) = get_bool("chatbox_compact") { cfg.chatbox_compact = v; }
    if let Some(v) = get_bool("chatbox_show_hr") { cfg.chatbox_show_hr = v; }
    if let Some(v) = get_bool("chatbox_show_hmd") { cfg.chatbox_show_hmd = v; }
    if let Some(v) = get_bool("chatbox_show_cpu") { cfg.chatbox_show_cpu = v; }
    if let Some(v) = get_bool("chatbox_show_gpu") { cfg.chatbox_show_gpu = v; }
    if let Some(v) = get_str("chatbox_custom_note") { cfg.chatbox_custom_note = v; }
    if let Some(v) = get_bool("auto_start_wayvr") { cfg.auto_start_wayvr = v; }
    if let Some(v) = get_bool("auto_start_osc") { cfg.auto_start_osc = v; }
    if let Some(v) = get_bool("auto_start_slimevr") { cfg.auto_start_slimevr = v; }
    if let Some(v) = get_bool("auto_launch_game") { cfg.auto_launch_game = v; }
    if let Some(v) = get_str("auto_launch_game_id") { cfg.auto_launch_game_id = v; }
    if let Some(v) = get_bool("audio_auto_switch") { cfg.audio_auto_switch = v; }
    if let Some(v) = get_bool("per_game_vr_isolation") { cfg.per_game_vr_isolation = v; }
    if let Some(v) = get_str("steam_launch_cmd") { cfg.steam_launch_cmd = v; }
    if let Some(v) = get_str("companion_cmd") { cfg.companion_cmd = v; }
    if let Some(v) = get_str("slimevr_cmd") { cfg.slimevr_cmd = v; }
    if let Some(v) = get_str("wayvr_bin") { cfg.wayvr_bin = v; }
    if let Some(v) = get_str("wivrn_build_mode") { cfg.wivrn_build_mode = v; }
    if let Some(v) = get_str("wayvr_build_mode") { cfg.wayvr_build_mode = v; }
    if let Some(v) = get_str("vrcx_mode") { cfg.vrcx_mode = v; }
    if let Some(v) = get_str("slimevr_mode") { cfg.slimevr_mode = v; }
    if let Some(v) = get_str("perf_profile") { cfg.perf_profile = v; }
    if let Some(v) = get_str("wivrn_codec") { cfg.wivrn_codec = v; }
    if let Some(v) = get_u16("wivrn_bit_depth") { cfg.wivrn_bit_depth = v.min(255) as u8; }
    if let Some(v) = get_str("wivrn_nvenc_preset") { cfg.wivrn_nvenc_preset = v; }
    if let Some(v) = get_str("wivrn_nvenc_multipass") { cfg.wivrn_nvenc_multipass = v; }
    if let Some(v) = get_bool("wivrn_nvenc_aq") { cfg.wivrn_nvenc_aq = v; }
    if let Some(v) = get_bool("wivrn_parallel_encode") { cfg.wivrn_parallel_encode = v; }
    if let Some(v) = get_bool("vr_disable_steam_overlay") { cfg.vr_disable_steam_overlay = v; }
    if let Some(v) = get_bool("vr_use_ntsync") { cfg.vr_use_ntsync = v; }
    if let Some(v) = get_bool("vr_enable_nvapi") { cfg.vr_enable_nvapi = v; }
    if let Some(v) = get_bool("vr_shader_cache") { cfg.vr_shader_cache = v; }
    if let Some(v) = get_bool("vr_disable_vblank") { cfg.vr_disable_vblank = v; }
    if let Some(v) = get_bool("vr_use_gamemode") { cfg.vr_use_gamemode = v; }
    if let Some(v) = get_bool("vr_auto_power_profile") { cfg.vr_auto_power_profile = v; }
    if let Some(v) = get_str("headset_wifi_ip") { cfg.headset_wifi_ip = v; }
    if let Some(v) = get_str("mirror_crop") { cfg.mirror_crop = v; }
    if let Some(v) = get_str("mirror_eye") { cfg.mirror_eye = v; }
    if let Some(v) = get_u16("mirror_fps") { cfg.mirror_fps = v; }
    if let Some(v) = get_u16("mirror_bitrate_mbps") { cfg.mirror_bitrate_mbps = v; }
    if let Some(v) = get_str("mirror_codec") { cfg.mirror_codec = v; }
    if let Some(v) = get_bool("mirror_audio") { cfg.mirror_audio = v; }
    if let Some(v) = get_i32("mirror_angle") { cfg.mirror_angle = v; }
    if let Some(v) = get_bool("mirror_no_control") { cfg.mirror_no_control = v; }
    if let Some(v) = get_bool("minimize_to_tray") { cfg.minimize_to_tray = v; }
    if let Some(v) = get_bool("start_minimized") { cfg.start_minimized = v; }
    if let Some(v) = get_bool("onboarding_completed") { cfg.onboarding_completed = v; }
}

/// Load `config.json` from the active config dir (or custom path), migrating legacy hr-osc settings when non-isolated.
pub fn load_config(path: Option<&Path>) -> AppConfig {
    let default_path = config_file();
    let target = path.unwrap_or(&default_path);
    let is_default = path.is_none() || target == default_path;

    let raw = read_json_object(target, is_default);
    let mut cfg = AppConfig::default();
    if let Some(ref map) = raw {
        apply_raw_json_tolerant(&mut cfg, map);
    }

    if is_default && !is_isolated_config() {
        let has_raw = raw.is_some();
        let has_key = raw.as_ref().is_some_and(|m| m.contains_key("miband7_auth_key"));
        let has_mac = raw.as_ref().is_some_and(|m| m.contains_key("miband7_mac"));
        if (!has_raw || !has_key || !has_mac)
            && (cfg.miband7_auth_key.is_empty() || cfg.miband7_mac.is_empty())
        {
            for cand in [miband7_config_file(), legacy_miband7_file()] {
                if let Some(legacy) = read_json_object(&cand, false) {
                    if cfg.miband7_mac.is_empty() {
                        if let Some(m) = legacy.get("mac").and_then(|v| v.as_str()) {
                            cfg.miband7_mac = normalize_mac(m);
                        }
                    }
                    if cfg.miband7_auth_key.is_empty() {
                        if let Some(k) = legacy.get("auth_key").and_then(|v| v.as_str()) {
                            cfg.miband7_auth_key = normalize_hex_key(k);
                        }
                    }
                    if !cfg.miband7_auth_key.is_empty() && !cfg.miband7_mac.is_empty() {
                        break;
                    }
                }
            }
        }

        let has_pul = raw.as_ref().is_some_and(|m| m.contains_key("pulsoid_token"));
        if (!has_raw || !has_pul) && cfg.pulsoid_token.is_empty() {
            let pul_file = legacy_pulsoid_file();
            if pul_file.is_file() {
                if let Ok(tok) = fs::read_to_string(&pul_file) {
                    cfg.pulsoid_token = tok.trim().to_string();
                }
            }
        }
    }

    if is_default && raw.is_none() {
        if cfg.companion_cmd.is_empty() {
            let mut vrcx_candidates = vec![
                PathBuf::from("/usr/bin/vrcx-0"),
                home_dir().join(".local").join("bin").join("vrcx-0"),
            ];
            for dl in [home_dir().join("Загрузки"), home_dir().join("Downloads")] {
                if let Ok(entries) = fs::read_dir(&dl) {
                    let mut apps: Vec<PathBuf> = entries
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| {
                            p.file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(|n| n.starts_with("VRCX-0") && n.ends_with(".AppImage"))
                        })
                        .collect();
                    apps.sort();
                    vrcx_candidates.extend(apps);
                }
            }
            for cand in vrcx_candidates {
                if is_executable(&cand) {
                    cfg.companion_cmd = cand.to_string_lossy().to_string();
                    cfg.vrcx_mode = "appimage".into();
                    break;
                }
            }
        }

        if cfg.slimevr_cmd.is_empty() {
            for cand in [
                home_dir().join(".local").join("bin").join("slimevr"),
                PathBuf::from("/usr/bin/slimevr"),
                PathBuf::from("/opt/slimevr/slimevr"),
            ] {
                if is_executable(&cand) {
                    cfg.slimevr_cmd = cand.to_string_lossy().to_string();
                    cfg.slimevr_mode = "appimage".into();
                    break;
                }
            }
        }
    }

    sanitize_config(&mut cfg);
    cfg
}

/// Atomically persist vr-deck config (`0600`) and sync miband7-ble-hr CLI config when non-isolated.
pub fn save_config(cfg: &mut AppConfig, path: Option<&Path>) -> Result<()> {
    sanitize_config(cfg);
    let default_path = config_file();
    let target = path.unwrap_or(&default_path);
    let is_default = path.is_none() || target == default_path;

    let payload_text = format!("{}\n", serde_json::to_string_pretty(cfg)?);
    atomic_write_text(target, &payload_text, 0o600, Some(0o700))?;

    if is_default && !is_isolated_config() && !cfg.miband7_auth_key.is_empty() {
        let mac_opt = if cfg.miband7_mac.is_empty() {
            None
        } else {
            Some(cfg.miband7_mac.as_str())
        };
        let _ = save_miband7_config(&cfg.miband7_auth_key, mac_opt);

        let legacy_dir = legacy_hr_osc_dir();
        if legacy_dir.exists() {
            let mut payload = serde_json::Map::new();
            payload.insert(
                "auth_key".into(),
                serde_json::Value::String(normalize_hex_key(&cfg.miband7_auth_key)),
            );
            if !cfg.miband7_mac.is_empty() {
                payload.insert(
                    "mac".into(),
                    serde_json::Value::String(normalize_mac(&cfg.miband7_mac)),
                );
            }
            if let Ok(txt) = serde_json::to_string_pretty(&payload) {
                let _ = atomic_write_text(
                    &legacy_miband7_file(),
                    &format!("{txt}\n"),
                    0o600,
                    Some(0o700),
                );
            }
        }
    }
    Ok(())
}

pub fn autostart_enabled() -> bool {
    autostart_file().is_file()
}

pub fn quote_desktop_exec_arg(arg: &str) -> String {
    let special = " \t\n\"'\\><~|&;$*?#()`";
    if !arg.chars().any(|c| special.contains(c)) {
        return arg.to_string();
    }
    let escaped = arg
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$")
        .replace('`', "\\`");
    format!("\"{escaped}\"")
}

pub fn set_autostart(enabled: bool, exe: Option<&Path>) -> (bool, String) {
    let path = autostart_file();
    if !enabled {
        return match fs::remove_file(&path) {
            Ok(()) => (true, "Autostart disabled.".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (true, "Autostart is already disabled.".into())
            }
            Err(e) => (false, format!("Cannot remove {}: {e}", path.display())),
        };
    }

    let bin_path = exe
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
        .or_else(|| which("vr-deck"))
        .unwrap_or_else(|| home_dir().join(".local").join("bin").join("vr-deck"));

    if !is_executable(&bin_path) {
        return (
            false,
            format!(
                "vr-deck executable not found or not executable ({})",
                bin_path.display()
            ),
        );
    }

    let exec_path = quote_desktop_exec_arg(&bin_path.to_string_lossy());
    let content = [
        "[Desktop Entry]",
        "Type=Application",
        "Version=1.0",
        "Name=VR Deck (Rust)",
        "Comment=Start VR Deck in the system tray",
        &format!("Exec={exec_path} --minimized"),
        "Icon=vr-deck",
        "Terminal=false",
        "X-GNOME-Autostart-enabled=true",
        "Categories=Game;Utility;System;",
        "",
    ]
    .join("\n");

    match atomic_write_text(&path, &content, 0o644, None) {
        Ok(()) => (true, "Autostart enabled (starts in the tray).".into()),
        Err(e) => (false, format!("Cannot write {}: {e}", path.display())),
    }
}
