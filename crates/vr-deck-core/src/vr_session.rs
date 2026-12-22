//! VR runtime/process controller, compact wivrn-session.sh generator, PipeWire audio guard, and log tailers.

use crate::assets::WAYVR_DEFAULT_CONFIG_JSON5;
use crate::config::AppConfig;
use crate::games::{
    build_game_env_vars, ensure_isolated_vrpath, load_games, steam_launch_command_for_game,
    GameEntry,
};
use crate::paths::{
    atomic_write_text, audio_state_file, ble_lock_path, expand_tilde, find_wivrn_openxr_manifest,
    find_xrizer_dir, gui_lock_path, gui_pid_path, gui_socket_path, home_dir, is_executable,
    openxr_active_runtime_file, osc_lock_path, osc_log_path, wayvr_config_dir, wayvr_log_path,
    which, wivrn_config_file, wivrn_session_script, xdg_runtime_dir,
};
use crate::performance::{
    apply_wivrn_performance_config, build_wivrn_server_env, set_power_profile,
};
use crate::preflight::{detect_gpu_vendor, resolve_bin, resolve_wayvr_bin};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{symlink, MetadataExt, OpenOptionsExt};
use std::os::unix::io::{AsRawFd, IntoRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static LOCK_GUARD: Mutex<LockFds> = Mutex::new(LockFds {
    gui_fd: None,
    ble_fd: None,
    osc_fd: None,
});

struct LockFds {
    gui_fd: Option<RawFd>,
    ble_fd: Option<RawFd>,
    osc_fd: Option<RawFd>,
}

fn send_gui_ipc(sock_path: &Path, message: &[u8]) -> bool {
    let Ok(mut stream) = UnixStream::connect(sock_path) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(700)));
    stream.write_all(message).is_ok()
}

/// Acquire the kernel-enforced single-instance GUI lock; wake existing instance if held.
pub fn try_activate_existing_gui(show: bool) -> bool {
    let lock_path = gui_lock_path();
    let sock_path = gui_socket_path();

    let mut guard = LOCK_GUARD.lock().unwrap();
    if guard.gui_fd.is_some() {
        return false;
    }
    if let Some(p) = lock_path.parent() {
        let _ = fs::create_dir_all(p);
    }
    let Ok(file) = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
    else {
        return false;
    };
    let fd = file.into_raw_fd();
    let rc = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        unsafe { libc::close(fd) };
        let cmd: &[u8] = if show { b"SHOW\n" } else { b"PING\n" };
        for attempt in 0..4 {
            if send_gui_ipc(&sock_path, cmd) {
                break;
            }
            if attempt < 3 {
                std::thread::sleep(Duration::from_millis(150));
            }
        }
        return true;
    }

    let pid_str = format!("{}\n", std::process::id());
    unsafe {
        libc::ftruncate(fd, 0);
        libc::write(fd, pid_str.as_ptr() as *const libc::c_void, pid_str.len());
    }
    guard.gui_fd = Some(fd);

    let _ = fs::remove_file(&sock_path);
    let _ = fs::remove_file(gui_pid_path());
    false
}

/// Release the GUI instance lock and remove pid/socket files on clean shutdown.
pub fn release_gui_instance_lock() {
    let mut guard = LOCK_GUARD.lock().unwrap();
    if let Some(fd) = guard.gui_fd.take() {
        unsafe {
            libc::flock(fd, libc::LOCK_UN);
            libc::close(fd);
        }
    }
    let _ = fs::remove_file(gui_pid_path());
    let _ = fs::remove_file(gui_socket_path());
}

/// Return true iff another live VR Deck GUI process currently holds the instance lock.
pub fn is_gui_running() -> bool {
    {
        let guard = LOCK_GUARD.lock().unwrap();
        if guard.gui_fd.is_some() {
            return true;
        }
    }
    let lock_path = gui_lock_path();
    if !lock_path.exists() {
        return false;
    }
    let Ok(file) = OpenOptions::new().read(true).write(true).open(&lock_path) else {
        return false;
    };
    let fd = file.as_raw_fd();
    let rc = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        return true;
    }
    unsafe {
        libc::flock(fd, libc::LOCK_UN);
    }
    false
}

/// Acquire an exclusive non-blocking lock for BLE HR polling across processes.
pub fn try_acquire_ble_lock() -> bool {
    let mut guard = LOCK_GUARD.lock().unwrap();
    if guard.ble_fd.is_some() {
        return true;
    }
    let lock_path = ble_lock_path();
    if let Some(p) = lock_path.parent() {
        let _ = fs::create_dir_all(p);
    }
    let Ok(file) = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
    else {
        return false;
    };
    let fd = file.into_raw_fd();
    let rc = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        unsafe { libc::close(fd) };
        return false;
    }
    let pid_str = format!("{}\n", std::process::id());
    unsafe {
        libc::ftruncate(fd, 0);
        libc::write(fd, pid_str.as_ptr() as *const libc::c_void, pid_str.len());
    }
    guard.ble_fd = Some(fd);
    true
}

pub fn release_ble_lock() {
    let mut guard = LOCK_GUARD.lock().unwrap();
    if let Some(fd) = guard.ble_fd.take() {
        unsafe {
            libc::flock(fd, libc::LOCK_UN);
            libc::close(fd);
        }
    }
}

/// Acquire a machine-global exclusive non-blocking lock for the OSC bridge.
/// Prevents two OSC engines (e.g. background `vr-deck-osc.service` + GUI) from
/// simultaneously sending conflicting VRChat chatbox/HR packets.
pub fn try_acquire_osc_lock() -> bool {
    let mut guard = LOCK_GUARD.lock().unwrap();
    if guard.osc_fd.is_some() {
        return true;
    }
    let lock_path = osc_lock_path();
    if let Some(p) = lock_path.parent() {
        let _ = fs::create_dir_all(p);
    }
    let Ok(file) = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
    else {
        return false;
    };
    let fd = file.into_raw_fd();
    let rc = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        unsafe { libc::close(fd) };
        return false;
    }
    let pid_str = format!("{}\n", std::process::id());
    unsafe {
        libc::ftruncate(fd, 0);
        libc::write(fd, pid_str.as_ptr() as *const libc::c_void, pid_str.len());
    }
    guard.osc_fd = Some(fd);
    true
}

pub fn release_osc_lock() {
    let mut guard = LOCK_GUARD.lock().unwrap();
    if let Some(fd) = guard.osc_fd.take() {
        unsafe {
            libc::flock(fd, libc::LOCK_UN);
            libc::close(fd);
        }
    }
}

fn sh_quote(s: &str) -> String {
    shlex::try_quote(s)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| format!("'{}'", s.replace('\'', "'\\''")))
}

fn sh_path_expr(raw_path: &str) -> String {
    let p = raw_path.trim();
    if let Some(rest) = p.strip_prefix("~/") {
        format!("\"$HOME\"/{}", sh_quote(rest))
    } else {
        sh_quote(p)
    }
}

