//! Settings & Live Activity Logs tab with Theme Auto/Dark/Light, WayVR defaults sync, and tailers.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::process::Command;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;
use vr_deck_core::config::{autostart_enabled, set_autostart, AppConfig};
use vr_deck_core::diagnostics::build_diagnostics_report;
use vr_deck_core::i18n::tr;
use vr_deck_core::paths::{osc_log_path, state_dir, wayvr_log_path};
use vr_deck_core::preflight::{detect_installed_software, run_preflight_checks};
use vr_deck_core::vr_session::{IncrementalFileTailer, JournalTailer};

use super::widgets::{
    copy_to_clipboard, make_card_box, set_dropdown_labels, spawn_bg, wrap_clamped_scroll,
    CollapsibleSection, StatusPill, ToggleRow,
};

const THEME_KEYS: [&str; 3] = ["auto", "dark", "light"];
const LOG_SRC_KEYS: [&str; 5] = ["all", "session", "osc", "wayvr", "wivrn"];

#[derive(Clone)]
pub struct SettingsCallbacks {
    pub get_cfg: Rc<dyn Fn() -> AppConfig>,
    pub save_cfg: Rc<dyn Fn(AppConfig)>,
    pub append_log: Rc<dyn Fn(String)>,
    pub on_language_changed: Rc<dyn Fn(String)>,
    pub on_theme_changed: Rc<dyn Fn(String)>,
    pub on_open_wizard: Rc<dyn Fn()>,
    pub on_session_config_changed: Rc<dyn Fn()>,
    pub on_isolate_vr: Rc<dyn Fn()>,
    pub on_wayvr_sync: Rc<dyn Fn()>,
}

struct SettingsState {
    lang: String,
    syncing: bool,
    log_lines: Vec<(String, String)>,
    logs_expanded: bool,
    alive: bool,
    wayvr_tailer: IncrementalFileTailer,
    ext_osc_tailer: IncrementalFileTailer,
}

#[derive(Clone)]
pub struct SettingsTab {
    pub root: gtk4::ScrolledWindow,
    cb: SettingsCallbacks,
    st: Rc<RefCell<SettingsState>>,
    journal: Arc<Mutex<JournalTailer>>,
    lbl_page_title: gtk4::Label,
    lbl_app_title: gtk4::Label,
    lbl_theme: gtk4::Label,
    dd_theme: gtk4::DropDown,
    lbl_lang: gtk4::Label,
    dd_lang: gtk4::DropDown,
    chk_tray: ToggleRow,
    chk_autostart: ToggleRow,
    lbl_sw_title: gtk4::Label,
    sw_pills: Rc<HashMap<&'static str, StatusPill>>,
    btn_wizard: gtk4::Button,
    btn_wayvr_sync: gtk4::Button,
    btn_diag: gtk4::Button,
    lbl_launch_title: gtk4::Label,
    chk_wayvr: ToggleRow,
    chk_osc: ToggleRow,
    chk_auto_game: ToggleRow,
    chk_slimevr: ToggleRow,
    chk_audio_switch: ToggleRow,
    chk_per_game_iso: ToggleRow,
    btn_clean_iso: gtk4::Button,
    cmd_section: CollapsibleSection,
    ed_slimevr_cmd: gtk4::Entry,
    ed_companion_cmd: gtk4::Entry,
    logs_section: CollapsibleSection,
    dd_log_src: gtk4::DropDown,
    btn_open_log_dir: gtk4::Button,
    btn_copy_logs: gtk4::Button,
    btn_clear_logs: gtk4::Button,
    log_buffer: gtk4::TextBuffer,
    log_view: gtk4::TextView,
    sw_loading: Rc<Cell<bool>>,
    diag_loading: Rc<Cell<bool>>,
    journal_polling: Rc<Cell<bool>>,
}

