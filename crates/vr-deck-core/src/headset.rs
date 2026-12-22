//! Standalone VR headset discovery (ADB USB / ADB Wi-Fi / WiVRn) and scrcpy OBS mirroring with audio.

use crate::config::AppConfig;
use crate::paths::{home_dir, is_executable, wivrn_config_file, xdg_data_home};
use crate::preflight::resolve_bin;
use crate::telemetry::HeadsetBatteryMonitor;
use flate2::read::GzDecoder;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Component, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tar::Archive;

fn ipv4_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(?:\d{1,3}\.){3}\d{1,3}\b").unwrap())
}

fn wm_size_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(\d{3,4})\s*x\s*(\d{3,4})").unwrap())
}

const HEADSET_CATALOG: &[(&[&str], &str, &str, i32)] = &[
    (&["quest 3s", "panther"], "quest3s", "Meta Quest 3S", 0),
    (&["quest 3", "eureka"], "quest3", "Meta Quest 3", 20),
    (&["quest pro", "seacliff"], "questpro", "Meta Quest Pro", 0),
    (&["quest 2", "hollywood", "monterey"], "quest2", "Meta Quest 2", 0),
    (&["pico 4 ultra", "pico 4", "phoenix", "a8110", "a9210"], "pico4", "PICO 4", 0),
    (&["pico neo", "pico"], "pico4", "PICO Headset", 0),
    (&["focus", "vive"], "generic", "HTC VIVE Focus", 0),
    (&["quest", "oculus", "meta"], "quest2", "Meta Quest", 0),
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HeadsetInfo {
    pub connected: bool,
    pub adb_connected: bool,
    pub wivrn_connected: bool,
    pub needs_auth: bool,
    pub adb_serial: String,
    /// "usb" | "wifi" | "wivrn" | "offline"
    pub connection_type: String,
    pub usb_and_wifi: bool,
    /// "quest3" | "quest3s" | "quest2" | "questpro" | "pico4" | "generic"
    pub model_key: String,
    pub display_name: String,
    pub known_name: String,
    pub battery_pct: Option<u8>,
    pub charging: bool,
    pub storage_free_gb: Option<f64>,
    pub storage_total_gb: Option<f64>,
    pub wifi_ip: String,
    pub android_version: String,
    pub resolution: (u32, u32),
    pub default_angle: i32,
    pub adb_available: bool,
    pub scrcpy_available: bool,
}

/// Map Android/WiVRn model strings to `(model_key, friendly_display_name, default_tilt_angle)`.
pub fn classify_headset_model(raw_model: &str, raw_device: &str) -> (String, String, i32) {
    let hay = format!("{raw_model} {raw_device}")
        .trim()
        .to_ascii_lowercase();
    for &(needles, key, pretty, angle) in HEADSET_CATALOG {
        if needles.iter().any(|n| hay.contains(n)) {
            return (key.into(), pretty.into(), angle);
        }
    }
    let clean = if !raw_model.trim().is_empty() {
        raw_model.trim()
    } else {
        raw_device.trim()
    };
    (
        "generic".into(),
        if clean.is_empty() {
            "VR Headset".into()
        } else {
            clean.into()
        },
        0,
    )
}

pub fn scrcpy_install_dir() -> PathBuf {
    xdg_data_home().join("vr-deck").join("scrcpy")
}

pub fn find_adb_bin() -> Option<String> {
    if let Some(found) = resolve_bin("adb") {
        return Some(found);
    }
    let candidates = [
        scrcpy_install_dir().join("adb"),
        home_dir().join(".local/bin/adb"),
        home_dir().join(".local/share/platform-tools/adb"),
        PathBuf::from("/usr/bin/adb"),
    ];
    for c in candidates {
        if is_executable(&c) {
            return Some(c.to_string_lossy().to_string());
        }
    }
    None
}

pub fn find_scrcpy_bin() -> Option<String> {
    let local_bin = scrcpy_install_dir().join("scrcpy");
    if is_executable(&local_bin) {
        return Some(local_bin.to_string_lossy().to_string());
    }
    if let Some(found) = resolve_bin("scrcpy") {
        return Some(found);
    }
    for c in [
        home_dir().join(".local/bin/scrcpy"),
        PathBuf::from("/usr/bin/scrcpy"),
    ] {
        if is_executable(&c) {
            return Some(c.to_string_lossy().to_string());
        }
    }
    None
}

/// Read the last paired headset name from `~/.config/wivrn/known_keys.json`.
pub fn read_known_wivrn_headset_name() -> String {
    let keys_path = wivrn_config_file()
        .parent()
        .map(|p| p.join("known_keys.json"))
        .unwrap_or_default();
    if !keys_path.is_file() {
        return String::new();
    }
    let Ok(text) = fs::read_to_string(&keys_path) else {
        return String::new();
    };
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str(&text) else {
        return String::new();
    };
    let mut dicts: Vec<&serde_json::Map<String, serde_json::Value>> = items
        .iter()
        .filter_map(|v| v.as_object())
        .collect();
    dicts.sort_by(|a, b| {
        let la = a
            .get("last_connection")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let lb = b
            .get("last_connection")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        lb.cmp(la)
    });
    dicts
        .first()
        .and_then(|m| m.get("name"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn run_adb(adb_bin: &str, args: &[&str], serial: &str) -> (i32, String) {
    let mut cmd = Command::new(adb_bin);
    if !serial.is_empty() {
        cmd.args(["-s", serial]);
    }
    cmd.args(args);
    match cmd.output() {
        Ok(o) => {
            let stdout = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
            let text = if !stdout.is_empty() { stdout } else { stderr };
            (o.status.code().unwrap_or(-1), text)
        }
        Err(e) => (-1, e.to_string()),
    }
}

pub fn parse_adb_devices(output: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for line in output.lines() {
        let s = line.trim();
        if s.is_empty() || s.starts_with("List of devices") || s.starts_with('*') {
            continue;
        }
        let mut parts = s.splitn(3, char::is_whitespace);
        let serial = parts.next().unwrap_or("").trim();
        let rest = s[serial.len()..].trim_start();
        let mut rest_parts = rest.splitn(2, char::is_whitespace);
        let state = rest_parts.next().unwrap_or("").trim();
        let details = rest_parts.next().unwrap_or("").trim();
        if !serial.is_empty() && !state.is_empty() {
            out.push((serial.to_string(), state.to_string(), details.to_string()));
        }
    }
    out
}

pub fn parse_dumpsys_battery(text: &str) -> (Option<u8>, bool) {
    let mut pct = None;
    let mut charging = false;
    for line in text.lines() {
        let low = line.trim().to_ascii_lowercase();
        if let Some(rest) = low.strip_prefix("level:") {
            if let Ok(v) = rest.trim().parse::<i32>() {
                pct = Some(v.clamp(0, 100) as u8);
            }
        } else if low.starts_with("ac powered:")
            || low.starts_with("usb powered:")
            || low.starts_with("wireless powered:")
        {
            if low.contains("true") {
                charging = true;
            }
        } else if let Some(rest) = low.strip_prefix("status:") {
            if rest.trim() == "2" {
                charging = true;
            }
        }
    }
    (pct, charging)
}

pub fn parse_df_sdcard(text: &str) -> (Option<f64>, Option<f64>) {
    for line in text.lines().rev() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 4 {
            if let (Ok(total_kb), Ok(avail_kb)) =
                (parts[1].parse::<u64>(), parts[3].parse::<u64>())
            {
                if total_kb > 0 {
                    let free_gb = ((avail_kb as f64 / (1024.0 * 1024.0)) * 10.0).round() / 10.0;
                    let total_gb = ((total_kb as f64 / (1024.0 * 1024.0)) * 10.0).round() / 10.0;
                    return (Some(free_gb), Some(total_gb));
                }
            }
        }
    }
    (None, None)
}

pub fn parse_headset_ip(text: &str) -> String {
    for line in text.lines() {
        if let Some((_, after)) = line.split_once("src ") {
            if let Some(m) = ipv4_re().find(after) {
                let ip = m.as_str();
                if !ip.starts_with("127.") {
                    return ip.to_string();
                }
            }
        }
    }
    for m in ipv4_re().find_iter(text) {
        let ip = m.as_str();
        if !ip.starts_with("127.") && !ip.starts_with("0.") {
            return ip.to_string();
        }
    }
    String::new()
}

pub fn parse_wm_size(text: &str) -> (u32, u32) {
    let mut last = (0u32, 0u32);
    for caps in wm_size_re().captures_iter(text) {
        if let (Ok(w), Ok(h)) = (caps[1].parse::<u32>(), caps[2].parse::<u32>()) {
            if w > 0 && h > 0 {
                last = (w, h);
            }
        }
    }
    last
}

/// Inspect connected headset over ADB (USB or Wi-Fi) with graceful WiVRn fallback.
pub fn probe_headset(
    last_wifi_ip: &str,
    wivrn_connected: bool,
    auto_reconnect_wifi: bool,
) -> HeadsetInfo {
    let adb_bin = find_adb_bin();
    let scrcpy_bin = find_scrcpy_bin();
    let known = read_known_wivrn_headset_name();
    let (k_key, k_pretty, k_angle) = if !known.is_empty() {
        classify_headset_model(&known, "")
    } else {
        ("generic".into(), String::new(), 0)
    };

    let mut info = HeadsetInfo {
        wivrn_connected,
        connection_type: "offline".into(),
        known_name: if !k_pretty.is_empty() {
            k_pretty.clone()
        } else {
            known.clone()
        },
        model_key: k_key,
        display_name: if !k_pretty.is_empty() {
            k_pretty
        } else if !known.is_empty() {
            known
        } else {
            "VR Headset".into()
        },
        default_angle: k_angle,
        wifi_ip: last_wifi_ip.trim().to_string(),
        adb_available: adb_bin.is_some(),
        scrcpy_available: scrcpy_bin.is_some(),
        ..Default::default()
    };

    if let Some(ref adb) = adb_bin {
        let (mut rc, mut out) = run_adb(adb, &["devices", "-l"], "");
        let mut devices = if rc == 0 {
            parse_adb_devices(&out)
        } else {
            Vec::new()
        };
        let mut online: Vec<(String, String, String)> = devices
            .iter()
            .filter(|d| d.1 == "device")
            .cloned()
            .collect();

        if auto_reconnect_wifi && online.is_empty() && !info.wifi_ip.is_empty() {
            let target = if info.wifi_ip.contains(':') {
                info.wifi_ip.clone()
            } else {
                format!("{}:5555", info.wifi_ip)
            };
            let (rc_c, out_c) = run_adb(adb, &["connect", &target], "");
            let low_c = out_c.to_ascii_lowercase();
            if rc_c == 0 && (low_c.contains("connected to") || low_c.contains("already connected")) {
                let (rc2, out2) = run_adb(adb, &["devices", "-l"], "");
                rc = rc2;
                out = out2;
                devices = if rc == 0 {
                    parse_adb_devices(&out)
                } else {
                    Vec::new()
                };
                online = devices
                    .iter()
                    .filter(|d| d.1 == "device")
                    .cloned()
                    .collect();
            }
        }

        if rc == 0 {
            let unauth: Vec<&(String, String, String)> =
                devices.iter().filter(|d| d.1 == "unauthorized").collect();
            let usb_devs: Vec<&(String, String, String)> =
                online.iter().filter(|d| !d.0.contains(':')).collect();
            let wifi_devs: Vec<&(String, String, String)> =
                online.iter().filter(|d| d.0.contains(':')).collect();
            let chosen = usb_devs
                .first()
                .copied()
                .or_else(|| wifi_devs.first().copied());

            if let Some((serial, _, _)) = chosen {
                let is_wifi = serial.contains(':');
                info.connected = true;
                info.adb_connected = true;
                info.adb_serial = serial.clone();
                info.usb_and_wifi = !usb_devs.is_empty() && !wifi_devs.is_empty();
                info.connection_type = if is_wifi { "wifi" } else { "usb" }.into();
                if let Some(wf) = wifi_devs.first() {
                    info.wifi_ip = wf.0.split(':').next().unwrap_or("").to_string();
                } else if is_wifi {
                    info.wifi_ip = serial.split(':').next().unwrap_or("").to_string();
                }

                let batch_cmd = "echo __MODEL__=$(getprop ro.product.model); \
                    echo __DEV__=$(getprop ro.product.device); \
                    echo __VER__=$(getprop ro.build.version.release); \
                    echo __WM__=$(wm size 2>/dev/null | tail -n 1); \
                    echo __IP__=$(ip route show dev wlan0 2>/dev/null || ip route 2>/dev/null | head -n 3); \
                    echo __BAT__; dumpsys battery 2>/dev/null; \
                    echo __DF__; df -k /sdcard 2>/dev/null";
                let (rc_b, out_b) = run_adb(adb, &["shell", batch_cmd], serial);
                if rc_b == 0 && !out_b.is_empty() {
                    let mut raw_model = String::new();
                    let mut raw_dev = String::new();
                    let mut bat_lines = Vec::new();
                    let mut df_lines = Vec::new();
                    let mut section = "";
                    for ln in out_b.lines() {
                        if let Some(v) = ln.strip_prefix("__MODEL__=") {
                            raw_model = v.trim().to_string();
                        } else if let Some(v) = ln.strip_prefix("__DEV__=") {
                            raw_dev = v.trim().to_string();
                        } else if let Some(v) = ln.strip_prefix("__VER__=") {
                            info.android_version = v.trim().to_string();
                        } else if let Some(v) = ln.strip_prefix("__WM__=") {
                            info.resolution = parse_wm_size(v);
                        } else if let Some(v) = ln.strip_prefix("__IP__=") {
                            let ip = parse_headset_ip(v);
                            if !ip.is_empty() {
                                info.wifi_ip = ip;
                            }
                        } else if ln.trim() == "__BAT__" {
                            section = "bat";
                        } else if ln.trim() == "__DF__" {
                            section = "df";
                        } else if section == "bat" {
                            bat_lines.push(ln);
                        } else if section == "df" {
                            df_lines.push(ln);
                        }
                    }
                    let (m_key, m_pretty, m_angle) = classify_headset_model(&raw_model, &raw_dev);
                    info.model_key = m_key;
                    info.display_name = m_pretty;
                    info.default_angle = m_angle;
                    let (pct, chg) = parse_dumpsys_battery(&bat_lines.join("\n"));
                    info.battery_pct = pct;
                    info.charging = chg;
                    let (free_gb, total_gb) = parse_df_sdcard(&df_lines.join("\n"));
                    info.storage_free_gb = free_gb;
                    info.storage_total_gb = total_gb;
                }
                return info;
            }
            if let Some(u) = unauth.first() {
                info.needs_auth = true;
                info.adb_serial = u.0.clone();
                info.connection_type = if u.0.contains(':') { "wifi" } else { "usb" }.into();
            }
        }
    }

    if wivrn_connected {
        info.connected = true;
        info.connection_type = "wivrn".into();
        let mut mon = HeadsetBatteryMonitor::new();
        if let Some((pct, chg)) = mon.read() {
            info.battery_pct = Some(pct);
            info.charging = chg;
        }
    }
    info
}

/// Switch a USB-connected VR headset to ADB over Wi-Fi (port 5555) so USB cable can be unplugged.
pub fn enable_wireless_adb(serial: &str) -> (bool, String, String) {
    let Some(adb_bin) = find_adb_bin() else {
        return (
            false,
            "ADB не найден (установите android-tools или нажмите «Установить scrcpy»).".into(),
            String::new(),
        );
    };

    let (rc, out) = run_adb(&adb_bin, &["devices", "-l"], "");
    let devices = if rc == 0 {
        parse_adb_devices(&out)
    } else {
        Vec::new()
    };

    let mut usb_serial = if !serial.is_empty()
        && !serial.contains(':')
        && devices.iter().any(|(s, st, _)| s == serial && st == "device")
    {
        serial.to_string()
    } else {
        String::new()
    };

    if usb_serial.is_empty() {
        for (s, st, _) in &devices {
            if st == "device" && !s.contains(':') {
                usb_serial = s.clone();
                break;
            }
        }
    }

    if usb_serial.is_empty() {
        if devices.iter().any(|(_, st, _)| st == "unauthorized") {
            return (
                false,
                "Подтвердите отладку по USB в шлеме (нажмите «Всегда разрешать») и нажмите кнопку снова.".into(),
                String::new(),
            );
        }
        for (s, st, _) in &devices {
            if st == "device" && s.contains(':') {
                let ip_already = s.split(':').next().unwrap_or("").to_string();
                return (
                    true,
                    format!("Шлем уже подключён по Wi-Fi ({ip_already}:5555) — провод можно выдернуть!"),
                    ip_already,
                );
            }
        }
        return (
            false,
            "Воткните шлем по USB-кабелю (с включённым режимом разработчика) и нажмите снова.".into(),
            String::new(),
        );
    }

    let (rc_ip, out_ip) = run_adb(
        &adb_bin,
        &[
            "shell",
            "ip route show dev wlan0 2>/dev/null || ip -f inet addr show wlan0 2>/dev/null || ip route",
        ],
        &usb_serial,
    );
    let ip = if rc_ip == 0 {
        parse_headset_ip(&out_ip)
    } else {
        String::new()
    };
    if ip.is_empty() {
        return (
            false,
            "Не удалось получить Wi-Fi IP шлема — проверьте, что шлем подключён к той же Wi-Fi сети.".into(),
            String::new(),
        );
    }

    let (rc_tcp, out_tcp) = run_adb(&adb_bin, &["tcpip", "5555"], &usb_serial);
    if rc_tcp != 0 {
        return (false, format!("Ошибка adb tcpip 5555: {out_tcp}"), ip);
    }

    std::thread::sleep(Duration::from_millis(800));
    let mut out_conn = String::new();
    let target = format!("{ip}:5555");
    for attempt in 0..2 {
        let (rc_c, out_c) = run_adb(&adb_bin, &["connect", &target], "");
        out_conn = out_c;
        let low = out_conn.to_ascii_lowercase();
        if rc_c == 0 && (low.contains("connected to") || low.contains("already connected")) {
            return (
                true,
                format!("Готово! Wi-Fi ADB подключён ({ip}:5555) — USB-кабель можно выдернуть!"),
                ip,
            );
        }
        if attempt == 0 {
            std::thread::sleep(Duration::from_millis(900));
        }
    }
    (
        false,
        format!("Не удалось подключиться к {ip}:5555 ({out_conn}). Проверьте, что ПК и шлем в одной сети Wi-Fi."),
        ip,
    )
}

pub fn connect_wifi_adb(ip_or_host: &str) -> (bool, String) {
    let Some(adb_bin) = find_adb_bin() else {
        return (false, "adb binary not found".into());
    };
    let raw = ip_or_host.trim();
    if raw.is_empty() {
        return (false, "Enter the headset Wi-Fi IP address first.".into());
    }
    let target = if raw.contains(':') {
        raw.to_string()
    } else {
        format!("{raw}:5555")
    };
    let (rc, out) = run_adb(&adb_bin, &["connect", &target], "");
    let low = out.to_ascii_lowercase();
    if rc == 0 && (low.contains("connected to") || low.contains("already connected")) {
        (true, format!("Connected to {target}"))
    } else {
        (
            false,
            if out.is_empty() {
                format!("Could not connect to {target}")
            } else {
                out
            },
        )
    }
}

/// Compute a crisp single-eye OBS-friendly `scrcpy --crop=W:H:X:Y` string for Quest/Pico headsets.
pub fn compute_vr_crop(
    model_key: &str,
    resolution: (u32, u32),
    crop_mode: &str,
    eye: &str,
) -> String {
    if crop_mode == "full" {
        return String::new();
    }
    let (mut w, mut h) = resolution;
    if w < 1000 || h < 600 {
        let (dw, dh) = match model_key {
            "quest3" => (4128, 2208),
            "quest3s" | "quest2" => (3664, 1920),
            "questpro" => (3600, 1920),
            "pico4" => (4320, 2160),
            _ => (3664, 1920),
        };
        w = dw;
        h = dh;
    }

    let half_w = w / 2;
    let (crop_w, crop_h) = if crop_mode == "square" {
        let side = ((half_w.min(h) * 86) / 100) & !7;
        (side, side)
    } else {
        let mut cw = ((half_w * 88) / 100) & !7;
        let mut ch = ((cw * 9) / 16) & !7;
        if ch > h.saturating_sub(32) {
            ch = h.saturating_sub(32) & !7;
            cw = ((ch * 16) / 9) & !7;
        }
        (cw, ch)
    };

    let eye_origin_x = if eye == "left" { 0 } else { half_w };
    let offset_x = (eye_origin_x + half_w.saturating_sub(crop_w) / 2) & !1;
    let offset_y = (h.saturating_sub(crop_h) / 2) & !1;
    format!("{crop_w}:{crop_h}:{offset_x}:{offset_y}")
}

fn android_major_version(raw: &str) -> u32 {
    raw.trim()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

/// Build the scrcpy command line for OBS-ready standalone VR mirroring with audio.
pub fn build_scrcpy_command(scrcpy_bin: &str, info: &HeadsetInfo, cfg: &AppConfig) -> Vec<String> {
    let title_name = if !info.display_name.is_empty() {
        info.display_name.as_str()
    } else if !info.known_name.is_empty() {
        info.known_name.as_str()
    } else {
        "VR Headset"
    };

    let mut cmd = vec![scrcpy_bin.to_string()];
    if !info.adb_serial.is_empty() {
        cmd.push("-s".into());
        cmd.push(info.adb_serial.clone());
    }
    cmd.extend([
        "--window-title".into(),
        format!("VR Deck — Mirror ({title_name})"),
        "--video-codec".into(),
        cfg.mirror_codec.clone(),
        "--video-bit-rate".into(),
        format!("{}M", cfg.mirror_bitrate_mbps),
        "--max-fps".into(),
        cfg.mirror_fps.to_string(),
        "--stay-awake".into(),
    ]);

    let crop = compute_vr_crop(
        &info.model_key,
        info.resolution,
        &cfg.mirror_crop,
        &cfg.mirror_eye,
    );
    if !crop.is_empty() {
        cmd.push("--crop".into());
        cmd.push(crop);
    }
    if cfg.mirror_angle != 0 {
        cmd.push("--angle".into());
        cmd.push(cfg.mirror_angle.to_string());
    }
    if cfg.mirror_audio {
        if android_major_version(&info.android_version) >= 13 {
            cmd.extend([
                "--audio-source=playback".into(),
                "--audio-dup".into(),
                "--audio-codec=opus".into(),
                "--audio-bit-rate=128K".into(),
            ]);
        } else {
            cmd.extend([
                "--audio-source=output".into(),
                "--audio-codec=opus".into(),
                "--audio-bit-rate=128K".into(),
            ]);
        }
    } else {
        cmd.push("--no-audio".into());
    }
    if cfg.mirror_no_control {
        cmd.push("--no-control".into());
    }
    cmd
}

/// Download and install official self-contained scrcpy Linux x86_64 release (zero sudo required).
pub fn install_scrcpy(
    log_cb: &dyn Fn(&str),
    stop_flag: Option<&AtomicBool>,
) -> (bool, String) {
    if let Some(existing) = find_scrcpy_bin() {
        return (true, format!("scrcpy already installed at {existing}"));
    }
    let arch = std::env::consts::ARCH;
    if arch != "x86_64" {
        return (
            false,
            format!("Prebuilt Linux scrcpy tarball is x86_64-only (found {arch}); install scrcpy via your package manager."),
        );
    }

    let api_url = "https://api.github.com/repos/Genymobile/scrcpy/releases/latest";
    let dest_dir = scrcpy_install_dir();
    let stage_dir = dest_dir.with_file_name("scrcpy.stage");
    let tmp_tar = dest_dir.with_file_name("scrcpy.tar.gz.part");

    let res: anyhow::Result<String> = (|| {
        log_cb("[scrcpy] querying latest Genymobile/scrcpy release...");
        let resp = ureq::get(api_url)
            .set("User-Agent", "vr-deck")
            .timeout(Duration::from_secs(20))
            .call()?;
        let release: serde_json::Value = resp.into_json()?;
        let dl_url = release
            .get("assets")
            .and_then(|v| v.as_array())
            .and_then(|assets| {
                assets.iter().find_map(|a| {
                    let name = a.get("name")?.as_str()?;
                    if name.starts_with("scrcpy-linux-x86_64-") && name.ends_with(".tar.gz") {
                        a.get("browser_download_url")?.as_str().map(str::to_string)
                    } else {
                        None
                    }
                })
            })
            .ok_or_else(|| {
                anyhow::anyhow!("Linux x86_64 scrcpy tarball not found in latest release")
            })?;

        if let Some(parent) = dest_dir.parent() {
            fs::create_dir_all(parent)?;
        }
        log_cb(&format!("[scrcpy] downloading {dl_url}..."));
        let dl_resp = ureq::get(&dl_url)
            .set("User-Agent", "vr-deck")
            .timeout(Duration::from_secs(120))
            .call()?;
        let mut reader = dl_resp.into_reader();
        let mut dst = fs::File::create(&tmp_tar)?;
        let mut buf = vec![0u8; 262_144];
        loop {
            if stop_flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
                anyhow::bail!("Download cancelled");
            }
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n])?;
        }
        dst.flush()?;
        drop(dst);

        if stage_dir.exists() {
            fs::remove_dir_all(&stage_dir)?;
        }
        fs::create_dir_all(&stage_dir)?;

        let tar_file = fs::File::open(&tmp_tar)?;
        let gz = GzDecoder::new(tar_file);
        let mut archive = Archive::new(gz);
        for entry in archive.entries()? {
            let mut entry = entry?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = entry.path()?.into_owned();
            if path.is_absolute()
                || path.components().any(|c| matches!(c, Component::ParentDir))
            {
                continue;
            }
            let comps: Vec<_> = path.components().collect();
            let rel: PathBuf = if comps.len() > 1 {
                comps[1..].iter().collect()
            } else {
                comps.iter().collect()
            };
            if rel.as_os_str().is_empty() {
                continue;
            }
            let out_p = stage_dir.join(&rel);
            if let Some(p) = out_p.parent() {
                fs::create_dir_all(p)?;
            }
            let mut f_out = fs::File::create(&out_p)?;
            std::io::copy(&mut entry, &mut f_out)?;
            if let Some(fname) = out_p.file_name().and_then(|n| n.to_str()) {
                if fname == "scrcpy" || fname == "adb" {
                    fs::set_permissions(&out_p, fs::Permissions::from_mode(0o755))?;
                }
            }
        }

        if !stage_dir.join("scrcpy").is_file() || !stage_dir.join("scrcpy-server").is_file() {
            anyhow::bail!("Downloaded archive is missing scrcpy / scrcpy-server");
        }

        if dest_dir.exists() {
            fs::remove_dir_all(&dest_dir)?;
        }
        fs::rename(&stage_dir, &dest_dir)?;

        let link = home_dir().join(".local/bin/scrcpy");
        if let Some(p) = link.parent() {
            fs::create_dir_all(p)?;
        }
        let _ = fs::remove_file(&link);
        symlink(dest_dir.join("scrcpy"), &link)?;

        let bundled_adb = dest_dir.join("adb");
        let adb_link = home_dir().join(".local/bin/adb");
        if bundled_adb.is_file()
            && crate::paths::which("adb").is_none()
            && !adb_link.exists()
        {
            let _ = symlink(&bundled_adb, &adb_link);
            log_cb(&format!("[scrcpy] linked bundled adb -> {}", adb_link.display()));
        }

        let installed = dest_dir.join("scrcpy").to_string_lossy().to_string();
        log_cb(&format!("[scrcpy] installed -> {installed}"));
        Ok(installed)
    })();

    let _ = fs::remove_file(&tmp_tar);
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(&stage_dir);
    }

    match res {
        Ok(path) => (true, path),
        Err(e) => (false, format!("scrcpy install failed: {e}")),
    }
}