fn format_detached_sh_cmd(raw_cmd: &str, var_name: &str, pgrep_pattern: &str) -> Option<String> {
    let text = raw_cmd.trim();
    if text.is_empty() {
        return None;
    }
    let parts = shlex::split(text)
        .unwrap_or_else(|| text.split_whitespace().map(str::to_string).collect());
    if parts.is_empty() {
        return None;
    }
    let exe = &parts[0];
    let args: String = parts[1..]
        .iter()
        .map(|a| sh_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    let args_sfx = if args.is_empty() {
        String::new()
    } else {
        format!(" {args}")
    };
    let (expr, check) = if exe.contains('/') || exe.starts_with('~') {
        (sh_path_expr(exe), format!("[ -x \"${var_name}\" ]"))
    } else {
        (
            sh_quote(exe),
            format!("command -v \"${var_name}\" >/dev/null 2>&1"),
        )
    };
    Some(format!(
        "{var_name}={expr}; {check} && ! pgrep -f {} >/dev/null 2>&1 && nohup \"${var_name}\"{args_sfx} >/dev/null 2>&1 &",
        sh_quote(pgrep_pattern)
    ))
}

fn resolve_auto_launch_cmd(cfg: &AppConfig) -> String {
    let games = load_games(None);
    let chosen = if !cfg.auto_launch_game_id.is_empty() {
        games.iter().find(|g| g.id == cfg.auto_launch_game_id)
    } else {
        None
    }
    .or_else(|| games.iter().find(|g| g.auto_launch_on_connect));

    if let Some(g) = chosen {
        return steam_launch_command_for_game(g);
    }
    cfg.steam_launch_cmd.trim().to_string()
}

/// Render a tightly compressed, injection-safe POSIX `wivrn-session.sh` from current config.
pub fn render_compact_wivrn_session_sh(cfg: &AppConfig) -> String {
    let mut lines = vec![
        "#!/bin/sh".to_string(),
        r#"D="${XDG_STATE_HOME:-$HOME/.local/state}/wivrn"; mkdir -p "$D""#.to_string(),
        r#"u(){ systemctl --user stop "$1" 2>/dev/null || true; systemctl --user reset-failed "$1" 2>/dev/null || true; }"#.to_string(),
    ];

    if cfg.auto_start_wayvr {
        lines.push(
            r#"[ -n "$WAYLAND_DISPLAY" ] && command -v gdbus >/dev/null 2>&1 && gdbus call --session --dest org.freedesktop.portal.Desktop --object-path /org/freedesktop/portal/desktop --method org.freedesktop.DBus.Properties.Get org.freedesktop.portal.ScreenCast AvailableSourceTypes 2>/dev/null | grep -q "uint32 0" && { for p in xdg-desktop-portal-gnome xdg-desktop-portal-kde xdg-desktop-portal-hyprland xdg-desktop-portal-wlr; do systemctl --user is-active --quiet "$p" && systemctl --user restart "$p" 2>/dev/null || true; done; systemctl --user restart xdg-desktop-portal 2>/dev/null || true; }"#.to_string(),
        );
        let lang_env = std::env::var("LANG")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if cfg.language == "ru" {
                    "ru_RU.UTF-8".into()
                } else {
                    String::new()
                }
            });
        let lang_flag = if lang_env.is_empty() {
            String::new()
        } else {
            format!("-E LANG={} ", sh_quote(&lang_env))
        };
        lines.push(format!(
            r#"u wayvr-overlay.service; : >"$D/wayvr.log"; B={}; [ -x "$B" ] || B=$(command -v wayvr || true); [ -n "$B" ] && [ -x "$B" ] && systemd-run --user --unit=wayvr-overlay --collect {lang_flag}-E PATH="$HOME/.local/bin:${{PATH:-/usr/local/sbin:/usr/local/bin:/usr/bin}}" "$B" -l "$D/wayvr.log" --openxr --replace --wait"#,
            sh_path_expr(&cfg.wayvr_bin)
        ));
    }

    if !cfg.companion_cmd.trim().is_empty() {
        let c_parts = shlex::split(cfg.companion_cmd.trim()).unwrap_or_else(|| {
            cfg.companion_cmd
                .split_whitespace()
                .map(str::to_string)
                .collect()
        });
        if !c_parts.is_empty() {
            let exe0 = Path::new(&c_parts[0])
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&c_parts[0]);
            let c_pat = if exe0 == "flatpak" && c_parts.len() >= 3 {
                c_parts[2].as_str()
            } else {
                exe0
            };
            if let Some(line) = format_detached_sh_cmd(&cfg.companion_cmd, "C", c_pat) {
                lines.push(line);
            }
        }
    }

    if cfg.auto_start_slimevr && !cfg.slimevr_cmd.trim().is_empty() {
        let scmd = cfg.slimevr_cmd.trim();
        let s_pat = if scmd.starts_with("flatpak ") {
            r"dev\.slimevr\.SlimeVR"
        } else {
            "slimevr"
        };
        if let Some(line) = format_detached_sh_cmd(scmd, "S", s_pat) {
            lines.push(line);
        }
    }

    if cfg.auto_start_osc {
        lines.push(
            r#"VD=$(command -v vr-deck || echo "$HOME/.local/bin/vr-deck"); RD="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"; gui_up=0; if command -v flock >/dev/null 2>&1; then for lf in "$D/vr-deck-gui.lock" "$RD/vr-deck-osc.lock"; do [ -f "$lf" ] && { flock -n "$lf" true 2>/dev/null || gui_up=1; }; done; fi; if [ -x "$VD" ] && [ "$gui_up" -eq 0 ]; then u vr-deck-osc.service; u hr-osc-bridge.service; : >"$D/vr-deck-osc.log"; systemd-run --user --unit=vr-deck-osc --collect -p StandardOutput=append:"$D/vr-deck-osc.log" -p StandardError=append:"$D/vr-deck-osc.log" "$VD" --osc-only; fi"#.to_string(),
        );
    }

    if cfg.auto_launch_game {
        let raw_game = resolve_auto_launch_cmd(cfg);
        if !raw_game.is_empty() {
            let g_parts = shlex::split(&raw_game).unwrap_or_else(|| {
                raw_game.split_whitespace().map(str::to_string).collect()
            });
            if !g_parts.is_empty() {
                let game_exec = g_parts
                    .iter()
                    .map(|p| sh_quote(p))
                    .collect::<Vec<_>>()
                    .join(" ");
                lines.push(format!("exec {game_exec}"));
            }
        }
    }

    format!("{}\n", lines.join("\n"))
}