impl SettingsTab {
    pub fn new(cb: SettingsCallbacks) -> Self {
        let body = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
        body.add_css_class("scroll-body");
        body.set_margin_start(20);
        body.set_margin_end(20);
        body.set_margin_top(18);
        body.set_margin_bottom(22);

        let lbl_page_title = gtk4::Label::new(None);
        lbl_page_title.add_css_class("page-title");
        lbl_page_title.set_xalign(0.0);
        body.append(&lbl_page_title);

        // 1. Appearance & System
        let (app_card, ac_in) = make_card_box(10);
        let lbl_app_title = gtk4::Label::new(None);
        lbl_app_title.add_css_class("section-title");
        lbl_app_title.set_xalign(0.0);
        ac_in.append(&lbl_app_title);

        let top_grid = gtk4::Grid::new();
        top_grid.set_row_spacing(9);
        top_grid.set_column_spacing(12);
        let lbl_theme = gtk4::Label::new(None);
        lbl_theme.set_xalign(0.0);
        let dd_theme = gtk4::DropDown::from_strings(&["Auto", "Night", "Day"]);
        dd_theme.set_hexpand(true);
        let lbl_lang = gtk4::Label::new(None);
        lbl_lang.set_xalign(0.0);
        let dd_lang = gtk4::DropDown::from_strings(&["Русский", "English"]);
        dd_lang.set_hexpand(true);
        top_grid.attach(&lbl_theme, 0, 0, 1, 1);
        top_grid.attach(&dd_theme, 1, 0, 1, 1);
        top_grid.attach(&lbl_lang, 0, 1, 1, 1);
        top_grid.attach(&dd_lang, 1, 1, 1, 1);
        ac_in.append(&top_grid);

        let chk_tray = ToggleRow::new("");
        let chk_autostart = ToggleRow::new("");
        ac_in.append(&chk_tray.container);
        ac_in.append(&chk_autostart.container);

        let lbl_sw_title = gtk4::Label::new(None);
        lbl_sw_title.add_css_class("card-title");
        lbl_sw_title.set_xalign(0.0);
        ac_in.append(&lbl_sw_title);

        let sw_flow = gtk4::FlowBox::new();
        sw_flow.set_selection_mode(gtk4::SelectionMode::None);
        sw_flow.set_column_spacing(6);
        sw_flow.set_row_spacing(6);
        sw_flow.set_max_children_per_line(6);
        let mut sw_pills = HashMap::new();
        for (key, label) in [
            ("wivrn", "WiVRn"),
            ("wayvr", "WayVR"),
            ("xrizer", "xrizer"),
            ("scrcpy", "scrcpy"),
            ("steam", "Steam"),
            ("slimevr", "SlimeVR"),
        ] {
            let p = StatusPill::new(label, "muted");
            sw_flow.insert(&p.label, -1);
            sw_pills.insert(key, p);
        }
        ac_in.append(&sw_flow);

        let btns_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let btn_wizard = gtk4::Button::new();
        btn_wizard.add_css_class("primary-btn");
        btn_wizard.set_valign(gtk4::Align::Center);
        let btn_wayvr_sync = gtk4::Button::new();
        btn_wayvr_sync.add_css_class("vr-btn");
        btn_wayvr_sync.set_valign(gtk4::Align::Center);
        let btn_diag = gtk4::Button::new();
        btn_diag.add_css_class("vr-btn");
        btn_diag.set_valign(gtk4::Align::Center);
        btns_row.append(&btn_wizard);
        btns_row.append(&btn_wayvr_sync);
        btns_row.append(&btn_diag);
        ac_in.append(&btns_row);
        body.append(&app_card);

        // 2. VR Environment Automation
        let (launch_card, lc_in) = make_card_box(9);
        let lbl_launch_title = gtk4::Label::new(None);
        lbl_launch_title.add_css_class("section-title");
        lbl_launch_title.set_xalign(0.0);
        lc_in.append(&lbl_launch_title);

        let chk_wayvr = ToggleRow::new("");
        let chk_osc = ToggleRow::new("");
        let chk_auto_game = ToggleRow::new("");
        let chk_slimevr = ToggleRow::new("");
        let chk_audio_switch = ToggleRow::new("");
        let chk_per_game_iso = ToggleRow::new("");
        for w in [
            &chk_wayvr,
            &chk_osc,
            &chk_auto_game,
            &chk_slimevr,
            &chk_audio_switch,
            &chk_per_game_iso,
        ] {
            lc_in.append(&w.container);
        }

        let btn_clean_iso = gtk4::Button::new();
        btn_clean_iso.add_css_class("vr-btn");
        btn_clean_iso.set_halign(gtk4::Align::Start);
        lc_in.append(&btn_clean_iso);

        let cmd_section = CollapsibleSection::new("", false);
        let cmd_grid = gtk4::Grid::new();
        cmd_grid.set_row_spacing(8);
        cmd_grid.set_column_spacing(10);
        let ed_slimevr_cmd = gtk4::Entry::new();
        ed_slimevr_cmd.set_hexpand(true);
        let ed_companion_cmd = gtk4::Entry::new();
        ed_companion_cmd.set_hexpand(true);
        cmd_grid.attach(&gtk4::Label::new(Some("SlimeVR:")), 0, 0, 1, 1);
        cmd_grid.attach(&ed_slimevr_cmd, 1, 0, 1, 1);
        cmd_grid.attach(&gtk4::Label::new(Some("Companion:")), 0, 1, 1, 1);
        cmd_grid.attach(&ed_companion_cmd, 1, 1, 1, 1);
        cmd_section.body.append(&cmd_grid);
        lc_in.append(&cmd_section.container);
        body.append(&launch_card);

        // 3. Collapsible Activity Logs
        let logs_section = CollapsibleSection::new("", false);
        let (log_card, log_in) = make_card_box(8);

        let ctrl = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let dd_log_src =
            gtk4::DropDown::from_strings(&["All", "VR Deck", "OSC / BLE", "WayVR", "WiVRn"]);
        dd_log_src.set_valign(gtk4::Align::Center);
        let sp = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        sp.set_hexpand(true);
        let btn_open_log_dir = gtk4::Button::new();
        btn_open_log_dir.add_css_class("vr-btn");
        btn_open_log_dir.set_valign(gtk4::Align::Center);
        let btn_copy_logs = gtk4::Button::new();
        btn_copy_logs.add_css_class("vr-btn");
        btn_copy_logs.set_valign(gtk4::Align::Center);
        let btn_clear_logs = gtk4::Button::new();
        btn_clear_logs.add_css_class("vr-btn");
        btn_clear_logs.set_valign(gtk4::Align::Center);
        ctrl.append(&dd_log_src);
        ctrl.append(&sp);
        ctrl.append(&btn_open_log_dir);
        ctrl.append(&btn_copy_logs);
        ctrl.append(&btn_clear_logs);
        log_in.append(&ctrl);

        let log_scroll = gtk4::ScrolledWindow::new();
        log_scroll.add_css_class("log-frame");
        log_scroll.set_min_content_height(210);
        let log_buffer = gtk4::TextBuffer::new(None);
        let log_view = gtk4::TextView::with_buffer(&log_buffer);
        log_view.add_css_class("log-view");
        log_view.set_editable(false);
        log_view.set_cursor_visible(false);
        log_view.set_wrap_mode(gtk4::WrapMode::WordChar);
        log_view.set_left_margin(8);
        log_view.set_right_margin(8);
        log_view.set_top_margin(6);
        log_view.set_bottom_margin(6);
        log_scroll.set_child(Some(&log_view));
        log_in.append(&log_scroll);

        logs_section.body.append(&log_card);
        body.append(&logs_section.container);

        let scroll = wrap_clamped_scroll(&body, 1120);

        let st = Rc::new(RefCell::new(SettingsState {
            lang: "ru".to_string(),
            syncing: false,
            log_lines: Vec::new(),
            logs_expanded: false,
            alive: true,
            wayvr_tailer: IncrementalFileTailer::new(wayvr_log_path(), 100),
            ext_osc_tailer: IncrementalFileTailer::new(osc_log_path(), 80),
        }));

        let this = Self {
            root: scroll,
            cb,
            st,
            journal: Arc::new(Mutex::new(JournalTailer::new("wivrn", 60))),
            lbl_page_title,
            lbl_app_title,
            lbl_theme,
            dd_theme,
            lbl_lang,
            dd_lang,
            chk_tray,
            chk_autostart,
            lbl_sw_title,
            sw_pills: Rc::new(sw_pills),
            btn_wizard,
            btn_wayvr_sync,
            btn_diag,
            lbl_launch_title,
            chk_wayvr,
            chk_osc,
            chk_auto_game,
            chk_slimevr,
            chk_audio_switch,
            chk_per_game_iso,
            btn_clean_iso,
            cmd_section,
            ed_slimevr_cmd,
            ed_companion_cmd,
            logs_section,
            dd_log_src,
            btn_open_log_dir,
            btn_copy_logs,
            btn_clear_logs,
            log_buffer,
            log_view,
            sw_loading: Rc::new(Cell::new(false)),
            diag_loading: Rc::new(Cell::new(false)),
            journal_polling: Rc::new(Cell::new(false)),
        };

        this.wire_signals();
        this.load_from_config();
        this.start_log_timer();
        this
    }

