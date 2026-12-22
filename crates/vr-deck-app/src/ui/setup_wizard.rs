//! Clean, cancellable 3-step beginner-friendly Setup Wizard (`adw::Window`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use miband7_ble_hr::{scan_ble_hr_devices, test_hr_sensor_once, BleDeviceMatch};
use vr_deck_core::config::{normalize_hex_key, normalize_mac, AppConfig};
use vr_deck_core::fork_builder::{find_aur_helper, run_auto_setup, AutoSetupPlan};
use vr_deck_core::i18n::{detect_language, tr, tr_fmt};
use vr_deck_core::preflight::{detect_distro_id, detect_installed_software};

use super::widgets::{make_card_box, set_dropdown_labels, spawn_bg, StatusPill};

#[derive(Clone)]
pub struct WizardCallbacks {
    pub get_cfg: Rc<dyn Fn() -> AppConfig>,
    pub save_cfg: Rc<dyn Fn(AppConfig)>,
    pub append_log: Rc<dyn Fn(String)>,
    pub on_completed: Rc<dyn Fn()>,
    pub on_language_changed: Rc<dyn Fn(String)>,
    pub on_pause_osc_for_ble: Rc<dyn Fn(bool)>,
}

struct WizardState {
    lang: String,
    syncing: bool,
    step: usize,
    setup_running: bool,
    setup_succeeded: bool,
    setup_stop: Option<Arc<AtomicBool>>,
    ble_paused_scan: bool,
    ble_paused_test: bool,
    installed: HashMap<String, String>,
    aur_helper: Option<String>,
    found_ble: Vec<BleDeviceMatch>,
    slimevr_keys: Vec<String>,
    vrcx_keys: Vec<String>,
}

const HR_KEYS: [&str; 4] = ["none", "miband7", "ble_hr", "pulsoid"];

#[derive(Clone)]
pub struct SetupWizardWindow {
    pub window: adw::Window,
    cb: WizardCallbacks,
    st: Rc<RefCell<WizardState>>,
    lbl_title: gtk4::Label,
    lbl_step_badge: gtk4::Label,
    dd_lang: gtk4::DropDown,
    stack: gtk4::Stack,
    // Step 1
    lbl_s1_title: gtk4::Label,
    lbl_s1_sub: gtk4::Label,
    s1_pills: Rc<HashMap<&'static str, StatusPill>>,
    // Step 2
    lbl_s2_title: gtk4::Label,
    lbl_s2_sub: gtk4::Label,
    dd_hr: gtk4::DropDown,
    w_ble: gtk4::Box,
    lbl_hr_hint: gtk4::Label,
    ed_mac: gtk4::Entry,
    ed_auth: gtk4::PasswordEntry,
    dd_found_ble: gtk4::DropDown,
    btn_scan: gtk4::Button,
    btn_test: gtk4::Button,
    lbl_hr_status: gtk4::Label,
    ed_pulsoid: gtk4::PasswordEntry,
    // Step 3
    lbl_s3_title: gtk4::Label,
    lbl_s3_sub: gtk4::Label,
    lbl_summary: gtk4::Label,
    w_slimevr: gtk4::Box,
    lbl_slimevr: gtk4::Label,
    dd_slimevr: gtk4::DropDown,
    w_vrcx: gtk4::Box,
    lbl_vrcx: gtk4::Label,
    dd_vrcx: gtk4::DropDown,
    progress: gtk4::ProgressBar,
    lbl_setup_status: gtk4::Label,
    // Footer
    btn_back: gtk4::Button,
    btn_skip: gtk4::Button,
    btn_cancel_setup: gtk4::Button,
    btn_next: gtk4::Button,
    scanning: Rc<Cell<bool>>,
    testing: Rc<Cell<bool>>,
}

