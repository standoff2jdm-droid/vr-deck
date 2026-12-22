//! Universal VR game library, Steam library/artwork scanner, and per-game OpenVR/OpenXR isolation.

use crate::config::AppConfig;
use crate::fork_builder::{find_vdf_block_span, vdf_token_regex};
use crate::paths::{
    atomic_write_text, find_opencomposite_dir, find_wivrn_openxr_manifest, find_xrizer_dir,
    games_file, home_dir, isolated_vrpath_file, openvr_paths_file, steam_root_dirs, which,
    wivrn_config_file,
};
use crate::performance::{build_vr_game_perf_env, build_vr_game_perf_wrappers};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const VR_RUNTIMES: &[&str] = &["xrizer", "openxr", "opencomposite", "none"];

const IGNORED_STEAM_APPIDS: &[&str] = &[
    "228980", "250820", "1070560", "1391110", "1628350", "4183110", "1493710", "2180100",
    "2348590", "2805730", "3658110", "1887720", "1580130", "1420170", "1245040", "1113280",
    "1054830", "961940", "858280", "1826330", "1161040",
];

const KNOWN_NON_VR_APPIDS: &[&str] = &["570", "730", "440", "1422450", "546560_nonvr"];

/// Curated catalog of popular Steam VR titles: `appid -> (default_runtime, process_hint, default_osc)`.
pub fn known_vr_game(appid: &str) -> Option<(&'static str, &'static str, bool)> {
    Some(match appid {
        "438100" => ("xrizer", "vrchat.exe", true),
        "2519830" => ("xrizer", "resonite.exe", true),
        "661130" => ("xrizer", "chilloutvr.exe", true),
        "546560" => ("xrizer", "hlvr", false),
        "620980" => ("xrizer", "beat saber.exe", false),
        "629730" => ("xrizer", "bladeandsorcery.exe", false),
        "1592190" => ("openxr", "bonelab", false),
        "823500" => ("xrizer", "boneworks.exe", false),
        "555160" => ("xrizer", "pavlov", false),
        "611670" => ("xrizer", "skyrimvr.exe", false),
        "611660" => ("xrizer", "fallout4vr.exe", false),
        "617830" => ("xrizer", "superhotvr.exe", false),
        "1012790" => ("xrizer", "intotheradius", false),
        "2307350" => ("openxr", "intotheradius2", false),
        "739630" => ("openxr", "phasmophobia.exe", false),
        "275850" => ("openxr", "nms.exe", false),
        "244210" => ("xrizer", "acs.exe", false),
        "805550" => ("openxr", "ac2", false),
        "690790" => ("xrizer", "dirtrally2.exe", false),
        "227300" => ("openxr", "eurotrucks2", false),
        "270880" => ("openxr", "amtrucks", false),
        "359320" => ("xrizer", "elitedangerous", false),
        "450540" => ("xrizer", "h3vr.exe", false),
        "667970" => ("xrizer", "vtolvr.exe", false),
        "1408230" => ("openxr", "walkabout", false),
        "488310" => ("xrizer", "eleven.exe", false),
        "1533390" => ("xrizer", "gorillatag.exe", false),
        "1112790" => ("xrizer", "pistol whip.exe", false),
        "885000" => ("xrizer", "synthriders.exe", false),
        "846470" => ("xrizer", "moss", false),
        "963930" => ("xrizer", "contractors", false),
        "1957780" => ("openxr", "ghostsoftabor", false),
        "1922010" => ("openxr", "breachers", false),
        "496240" => ("xrizer", "onward", false),
        "890550" => ("xrizer", "rumble", false),
        "264710" => ("xrizer", "subnautica.exe", false),
        "1250410" => ("openxr", "flightsimulator.exe", false),
        "223750" => ("openxr", "dcs.exe", false),
        "2669320" | "2669410" => ("openxr", "metroawakening", false),
        "1707990" | "2081470" => ("openxr", "redmatter2", false),
        "966680" => ("xrizer", "redmatter", false),
        "342180" => ("xrizer", "arizonasunshine", false),
        "1540210" => ("openxr", "arizonasunshine2", false),
        "1068820" => ("xrizer", "afterthefall", false),
        "658920" | "2177750" | "2177760" => ("xrizer", "hl2_vr", false),
        "916840" => ("xrizer", "twdss", false),
        "511860" => ("xrizer", "theforest.exe", false),
        "450390" => ("xrizer", "thelab.exe", false),
        "400940" => ("xrizer", "budgetcuts", false),
        "471710" => ("xrizer", "recroom.exe", false),
        "1079800" => ("xrizer", "pistol", false),
        "1266840" => ("openxr", "vail", false),
        "2719160" => ("openxr", "contractors", false),
        "1850050" => ("openxr", "alien", false),
        "1683340" => ("openxr", "kayakvr", false),
        "1484280" => ("openxr", "demeo", false),
        "448280" => ("xrizer", "jobsimulator", false),
        "843390" => ("openxr", "vertigo2", false),
        _ => return None,
    })
}

