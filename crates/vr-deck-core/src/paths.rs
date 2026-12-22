//! Dynamic XDG paths, runtime discovery helpers, experimental config isolation, and atomic file I/O.

use anyhow::Result;
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn xdg_config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
}

pub fn xdg_state_home() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local").join("state"))
}

pub fn xdg_data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local").join("share"))
}

pub fn xdg_runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let uid = unsafe { libc::geteuid() };
            PathBuf::from(format!("/run/user/{uid}"))
        })
}

/// Config directory: honors `VR_DECK_CONFIG_DIR` for isolated testing,
/// defaulting to `~/.config/vr-deck`.
pub fn config_dir() -> PathBuf {
    if let Some(custom) = std::env::var_os("VR_DECK_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(custom);
    }
    xdg_config_home().join("vr-deck")
}

/// True when using an isolated experimental config directory (not the live `~/.config/vr-deck`).
pub fn is_isolated_config() -> bool {
    config_dir() != xdg_config_home().join("vr-deck")
}

pub fn config_file() -> PathBuf {
    config_dir().join("config.json")
}

pub fn games_file() -> PathBuf {
    config_dir().join("games.json")
}

pub fn ui_settings_file() -> PathBuf {
    config_dir().join("ui.json")
}

/// Per-runtime isolated `openvrpaths.vrpath` used ONLY by games explicitly opted in.
pub fn isolated_vrpath_file(runtime_kind: &str) -> PathBuf {
    let safe: String = runtime_kind
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let safe = if safe.is_empty() {
        "xrizer".to_string()
    } else {
        safe
    };
    config_dir().join(format!("openvr-{safe}.vrpath"))
}

pub fn legacy_hr_osc_dir() -> PathBuf {
    xdg_config_home().join("hr-osc")
}

pub fn legacy_miband7_file() -> PathBuf {
    legacy_hr_osc_dir().join("miband7.json")
}

pub fn legacy_pulsoid_file() -> PathBuf {
    legacy_hr_osc_dir().join("pulsoid_token")
}

pub fn wivrn_config_file() -> PathBuf {
    xdg_config_home().join("wivrn").join("config.json")
}

pub fn wayvr_config_dir() -> PathBuf {
    xdg_config_home().join("wayvr")
}

pub fn wivrn_session_script() -> PathBuf {
    home_dir().join(".local").join("bin").join("wivrn-session.sh")
}

pub fn autostart_file() -> PathBuf {
    xdg_config_home()
        .join("autostart")
        .join("vr-deck.desktop")
}

/// Runtime state directory (locks, IPC socket, logs).
pub fn state_dir() -> PathBuf {
    let dir = if let Some(custom) = std::env::var_os("VR_DECK_STATE_DIR").filter(|v| !v.is_empty())
    {
        PathBuf::from(custom)
    } else if std::env::var_os("VR_DECK_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .is_some()
    {
        config_dir().join("state")
    } else {
        xdg_state_home().join("wivrn")
    };
    let _ = fs::create_dir_all(&dir);
    dir
}

/// WayVR overlay log written by wayvr-overlay.service.
pub fn wayvr_log_path() -> PathBuf {
    xdg_state_home().join("wivrn").join("wayvr.log")
}

pub fn osc_log_path() -> PathBuf {
    state_dir().join("vr-deck-osc.log")
}

pub fn gui_log_path() -> PathBuf {
    state_dir().join("vr-deck-gui.log")
}

pub fn gui_pid_path() -> PathBuf {
    state_dir().join("vr-deck-gui.pid")
}

pub fn gui_lock_path() -> PathBuf {
    state_dir().join("vr-deck-gui.lock")
}

pub fn gui_socket_path() -> PathBuf {
    state_dir().join("vr-deck-gui.sock")
}

pub fn ble_lock_path() -> PathBuf {
    xdg_runtime_dir().join("vr-deck-ble.lock")
}

/// Machine-global lock for the VRChat OSC bridge (UDP 9000 is shared across all configs/instances).
pub fn osc_lock_path() -> PathBuf {
    xdg_runtime_dir().join("vr-deck-osc.lock")
}

pub fn audio_state_file() -> PathBuf {
    state_dir().join("vr-deck-audio.json")
}

pub fn openxr_active_runtime_file() -> PathBuf {
    xdg_config_home()
        .join("openxr")
        .join("1")
        .join("active_runtime.json")
}

pub fn openvr_paths_file() -> PathBuf {
    xdg_config_home().join("openvr").join("openvrpaths.vrpath")
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~" {
        return home_dir();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return home_dir().join(rest);
    }
    PathBuf::from(raw)
}