impl SetupWizardWindow {
    pub fn new(parent: &impl IsA<gtk4::Window>, cb: WizardCallbacks) -> Self {
        let cfg = (cb.get_cfg)();
        let lang = detect_language(&cfg.language).to_string();
        let aur_helper = if detect_distro_id() == "arch" {
            find_aur_helper()
        } else {
            None
        };

        let window = adw::Window::new();
        window.set_transient_for(Some(parent));
        window.set_modal(true);
        window.set_default_size(640, 520);

        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

        // Header
        let hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        hdr.add_css_class("wizard-header");
        let lbl_title = gtk4::Label::new(None);
        lbl_title.add_css_class("section-title");
        lbl_title.set_xalign(0.0);
        lbl_title.set_hexpand(true);
        let lbl_step_badge = gtk4::Label::new(Some("1 / 3"));
        lbl_step_badge.add_css_class("version-badge");
        lbl_step_badge.set_valign(gtk4::Align::Center);
        let dd_lang = gtk4::DropDown::from_strings(&["Русский", "English"]);
        dd_lang.set_valign(gtk4::Align::Center);
        hdr.append(&lbl_title);
        hdr.append(&lbl_step_badge);
        hdr.append(&dd_lang);
        root.append(&hdr);

        // Body stack
        let stack = gtk4::Stack::new();
        stack.set_vexpand(true);
        stack.set_transition_type(gtk4::StackTransitionType::SlideLeftRight);

        // --- Step 1 ---
        let s1 = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
        s1.set_margin_start(28);
        s1.set_margin_end(28);
        s1.set_margin_top(24);
        s1.set_margin_bottom(20);
        let lbl_s1_title = gtk4::Label::new(None);
        lbl_s1_title.add_css_class("wizard-hero");
        lbl_s1_title.set_xalign(0.0);
        let lbl_s1_sub = gtk4::Label::new(None);
        lbl_s1_sub.add_css_class("muted");
        lbl_s1_sub.set_xalign(0.0);
        lbl_s1_sub.set_wrap(true);
        s1.append(&lbl_s1_title);
        s1.append(&lbl_s1_sub);

        let (s1_card, s1_card_inner) = make_card_box(8);
        let mut pills_map = HashMap::new();
        for (key, label) in [
            ("wivrn", "WiVRn"),
            ("wayvr", "WayVR"),
            ("xrizer", "xrizer (OpenVR)"),
            ("scrcpy", "scrcpy & ADB"),
            ("steam", "Steam"),
        ] {
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            let lbl = gtk4::Label::new(Some(label));
            lbl.set_xalign(0.0);
            lbl.set_hexpand(true);
            let pill = StatusPill::new("...", "muted");
            row.append(&lbl);
            row.append(&pill.label);
            s1_card_inner.append(&row);
            pills_map.insert(key, pill);
        }
        s1.append(&s1_card);
        stack.add_named(&s1, Some("s1"));

        // --- Step 2 ---
        let s2 = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        s2.set_margin_start(28);
        s2.set_margin_end(28);
        s2.set_margin_top(24);
        s2.set_margin_bottom(20);
        let lbl_s2_title = gtk4::Label::new(None);
        lbl_s2_title.add_css_class("wizard-hero");
        lbl_s2_title.set_xalign(0.0);
        let lbl_s2_sub = gtk4::Label::new(None);
        lbl_s2_sub.add_css_class("muted");
        lbl_s2_sub.set_xalign(0.0);
        lbl_s2_sub.set_wrap(true);
        s2.append(&lbl_s2_title);
        s2.append(&lbl_s2_sub);

        let dd_hr = gtk4::DropDown::from_strings(&["None", "Mi Band 7", "BLE HR", "Pulsoid"]);
        s2.append(&dd_hr);

        let (w_ble, ble_inner) = make_card_box(8);
        let lbl_hr_hint = gtk4::Label::new(None);
        lbl_hr_hint.add_css_class("muted");
        lbl_hr_hint.set_xalign(0.0);
        lbl_hr_hint.set_wrap(true);
        ble_inner.append(&lbl_hr_hint);

        let ed_mac = gtk4::Entry::new();
        let ed_auth = gtk4::PasswordEntry::new();
        ed_auth.set_show_peek_icon(true);
        ble_inner.append(&ed_mac);
        ble_inner.append(&ed_auth);

        let dd_found_ble = gtk4::DropDown::from_strings(&[]);
        dd_found_ble.set_visible(false);
        ble_inner.append(&dd_found_ble);

        let ble_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let btn_scan = gtk4::Button::new();
        btn_scan.add_css_class("primary-btn");
        btn_scan.set_valign(gtk4::Align::Center);
        let btn_test = gtk4::Button::new();
        btn_test.add_css_class("vr-btn");
        btn_test.set_valign(gtk4::Align::Center);
        ble_btns.append(&btn_scan);
        ble_btns.append(&btn_test);
        ble_inner.append(&ble_btns);

        let lbl_hr_status = gtk4::Label::new(None);
        lbl_hr_status.add_css_class("hint-text");
        lbl_hr_status.set_xalign(0.0);
        lbl_hr_status.set_wrap(true);
        lbl_hr_status.set_visible(false);
        ble_inner.append(&lbl_hr_status);
        s2.append(&w_ble);

        let ed_pulsoid = gtk4::PasswordEntry::new();
        ed_pulsoid.set_show_peek_icon(true);
        s2.append(&ed_pulsoid);
        stack.add_named(&s2, Some("s2"));

        // --- Step 3 ---
        let s3 = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
        s3.set_margin_start(28);
        s3.set_margin_end(28);
        s3.set_margin_top(24);
        s3.set_margin_bottom(20);
        let lbl_s3_title = gtk4::Label::new(None);
        lbl_s3_title.add_css_class("wizard-hero");
        lbl_s3_title.set_xalign(0.0);
        let lbl_s3_sub = gtk4::Label::new(None);
        lbl_s3_sub.add_css_class("muted");
        lbl_s3_sub.set_xalign(0.0);
        lbl_s3_sub.set_wrap(true);
        s3.append(&lbl_s3_title);
        s3.append(&lbl_s3_sub);

        let (s3_card, s3_inner) = make_card_box(10);
        let lbl_summary = gtk4::Label::new(None);
        lbl_summary.set_xalign(0.0);
        lbl_summary.set_wrap(true);
        s3_inner.append(&lbl_summary);

        let w_slimevr = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let lbl_slimevr = gtk4::Label::new(None);
        let dd_slimevr = gtk4::DropDown::from_strings(&["Skip"]);
        dd_slimevr.set_hexpand(true);
        w_slimevr.append(&lbl_slimevr);
        w_slimevr.append(&dd_slimevr);
        s3_inner.append(&w_slimevr);

        let w_vrcx = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let lbl_vrcx = gtk4::Label::new(None);
        let dd_vrcx = gtk4::DropDown::from_strings(&["Skip"]);
        dd_vrcx.set_hexpand(true);
        w_vrcx.append(&lbl_vrcx);
        w_vrcx.append(&dd_vrcx);
        s3_inner.append(&w_vrcx);

        let progress = gtk4::ProgressBar::new();
        progress.set_visible(false);
        s3_inner.append(&progress);

        let lbl_setup_status = gtk4::Label::new(None);
        lbl_setup_status.add_css_class("muted");
        lbl_setup_status.set_xalign(0.0);
        lbl_setup_status.set_wrap(true);
        s3_inner.append(&lbl_setup_status);
        s3.append(&s3_card);
        stack.add_named(&s3, Some("s3"));

        root.append(&stack);

        // Footer
        let foot = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        foot.add_css_class("wizard-footer");
        let btn_back = gtk4::Button::new();
        btn_back.add_css_class("vr-btn");
        btn_back.set_valign(gtk4::Align::Center);
        let btn_skip = gtk4::Button::new();
        btn_skip.add_css_class("ghost-link");
        btn_skip.set_valign(gtk4::Align::Center);
        let btn_cancel_setup = gtk4::Button::new();
        btn_cancel_setup.add_css_class("danger-btn");
        btn_cancel_setup.set_valign(gtk4::Align::Center);
        btn_cancel_setup.set_visible(false);
        let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let btn_next = gtk4::Button::new();
        btn_next.add_css_class("primary-btn");
        btn_next.set_valign(gtk4::Align::Center);

        foot.append(&btn_back);
        foot.append(&btn_skip);
        foot.append(&btn_cancel_setup);
        foot.append(&spacer);
        foot.append(&btn_next);
        root.append(&foot);

        window.set_content(Some(&root));

        let st = Rc::new(RefCell::new(WizardState {
            lang: lang.clone(),
            syncing: false,
            step: 0,
            setup_running: false,
            setup_succeeded: false,
            setup_stop: None,
            ble_paused_scan: false,
            ble_paused_test: false,
            installed: HashMap::new(),
            aur_helper,
            found_ble: Vec::new(),
            slimevr_keys: vec!["skip".into()],
            vrcx_keys: vec!["skip".into()],
        }));

        let this = Self {
            window,
            cb,
            st,
            lbl_title,
            lbl_step_badge,
            dd_lang,
            stack,
            lbl_s1_title,
            lbl_s1_sub,
            s1_pills: Rc::new(pills_map),
            lbl_s2_title,
            lbl_s2_sub,
            dd_hr,
            w_ble,
            lbl_hr_hint,
            ed_mac,
            ed_auth,
            dd_found_ble,
            btn_scan,
            btn_test,
            lbl_hr_status,
            ed_pulsoid,
            lbl_s3_title,
            lbl_s3_sub,
            lbl_summary,
            w_slimevr,
            lbl_slimevr,
            dd_slimevr,
            w_vrcx,
            lbl_vrcx,
            dd_vrcx,
            progress,
            lbl_setup_status,
            btn_back,
            btn_skip,
            btn_cancel_setup,
            btn_next,
            scanning: Rc::new(Cell::new(false)),
            testing: Rc::new(Cell::new(false)),
        };

        this.wire_signals();
        this.load_from_cfg();
        this.retranslate(&lang);
        this.refresh_detected();
        this.sync_nav();
        this
    }

