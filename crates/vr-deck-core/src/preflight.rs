//! System preflight checks (Intel + AMD, NVIDIA + AMD, WiVRn, WayVR) and remediation helpers.

use crate::config::AppConfig;
use crate::fork_builder::{build_deps_supported, find_missing_build_deps, is_immutable_distro};
use crate::games::{find_polluted_non_vr_prefixes, is_global_openvr_polluted, load_games};
use crate::headset::{find_adb_bin, find_scrcpy_bin};
use crate::paths::{
    expand_tilde, find_opencomposite_dir, find_wivrn_openxr_manifest, find_xrizer_dir, home_dir,
    is_executable, isolated_vrpath_file, openxr_active_runtime_file, which, wivrn_config_file,
    wivrn_session_script, xdg_runtime_dir,
};
use crate::performance::has_wivrn_cap_sys_nice;
use crate::telemetry::{detect_cpu_vendor, find_amd_gpu_sysfs, find_monado_library};
use libloading::Library;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckResult {
    pub check_id: String,
    pub title: String,
    /// "ok" | "warn" | "error"
    pub status: String,
    pub summary: String,
    pub detail: String,
    pub action_id: Option<String>,
    pub action_label: Option<String>,
    pub command_hint: Option<String>,
}

pub fn detect_distro_id() -> String {
    let Ok(text) = fs::read_to_string("/etc/os-release") else {
        return "linux".into();
    };
    let mut info = HashMap::new();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            info.insert(
                k.trim().to_string(),
                v.trim().trim_matches('"').to_ascii_lowercase(),
            );
        }
    }
    let id = info.get("ID").map(String::as_str).unwrap_or("linux");
    let like = info.get("ID_LIKE").map(String::as_str).unwrap_or("");
    let combined = format!("{id} {like}");
    if combined.contains("arch") || combined.contains("steamos") {
        "arch".into()
    } else if combined.contains("fedora") || combined.contains("rhel") {
        "fedora".into()
    } else if combined.contains("debian") || combined.contains("ubuntu") {
        "debian".into()
    } else {
        id.to_string()
    }
}

/// Detect active GPU vendor (`"nvidia"` | `"amd"` | `"intel"` | `"unknown"`).
pub fn detect_gpu_vendor() -> &'static str {
    if unsafe { Library::new("libnvidia-ml.so.1") }.is_ok() {
        return "nvidia";
    }
    if find_amd_gpu_sysfs().is_some() {
        return "amd";
    }
    if let Ok(rd) = fs::read_dir("/sys/class/drm") {
        let mut cards: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("card") && !n.contains('-'))
            })
            .collect();
        cards.sort();
        for card in cards {
            if let Ok(v) = fs::read_to_string(card.join("device/vendor")) {
                match v.trim().to_ascii_lowercase().as_str() {
                    "0x10de" => return "nvidia",
                    "0x1002" => return "amd",
                    "0x8086" => return "intel",
                    _ => {}
                }
            }
        }
    }
    "unknown"
}

pub fn pkg_hint(distro: &str, arch_pkgs: &str, fedora_pkgs: &str, deb_pkgs: &str) -> String {
    match distro {
        "arch" => format!("sudo pacman -S --needed {arch_pkgs}"),
        "fedora" => {
            if is_immutable_distro() {
                format!("sudo rpm-ostree install {fedora_pkgs} && sudo systemctl reboot")
            } else {
                format!("sudo dnf install {fedora_pkgs}")
            }
        }
        "debian" => format!("sudo apt install {deb_pkgs}"),
        _ => format!("Install packages: {arch_pkgs}"),
    }
}

/// Resolve a binary in PATH or `~/.local/bin`.
pub fn resolve_bin(name: &str) -> Option<String> {
    if let Some(p) = which(name) {
        return Some(p.to_string_lossy().to_string());
    }
    let local = home_dir().join(".local/bin").join(name);
    if is_executable(&local) {
        return Some(local.to_string_lossy().to_string());
    }
    None
}

pub fn resolve_wayvr_bin(cfg: &AppConfig) -> Option<PathBuf> {
    let candidates = [
        expand_tilde(&cfg.wayvr_bin),
        home_dir().join(".local/bin/wayvr"),
    ];
    for c in candidates {
        if is_executable(&c) {
            return Some(c);
        }
    }
    which("wayvr")
}