/// Write compact `wivrn-session.sh` and wire `~/.config/wivrn/config.json` to launch it.
pub fn write_compact_wivrn_session_sh(
    cfg: &AppConfig,
    script_path: Option<&Path>,
) -> (bool, String) {
    let default_script = wivrn_session_script();
    let target_script = script_path.unwrap_or(&default_script);
    if let Err(e) = atomic_write_text(
        target_script,
        &render_compact_wivrn_session_sh(cfg),
        0o755,
        None,
    ) {
        return (false, format!("Cannot write {}: {e}", target_script.display()));
    }

    let wivrn_cfg = wivrn_config_file();
    let gpu_vendor = detect_gpu_vendor();
    let default_encoder = if gpu_vendor == "amd" || gpu_vendor == "intel" {
        "vaapi"
    } else {
        "nvenc"
    };
    let mut data: serde_json::Map<String, serde_json::Value> = serde_json::json!({
        "encoder": default_encoder,
        "debug-gui": false,
        "hid-forwarding": false,
        "lh-stick-deadzone": 0.0,
        "use-steamvr-lh": false,
    })
    .as_object()
    .unwrap()
    .clone();

    if wivrn_cfg.is_file() {
        match fs::read_to_string(&wivrn_cfg) {
            Ok(raw_text) => {
                match serde_json::from_str::<serde_json::Value>(&raw_text) {
                    Ok(serde_json::Value::Object(map)) => data = map,
                    _ => return (false, format!("Invalid {}", wivrn_cfg.display())),
                }
                let bak = wivrn_cfg.with_extension("json.bak-before-vr-deck");
                if !bak.exists() {
                    let _ = atomic_write_text(&bak, &raw_text, 0o644, None);
                }
            }
            Err(e) => return (false, format!("Invalid {}: {e}", wivrn_cfg.display())),
        }
    }

    data.insert(
        "application".into(),
        serde_json::json!([target_script.to_string_lossy()]),
    );
    if cfg.wivrn_codec == "auto" {
        data.insert(
            "encoder".into(),
            serde_json::Value::String(default_encoder.into()),
        );
        data.remove("bit-depth");
    } else {
        data.insert(
            "encoder".into(),
            serde_json::json!({"encoder": default_encoder, "codec": cfg.wivrn_codec}),
        );
        data.insert(
            "bit-depth".into(),
            serde_json::Value::from(if cfg.wivrn_bit_depth >= 10 { 10 } else { 8 }),
        );
    }

    if cfg.per_game_vr_isolation {
        data.insert("openvr-compat-path".into(), serde_json::Value::Null);
    } else if !data.contains_key("openvr-compat-path") {
        if let Some(xr_dir) = find_xrizer_dir() {
            data.insert(
                "openvr-compat-path".into(),
                serde_json::Value::String(xr_dir.to_string_lossy().to_string()),
            );
        }
    }

    let serialized = match serde_json::to_string_pretty(&data) {
        Ok(s) => format!("{s}\n"),
        Err(e) => return (false, format!("Cannot serialize wivrn config: {e}")),
    };
    if let Err(e) = atomic_write_text(&wivrn_cfg, &serialized, 0o644, None) {
        return (false, format!("Cannot write {}: {e}", wivrn_cfg.display()));
    }
    let _ = apply_wivrn_performance_config(cfg);
    (
        true,
        format!(
            "Updated compact {} and wired {}",
            target_script.display(),
            wivrn_cfg.display()
        ),
    )
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VrStatus {
    pub wivrn_server_active: bool,
    pub wivrn_dashboard_active: bool,
    pub headset_connected: bool,
    pub wayvr_active: bool,
    pub vrchat_active: bool,
    pub slimevr_active: bool,
    pub companion_active: bool,
    pub external_osc_active: bool,
    pub running_game_ids: Vec<String>,
}

pub fn read_proc_entries() -> Vec<(i32, String, String)> {
    let mut entries = Vec::new();
    let my_pid = std::process::id() as i32;
    let Ok(rd) = fs::read_dir("/proc") else {
        return entries;
    };
    for de in rd.flatten() {
        let name = de.file_name();
        let Some(s) = name.to_str() else {
            continue;
        };
        let Ok(pid) = s.parse::<i32>() else {
            continue;
        };
        if pid == my_pid {
            continue;
        }
        let base = de.path();
        let Ok(comm_raw) = fs::read(base.join("comm")) else {
            continue;
        };
        let comm = String::from_utf8_lossy(&comm_raw)
            .trim_end_matches(['\n', '\r'])
            .to_string();
        let cmdline = fs::read(base.join("cmdline"))
            .map(|bytes| {
                let mapped: Vec<u8> = bytes
                    .into_iter()
                    .map(|b| if b == 0 { b' ' } else { b })
                    .collect();
                String::from_utf8_lossy(&mapped).trim().to_string()
            })
            .unwrap_or_default();
        entries.push((pid, comm, cmdline));
    }
    entries
}

fn proc_has_comm(name: &str) -> bool {
    read_proc_entries().iter().any(|(_, comm, _)| comm == name)
}

fn proc_matches_executable(target_name: &str, procs: &[(i32, String, String)]) -> bool {
    let needle = target_name.to_ascii_lowercase();
    for (_, comm, cmd) in procs {
        if comm.to_ascii_lowercase() == needle {
            return true;
        }
        if cmd.is_empty() {
            continue;
        }
        if let Some(first) = cmd.split_whitespace().next() {
            let base = Path::new(first)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(first)
                .to_ascii_lowercase();
            if base == needle {
                return true;
            }
        }
        if needle.contains('.') && cmd.to_ascii_lowercase().contains(&needle) {
            return true;
        }
    }
    false
}

fn systemd_units_active(units: &[&str]) -> HashMap<String, bool> {
    let mut res: HashMap<String, bool> = units.iter().map(|&u| (u.to_string(), false)).collect();
    if which("systemctl").is_none() {
        return res;
    }
    if let Ok(out) = Command::new("systemctl")
        .arg("--user")
        .arg("is-active")
        .args(units)
        .output()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        for (&u, line) in units.iter().zip(text.lines()) {
            res.insert(u.to_string(), line.trim() == "active");
        }
    }
    res
}

fn systemd_user_active(unit: &str) -> bool {
    *systemd_units_active(&[unit]).get(unit).unwrap_or(&false)
}

fn systemd_reset_stop(unit: &str) {
    if which("systemctl").is_none() {
        return;
    }
    let _ = Command::new("systemctl")
        .args(["--user", "stop", unit])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = Command::new("systemctl")
        .args(["--user", "reset-failed", unit])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Return true when WiVRn reports `HeadsetConnected=true` over D-Bus (`io.github.wivrn.Server`).
pub fn is_headset_connected(wivrn_running: Option<bool>) -> bool {
    if wivrn_running == Some(false) {
        return false;
    }
    if wivrn_running.is_none() && !proc_has_comm("wivrn-server") {
        return false;
    }
    if which("gdbus").is_some() {
        if let Ok(out) = Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--dest",
                "io.github.wivrn.Server",
                "--object-path",
                "/io/github/wivrn/Server",
                "--method",
                "org.freedesktop.DBus.Properties.Get",
                "io.github.wivrn.Server",
                "HeadsetConnected",
            ])
            .output()
        {
            if out.status.success() {
                return String::from_utf8_lossy(&out.stdout)
                    .to_ascii_lowercase()
                    .contains("true");
            }
        }
    }
    false
}

