//! Command-line entrypoints for VR Deck GUI, headless OSC bridge, preflight, and WiVRn hook.

use std::ffi::CString;
use std::sync::Arc;
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};
use miband7_ble_hr::{parse_auth_key, scan_ble_hr_devices};
use vr_deck_core::config::{load_config, sanitize_config, save_config};
use vr_deck_core::diagnostics::build_diagnostics_report;
use vr_deck_core::fork_builder::{
    configure_vr_games_isolation, install_xrizer, run_auto_setup, AutoSetupPlan,
};
use vr_deck_core::games::{
    load_games, save_games, sync_all_vr_games_to_steam, sync_discovered_vr_games,
};
use vr_deck_core::headset::{connect_wifi_adb, install_scrcpy, probe_headset};
use vr_deck_core::osc_service::{parse_host_port, OscBridgeEngine};
use vr_deck_core::performance::{
    apply_perf_profile_preset, apply_wivrn_performance_config, probe_performance_snapshot,
};
use vr_deck_core::preflight::{detect_installed_software, run_preflight_checks};
use vr_deck_core::vr_session::{run_wivrn_session_hook, write_compact_wivrn_session_sh};
use vr_deck_core::VERSION;

#[derive(Clone, Debug, ValueEnum)]
pub enum HrSourceArg {
    Miband7,
    #[value(name = "ble_hr")]
    BleHr,
    Pulsoid,
    Http,
    Fake,
    None,
}

impl HrSourceArg {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Miband7 => "miband7",
            Self::BleHr => "ble_hr",
            Self::Pulsoid => "pulsoid",
            Self::Http => "http",
            Self::Fake => "fake",
            Self::None => "none",
        }
    }
}

#[derive(Clone, Debug, ValueEnum)]
pub enum PerfProfileArg {
    #[value(name = "max_fps")]
    MaxFps,
    Balanced,
    Quality,
}

impl PerfProfileArg {
    fn as_str(&self) -> &'static str {
        match self {
            Self::MaxFps => "max_fps",
            Self::Balanced => "balanced",
            Self::Quality => "quality",
        }
    }
}

#[derive(Clone, Debug, ValueEnum)]
pub enum SlimeVrModeArg {
    Skip,
    Appimage,
    Flatpak,
    Aur,
}

impl SlimeVrModeArg {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::Appimage => "appimage",
            Self::Flatpak => "flatpak",
            Self::Aur => "aur",
        }
    }
}

#[derive(Clone, Debug, ValueEnum)]
pub enum VrcxModeArg {
    Skip,
    Appimage,
    Aur,
}

impl VrcxModeArg {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::Appimage => "appimage",
            Self::Aur => "aur",
        }
    }
}

#[derive(Args, Debug, Clone)]
pub struct OscArgs {
    #[arg(long, value_enum, help = "Heart rate source")]
    pub source: Option<HrSourceArg>,

    #[arg(long, help = "VRChat OSC host:port (default 127.0.0.1:9000)")]
    pub vrchat: Option<String>,

    #[arg(long, help = "HTTP HR listener bind address")]
    pub bind: Option<String>,

    #[arg(long, help = "HTTP HR listener port (1024-65535)")]
    pub port: Option<u16>,

    #[arg(long, help = "Bluetooth MAC address")]
    pub mac: Option<String>,

    #[arg(long, help = "32-char hex Huami Auth Key (Mi Band 7)")]
    pub auth_key: Option<String>,

    #[arg(long, help = "Scan nearby BLE HR / Mi Band 7 devices")]
    pub scan: bool,

    #[arg(long, help = "Persist Mi Band 7 MAC/Auth Key")]
    pub save_miband7: bool,

    #[arg(long, help = "Verbose BLE debug frames")]
    pub debug: bool,

    #[arg(long, help = "Seconds before HR resets to 0 (3-120)")]
    pub timeout: Option<f64>,

    #[arg(long, help = "Disable VRChat Chatbox telemetry output")]
    pub no_chatbox: bool,

    #[arg(long, help = "Disable VRChat avatar OSC HR parameters")]
    pub no_params: bool,