    fn wire_signals(&self) {
        let t = self.clone();
        self.dd_theme.connect_selected_notify(move |dd| {
            if t.st.borrow().syncing {
                return;
            }
            let mode = THEME_KEYS
                .get(dd.selected() as usize)
                .copied()
                .unwrap_or("auto");
            (t.cb.on_theme_changed)(mode.to_string());
        });

        let t = self.clone();
        self.dd_lang.connect_selected_notify(move |dd| {
            if t.st.borrow().syncing {
                return;
            }
            let lang = if dd.selected() == 0 { "ru" } else { "en" };
            (t.cb.on_language_changed)(lang.to_string());
        });

        let t = self.clone();
        self.chk_tray.switch.connect_state_set(move |_, active| {
            if !t.st.borrow().syncing {
                let mut cfg = (t.cb.get_cfg)();
                cfg.minimize_to_tray = active;
                (t.cb.save_cfg)(cfg);
            }
            glib::Propagation::Proceed
        });

        let t = self.clone();
        self.chk_autostart
            .switch
            .connect_state_set(move |sw, active| {
                if t.st.borrow().syncing {
                    return glib::Propagation::Proceed;
                }
                let (ok, msg) = set_autostart(active, None);
                (t.cb.append_log)(format!("Autostart: {msg}"));
                if !ok {
                    t.st.borrow_mut().syncing = true;
                    sw.set_active(autostart_enabled());
                    t.st.borrow_mut().syncing = false;
                }
                glib::Propagation::Proceed
            });

        let cb = self.cb.clone();
        self.btn_wizard
            .connect_clicked(move |_| (cb.on_open_wizard)());
        let cb = self.cb.clone();
        self.btn_wayvr_sync
            .connect_clicked(move |_| (cb.on_wayvr_sync)());
        let t = self.clone();
        self.btn_diag.connect_clicked(move |_| t.on_copy_diag());

        for sw in [
            &self.chk_wayvr.switch,
            &self.chk_osc.switch,
            &self.chk_auto_game.switch,
            &self.chk_slimevr.switch,
            &self.chk_audio_switch.switch,
            &self.chk_per_game_iso.switch,
        ] {
            let t = self.clone();
            sw.connect_state_set(move |_, _| {
                if t.st.borrow().syncing {
                    return glib::Propagation::Proceed;
                }
                let t2 = t.clone();
                glib::idle_add_local_once(move || t2.save_session_fields());
                glib::Propagation::Proceed
            });
        }

        let cb = self.cb.clone();
        self.btn_clean_iso
            .connect_clicked(move |_| (cb.on_isolate_vr)());

        let t = self.clone();
        self.ed_slimevr_cmd
            .connect_activate(move |_| t.save_session_fields());
        let t = self.clone();
        self.ed_companion_cmd
            .connect_activate(move |_| t.save_session_fields());

        let t = self.clone();
        self.logs_section.connect_expanded_changed(move |expanded| {
            t.st.borrow_mut().logs_expanded = expanded;
            if expanded {
                t.poll_external_logs();
            }
        });

        let t = self.clone();
        self.dd_log_src
            .connect_selected_notify(move |_| t.render_logs());

        self.btn_open_log_dir.connect_clicked(move |_| {
            let dir = state_dir();
            let _ = Command::new("xdg-open").arg(&dir).spawn();
        });

        let t = self.clone();
        self.btn_copy_logs.connect_clicked(move |_| {
            let (s, e) = t.log_buffer.bounds();
            let txt = t.log_buffer.text(&s, &e, false);
            copy_to_clipboard(txt.as_str());
        });

        let t = self.clone();
        self.btn_clear_logs.connect_clicked(move |_| {
            t.st.borrow_mut().log_lines.clear();
            t.log_buffer.set_text("");
        });
    }

