//! Core Rust backend library for VR Deck 2.1.0.

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod assets;
pub mod config;
pub mod diagnostics;
pub mod fork_builder;
pub mod games;
pub mod headset;
pub mod i18n;
pub mod osc_service;
pub mod paths;
pub mod performance;
pub mod preflight;
pub mod telemetry;
pub mod vr_session;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{normalize_hex_key, normalize_mac, sanitize_config, AppConfig};
    use crate::games::{build_steam_launch_options, set_steam_app_launch_options_in_vdf, GameEntry};
    use crate::headset::{
        classify_headset_model, compute_vr_crop, parse_adb_devices, parse_df_sdcard,
        parse_dumpsys_battery, parse_headset_ip, parse_wm_size,
    };
    use crate::osc_service::{encode_osc_message, parse_host_port, OscArg};
    use crate::performance::{apply_perf_profile_preset, build_vr_game_perf_env};
    use crate::telemetry::{format_vrchat_chatbox, ChatboxFormatOptions, SystemTelemetry};
    use crate::vr_session::{render_compact_wivrn_session_sh, AudioStandbyGuard};

    #[test]
    fn test_config_sanitization_and_normalization() {
        assert_eq!(normalize_mac("ea-dd-da-7e-76-31"), "EA:DD:DA:7E:76:31");
        assert_eq!(
            normalize_hex_key("0xB018EED60C15F285EAB4CE99C57B4695"),
            "b018eed60c15f285eab4ce99c57b4695"
        );
        let mut cfg = AppConfig {
            language: "fr".into(),
            hr_source: "unknown".into(),
            http_port: 80,
            osc_interval_sec: 0.2,
            hr_timeout_sec: 999.0,
            miband7_auth_key: "deadbeef".into(),
            mirror_fps: 240,
            mirror_angle: -90,
            ..Default::default()
        };
        sanitize_config(&mut cfg);
        assert_eq!(cfg.language, "auto");
        assert_eq!(cfg.hr_source, "miband7");
        assert_eq!(cfg.http_port, 1024);
        assert_eq!(cfg.osc_interval_sec, 1.5);
        assert_eq!(cfg.hr_timeout_sec, 120.0);
        assert!(cfg.miband7_auth_key.is_empty());
        assert_eq!(cfg.mirror_fps, 120);
        assert_eq!(cfg.mirror_angle, -30);
    }

    #[test]
    fn test_osc_encoding_and_host_port_parsing() {
        let pkt = encode_osc_message(
            "/chatbox/input",
            &[OscArg::Str("hi"), OscArg::Bool(true), OscArg::Bool(false)],
        );
        assert_eq!(pkt.len() % 4, 0);
        assert!(pkt.starts_with(b"/chatbox/input\0\0,sTF\0\0\0\0hi\0\0"));

        assert_eq!(
            parse_host_port("127.0.0.1:9001", 9000).unwrap(),
            ("127.0.0.1".into(), 9001)
        );
        assert_eq!(
            parse_host_port("[::1]:9002", 9000).unwrap(),
            ("::1".into(), 9002)
        );
        assert_eq!(
            parse_host_port("localhost", 9000).unwrap(),
            ("localhost".into(), 9000)
        );
        assert!(parse_host_port("", 9000).is_err());
        assert!(parse_host_port("127.0.0.1:0", 9000).is_err());
    }

    #[test]
    fn test_chatbox_formatting_144_char_budget() {
        let stats = SystemTelemetry {
            cpu_pct: Some(35),
            cpu_temp_c: Some(62),
            cpu_power_w: Some(55.4),
            gpu_pct: Some(72),
            gpu_temp_c: Some(68),
            gpu_power_w: Some(180.0),
            gpu_vendor: "nvidia".into(),
            hmd_battery_pct: Some(84),
            hmd_charging: true,
        };
        let out = format_vrchat_chatbox(
            Some(78),
            Some(&stats),
            ChatboxFormatOptions {
                custom_note: &"A".repeat(180),
                ..Default::default()
            },
        );
        assert!(out.chars().count() <= 144);
        assert!(out.contains("♥ 78 BPM"));
        assert!(out.contains("VR 84%+"));
        assert!(out.contains("CPU 35%"));
        assert!(out.contains("GPU 72%"));
    }

    #[test]
    fn test_headset_parsers_and_crop() {
        assert_eq!(
            classify_headset_model("Quest 3", "eureka"),
            ("quest3".into(), "Meta Quest 3".into(), 20)
        );
        assert_eq!(
            classify_headset_model("PICO 4 Ultra", ""),
            ("pico4".into(), "PICO 4".into(), 0)
        );

        let devs = parse_adb_devices(
            "List of devices attached\n1WMHH81234\tdevice usb:1-2\n192.168.1.42:5555\tunauthorized\n",
        );
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].0, "1WMHH81234");
        assert_eq!(devs[0].1, "device");
        assert_eq!(devs[1].1, "unauthorized");

        assert_eq!(
            parse_dumpsys_battery("  level: 87\n  USB powered: true\n"),
            (Some(87), true)
        );
        assert_eq!(
            parse_df_sdcard("Filesystem 1K-blocks Used Available Use%\n/dev/fuse 115343360 52428800 62914560 45%\n"),
            (Some(60.0), Some(110.0))
        );
        assert_eq!(
            parse_headset_ip("192.168.1.0/24 dev wlan0 proto kernel scope link src 192.168.1.77"),
            "192.168.1.77"
        );
        assert_eq!(parse_wm_size("Physical size: 4128x2208"), (4128, 2208));

        let crop = compute_vr_crop("quest3", (4128, 2208), "widescreen", "left");
        assert!(!crop.is_empty());
        assert_eq!(compute_vr_crop("quest3", (4128, 2208), "full", "left"), "");
    }

    #[test]
    fn test_vdf_launch_options_and_perf_presets() {
        let sample_vdf = r#""UserLocalConfigStore"
{
	"Software"
	{
		"Valve"
		{
			"Steam"
			{
				"apps"
				{
					"438100"
					{
						"LastPlayed"		"1700000000"
					}
				}
			}
		}
	}
}
"#;
        let mut cfg = AppConfig::default();
        apply_perf_profile_preset(&mut cfg, "max_fps");
        assert_eq!(cfg.wivrn_nvenc_preset, "P1");
        let perf_env = build_vr_game_perf_env(&cfg, Some("nvidia"));
        assert_eq!(perf_env.get("LD_PRELOAD").map(String::as_str), Some(""));
        assert_eq!(
            perf_env.get("PROTON_ENABLE_NVAPI").map(String::as_str),
            Some("1")
        );

        let game = GameEntry {
            id: "steam:438100".into(),
            name: "VRChat".into(),
            source: "steam".into(),
            steam_appid: "438100".into(),
            vr_runtime: "openxr".into(),
            extra_args: "--enable-debug-gui".into(),
            ..Default::default()
        };
        let opts = build_steam_launch_options(&game, "", Some(&cfg));
        assert!(opts.contains("PRESSURE_VESSEL_IMPORT_OPENXR_1_RUNTIMES=1"));
        assert!(opts.contains("%command%"));
        assert!(opts.contains("--enable-debug-gui"));

        let (updated, changed) =
            set_steam_app_launch_options_in_vdf(sample_vdf, "438100", &|_| opts.clone());
        assert!(changed);
        assert!(updated.contains("LaunchOptions"));
        assert!(updated.contains("--enable-debug-gui"));
    }

    #[test]
    fn test_session_script_and_dsp_filter() {
        let cfg = AppConfig::default();
        let sh = render_compact_wivrn_session_sh(&cfg);
        assert!(sh.starts_with("#!/bin/sh\n"));
        assert!(sh.contains("wayvr-overlay"));
        assert!(sh.contains("vr-deck-osc"));

        let dsp = serde_json::json!({"node.name": "jamesdsp_sink"}).as_object().unwrap().clone();
        assert!(AudioStandbyGuard::is_internal_dsp_stream(&dsp));
        let game = serde_json::json!({"application.name": "VRChat"}).as_object().unwrap().clone();
        assert!(!AudioStandbyGuard::is_internal_dsp_stream(&game));
    }

    #[test]
    fn test_embedded_patches_present() {
        assert_eq!(assets::WAYVR_PATCHES.len(), 11);
        assert_eq!(assets::WIVRN_PATCHES.len(), 2);
        assert!(assets::APP_ICON_SVG.contains("<svg"));
    }

    #[test]
    fn test_osc_global_lock_single_instance() {
        use std::os::unix::io::AsRawFd;
        assert!(vr_session::try_acquire_osc_lock());
        // A second independent file descriptor to the same lock file must fail flock(LOCK_EX|LOCK_NB)
        let f2 = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(paths::osc_lock_path())
            .expect("open osc lock");
        let rc = unsafe { libc::flock(f2.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        assert_ne!(rc, 0, "second descriptor must not acquire held OSC lock");
        vr_session::release_osc_lock();
        let rc2 = unsafe { libc::flock(f2.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(rc2, 0, "lock should be acquirable after release");
        unsafe { libc::flock(f2.as_raw_fd(), libc::LOCK_UN) };
    }

    #[test]
    fn test_config_roundtrip_0600_and_games_store() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("vr-deck-rs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let cfg_path = base.join("config.json");
        let mut cfg = AppConfig {
            language: "ru".into(),
            hr_source: "ble_hr".into(),
            miband7_auth_key: "ab".repeat(16),
            chatbox_compact: true,
            chatbox_custom_note: "VR".into(),
            slimevr_mode: "flatpak".into(),
            audio_auto_switch: false,
            ..Default::default()
        };
        config::save_config(&mut cfg, Some(&cfg_path)).unwrap();
        let mode = std::fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let loaded = config::load_config(Some(&cfg_path));
        assert_eq!(loaded.language, "ru");
        assert_eq!(loaded.hr_source, "ble_hr");
        assert!(loaded.chatbox_compact);
        assert_eq!(loaded.slimevr_mode, "flatpak");
        assert!(!loaded.audio_auto_switch);

        let games_path = base.join("games.json");
        let list = vec![GameEntry {
            id: "steam:438100".into(),
            name: "VRChat".into(),
            source: "steam".into(),
            steam_appid: "438100".into(),
            vr_runtime: "openxr".into(),
            ..Default::default()
        }];
        games::save_games(&list, Some(&games_path)).unwrap();
        let loaded_games = games::load_games(Some(&games_path));
        assert_eq!(loaded_games.len(), 1);
        assert_eq!(loaded_games[0].name, "VRChat");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_incremental_file_tailer_and_rotation() {
        let base =
            std::env::temp_dir().join(format!("vr-deck-rs-tailer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let log_file = base.join("app.log");
        let lines: Vec<String> = (0..200)
            .map(|i| format!("line-{i:05} {}", "x".repeat(40)))
            .collect();
        std::fs::write(&log_file, lines.join("\n") + "\n").unwrap();

        let mut tailer = vr_session::IncrementalFileTailer::new(log_file.clone(), 10);
        let first = tailer.poll();
        assert_eq!(first.len(), 10);
        assert!(first.last().unwrap().starts_with("line-00199 "));
        assert!(tailer.poll().is_empty());

        let rotated = base.join("app.log.new");
        std::fs::write(&rotated, "fresh-1\nfresh-2\n").unwrap();
        std::fs::rename(&rotated, &log_file).unwrap();
        assert_eq!(tailer.poll(), vec!["fresh-1", "fresh-2"]);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_diagnostics_redacts_secrets_and_i18n_parity() {
        let secret_key = "a1b2c3d4".repeat(4);
        let secret_tok = "super-secret-pulsoid-token";
        let cfg = AppConfig {
            miband7_auth_key: secret_key.clone(),
            pulsoid_token: secret_tok.into(),
            ..Default::default()
        };
        let checks = preflight::run_preflight_checks(&cfg);
        assert!(!checks.is_empty());
        let report = diagnostics::build_diagnostics_report(&cfg, Some(&checks), None);
        assert!(report.contains(&format!("VR Deck {VERSION}")));
        assert!(!report.contains(&secret_key));
        assert!(!report.contains(secret_tok));
        assert!(report.contains("auth_key_set=true"));
        assert!(report.contains("pulsoid_token_set=true"));

        assert_eq!(i18n::tr("en", "tab.games"), "VR Games");
        assert_eq!(i18n::tr("ru", "tab.games"), "VR-игры");
        assert_eq!(
            i18n::tr_hr_status("en", "invalid_auth_key"),
            "Invalid Mi Band 7 Auth Key"
        );
        assert!(!i18n::tr_hr_status("ru", "bluez_busy").is_empty());
    }

    #[test]
    fn test_osc_pulsoid_blank_token_http_and_clean_stop() {
        use std::net::{TcpListener, UdpSocket};
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let http_port = tcp.local_addr().unwrap().port();
        drop(tcp);

        let udp_rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        udp_rx
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let osc_port = udp_rx.local_addr().unwrap().port();

        let snaps: Arc<Mutex<Vec<osc_service::BridgeSnapshot>>> =
            Arc::new(Mutex::new(Vec::new()));
        let snaps_cb = snaps.clone();

        let cfg = AppConfig {
            hr_source: "pulsoid".into(),
            pulsoid_token: String::new(),
            http_bind: "127.0.0.1".into(),
            http_port,
            vrchat_host: "127.0.0.1".into(),
            vrchat_port: osc_port,
            enable_stats: false,
            enable_params: true,
            enable_chatbox: true,
            osc_interval_sec: 1.5,
            ..Default::default()
        };

        let eng = osc_service::OscBridgeEngine::new(
            cfg,
            Some(Arc::new(move |s| snaps_cb.lock().unwrap().push(s))),
            None,
        );
        eng.start(None);

        let mut ok_http = false;
        for _ in 0..40 {
            if let Ok(resp) = ureq::get(&format!("http://127.0.0.1:{http_port}/health")).call() {
                if resp.status() == 200 {
                    ok_http = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            ok_http,
            "Pulsoid with blank token did not start local HTTP listener"
        );

        let body: serde_json::Value = ureq::get(&format!("http://127.0.0.1:{http_port}/hr?bpm=88"))
            .call()
            .unwrap()
            .into_json()
            .unwrap();
        assert_eq!(body["ok"], serde_json::json!(true));
        assert_eq!(body["bpm"], serde_json::json!(88));

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if snaps.lock().unwrap().iter().any(|s| s.bpm == 88) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(snaps
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.bpm == 88 && s.sample_seq >= 1));

        eng.stop();

        let mut received: Vec<Vec<u8>> = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok((n, _)) = udp_rx.recv_from(&mut buf) {
            received.push(buf[..n].to_vec());
        }
        assert!(received.iter().any(|p| {
            p.windows(b"/avatar/parameters/isHRConnected".len())
                .any(|w| w == b"/avatar/parameters/isHRConnected")
                && p.ends_with(b",F\0\0")
        }));
    }
}