    #[arg(long, help = "Disable CPU/GPU/HMD hardware telemetry")]
    pub no_stats: bool,
}

#[derive(Subcommand, Debug)]
pub enum SubCmd {
    /// Run VR environment readiness checks
    Preflight {
        #[arg(long, help = "Output checks as JSON")]
        json: bool,
        #[arg(long, help = "Exit 1 when any required check has status 'error'")]
        strict: bool,
    },
    /// Print support diagnostics report (secrets redacted)
    Diagnostics,
    /// Write compact wivrn-session.sh and wire WiVRn
    #[command(name = "write-hook")]
    WriteHook,
    /// Run VR session hook on WiVRn headset connect
    #[command(name = "session-hook")]
    SessionHook,
    /// Isolate xrizer/OpenVR per VR game and clean global/non-VR prefixes
    Isolate,
    /// List configured VR Deck games
    Games {
        #[arg(long, help = "Scan Steam libraries for VR games and update games.json")]
        scan: bool,
    },
    /// Inspect or apply VR performance auto-tuning
    Perf {
        #[arg(long, value_enum, help = "Apply a performance preset")]
        profile: Option<PerfProfileArg>,
        #[arg(long, help = "Write WiVRn encoder config and sync all VR games")]
        apply: bool,
        #[arg(long, help = "Gracefully restart Steam if running during sync")]
        restart_steam: bool,
    },
    /// Inspect VR headset over USB/Wi-Fi ADB or install scrcpy
    Headset {
        #[arg(long, help = "Install official scrcpy release locally for OBS mirroring")]
        install_scrcpy: bool,
        #[arg(long, value_name = "IP", help = "Connect to headset over Wireless ADB (IP or IP:port)")]
        wifi: Option<String>,
    },
    /// Run full automatic VR stack installation
    Setup {
        #[arg(long, help = "Only install zero-sudo standalone tools (scrcpy + xrizer)")]
        bootstrap_tools: bool,
        #[arg(long, help = "Rebuild/reinstall WiVRn even if already present")]
        force_wivrn: bool,
        #[arg(long, help = "Rebuild/reinstall WayVR even if already present")]
        force_wayvr: bool,
        #[arg(long, value_enum, help = "Install SlimeVR FBT server")]
        slimevr: Option<SlimeVrModeArg>,
        #[arg(long, value_enum, help = "Install VRCX-0 companion")]
        vrcx: Option<VrcxModeArg>,
    },
}

#[derive(Parser, Debug)]
#[command(
    name = "vr-deck",
    version = VERSION,
    about = "VR Deck: Universal Linux VR Launcher & Control Deck (Rust/GTK4)"
)]
pub struct MainCli {
    #[command(subcommand)]
    pub command: Option<SubCmd>,

    #[arg(long, help = "Start minimized to system tray")]
    pub minimized: bool,

    #[arg(long, help = "Start OSC engine immediately on GUI launch")]
    pub start_osc: bool,

    #[arg(long, help = "Run headless OSC + telemetry bridge without GUI")]
    pub osc_only: bool,

    #[arg(
        long,
        num_args = 0..=1,
        default_missing_value = "",
        value_name = "MAC",
        help = "Open real-time BLE RSSI signal strength meter window"
    )]
    pub rssi: Option<String>,

    #[command(flatten)]
    pub osc: OscArgs,
}

#[derive(Parser, Debug)]
#[command(
    name = "vr-deck-osc",
    version = VERSION,
    about = "Headless VRChat OSC + HR telemetry bridge (Rust)"
)]
pub struct OscCli {
    #[command(flatten)]
    pub osc: OscArgs,
}

fn set_process_comm(name: &str) {
    let short: String = name.chars().take(15).collect();
    if let Ok(cstr) = CString::new(short) {
        unsafe {
            libc::prctl(libc::PR_SET_NAME, cstr.as_ptr() as usize, 0, 0, 0);
        }
    }
}