fn has_flatpak_app(app_id: &str) -> bool {
    if which("flatpak").is_none() {
        return false;
    }
    Command::new("flatpak")
        .args(["info", app_id])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn find_steam_command() -> Option<String> {
    if let Some(p) = which("steam") {
        return Some(p.to_string_lossy().to_string());
    }
    if has_flatpak_app("com.valvesoftware.Steam") {
        return Some("flatpak run com.valvesoftware.Steam".into());
    }
    None
}

fn read_active_openxr_runtime() -> Option<String> {
    let candidates = [
        openxr_active_runtime_file(),
        PathBuf::from("/etc/xdg/openxr/1/active_runtime.json"),
    ];
    for p in candidates {
        if p.exists() {
            let resolved = fs::canonicalize(&p)
                .unwrap_or_else(|_| p.clone())
                .to_string_lossy()
                .to_string();
            if resolved.to_ascii_lowercase().contains("wivrn") {
                return Some(resolved);
            }
            if let Ok(txt) = fs::read_to_string(&p) {
                if txt.to_ascii_lowercase().contains("wivrn") {
                    return Some(format!("{resolved} (wivrn)"));
                }
            }
            return Some(resolved);
        }
    }
    None
}

fn check_wivrn(distro: &str) -> CheckResult {
    let srv = resolve_bin("wivrn-server");
    let dash = resolve_bin("wivrn-dashboard");
    let manifest = find_wivrn_openxr_manifest();
    let runtime = read_active_openxr_runtime();

    if let (Some(srv), Some(dash)) = (srv, dash) {
        if let Some(manifest) = manifest {
            let rt_live = runtime
                .as_deref()
                .is_some_and(|r| r.to_ascii_lowercase().contains("wivrn"));
            let rt_note = if rt_live {
                format!("Active OpenXR runtime: {}", runtime.as_deref().unwrap_or(""))
            } else {
                format!(
                    "OpenXR manifest ready: {} (WiVRn activates active_runtime.json automatically on headset connect)",
                    manifest.display()
                )
            };
            return CheckResult {
                check_id: "wivrn".into(),
                title: "WiVRn Server & Dashboard".into(),
                status: "ok".into(),
                summary: if rt_live {
                    "Installed (OpenXR runtime active)".into()
                } else {
                    "Installed (OpenXR manifest ready)".into()
                },
                detail: format!("wivrn-server: {srv}\nwivrn-dashboard: {dash}\n{rt_note}"),
                action_id: None,
                action_label: None,
                command_hint: None,
            };
        }
        return CheckResult {
            check_id: "wivrn".into(),
            title: "WiVRn Server & Dashboard".into(),
            status: "warn".into(),
            summary: "Installed (openxr_wivrn.json manifest missing)".into(),
            detail: format!(
                "wivrn-server: {srv}\nwivrn-dashboard: {dash}\nReinstall WiVRn to restore openxr_wivrn.json."
            ),
            action_id: None,
            action_label: None,
            command_hint: None,
        };
    }

    let hint = pkg_hint(distro, "wivrn-server wivrn-dashboard", "wivrn", "wivrn");
    CheckResult {
        check_id: "wivrn".into(),
        title: "WiVRn Server & Dashboard".into(),
        status: "error".into(),
        summary: "WiVRn not found in PATH".into(),
        detail: "VR streaming requires wivrn-server and wivrn-dashboard (run Setup Wizard to install).".into(),
        action_id: None,
        action_label: None,
        command_hint: Some(hint),
    }
}

fn check_wayvr(cfg: &AppConfig) -> CheckResult {
    let Some(wayvr_bin) = resolve_wayvr_bin(cfg) else {
        return CheckResult {
            check_id: "wayvr".into(),
            title: "WayVR Overlay".into(),
            status: "error".into(),
            summary: "WayVR binary not installed".into(),
            detail: "WayVR renders desktop monitors, watch & RU/US keyboard inside VR.".into(),
            action_id: None,
            action_label: None,
            command_hint: None,
        };
    };
    let out = Command::new(&wayvr_bin)
        .arg("-V")
        .output()
        .map(|o| {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if !s.is_empty() {
                s
            } else {
                let e = String::from_utf8_lossy(&o.stderr).trim().to_string();
                if !e.is_empty() {
                    e
                } else {
                    format!("exit {:?}", o.status.code())
                }
            }
        })
        .unwrap_or_else(|e| format!("version probe failed ({e})"));
    let local_bin_prefix = home_dir().join(".local/bin");
    let is_local_custom = wayvr_bin.starts_with(&local_bin_prefix);
    let ok_mode = is_local_custom || cfg.wayvr_build_mode == "stock";
    CheckResult {
        check_id: "wayvr".into(),
        title: "WayVR Overlay".into(),
        status: if ok_mode { "ok" } else { "warn" }.into(),
        summary: format!("{out} ({})", wayvr_bin.display()),
        detail: if is_local_custom {
            "Patched WayVR installed in ~/.local/bin.".into()
        } else if cfg.wayvr_build_mode == "stock" {
            "Stock WayVR found.".into()
        } else {
            "Stock WayVR found; build Patched WayVR for KDE/GNOME keyboard sync & pose freeze."
                .into()
        },
        action_id: None,
        action_label: None,
        command_hint: None,
    }
}

fn check_bluetooth(cfg: &AppConfig) -> CheckResult {
    let needs_ble = cfg.hr_source == "miband7" || cfg.hr_source == "ble_hr";
    if !needs_ble {
        return CheckResult {
            check_id: "bluetooth".into(),
            title: "Bluetooth & BLE HR Stack".into(),
            status: "ok".into(),
            summary: format!("Not needed (HR source: {})", cfg.hr_source),
            detail: "Bluetooth heart rate polling is disabled for the selected HR source.".into(),
            action_id: None,
            action_label: None,
            command_hint: None,
        };
    }

    let mut powered = false;
    let mut bt_detail = "bluetoothctl missing".to_string();
    if let Some(btctl) = which("bluetoothctl") {
        if let Ok(out) = Command::new(btctl).arg("show").output() {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            powered = stdout.contains("Powered: yes");
            bt_detail = if !stdout.is_empty() {
                stdout
            } else if !stderr.is_empty() {
                stderr
            } else {
                "No default controller".into()
            };
        }
    }

    if powered {
        CheckResult {
            check_id: "bluetooth".into(),
            title: "Bluetooth & BLE HR Stack".into(),
            status: "ok".into(),
            summary: "Native Rust BlueZ BLE + NIST B-163 ready, Bluetooth powered on".into(),
            detail: bt_detail,
            action_id: None,
            action_label: None,
            command_hint: None,
        }
    } else {
        CheckResult {
            check_id: "bluetooth".into(),
            title: "Bluetooth & BLE HR Stack".into(),
            status: "warn".into(),
            summary: "Bluetooth adapter powered off or missing".into(),
            detail: bt_detail,
            action_id: None,
            action_label: None,
            command_hint: Some(
                "sudo systemctl enable --now bluetooth && bluetoothctl power on".into(),
            ),
        }
    }
}

pub fn is_rapl_readable() -> bool {
    let rapl = Path::new("/sys/class/powercap/intel-rapl:0/energy_uj");
    if !rapl.exists() {
        return true;
    }
    match fs::read_to_string(rapl) {
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => false,
        Err(_) => true,
    }
}

fn check_rapl() -> CheckResult {
    let cpu_vendor = detect_cpu_vendor();
    let title = format!("CPU Power Telemetry ({})", cpu_vendor.to_ascii_uppercase());
    let rapl = Path::new("/sys/class/powercap/intel-rapl:0/energy_uj");
    if !rapl.exists() {
        let mut amd_pwr = false;
        if let Ok(rd) = fs::read_dir("/sys/class/hwmon") {
            for e in rd.flatten() {
                if let Ok(name) = fs::read_to_string(e.path().join("name")) {
                    if matches!(
                        name.trim(),
                        "zenpower" | "zenergy" | "amd_energy" | "fam15h_power"
                    ) {
                        amd_pwr = true;
                        break;
                    }
                }
            }
        }
        return if amd_pwr {
            CheckResult {
                check_id: "rapl".into(),
                title,
                status: "ok".into(),
                summary: "AMD hwmon energy/power sensor available".into(),
                detail: "CPU wattage will be read from AMD hwmon.".into(),
                action_id: None,
                action_label: None,
                command_hint: None,
            }
        } else {
            CheckResult {
                check_id: "rapl".into(),
                title,
                status: "ok".into(),
                summary: "CPU load % and temp active (power sysfs unavailable on this kernel)".into(),
                detail: "CPU wattage is optional; CPU usage % and temperature work normally without RAPL.".into(),
                action_id: None,
                action_label: None,
                command_hint: None,
            }
        };
    }

    match fs::read_to_string(rapl) {
        Ok(_) => CheckResult {
            check_id: "rapl".into(),
            title,
            status: "ok".into(),
            summary: "RAPL energy_uj readable".into(),
            detail: "Live CPU package wattage (W) enabled.".into(),
            action_id: None,
            action_label: None,
            command_hint: None,
        },
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => CheckResult {
            check_id: "rapl".into(),
            title,
            status: "warn".into(),
            summary: "RAPL readable only by root (CPU watts hidden)".into(),
            detail: "Grant non-root read access via systemd-tmpfiles to display CPU wattage.".into(),
            action_id: Some("fix_rapl".into()),
            action_label: Some("Grant RAPL Access".into()),
            command_hint: Some(
                "printf 'z /sys/class/powercap/intel-rapl:0/energy_uj 0444 root root -\\n' | sudo tee /etc/tmpfiles.d/rapl-read.conf && sudo systemd-tmpfiles --create /etc/tmpfiles.d/rapl-read.conf".into(),
            ),
        },
        Err(e) => CheckResult {
            check_id: "rapl".into(),
            title: "CPU Power Telemetry".into(),
            status: "warn".into(),
            summary: e.to_string(),
            detail: e.to_string(),
            action_id: None,
            action_label: None,
            command_hint: None,
        },
    }
}

fn check_gpu_and_hmd(distro: &str) -> CheckResult {
    let gpu_vendor = detect_gpu_vendor();
    let (gpu_ok, gpu_note, hint) = match gpu_vendor {
        "nvidia" => (true, "NVIDIA NVML OK (encoder: nvenc)".to_string(), None),
        "amd" => {
            let amd_dev = find_amd_gpu_sysfs();
            let has_radv = fs::read_dir("/usr/share/vulkan/icd.d")
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .any(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .contains("radeon")
                });
            let note = format!(
                "AMD Radeon sysfs OK · Mesa RADV: {} (encoder: vaapi/vulkan)",
                if has_radv { "OK" } else { "missing" }
            );
            let h = if has_radv {
                None
            } else {
                Some(pkg_hint(
                    distro,
                    "vulkan-radeon libva-mesa-driver",
                    "mesa-vulkan-drivers",
                    "mesa-vulkan-drivers mesa-va-drivers",
                ))
            };
            (amd_dev.is_some(), note, h)
        }
        "intel" => (true, "Intel GPU detected (encoder: vaapi)".into(), None),
        other => (false, format!("GPU vendor: {other}"), None),
    };

    let monado_lib = find_monado_library();
    CheckResult {
        check_id: "telemetry_libs".into(),
        title: "GPU & Headset Battery".into(),
        status: if gpu_ok && monado_lib.is_some() {
            "ok"
        } else {
            "warn"
        }
        .into(),
        summary: format!(
            "{gpu_note} · Monado IPC: {}",
            if monado_lib.is_some() { "OK" } else { "missing" }
        ),
        detail: format!(
            "Detected GPU vendor: {gpu_vendor}\nWiVRn Monado IPC: {}",
            monado_lib
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| "not found".into())
        ),
        action_id: None,
        action_label: None,
        command_hint: hint,
    }
}