    fn start_log_timer(&self) {
        let t = self.clone();
        glib::timeout_add_local(Duration::from_millis(1600), move || {
            if !t.st.borrow().alive {
                return glib::ControlFlow::Break;
            }
            if t.st.borrow().logs_expanded {
                t.poll_external_logs();
            }
            glib::ControlFlow::Continue
        });
    }

    pub fn load_from_config(&self) {
        self.st.borrow_mut().syncing = true;
        let cfg = (self.cb.get_cfg)();
        let lang = self.st.borrow().lang.clone();
        self.chk_wayvr.set_active(cfg.auto_start_wayvr);
        self.chk_osc.set_active(cfg.auto_start_osc);
        self.chk_auto_game.set_active(cfg.auto_launch_game);
        self.chk_slimevr.set_active(cfg.auto_start_slimevr);
        self.chk_audio_switch.set_active(cfg.audio_auto_switch);
        self.chk_per_game_iso.set_active(cfg.per_game_vr_isolation);
        self.ed_slimevr_cmd.set_text(&cfg.slimevr_cmd);
        self.ed_companion_cmd.set_text(&cfg.companion_cmd);
        self.chk_tray.set_active(cfg.minimize_to_tray);
        self.chk_autostart.set_active(autostart_enabled());
        let th_idx = THEME_KEYS
            .iter()
            .position(|&k| k == cfg.theme_mode)
            .unwrap_or(0) as u32;
        self.dd_theme.set_selected(th_idx);
        self.dd_lang.set_selected(if lang == "ru" { 0 } else { 1 });
        self.st.borrow_mut().syncing = false;
    }