pub fn is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    fs::metadata(path)
        .map(|m| (m.permissions().mode() & 0o111) != 0)
        .unwrap_or(false)
}

pub fn which(cmd: &str) -> Option<PathBuf> {
    if cmd.is_empty() {
        return None;
    }
    if cmd.contains('/') {
        let p = expand_tilde(cmd);
        return if is_executable(&p) { Some(p) } else { None };
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(cmd);
        if is_executable(&cand) {
            return Some(cand);
        }
    }
    None
}

/// Return candidate Steam installation root directories (native & Flatpak).
pub fn steam_root_dirs() -> Vec<PathBuf> {
    let candidates = [
        xdg_data_home().join("Steam"),
        home_dir().join(".local").join("share").join("Steam"),
        home_dir().join(".steam").join("steam"),
        home_dir()
            .join(".var")
            .join("app")
            .join("com.valvesoftware.Steam")
            .join("data")
            .join("Steam"),
    ];
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for p in candidates {
        if !p.is_dir() {
            continue;
        }
        let real = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if seen.insert(real) {
            out.push(p);
        }
    }
    out
}

/// Locate WiVRn's installed OpenXR manifest (`openxr_wivrn.json`).
pub fn find_wivrn_openxr_manifest() -> Option<PathBuf> {
    let candidates = [
        xdg_data_home()
            .join("openxr")
            .join("1")
            .join("openxr_wivrn.json"),
        home_dir()
            .join(".local")
            .join("share")
            .join("openxr")
            .join("1")
            .join("openxr_wivrn.json"),
        PathBuf::from("/usr/local/share/openxr/1/openxr_wivrn.json"),
        PathBuf::from("/usr/share/openxr/1/openxr_wivrn.json"),
    ];
    let mut seen = HashSet::new();
    for p in candidates {
        if seen.insert(p.clone()) && p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Locate an installed xrizer OpenVR->OpenXR translation layer.
pub fn find_xrizer_dir() -> Option<PathBuf> {
    let candidates = [
        xdg_data_home().join("xrizer"),
        home_dir().join(".local").join("share").join("xrizer"),
        PathBuf::from("/opt/xrizer"),
        PathBuf::from("/usr/lib/xrizer"),
        PathBuf::from("/usr/local/lib/xrizer"),
    ];
    let mut seen = HashSet::new();
    for p in candidates {
        if seen.insert(p.clone()) && p.join("bin").join("linux64").join("vrclient.so").is_file() {
            return Some(p);
        }
    }
    None
}

/// Locate an installed OpenComposite OpenVR->OpenXR translation layer.
pub fn find_opencomposite_dir() -> Option<PathBuf> {
    let candidates = [
        xdg_data_home().join("opencomposite"),
        home_dir()
            .join(".local")
            .join("share")
            .join("opencomposite"),
        PathBuf::from("/opt/opencomposite"),
        PathBuf::from("/opt/OpenComposite"),
        PathBuf::from("/usr/lib/opencomposite"),
        PathBuf::from("/usr/lib/OpenComposite"),
        PathBuf::from("/usr/local/lib/OpenComposite"),
    ];
    let mut seen = HashSet::new();
    for p in candidates {
        if seen.insert(p.clone()) && p.join("bin").join("linux64").join("vrclient.so").is_file() {
            return Some(p);
        }
    }
    None
}

/// Atomically write UTF-8 text using a unique temp file in the target directory.
/// Sets permissions on the temp file *before* writing content so secrets are never exposed.
pub fn atomic_write_text(
    path: &Path,
    content: &str,
    mode: u32,
    dir_mode: Option<u32>,
) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    if let Some(dm) = dir_mode {
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(dm));
    }
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("vr-deck");
    let tmp_path = parent.join(format!(".{fname}.{}.tmp", Uuid::new_v4().simple()));

    let write_res = (|| -> Result<()> {
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(mode)
            .open(&tmp_path)?;
        let _ = f.set_permissions(fs::Permissions::from_mode(mode));
        f.write_all(content.as_bytes())?;
        f.flush()?;
        let _ = f.sync_all();
        drop(f);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}