    fn wire_signals(&self) {
        let t = self.clone();
        self.dd_lang.connect_selected_notify(move |dd| {
            if t.st.borrow().syncing {
                return;
            }
            let lang = if dd.selected() == 0 { "ru" } else { "en" };
            let mut cfg = (t.cb.get_cfg)();
            cfg.language = lang.to_string();
            (t.cb.save_cfg)(cfg);
            t.retranslate(lang);
            (t.cb.on_language_changed)(lang.to_string());
        });

        let t = self.clone();
        self.dd_hr.connect_selected_notify(move |dd| {
            if !t.st.borrow().syncing {
                let src = HR_KEYS
                    .get(dd.selected() as usize)
                    .copied()
                    .unwrap_or("none");
                let cfg = (t.cb.get_cfg)();
                if src == "miband7" {
                    t.ed_mac.set_text(&cfg.miband7_mac);
                } else if src == "ble_hr" {
                    t.ed_mac.set_text(&cfg.ble_hr_mac);
                }
            }
            t.update_hr_visibility();
        });

        let t = self.clone();
        self.dd_found_ble.connect_selected_notify(move |dd| {
            if t.st.borrow().syncing {
                return;
            }
            let idx = dd.selected() as usize;
            if let Some(dev) = t.st.borrow().found_ble.get(idx) {
                t.ed_mac.set_text(&dev.addr);
            }
        });

        let t = self.clone();
        self.btn_scan.connect_clicked(move |_| t.on_scan());

        let t = self.clone();
        self.btn_test.connect_clicked(move |_| t.on_test());

        let t = self.clone();
        self.btn_back.connect_clicked(move |_| {
            let cur = t.st.borrow().step;
            if cur > 0 {
                t.set_step(cur - 1);
            }
        });

        let t = self.clone();
        self.btn_skip.connect_clicked(move |_| {
            t.dd_hr.set_selected(0);
            t.save_step_fields();
            t.set_step(2);
        });

        let t = self.clone();
        self.btn_cancel_setup.connect_clicked(move |_| {
            if let Some(flag) = t.st.borrow().setup_stop.as_ref() {
                flag.store(true, Ordering::Relaxed);
                t.btn_cancel_setup.set_sensitive(false);
            }
        });

        let t = self.clone();
        self.btn_next.connect_clicked(move |_| t.on_next());

        let t = self.clone();
        self.window.connect_close_request(move |_| {
            t.shutdown();
            t.window.set_visible(false);
            glib::Propagation::Stop
        });
    }

