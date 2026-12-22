//! Main VR Deck GTK4 + libadwaita shell: left navigation rail, 6 pages, status poller, IPC, and system tray.

use std::cell::RefCell;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Local;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::json;
use vr_deck_core::config::{load_config, save_config, AppConfig};
use vr_deck_core::fork_builder::configure_vr_games_isolation;
use vr_deck_core::games::{sync_all_vr_games_to_steam, GameEntry};
use vr_deck_core::headset::HeadsetInfo;
use vr_deck_core::i18n::{detect_language, tr, tr_fmt};
use vr_deck_core::osc_service::{BridgeSnapshot, OscBridgeEngine};
use vr_deck_core::paths::{
    gui_log_path, gui_pid_path, gui_socket_path, ui_settings_file, wivrn_config_file,
};
use vr_deck_core::performance::{apply_wivrn_performance_config, PowerProfileGuard};
use vr_deck_core::vr_session::{
    ensure_wayvr_default_settings, is_headset_connected, launch_companion, launch_game,
    launch_slimevr, launch_wivrn_dashboard, probe_vr_status, release_gui_instance_lock,
    start_wayvr_overlay, stop_external_osc_units, stop_wayvr_overlay, try_activate_existing_gui,
    write_compact_wivrn_session_sh, AudioStandbyGuard, VrStatus,
};
use vr_deck_core::VERSION;

use super::icons::{set_image_svg, svg_image};
use super::setup_wizard::{SetupWizardWindow, WizardCallbacks};
use super::tab_games::{GamesCallbacks, GamesTab};
use super::tab_headset::{HeadsetCallbacks, HeadsetMirrorTab};
use super::tab_home::{HomeCallbacks, HomeTab};
use super::tab_osc::{OscCallbacks, OscTelemetryTab};
use super::tab_perf::{PerfCallbacks, PerformanceTab};
use super::tab_settings::{SettingsCallbacks, SettingsTab};
use super::theme::{apply_theme_mode, reload_css, theme_tokens};
use super::tray::{TrayCommand, TrayHandle};
use super::widgets::{spawn_bg, NavItemButton, StatusDot};

const PAGE_NAMES: [&str; 6] = ["games", "headset", "home", "perf", "osc", "settings"];

struct SharedState {
    cfg: Arc<Mutex<AppConfig>>,
    games_snapshot: Arc<Mutex<Vec<GameEntry>>>,
    lang: String,
    force_quit: bool,
    shutting_down: bool,
    vr_status: VrStatus,
    hmd_info: Option<HeadsetInfo>,
    osc_snap: BridgeSnapshot,
    engine: Option<Arc<OscBridgeEngine>>,
    osc_starting: bool,
    ble_pause_depth: usize,
    osc_was_running_before_ble_pause: bool,
    wizard: Option<SetupWizardWindow>,
    wait_hmd_win: Option<adw::Window>,
    wait_hmd_cancel: Option<Arc<AtomicBool>>,
    bg_stop: Arc<AtomicBool>,
    poller_wake: Arc<AtomicBool>,
    visible_flag: Arc<AtomicBool>,
}

#[derive(Clone)]
struct MainShell {
    app: adw::Application,
    window: adw::ApplicationWindow,
    st: Rc<RefCell<SharedState>>,
    tray: Rc<TrayHandle>,
    brand_icon: gtk4::Image,
    nav_buttons: Vec<NavItemButton>,
    sb_hmd_dot: StatusDot,
    lbl_sb_hmd: gtk4::Label,
    btn_theme: gtk4::Button,
    img_theme: gtk4::Image,
    lbl_theme_btn: gtk4::Label,
    btn_lang: gtk4::Button,
    stack: gtk4::Stack,
    tab_games: GamesTab,
    tab_headset: HeadsetMirrorTab,
    tab_home: HomeTab,
    tab_perf: PerformanceTab,
    tab_osc: OscTelemetryTab,
    tab_settings: SettingsTab,
    log_tx: tokio::sync::mpsc::UnboundedSender<(String, String)>,
    osc_snap_tx: tokio::sync::mpsc::UnboundedSender<BridgeSnapshot>,
}

impl MainShell {
    fn get_cfg_clone(&self) -> AppConfig {
        self.st.borrow().cfg.lock().unwrap().clone()
    }

    fn save_cfg(&self, mut cfg: AppConfig) {
        let _ = save_config(&mut cfg, None);
        *self.st.borrow().cfg.lock().unwrap() = cfg;
    }

    fn sync_games_snapshot(&self) {
        let list = self.tab_games.games();
        *self.st.borrow().games_snapshot.lock().unwrap() = list;
    }

    fn log(&self, source: &str, msg: &str) {
        let _ = self.log_tx.send((source.to_string(), msg.to_string()));
    }

    fn handle_log_line(&self, source: &str, msg: &str) {
        let ts = Local::now().format("%H:%M:%S");
        let formatted = format!("{ts} {msg}");
        self.tab_settings.append_log_line(source, &formatted);
        let lp = gui_log_path();
        if let Some(p) = lp.parent() {
            let _ = fs::create_dir_all(p);
        }
        if let Ok(mut fh) = OpenOptions::new().create(true).append(true).open(&lp) {
            let _ = writeln!(fh, "[{source}] {formatted}");
        }
    }

    fn set_page(&self, idx: usize) {
        if let Some(&name) = PAGE_NAMES.get(idx) {
            self.stack.set_visible_child_name(name);
            for (i, btn) in self.nav_buttons.iter().enumerate() {
                btn.set_active(i == idx);
            }
            if idx == 1 {
                self.tab_headset.on_shown();
            } else if idx == 3 {
                self.tab_perf.refresh_hardware();
            }
        }
    }

    fn refresh_theme_widgets(&self) {
        let t = theme_tokens();
        set_image_svg(&self.brand_icon, "brand", t.accent, 22);
        for btn in &self.nav_buttons {
            btn.refresh_theme();
        }
        let cfg = self.get_cfg_clone();
        let lang = self.st.borrow().lang.clone();
        let icon_name = match cfg.theme_mode.as_str() {
            "dark" => "moon",
            "light" => "sun",
            _ => "auto_theme",
        };
        set_image_svg(&self.img_theme, icon_name, t.text_sec, 13);
        let mode_lbl = tr(&lang, &format!("theme.{}", cfg.theme_mode));
        self.lbl_theme_btn.set_text(&mode_lbl);
        self.btn_theme
            .set_tooltip_text(Some(&tr_fmt(&lang, "theme.tip", &[("mode", &mode_lbl)])));

        self.tab_games.refresh_theme();
        self.tab_headset.refresh_theme();
        self.tab_home.refresh_theme();
        self.tab_perf.refresh_theme();
        self.sb_hmd_dot.queue_draw();
    }