fn check_wivrn_hook() -> CheckResult {
    let wivrn_cfg = wivrn_config_file();
    let session_sh = wivrn_session_script();
    if !wivrn_cfg.is_file() {
        return CheckResult {
            check_id: "wivrn_hook".into(),
            title: "WiVRn Session Auto-Hook".into(),
            status: "warn".into(),
            summary: "~/.config/wivrn/config.json not configured".into(),
            detail: "Wire compact wivrn-session.sh into WiVRn autostart.".into(),
            action_id: Some("wire_wivrn_hook".into()),
            action_label: Some("Wire Hook".into()),
            command_hint: None,
        };
    }
    let raw = match fs::read_to_string(&wivrn_cfg)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
    {
        Some(v) => v,
        None => {
            return CheckResult {
                check_id: "wivrn_hook".into(),
                title: "WiVRn Session Auto-Hook".into(),
                status: "error".into(),
                summary: "Invalid wivrn config.json".into(),
                detail: format!("Cannot parse {}", wivrn_cfg.display()),
                action_id: None,
                action_label: None,
                command_hint: None,
            };
        }
    };
    let joined = match raw.get("application") {
        Some(serde_json::Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>()
            .join(" "),
        Some(serde_json::Value::String(s)) => s.clone(),
        _ => String::new(),
    };
    let sh_str = session_sh.to_string_lossy().to_string();
    let wired = (joined.contains(&sh_str) || joined.contains("vr-deck"))
        && (session_sh.is_file() || joined.contains("vr-deck"));
    CheckResult {
        check_id: "wivrn_hook".into(),
        title: "WiVRn Session Auto-Hook".into(),
        status: if wired { "ok" } else { "warn" }.into(),
        summary: format!(
            "Wired: {}",
            if joined.is_empty() { "(unset)" } else { &joined }
        ),
        detail: "Configured to run compact VR session launcher when headset connects.".into(),
        action_id: if wired { None } else { Some("wire_wivrn_hook".into()) },
        action_label: if wired { None } else { Some("Wire Hook".into()) },
        command_hint: None,
    }
}

fn check_steam_vr(cfg: &AppConfig) -> CheckResult {
    let steam = find_steam_command();
    let xr_dir = find_xrizer_dir();
    let oc_dir = find_opencomposite_dir();
    let layer = if xr_dir.is_some() {
        "xrizer"
    } else if oc_dir.is_some() {
        "OpenComposite"
    } else {
        "none detected"
    };
    let manifest = find_wivrn_openxr_manifest();
    let runtime = read_active_openxr_runtime();
    let openxr_ok = manifest.is_some()
        || runtime
            .as_deref()
            .is_some_and(|r| r.to_ascii_lowercase().contains("wivrn"));

    let mut issues = Vec::new();
    if steam.is_none() {
        issues.push("Steam missing".to_string());
    }
    if xr_dir.is_none() && oc_dir.is_none() {
        issues.push("xrizer/OpenComposite missing".to_string());
    }
    if !openxr_ok {
        issues.push("WiVRn OpenXR manifest missing".to_string());
    }

    let (polluted_global, polluted_reason) = is_global_openvr_polluted();
    let loaded_games = load_games(None);
    let vr_appids: HashSet<String> = loaded_games
        .iter()
        .filter(|g| {
            g.source == "steam"
                && !g.steam_appid.is_empty()
                && (g.vr_runtime == "xrizer" || g.vr_runtime == "opencomposite")
        })
        .map(|g| g.steam_appid.clone())
        .collect();
    let polluted_prefixes = find_polluted_non_vr_prefixes(&vr_appids);
    let iso_vrpath = isolated_vrpath_file("xrizer");

    if cfg.per_game_vr_isolation {
        if polluted_global {
            issues.push("global xrizer active (may affect non-VR games like Deadlock)".into());
        }
        if !polluted_prefixes.is_empty() {
            let ids: Vec<&str> = polluted_prefixes
                .iter()
                .take(3)
                .map(|(id, _)| id.as_str())
                .collect();
            issues.push(format!("stale OpenVR file in non-VR prefix ({})", ids.join(", ")));
        }
        if xr_dir.is_some() && !iso_vrpath.is_file() {
            issues.push("isolated xrizer manifest not generated".into());
        }
    }

    let mut summary = format!(
        "steam: {} · Layer: {layer}",
        if steam.is_some() { "OK" } else { "missing" }
    );
    if issues.is_empty() && cfg.per_game_vr_isolation {
        summary.push_str(" (isolated per-game)");
    } else if !issues.is_empty() {
        summary.push_str(" · ");
        summary.push_str(&issues.join(", "));
    }

    let needs_iso_action =
        polluted_global || !polluted_prefixes.is_empty() || (xr_dir.is_some() && !iso_vrpath.is_file());
    CheckResult {
        check_id: "steam".into(),
        title: "Steam & Per-Game VR Isolation".into(),
        status: if issues.is_empty() { "ok" } else { "warn" }.into(),
        summary,
        detail: format!(
            "Steam: {}\nTranslation layer: {}\nIsolated manifest: {} (exists={})\nGlobal OpenVR pollution: {}\nNon-VR polluted prefixes: {}\nOpenXR manifest: {}",
            steam.as_deref().unwrap_or("not found"),
            xr_dir
                .or(oc_dir)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| layer.into()),
            iso_vrpath.display(),
            iso_vrpath.is_file(),
            if polluted_reason.is_empty() { "clean" } else { &polluted_reason },
            polluted_prefixes.len(),
            manifest
                .map(|p| p.to_string_lossy().to_string())
                .or(runtime)
                .unwrap_or_else(|| "not found".into()),
        ),
        action_id: if needs_iso_action {
            Some("isolate_vr".into())
        } else {
            None
        },
        action_label: if polluted_global || !polluted_prefixes.is_empty() {
            Some("Isolate VR Per-Game".into())
        } else {
            None
        },
        command_hint: None,
    }
}