fn run_osc_headless(args: &OscArgs) -> i32 {
    let mut cfg = load_config(None);

    if let Some(ref src) = args.source {
        cfg.hr_source = src.as_str().to_string();
    }
    if let Some(ref vrchat) = args.vrchat {
        match parse_host_port(vrchat, 9000) {
            Ok((host, port)) => {
                cfg.vrchat_host = host;
                cfg.vrchat_port = port;
            }
            Err(e) => {
                eprintln!("Invalid --vrchat value {vrchat:?}: {e}");
                return 2;
            }
        }
    }
    if let Some(ref bind) = args.bind {
        cfg.http_bind = bind.clone();
    }
    if let Some(port) = args.port {
        if port < 1024 {
            eprintln!("--port must be between 1024 and 65535");
            return 2;
        }
        cfg.http_port = port;
    }
    if let Some(ref mac) = args.mac {
        let up = mac.trim().to_ascii_uppercase();
        if args.save_miband7 || cfg.hr_source != "ble_hr" {
            cfg.miband7_mac = up;
        } else {
            cfg.ble_hr_mac = up;
        }
    }
    if let Some(ref key) = args.auth_key {
        match parse_auth_key(key) {
            Ok(bytes) => {
                let mut hex = String::with_capacity(32);
                for b in bytes {
                    use std::fmt::Write;
                    let _ = write!(&mut hex, "{b:02x}");
                }
                cfg.miband7_auth_key = hex;
            }
            Err(e) => {
                eprintln!("Invalid --auth-key: {e}");
                return 2;
            }
        }
    }
    if let Some(timeout) = args.timeout {
        if !(3.0..=120.0).contains(&timeout) {
            eprintln!("--timeout must be between 3 and 120 seconds");
            return 2;
        }
        cfg.hr_timeout_sec = timeout;
    }
    if args.no_chatbox {
        cfg.enable_chatbox = false;
    }
    if args.no_params {
        cfg.enable_params = false;
    }
    if args.no_stats {
        cfg.enable_stats = false;
    }
    if args.debug {
        cfg.ble_debug = true;
    }

    sanitize_config(&mut cfg);

    if args.scan {
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("Failed to initialize async runtime: {e}");
                return 1;
            }
        };
        match rt.block_on(scan_ble_hr_devices(6.0)) {
            Ok(matches) => {
                for dev in matches {
                    println!(
                        "[{:<7}] {}  RSSI={:>4}  {}  uuids={:?}",
                        dev.kind, dev.addr, dev.rssi, dev.name, dev.uuids
                    );
                }
                return 0;
            }
            Err(e) => {
                eprintln!("BLE scan failed: {e}");
                return 1;
            }
        }
    }

    if args.save_miband7 {
        if args.auth_key.is_none() {
            eprintln!("--save-miband7 requires --auth-key <32-hex-chars>");
            return 2;
        }
        if let Err(e) = save_config(&mut cfg, None) {
            eprintln!("Failed to save config: {e}");
            return 1;
        }
        let mac_disp = if cfg.miband7_mac.is_empty() {
            "auto"
        } else {
            &cfg.miband7_mac
        };
        println!("Saved Mi Band 7 config for MAC={mac_disp}");
        return 0;
    }

    let log_cb = Arc::new(|line: String| {
        println!("{line}");
    });
    let engine = OscBridgeEngine::new(cfg.clone(), None, Some(log_cb));
    engine.set_ble_debug(cfg.ble_debug);
    engine.start(Some(cfg));

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    rt.block_on(async {
        let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
            .expect("sigint handler");
        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("sigterm handler");
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        loop {
            tokio::select! {
                _ = sigint.recv() => break,
                _ = sigterm.recv() => break,
                _ = tick.tick() => {
                    if !engine.is_running() {
                        break;
                    }
                }
            }
        }
    });

    engine.stop();
    0
}

fn cmd_preflight(json: bool, strict: bool) -> i32 {
    let cfg = load_config(None);
    let results = run_preflight_checks(&cfg);
    if json {
        match serde_json::to_string_pretty(&results) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("JSON serialization error: {e}");
                return 1;
            }
        }
    } else {
        for r in &results {
            println!("[{:<5}] {}: {}", r.status.to_ascii_uppercase(), r.title, r.summary);
        }
    }
    if strict && results.iter().any(|r| r.status == "error") {
        1
    } else {
        0
    }
}