fn game_is_running(game: &GameEntry, procs: &[(i32, String, String)]) -> bool {
    if !game.process_match.is_empty() {
        let needle = game.process_match.to_ascii_lowercase();
        return procs.iter().any(|(_, comm, cmd)| {
            comm.to_ascii_lowercase().contains(&needle) || cmd.to_ascii_lowercase().contains(&needle)
        });
    }
    if game.source == "custom" && !game.launch_cmd.is_empty() {
        let parts = shlex::split(&game.launch_cmd).unwrap_or_else(|| {
            game.launch_cmd
                .split_whitespace()
                .map(str::to_string)
                .collect()
        });
        if !parts.is_empty() {
            let exe = Path::new(&parts[0])
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&parts[0]);
            let target = if exe == "flatpak" && parts.len() >= 3 && parts[1] == "run" {
                parts[2].as_str()
            } else {
                exe
            };
            return proc_matches_executable(target, procs);
        }
    }
    false
}

pub fn probe_vr_status(cfg: &AppConfig, games: Option<&[GameEntry]>) -> VrStatus {
    let procs = read_proc_entries();
    let comms: HashSet<&str> = procs.iter().map(|(_, c, _)| c.as_str()).collect();
    let cmdlines_low: Vec<String> = procs
        .iter()
        .map(|(_, _, cmd)| cmd.to_ascii_lowercase())
        .collect();

    let mut companion_active = false;
    if !cfg.companion_cmd.trim().is_empty() {
        let parts = shlex::split(cfg.companion_cmd.trim()).unwrap_or_else(|| {
            cfg.companion_cmd
                .split_whitespace()
                .map(str::to_string)
                .collect()
        });
        if !parts.is_empty() {
            let exe = Path::new(&parts[0])
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&parts[0]);
            let target = if exe == "flatpak" && parts.len() >= 3 && parts[1] == "run" {
                parts[2].as_str()
            } else {
                exe
            };
            companion_active = proc_matches_executable(target, &procs);
        }
    }

    let rt_dir = xdg_runtime_dir();
    let slimevr_active = rt_dir.join("SlimeVRRpc").exists()
        || proc_matches_executable("slimevr", &procs)
        || proc_matches_executable("slimevr-server", &procs)
        || cmdlines_low.iter().any(|c| c.contains("dev.slimevr.slimevr"));

    let mut running_ids = Vec::new();
    if let Some(glist) = games {
        for g in glist {
            if game_is_running(g, &procs) {
                running_ids.push(g.id.clone());
            }
        }
    }

    let units = systemd_units_active(&[
        "wayvr-overlay.service",
        "vr-deck-osc.service",
        "hr-osc-bridge.service",
    ]);
    let wivrn_srv = comms.contains("wivrn-server");
    VrStatus {
        wivrn_server_active: wivrn_srv,
        wivrn_dashboard_active: comms.contains("wivrn-dashboard")
            || proc_matches_executable("wivrn-dashboard", &procs),
        headset_connected: is_headset_connected(Some(wivrn_srv)),
        wayvr_active: *units.get("wayvr-overlay.service").unwrap_or(&false)
            || comms.contains("wayvr"),
        vrchat_active: cmdlines_low.iter().any(|c| c.contains("vrchat.exe")),
        slimevr_active,
        companion_active,
        external_osc_active: *units.get("vr-deck-osc.service").unwrap_or(&false)
            || *units.get("hr-osc-bridge.service").unwrap_or(&false),
        running_game_ids: running_ids,
    }
}

fn ensure_screencast_portal() {
    if std::env::var_os("WAYLAND_DISPLAY").is_none()
        || which("gdbus").is_none()
        || which("systemctl").is_none()
    {
        return;
    }
    if let Ok(out) = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
            "--method",
            "org.freedesktop.DBus.Properties.Get",
            "org.freedesktop.portal.ScreenCast",
            "AvailableSourceTypes",
        ])
        .output()
    {
        if out.status.success()
            && String::from_utf8_lossy(&out.stdout).contains("uint32 0")
        {
            let backends = [
                "xdg-desktop-portal-gnome.service",
                "xdg-desktop-portal-kde.service",
                "xdg-desktop-portal-hyprland.service",
                "xdg-desktop-portal-wlr.service",
            ];
            let active = systemd_units_active(&backends);
            let mut to_restart: Vec<&str> = backends
                .into_iter()
                .filter(|&u| *active.get(u).unwrap_or(&false))
                .collect();
            to_restart.push("xdg-desktop-portal.service");
            let _ = Command::new("systemctl")
                .args(["--user", "restart"])
                .args(&to_restart)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn default_wayvr_timezones(lang: &str) -> Vec<&'static str> {
    let offset_h = chrono::Local::now().offset().local_minus_utc() as f64 / 3600.0;
    if lang == "ru" {
        if offset_h <= 4.0 {
            return vec!["Asia/Krasnoyarsk", "Asia/Vladivostok"];
        }
        if offset_h <= 9.0 {
            return vec!["Europe/Moscow", "Asia/Vladivostok"];
        }
        return vec!["Europe/Moscow", "Asia/Krasnoyarsk"];
    }
    if offset_h < -1.0 {
        vec!["Europe/Paris", "Asia/Tokyo"]
    } else if offset_h < 5.0 {
        vec!["America/New_York", "Asia/Tokyo"]
    } else {
        vec!["Europe/Paris", "America/New_York"]
    }
}

pub fn ensure_wayvr_default_settings(cfg: &AppConfig, force: bool) -> (bool, String) {
    let target = wayvr_config_dir()
        .join("conf.d")
        .join("zz-saved-config.json5");
    if target.exists() && !force {
        return (true, format!("WayVR config already present at {}", target.display()));
    }
    let Ok(serde_json::Value::Object(mut data)) =
        serde_json::from_str::<serde_json::Value>(WAYVR_DEFAULT_CONFIG_JSON5)
    else {
        return (false, "Bundled wayvr-default-config.json5 invalid".into());
    };
    let mut lang = cfg.language.trim().to_ascii_lowercase();
    if lang == "auto" {
        lang = if std::env::var("LANG")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .starts_with("ru")
        {
            "ru".into()
        } else {
            "en".into()
        };
    }
    let tz = default_wayvr_timezones(&lang);
    let lang_name = if lang == "ru" { "Russian" } else { "English" };
    data.insert("language".into(), serde_json::Value::String(lang_name.into()));
    data.insert("timezones".into(), serde_json::json!(tz));
    data.insert("tutorial_graduated".into(), serde_json::Value::Bool(true));
    data.insert("space_drag_unlocked".into(), serde_json::Value::Bool(true));
    data.insert("clock_12h".into(), serde_json::Value::Bool(false));
    data.insert("block_game_input".into(), serde_json::Value::Bool(true));

    let Ok(txt) = serde_json::to_string_pretty(&data) else {
        return (false, "Cannot serialize WayVR config".into());
    };
    match atomic_write_text(&target, &format!("{txt}\n"), 0o644, None) {
        Ok(()) => (
            true,
            format!("Configured WayVR defaults ({lang_name}, {})", tz.join(", ")),
        ),
        Err(e) => (false, format!("Cannot write WayVR config: {e}")),
    }
}

fn terminate_pids(pids: &[i32], timeout_secs: f64) {
    if pids.is_empty() {
        return;
    }
    let mut alive: HashSet<i32> = HashSet::new();
    for &pid in pids {
        if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 {
            alive.insert(pid);
        }
    }
    let deadline = Instant::now() + Duration::from_secs_f64(timeout_secs);
    while !alive.is_empty() && Instant::now() < deadline {
        alive.retain(|pid| Path::new(&format!("/proc/{pid}")).exists());
        if !alive.is_empty() {
            std::thread::sleep(Duration::from_millis(80));
        }
    }
    for pid in alive {
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
    }
}

pub fn start_wayvr_overlay(cfg: &AppConfig) -> (bool, String) {
    let Some(wayvr_bin) = resolve_wayvr_bin(cfg) else {
        return (
            false,
            "WayVR binary not found. Run Setup Wizard to install.".into(),
        );
    };

    let _ = ensure_wayvr_default_settings(cfg, false);
    ensure_screencast_portal();
    let log_file = wayvr_log_path();
    if let Some(p) = log_file.parent() {
        let _ = fs::create_dir_all(p);
    }
    systemd_reset_stop("wayvr-overlay.service");
    let _ = fs::write(&log_file, "");

    let local_bin = home_dir().join(".local/bin").to_string_lossy().to_string();
    let cur_path = std::env::var("PATH")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/sbin:/usr/local/bin:/usr/bin".into());
    let env_path = if cur_path.split(':').any(|p| p == local_bin) {
        cur_path
    } else {
        format!("{local_bin}:{cur_path}")
    };
    let lang_val = std::env::var("LANG")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if cfg.language == "ru" {
                "ru_RU.UTF-8".into()
            } else {
                "en_US.UTF-8".into()
            }
        });

    let mut err = "systemd-run unavailable".to_string();
    if which("systemd-run").is_some() {
        match Command::new("systemd-run")
            .args([
                "--user",
                "--unit=wayvr-overlay",
                "--collect",
                "-E",
                &format!("PATH={env_path}"),
                "-E",
                &format!("LANG={lang_val}"),
                &wayvr_bin.to_string_lossy(),
                "-l",
                &log_file.to_string_lossy(),
                "--openxr",
                "--replace",
                "--wait",
            ])
            .output()
        {
            Ok(out) if out.status.success() => {
                return (
                    true,
                    format!("Started wayvr-overlay.service ({})", wayvr_bin.display()),
                );
            }
            Ok(out) => {
                let s = String::from_utf8_lossy(&out.stderr).trim().to_string();
                err = if s.is_empty() {
                    format!("systemd-run exited {:?}", out.status.code())
                } else {
                    s
                };
            }
            Err(e) => err = e.to_string(),
        }
    }

    match OpenOptions::new().create(true).append(true).open(&log_file) {
        Ok(lf) => {
            let lf2 = lf.try_clone().unwrap_or_else(|_| {
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&log_file)
                    .unwrap()
            });
            let mut cmd = Command::new(&wayvr_bin);
            cmd.args([
                "-l",
                &log_file.to_string_lossy(),
                "--openxr",
                "--replace",
                "--wait",
            ])
            .env("PATH", env_path)
            .stdout(Stdio::from(lf))
            .stderr(Stdio::from(lf2));
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
            match cmd.spawn() {
                Ok(_) => (true, format!("Started WayVR directly ({})", wayvr_bin.display())),
                Err(e) => (
                    false,
                    format!("Cannot start WayVR ({err}; direct fallback failed: {e})"),
                ),
            }
        }
        Err(e) => (
            false,
            format!("Cannot start WayVR ({err}; log file error: {e})"),
        ),
    }
}

