//! Read-only diagnostics report for bug reports and the GUI 'Copy diagnostics' action.

use crate::config::{autostart_enabled, AppConfig};
use crate::games::{is_global_openvr_polluted, load_games};
use crate::paths::{
    config_file, games_file, is_isolated_config, wivrn_config_file, wivrn_session_script,
};
use crate::preflight::{detect_distro_id, detect_gpu_vendor, CheckResult};
use crate::telemetry::detect_cpu_vendor;
use crate::VERSION;

/// Build a compact plain-text snapshot safe to paste into a GitHub issue (secrets redacted).
pub fn build_diagnostics_report(
    cfg: &AppConfig,
    results: Option<&[CheckResult]>,
    extra: Option<&[String]>,
) -> String {
    let session = std::env::var("XDG_SESSION_TYPE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                "wayland".into()
            } else {
                "x11".into()
            }
        });
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .or_else(|_| std::env::var("DESKTOP_SESSION"))
        .unwrap_or_else(|_| "?".into());

    let cfg_path = config_file();
    let wivrn_cfg = wivrn_config_file();
    let session_sh = wivrn_session_script();
    let g_path = games_file();
    let games = load_games(None);
    let (polluted, poll_reason) = is_global_openvr_polluted();

    let mut lines = vec![
        format!("VR Deck {VERSION} (Rust / GTK4 + libadwaita)"),
        format!("Generated: {}", chrono::Local::now().format("%Y-%m-%dT%H:%M:%S")),
        format!("OS: {} ({})", std::env::consts::OS, std::env::consts::ARCH),
        format!("Distro family: {}", detect_distro_id()),
        format!("Session: {session} (desktop={desktop})"),
        format!("CPU: {}", detect_cpu_vendor()),
        format!("GPU: {}", detect_gpu_vendor()),
        format!("Config isolated: {}", is_isolated_config()),
        String::new(),
        "Settings:".into(),
        format!(
            "  language={} hr_source={} stats={} chatbox={}",
            cfg.language, cfg.hr_source, cfg.enable_stats, cfg.enable_chatbox
        ),
        format!(
            "  vrchat={}:{} http={}:{} interval={}s",
            cfg.vrchat_host, cfg.vrchat_port, cfg.http_bind, cfg.http_port, cfg.osc_interval_sec
        ),
        format!(
            "  auth_key_set={} pulsoid_token_set={} audio_auto_switch={}",
            !cfg.miband7_auth_key.is_empty(),
            !cfg.pulsoid_token.is_empty(),
            cfg.audio_auto_switch
        ),
        format!(
            "  per_game_vr_isolation={} global_openvr_clean={} games_count={}",
            cfg.per_game_vr_isolation,
            !polluted,
            games.len()
        ),
        format!(
            "  onboarding_completed={} autostart={}",
            cfg.onboarding_completed,
            autostart_enabled()
        ),
        format!(
            "  wivrn_build={} wayvr_build={} slimevr={}",
            cfg.wivrn_build_mode, cfg.wayvr_build_mode, cfg.slimevr_mode
        ),
        String::new(),
        "Paths:".into(),
        format!("  config: {} (exists={})", cfg_path.display(), cfg_path.is_file()),
        format!("  games: {} (exists={})", g_path.display(), g_path.is_file()),
        format!(
            "  wivrn config: {} (exists={})",
            wivrn_cfg.display(),
            wivrn_cfg.is_file()
        ),
        format!(
            "  session hook: {} (exists={})",
            session_sh.display(),
            session_sh.is_file()
        ),
    ];

    if polluted {
        lines.push(format!("  global OpenVR warning: {poll_reason}"));
    }
    if let Some(res_list) = results {
        lines.push(String::new());
        lines.push("Environment checks:".into());
        for res in res_list {
            lines.push(format!(
                "  [{:<5}] {}: {} — {}",
                res.status.to_ascii_uppercase(),
                res.check_id,
                res.title,
                res.summary
            ));
        }
    }
    if let Some(extra_lines) = extra {
        lines.push(String::new());
        lines.extend(extra_lines.iter().cloned());
    }
    format!("{}\n", lines.join("\n").trim_end())
}