    fn set_theme_mode(&self, mode: &str) {
        if !matches!(mode, "auto" | "dark" | "light") {
            return;
        }
        let mut cfg = self.get_cfg_clone();
        cfg.theme_mode = mode.to_string();
        self.save_cfg(cfg);
        apply_theme_mode(mode);
        self.tab_settings.load_from_config();
        self.refresh_theme_widgets();
    }

    fn cycle_theme_mode(&self) {
        let cur = self.get_cfg_clone().theme_mode;
        let next = match cur.as_str() {
            "auto" => "dark",
            "dark" => "light",
            _ => "auto",
        };
        self.set_theme_mode(next);
    }

    fn set_language(&self, lang: &str) {
        if !matches!(lang, "ru" | "en") {
            return;
        }
        self.st.borrow_mut().lang = lang.to_string();
        let mut cfg = self.get_cfg_clone();
        cfg.language = lang.to_string();
        self.save_cfg(cfg);
        self.retranslate(lang);
    }

    fn retranslate(&self, lang: &str) {
        self.st.borrow_mut().lang = lang.to_string();
        self.window.set_title(Some(&tr(lang, "app.title")));
        let nav_keys = [
            "tab.games",
            "tab.headset",
            "tab.home",
            "tab.perf",
            "tab.hr",
            "tab.settings",
        ];
        for (btn, key) in self.nav_buttons.iter().zip(nav_keys.iter()) {
            btn.set_text(&tr(lang, key));
        }
        self.btn_lang.set_label(&lang.to_ascii_uppercase());

        self.tab_games.retranslate(lang);
        self.tab_headset.retranslate(lang);
        self.tab_home.retranslate(lang);
        self.tab_perf.retranslate(lang);
        self.tab_osc.retranslate(lang);
        self.tab_settings.retranslate(lang);
        self.update_sidebar_hmd_status();
        self.refresh_theme_widgets();
        self.tray
            .update(lang, self.st.borrow().osc_snap.running);
    }

    fn update_sidebar_hmd_status(&self) {
        let (st, hi, lang) = {
            let s = self.st.borrow();
            (s.vr_status.clone(), s.hmd_info.clone(), s.lang.clone())
        };
        let short_name = hi
            .as_ref()
            .map(|h| {
                let raw = if !h.display_name.is_empty() {
                    &h.display_name
                } else {
                    &h.known_name
                };
                raw.replace("Meta ", "")
            })
            .unwrap_or_default();

        if st.headset_connected {
            self.sb_hmd_dot.set_state("ok");
            if let Some(pct) = hi.as_ref().and_then(|h| h.battery_pct) {
                if !short_name.is_empty() {
                    self.lbl_sb_hmd.set_text(&format!("{short_name} · {pct}%"));
                    return;
                }
            }
            self.lbl_sb_hmd
                .set_text(&format!("WiVRn · {}", tr(&lang, "home.st_connected")));
        } else if let Some(ref h) = hi {
            if h.adb_connected {
                self.sb_hmd_dot.set_state("ok");
                let label = if short_name.is_empty() {
                    "Headset"
                } else {
                    &short_name
                };
                if let Some(pct) = h.battery_pct {
                    self.lbl_sb_hmd.set_text(&format!("{label} · {pct}%"));
                } else {
                    let conn = if h.connection_type == "wifi" {
                        "Wi-Fi"
                    } else {
                        "USB"
                    };
                    self.lbl_sb_hmd.set_text(&format!("{label} · {conn}"));
                }
                return;
            }
            if st.wivrn_server_active {
                self.sb_hmd_dot.set_state("info");
                self.lbl_sb_hmd
                    .set_text(&format!("WiVRn · {}", tr(&lang, "home.st_waiting")));
            } else {
                self.sb_hmd_dot.set_state("muted");
                self.lbl_sb_hmd
                    .set_text(&format!("WiVRn · {}", tr(&lang, "home.st_ready")));
            }
        } else if st.wivrn_server_active {
            self.sb_hmd_dot.set_state("info");
            self.lbl_sb_hmd
                .set_text(&format!("WiVRn · {}", tr(&lang, "home.st_waiting")));
        } else {
            self.sb_hmd_dot.set_state("muted");
            self.lbl_sb_hmd
                .set_text(&format!("WiVRn · {}", tr(&lang, "home.st_ready")));
        }
    }

    fn on_vr_status(&self, vr: VrStatus) {
        let osc = {
            let mut s = self.st.borrow_mut();
            s.vr_status = vr.clone();
            s.osc_snap.clone()
        };
        self.update_sidebar_hmd_status();
        self.tab_home.update_status(&vr, &osc);
        self.tab_games.update_running_games(&vr.running_game_ids);
    }

    fn on_osc_snapshot(&self, snap: BridgeSnapshot) {
        let (vr, lang) = {
            let mut s = self.st.borrow_mut();
            s.osc_snap = snap.clone();
            (s.vr_status.clone(), s.lang.clone())
        };
        self.tab_home.update_status(&vr, &snap);
        self.tab_osc.update_snapshot(&snap);
        self.tray.update(&lang, snap.running);
    }

    fn trigger_poller(&self) {
        self.st.borrow().poller_wake.store(true, Ordering::Relaxed);
    }

    fn on_launch_suite(&self) {
        let cfg = self.get_cfg_clone();
        self.log("session", "Launching VR Environment...");
        let cfg_bg = cfg.clone();
        let this = self.clone();
        spawn_bg(
            move || {
                let mut logs = Vec::new();
                let (ok_w, msg_w) = launch_wivrn_dashboard(Some(&cfg_bg));
                logs.push(format!("WiVRn: {msg_w}"));
                if cfg_bg.auto_start_wayvr {
                    let (_ok, m) = start_wayvr_overlay(&cfg_bg);
                    logs.push(format!("WayVR: {m}"));
                }
                if cfg_bg.auto_start_slimevr && !cfg_bg.slimevr_cmd.is_empty() {
                    let (_ok, m) = launch_slimevr(&cfg_bg);
                    logs.push(format!("SlimeVR: {m}"));
                }
                if !cfg_bg.companion_cmd.is_empty() {
                    let (_ok, m) = launch_companion(&cfg_bg);
                    logs.push(format!("Companion: {m}"));
                }
                (ok_w, logs.join(" | "))
            },
            move |(_ok, msg)| {
                if !msg.is_empty() {
                    this.log("session", &msg);
                }
                this.trigger_poller();
            },
        );
        if cfg.auto_start_osc {
            self.on_toggle_osc(true);
        }
        if cfg.auto_launch_game {
            let games = self.st.borrow().games_snapshot.lock().unwrap().clone();
            let chosen = games
                .iter()
                .find(|g| !cfg.auto_launch_game_id.is_empty() && g.id == cfg.auto_launch_game_id)
                .or_else(|| games.iter().find(|g| g.auto_launch_on_connect))
                .cloned();
            if let Some(g) = chosen {
                self.on_launch_game(g);
            }
        }
    }