pub fn stop_wayvr_overlay() -> (bool, String) {
    systemd_reset_stop("wayvr-overlay.service");
    let stray: Vec<i32> = read_proc_entries()
        .into_iter()
        .filter(|(_, comm, _)| comm == "wayvr")
        .map(|(pid, _, _)| pid)
        .collect();
    terminate_pids(&stray, 2.5);
    (true, "Stopped WayVR overlay".into())
}

pub fn stop_external_osc_units(timeout_secs: f64) {
    let self_pid = std::process::id() as i32;
    for unit in ["vr-deck-osc.service", "hr-osc-bridge.service"] {
        if systemd_user_active(unit) {
            systemd_reset_stop(unit);
        }
    }
    let mut stray: Vec<i32> = read_proc_entries()
        .into_iter()
        .filter(|(pid, _, cmd)| {
            if *pid == self_pid {
                return false;
            }
            let low = cmd.to_ascii_lowercase();
            (low.contains("vr-deck") && low.contains("--osc-only")) || low.contains("vr-deck-osc")
        })
        .map(|(pid, _, _)| pid)
        .collect();
    if let Ok(raw_pid) = fs::read_to_string(osc_lock_path()) {
        if let Ok(pid) = raw_pid.trim().parse::<i32>() {
            if pid > 1 && pid != self_pid && !stray.contains(&pid) {
                if let Ok(cmd_bytes) = fs::read(format!("/proc/{pid}/cmdline")) {
                    let cmd = String::from_utf8_lossy(&cmd_bytes).to_ascii_lowercase();
                    if (cmd.contains("vr-deck") && cmd.contains("--osc-only"))
                        || cmd.contains("vr-deck-osc")
                        || cmd.contains("hr-osc")
                    {
                        stray.push(pid);
                    }
                }
            }
        }
    }
    terminate_pids(&stray, timeout_secs);
}

pub fn start_external_osc_unit(vr_deck_exe: Option<&str>) -> (bool, String) {
    let exe = vr_deck_exe
        .map(str::to_string)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .map(|p| p.to_string_lossy().to_string())
        })
        .or_else(|| resolve_bin("vr-deck"))
        .unwrap_or_else(|| home_dir().join(".local/bin/vr-deck").to_string_lossy().to_string());
    if !is_executable(Path::new(&exe)) {
        return (false, format!("vr-deck executable not found at {exe}"));
    }
    let log_file = osc_log_path();
    stop_external_osc_units(3.0);
    let _ = fs::write(&log_file, "");
    match Command::new("systemd-run")
        .args([
            "--user",
            "--unit=vr-deck-osc",
            "--collect",
            &format!("--property=StandardOutput=append:{}", log_file.display()),
            &format!("--property=StandardError=append:{}", log_file.display()),
            &exe,
            "--osc-only",
        ])
        .output()
    {
        Ok(out) if out.status.success() => (true, "Started vr-deck-osc.service".into()),
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            (
                false,
                if err.is_empty() {
                    format!("systemd-run exited {:?}", out.status.code())
                } else {
                    err
                },
            )
        }
        Err(e) => (false, format!("Cannot run systemd-run: {e}")),
    }
}

pub fn launch_wivrn_dashboard(cfg: Option<&AppConfig>) -> (bool, String) {
    let procs = read_proc_entries();
    if proc_matches_executable("wivrn-dashboard", &procs) {
        return (true, "wivrn-dashboard is already running".into());
    }
    let Some(dash) = resolve_bin("wivrn-dashboard") else {
        return (false, "wivrn-dashboard binary not found".into());
    };
    let mut cmd = Command::new(&dash);
    if let Some(c) = cfg {
        for (k, v) in build_wivrn_server_env(c, None) {
            cmd.env(k, v);
        }
    }
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    match cmd.spawn() {
        Ok(_) => (true, "Launched wivrn-dashboard".into()),
        Err(e) => (false, format!("Cannot launch wivrn-dashboard: {e}")),
    }
}