const MANAGED_ENV_KEYS: &[&str] = &[
    "PRESSURE_VESSEL_IMPORT_OPENXR_1_RUNTIMES",
    "PRESSURE_VESSEL_FILESYSTEMS_RO",
    "VR_PATHREG_OVERRIDE",
    "VR_OVERRIDE",
    "XR_RUNTIME_JSON",
    "LD_PRELOAD",
    "PROTON_USE_NTSYNC",
    "PROTON_ENABLE_NVAPI",
    "__GL_SHADER_DISK_CACHE",
    "__GL_SHADER_DISK_CACHE_SKIP_CLEANUP",
    "__GL_SYNC_TO_VBLANK",
    "MESA_SHADER_CACHE_MAX_SIZE",
    "RADV_PERFTEST",
];

const MANAGED_WRAPPERS: &[&str] = &["gamemoderun"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GameEntry {
    pub id: String,
    pub name: String,
    pub source: String, // "steam" | "custom"
    pub steam_appid: String,
    pub launch_cmd: String,
    pub vr_runtime: String, // "xrizer" | "openxr" | "opencomposite" | "none"
    pub launch_in_vr: bool,
    pub extra_args: String,
    pub extra_env: String,
    pub use_wayvr: bool,
    pub use_osc: bool,
    pub use_slimevr: bool,
    pub companion_cmd: String,
    pub cover_path: String,
    pub process_match: String,
    pub auto_launch_on_connect: bool,
    pub hidden: bool,
    pub is_known_vr: bool,
}

impl Default for GameEntry {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            source: "steam".into(),
            steam_appid: String::new(),
            launch_cmd: String::new(),
            vr_runtime: "xrizer".into(),
            launch_in_vr: true,
            extra_args: String::new(),
            extra_env: String::new(),
            use_wayvr: true,
            use_osc: false,
            use_slimevr: false,
            companion_cmd: String::new(),
            cover_path: String::new(),
            process_match: String::new(),
            auto_launch_on_connect: false,
            hidden: false,
            is_known_vr: false,
        }
    }
}

impl GameEntry {
    pub fn sanitized(mut self) -> Self {
        if self.source != "steam" && self.source != "custom" {
            self.source = if !self.steam_appid.is_empty() {
                "steam".into()
            } else {
                "custom".into()
            };
        }
        if !VR_RUNTIMES.contains(&self.vr_runtime.as_str()) {
            self.vr_runtime = "xrizer".into();
        }
        self.steam_appid = self.steam_appid.trim().to_string();
        let id = self.id.trim().to_string();
        self.id = if !id.is_empty() {
            id
        } else if !self.steam_appid.is_empty() {
            format!("steam:{}", self.steam_appid)
        } else {
            format!("custom:{}", &Uuid::new_v4().simple().to_string()[..8])
        };
        let name = self.name.trim().to_string();
        self.name = if !name.is_empty() {
            name
        } else if !self.steam_appid.is_empty() {
            self.steam_appid.clone()
        } else {
            "VR Game".into()
        };
        self.launch_cmd = self.launch_cmd.trim().to_string();
        self.extra_args = self.extra_args.trim().to_string();
        self.extra_env = self.extra_env.trim().to_string();
        self.companion_cmd = self.companion_cmd.trim().to_string();
        self.cover_path = self.cover_path.trim().to_string();
        self.process_match = self.process_match.trim().to_string();
        self
    }
}

#[derive(Debug, Clone)]
pub struct DiscoveredSteamApp {
    pub appid: String,
    pub name: String,
    pub install_dir: PathBuf,
    pub library_path: PathBuf,
    pub cover_path: String,
    pub is_vr: bool,
    pub suggested_runtime: String,
    pub process_hint: String,
    pub default_osc: bool,
}

fn vdf_kv_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#""((?:[^"\\]|\\.)*)"\s+"((?:[^"\\]|\\.)*)""#).unwrap())
}

fn parse_simple_acf(path: &Path) -> HashMap<String, String> {
    let Ok(text) = fs::read_to_string(path) else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for caps in vdf_kv_re().captures_iter(&text) {
        let key = caps[1].to_ascii_lowercase();
        out.entry(key).or_insert_with(|| caps[2].to_string());
    }
    out
}

pub fn discover_steam_library_folders() -> Vec<PathBuf> {
    let mut libs = Vec::new();
    let mut seen = HashSet::new();

    let mut add_lib = |p: PathBuf| {
        if !p.join("steamapps").is_dir() {
            return;
        }
        let real = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if seen.insert(real) {
            libs.push(p);
        }
    };

    for root in steam_root_dirs() {
        add_lib(root.clone());
        let vdf = root.join("steamapps/libraryfolders.vdf");
        if let Ok(text) = fs::read_to_string(&vdf) {
            for caps in vdf_kv_re().captures_iter(&text) {
                if caps[1].eq_ignore_ascii_case("path") {
                    let raw = caps[2].replace("\\\\", "\\");
                    add_lib(PathBuf::from(raw));
                }
            }
        }
    }
    libs
}