    pub fn retranslate(&self, lang: &str) {
        self.st.borrow_mut().lang = lang.to_string();
        self.st.borrow_mut().syncing = true;
        self.dd_lang.set_selected(if lang == "ru" { 0 } else { 1 });
        let cur_theme = self.dd_theme.selected();
        set_dropdown_labels(
            &self.dd_theme,
            &[
                tr(lang, "theme.auto"),
                tr(lang, "theme.dark"),
                tr(lang, "theme.light"),
            ],
            cur_theme,
        );
        let cur_log = self.dd_log_src.selected();
        set_dropdown_labels(
            &self.dd_log_src,
            &[
                tr(lang, "logs.all"),
                tr(lang, "logs.session"),
                tr(lang, "logs.osc"),
                tr(lang, "logs.wayvr"),
                tr(lang, "logs.wivrn"),
            ],
            cur_log,
        );
        self.st.borrow_mut().syncing = false;

        self.lbl_page_title.set_text(&tr(lang, "settings.title"));
        self.lbl_launch_title
            .set_text(&tr(lang, "settings.launch_title"));
        self.chk_wayvr.set_text(&tr(lang, "settings.do_wayvr"));
        self.chk_osc.set_text(&tr(lang, "settings.do_osc"));
        self.chk_auto_game
            .set_text(&tr(lang, "settings.do_auto_game"));
        self.chk_slimevr.set_text(&tr(lang, "settings.do_slimevr"));
        self.chk_audio_switch
            .set_text(&tr(lang, "settings.audio_switch"));
        self.chk_per_game_iso
            .set_text(&tr(lang, "settings.per_game_iso"));
        self.btn_clean_iso
            .set_label(&tr(lang, "settings.clean_iso_btn"));
        self.cmd_section.set_title(&tr(lang, "settings.cmd_toggle"));

        self.lbl_app_title.set_text(&tr(lang, "settings.app_title"));
        self.lbl_theme.set_text(&tr(lang, "settings.theme"));
        self.lbl_lang.set_text(&tr(lang, "settings.lang"));
        self.chk_tray.set_text(&tr(lang, "settings.tray"));
        self.chk_autostart.set_text(&tr(lang, "settings.autostart"));
        self.lbl_sw_title.set_text(&tr(lang, "settings.software"));
        self.btn_wizard.set_label(&tr(lang, "settings.wizard_btn"));
        self.btn_wayvr_sync
            .set_label(&tr(lang, "settings.wayvr_sync_btn"));
        self.btn_diag.set_label(&tr(lang, "settings.diag_btn"));

        self.logs_section
            .set_title(&tr(lang, "settings.logs_toggle"));
        self.btn_open_log_dir.set_label(&tr(lang, "logs.open_dir"));
        self.btn_copy_logs.set_label(&tr(lang, "logs.copy"));
        self.btn_clear_logs.set_label(&tr(lang, "logs.clear"));
    }

    pub fn refresh_detected_software(&self) {
        if self.sw_loading.get() {
            return;
        }
        self.sw_loading.set(true);
        let cfg = (self.cb.get_cfg)();
        let this = self.clone();
        spawn_bg(
            move || detect_installed_software(&cfg),
            move |sw| {
                this.sw_loading.set(false);
                let names = [
                    ("wivrn", "WiVRn"),
                    ("wayvr", "WayVR"),
                    ("xrizer", "xrizer"),
                    ("scrcpy", "scrcpy"),
                    ("steam", "Steam"),
                    ("slimevr", "SlimeVR"),
                ];
                for (key, pretty) in names {
                    if let Some(pill) = this.sw_pills.get(key) {
                        let found = sw.contains_key(key);
                        pill.set_state(
                            if found { "ok" } else { "muted" },
                            Some(&format!("{pretty} {}", if found { "✓" } else { "—" })),
                        );
                    }
                }
            },
        );
    }