fn check_slimevr(cfg: &AppConfig) -> CheckResult {
    let candidates = [
        home_dir().join(".local/bin/slimevr"),
        PathBuf::from("/usr/bin/slimevr"),
        PathBuf::from("/usr/bin/slimevr-server"),
        PathBuf::from("/opt/slimevr/slimevr"),
    ];
    let found_bin = candidates
        .into_iter()
        .find(|p| is_executable(p))
        .or_else(|| which("slimevr"))
        .map(|p| p.to_string_lossy().to_string());
    let has_flatpak = if found_bin.is_none() {
        has_flatpak_app("dev.slimevr.SlimeVR")
    } else {
        false
    };
    let rt_dir = xdg_runtime_dir();
    let ipc_active = rt_dir.join("SlimeVRRpc").exists() || rt_dir.join("SlimeVRInput").exists();
    let cfg_cmd = cfg.slimevr_cmd.trim();
    let cfg_cmd_ok = if !cfg_cmd.is_empty() {
        let first = shlex::split(cfg_cmd)
            .and_then(|v| v.into_iter().next())
            .or_else(|| cfg_cmd.split_whitespace().next().map(str::to_string))
            .unwrap_or_default();
        let expanded = expand_tilde(&first);
        which(&first).is_some() || is_executable(&expanded)
    } else {
        false
    };
    let installed = found_bin.is_some() || has_flatpak || cfg_cmd_ok;
    let wanted = cfg.slimevr_mode != "skip" || cfg.auto_start_slimevr;
    let summary = if installed {
        let where_str = found_bin.unwrap_or_else(|| {
            if has_flatpak {
                "Flatpak dev.slimevr.SlimeVR".into()
            } else {
                cfg.slimevr_cmd.clone()
            }
        });
        format!(
            "Installed ({where_str}){}",
            if ipc_active { " · SolarXR IPC live" } else { "" }
        )
    } else {
        "Optional (not installed)".into()
    };

    CheckResult {
        check_id: "slimevr".into(),
        title: "SlimeVR FBT Server".into(),
        status: if installed || !wanted { "ok" } else { "warn" }.into(),
        summary,
        detail: "WiVRn includes SolarXR driver support and connects automatically via SlimeVR IPC sockets.".into(),
        action_id: None,
        action_label: None,
        command_hint: None,
    }
}