pub fn find_steam_cover_art(appid: &str) -> String {
    let preferred_names = [
        "library_600x900.jpg",
        "library_capsule.jpg",
        "library_600x900_2x.jpg",
        "library_header.jpg",
        "header.jpg",
        "library_hero.jpg",
    ];
    for root in steam_root_dirs() {
        let cache_root = root.join("appcache/librarycache");
        let app_dir = cache_root.join(appid);
        if app_dir.is_dir() {
            for fname in preferred_names {
                let cand = app_dir.join(fname);
                if cand.is_file() {
                    return cand.to_string_lossy().to_string();
                }
            }
            let mut subdirs: Vec<PathBuf> = fs::read_dir(&app_dir)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            subdirs.sort();
            for fname in preferred_names {
                for sub in &subdirs {
                    let cand = sub.join(fname);
                    if cand.is_file() {
                        return cand.to_string_lossy().to_string();
                    }
                }
            }
        }
        for fname in preferred_names {
            let cand = cache_root.join(format!("{appid}_{fname}"));
            if cand.is_file() {
                return cand.to_string_lossy().to_string();
            }
        }
    }
    String::new()
}

fn probe_install_dir_for_vr(install_dir: &Path) -> Option<&'static str> {
    if !install_dir.is_dir() {
        return None;
    }
    let mut has_openxr = false;
    let mut has_openvr = false;
    let mut checked = 0usize;
    let mut stack: Vec<(PathBuf, usize)> = vec![(install_dir.to_path_buf(), 0)];

    while let Some((dir, depth)) = stack.pop() {
        if checked > 250 || (has_openxr && has_openvr) {
            break;
        }
        checked += 1;
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                if depth < 4 {
                    stack.push((p, depth + 1));
                }
            } else if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                match name.to_ascii_lowercase().as_str() {
                    "openxr_loader.dll" | "libopenxr_loader.so" | "libopenxr_loader.so.1" => {
                        has_openxr = true;
                    }
                    "openvr_api.dll" | "libopenvr_api.so" => {
                        has_openvr = true;
                    }
                    _ => {}
                }
            }
        }
    }

    if has_openxr && !has_openvr {
        Some("openxr")
    } else if has_openvr {
        Some("xrizer")
    } else {
        None
    }
}