    pub fn prepare_for_open(&self, lang: &str) {
        {
            let mut st = self.st.borrow_mut();
            st.setup_succeeded = false;
            st.lang = lang.to_string();
        }
        self.progress.set_visible(false);
        self.btn_cancel_setup.set_visible(false);
        self.btn_next.set_sensitive(true);
        self.btn_back.set_sensitive(true);
        self.lbl_setup_status.set_text("");
        self.set_step(0);
        self.load_from_cfg();
        self.retranslate(lang);
        self.refresh_detected();
        self.sync_nav();
        self.window.present();
    }

    fn set_step(&self, idx: usize) {
        self.st.borrow_mut().step = idx;
        let name = match idx {
            0 => "s1",
            1 => "s2",
            _ => "s3",
        };
        self.stack.set_visible_child_name(name);
        self.sync_nav();
    }

    fn load_from_cfg(&self) {
        self.st.borrow_mut().syncing = true;
        let cfg = (self.cb.get_cfg)();
        let lang = self.st.borrow().lang.clone();
        self.dd_lang.set_selected(if lang == "ru" { 0 } else { 1 });
        let ui_src = if cfg.hr_source == "http" {
            "pulsoid"
        } else {
            cfg.hr_source.as_str()
        };
        let hr_idx = HR_KEYS.iter().position(|&k| k == ui_src).unwrap_or(0) as u32;
        self.dd_hr.set_selected(hr_idx);
        self.ed_mac.set_text(if ui_src == "miband7" {
            &cfg.miband7_mac
        } else {
            &cfg.ble_hr_mac
        });
        self.ed_auth.set_text(&cfg.miband7_auth_key);
        self.ed_pulsoid.set_text(&cfg.pulsoid_token);
        self.st.borrow_mut().syncing = false;
        self.update_hr_visibility();
    }