fn resolve_command(parts: &[String]) -> bool {
    let Some(first) = parts.first() else {
        return false;
    };
    let expanded = expand_tilde(first);
    if first.contains('/') || first.starts_with('~') {
        is_executable(&expanded)
    } else {
        which(first).is_some()
    }
}

pub fn launch_companion(cfg: &AppConfig) -> (bool, String) {
    let cmd_str = cfg.companion_cmd.trim();
    if cmd_str.is_empty() {
        return (true, "No companion app configured".into());
    }
    let Some(mut parts) = shlex::split(cmd_str) else {
        return (false, "Invalid companion command".into());
    };
    if !resolve_command(&parts) {
        return (false, format!("Executable '{}' not found", parts[0]));
    }
    parts[0] = expand_tilde(&parts[0]).to_string_lossy().to_string();
    let exe_name = Path::new(&parts[0])
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&parts[0])
        .to_string();
    let target = if exe_name == "flatpak" && parts.len() >= 3 && parts[1] == "run" {
        parts[2].as_str()
    } else {
        exe_name.as_str()
    };
    if proc_matches_executable(target, &read_proc_entries()) {
        return (true, format!("{target} is already running"));
    }
    let mut cmd = Command::new(&parts[0]);
    cmd.args(&parts[1..])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    match cmd.spawn() {
        Ok(_) => (true, format!("Launched {exe_name}")),
        Err(e) => (false, format!("Cannot launch {exe_name}: {e}")),
    }
}

pub fn ensure_wivrn_openxr_runtime_file() -> String {
    let Some(target) = find_wivrn_openxr_manifest() else {
        return String::new();
    };
    let active = openxr_active_runtime_file();
    if let Some(p) = active.parent() {
        let _ = fs::create_dir_all(p);
    }
    if active.exists() || active.symlink_metadata().is_ok() {
        if let (Ok(r1), Ok(r2)) = (fs::canonicalize(&active), fs::canonicalize(&target)) {
            if r1 == r2 {
                return String::new();
            }
        }
        let _ = fs::remove_file(&active);
    }
    if symlink(&target, &active).is_ok() {
        format!("Linked {} -> {}", active.display(), target.display())
    } else {
        String::new()
    }
}

pub fn launch_game(game: &GameEntry, cfg: &AppConfig) -> (bool, String) {
    let procs = read_proc_entries();
    let needs_vr = game.vr_runtime != "none" && game.launch_in_vr;
    if needs_vr {
        if !procs.iter().any(|(_, comm, _)| comm == "wivrn-server") {
            return (
                false,
                "WiVRn is not running — open WiVRn and connect your headset first.".into(),
            );
        }
        if !is_headset_connected(Some(true)) {
            return (
                false,
                format!(
                    "Headset is not connected in WiVRn yet — connect your headset before launching {}.",
                    game.name
                ),
            );
        }
        let _ = ensure_wivrn_openxr_runtime_file();
        if (game.vr_runtime == "xrizer" || game.vr_runtime == "opencomposite")
            && ensure_isolated_vrpath(&game.vr_runtime).is_none()
        {
            return (
                false,
                format!(
                    "{} is not installed. Run Setup Wizard to install it.",
                    game.vr_runtime
                ),
            );
        }
    }

    if game_is_running(game, &procs) {
        return (true, format!("{} is already running", game.name));
    }

    if needs_vr && cfg.vr_auto_power_profile {
        let _ = set_power_profile("performance");
    }

    if game.source == "steam" && !game.steam_appid.is_empty() {
        let cmd_str = steam_launch_command_for_game(game);
        let Some(mut parts) = shlex::split(&cmd_str) else {
            return (false, "Invalid Steam launch command".into());
        };
        if !resolve_command(&parts) {
            return (false, format!("Executable '{}' not found in PATH", parts[0]));
        }
        parts[0] = expand_tilde(&parts[0]).to_string_lossy().to_string();
        let mut cmd = Command::new(&parts[0]);
        cmd.args(&parts[1..])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        return match cmd.spawn() {
            Ok(_) => (true, format!("Launching {} ({})", game.name, game.vr_runtime)),
            Err(e) => (false, format!("Cannot launch {}: {e}", game.name)),
        };
    }

    let cmd_str = game.launch_cmd.trim();
    if cmd_str.is_empty() {
        return (false, format!("No launch command configured for {}", game.name));
    }
    let Some(mut parts) = shlex::split(cmd_str) else {
        return (false, format!("Invalid command for {}", game.name));
    };
    if !game.extra_args.trim().is_empty() {
        if let Some(extra) = shlex::split(game.extra_args.trim()) {
            parts.extend(extra);
        }
    }
    if !resolve_command(&parts) {
        return (false, format!("Executable '{}' not found", parts[0]));
    }
    parts[0] = expand_tilde(&parts[0]).to_string_lossy().to_string();
    let mut cmd = Command::new(&parts[0]);
    cmd.args(&parts[1..])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (k, v) in build_game_env_vars(game, Some(cfg)) {
        cmd.env(k, v);
    }
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    match cmd.spawn() {
        Ok(_) => (true, format!("Launched {} ({})", game.name, game.vr_runtime)),
        Err(e) => (false, format!("Cannot launch {}: {e}", game.name)),
    }
}