pub fn discover_steam_games() -> Vec<DiscoveredSteamApp> {
    let mut found: HashMap<String, DiscoveredSteamApp> = HashMap::new();
    for lib in discover_steam_library_folders() {
        let steamapps = lib.join("steamapps");
        let Ok(rd) = fs::read_dir(&steamapps) else {
            continue;
        };
        let mut manifests: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("appmanifest_") && n.ends_with(".acf"))
            })
            .collect();
        manifests.sort();

        for manifest in manifests {
            let info = parse_simple_acf(&manifest);
            let appid = info.get("appid").map(|s| s.trim()).unwrap_or("");
            let name = info.get("name").map(|s| s.trim()).unwrap_or("");
            let install_rel = info.get("installdir").map(|s| s.trim()).unwrap_or("");
            if appid.is_empty() || name.is_empty() || IGNORED_STEAM_APPIDS.contains(&appid) {
                continue;
            }
            let low_name = name.to_ascii_lowercase();
            if low_name.starts_with("proton ")
                || low_name.starts_with("steam linux runtime")
                || low_name.starts_with("steamworks ")
            {
                continue;
            }
            let install_dir = if !install_rel.is_empty() {
                steamapps.join("common").join(install_rel)
            } else {
                steamapps.join("common")
            };
            let cover = find_steam_cover_art(appid);

            let (runtime, proc_hint, default_osc, is_vr) =
                if let Some((rt, proc_h, osc)) = known_vr_game(appid) {
                    (rt, proc_h, osc, true)
                } else if KNOWN_NON_VR_APPIDS.contains(&appid) {
                    ("none", "", false, false)
                } else if let Some(probed) = probe_install_dir_for_vr(&install_dir) {
                    (probed, "", false, true)
                } else {
                    ("xrizer", "", false, false)
                };

            found.insert(
                appid.to_string(),
                DiscoveredSteamApp {
                    appid: appid.to_string(),
                    name: name.to_string(),
                    install_dir,
                    library_path: lib.clone(),
                    cover_path: cover,
                    is_vr,
                    suggested_runtime: runtime.to_string(),
                    process_hint: proc_hint.to_string(),
                    default_osc,
                },
            );
        }
    }

    let mut out: Vec<DiscoveredSteamApp> = found.into_values().collect();
    out.sort_by(|a, b| {
        (!a.is_vr)
            .cmp(&(!b.is_vr))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    out
}

pub fn load_games(path: Option<&Path>) -> Vec<GameEntry> {
    let default_path = games_file();
    let target = path.unwrap_or(&default_path);
    let Ok(text) = fs::read_to_string(target) else {
        return Vec::new();
    };
    let Ok(raw) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let items = if let Some(arr) = raw.get("games").and_then(|v| v.as_array()) {
        arr
    } else if let Some(arr) = raw.as_array() {
        arr
    } else {
        return Vec::new();
    };

    let mut result = Vec::new();
    for item in items {
        if let Some(obj) = item.as_object() {
            if !obj.contains_key("id") || !obj.contains_key("name") {
                continue;
            }
            if let Ok(entry) = serde_json::from_value::<GameEntry>(item.clone()) {
                result.push(entry.sanitized());
            }
        }
    }
    result
}

pub fn save_games(games: &[GameEntry], path: Option<&Path>) -> anyhow::Result<()> {
    let default_path = games_file();
    let target = path.unwrap_or(&default_path);
    let sanitized: Vec<GameEntry> = games.iter().cloned().map(GameEntry::sanitized).collect();
    let payload = serde_json::json!({
        "version": 1,
        "games": sanitized,
    });
    atomic_write_text(
        target,
        &format!("{}\n", serde_json::to_string_pretty(&payload)?),
        0o644,
        None,
    )
}

pub fn make_game_from_steam(app: &DiscoveredSteamApp, default_companion: &str) -> GameEntry {
    let companion = if app.appid == "438100" {
        default_companion.to_string()
    } else {
        String::new()
    };
    let rt = if VR_RUNTIMES.contains(&app.suggested_runtime.as_str()) {
        app.suggested_runtime.clone()
    } else {
        "xrizer".into()
    };
    GameEntry {
        id: format!("steam:{}", app.appid),
        name: app.name.clone(),
        source: "steam".into(),
        steam_appid: app.appid.clone(),
        launch_cmd: format!("steam steam://launch/{}/VR", app.appid),
        vr_runtime: rt,
        launch_in_vr: true,
        use_wayvr: true,
        use_osc: app.default_osc,
        use_slimevr: false,
        companion_cmd: companion,
        cover_path: app.cover_path.clone(),
        process_match: app.process_hint.clone(),
        is_known_vr: app.is_vr,
        ..Default::default()
    }
    .sanitized()
}

pub fn sync_discovered_vr_games(
    mut existing: Vec<GameEntry>,
    default_companion: &str,
) -> (Vec<GameEntry>, bool) {
    let discovered = discover_steam_games();
    let mut idx_by_id: HashMap<String, usize> = existing
        .iter()
        .enumerate()
        .map(|(i, g)| (g.id.clone(), i))
        .collect();
    let mut changed = false;

    for app in discovered {
        let gid = format!("steam:{}", app.appid);
        if let Some(&idx) = idx_by_id.get(&gid) {
            let entry = &mut existing[idx];
            if !app.cover_path.is_empty()
                && (entry.cover_path.is_empty() || !Path::new(&entry.cover_path).is_file())
            {
                entry.cover_path = app.cover_path;
                changed = true;
            }
            if app.is_vr && !entry.is_known_vr {
                entry.is_known_vr = true;
                changed = true;
            }
        } else if app.is_vr {
            let entry = make_game_from_steam(&app, default_companion);
            idx_by_id.insert(gid, existing.len());
            existing.push(entry);
            changed = true;
        }
    }
    (existing, changed)
}

fn runtime_dir_for(vr_runtime: &str) -> Option<PathBuf> {
    match vr_runtime {
        "xrizer" => find_xrizer_dir(),
        "opencomposite" => find_opencomposite_dir(),
        _ => None,
    }
}

pub fn ensure_isolated_vrpath(vr_runtime: &str) -> Option<PathBuf> {
    let runtime_dir = runtime_dir_for(vr_runtime)?;
    let steam_dir = steam_root_dirs()
        .into_iter()
        .next()
        .unwrap_or_else(|| home_dir().join(".local/share/Steam"));
    let vrpath = isolated_vrpath_file(vr_runtime);
    let data = serde_json::json!({
        "config": [steam_dir.join("config").to_string_lossy()],
        "external_drivers": serde_json::Value::Null,
        "jsonid": "vrpathreg",
        "log": [steam_dir.join("logs").to_string_lossy()],
        "runtime": [runtime_dir.to_string_lossy()],
        "version": 1,
    });
    if let Ok(txt) = serde_json::to_string_pretty(&data) {
        let _ = atomic_write_text(&vrpath, &format!("{txt}\n"), 0o644, None);
    }
    Some(vrpath)
}

pub fn is_global_openvr_polluted() -> (bool, String) {
    let mut reasons = Vec::new();
    let global_vrpath = openvr_paths_file();
    if let Ok(text) = fs::read_to_string(&global_vrpath) {
        let low = text.to_ascii_lowercase();
        if low.contains("xrizer") || low.contains("opencomposite") {
            reasons.push(format!(
                "global {} points to xrizer/OpenComposite",
                global_vrpath.display()
            ));
        }
    }

    let wivrn_cfg = wivrn_config_file();
    if let Ok(text) = fs::read_to_string(&wivrn_cfg) {
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_str(&text) {
            match map.get("openvr-compat-path") {
                None => reasons.push(
                    "WiVRn config omits openvr-compat-path (auto-detects global OpenVR)".into(),
                ),
                Some(serde_json::Value::Null) => {}
                Some(v) => reasons.push(format!("WiVRn config sets global openvr-compat-path={v}")),
            }
        }
    }

    (!reasons.is_empty(), reasons.join("; "))
}

pub fn find_polluted_non_vr_prefixes(vr_appids: &HashSet<String>) -> Vec<(String, PathBuf)> {
    let mut hits = Vec::new();
    for lib in discover_steam_library_folders() {
        let compat = lib.join("steamapps/compatdata");
        let Ok(rd) = fs::read_dir(&compat) else {
            continue;
        };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for entry in entries {
            let appid = entry
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            if appid.is_empty()
                || !appid.chars().all(|c| c.is_ascii_digit())
                || vr_appids.contains(&appid)
                || IGNORED_STEAM_APPIDS.contains(&appid.as_str())
            {
                continue;
            }
            let vrpath = entry
                .join("pfx/drive_c/users/steamuser/AppData/Local/openvr/openvrpaths.vrpath");
            if vrpath.is_file() {
                hits.push((appid, vrpath));
            }
        }
    }
    hits
}

pub fn isolate_global_openvr(games: Option<&[GameEntry]>) -> (bool, Vec<String>) {
    let mut notes = Vec::new();
    let global_vrpath = openvr_paths_file();
    if let Ok(text) = fs::read_to_string(&global_vrpath) {
        let low = text.to_ascii_lowercase();
        if low.contains("xrizer") || low.contains("opencomposite") {
            match fs::remove_file(&global_vrpath) {
                Ok(()) => notes.push(format!("Removed global {}", global_vrpath.display())),
                Err(e) => notes.push(format!("Could not clean {}: {e}", global_vrpath.display())),
            }
        }
    }

    let mut wivrn_bak_name = global_vrpath.as_os_str().to_os_string();
    wivrn_bak_name.push(".wivrn-backup");
    let wivrn_bak = PathBuf::from(wivrn_bak_name);
    if let Ok(text) = fs::read_to_string(&wivrn_bak) {
        if text.to_ascii_lowercase().contains("xrizer") {
            let _ = fs::remove_file(&wivrn_bak);
        }
    }

    let wivrn_cfg = wivrn_config_file();
    if let Ok(text) = fs::read_to_string(&wivrn_cfg) {
        if let Ok(serde_json::Value::Object(mut data)) = serde_json::from_str(&text) {
            let needs_null = match data.get("openvr-compat-path") {
                Some(serde_json::Value::Null) => false,
                _ => true,
            };
            if needs_null {
                data.insert("openvr-compat-path".into(), serde_json::Value::Null);
                if let Ok(out) = serde_json::to_string_pretty(&data) {
                    if atomic_write_text(&wivrn_cfg, &format!("{out}\n"), 0o644, None).is_ok() {
                        notes.push("Set WiVRn openvr-compat-path=null (per-game isolation)".into());
                    }
                }
            }
        }
    }

    if let Some(p) = ensure_isolated_vrpath("xrizer") {
        notes.push(format!("Prepared isolated {}", p.display()));
    }
    if let Some(p) = ensure_isolated_vrpath("opencomposite") {
        notes.push(format!("Prepared isolated {}", p.display()));
    }

    let owned_games;
    let list = match games {
        Some(g) => g,
        None => {
            owned_games = load_games(None);
            &owned_games
        }
    };
    let vr_appids: HashSet<String> = list
        .iter()
        .filter(|g| {
            g.source == "steam"
                && !g.steam_appid.is_empty()
                && (g.vr_runtime == "xrizer" || g.vr_runtime == "opencomposite")
        })
        .map(|g| g.steam_appid.clone())
        .collect();

    for (appid, stale_vrpath) in find_polluted_non_vr_prefixes(&vr_appids) {
        if fs::remove_file(&stale_vrpath).is_ok() {
            notes.push(format!(
                "Cleaned stale OpenVR manifest from non-VR prefix {appid}"
            ));
        }
    }

    (true, notes)
}

pub fn clean_game_proton_openvr(appid: &str) -> bool {
    let mut cleaned = false;
    for lib in discover_steam_library_folders() {
        let vrpath = lib.join(format!(
            "steamapps/compatdata/{appid}/pfx/drive_c/users/steamuser/AppData/Local/openvr/openvrpaths.vrpath"
        ));
        if vrpath.is_file() && fs::remove_file(&vrpath).is_ok() {
            cleaned = true;
        }
    }
    cleaned
}

fn shell_quote(s: &str) -> String {
    shlex::try_quote(s)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| format!("'{}'", s.replace('\'', "'\\''")))
}