    pub fn retranslate(&self, lang: &str) {
        self.st.borrow_mut().lang = lang.to_string();
        self.window.set_title(Some(&tr(lang, "wiz.title")));
        self.lbl_title.set_text(&tr(lang, "wiz.title"));

        self.lbl_s1_title.set_text(&tr(lang, "wiz.welcome_title"));
        self.lbl_s1_sub.set_text(&tr(lang, "wiz.welcome_sub"));
        self.lbl_s2_title.set_text(&tr(lang, "wiz.hr_title"));
        self.lbl_s2_sub.set_text(&tr(lang, "wiz.hr_sub"));

        self.st.borrow_mut().syncing = true;
        self.dd_lang.set_selected(if lang == "ru" { 0 } else { 1 });
        let cur_hr = self.dd_hr.selected();
        let hr_labels = vec![
            tr(lang, "hr.src_none"),
            tr(lang, "hr.src_miband7"),
            tr(lang, "hr.src_ble"),
            tr(lang, "hr.src_pulsoid"),
        ];
        set_dropdown_labels(&self.dd_hr, &hr_labels, cur_hr);

        let helper = self.st.borrow().aur_helper.clone();
        let mut sl_labels = vec![
            tr(lang, "wiz.slimevr_skip"),
            tr(lang, "wiz.slimevr_appimage"),
            tr(lang, "wiz.slimevr_flatpak"),
        ];
        let mut sl_keys = vec!["skip".into(), "appimage".into(), "flatpak".into()];
        if let Some(ref h) = helper {
            sl_labels.push(tr_fmt(lang, "wiz.slimevr_aur", &[("helper", h)]));
            sl_keys.push("aur".into());
        }
        let cur_sl = self.dd_slimevr.selected();
        set_dropdown_labels(&self.dd_slimevr, &sl_labels, cur_sl);
        self.st.borrow_mut().slimevr_keys = sl_keys;

        let mut vx_labels = vec![tr(lang, "wiz.vrcx_skip")];
        let mut vx_keys = vec!["skip".into()];
        if let Some(ref h) = helper {
            vx_labels.push(tr_fmt(lang, "wiz.vrcx_aur", &[("helper", h)]));
            vx_keys.push("aur".into());
        }
        vx_labels.push(tr(lang, "wiz.vrcx_appimage"));
        vx_keys.push("appimage".into());
        let cur_vx = self.dd_vrcx.selected();
        set_dropdown_labels(&self.dd_vrcx, &vx_labels, cur_vx);
        self.st.borrow_mut().vrcx_keys = vx_keys;
        self.st.borrow_mut().syncing = false;

        self.ed_mac
            .set_placeholder_text(Some(&tr(lang, "hr.mac_ph")));
        self.ed_auth
            .set_placeholder_text(Some(&tr(lang, "hr.auth_ph")));
        self.ed_pulsoid
            .set_placeholder_text(Some(&tr(lang, "hr.pulsoid_ph")));
        self.btn_scan.set_label(&tr(lang, "hr.find_btn"));
        self.btn_test.set_label(&tr(lang, "hr.test_btn"));

        self.lbl_s3_title.set_text(&tr(lang, "wiz.setup_title"));
        self.lbl_s3_sub.set_text(&tr(lang, "wiz.setup_sub"));
        self.lbl_slimevr.set_text(&tr(lang, "wiz.slimevr_lbl"));
        self.lbl_vrcx.set_text(&tr(lang, "wiz.vrcx_lbl"));
        self.btn_back.set_label(&tr(lang, "wiz.back_btn"));
        self.btn_skip.set_label(&tr(lang, "wiz.skip_btn"));
        self.btn_cancel_setup.set_label(&tr(lang, "wiz.cancel_btn"));

        self.update_hr_visibility();
        self.sync_nav();
    }

    fn refresh_detected(&self) {
        let cfg = (self.cb.get_cfg)();
        let this = self.clone();
        spawn_bg(
            move || detect_installed_software(&cfg),
            move |found| {
                for (&k, pill) in this.s1_pills.iter() {
                    let ok = found.contains_key(k);
                    pill.set_state(if ok { "ok" } else { "warn" }, Some(if ok { "✓" } else { "—" }));
                }
                this.w_slimevr.set_visible(!found.contains_key("slimevr"));
                this.w_vrcx.set_visible(!found.contains_key("vrcx0"));
                this.st.borrow_mut().installed = found;
                this.sync_nav();
            },
        );
    }