    fn on_launch_wivrn(&self) {
        let cfg = self.get_cfg_clone();
        let this = self.clone();
        spawn_bg(
            move || launch_wivrn_dashboard(Some(&cfg)),
            move |(_ok, msg)| {
                if !msg.is_empty() {
                    this.log("session", &format!("WiVRn: {msg}"));
                }
                this.trigger_poller();
            },
        );
    }

    fn on_launch_game(&self, game: GameEntry) {
        let cfg = self.get_cfg_clone();
        self.log(
            "session",
            &format!("Launching {} ({})...", game.name, game.vr_runtime),
        );
        if game.use_osc {
            self.on_toggle_osc(true);
        }
        let needs_vr = game.vr_runtime != "none" && game.launch_in_vr;
        let game_bg = game.clone();
        let this = self.clone();
        spawn_bg(
            move || {
                let mut logs = Vec::new();
                if needs_vr {
                    let (_ok, m) = launch_wivrn_dashboard(Some(&cfg));
                    if !m.is_empty() && !m.to_ascii_lowercase().contains("already") {
                        logs.push(format!("WiVRn: {m}"));
                    }
                }
                if game_bg.use_wayvr {
                    let (_ok, m) = start_wayvr_overlay(&cfg);
                    logs.push(format!("WayVR: {m}"));
                }
                if game_bg.use_slimevr && !cfg.slimevr_cmd.is_empty() {
                    let (_ok, m) = launch_slimevr(&cfg);
                    logs.push(format!("SlimeVR: {m}"));
                }
                if !game_bg.companion_cmd.trim().is_empty() {
                    let mut c = cfg.clone();
                    c.companion_cmd = game_bg.companion_cmd.trim().to_string();
                    let (_ok, m) = launch_companion(&c);
                    logs.push(format!("Companion: {m}"));
                }
                if needs_vr && !is_headset_connected(None) {
                    return (false, "__WAIT_HEADSET__".to_string(), logs.join(" | "));
                }
                let (ok_g, msg_g) = launch_game(&game_bg, &cfg);
                logs.push(msg_g);
                (ok_g, logs.join(" | "), String::new())
            },
            move |(_ok, msg, pre_log)| {
                if !pre_log.is_empty() {
                    this.log("session", &pre_log);
                }
                if msg == "__WAIT_HEADSET__" {
                    this.show_wait_headset_dialog(game);
                } else {
                    if !msg.is_empty() {
                        this.log("session", &msg);
                    }
                    this.trigger_poller();
                }
            },
        );
    }

    fn show_wait_headset_dialog(&self, game: GameEntry) {
        if let Some(flag) = self.st.borrow_mut().wait_hmd_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(old) = self.st.borrow_mut().wait_hmd_win.take() {
            old.close();
        }
        let lang = self.st.borrow().lang.clone();
        self.log(
            "session",
            &format!("Waiting for headset in WiVRn before launching {}...", game.name),
        );

        let win = adw::Window::new();
        win.set_transient_for(Some(&self.window));
        win.set_default_size(420, 180);
        win.set_title(Some(&tr(&lang, "wait_hmd.title")));

        let lay = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        lay.set_margin_start(20);
        lay.set_margin_end(20);
        lay.set_margin_top(18);
        lay.set_margin_bottom(18);

        let lbl_title = gtk4::Label::new(Some(&tr(&lang, "wait_hmd.title")));
        lbl_title.add_css_class("section-title");
        lbl_title.set_xalign(0.0);
        let lbl_body = gtk4::Label::new(Some(&tr_fmt(
            &lang,
            "wait_hmd.body",
            &[("game", &game.name)],
        )));
        lbl_body.add_css_class("muted");
        lbl_body.set_xalign(0.0);
        lbl_body.set_wrap(true);
        let bar = gtk4::ProgressBar::new();
        let btn_cancel = gtk4::Button::with_label(&tr(&lang, "wait_hmd.cancel"));
        btn_cancel.add_css_class("vr-btn");
        lay.append(&lbl_title);
        lay.append(&lbl_body);
        lay.append(&bar);
        lay.append(&btn_cancel);
        win.set_content(Some(&lay));

        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut s = self.st.borrow_mut();
            s.wait_hmd_win = Some(win.clone());
            s.wait_hmd_cancel = Some(cancel.clone());
        }

        let cancel_btn = cancel.clone();
        let win_btn = win.clone();
        btn_cancel.connect_clicked(move |_| {
            cancel_btn.store(true, Ordering::Relaxed);
            win_btn.close();
        });

        let cancel_close = cancel.clone();
        win.connect_close_request(move |_| {
            cancel_close.store(true, Ordering::Relaxed);
            glib::Propagation::Proceed
        });