fn format_env_token(key: &str, value: &str) -> String {
    if value.is_empty() {
        return format!("{key}=\"\"");
    }
    if value
        .chars()
        .any(|c| matches!(c, ' ' | '\t' | '"' | '\'' | '$'))
    {
        return format!("{key}={}", shell_quote(value));
    }
    format!("{key}={value}")
}

pub fn build_game_env_vars(game: &GameEntry, cfg: Option<&AppConfig>) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    if game.vr_runtime == "xrizer" || game.vr_runtime == "opencomposite" {
        let runtime_dir = runtime_dir_for(&game.vr_runtime);
        let vrpath = ensure_isolated_vrpath(&game.vr_runtime);
        env.insert("PRESSURE_VESSEL_IMPORT_OPENXR_1_RUNTIMES".into(), "1".into());
        if let Some(rd) = runtime_dir {
            let s = rd.to_string_lossy().to_string();
            env.insert("PRESSURE_VESSEL_FILESYSTEMS_RO".into(), s.clone());
            env.insert("VR_OVERRIDE".into(), s);
        }
        if let Some(vp) = vrpath {
            env.insert(
                "VR_PATHREG_OVERRIDE".into(),
                vp.to_string_lossy().to_string(),
            );
        }
    } else if game.vr_runtime == "openxr" {
        env.insert("PRESSURE_VESSEL_IMPORT_OPENXR_1_RUNTIMES".into(), "1".into());
    }

    if game.vr_runtime != "none" {
        if let Some(c) = cfg {
            for (k, v) in build_vr_game_perf_env(c, None) {
                env.insert(k, v);
            }
        }
    }

    if game.source == "custom" && game.vr_runtime != "none" {
        if let Some(manifest) = find_wivrn_openxr_manifest() {
            env.insert(
                "XR_RUNTIME_JSON".into(),
                manifest.to_string_lossy().to_string(),
            );
        }
    }

    if !game.extra_env.trim().is_empty() {
        let tokens = shlex::split(game.extra_env.trim()).unwrap_or_else(|| {
            game.extra_env
                .split_whitespace()
                .map(str::to_string)
                .collect()
        });
        for tok in tokens {
            if let Some((k, v)) = tok.split_once('=') {
                let key = k.trim();
                if !key.is_empty() {
                    env.insert(key.to_string(), v.to_string());
                }
            }
        }
    }
    env
}