    fn update_hr_visibility(&self) {
        let src = HR_KEYS
            .get(self.dd_hr.selected() as usize)
            .copied()
            .unwrap_or("none");
        let lang = self.st.borrow().lang.clone();
        self.w_ble.set_visible(src == "miband7" || src == "ble_hr");
        self.ed_auth.set_visible(src == "miband7");
        self.ed_pulsoid.set_visible(src == "pulsoid");
        if src == "miband7" {
            self.lbl_hr_hint.set_text(&tr(&lang, "hr.miband_hint"));
        } else if src == "ble_hr" {
            self.lbl_hr_hint.set_text(&tr(&lang, "hr.ble_hint"));
        }
    }

    fn save_step_fields(&self) {
        let mut cfg = (self.cb.get_cfg)();
        let src = HR_KEYS
            .get(self.dd_hr.selected() as usize)
            .copied()
            .unwrap_or("none");
        cfg.hr_source = src.to_string();
        let mac = normalize_mac(self.ed_mac.text().as_str());
        if src == "miband7" {
            cfg.miband7_mac = mac;
        } else if src == "ble_hr" {
            cfg.ble_hr_mac = mac;
        }
        let raw_auth = self.ed_auth.text().trim().to_string();
        let norm_auth = normalize_hex_key(&raw_auth);
        if raw_auth.is_empty() || norm_auth.len() == 32 {
            cfg.miband7_auth_key = norm_auth;
        }
        cfg.pulsoid_token = self.ed_pulsoid.text().trim().to_string();
        (self.cb.save_cfg)(cfg);
    }

    fn sync_nav(&self) {
        let (idx, running, succeeded, lang, has_wivrn, has_wayvr) = {
            let s = self.st.borrow();
            (
                s.step,
                s.setup_running,
                s.setup_succeeded,
                s.lang.clone(),
                s.installed.contains_key("wivrn"),
                s.installed.contains_key("wayvr"),
            )
        };
        self.lbl_step_badge.set_text(&format!("{} / 3", idx + 1));
        self.btn_back.set_visible(idx > 0 && !running);
        self.btn_skip.set_visible(idx == 1);
        self.btn_cancel_setup.set_visible(idx == 2 && running);

        if idx < 2 {
            self.btn_next.set_label(&tr(&lang, "wiz.next_btn"));
        } else if running {
            self.btn_next.set_label(&tr(&lang, "home.fixing"));
        } else if succeeded {
            self.btn_next.set_label(&tr(&lang, "wiz.done_btn"));
        } else {
            self.btn_next.set_label(&tr(&lang, "wiz.setup_btn"));
        }

        if idx == 2 {
            let mut parts = Vec::new();
            if !has_wivrn {
                parts.push(tr(&lang, "wiz.plan_wivrn"));
            }
            if !has_wayvr {
                parts.push(tr(&lang, "wiz.plan_wayvr"));
            }
            parts.push(tr(&lang, "wiz.plan_xrizer"));
            parts.push(tr(&lang, "wiz.plan_scrcpy"));
            parts.push(tr(&lang, "wiz.plan_hook"));
            self.lbl_summary.set_text(&parts.join("\n"));
        }
    }

    fn on_next(&self) {
        let (idx, succeeded) = {
            let s = self.st.borrow();
            (s.step, s.setup_succeeded)
        };
        match idx {
            0 => self.set_step(1),
            1 => {
                self.save_step_fields();
                self.set_step(2);
            }
            _ => {
                if succeeded {
                    let mut cfg = (self.cb.get_cfg)();
                    cfg.onboarding_completed = true;
                    (self.cb.save_cfg)(cfg);
                    (self.cb.on_completed)();
                    self.window.set_visible(false);
                } else {
                    self.run_setup();
                }
            }
        }
    }