pub fn detect_installed_software(cfg: &AppConfig) -> HashMap<String, String> {
    let mut found = HashMap::new();
    if let (Some(srv), Some(_dash)) = (resolve_bin("wivrn-server"), resolve_bin("wivrn-dashboard")) {
        found.insert("wivrn".into(), srv);
    }
    if let Some(wayvr) = resolve_wayvr_bin(cfg) {
        found.insert("wayvr".into(), wayvr.to_string_lossy().to_string());
    }
    if let Some(steam) = find_steam_command() {
        found.insert("steam".into(), steam);
    }
    if let Some(xr) = find_xrizer_dir() {
        found.insert("xrizer".into(), xr.to_string_lossy().to_string());
    }
    if let Some(scrcpy) = find_scrcpy_bin() {
        found.insert("scrcpy".into(), scrcpy);
    }
    if let Some(adb) = find_adb_bin() {
        found.insert("adb".into(), adb);
    }

    let mut vrcx = resolve_bin("vrcx-0");
    if vrcx.is_none() && !cfg.companion_cmd.trim().is_empty() {
        if let Some(first) = shlex::split(cfg.companion_cmd.trim()).and_then(|v| v.into_iter().next())
        {
            let exp = expand_tilde(&first);
            if which(&first).is_some() || is_executable(&exp) {
                vrcx = Some(cfg.companion_cmd.trim().to_string());
            }
        }
    }
    if let Some(v) = vrcx {
        found.insert("vrcx0".into(), v);
    }

    for p in [
        home_dir().join(".local/bin/slimevr"),
        PathBuf::from("/usr/bin/slimevr"),
        PathBuf::from("/usr/bin/slimevr-server"),
        PathBuf::from("/usr/bin/slimevr-bin"),
        PathBuf::from("/opt/slimevr/slimevr"),
    ] {
        if is_executable(&p) {
            found.insert("slimevr".into(), p.to_string_lossy().to_string());
            break;
        }
    }
    if !found.contains_key("slimevr") {
        if let Some(p) = which("slimevr") {
            found.insert("slimevr".into(), p.to_string_lossy().to_string());
        } else if has_flatpak_app("dev.slimevr.SlimeVR") {
            found.insert("slimevr".into(), "flatpak run dev.slimevr.SlimeVR".into());
        }
    }
    found
}