pub fn build_steam_launch_options(
    game: &GameEntry,
    existing_options: &str,
    cfg: Option<&AppConfig>,
) -> String {
    let mut kept_pre: Vec<String> = Vec::new();
    let mut kept_post: Vec<String> = Vec::new();

    if !existing_options.trim().is_empty() {
        let parts = shlex::split(existing_options.trim()).unwrap_or_else(|| {
            existing_options
                .split_whitespace()
                .map(str::to_string)
                .collect()
        });
        let (pre_parts, post_parts): (&[String], &[String]) =
            if let Some(idx) = parts.iter().position(|p| p == "%command%") {
                (&parts[..idx], &parts[idx + 1..])
            } else {
                (&[], &parts[..])
            };
        for tok in pre_parts {
            let key = tok.split_once('=').map(|(k, _)| k).unwrap_or("");
            if MANAGED_ENV_KEYS.contains(&key) {
                continue;
            }
            if let Some(c) = cfg {
                if game.vr_runtime != "none"
                    && !c.vr_use_gamemode
                    && MANAGED_WRAPPERS.contains(&tok.as_str())
                {
                    continue;
                }
            }
            kept_pre.push(tok.clone());
        }
        kept_post.extend(post_parts.iter().cloned());
    }

    let env_vars = build_game_env_vars(game, cfg);
    let managed_pre: Vec<String> = env_vars
        .iter()
        .filter(|(k, _)| k.as_str() != "XR_RUNTIME_JSON")
        .map(|(k, v)| format_env_token(k, v))
        .collect();

    let filtered_pre: Vec<String> = kept_pre
        .into_iter()
        .filter(|tok| {
            tok.split_once('=')
                .map(|(k, _)| !env_vars.contains_key(k))
                .unwrap_or(true)
        })
        .collect();

    let wrappers: Vec<String> = if game.vr_runtime != "none" {
        cfg.map(|c| {
            build_vr_game_perf_wrappers(c)
                .into_iter()
                .filter(|w| !filtered_pre.contains(w))
                .collect()
        })
        .unwrap_or_default()
    } else {
        Vec::new()
    };

    if !game.extra_args.trim().is_empty() {
        let extra_post = shlex::split(game.extra_args.trim()).unwrap_or_else(|| {
            game.extra_args
                .split_whitespace()
                .map(str::to_string)
                .collect()
        });
        for arg in extra_post {
            if !kept_post.contains(&arg) {
                kept_post.push(arg);
            }
        }
    }

    let mut all_pre = managed_pre;
    all_pre.extend(filtered_pre);
    all_pre.extend(wrappers);

    if all_pre.is_empty() && kept_post.is_empty() {
        return String::new();
    }
    let fmt_arg = |a: &String| -> String {
        if a.contains(' ') {
            shell_quote(a)
        } else {
            a.clone()
        }
    };
    if all_pre.is_empty() {
        return kept_post
            .iter()
            .map(fmt_arg)
            .collect::<Vec<_>>()
            .join(" ");
    }
    let mut cmd_parts = all_pre;
    cmd_parts.push("%command%".into());
    cmd_parts.extend(kept_post.iter().map(fmt_arg));
    cmd_parts.join(" ")
}