/// Manages a live `scrcpy` OBS mirroring window cleanly with thread-safe lifecycle.
pub struct MirrorController {
    on_log: Option<Arc<dyn Fn(String) + Send + Sync>>,
    proc: Mutex<Option<Child>>,
}

impl MirrorController {
    pub fn new(on_log: Option<Arc<dyn Fn(String) + Send + Sync>>) -> Self {
        Self {
            on_log,
            proc: Mutex::new(None),
        }
    }

    pub fn is_running(&self) -> bool {
        let mut guard = self.proc.lock().unwrap();
        if let Some(child) = guard.as_mut() {
            match child.try_wait() {
                Ok(None) => return true,
                _ => {
                    *guard = None;
                }
            }
        }
        false
    }

    pub fn start(&self, info: &HeadsetInfo, cfg: &AppConfig) -> (bool, String) {
        if self.is_running() {
            return (true, "Headset mirror window is already running".into());
        }
        let Some(scrcpy_bin) = find_scrcpy_bin() else {
            return (
                false,
                "scrcpy is not installed. Click «Install scrcpy» first.".into(),
            );
        };
        if !info.adb_connected {
            return (
                false,
                "Connect your headset via USB or Wireless ADB first.".into(),
            );
        }

        let cmd_parts = build_scrcpy_command(&scrcpy_bin, info, cfg);
        let mut cmd = Command::new(&cmd_parts[0]);
        cmd.args(&cmd_parts[1..]);
        if let Some(adb_bin) = find_adb_bin() {
            cmd.env("ADB", adb_bin);
        }
        if let Ok(resolved) = fs::canonicalize(&scrcpy_bin) {
            if let Some(srv) = resolved.parent().map(|p| p.join("scrcpy-server")) {
                if srv.is_file() {
                    cmd.env("SCRCPY_SERVER_PATH", srv);
                }
            }
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }

        if let Some(cb) = &self.on_log {
            cb(format!("Mirror launch: {}", cmd_parts.join(" ")));
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return (false, format!("Cannot start scrcpy: {e}")),
        };

        if let Some(stdout) = child.stdout.take() {
            let log_cb = self.on_log.clone();
            std::thread::Builder::new()
                .name("scrcpy-stdout".into())
                .spawn(move || {
                    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                        let s = line.trim();
                        if !s.is_empty() {
                            if let Some(cb) = &log_cb {
                                cb(format!("[scrcpy] {s}"));
                            }
                        }
                    }
                })
                .ok();
        }
        if let Some(stderr) = child.stderr.take() {
            let log_cb = self.on_log.clone();
            std::thread::Builder::new()
                .name("scrcpy-stderr".into())
                .spawn(move || {
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        let s = line.trim();
                        if !s.is_empty() {
                            if let Some(cb) = &log_cb {
                                cb(format!("[scrcpy] {s}"));
                            }
                        }
                    }
                })
                .ok();
        }

        *self.proc.lock().unwrap() = Some(child);
        (
            true,
            format!("Started OBS mirror window ({})", info.display_name),
        )
    }

    pub fn stop(&self) -> (bool, String) {
        let child = self.proc.lock().unwrap().take();
        let Some(mut child) = child else {
            return (true, "Mirror window already stopped".into());
        };
        let pid = child.id() as libc::pid_t;
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
        for _ in 0..30 {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return (true, "Stopped headset mirror window".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = child.kill();
        let _ = child.wait();
        (true, "Stopped headset mirror window".into())
    }
}