    fn run_setup(&self) {
        if self.st.borrow().setup_running {
            return;
        }
        let mut cfg = (self.cb.get_cfg)();
        let (has_wivrn, has_wayvr, sl_mode, vx_mode, lang) = {
            let s = self.st.borrow();
            let sl = if self.w_slimevr.is_visible() {
                s.slimevr_keys
                    .get(self.dd_slimevr.selected() as usize)
                    .cloned()
                    .unwrap_or_else(|| "skip".into())
            } else {
                "skip".into()
            };
            let vx = if self.w_vrcx.is_visible() {
                s.vrcx_keys
                    .get(self.dd_vrcx.selected() as usize)
                    .cloned()
                    .unwrap_or_else(|| "skip".into())
            } else {
                "skip".into()
            };
            (
                s.installed.contains_key("wivrn"),
                s.installed.contains_key("wayvr"),
                sl,
                vx,
                s.lang.clone(),
            )
        };

        let do_slimevr = sl_mode != "skip";
        let do_vrcx = vx_mode != "skip";
        if do_slimevr {
            cfg.slimevr_mode = sl_mode;
        }
        if do_vrcx {
            cfg.vrcx_mode = vx_mode;
        }
        if do_slimevr || do_vrcx {
            (self.cb.save_cfg)(cfg.clone());
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        {
            let mut s = self.st.borrow_mut();
            s.setup_running = true;
            s.setup_succeeded = false;
            s.setup_stop = Some(stop_flag.clone());
        }
        self.progress.set_visible(true);
        self.btn_next.set_sensitive(false);
        self.btn_back.set_sensitive(false);
        self.btn_cancel_setup.set_sensitive(true);
        self.lbl_setup_status.set_text(&tr(&lang, "home.fixing"));
        self.sync_nav();

        // Pulse progress bar while running
        let prog = self.progress.clone();
        let st_pulse = self.st.clone();
        glib::timeout_add_local(Duration::from_millis(90), move || {
            if st_pulse.borrow().setup_running {
                prog.pulse();
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });

        let plan = AutoSetupPlan {
            do_wivrn: !has_wivrn,
            do_wayvr: !has_wayvr,
            do_vrcx,
            do_slimevr,
            do_rapl: true,
            do_hook: true,
            do_firewall: true,
            do_xrizer: true,
            do_scrcpy: true,
            do_rt_prio: true,
            do_vrchat_launch: true,
            auto_install_deps: true,
        };

        enum SetupEv {
            Log(String),
            Done(bool, String, AppConfig),
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<SetupEv>();
        let stop_bg = stop_flag;
        std::thread::spawn(move || {
            let tx_log = tx.clone();
            let (ok, msg) = run_auto_setup(
                &mut cfg,
                &plan,
                &move |line| {
                    let _ = tx_log.send(SetupEv::Log(line.to_string()));
                },
                Some(&stop_bg),
            );
            let _ = tx.send(SetupEv::Done(ok, msg, cfg));
        });

        let this = self.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    SetupEv::Log(line) => {
                        (this.cb.append_log)(line.clone());
                        let short: String = line.chars().take(110).collect();
                        this.lbl_setup_status.set_text(&short);
                    }
                    SetupEv::Done(ok, msg, updated_cfg) => {
                        this.progress.set_visible(false);
                        this.btn_next.set_sensitive(true);
                        this.btn_back.set_sensitive(true);
                        this.btn_cancel_setup.set_visible(false);
                        this.btn_cancel_setup.set_sensitive(true);

                        let mut cur_cfg = (this.cb.get_cfg)();
                        if !updated_cfg.companion_cmd.is_empty() {
                            cur_cfg.companion_cmd = updated_cfg.companion_cmd;
                        }
                        if !updated_cfg.slimevr_cmd.is_empty() {
                            cur_cfg.slimevr_cmd = updated_cfg.slimevr_cmd;
                        }

                        let lang = this.st.borrow().lang.clone();
                        {
                            let mut s = this.st.borrow_mut();
                            s.setup_running = false;
                            s.setup_stop = None;
                            s.setup_succeeded = ok;
                        }
                        if ok {
                            cur_cfg.onboarding_completed = true;
                            (this.cb.save_cfg)(cur_cfg);
                            this.lbl_setup_status.set_text(&tr(&lang, "wiz.done_ok"));
                            this.refresh_detected();
                        } else {
                            this.lbl_setup_status.set_text(&msg);
                        }
                        this.sync_nav();
                        break;
                    }
                }
            }
        });
    }

    fn on_scan(&self) {
        if self.scanning.get() {
            return;
        }
        self.scanning.set(true);
        let lang = self.st.borrow().lang.clone();
        self.btn_scan.set_sensitive(false);
        self.btn_scan.set_label(&tr(&lang, "hr.scanning"));
        self.lbl_hr_status.set_visible(false);
        if !self.st.borrow().ble_paused_scan {
            self.st.borrow_mut().ble_paused_scan = true;
            (self.cb.on_pause_osc_for_ble)(true);
        }

        let this = self.clone();
        spawn_bg(
            move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                match rt {
                    Ok(r) => r.block_on(scan_ble_hr_devices(6.0)).map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                }
            },
            move |res| {
                this.scanning.set(false);
                if this.st.borrow().ble_paused_scan {
                    this.st.borrow_mut().ble_paused_scan = false;
                    (this.cb.on_pause_osc_for_ble)(false);
                }
                let lang = this.st.borrow().lang.clone();
                this.btn_scan.set_sensitive(true);
                this.btn_scan.set_label(&tr(&lang, "hr.find_btn"));
                match res {
                    Err(err) => {
                        this.lbl_hr_status.set_text(&err);
                        this.lbl_hr_status.set_visible(true);
                    }
                    Ok(devices) => {
                        if devices.is_empty() {
                            this.lbl_hr_status.set_text(&tr(&lang, "hr.no_devices"));
                            this.lbl_hr_status.set_visible(true);
                            return;
                        }
                        let labels: Vec<String> = devices
                            .iter()
                            .map(|d| {
                                let tag = if d.kind == "miband7" || d.kind == "ble_hr" {
                                    "★ "
                                } else {
                                    ""
                                };
                                format!("{tag}{} ({}, {} dBm)", d.name, d.addr, d.rssi)
                            })
                            .collect();
                        let first = format!("{} ({}, {} dBm)", devices[0].name, devices[0].addr, devices[0].rssi);
                        let first_addr = devices[0].addr.clone();
                        this.st.borrow_mut().syncing = true;
                        this.st.borrow_mut().found_ble = devices;
                        set_dropdown_labels(&this.dd_found_ble, &labels, 0);
                        this.st.borrow_mut().syncing = false;
                        this.dd_found_ble.set_visible(true);
                        this.ed_mac.set_text(&first_addr);
                        this.lbl_hr_status.set_text(&first);
                        this.lbl_hr_status.set_visible(true);
                    }
                }
            },
        );
    }

    fn on_test(&self) {
        if self.testing.get() {
            return;
        }
        let lang = self.st.borrow().lang.clone();
        let src = HR_KEYS
            .get(self.dd_hr.selected() as usize)
            .copied()
            .unwrap_or("none")
            .to_string();
        let auth_raw = self.ed_auth.text().trim().to_string();
        if src == "miband7" && normalize_hex_key(&auth_raw).len() != 32 {
            self.lbl_hr_status.set_text(&tr(&lang, "hr.test_need_key"));
            self.lbl_hr_status.set_visible(true);
            return;
        }
        self.testing.set(true);
        self.btn_test.set_sensitive(false);
        self.btn_test.set_label(&tr(&lang, "hr.testing"));
        self.lbl_hr_status.set_text(&tr(&lang, "hr.test_wait"));
        self.lbl_hr_status.set_visible(true);
        if !self.st.borrow().ble_paused_test {
            self.st.borrow_mut().ble_paused_test = true;
            (self.cb.on_pause_osc_for_ble)(true);
        }

        let mac = self.ed_mac.text().trim().to_string();
        enum TestEv {
            Progress(String),
            Done(bool, String),
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<TestEv>();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let (ok, msg) = match rt {
                Ok(r) => {
                    let tx_p = tx.clone();
                    r.block_on(test_hr_sensor_once(
                        &src,
                        &mac,
                        &auth_raw,
                        25.0,
                        Some(Arc::new(move |s: String| {
                            let _ = tx_p.send(TestEv::Progress(s));
                        })),
                    ))
                }
                Err(e) => (false, e.to_string()),
            };
            let _ = tx.send(TestEv::Done(ok, msg));
        });

        let this = self.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    TestEv::Progress(m) => {
                        this.lbl_hr_status.set_text(&m);
                    }
                    TestEv::Done(_ok, msg) => {
                        this.testing.set(false);
                        if this.st.borrow().ble_paused_test {
                            this.st.borrow_mut().ble_paused_test = false;
                            (this.cb.on_pause_osc_for_ble)(false);
                        }
                        let lang = this.st.borrow().lang.clone();
                        this.btn_test.set_sensitive(true);
                        this.btn_test.set_label(&tr(&lang, "hr.test_btn"));
                        let disp = if msg == "__TIMEOUT__" {
                            tr(&lang, "hr.test_timeout")
                        } else {
                            msg
                        };
                        this.lbl_hr_status.set_text(&disp);
                        this.lbl_hr_status.set_visible(true);
                        break;
                    }
                }
            }
        });
    }

    pub fn shutdown(&self) {
        if let Some(flag) = self.st.borrow_mut().setup_stop.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if self.st.borrow().ble_paused_scan {
            self.st.borrow_mut().ble_paused_scan = false;
            (self.cb.on_pause_osc_for_ble)(false);
        }
        if self.st.borrow().ble_paused_test {
            self.st.borrow_mut().ble_paused_test = false;
            (self.cb.on_pause_osc_for_ble)(false);
        }
    }
}