fn check_build_deps(cfg: &AppConfig) -> CheckResult {
    let mut components = Vec::new();
    if cfg.wivrn_build_mode == "patched"
        && (resolve_bin("wivrn-server").is_none() || resolve_bin("wivrn-dashboard").is_none())
    {
        components.push("wivrn");
    }
    if (cfg.wayvr_build_mode == "patched" || cfg.wayvr_build_mode == "stock")
        && resolve_wayvr_bin(cfg).is_none()
    {
        components.push("wayvr");
    }
    if cfg.vrcx_mode == "build_src" {
        components.push("vrcx0");
    }
    if components.is_empty() {
        return CheckResult {
            check_id: "build_deps".into(),
            title: "Source Build Packages".into(),
            status: "ok".into(),
            summary: "No source builds pending".into(),
            detail: "Required VR components are already installed or no source build is selected."
                .into(),
            action_id: None,
            action_label: None,
            command_hint: None,
        };
    }

    let distro = detect_distro_id();
    if !build_deps_supported(Some(&distro)) {
        return CheckResult {
            check_id: "build_deps".into(),
            title: "Source Build Packages".into(),
            status: "warn".into(),
            summary: format!("Automatic package check is unavailable on {distro}"),
            detail: "See README → System Build Dependencies for the package list.".into(),
            action_id: None,
            action_label: None,
            command_hint: None,
        };
    }
    let (missing, hint) = find_missing_build_deps(&components, Some(&distro));
    if missing.is_empty() {
        return CheckResult {
            check_id: "build_deps".into(),
            title: "Source Build Packages".into(),
            status: "ok".into(),
            summary: "All build packages found".into(),
            detail: "WiVRn/WayVR source builds have the required headers, tools and CMake modules."
                .into(),
            action_id: None,
            action_label: None,
            command_hint: None,
        };
    }
    let note = if is_immutable_distro() {
        " Immutable system: install with rpm-ostree and reboot."
    } else {
        ""
    };
    CheckResult {
        check_id: "build_deps".into(),
        title: "Source Build Packages".into(),
        status: "warn".into(),
        summary: format!("Missing {} package(s) for source builds", missing.len()),
        detail: format!("Missing: {}{note}", missing.join(", ")),
        action_id: None,
        action_label: None,
        command_hint: if hint.is_empty() { None } else { Some(hint) },
    }
}

pub fn systemd_unit_active(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", unit])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn ufw_allows_wivrn() -> (Option<bool>, Vec<String>) {
    let rules_path = Path::new("/etc/ufw/user.rules");
    if !rules_path.is_file() {
        return (
            Some(false),
            vec!["9757/tcp".into(), "9757/udp".into(), "5353/udp".into()],
        );
    }
    let text = match fs::read_to_string(rules_path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return (None, Vec::new()),
        Err(_) => {
            return (
                Some(false),
                vec!["9757/tcp".into(), "9757/udp".into(), "5353/udp".into()],
            );
        }
    };
    let needed: &[(&str, &[&str])] = &[
        ("9757/tcp", &["allow tcp 9757", "-p tcp --dport 9757 -j ACCEPT"]),
        ("9757/udp", &["allow udp 9757", "-p udp --dport 9757 -j ACCEPT"]),
        ("5353/udp", &["allow udp 5353", "-p udp --dport 5353 -j ACCEPT"]),
    ];
    let missing: Vec<String> = needed
        .iter()
        .filter(|(_, needles)| !needles.iter().any(|n| text.contains(n)))
        .map(|(lbl, _)| (*lbl).to_string())
        .collect();
    (Some(missing.is_empty()), missing)
}