    fn poll_external_logs(&self) {
        let (wayvr_lines, osc_lines) = {
            let mut s = self.st.borrow_mut();
            (s.wayvr_tailer.poll(), s.ext_osc_tailer.poll())
        };
        for line in wayvr_lines {
            if !line.trim().is_empty() {
                self.append_log_line("wayvr", &line);
            }
        }
        for line in osc_lines {
            if !line.trim().is_empty() {
                self.append_log_line("osc", &line);
            }
        }
        if !self.journal_polling.get() {
            self.journal_polling.set(true);
            let j = self.journal.clone();
            let this = self.clone();
            spawn_bg(
                move || j.lock().unwrap().poll(),
                move |lines| {
                    this.journal_polling.set(false);
                    for ln in lines {
                        if !ln.trim().is_empty() {
                            this.append_log_line("wivrn", &ln);
                        }
                    }
                },
            );
        }
    }

    pub fn append_log_line(&self, source: &str, line: &str) {
        {
            let mut s = self.st.borrow_mut();
            s.log_lines.push((source.to_string(), line.to_string()));
            if s.log_lines.len() > 1500 {
                let drain = s.log_lines.len() - 1000;
                s.log_lines.drain(0..drain);
            }
        }
        let cur = LOG_SRC_KEYS
            .get(self.dd_log_src.selected() as usize)
            .copied()
            .unwrap_or("all");
        if cur == "all" || cur == source {
            let mut end = self.log_buffer.end_iter();
            if self.log_buffer.char_count() > 0 {
                self.log_buffer.insert(&mut end, "\n");
            }
            self.log_buffer
                .insert(&mut end, &format!("[{source}] {line}"));
            let mark = self.log_buffer.create_mark(None, &end, false);
            self.log_view.scroll_mark_onscreen(&mark);
        }
    }

    fn render_logs(&self) {
        let cur = LOG_SRC_KEYS
            .get(self.dd_log_src.selected() as usize)
            .copied()
            .unwrap_or("all");
        let lines: Vec<String> = {
            let s = self.st.borrow();
            s.log_lines
                .iter()
                .filter(|(src, _)| cur == "all" || src == cur)
                .map(|(src, ln)| format!("[{src}] {ln}"))
                .collect()
        };
        let start = lines.len().saturating_sub(500);
        self.log_buffer.set_text(&lines[start..].join("\n"));
    }

    fn on_copy_diag(&self) {
        if self.diag_loading.get() {
            return;
        }
        self.diag_loading.set(true);
        self.btn_diag.set_sensitive(false);
        let cfg = (self.cb.get_cfg)();
        let this = self.clone();
        spawn_bg(
            move || {
                let checks = run_preflight_checks(&cfg);
                build_diagnostics_report(&cfg, Some(&checks), None)
            },
            move |report| {
                this.diag_loading.set(false);
                this.btn_diag.set_sensitive(true);
                copy_to_clipboard(&report);
                (this.cb.append_log)("Diagnostics copied to clipboard.".to_string());
                let lang = this.st.borrow().lang.clone();
                this.btn_diag.set_label(&tr(&lang, "settings.copied"));
                let btn = this.btn_diag.clone();
                let st_c = this.st.clone();
                glib::timeout_add_local_once(Duration::from_secs(2), move || {
                    let lang = st_c.borrow().lang.clone();
                    btn.set_label(&tr(&lang, "settings.diag_btn"));
                });
            },
        );
    }

    fn save_session_fields(&self) {
        if self.st.borrow().syncing {
            return;
        }
        let mut cfg = (self.cb.get_cfg)();
        cfg.auto_start_wayvr = self.chk_wayvr.is_active();
        cfg.auto_start_osc = self.chk_osc.is_active();
        cfg.auto_launch_game = self.chk_auto_game.is_active();
        cfg.auto_start_slimevr = self.chk_slimevr.is_active();
        cfg.audio_auto_switch = self.chk_audio_switch.is_active();
        cfg.per_game_vr_isolation = self.chk_per_game_iso.is_active();
        cfg.slimevr_cmd = self.ed_slimevr_cmd.text().trim().to_string();
        cfg.companion_cmd = self.ed_companion_cmd.text().trim().to_string();
        (self.cb.save_cfg)(cfg);
        (self.cb.on_session_config_changed)();
    }

    pub fn shutdown(&self) {
        self.st.borrow_mut().alive = false;
    }
}