pub fn launch_slimevr(cfg: &AppConfig) -> (bool, String) {
    let rt_dir = xdg_runtime_dir();
    let procs = read_proc_entries();
    if rt_dir.join("SlimeVRRpc").exists()
        || proc_matches_executable("slimevr", &procs)
        || proc_matches_executable("slimevr-server", &procs)
        || proc_matches_executable("dev.slimevr.SlimeVR", &procs)
    {
        return (true, "SlimeVR is already running".into());
    }

    let mut cmd_str = cfg.slimevr_cmd.trim().to_string();
    if cmd_str.is_empty() {
        for cand in [
            home_dir().join(".local/bin/slimevr"),
            PathBuf::from("/usr/bin/slimevr"),
            PathBuf::from("/usr/bin/slimevr-server"),
            PathBuf::from("/opt/slimevr/slimevr"),
        ] {
            if is_executable(&cand) {
                cmd_str = cand.to_string_lossy().to_string();
                break;
            }
        }
        if cmd_str.is_empty() && which("flatpak").is_some() {
            let ok = Command::new("flatpak")
                .args(["info", "dev.slimevr.SlimeVR"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                cmd_str = "flatpak run dev.slimevr.SlimeVR".into();
            }
        }
    }

    if cmd_str.is_empty() {
        return (false, "SlimeVR not found. Install it via Setup Wizard.".into());
    }
    let Some(mut parts) = shlex::split(&cmd_str) else {
        return (false, "Invalid SlimeVR command".into());
    };
    if !resolve_command(&parts) {
        return (false, format!("Executable '{}' not found", parts[0]));
    }
    parts[0] = expand_tilde(&parts[0]).to_string_lossy().to_string();
    let mut cmd = Command::new(&parts[0]);
    cmd.args(&parts[1..])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    match cmd.spawn() {
        Ok(_) => (true, format!("Launched {cmd_str}")),
        Err(e) => (false, format!("Cannot launch SlimeVR: {e}")),
    }
}

pub fn run_wivrn_session_hook(cfg: &AppConfig, vr_deck_exe: Option<&str>) -> i32 {
    if cfg.auto_start_wayvr {
        let (ok, msg) = start_wayvr_overlay(cfg);
        println!("[session-hook] wayvr: {ok} - {msg}");
    }
    if !cfg.companion_cmd.trim().is_empty() {
        let (ok, msg) = launch_companion(cfg);
        println!("[session-hook] companion: {ok} - {msg}");
    }
    if cfg.auto_start_slimevr {
        let (ok, msg) = launch_slimevr(cfg);
        println!("[session-hook] slimevr: {ok} - {msg}");
    }
    if cfg.auto_start_osc && !is_gui_running() {
        let (ok, msg) = start_external_osc_unit(vr_deck_exe);
        println!("[session-hook] osc: {ok} - {msg}");
    }
    if cfg.auto_launch_game {
        let _ = ensure_wivrn_openxr_runtime_file();
        let _ = ensure_isolated_vrpath("xrizer");
        let _ = ensure_isolated_vrpath("opencomposite");
        let cmd_str = resolve_auto_launch_cmd(cfg);
        if !cmd_str.is_empty() {
            if let Some(mut parts) = shlex::split(&cmd_str) {
                if !parts.is_empty() {
                    parts[0] = expand_tilde(&parts[0]).to_string_lossy().to_string();
                    let err = Command::new(&parts[0]).args(&parts[1..]).exec();
                    eprintln!("[session-hook] game launch failed: {err}");
                    return 1;
                }
            }
        }
    }
    0
}

/// Switch PipeWire default sink/source to WiVRn on headset connect and restore PC audio on disconnect.
pub struct AudioStandbyGuard {
    state_path: Option<PathBuf>,
    saved_sink: Option<String>,
    saved_source: Option<String>,
    switched_to_wivrn: bool,
}

impl Default for AudioStandbyGuard {
    fn default() -> Self {
        Self::new(None)
    }
}

impl AudioStandbyGuard {
    const SKIP_NODE_TOKENS: &'static [&'static str] = &[
        "jamesdsp",
        "easyeffects",
        "effect_input",
        "effect_output",
        "filter-chain",
        "loopback",
        "rnnoise",
    ];

    pub fn new(state_path: Option<PathBuf>) -> Self {
        let mut this = Self {
            state_path,
            saved_sink: None,
            saved_source: None,
            switched_to_wivrn: false,
        };
        this.load_saved_state();
        this
    }

    fn resolved_state_path(&self) -> PathBuf {
        self.state_path
            .clone()
            .unwrap_or_else(audio_state_file)
    }

    fn load_saved_state(&mut self) {
        let path = self.resolved_state_path();
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(serde_json::Value::Object(map)) = serde_json::from_str(&text) {
                if let Some(s) = map.get("sink").and_then(|v| v.as_str()).map(str::trim) {
                    if !s.is_empty() && s != "wivrn.sink" {
                        self.saved_sink = Some(s.to_string());
                    }
                }
                if let Some(s) = map.get("source").and_then(|v| v.as_str()).map(str::trim) {
                    if !s.is_empty() && s != "wivrn.source" && !s.ends_with(".monitor") {
                        self.saved_source = Some(s.to_string());
                    }
                }
            }
        }
    }

    fn persist_saved_state(&self) {
        let payload = serde_json::json!({
            "sink": self.saved_sink.as_deref().unwrap_or(""),
            "source": self.saved_source.as_deref().unwrap_or(""),
        });
        if let Ok(txt) = serde_json::to_string_pretty(&payload) {
            let _ = atomic_write_text(&self.resolved_state_path(), &format!("{txt}\n"), 0o600, None);
        }
    }

    fn pactl_out(args: &[&str]) -> String {
        if which("pactl").is_none() {
            return String::new();
        }
        Command::new("pactl")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    }

    fn parse_short(text: &str) -> HashMap<String, String> {
        let mut out = HashMap::new();
        for line in text.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 5 {
                out.insert(
                    parts[1].trim().to_string(),
                    parts[4].trim().to_ascii_uppercase(),
                );
            }
        }
        out
    }

    fn pick_pc_sink(sinks: &HashMap<String, String>) -> Option<String> {
        let candidates: Vec<&String> = sinks
            .keys()
            .filter(|n| n.as_str() != "wivrn.sink" && !n.ends_with(".monitor"))
            .collect();
        for token in ["jamesdsp", "easyeffects", "alsa_output", "bluez_output"] {
            for &name in &candidates {
                if name.to_ascii_lowercase().contains(token) {
                    return Some(name.clone());
                }
            }
        }
        for &name in &candidates {
            if !name.starts_with("effect_input.") {
                return Some(name.clone());
            }
        }
        candidates.first().map(|s| (*s).clone())
    }

    fn pick_pc_source(sources: &HashMap<String, String>) -> Option<String> {
        let candidates: Vec<&String> = sources
            .keys()
            .filter(|n| n.as_str() != "wivrn.source" && !n.ends_with(".monitor"))
            .collect();
        for token in ["alsa_input", "bluez_input"] {
            for &name in &candidates {
                if name.to_ascii_lowercase().contains(token) {
                    return Some(name.clone());
                }
            }
        }
        candidates.first().map(|s| (*s).clone())
    }

    pub fn is_internal_dsp_stream(props: &serde_json::Map<String, serde_json::Value>) -> bool {
        let prop_str = |k: &str| {
            props
                .get(k)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase()
        };
        if prop_str("node.passive") == "true" || prop_str("node.virtual") == "true" {
            return true;
        }
        let role = prop_str("media.role");
        if role == "dsp" || role == "filter" {
            return true;
        }
        let combined = format!(
            "{} {} {} {}",
            prop_str("node.name"),
            prop_str("application.name"),
            prop_str("application.process.binary"),
            prop_str("media.name")
        );
        Self::SKIP_NODE_TOKENS
            .iter()
            .any(|tok| combined.contains(tok))
    }

    fn move_active_streams(kind: &str, target: &str) {
        let (list_cmd, move_cmd) = if kind == "sink" {
            ("sink-inputs", "move-sink-input")
        } else {
            ("source-outputs", "move-source-output")
        };

        let raw_json = Self::pactl_out(&["-f", "json", "list", list_cmd]);
        if !raw_json.is_empty() {
            if let Ok(serde_json::Value::Array(items)) = serde_json::from_str(&raw_json) {
                for item in items {
                    let Some(obj) = item.as_object() else {
                        continue;
                    };
                    let Some(idx) = obj.get("index").and_then(|v| v.as_u64()) else {
                        continue;
                    };
                    if let Some(props) = obj.get("properties").and_then(|v| v.as_object()) {
                        if Self::is_internal_dsp_stream(props) {
                            continue;
                        }
                    }
                    let idx_s = idx.to_string();
                    let _ = Self::pactl_out(&[move_cmd, &idx_s, target]);
                }
                return;
            }
        }

        for line in Self::pactl_out(&["list", "short", list_cmd]).lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 3
                && parts[0].trim().chars().all(|c| c.is_ascii_digit())
                && !parts[0].trim().is_empty()
                && !matches!(parts[2].trim(), "" | "-")
            {
                let _ = Self::pactl_out(&[move_cmd, parts[0].trim(), target]);
            }
        }
    }

    pub fn tick(&mut self, headset_connected: bool) -> Vec<String> {
        if which("pactl").is_none() {
            return Vec::new();
        }
        let cur_sink = Self::pactl_out(&["get-default-sink"]);
        let cur_source = Self::pactl_out(&["get-default-source"]);

        let mut saved_changed = false;
        if !cur_sink.is_empty()
            && cur_sink != "wivrn.sink"
            && self.saved_sink.as_deref() != Some(cur_sink.as_str())
        {
            self.saved_sink = Some(cur_sink.clone());
            saved_changed = true;
        }
        if !cur_source.is_empty()
            && cur_source != "wivrn.source"
            && !cur_source.ends_with(".monitor")
            && self.saved_source.as_deref() != Some(cur_source.as_str())
        {
            self.saved_source = Some(cur_source.clone());
            saved_changed = true;
        }
        if saved_changed {
            self.persist_saved_state();
        }

        let sinks = Self::parse_short(&Self::pactl_out(&["list", "short", "sinks"]));
        let sources = Self::parse_short(&Self::pactl_out(&["list", "short", "sources"]));
        let has_wivrn_sink = sinks.contains_key("wivrn.sink");
        let has_wivrn_src = sources.contains_key("wivrn.source");

        if headset_connected && (has_wivrn_sink || has_wivrn_src) {
            let mut switched = Vec::new();
            if !self.switched_to_wivrn {
                self.switched_to_wivrn = true;
                if has_wivrn_sink && cur_sink != "wivrn.sink" {
                    let _ = Self::pactl_out(&["set-default-sink", "wivrn.sink"]);
                    Self::move_active_streams("sink", "wivrn.sink");
                    switched.push("sink -> wivrn.sink".into());
                }
                if has_wivrn_src && cur_source != "wivrn.source" {
                    let _ = Self::pactl_out(&["set-default-source", "wivrn.source"]);
                    Self::move_active_streams("source", "wivrn.source");
                    switched.push("source -> wivrn.source".into());
                }
            }
            return switched;
        }

        self.switched_to_wivrn = false;
        if cur_sink != "wivrn.sink" && cur_source != "wivrn.source" {
            return Vec::new();
        }

        let mut restored = Vec::new();
        if cur_sink == "wivrn.sink" {
            let target_sink = self
                .saved_sink
                .as_ref()
                .filter(|s| sinks.contains_key(s.as_str()))
                .cloned()
                .or_else(|| Self::pick_pc_sink(&sinks));
            if let Some(ts) = target_sink {
                let _ = Self::pactl_out(&["set-default-sink", &ts]);
                Self::move_active_streams("sink", &ts);
                restored.push(format!("sink -> {ts}"));
            }
        }
        if cur_source == "wivrn.source" {
            let target_src = self
                .saved_source
                .as_ref()
                .filter(|s| sources.contains_key(s.as_str()))
                .cloned()
                .or_else(|| Self::pick_pc_source(&sources));
            if let Some(ts) = target_src {
                let _ = Self::pactl_out(&["set-default-source", &ts]);
                Self::move_active_streams("source", &ts);
                restored.push(format!("source -> {ts}"));
            }
        }
        restored
    }
}