pub fn check_firewall() -> CheckResult {
    if systemd_unit_active("ufw") {
        let (ok, missing) = ufw_allows_wivrn();
        return match ok {
            Some(true) => CheckResult {
                check_id: "firewall".into(),
                title: "Firewall (WiVRn Ports)".into(),
                status: "ok".into(),
                summary: "UFW allows WiVRn (9757) and mDNS (5353)".into(),
                detail: "Verified in /etc/ufw/user.rules: 9757/tcp, 9757/udp, 5353/udp are ACCEPT."
                    .into(),
                action_id: None,
                action_label: None,
                command_hint: None,
            },
            None => CheckResult {
                check_id: "firewall".into(),
                title: "Firewall (WiVRn Ports)".into(),
                status: "warn".into(),
                summary: "UFW active (rules unreadable without root)".into(),
                detail: "Cannot read /etc/ufw/user.rules as a normal user. Click Fix to ensure 9757/tcp, 9757/udp, and 5353/udp are open.".into(),
                action_id: Some("open_wivrn_ports".into()),
                action_label: Some("Open WiVRn Ports".into()),
                command_hint: Some("sudo ufw allow 9757/tcp && sudo ufw allow 9757/udp && sudo ufw allow 5353/udp".into()),
            },
            Some(false) => CheckResult {
                check_id: "firewall".into(),
                title: "Firewall (WiVRn Ports)".into(),
                status: "warn".into(),
                summary: format!("UFW active — missing rule(s): {}", missing.join(", ")),
                detail: "Headset Wi-Fi connection and mDNS discovery require TCP/UDP 9757 and UDP 5353.".into(),
                action_id: Some("open_wivrn_ports".into()),
                action_label: Some("Open WiVRn Ports".into()),
                command_hint: Some("sudo ufw allow 9757/tcp && sudo ufw allow 9757/udp && sudo ufw allow 5353/udp".into()),
            },
        };
    }

    if systemd_unit_active("firewalld") {
        if let (Ok(p_out), Ok(s_out)) = (
            Command::new("firewall-cmd").arg("--list-ports").output(),
            Command::new("firewall-cmd").arg("--list-services").output(),
        ) {
            let ports = String::from_utf8_lossy(&p_out.stdout).trim().to_string();
            let svcs = String::from_utf8_lossy(&s_out.stdout).trim().to_string();
            if ports.contains("9757/tcp") && ports.contains("9757/udp") && svcs.contains("mdns") {
                return CheckResult {
                    check_id: "firewall".into(),
                    title: "Firewall (WiVRn Ports)".into(),
                    status: "ok".into(),
                    summary: "firewalld allows WiVRn (9757) and mDNS (5353)".into(),
                    detail: format!("Ports: {ports}\nServices: {svcs}"),
                    action_id: None,
                    action_label: None,
                    command_hint: None,
                };
            }
        }
        return CheckResult {
            check_id: "firewall".into(),
            title: "Firewall (WiVRn Ports)".into(),
            status: "warn".into(),
            summary: "firewalld active — open 9757/tcp, 9757/udp, and mdns".into(),
            detail: "Headset Wi-Fi connection and mDNS discovery require TCP/UDP 9757 and mDNS.".into(),
            action_id: Some("open_wivrn_ports".into()),
            action_label: Some("Open WiVRn Ports".into()),
            command_hint: Some("sudo firewall-cmd --permanent --add-port=9757/tcp --add-port=9757/udp --add-service=mdns && sudo firewall-cmd --reload".into()),
        };
    }

    CheckResult {
        check_id: "firewall".into(),
        title: "Firewall (WiVRn Ports)".into(),
        status: "ok".into(),
        summary: "No blocking UFW/firewalld service active".into(),
        detail: "WiVRn (9757/tcp, 9757/udp) and mDNS (5353/udp) are not blocked by UFW or firewalld.".into(),
        action_id: None,
        action_label: None,
        command_hint: None,
    }
}

fn check_wivrn_rt_prio() -> CheckResult {
    let (ok, srv) = has_wivrn_cap_sys_nice();
    if srv.is_empty() {
        return CheckResult {
            check_id: "wivrn_rt".into(),
            title: "VR Frame Pacing (CAP_SYS_NICE)".into(),
            status: "ok".into(),
            summary: "Skipped (wivrn-server not installed)".into(),
            detail: "Real-time compositor priority is checked once wivrn-server is installed.".into(),
            action_id: None,
            action_label: None,
            command_hint: None,
        };
    }
    if ok {
        return CheckResult {
            check_id: "wivrn_rt".into(),
            title: "VR Frame Pacing (CAP_SYS_NICE)".into(),
            status: "ok".into(),
            summary: "Real-time compositor priority enabled (cap_sys_nice)".into(),
            detail: format!("{srv} has cap_sys_nice=eip for stutter-free Vulkan VR frame pacing."),
            action_id: None,
            action_label: None,
            command_hint: None,
        };
    }
    CheckResult {
        check_id: "wivrn_rt".into(),
        title: "VR Frame Pacing (CAP_SYS_NICE)".into(),
        status: "warn".into(),
        summary: "cap_sys_nice not set on wivrn-server (may cause VR microstutters)".into(),
        detail: format!("Granting cap_sys_nice=eip lets {srv} acquire high-priority Vulkan queues and real-time threads."),
        action_id: Some("grant_cap_sys_nice".into()),
        action_label: Some("Enable Real-Time Priority".into()),
        command_hint: Some(format!("sudo setcap cap_sys_nice=eip {srv}")),
    }
}