fn cmd_diagnostics() -> i32 {
    let cfg = load_config(None);
    let checks = run_preflight_checks(&cfg);
    print!("{}", build_diagnostics_report(&cfg, Some(&checks), None));
    0
}

fn cmd_write_hook() -> i32 {
    let cfg = load_config(None);
    let (ok, msg) = write_compact_wivrn_session_sh(&cfg, None);
    println!("{msg}");
    if ok { 0 } else { 1 }
}

fn cmd_session_hook() -> i32 {
    let cfg = load_config(None);
    let exe = std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().to_string());
    run_wivrn_session_hook(&cfg, exe.as_deref())
}

fn cmd_isolate() -> i32 {
    let cfg = load_config(None);
    let (ok, msg) = configure_vr_games_isolation(&cfg, &|m| println!("{m}"));
    println!("{msg}");
    if ok { 0 } else { 1 }
}

fn cmd_games(scan: bool) -> i32 {
    let cfg = load_config(None);
    let mut games = load_games(None);
    if scan || games.is_empty() {
        let (synced, changed) = sync_discovered_vr_games(games, &cfg.companion_cmd);
        games = synced;
        if changed {
            let _ = save_games(&games, None);
        }
    }
    for g in &games {
        let tag = if g.source == "steam" {
            format!("steam:{}", g.steam_appid)
        } else {
            "custom".to_string()
        };
        println!("[{:<13}] {} ({tag})", g.vr_runtime, g.name);
    }
    0
}

fn cmd_perf(profile: Option<PerfProfileArg>, apply: bool, restart_steam: bool) -> i32 {
    let mut cfg = load_config(None);
    let has_profile = profile.is_some();
    if let Some(p) = profile {
        apply_perf_profile_preset(&mut cfg, p.as_str());
        if let Err(e) = save_config(&mut cfg, None) {
            eprintln!("Failed to save config: {e}");
            return 1;
        }
    }
    if apply || has_profile {
        let (ok_w, msg_w) = apply_wivrn_performance_config(&cfg);
        println!("{msg_w}");
        let log = |m: &str| println!("{m}");
        let (ok_s, msg_s) = sync_all_vr_games_to_steam(&cfg, None, restart_steam, Some(&log));
        println!("{msg_s}");
        return if ok_w && ok_s { 0 } else { 1 };
    }

    let snap = probe_performance_snapshot(&cfg);
    println!(
        "Profile: {} | Codec: {} {}-bit | NVENC: {}",
        cfg.perf_profile,
        cfg.wivrn_codec.to_ascii_uppercase(),
        cfg.wivrn_bit_depth,
        cfg.wivrn_nvenc_preset
    );
    println!("GPU: {} ({})", snap.gpu_name, snap.gpu_vendor);
    println!(
        "NTSYNC: {} | CAP_SYS_NICE: {} | Power: {}",
        if snap.ntsync_available { "OK" } else { "N/A" },
        if snap.cap_sys_nice_ok { "OK" } else { "missing" },
        if snap.power_profile.is_empty() {
            "N/A"
        } else {
            &snap.power_profile
        }
    );
    0
}

fn cmd_headset(do_install_scrcpy: bool, wifi: Option<String>) -> i32 {
    if do_install_scrcpy {
        let (ok, msg) = install_scrcpy(&|m| println!("{m}"), None);
        println!("{msg}");
        return if ok { 0 } else { 1 };
    }
    if let Some(ref ip) = wifi {
        let (ok, msg) = connect_wifi_adb(ip);
        println!("{msg}");
        if !ok {
            return 1;
        }
    }
    let cfg = load_config(None);
    let info = probe_headset(&cfg.headset_wifi_ip, false, true);
    let bat = match info.battery_pct {
        Some(pct) => format!(
            "{pct}%{}",
            if info.charging { " (charging)" } else { "" }
        ),
        None => "N/A".to_string(),
    };
    let sto = match (info.storage_free_gb, info.storage_total_gb) {
        (Some(free), Some(total)) if total > 0.0 => format!("{free:.1}/{total:.0} GB free"),
        _ => "N/A".to_string(),
    };
    println!(
        "Headset: {} [{}]  |  Connection: {}",
        info.display_name, info.model_key, info.connection_type
    );
    println!(
        "Battery: {bat}  |  Storage: {sto}  |  Wi-Fi IP: {}",
        if info.wifi_ip.is_empty() {
            "N/A"
        } else {
            &info.wifi_ip
        }
    );
    println!(
        "ADB: {}  |  scrcpy: {}",
        if info.adb_available { "OK" } else { "missing" },
        if info.scrcpy_available { "OK" } else { "missing" }
    );
    0
}