/// Non-blocking incremental tailer for rotating/truncated log files.
pub struct IncrementalFileTailer {
    pub path: PathBuf,
    offset: u64,
    inode: Option<u64>,
    initial_lines: usize,
    primed: bool,
}

impl IncrementalFileTailer {
    pub fn new(path: PathBuf, initial_lines: usize) -> Self {
        Self {
            path,
            offset: 0,
            inode: None,
            initial_lines,
            primed: false,
        }
    }

    pub fn poll(&mut self) -> Vec<String> {
        if !self.path.is_file() {
            self.offset = 0;
            self.inode = None;
            self.primed = false;
            return Vec::new();
        }
        let Ok(md) = fs::metadata(&self.path) else {
            return Vec::new();
        };
        let size = md.len();
        let ino = md.ino();
        if self.inode.is_some_and(|prev| prev != ino) {
            self.offset = 0;
            self.primed = false;
        }
        self.inode = Some(ino);
        if size < self.offset {
            self.offset = 0;
        }

        if !self.primed {
            self.primed = true;
            let Ok(mut f) = File::open(&self.path) else {
                return Vec::new();
            };
            let max_tail = 65536u64;
            if size > max_tail {
                let _ = f.seek(SeekFrom::Start(size - max_tail));
                let mut skip = Vec::new();
                let mut b = [0u8; 1];
                while f.read(&mut b).unwrap_or(0) == 1 {
                    skip.push(b[0]);
                    if b[0] == b'\n' || skip.len() > 8192 {
                        break;
                    }
                }
            }
            let mut chunk = Vec::new();
            let _ = f.read_to_end(&mut chunk);
            self.offset = f.stream_position().unwrap_or(size);
            let text = String::from_utf8_lossy(&chunk);
            let lines: Vec<String> = text.lines().map(str::to_string).collect();
            let start = lines.len().saturating_sub(self.initial_lines);
            return lines[start..].to_vec();
        }

        if size == self.offset {
            return Vec::new();
        }
        let Ok(mut f) = File::open(&self.path) else {
            return Vec::new();
        };
        let _ = f.seek(SeekFrom::Start(self.offset));
        let mut chunk = Vec::new();
        let _ = f.read_to_end(&mut chunk);
        self.offset = f.stream_position().unwrap_or(size);
        String::from_utf8_lossy(&chunk)
            .lines()
            .map(str::to_string)
            .collect()
    }
}

/// Incremental cursor-based reader for systemd user journal (e.g. `wivrn.service`).
pub struct JournalTailer {
    unit: String,
    initial_lines: usize,
    cursor: Option<String>,
}

impl JournalTailer {
    pub fn new(unit: impl Into<String>, initial_lines: usize) -> Self {
        Self {
            unit: unit.into(),
            initial_lines,
            cursor: None,
        }
    }

    pub fn poll(&mut self) -> Vec<String> {
        if which("journalctl").is_none() {
            return Vec::new();
        }
        let mut cmd = Command::new("journalctl");
        cmd.args([
            "--user",
            "-u",
            &self.unit,
            "--no-pager",
            "--show-cursor",
            "-o",
            "short-iso",
        ]);
        if let Some(ref cur) = self.cursor {
            cmd.args(["--after-cursor", cur]);
        } else {
            cmd.args(["-n", &self.initial_lines.to_string()]);
        }
        let Ok(out) = cmd.output() else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        let mut lines = Vec::new();
        for raw in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some(cur) = raw.strip_prefix("-- cursor: ") {
                self.cursor = Some(cur.trim().to_string());
                continue;
            }
            if raw.starts_with("-- No entries") {
                continue;
            }
            if !raw.trim().is_empty() {
                lines.push(raw.to_string());
            }
        }
        lines
    }
}