fn check_headset_tools(distro: &str) -> CheckResult {
    let adb = find_adb_bin();
    let scrcpy = find_scrcpy_bin();
    if let (Some(adb), Some(scrcpy)) = (adb.as_ref(), scrcpy.as_ref()) {
        return CheckResult {
            check_id: "headset_tools".into(),
            title: "Headset Tools (ADB & scrcpy)".into(),
            status: "ok".into(),
            summary: "ADB and scrcpy ready for headset telemetry & OBS mirror".into(),
            detail: format!("adb: {adb}\nscrcpy: {scrcpy}"),
            action_id: None,
            action_label: None,
            command_hint: None,
        };
    }
    let mut missing = Vec::new();
    if scrcpy.is_none() {
        missing.push("scrcpy");
    }
    if adb.is_none() {
        missing.push("adb");
    }
    let hint = if adb.is_none() {
        pkg_hint(distro, "android-tools", "android-tools", "adb")
    } else {
        "vr-deck headset --install-scrcpy".into()
    };
    CheckResult {
        check_id: "headset_tools".into(),
        title: "Headset Tools (ADB & scrcpy)".into(),
        status: "warn".into(),
        summary: format!(
            "Missing {} (needed for headset status & OBS mirroring)",
            missing.join(", ")
        ),
        detail: "Click Fix Automatically or run Setup Wizard to install scrcpy & ADB automatically.".into(),
        action_id: Some("install_scrcpy".into()),
        action_label: Some("Install scrcpy & ADB".into()),
        command_hint: Some(hint),
    }
}

pub fn run_preflight_checks(cfg: &AppConfig) -> Vec<CheckResult> {
    let distro = detect_distro_id();
    vec![
        check_wivrn(&distro),
        check_wivrn_rt_prio(),
        check_wayvr(cfg),
        check_headset_tools(&distro),
        check_slimevr(cfg),
        check_bluetooth(cfg),
        check_rapl(),
        check_gpu_and_hmd(&distro),
        check_wivrn_hook(),
        check_steam_vr(cfg),
        check_firewall(),
        check_build_deps(cfg),
    ]
}

pub fn open_wivrn_firewall_ports() -> (bool, String) {
    let script = if systemd_unit_active("ufw") {
        let (ok, _) = ufw_allows_wivrn();
        if ok == Some(true) {
            return (true, "UFW already allows WiVRn ports.".into());
        }
        "ufw allow 9757/tcp && ufw allow 9757/udp && ufw allow 5353/udp"
    } else if systemd_unit_active("firewalld") {
        "firewall-cmd --permanent --add-port=9757/tcp --add-port=9757/udp --add-service=mdns && firewall-cmd --reload"
    } else {
        return (true, "No active UFW or firewalld service detected.".into());
    };

    if which("pkexec").is_none() {
        return (
            false,
            "pkexec not found; open ports 9757/tcp, 9757/udp, 5353/udp with sudo.".into(),
        );
    }
    match Command::new("pkexec").args(["sh", "-c", script]).output() {
        Ok(o) if o.status.success() => (
            true,
            "Opened WiVRn ports (9757/tcp, 9757/udp, 5353/udp).".into(),
        ),
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            (
                false,
                if err.is_empty() {
                    format!("pkexec exit {:?}", o.status.code())
                } else {
                    err
                },
            )
        }
        Err(e) => (false, format!("Cannot run pkexec: {e}")),
    }
}

pub fn apply_rapl_permission_fix() -> (bool, String) {
    if is_rapl_readable() {
        return (true, "RAPL CPU power access is already configured.".into());
    }
    if which("pkexec").is_none() {
        return (
            false,
            "pkexec not found; configure /etc/tmpfiles.d/rapl-read.conf with sudo.".into(),
        );
    }
    let script = "printf 'z /sys/class/powercap/intel-rapl:0/energy_uj 0444 root root -\\n' > /etc/tmpfiles.d/rapl-read.conf && systemd-tmpfiles --create /etc/tmpfiles.d/rapl-read.conf";
    match Command::new("pkexec").args(["sh", "-c", script]).output() {
        Ok(o) if o.status.success() => (
            true,
            "Granted read access to RAPL (/etc/tmpfiles.d/rapl-read.conf).".into(),
        ),
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            (
                false,
                if err.is_empty() {
                    format!("pkexec exit {:?}", o.status.code())
                } else {
                    err
                },
            )
        }
        Err(e) => (false, format!("Cannot run pkexec: {e}")),
    }
}