fn cmd_setup(
    bootstrap_tools: bool,
    force_wivrn: bool,
    force_wayvr: bool,
    slimevr: Option<SlimeVrModeArg>,
    vrcx: Option<VrcxModeArg>,
) -> i32 {
    if bootstrap_tools {
        let (ok1, msg1) = install_scrcpy(&|m| println!("{m}"), None);
        println!("{msg1}");
        let (ok2, msg2) = install_xrizer(&|m| println!("{m}"), None);
        println!("{msg2}");
        return if ok1 && ok2 { 0 } else { 1 };
    }

    let mut cfg = load_config(None);
    if let Some(s) = slimevr {
        cfg.slimevr_mode = s.as_str().to_string();
    }
    if let Some(v) = vrcx {
        cfg.vrcx_mode = v.as_str().to_string();
    }

    let found = detect_installed_software(&cfg);
    let plan = AutoSetupPlan {
        do_wivrn: force_wivrn || !found.contains_key("wivrn"),
        do_wayvr: force_wayvr || !found.contains_key("wayvr"),
        do_vrcx: cfg.vrcx_mode != "skip" && !found.contains_key("vrcx0"),
        do_slimevr: cfg.slimevr_mode != "skip" && !found.contains_key("slimevr"),
        do_rapl: true,
        do_hook: true,
        do_firewall: true,
        do_xrizer: true,
        do_scrcpy: true,
        do_rt_prio: true,
        do_vrchat_launch: true,
        auto_install_deps: true,
    };

    let (ok, msg) = run_auto_setup(&mut cfg, &plan, &|m| println!("{m}"), None);
    println!("{msg}");
    if ok {
        cfg.onboarding_completed = true;
        let _ = save_config(&mut cfg, None);
    }
    if ok { 0 } else { 1 }
}

pub fn run_main_cli() -> i32 {
    set_process_comm("vr-deck");
    let cli = MainCli::parse();

    if let Some(sub) = cli.command {
        return match sub {
            SubCmd::Preflight { json, strict } => cmd_preflight(json, strict),
            SubCmd::Diagnostics => cmd_diagnostics(),
            SubCmd::WriteHook => cmd_write_hook(),
            SubCmd::SessionHook => cmd_session_hook(),
            SubCmd::Isolate => cmd_isolate(),
            SubCmd::Games { scan } => cmd_games(scan),
            SubCmd::Perf {
                profile,
                apply,
                restart_steam,
            } => cmd_perf(profile, apply, restart_steam),
            SubCmd::Headset {
                install_scrcpy,
                wifi,
            } => cmd_headset(install_scrcpy, wifi),
            SubCmd::Setup {
                bootstrap_tools,
                force_wivrn,
                force_wayvr,
                slimevr,
                vrcx,
            } => cmd_setup(bootstrap_tools, force_wivrn, force_wayvr, slimevr, vrcx),
        };
    }

    if let Some(mac) = cli.rssi {
        return crate::ui::run_rssi_gui(&mac);
    }

    if cli.osc_only || cli.osc.scan || cli.osc.save_miband7 {
        return run_osc_headless(&cli.osc);
    }

    crate::ui::run_gui(cli.minimized, cli.start_osc)
}

pub fn run_osc_cli() -> i32 {
    set_process_comm("vr-deck-osc");
    let cli = OscCli::parse();
    run_osc_headless(&cli.osc)
}