/// Update or insert `LaunchOptions` for a specific Steam AppID inside `localconfig.vdf`.
pub fn set_steam_app_launch_options_in_vdf(
    text: &str,
    appid: &str,
    launch_options_builder: &dyn Fn(&str) -> String,
) -> (String, bool) {
    let span = find_vdf_block_span(text, &["Software", "Valve", "Steam", "apps", appid])
        .or_else(|| find_vdf_block_span(text, &["apps", appid]))
        .or_else(|| find_vdf_block_span(text, &[appid]));

    let Some((block_start, block_end, indent)) = span else {
        let apps_span = find_vdf_block_span(text, &["Software", "Valve", "Steam", "apps"])
            .or_else(|| find_vdf_block_span(text, &["apps"]));
        let Some((apps_start, apps_end, apps_indent)) = apps_span else {
            return (text.to_string(), false);
        };
        let new_val = launch_options_builder("").trim().to_string();
        if new_val.is_empty() {
            return (text.to_string(), false);
        }
        let app_indent = format!("{apps_indent}\t");
        let inner_indent = format!("{app_indent}\t");
        let escaped_val = new_val.replace('\\', "\\\\").replace('"', "\\\"");
        let insertion = format!(
            "\n{app_indent}\"{appid}\"\n{app_indent}{{\n{inner_indent}\"LaunchOptions\"\t\t\"{escaped_val}\"\n{app_indent}}}\n"
        );
        let trimmed_apps = text[apps_start..apps_end].trim_end_matches([' ', '\t', '\r', '\n']);
        let out = format!(
            "{}{trimmed_apps}{insertion}{apps_indent}{}",
            &text[..apps_start],
            &text[apps_end..]
        );
        return (out, true);
    };

    let inner_indent = format!("{indent}\t");
    let block = &text[block_start..block_end];

    let mut depth = 0usize;
    let mut pending_key: Option<String> = None;
    for caps in vdf_token_regex().captures_iter(block) {
        if caps.get(2).is_some() {
            pending_key = None;
            depth += 1;
        } else if caps.get(3).is_some() {
            pending_key = None;
            depth = depth.saturating_sub(1);
        } else if let Some(q) = caps.get(1) {
            if depth == 0 {
                if pending_key.is_none() {
                    pending_key = Some(q.as_str().to_string());
                } else {
                    if pending_key
                        .as_deref()
                        .is_some_and(|k| k.eq_ignore_ascii_case("launchoptions"))
                    {
                        let existing_unescaped =
                            q.as_str().replace("\\\"", "\"").replace("\\\\", "\\");
                        let updated_val =
                            launch_options_builder(&existing_unescaped).trim().to_string();
                        let escaped = updated_val.replace('\\', "\\\\").replace('"', "\\\"");
                        if escaped == q.as_str() {
                            return (text.to_string(), false);
                        }
                        let new_block = format!(
                            "{}{}{}",
                            &block[..q.start()],
                            escaped,
                            &block[q.end()..]
                        );
                        return (
                            format!("{}{new_block}{}", &text[..block_start], &text[block_end..]),
                            true,
                        );
                    }
                    pending_key = None;
                }
            }
        }
    }

    let new_val = launch_options_builder("").trim().to_string();
    if new_val.is_empty() {
        return (text.to_string(), false);
    }
    let escaped = new_val.replace('\\', "\\\\").replace('"', "\\\"");
    let insert_line = format!("\n{inner_indent}\"LaunchOptions\"\t\t\"{escaped}\"");
    let trimmed = block.trim_end_matches([' ', '\t', '\r', '\n']);
    let new_block = format!("{trimmed}{insert_line}\n{indent}");
    (
        format!("{}{new_block}{}", &text[..block_start], &text[block_end..]),
        true,
    )
}

pub fn is_steam_running() -> bool {
    let Ok(rd) = fs::read_dir("/proc") else {
        return false;
    };
    for entry in rd.flatten() {
        let name = entry.file_name();
        let Some(s) = name.to_str() else {
            continue;
        };
        if !s.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if let Ok(comm) = fs::read_to_string(entry.path().join("comm")) {
            if comm.trim() == "steam" {
                return true;
            }
        }
    }
    false
}