        let bar_p = bar.clone();
        let cancel_p = cancel.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || {
            if cancel_p.load(Ordering::Relaxed) {
                glib::ControlFlow::Break
            } else {
                bar_p.pulse();
                glib::ControlFlow::Continue
            }
        });

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<bool>();
        let cancel_bg = cancel.clone();
        std::thread::spawn(move || {
            while !cancel_bg.load(Ordering::Relaxed) {
                if is_headset_connected(None) {
                    let _ = tx.send(true);
                    break;
                }
                std::thread::sleep(Duration::from_millis(1100));
            }
        });

        let this = self.clone();
        let win_ready = win.clone();
        let cancel_ready = cancel;
        glib::MainContext::default().spawn_local(async move {
            if let Some(true) = rx.recv().await {
                if !cancel_ready.load(Ordering::Relaxed) {
                    cancel_ready.store(true, Ordering::Relaxed);
                    win_ready.close();
                    let cfg = this.get_cfg_clone();
                    let g_name = game.name.clone();
                    let this2 = this.clone();
                    spawn_bg(
                        move || launch_game(&game, &cfg),
                        move |(_ok, msg)| {
                            if !msg.is_empty() {
                                this2.log("session", &format!("{g_name}: {msg}"));
                            }
                            this2.trigger_poller();
                        },
                    );
                }
            }
        });

        win.present();
    }

    fn on_toggle_wayvr(&self, enable: bool) {
        let cfg = self.get_cfg_clone();
        let this = self.clone();
        spawn_bg(
            move || {
                if enable {
                    start_wayvr_overlay(&cfg)
                } else {
                    stop_wayvr_overlay()
                }
            },
            move |(_ok, msg)| {
                if !msg.is_empty() {
                    this.log("wayvr", &msg);
                }
                this.trigger_poller();
            },
        );
    }

    fn on_toggle_osc(&self, enable: bool) {
        if enable {
            {
                let mut s = self.st.borrow_mut();
                if s.engine.is_some() || s.osc_starting {
                    return;
                }
                s.osc_starting = true;
            }
            let this = self.clone();
            spawn_bg(
                move || {
                    stop_external_osc_units(2.5);
                },
                move |_| {
                    {
                        let mut s = this.st.borrow_mut();
                        s.osc_starting = false;
                        if s.shutting_down || s.engine.is_some() || s.ble_pause_depth > 0 {
                            return;
                        }
                    }
                    let cfg = this.get_cfg_clone();
                    let snap_tx = this.osc_snap_tx.clone();
                    let log_tx = this.log_tx.clone();
                    let eng = Arc::new(OscBridgeEngine::new(
                        cfg.clone(),
                        Some(Arc::new(move |sn| {
                            let _ = snap_tx.send(sn);
                        })),
                        Some(Arc::new(move |m| {
                            let _ = log_tx.send(("osc".to_string(), m));
                        })),
                    ));
                    eng.start(None);
                    this.st.borrow_mut().engine = Some(eng);
                    this.on_osc_snapshot(BridgeSnapshot {
                        running: true,
                        source: cfg.hr_source,
                        ..Default::default()
                    });
                },
            );
        } else {
            self.st.borrow_mut().osc_starting = false;
            let eng = self.st.borrow_mut().engine.take();
            if let Some(e) = eng {
                let this = self.clone();
                spawn_bg(
                    move || e.stop(),
                    move |_| {
                        let src = this.get_cfg_clone().hr_source;
                        this.on_osc_snapshot(BridgeSnapshot {
                            running: false,
                            source: src,
                            ..Default::default()
                        });
                    },
                );
            } else {
                let src = self.get_cfg_clone().hr_source;
                self.on_osc_snapshot(BridgeSnapshot {
                    running: false,
                    source: src,
                    ..Default::default()
                });
            }
        }
    }

    fn on_pause_osc_for_ble(&self, pause: bool) {
        if pause {
            let should_stop = {
                let mut s = self.st.borrow_mut();
                let res = if s.ble_pause_depth == 0 {
                    s.osc_was_running_before_ble_pause = s.engine.is_some();
                    s.engine.take()
                } else {
                    None
                };
                s.ble_pause_depth += 1;
                res
            };
            if let Some(eng) = should_stop {
                eng.stop();
                let src = self.get_cfg_clone().hr_source;
                self.on_osc_snapshot(BridgeSnapshot {
                    running: false,
                    source: src,
                    ..Default::default()
                });
            }
        } else {
            let should_resume = {
                let mut s = self.st.borrow_mut();
                if s.ble_pause_depth > 0 {
                    s.ble_pause_depth -= 1;
                }
                if s.ble_pause_depth == 0
                    && s.osc_was_running_before_ble_pause
                    && !s.shutting_down
                {
                    s.osc_was_running_before_ble_pause = false;
                    true
                } else {
                    false
                }
            };
            if should_resume {
                self.on_toggle_osc(true);
            }
        }
    }

    fn on_osc_config_changed(&self) {
        if let Some(eng) = self.st.borrow().engine.clone() {
            eng.update_config(self.get_cfg_clone());
        }
    }

    fn on_session_config_changed(&self) {
        if std::env::var_os("VR_DECK_CONFIG_DIR").is_some() {
            return;
        }
        if !wivrn_config_file().is_file() {
            return;
        }
        let cfg = self.get_cfg_clone();
        let this = self.clone();
        spawn_bg(
            move || write_compact_wivrn_session_sh(&cfg, None),
            move |(_ok, msg)| {
                if !msg.is_empty() {
                    this.log("session", &format!("Hook: {msg}"));
                }
            },
        );
    }

    fn on_isolate_vr(&self) {
        let cfg = self.get_cfg_clone();
        self.log("session", "Applying per-game VR isolation...");
        let log_tx = self.log_tx.clone();
        let this = self.clone();
        spawn_bg(
            move || {
                let (ok, msg) = configure_vr_games_isolation(&cfg, &|m| {
                    let _ = log_tx.send(("session".to_string(), m.to_string()));
                });
                if wivrn_config_file().is_file() {
                    let _ = write_compact_wivrn_session_sh(&cfg, None);
                }
                (ok, msg)
            },
            move |(_ok, msg)| {
                if !msg.is_empty() {
                    this.log("session", &format!("Isolation: {msg}"));
                }
                this.tab_games.reload_games();
                this.sync_games_snapshot();
                this.tab_home.run_checks();
                this.trigger_poller();
            },
        );
    }

    fn on_sync_and_restart_steam(&self) {
        let cfg = self.get_cfg_clone();
        let games = self.st.borrow().games_snapshot.lock().unwrap().clone();
        let log_tx = self.log_tx.clone();
        let this = self.clone();
        spawn_bg(
            move || {
                let log = |m: &str| {
                    let _ = log_tx.send(("session".to_string(), m.to_string()));
                };
                sync_all_vr_games_to_steam(&cfg, Some(games), true, Some(&log))
            },
            move |(ok, msg)| {
                if !msg.is_empty() {
                    this.log("session", &format!("Steam Sync: {msg}"));
                }
                if ok {
                    this.tab_games.set_steam_needs_restart(false);
                }
                this.tab_games.reload_games();
                this.sync_games_snapshot();
                this.tab_home.run_checks();
            },
        );
    }

    fn on_apply_performance(&self) {
        let cfg = self.get_cfg_clone();
        let games = self.st.borrow().games_snapshot.lock().unwrap().clone();
        let log_tx = self.log_tx.clone();
        let this = self.clone();
        spawn_bg(
            move || {
                let (ok_w, msg_w) = apply_wivrn_performance_config(&cfg);
                let log = |m: &str| {
                    let _ = log_tx.send(("session".to_string(), m.to_string()));
                };
                let (ok_s, msg_s) =
                    sync_all_vr_games_to_steam(&cfg, Some(games), false, Some(&log));
                if wivrn_config_file().is_file() {
                    let _ = write_compact_wivrn_session_sh(&cfg, None);
                }
                (ok_w && ok_s, format!("{msg_w} | {msg_s}"))
            },
            move |(_ok, msg)| {
                if !msg.is_empty() {
                    this.log("session", &format!("Performance: {msg}"));
                }
                this.tab_perf.finish_apply();
                if msg.contains("restart Steam") {
                    this.tab_games.set_steam_needs_restart(true);
                }
                this.tab_games.reload_games();
                this.sync_games_snapshot();
                this.tab_home.run_checks();
            },
        );
    }

    fn on_sync_wayvr_defaults(&self) {
        let cfg = self.get_cfg_clone();
        let this = self.clone();
        spawn_bg(
            move || ensure_wayvr_default_settings(&cfg, true),
            move |(_ok, msg)| {
                if !msg.is_empty() {
                    this.log("session", &format!("WayVR: {msg}"));
                }
            },
        );
    }

    fn open_wizard(&self) {
        let lang = self.st.borrow().lang.clone();
        if let Some(wiz) = self.st.borrow().wizard.clone() {
            wiz.prepare_for_open(&lang);
            return;
        }
        let this_get = self.clone();
        let this_save = self.clone();
        let this_log = self.clone();
        let this_done = self.clone();
        let this_lang = self.clone();
        let this_ble = self.clone();
        let wiz = SetupWizardWindow::new(
            &self.window,
            WizardCallbacks {
                get_cfg: Rc::new(move || this_get.get_cfg_clone()),
                save_cfg: Rc::new(move |c| this_save.save_cfg(c)),
                append_log: Rc::new(move |m| this_log.log("session", &m)),
                on_completed: Rc::new(move || {
                    this_done.tab_games.reload_games();
                    this_done.sync_games_snapshot();
                    this_done.tab_headset.refresh_headset(false);
                    this_done.tab_perf.load_from_config();
                    this_done.tab_perf.refresh_hardware();
                    this_done.tab_osc.load_from_config();
                    this_done.tab_settings.load_from_config();
                    this_done.tab_settings.refresh_detected_software();
                    this_done.tab_home.run_checks();
                    this_done.on_osc_config_changed();
                }),
                on_language_changed: Rc::new(move |l| this_lang.set_language(&l)),
                on_pause_osc_for_ble: Rc::new(move |p| this_ble.on_pause_osc_for_ble(p)),
            },
        );
        self.st.borrow_mut().wizard = Some(wiz.clone());
        wiz.prepare_for_open(&lang);
    }

    fn wake_window(&self) {
        self.st.borrow().visible_flag.store(true, Ordering::Relaxed);
        self.window.set_visible(true);
        self.window.present();
    }

    fn save_geometry(&self) {
        let (w, h) = self.window.default_size();
        if w >= 600 && h >= 420 {
            let p = ui_settings_file();
            if let Some(parent) = p.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&p, json!({ "width": w, "height": h }).to_string());
        }
    }

    fn restore_geometry(&self) {
        let p = ui_settings_file();
        if let Ok(raw) = fs::read_to_string(&p) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                let w = v["width"].as_i64().unwrap_or(1080).clamp(720, 3200) as i32;
                let h = v["height"].as_i64().unwrap_or(720).clamp(520, 2000) as i32;
                self.window.set_default_size(w, h);
                return;
            }
        }
        self.window.set_default_size(1080, 720);
    }

    fn force_quit(&self) {
        self.st.borrow_mut().force_quit = true;
        self.shutdown();
        self.window.close();
        self.app.quit();
    }

    fn shutdown(&self) {
        {
            let mut s = self.st.borrow_mut();
            if s.shutting_down {
                return;
            }
            s.shutting_down = true;
            s.bg_stop.store(true, Ordering::Relaxed);
        }
        self.save_geometry();

        if let Some(eng) = self.st.borrow_mut().engine.take() {
            eng.stop();
        }
        if let Some(flag) = self.st.borrow_mut().wait_hmd_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(w) = self.st.borrow_mut().wait_hmd_win.take() {
            w.close();
        }
        if let Some(wiz) = self.st.borrow_mut().wizard.take() {
            wiz.shutdown();
            wiz.window.close();
        }
        self.tab_headset.shutdown();
        self.tab_osc.shutdown();
        self.tab_settings.shutdown();
        self.tray.shutdown();
        let _ = fs::remove_file(gui_socket_path());
        release_gui_instance_lock();
    }
}