pub fn apply_game_steam_launch_options(
    game: &GameEntry,
    log_cb: Option<&dyn Fn(&str)>,
    cfg: Option<&AppConfig>,
) -> (bool, String) {
    if game.source != "steam" || game.steam_appid.is_empty() {
        return (true, "Custom game uses direct launch environment".into());
    }
    if game.vr_runtime == "none" || game.vr_runtime == "openxr" {
        clean_game_proton_openvr(&game.steam_appid);
    }

    let mut vdf_files = Vec::new();
    for root in steam_root_dirs() {
        let userdata = root.join("userdata");
        if let Ok(rd) = fs::read_dir(&userdata) {
            for e in rd.flatten() {
                let cand = e.path().join("config/localconfig.vdf");
                if cand.is_file() {
                    vdf_files.push(cand);
                }
            }
        }
    }
    vdf_files.sort();
    if vdf_files.is_empty() {
        return (true, "Steam localconfig.vdf not found".into());
    }

    let mut updated_any = false;
    for vdf in vdf_files {
        match fs::read_to_string(&vdf) {
            Ok(raw) => {
                let (new_text, changed) =
                    set_steam_app_launch_options_in_vdf(&raw, &game.steam_appid, &|existing| {
                        build_steam_launch_options(game, existing, cfg)
                    });
                if changed {
                    if let Err(e) = atomic_write_text(&vdf, &new_text, 0o644, None) {
                        if let Some(cb) = log_cb {
                            cb(&format!("[steam] warning updating {}: {e}", vdf.display()));
                        }
                    } else {
                        updated_any = true;
                        if let Some(cb) = log_cb {
                            cb(&format!(
                                "[steam] updated LaunchOptions for {} ({}) in {}",
                                game.name,
                                game.steam_appid,
                                vdf.display()
                            ));
                        }
                    }
                }
            }
            Err(e) => {
                if let Some(cb) = log_cb {
                    cb(&format!("[steam] warning reading {}: {e}", vdf.display()));
                }
            }
        }
    }

    if updated_any {
        if is_steam_running() {
            return (
                true,
                format!(
                    "Updated Steam LaunchOptions for {} (Steam is running — restart Steam to persist)",
                    game.name
                ),
            );
        }
        return (true, format!("Updated Steam LaunchOptions for {}", game.name));
    }
    (
        true,
        format!("Steam LaunchOptions already up to date for {}", game.name),
    )
}

pub fn sync_all_vr_games_to_steam(
    cfg: &AppConfig,
    games: Option<Vec<GameEntry>>,
    restart_steam: bool,
    log_cb: Option<&dyn Fn(&str)>,
) -> (bool, String) {
    let steam_was_running = is_steam_running();
    let steam_bin = which("steam");
    if restart_steam && steam_was_running {
        if let Some(ref sb) = steam_bin {
            if let Some(cb) = log_cb {
                cb("[steam] closing Steam cleanly before updating localconfig.vdf...");
            }
            let _ = Command::new(sb)
                .arg("-shutdown")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            let deadline = Instant::now() + Duration::from_secs(12);
            while Instant::now() < deadline && is_steam_running() {
                std::thread::sleep(Duration::from_millis(350));
            }
            if is_steam_running() {
                return (
                    false,
                    "Steam did not exit within 12s — close Steam manually and retry sync.".into(),
                );
            }
        }
    }

    let loaded = games.unwrap_or_else(|| load_games(None));
    let (merged, changed) = sync_discovered_vr_games(loaded, &cfg.companion_cmd);
    if changed {
        let _ = save_games(&merged, None);
    }

    let (_ok_iso, notes) = isolate_global_openvr(Some(&merged));
    if let Some(cb) = log_cb {
        for n in &notes {
            cb(&format!("[isolation] {n}"));
        }
    }

    let mut updated = 0usize;
    for g in &merged {
        if g.source == "steam" && !g.steam_appid.is_empty() {
            let (ok_g, msg_g) = apply_game_steam_launch_options(g, log_cb, Some(cfg));
            if ok_g && msg_g.contains("Updated") {
                updated += 1;
            }
        }
    }

    if restart_steam && steam_was_running {
        if let Some(ref sb) = steam_bin {
            if let Some(cb) = log_cb {
                cb("[steam] relaunching Steam...");
            }
            let mut cmd = Command::new(sb);
            cmd.arg("-silent")
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
            let _ = cmd.spawn();
            return (
                true,
                format!(
                    "Synced {} VR game(s) ({updated} updated) and restarted Steam",
                    merged.len()
                ),
            );
        }
    }

    if steam_was_running && updated > 0 {
        return (
            true,
            format!(
                "Synced {} VR game(s) ({updated} updated) — restart Steam so changes persist",
                merged.len()
            ),
        );
    }
    (
        true,
        format!("Synced {} VR game(s) ({updated} updated)", merged.len()),
    )
}

pub fn steam_launch_command_for_game(game: &GameEntry) -> String {
    if game.source == "steam" && !game.steam_appid.is_empty() {
        let steam_bin = if which("steam").is_some() {
            "steam"
        } else {
            "flatpak run com.valvesoftware.Steam"
        };
        let uri = if game.launch_in_vr && game.vr_runtime != "none" {
            format!("steam://launch/{}/VR", game.steam_appid)
        } else {
            format!("steam://rungameid/{}", game.steam_appid)
        };
        return format!("{steam_bin} {uri}");
    }
    game.launch_cmd.trim().to_string()
}