fn build_shell(app: &adw::Application, minimized: bool, start_osc: bool) {
    let cfg = load_config(None);
    let lang = detect_language(&cfg.language).to_string();
    apply_theme_mode(&cfg.theme_mode);

    // Truncate huge gui log file on startup
    let lp = gui_log_path();
    if let Some(p) = lp.parent() {
        let _ = fs::create_dir_all(p);
    }
    if let Ok(meta) = fs::metadata(&lp) {
        if meta.len() > 2 * 1024 * 1024 {
            let _ = fs::write(&lp, "");
        }
    }
    let _ = fs::write(gui_pid_path(), std::process::id().to_string());

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("VR Deck")
        .default_width(1080)
        .default_height(720)
        .build();
    window.set_size_request(720, 520);

    let outer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    outer.add_css_class("vr-root");

    let header = adw::HeaderBar::new();
    header.add_css_class("vr-header");
    outer.append(&header);

    let root_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    root_row.set_vexpand(true);

    // --- Left Navigation Sidebar (strictly fixed width even when maximized!) ---
    let sidebar = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    sidebar.add_css_class("vr-sidebar");
    sidebar.set_hexpand(false);
    sidebar.set_halign(gtk4::Align::Start);
    sidebar.set_size_request(214, -1);

    let sb_in = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    sb_in.set_hexpand(false);
    sb_in.set_size_request(186, -1);
    sb_in.set_margin_start(14);
    sb_in.set_margin_end(14);
    sb_in.set_margin_top(16);
    sb_in.set_margin_bottom(14);
    sb_in.set_vexpand(true);

    let t = theme_tokens();
    let brand_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 9);
    brand_row.set_hexpand(false);
    let brand_icon = svg_image("brand", t.accent, 22);
    let lbl_brand = gtk4::Label::new(Some("VR Deck"));
    lbl_brand.add_css_class("brand-title");
    lbl_brand.set_xalign(0.0);
    lbl_brand.set_hexpand(true);
    let lbl_ver = gtk4::Label::new(Some(&format!("v{VERSION}")));
    lbl_ver.add_css_class("version-badge");
    lbl_ver.set_valign(gtk4::Align::Center);
    brand_row.append(&brand_icon);
    brand_row.append(&lbl_brand);
    brand_row.append(&lbl_ver);
    brand_row.set_margin_bottom(12);
    sb_in.append(&brand_row);

    let nav_games = NavItemButton::new("games", "VR Games");
    let nav_headset = NavItemButton::new("headset", "Headset");
    let nav_home = NavItemButton::new("home", "Overview");
    let nav_perf = NavItemButton::new("perf", "Performance");
    let nav_osc = NavItemButton::new("heart", "Heart Rate");
    let nav_settings = NavItemButton::new("settings", "Settings");
    let nav_buttons = vec![
        nav_games,
        nav_headset,
        nav_home,
        nav_perf,
        nav_osc,
        nav_settings,
    ];
    for btn in &nav_buttons {
        sb_in.append(&btn.button);
    }

    let sb_spacer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    sb_spacer.set_vexpand(true);
    sb_in.append(&sb_spacer);

    // Sidebar Footer
    let footer = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    footer.add_css_class("sidebar-footer");
    footer.set_hexpand(false);
    let hmd_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let sb_hmd_dot = StatusDot::new("muted");
    let lbl_sb_hmd = gtk4::Label::new(Some("WiVRn"));
    lbl_sb_hmd.add_css_class("secondary");
    lbl_sb_hmd.set_xalign(0.0);
    lbl_sb_hmd.set_hexpand(true);
    lbl_sb_hmd.set_max_width_chars(17);
    lbl_sb_hmd.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    hmd_row.append(&sb_hmd_dot.area);
    hmd_row.append(&lbl_sb_hmd);
    footer.append(&hmd_row);

    let util_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let btn_theme = gtk4::Button::new();
    btn_theme.add_css_class("utility-btn");
    btn_theme.set_hexpand(true);
    btn_theme.set_valign(gtk4::Align::Center);
    let th_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
    th_row.set_halign(gtk4::Align::Center);
    let img_theme = svg_image("auto_theme", t.text_sec, 13);
    let lbl_theme_btn = gtk4::Label::new(Some("Auto"));
    lbl_theme_btn.set_max_width_chars(14);
    lbl_theme_btn.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    th_row.append(&img_theme);
    th_row.append(&lbl_theme_btn);
    btn_theme.set_child(Some(&th_row));

    let btn_lang = gtk4::Button::with_label(&lang.to_ascii_uppercase());
    btn_lang.add_css_class("utility-btn");
    btn_lang.set_valign(gtk4::Align::Center);
    btn_lang.set_size_request(40, -1);

    util_row.append(&btn_theme);
    util_row.append(&btn_lang);
    footer.append(&util_row);
    sb_in.append(&footer);

    let sb_clamp = adw::Clamp::builder()
        .maximum_size(214)
        .tightening_threshold(214)
        .child(&sb_in)
        .build();
    sb_clamp.set_hexpand(false);
    sidebar.append(&sb_clamp);
    root_row.append(&sidebar);

    // Main stack
    let stack = gtk4::Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
    stack.set_transition_duration(120);

    // Channels for cross-thread -> GTK main loop
    let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
    let (osc_snap_tx, mut osc_snap_rx) = tokio::sync::mpsc::unbounded_channel::<BridgeSnapshot>();
    let (tray_tx, mut tray_rx) = tokio::sync::mpsc::unbounded_channel::<TrayCommand>();

    let tray = Rc::new(TrayHandle::spawn(&lang, tray_tx));

    let st = Rc::new(RefCell::new(SharedState {
        cfg: Arc::new(Mutex::new(cfg.clone())),
        games_snapshot: Arc::new(Mutex::new(Vec::new())),
        lang: lang.clone(),
        force_quit: false,
        shutting_down: false,
        vr_status: VrStatus::default(),
        hmd_info: None,
        osc_snap: BridgeSnapshot {
            running: false,
            source: cfg.hr_source.clone(),
            ..Default::default()
        },
        engine: None,
        osc_starting: false,
        ble_pause_depth: 0,
        osc_was_running_before_ble_pause: false,
        wizard: None,
        wait_hmd_win: None,
        wait_hmd_cancel: None,
        bg_stop: Arc::new(AtomicBool::new(false)),
        poller_wake: Arc::new(AtomicBool::new(false)),
        visible_flag: Arc::new(AtomicBool::new(!minimized)),
    }));

    // Deferred shell handle so tab callbacks can reference MainShell safely
    let shell_ref: Rc<RefCell<Option<MainShell>>> = Rc::new(RefCell::new(None));

    let get_cfg_fn = {
        let cfg_arc = st.borrow().cfg.clone();
        Rc::new(move || cfg_arc.lock().unwrap().clone())
    };
    let save_cfg_fn = {
        let cfg_arc = st.borrow().cfg.clone();
        Rc::new(move |mut c: AppConfig| {
            let _ = save_config(&mut c, None);
            *cfg_arc.lock().unwrap() = c;
        })
    };
    let win_parent_fn = {
        let w = window.clone();
        Rc::new(move || Some(w.clone().upcast::<gtk4::Window>()))
    };

    // Build all 6 tabs
    let tab_games = GamesTab::new(GamesCallbacks {
        get_cfg: get_cfg_fn.clone(),
        append_log: {
            let tx = log_tx.clone();
            Rc::new(move |m| {
                let _ = tx.send(("session".into(), m));
            })
        },
        on_launch_game: {
            let sr = shell_ref.clone();
            Rc::new(move |g| {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_launch_game(g);
                }
            })
        },
        on_games_changed: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.sync_games_snapshot();
                    sh.on_session_config_changed();
                    sh.trigger_poller();
                }
            })
        },
        on_isolate: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_isolate_vr();
                }
            })
        },
        on_sync_steam_restart: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_sync_and_restart_steam();
                }
            })
        },
        get_parent_window: win_parent_fn.clone(),
    });

    let tab_headset = HeadsetMirrorTab::new(HeadsetCallbacks {
        get_cfg: get_cfg_fn.clone(),
        save_cfg: save_cfg_fn.clone(),
        append_log: {
            let tx = log_tx.clone();
            Rc::new(move |m| {
                let _ = tx.send(("session".into(), m));
            })
        },
        is_wivrn_connected: {
            let st_c = st.clone();
            Rc::new(move || st_c.borrow().vr_status.headset_connected)
        },
        on_headset_info: {
            let sr = shell_ref.clone();
            Rc::new(move |info| {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.st.borrow_mut().hmd_info = Some(info);
                    sh.update_sidebar_hmd_status();
                }
            })
        },
    });

    let tab_home = HomeTab::new(HomeCallbacks {
        get_cfg: get_cfg_fn.clone(),
        append_log: {
            let tx = log_tx.clone();
            Rc::new(move |m| {
                let _ = tx.send(("session".into(), m));
            })
        },
        on_launch_suite: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_launch_suite();
                }
            })
        },
        on_launch_wivrn: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_launch_wivrn();
                }
            })
        },
        on_open_games: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.set_page(0);
                }
            })
        },
        on_toggle_wayvr: {
            let sr = shell_ref.clone();
            Rc::new(move |en| {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_toggle_wayvr(en);
                }
            })
        },
        on_toggle_osc: {
            let sr = shell_ref.clone();
            Rc::new(move |en| {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_toggle_osc(en);
                }
            })
        },
        on_open_hr_tab: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.set_page(4);
                }
            })
        },
        on_open_wizard: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.open_wizard();
                }
            })
        },
    });

    let tab_perf = PerformanceTab::new(PerfCallbacks {
        get_cfg: get_cfg_fn.clone(),
        save_cfg: save_cfg_fn.clone(),
        append_log: {
            let tx = log_tx.clone();
            Rc::new(move |m| {
                let _ = tx.send(("session".into(), m));
            })
        },
        on_apply_perf: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_apply_performance();
                }
            })
        },
        on_perf_config_changed: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_session_config_changed();
                }
            })
        },
    });

    let tab_osc = OscTelemetryTab::new(OscCallbacks {
        get_cfg: get_cfg_fn.clone(),
        save_cfg: save_cfg_fn.clone(),
        get_engine: {
            let st_c = st.clone();
            Rc::new(move || st_c.borrow().engine.clone())
        },
        append_log: {
            let tx = log_tx.clone();
            Rc::new(move |m| {
                let _ = tx.send(("osc".into(), m));
            })
        },
        on_config_changed: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_osc_config_changed();
                }
            })
        },
        on_toggle_osc: {
            let sr = shell_ref.clone();
            Rc::new(move |en| {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_toggle_osc(en);
                }
            })
        },
        on_pause_osc_for_ble: {
            let sr = shell_ref.clone();
            Rc::new(move |p| {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_pause_osc_for_ble(p);
                }
            })
        },
        get_parent_window: win_parent_fn.clone(),
    });

    let tab_settings = SettingsTab::new(SettingsCallbacks {
        get_cfg: get_cfg_fn.clone(),
        save_cfg: save_cfg_fn.clone(),
        append_log: {
            let tx = log_tx.clone();
            Rc::new(move |m| {
                let _ = tx.send(("session".into(), m));
            })
        },
        on_language_changed: {
            let sr = shell_ref.clone();
            Rc::new(move |l| {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.set_language(&l);
                }
            })
        },
        on_theme_changed: {
            let sr = shell_ref.clone();
            Rc::new(move |m| {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.set_theme_mode(&m);
                }
            })
        },
        on_open_wizard: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.open_wizard();
                }
            })
        },
        on_session_config_changed: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_session_config_changed();
                }
            })
        },
        on_isolate_vr: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_isolate_vr();
                }
            })
        },
        on_wayvr_sync: {
            let sr = shell_ref.clone();
            Rc::new(move || {
                if let Some(sh) = sr.borrow().as_ref() {
                    sh.on_sync_wayvr_defaults();
                }
            })
        },
    });

    stack.add_named(&tab_games.root, Some("games"));
    stack.add_named(&tab_headset.root, Some("headset"));
    stack.add_named(&tab_home.root, Some("home"));
    stack.add_named(&tab_perf.root, Some("perf"));
    stack.add_named(&tab_osc.root, Some("osc"));
    stack.add_named(&tab_settings.root, Some("settings"));
    root_row.append(&stack);

    outer.append(&root_row);
    window.set_content(Some(&outer));

    let shell = MainShell {
        app: app.clone(),
        window: window.clone(),
        st: st.clone(),
        tray,
        brand_icon,
        nav_buttons,
        sb_hmd_dot,
        lbl_sb_hmd,
        btn_theme,
        img_theme,
        lbl_theme_btn,
        btn_lang,
        stack,
        tab_games,
        tab_headset,
        tab_home,
        tab_perf,
        tab_osc,
        tab_settings,
        log_tx: log_tx.clone(),
        osc_snap_tx,
    };
    *shell_ref.borrow_mut() = Some(shell.clone());
    shell.sync_games_snapshot();

    // Wire sidebar buttons
    for (idx, btn) in shell.nav_buttons.iter().enumerate() {
        let sh = shell.clone();
        btn.button.connect_clicked(move |_| sh.set_page(idx));
    }
    {
        let sh = shell.clone();
        shell.btn_theme.connect_clicked(move |_| sh.cycle_theme_mode());
    }
    {
        let sh = shell.clone();
        shell.btn_lang.connect_clicked(move |_| {
            let next = if sh.st.borrow().lang == "ru" { "en" } else { "ru" };
            sh.set_language(next);
        });
    }

    // Live OS dark/light sync via AdwStyleManager
    {
        let sh = shell.clone();
        adw::StyleManager::default().connect_dark_notify(move |_| {
            reload_css();
            sh.refresh_theme_widgets();
        });
    }

    // Close -> minimize to tray or quit cleanly
    {
        let sh = shell.clone();
        window.connect_close_request(move |w| {
            let force = sh.st.borrow().force_quit;
            let min_tray = sh.get_cfg_clone().minimize_to_tray;
            if !force && min_tray && sh.tray.is_available() {
                sh.st.borrow().visible_flag.store(false, Ordering::Relaxed);
                w.set_visible(false);
                return glib::Propagation::Stop;
            }
            sh.shutdown();
            glib::Propagation::Proceed
        });
    }

    // Main-loop event pumps: logs, OSC snapshots, tray commands
    {
        let sh = shell.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Some((src, msg)) = log_rx.recv().await {
                sh.handle_log_line(&src, &msg);
            }
        });
    }
    {
        let sh = shell.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Some(snap) = osc_snap_rx.recv().await {
                sh.on_osc_snapshot(snap);
            }
        });
    }
    {
        let sh = shell.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Some(cmd) = tray_rx.recv().await {
                match cmd {
                    TrayCommand::Show => sh.wake_window(),
                    TrayCommand::LaunchSuite => sh.on_launch_suite(),
                    TrayCommand::ToggleOsc => {
                        let running = sh.st.borrow().osc_snap.running;
                        sh.on_toggle_osc(!running);
                    }
                    TrayCommand::OpenWizard => {
                        sh.wake_window();
                        sh.open_wizard();
                    }
                    TrayCommand::Quit => sh.force_quit(),
                }
            }
        });
    }

    // Background Status Poller (VrStatus + PipeWire AudioStandbyGuard + PowerProfileGuard)
    {
        let (st_tx, mut st_rx) = tokio::sync::mpsc::unbounded_channel::<VrStatus>();
        let cfg_arc = st.borrow().cfg.clone();
        let games_arc = st.borrow().games_snapshot.clone();
        let stop_bg = st.borrow().bg_stop.clone();
        let wake_bg = st.borrow().poller_wake.clone();
        let vis_bg = st.borrow().visible_flag.clone();
        let log_bg = log_tx.clone();
        std::thread::spawn(move || {
            let mut audio_guard = AudioStandbyGuard::new(None);
            let mut power_guard = PowerProfileGuard::default();
            let mut last: Option<VrStatus> = None;
            while !stop_bg.load(Ordering::Relaxed) {
                let cfg_now = cfg_arc.lock().unwrap().clone();
                let games_now = games_arc.lock().unwrap().clone();
                let st_now = probe_vr_status(&cfg_now, Some(&games_now));
                if last.as_ref() != Some(&st_now) {
                    last = Some(st_now.clone());
                    let _ = st_tx.send(st_now.clone());
                }
                if cfg_now.audio_auto_switch {
                    let changes = audio_guard.tick(st_now.headset_connected);
                    if !changes.is_empty() {
                        let _ = log_bg.send((
                            "session".into(),
                            format!("PipeWire audio: {}", changes.join(", ")),
                        ));
                    }
                }
                if cfg_now.vr_auto_power_profile {
                    if let Some(msg) = power_guard.tick(st_now.headset_connected) {
                        let _ = log_bg.send(("session".into(), msg));
                    }
                }
                let steps = if vis_bg.load(Ordering::Relaxed) { 25 } else { 50 };
                for _ in 0..steps {
                    if stop_bg.load(Ordering::Relaxed) || wake_bg.swap(false, Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });

        let sh = shell.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Some(vr) = st_rx.recv().await {
                sh.on_vr_status(vr);
            }
        });
    }

    // Single-instance Unix socket IPC server
    {
        let (ipc_tx, mut ipc_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let stop_ipc = st.borrow().bg_stop.clone();
        let sock_path = gui_socket_path();
        std::thread::spawn(move || {
            let _ = fs::remove_file(&sock_path);
            if let Some(parent) = sock_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let Ok(listener) = UnixListener::bind(&sock_path) else {
                return;
            };
            let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));
            let _ = listener.set_nonblocking(true);
            while !stop_ipc.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
                        let mut buf = [0u8; 64];
                        if let Ok(n) = stream.read(&mut buf) {
                            let cmd = String::from_utf8_lossy(&buf[..n]).trim().to_ascii_uppercase();
                            if cmd == "SHOW" {
                                let _ = ipc_tx.send(());
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    Err(_) => break,
                }
            }
        });

        let sh = shell.clone();
        glib::MainContext::default().spawn_local(async move {
            while ipc_rx.recv().await.is_some() {
                sh.wake_window();
            }
        });
    }

    // Clean SIGINT / SIGTERM handling via dedicated tokio signal thread -> GTK main loop
    {
        let (sig_tx, mut sig_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let stop_sig = st.borrow().bg_stop.clone();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                rt.block_on(async {
                    let mut sigint = match tokio::signal::unix::signal(
                        tokio::signal::unix::SignalKind::interrupt(),
                    ) {
                        Ok(s) => s,
                        Err(_) => return,
                    };
                    let mut sigterm = match tokio::signal::unix::signal(
                        tokio::signal::unix::SignalKind::terminate(),
                    ) {
                        Ok(s) => s,
                        Err(_) => return,
                    };
                    let mut tick = tokio::time::interval(Duration::from_millis(400));
                    loop {
                        tokio::select! {
                            _ = sigint.recv() => { let _ = sig_tx.send(()); break; }
                            _ = sigterm.recv() => { let _ = sig_tx.send(()); break; }
                            _ = tick.tick() => {
                                if stop_sig.load(Ordering::Relaxed) {
                                    break;
                                }
                            }
                        }
                    }
                });
            }
        });
        let sh = shell.clone();
        glib::MainContext::default().spawn_local(async move {
            if sig_rx.recv().await.is_some() {
                sh.force_quit();
            }
        });
    }

    shell.set_page(0);
    shell.retranslate(&lang);
    shell.restore_geometry();

    // Deferred startup checks
    {
        let sh = shell.clone();
        glib::timeout_add_local_once(Duration::from_millis(250), move || {
            if sh.st.borrow().shutting_down {
                return;
            }
            sh.tab_home.run_checks();
            sh.tab_headset.refresh_headset(false);
            sh.tab_perf.refresh_hardware();
            sh.tab_settings.refresh_detected_software();
            if sh.tab_games.games().is_empty() {
                sh.tab_games.scan_steam_games();
            }
        });
    }

    if start_osc || cfg.auto_start_osc {
        let sh = shell.clone();
        glib::timeout_add_local_once(Duration::from_millis(400), move || {
            sh.on_toggle_osc(true);
        });
    }
    if !cfg.onboarding_completed {
        let sh = shell.clone();
        glib::timeout_add_local_once(Duration::from_millis(350), move || {
            sh.open_wizard();
        });
    }

    if !minimized || !shell.tray.is_available() {
        window.present();
    }
}

pub fn run_gui(minimized: bool, start_osc: bool) -> i32 {
    if try_activate_existing_gui(!minimized) {
        return 0;
    }

    let app = adw::Application::builder()
        .application_id("io.github.vr_deck.rs")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();

    app.connect_activate(move |app| {
        build_shell(app, minimized, start_osc);
    });

    let code = app.run_with_args::<&str>(&[]);
    release_gui_instance_lock();
    code.into()
}
