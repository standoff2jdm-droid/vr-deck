//! Heart Rate & VRChat Chatbox OSC Telemetry tab.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;
use miband7_ble_hr::{scan_ble_hr_devices, test_hr_sensor_once, BleDeviceMatch};
use vr_deck_core::config::{normalize_hex_key, normalize_mac, AppConfig};
use vr_deck_core::i18n::{tr, tr_fmt, tr_hr_status};
use vr_deck_core::osc_service::{parse_host_port, send_osc_test, BridgeSnapshot, OscBridgeEngine};
use vr_deck_core::telemetry::{format_vrchat_chatbox, ChatboxFormatOptions, SystemTelemetry};

use super::rssi_window::RssiMonitorWindow;
use super::widgets::{
    make_card_box, set_dropdown_labels, spawn_bg, wrap_clamped_scroll, CollapsibleSection,
    HeartRateChart, StatusPill, ToggleRow,
};

const SOURCE_KEYS: [&str; 4] = ["miband7", "ble_hr", "pulsoid", "none"];

#[derive(Clone)]
pub struct OscCallbacks {
    pub get_cfg: Rc<dyn Fn() -> AppConfig>,
    pub save_cfg: Rc<dyn Fn(AppConfig)>,
    pub get_engine: Rc<dyn Fn() -> Option<Arc<OscBridgeEngine>>>,
    pub append_log: Rc<dyn Fn(String)>,
    pub on_config_changed: Rc<dyn Fn()>,
    pub on_toggle_osc: Rc<dyn Fn(bool)>,
    pub on_pause_osc_for_ble: Rc<dyn Fn(bool)>,
    pub get_parent_window: Rc<dyn Fn() -> Option<gtk4::Window>>,
}

struct OscState {
    lang: String,
    syncing: bool,
    last_snap: BridgeSnapshot,
    last_sample_seq: u64,
    found_ble: Vec<BleDeviceMatch>,
    ble_paused_scan: bool,
    ble_paused_test: bool,
    ble_paused_rssi: bool,
    rssi_win: Option<RssiMonitorWindow>,
}

#[derive(Clone)]
pub struct OscTelemetryTab {
    pub root: gtk4::ScrolledWindow,
    cb: OscCallbacks,
    st: Rc<RefCell<OscState>>,
    lbl_page_title: gtk4::Label,
    btn_toggle_osc: gtk4::Button,
    lbl_live_title: gtk4::Label,
    lbl_bpm_big: gtk4::Label,
    pill_hr_state: StatusPill,
    hr_chart: HeartRateChart,
    pill_hmd: StatusPill,
    pill_cpu: StatusPill,
    pill_gpu: StatusPill,
    lbl_preview_title: gtk4::Label,
    lbl_chars_pkts: gtk4::Label,
    lbl_chat_bubble: gtk4::Label,
    btn_send_test: gtk4::Button,
    lbl_test_feedback: gtk4::Label,
    lbl_osc_hint: gtk4::Label,
    lbl_src_title: gtk4::Label,
    lbl_src_kind: gtk4::Label,
    dd_source: gtk4::DropDown,
    lbl_src_hint: gtk4::Label,
    ble_panel: gtk4::Box,
    ed_mac: gtk4::Entry,
    ed_auth: gtk4::PasswordEntry,
    dd_found_ble: gtk4::DropDown,
    btn_scan: gtk4::Button,
    btn_test_hr: gtk4::Button,
    btn_rssi: gtk4::Button,
    lbl_hr_feedback: gtk4::Label,
    pulsoid_panel: gtk4::Box,
    ed_pulsoid: gtk4::PasswordEntry,
    lbl_cb_title: gtk4::Label,
    chk_enable_chatbox: ToggleRow,
    chk_hr: gtk4::CheckButton,
    chk_hmd: gtk4::CheckButton,
    chk_cpu: gtk4::CheckButton,
    chk_gpu: gtk4::CheckButton,
    chk_compact: ToggleRow,
    ed_note: gtk4::Entry,
    adv_section: CollapsibleSection,
    lbl_adv_host: gtk4::Label,
    ed_vrc_addr: gtk4::Entry,
    lbl_addr_error: gtk4::Label,
    lbl_adv_http_port: gtk4::Label,
    spn_http_port: gtk4::SpinButton,
    lbl_adv_interval: gtk4::Label,
    spn_interval: gtk4::SpinButton,
    chk_params: ToggleRow,
    chk_ble_debug: ToggleRow,
    scanning: Rc<Cell<bool>>,
    testing: Rc<Cell<bool>>,
}

impl OscTelemetryTab {
    pub fn new(cb: OscCallbacks) -> Self {
        let body = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
        body.add_css_class("scroll-body");
        body.set_margin_start(20);
        body.set_margin_end(20);
        body.set_margin_top(18);
        body.set_margin_bottom(22);

        // Header
        let page_hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        let lbl_page_title = gtk4::Label::new(None);
        lbl_page_title.add_css_class("page-title");
        lbl_page_title.set_xalign(0.0);
        lbl_page_title.set_hexpand(true);
        let btn_toggle_osc = gtk4::Button::new();
        btn_toggle_osc.add_css_class("primary-btn");
        btn_toggle_osc.set_valign(gtk4::Align::Center);
        page_hdr.append(&lbl_page_title);
        page_hdr.append(&btn_toggle_osc);
        body.append(&page_hdr);

        // Live Preview Card
        let (live_card, live_in) = make_card_box(12);
        let lbl_live_title = gtk4::Label::new(None);
        lbl_live_title.add_css_class("section-title");
        lbl_live_title.set_xalign(0.0);
        live_in.append(&lbl_live_title);

        let split = gtk4::Box::new(gtk4::Orientation::Horizontal, 16);
        split.set_homogeneous(true);

        // Left: BPM + Chart + Mini pills
        let left = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        left.set_hexpand(true);
        let bpm_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let lbl_bpm_big = gtk4::Label::new(Some("-- BPM"));
        lbl_bpm_big.add_css_class("card-value");
        lbl_bpm_big.set_xalign(0.0);
        lbl_bpm_big.set_hexpand(true);
        let pill_hr_state = StatusPill::new("--", "muted");
        bpm_row.append(&lbl_bpm_big);
        bpm_row.append(&pill_hr_state.label);
        left.append(&bpm_row);

        let hr_chart = HeartRateChart::new(80);
        hr_chart.area.set_content_height(110);
        hr_chart.area.set_vexpand(true);
        left.append(&hr_chart.area);

        let mini_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let pill_hmd = StatusPill::new("HMD --", "muted");
        let pill_cpu = StatusPill::new("CPU --", "muted");
        let pill_gpu = StatusPill::new("GPU --", "muted");
        mini_row.append(&pill_hmd.label);
        mini_row.append(&pill_cpu.label);
        mini_row.append(&pill_gpu.label);
        left.append(&mini_row);

        // Right: Chatbox preview
        let right = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        right.set_hexpand(true);
        let prev_hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let lbl_preview_title = gtk4::Label::new(None);
        lbl_preview_title.add_css_class("card-title");
        lbl_preview_title.set_xalign(0.0);
        lbl_preview_title.set_hexpand(true);
        let lbl_chars_pkts = gtk4::Label::new(None);
        lbl_chars_pkts.add_css_class("muted");
        prev_hdr.append(&lbl_preview_title);
        prev_hdr.append(&lbl_chars_pkts);
        right.append(&prev_hdr);

        let bubble = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        bubble.add_css_class("chat-preview");
        bubble.set_vexpand(true);
        let lbl_chat_bubble = gtk4::Label::new(Some("—"));
        lbl_chat_bubble.set_wrap(true);
        lbl_chat_bubble.set_justify(gtk4::Justification::Center);
        lbl_chat_bubble.set_vexpand(true);
        lbl_chat_bubble.set_valign(gtk4::Align::Center);
        bubble.append(&lbl_chat_bubble);
        right.append(&bubble);

        let btn_send_test = gtk4::Button::new();
        btn_send_test.add_css_class("vr-btn");
        btn_send_test.set_halign(gtk4::Align::Start);
        btn_send_test.set_valign(gtk4::Align::Center);
        right.append(&btn_send_test);

        let lbl_test_feedback = gtk4::Label::new(None);
        lbl_test_feedback.add_css_class("hint-text");
        lbl_test_feedback.set_xalign(0.0);
        lbl_test_feedback.set_wrap(true);
        lbl_test_feedback.set_visible(false);
        right.append(&lbl_test_feedback);

        let lbl_osc_hint = gtk4::Label::new(None);
        lbl_osc_hint.add_css_class("muted");
        lbl_osc_hint.set_xalign(0.0);
        lbl_osc_hint.set_wrap(true);
        right.append(&lbl_osc_hint);

        split.append(&left);
        split.append(&right);
        live_in.append(&split);
        body.append(&live_card);

        // 1. Heart Rate Sensor Card
        let (src_card, src_in) = make_card_box(10);
        let lbl_src_title = gtk4::Label::new(None);
        lbl_src_title.add_css_class("section-title");
        lbl_src_title.set_xalign(0.0);
        src_in.append(&lbl_src_title);

        let src_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let lbl_src_kind = gtk4::Label::new(None);
        let dd_source = gtk4::DropDown::from_strings(&[
            "Xiaomi Mi Band 7",
            "Bluetooth HR Strap",
            "Pulsoid / HTTP",
            "None",
        ]);
        dd_source.set_hexpand(true);
        src_row.append(&lbl_src_kind);
        src_row.append(&dd_source);
        src_in.append(&src_row);

        let lbl_src_hint = gtk4::Label::new(None);
        lbl_src_hint.add_css_class("muted");
        lbl_src_hint.set_xalign(0.0);
        lbl_src_hint.set_wrap(true);
        src_in.append(&lbl_src_hint);

        // BLE Panel
        let ble_panel = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        let creds_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let ed_mac = gtk4::Entry::new();
        ed_mac.set_hexpand(true);
        let ed_auth = gtk4::PasswordEntry::new();
        ed_auth.set_show_peek_icon(true);
        ed_auth.set_hexpand(true);
        creds_row.append(&ed_mac);
        creds_row.append(&ed_auth);
        ble_panel.append(&creds_row);

        let dd_found_ble = gtk4::DropDown::from_strings(&[]);
        dd_found_ble.set_visible(false);
        ble_panel.append(&dd_found_ble);

        let ble_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let btn_scan = gtk4::Button::new();
        btn_scan.add_css_class("primary-btn");
        btn_scan.set_valign(gtk4::Align::Center);
        let btn_test_hr = gtk4::Button::new();
        btn_test_hr.add_css_class("vr-btn");
        btn_test_hr.set_valign(gtk4::Align::Center);
        let btn_rssi = gtk4::Button::new();
        btn_rssi.add_css_class("vr-btn");
        btn_rssi.set_valign(gtk4::Align::Center);
        ble_btns.append(&btn_scan);
        ble_btns.append(&btn_test_hr);
        ble_btns.append(&btn_rssi);
        ble_panel.append(&ble_btns);

        let lbl_hr_feedback = gtk4::Label::new(None);
        lbl_hr_feedback.add_css_class("hint-text");
        lbl_hr_feedback.set_xalign(0.0);
        lbl_hr_feedback.set_wrap(true);
        lbl_hr_feedback.set_visible(false);
        ble_panel.append(&lbl_hr_feedback);
        src_in.append(&ble_panel);

        // Pulsoid panel
        let pulsoid_panel = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let ed_pulsoid = gtk4::PasswordEntry::new();
        ed_pulsoid.set_show_peek_icon(true);
        ed_pulsoid.set_hexpand(true);
        pulsoid_panel.append(&ed_pulsoid);
        src_in.append(&pulsoid_panel);
        body.append(&src_card);

        // 2. Chatbox Content Card
        let (cb_card, cb_in) = make_card_box(9);
        let lbl_cb_title = gtk4::Label::new(None);
        lbl_cb_title.add_css_class("section-title");
        lbl_cb_title.set_xalign(0.0);
        cb_in.append(&lbl_cb_title);

        let chk_enable_chatbox = ToggleRow::new("");
        cb_in.append(&chk_enable_chatbox.container);

        let checks_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 14);
        let chk_hr = gtk4::CheckButton::new();
        let chk_hmd = gtk4::CheckButton::new();
        let chk_cpu = gtk4::CheckButton::new();
        let chk_gpu = gtk4::CheckButton::new();
        checks_row.append(&chk_hr);
        checks_row.append(&chk_hmd);
        checks_row.append(&chk_cpu);
        checks_row.append(&chk_gpu);
        cb_in.append(&checks_row);

        let chk_compact = ToggleRow::new("");
        cb_in.append(&chk_compact.container);

        let ed_note = gtk4::Entry::new();
        ed_note.set_max_length(120);
        cb_in.append(&ed_note);
        body.append(&cb_card);

        // 3. Collapsed Advanced Section
        let adv_section = CollapsibleSection::new("", false);
        let (adv_card, adv_in) = make_card_box(9);
        let adv_grid = gtk4::Grid::new();
        adv_grid.set_row_spacing(8);
        adv_grid.set_column_spacing(12);

        let lbl_adv_host = gtk4::Label::new(None);
        lbl_adv_host.set_xalign(0.0);
        let ed_vrc_addr = gtk4::Entry::new();
        ed_vrc_addr.set_hexpand(true);
        let lbl_addr_error = gtk4::Label::new(None);
        lbl_addr_error.add_css_class("error-text");
        lbl_addr_error.set_xalign(0.0);
        lbl_addr_error.set_visible(false);

        let lbl_adv_http_port = gtk4::Label::new(None);
        lbl_adv_http_port.set_xalign(0.0);
        let spn_http_port = gtk4::SpinButton::with_range(1024.0, 65535.0, 1.0);
        spn_http_port.set_hexpand(true);

        let lbl_adv_interval = gtk4::Label::new(None);
        lbl_adv_interval.set_xalign(0.0);
        let spn_interval = gtk4::SpinButton::with_range(1.5, 60.0, 0.5);
        spn_interval.set_digits(1);
        spn_interval.set_hexpand(true);

        adv_grid.attach(&lbl_adv_host, 0, 0, 1, 1);
        adv_grid.attach(&ed_vrc_addr, 1, 0, 1, 1);
        adv_grid.attach(&lbl_addr_error, 1, 1, 1, 1);
        adv_grid.attach(&lbl_adv_http_port, 0, 2, 1, 1);
        adv_grid.attach(&spn_http_port, 1, 2, 1, 1);
        adv_grid.attach(&lbl_adv_interval, 0, 3, 1, 1);
        adv_grid.attach(&spn_interval, 1, 3, 1, 1);
        adv_in.append(&adv_grid);

        let chk_params = ToggleRow::new("");
        let chk_ble_debug = ToggleRow::new("");
        adv_in.append(&chk_params.container);
        adv_in.append(&chk_ble_debug.container);
        adv_section.body.append(&adv_card);
        body.append(&adv_section.container);

        let scroll = wrap_clamped_scroll(&body, 1120);

        let st = Rc::new(RefCell::new(OscState {
            lang: "ru".to_string(),
            syncing: false,
            last_snap: BridgeSnapshot::default(),
            last_sample_seq: 0,
            found_ble: Vec::new(),
            ble_paused_scan: false,
            ble_paused_test: false,
            ble_paused_rssi: false,
            rssi_win: None,
        }));

        let this = Self {
            root: scroll,
            cb,
            st,
            lbl_page_title,
            btn_toggle_osc,
            lbl_live_title,
            lbl_bpm_big,
            pill_hr_state,
            hr_chart,
            pill_hmd,
            pill_cpu,
            pill_gpu,
            lbl_preview_title,
            lbl_chars_pkts,
            lbl_chat_bubble,
            btn_send_test,
            lbl_test_feedback,
            lbl_osc_hint,
            lbl_src_title,
            lbl_src_kind,
            dd_source,
            lbl_src_hint,
            ble_panel,
            ed_mac,
            ed_auth,
            dd_found_ble,
            btn_scan,
            btn_test_hr,
            btn_rssi,
            lbl_hr_feedback,
            pulsoid_panel,
            ed_pulsoid,
            lbl_cb_title,
            chk_enable_chatbox,
            chk_hr,
            chk_hmd,
            chk_cpu,
            chk_gpu,
            chk_compact,
            ed_note,
            adv_section,
            lbl_adv_host,
            ed_vrc_addr,
            lbl_addr_error,
            lbl_adv_http_port,
            spn_http_port,
            lbl_adv_interval,
            spn_interval,
            chk_params,
            chk_ble_debug,
            scanning: Rc::new(Cell::new(false)),
            testing: Rc::new(Cell::new(false)),
        };

        this.wire_signals();
        this.load_from_config();
        this
    }

    fn wire_signals(&self) {
        let t = self.clone();
        self.btn_toggle_osc.connect_clicked(move |_| {
            let running = t.st.borrow().last_snap.running;
            (t.cb.on_toggle_osc)(!running);
        });

        let t = self.clone();
        self.btn_send_test
            .connect_clicked(move |_| t.on_send_test());

        let t = self.clone();
        self.dd_source
            .connect_selected_notify(move |_| t.on_source_changed());

        let t = self.clone();
        self.ed_mac.connect_changed(move |_| t.save_fields());

        let t = self.clone();
        self.ed_auth.connect_changed(move |_| t.save_fields());

        let t = self.clone();
        self.ed_pulsoid.connect_changed(move |_| t.save_fields());

        let t = self.clone();
        self.ed_vrc_addr.connect_changed(move |_| t.save_fields());

        let t = self.clone();
        self.ed_note.connect_changed(move |_| {
            t.refresh_offline_preview();
            t.save_fields();
        });

        let t = self.clone();
        self.dd_found_ble.connect_selected_notify(move |dd| {
            if t.st.borrow().syncing {
                return;
            }
            let idx = dd.selected() as usize;
            let addr = t.st.borrow().found_ble.get(idx).map(|d| d.addr.clone());
            if let Some(a) = addr {
                t.ed_mac.set_text(&a);
                t.save_fields();
            }
        });

        let t = self.clone();
        self.btn_scan.connect_clicked(move |_| t.on_scan());

        let t = self.clone();
        self.btn_test_hr.connect_clicked(move |_| t.on_test_hr());

        let t = self.clone();
        self.btn_rssi.connect_clicked(move |_| t.on_open_rssi());

        for chk in [&self.chk_hr, &self.chk_hmd, &self.chk_cpu, &self.chk_gpu] {
            let t = self.clone();
            chk.connect_toggled(move |_| t.save_fields());
        }

        for sw in [
            &self.chk_enable_chatbox.switch,
            &self.chk_compact.switch,
            &self.chk_params.switch,
            &self.chk_ble_debug.switch,
        ] {
            let t = self.clone();
            sw.connect_state_set(move |_, _| {
                if t.st.borrow().syncing {
                    return glib::Propagation::Proceed;
                }
                let t2 = t.clone();
                glib::idle_add_local_once(move || t2.save_fields());
                glib::Propagation::Proceed
            });
        }

        let t = self.clone();
        self.spn_http_port
            .connect_value_changed(move |_| t.save_fields());
        let t = self.clone();
        self.spn_interval
            .connect_value_changed(move |_| t.save_fields());
    }

    pub fn load_from_config(&self) {
        self.st.borrow_mut().syncing = true;
        let cfg = (self.cb.get_cfg)();
        let ui_src = if cfg.hr_source == "http" {
            "pulsoid"
        } else {
            cfg.hr_source.as_str()
        };
        let idx = SOURCE_KEYS.iter().position(|&k| k == ui_src).unwrap_or(0) as u32;
        self.dd_source.set_selected(idx);
        self.load_mac_for_source(ui_src, &cfg);
        self.ed_auth.set_text(&cfg.miband7_auth_key);
        self.ed_pulsoid.set_text(&cfg.pulsoid_token);

        self.chk_enable_chatbox.set_active(cfg.enable_chatbox);
        self.chk_hr.set_active(cfg.chatbox_show_hr);
        self.chk_hmd.set_active(cfg.chatbox_show_hmd);
        self.chk_cpu.set_active(cfg.chatbox_show_cpu);
        self.chk_gpu.set_active(cfg.chatbox_show_gpu);
        self.chk_compact.set_active(cfg.chatbox_compact);
        self.ed_note.set_text(&cfg.chatbox_custom_note);

        let host_fmt = if cfg.vrchat_host.contains(':') {
            format!("[{}]", cfg.vrchat_host)
        } else {
            cfg.vrchat_host.clone()
        };
        self.ed_vrc_addr
            .set_text(&format!("{host_fmt}:{}", cfg.vrchat_port));
        self.lbl_addr_error.set_visible(false);
        self.spn_http_port.set_value(cfg.http_port as f64);
        self.spn_interval.set_value(cfg.osc_interval_sec);
        self.chk_params.set_active(cfg.enable_params);
        self.chk_ble_debug.set_active(cfg.ble_debug);
        self.st.borrow_mut().syncing = false;

        self.update_source_visibility();
        self.refresh_offline_preview();
    }

    fn load_mac_for_source(&self, src: &str, cfg: &AppConfig) {
        if src == "miband7" {
            self.ed_mac.set_text(&cfg.miband7_mac);
        } else if src == "ble_hr" {
            self.ed_mac.set_text(&cfg.ble_hr_mac);
        }
    }

    pub fn retranslate(&self, lang: &str) {
        self.st.borrow_mut().lang = lang.to_string();
        self.lbl_page_title.set_text(&tr(lang, "hr.title"));
        self.lbl_live_title.set_text(&tr(lang, "hr.live_title"));
        self.lbl_preview_title
            .set_text(&tr(lang, "hr.chatbox_preview"));
        self.btn_send_test.set_label(&tr(lang, "hr.send_test"));
        self.lbl_osc_hint.set_text(&tr(lang, "hr.osc_hint"));
        self.lbl_src_title.set_text(&tr(lang, "hr.source_title"));
        self.lbl_src_kind.set_text(&tr(lang, "hr.source_lbl"));

        self.st.borrow_mut().syncing = true;
        let cur = self.dd_source.selected();
        set_dropdown_labels(
            &self.dd_source,
            &[
                tr(lang, "hr.src_miband7"),
                tr(lang, "hr.src_ble"),
                tr(lang, "hr.src_pulsoid"),
                tr(lang, "hr.src_none"),
            ],
            cur,
        );
        self.st.borrow_mut().syncing = false;

        self.ed_mac
            .set_placeholder_text(Some(&tr(lang, "hr.mac_ph")));
        self.ed_auth
            .set_placeholder_text(Some(&tr(lang, "hr.auth_ph")));
        self.ed_pulsoid
            .set_placeholder_text(Some(&tr(lang, "hr.pulsoid_ph")));
        self.btn_scan.set_label(&tr(
            lang,
            if self.scanning.get() {
                "hr.scanning"
            } else {
                "hr.find_btn"
            },
        ));
        self.btn_test_hr.set_label(&tr(
            lang,
            if self.testing.get() {
                "hr.testing"
            } else {
                "hr.test_btn"
            },
        ));
        self.btn_rssi.set_label(&tr(lang, "hr.rssi_btn"));

        self.lbl_cb_title.set_text(&tr(lang, "hr.chatbox_title"));
        self.chk_enable_chatbox
            .set_text(&tr(lang, "hr.enable_chatbox"));
        self.chk_hr.set_label(Some(&tr(lang, "hr.show_hr")));
        self.chk_hmd.set_label(Some(&tr(lang, "hr.show_hmd")));
        self.chk_cpu.set_label(Some(&tr(lang, "hr.show_cpu")));
        self.chk_gpu.set_label(Some(&tr(lang, "hr.show_gpu")));
        self.chk_compact.set_text(&tr(lang, "hr.compact"));
        self.ed_note
            .set_placeholder_text(Some(&tr(lang, "hr.note_ph")));

        self.adv_section.set_title(&tr(lang, "hr.adv_toggle"));
        self.lbl_adv_host.set_text(&tr(lang, "hr.adv_host"));
        self.lbl_adv_http_port
            .set_text(&tr(lang, "hr.adv_http_port"));
        self.lbl_adv_interval
            .set_text(&tr(lang, "hr.adv_interval"));
        self.chk_params.set_text(&tr(lang, "hr.adv_params"));
        self.chk_ble_debug.set_text(&tr(lang, "hr.adv_ble_debug"));
        self.hr_chart.set_waiting_text(&tr(lang, "hr.waiting_chart"));

        self.update_source_visibility();
        let snap = self.st.borrow().last_snap.clone();
        self.update_snapshot(&snap);
        if let Some(ref w) = self.st.borrow().rssi_win {
            w.set_language(lang);
        }
    }

    fn update_source_visibility(&self) {
        let src = SOURCE_KEYS
            .get(self.dd_source.selected() as usize)
            .copied()
            .unwrap_or("none");
        let lang = self.st.borrow().lang.clone();
        self.ble_panel
            .set_visible(src == "miband7" || src == "ble_hr");
        self.ed_auth.set_visible(src == "miband7");
        self.pulsoid_panel.set_visible(src == "pulsoid");
        let hint = match src {
            "miband7" => tr(&lang, "hr.miband_hint"),
            "ble_hr" => tr(&lang, "hr.ble_hint"),
            "pulsoid" => tr(&lang, "hr.pulsoid_hint"),
            _ => String::new(),
        };
        self.lbl_src_hint.set_text(&hint);
        self.lbl_src_hint.set_visible(!hint.is_empty());
    }

    fn on_source_changed(&self) {
        if self.st.borrow().syncing {
            return;
        }
        let src = SOURCE_KEYS
            .get(self.dd_source.selected() as usize)
            .copied()
            .unwrap_or("none");
        let cfg = (self.cb.get_cfg)();
        self.st.borrow_mut().syncing = true;
        self.load_mac_for_source(src, &cfg);
        self.update_source_visibility();
        self.st.borrow_mut().syncing = false;
        self.save_fields();
    }

    fn save_fields(&self) {
        if self.st.borrow().syncing {
            return;
        }
        let mut cfg = (self.cb.get_cfg)();
        let lang = self.st.borrow().lang.clone();
        let src = SOURCE_KEYS
            .get(self.dd_source.selected() as usize)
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
        let need_key_msg = tr(&lang, "hr.test_need_key");
        if !raw_auth.is_empty() && norm_auth.len() != 32 {
            self.lbl_hr_feedback.remove_css_class("hint-text");
            self.lbl_hr_feedback.add_css_class("error-text");
            self.lbl_hr_feedback.set_text(&need_key_msg);
            self.lbl_hr_feedback.set_visible(true);
        } else {
            cfg.miband7_auth_key = norm_auth;
            if self.lbl_hr_feedback.text() == need_key_msg {
                self.lbl_hr_feedback.set_visible(false);
            }
        }

        cfg.pulsoid_token = self.ed_pulsoid.text().trim().to_string();
        cfg.enable_chatbox = self.chk_enable_chatbox.is_active();
        cfg.chatbox_show_hr = self.chk_hr.is_active();
        cfg.chatbox_show_hmd = self.chk_hmd.is_active();
        cfg.chatbox_show_cpu = self.chk_cpu.is_active();
        cfg.chatbox_show_gpu = self.chk_gpu.is_active();
        cfg.chatbox_compact = self.chk_compact.is_active();
        cfg.chatbox_custom_note = self.ed_note.text().trim().to_string();

        match parse_host_port(self.ed_vrc_addr.text().as_str(), 9000) {
            Ok((host, port)) => {
                cfg.vrchat_host = host;
                cfg.vrchat_port = port;
                self.lbl_addr_error.set_visible(false);
            }
            Err(_) => {
                self.lbl_addr_error
                    .set_text(&tr(&lang, "hr.adv_host_invalid"));
                self.lbl_addr_error.set_visible(true);
            }
        }

        cfg.http_port = self.spn_http_port.value_as_int().clamp(1024, 65535) as u16;
        cfg.osc_interval_sec = self.spn_interval.value().clamp(1.5, 60.0);
        cfg.enable_params = self.chk_params.is_active();
        cfg.ble_debug = self.chk_ble_debug.is_active();

        (self.cb.save_cfg)(cfg);
        self.refresh_offline_preview();
        (self.cb.on_config_changed)();
    }

    fn refresh_offline_preview(&self) {
        let (running, has_preview, pkts, lang) = {
            let s = self.st.borrow();
            (
                s.last_snap.running,
                !s.last_snap.chatbox_preview.is_empty(),
                s.last_snap.packets_sent,
                s.lang.clone(),
            )
        };
        if running && has_preview {
            return;
        }
        let src = SOURCE_KEYS
            .get(self.dd_source.selected() as usize)
            .copied()
            .unwrap_or("none");
        let sample = SystemTelemetry {
            cpu_pct: Some(24),
            cpu_temp_c: Some(61),
            cpu_power_w: Some(52.0),
            gpu_pct: Some(41),
            gpu_temp_c: Some(64),
            gpu_power_w: Some(115.0),
            gpu_vendor: "nvidia".into(),
            hmd_battery_pct: Some(85),
            hmd_charging: false,
        };
        let note = self.ed_note.text().trim().to_string();
        let preview = format_vrchat_chatbox(
            if src != "none" { Some(74) } else { None },
            Some(&sample),
            ChatboxFormatOptions {
                show_hr: src != "none" && self.chk_hr.is_active(),
                show_hmd: self.chk_hmd.is_active(),
                show_cpu: self.chk_cpu.is_active(),
                show_gpu: self.chk_gpu.is_active(),
                custom_note: &note,
                compact: self.chk_compact.is_active(),
            },
        );
        self.lbl_chat_bubble
            .set_text(if preview.is_empty() { "—" } else { &preview });
        self.lbl_chars_pkts.set_text(&tr_fmt(
            &lang,
            "hr.chars_pkts",
            &[
                ("n", &preview.chars().count().to_string()),
                ("pkts", &pkts.to_string()),
            ],
        ));
    }

    pub fn update_snapshot(&self, snap: &BridgeSnapshot) {
        let (lang, should_push_bpm) = {
            let mut s = self.st.borrow_mut();
            s.last_snap = snap.clone();
            let push = if snap.bpm > 0 && snap.sample_seq > s.last_sample_seq {
                s.last_sample_seq = snap.sample_seq;
                true
            } else {
                false
            };
            (s.lang.clone(), push)
        };

        self.btn_toggle_osc.set_label(&tr(
            &lang,
            if snap.running {
                "hr.osc_stop"
            } else {
                "hr.osc_start"
            },
        ));

        if snap.bpm > 0 {
            self.lbl_bpm_big.set_text(&format!("{} BPM", snap.bpm));
            self.pill_hr_state
                .set_state("ok", Some(&tr(&lang, "hr.st_ok")));
            if should_push_bpm {
                self.hr_chart.push(snap.bpm);
            }
        } else {
            self.lbl_bpm_big.set_text("-- BPM");
            let no_sensor = snap.source == "none" || (self.cb.get_cfg)().hr_source == "none";
            let st_text = if snap.running && !no_sensor && !snap.hr_status.is_empty() {
                tr_hr_status(&lang, &snap.hr_status)
            } else {
                "--".to_string()
            };
            let is_err = matches!(
                snap.hr_status.as_str(),
                "invalid_auth_key" | "bluez_pair" | "ble_locked"
            );
            let pill_st = if !snap.running || no_sensor {
                "muted"
            } else if is_err {
                "error"
            } else {
                "warn"
            };
            self.pill_hr_state.set_state(pill_st, Some(&st_text));
        }

        let hmd = snap
            .telemetry
            .as_ref()
            .and_then(|t| t.hmd_battery_pct);
        let cpu = snap.telemetry.as_ref().and_then(|t| t.cpu_pct);
        let gpu = snap.telemetry.as_ref().and_then(|t| t.gpu_pct);

        if let Some(h) = hmd {
            self.pill_hmd
                .set_state(if h > 20 { "ok" } else { "warn" }, Some(&format!("HMD {h}%")));
        } else {
            self.pill_hmd.set_state("muted", Some("HMD --"));
        }
        self.pill_cpu.set_state(
            if snap.running && cpu.is_some() {
                "info"
            } else {
                "muted"
            },
            Some(&cpu.map(|v| format!("CPU {v}%")).unwrap_or_else(|| "CPU --".into())),
        );
        self.pill_gpu.set_state(
            if snap.running && gpu.is_some() {
                "info"
            } else {
                "muted"
            },
            Some(&gpu.map(|v| format!("GPU {v}%")).unwrap_or_else(|| "GPU --".into())),
        );

        if snap.running && !snap.chatbox_preview.is_empty() {
            self.lbl_chat_bubble.set_text(&snap.chatbox_preview);
            self.lbl_chars_pkts.set_text(&tr_fmt(
                &lang,
                "hr.chars_pkts",
                &[
                    ("n", &snap.chatbox_preview.chars().count().to_string()),
                    ("pkts", &snap.packets_sent.to_string()),
                ],
            ));
        } else {
            self.refresh_offline_preview();
        }
    }

    fn on_send_test(&self) {
        self.save_fields();
        let lang = self.st.borrow().lang.clone();
        let (ok, msg) = if let Some(eng) = (self.cb.get_engine)() {
            eng.send_test_message("VR Deck OSC test")
        } else {
            let cfg = (self.cb.get_cfg)();
            let log = self.cb.append_log.clone();
            send_osc_test(&cfg, "VR Deck OSC test", Some(&|m| log(m.to_string())))
        };
        self.lbl_test_feedback.remove_css_class("hint-text");
        self.lbl_test_feedback.remove_css_class("error-text");
        if ok {
            self.lbl_test_feedback.add_css_class("hint-text");
            self.lbl_test_feedback.set_text(&tr(&lang, "hr.test_ok"));
        } else {
            self.lbl_test_feedback.add_css_class("error-text");
            self.lbl_test_feedback
                .set_text(&tr_fmt(&lang, "hr.test_fail", &[("err", &msg)]));
        }
        self.lbl_test_feedback.set_visible(true);
        let lbl = self.lbl_test_feedback.clone();
        glib::timeout_add_local_once(Duration::from_secs(5), move || {
            lbl.set_visible(false);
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
        self.lbl_hr_feedback.set_visible(false);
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
                        this.lbl_hr_feedback.set_text(&err);
                        this.lbl_hr_feedback.set_visible(true);
                    }
                    Ok(devices) => {
                        if devices.is_empty() {
                            this.lbl_hr_feedback.set_text(&tr(&lang, "hr.no_devices"));
                            this.lbl_hr_feedback.set_visible(true);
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
                        let first_addr = devices[0].addr.clone();
                        this.st.borrow_mut().syncing = true;
                        this.st.borrow_mut().found_ble = devices;
                        set_dropdown_labels(&this.dd_found_ble, &labels, 0);
                        this.st.borrow_mut().syncing = false;
                        this.dd_found_ble.set_visible(true);
                        this.ed_mac.set_text(&first_addr);
                        this.save_fields();
                    }
                }
            },
        );
    }

    fn on_test_hr(&self) {
        if self.testing.get() {
            return;
        }
        self.save_fields();
        let lang = self.st.borrow().lang.clone();
        let src = SOURCE_KEYS
            .get(self.dd_source.selected() as usize)
            .copied()
            .unwrap_or("none")
            .to_string();
        let auth_raw = self.ed_auth.text().trim().to_string();
        if src == "miband7" && normalize_hex_key(&auth_raw).len() != 32 {
            self.lbl_hr_feedback.set_text(&tr(&lang, "hr.test_need_key"));
            self.lbl_hr_feedback.set_visible(true);
            return;
        }

        self.testing.set(true);
        self.btn_test_hr.set_sensitive(false);
        self.btn_test_hr.set_label(&tr(&lang, "hr.testing"));
        self.lbl_hr_feedback.remove_css_class("error-text");
        self.lbl_hr_feedback.add_css_class("hint-text");
        self.lbl_hr_feedback.set_text(&tr(&lang, "hr.test_wait"));
        self.lbl_hr_feedback.set_visible(true);

        if !self.st.borrow().ble_paused_test {
            self.st.borrow_mut().ble_paused_test = true;
            (self.cb.on_pause_osc_for_ble)(true);
        }

        let mac = self.ed_mac.text().trim().to_string();
        enum Ev {
            Progress(String),
            Done(bool, String),
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Ev>();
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
                            let _ = tx_p.send(Ev::Progress(s));
                        })),
                    ))
                }
                Err(e) => (false, e.to_string()),
            };
            let _ = tx.send(Ev::Done(ok, msg));
        });

        let this = self.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    Ev::Progress(m) => this.lbl_hr_feedback.set_text(&m),
                    Ev::Done(ok, msg) => {
                        this.testing.set(false);
                        if this.st.borrow().ble_paused_test {
                            this.st.borrow_mut().ble_paused_test = false;
                            (this.cb.on_pause_osc_for_ble)(false);
                        }
                        let lang = this.st.borrow().lang.clone();
                        this.btn_test_hr.set_sensitive(true);
                        this.btn_test_hr.set_label(&tr(&lang, "hr.test_btn"));
                        let disp = if msg == "__TIMEOUT__" {
                            tr(&lang, "hr.test_timeout")
                        } else {
                            msg
                        };
                        this.lbl_hr_feedback.set_text(&disp);
                        this.lbl_hr_feedback.set_visible(true);
                        (this.cb.append_log)(format!(
                            "HR test ({}): {disp}",
                            if ok { "OK" } else { "FAIL" }
                        ));
                        break;
                    }
                }
            }
        });
    }

    fn on_open_rssi(&self) {
        let mac = self.ed_mac.text().trim().to_string();
        let lang = self.st.borrow().lang.clone();
        let existing = self.st.borrow().rssi_win.clone();
        if let Some(w) = existing {
            w.set_language(&lang);
            if !mac.is_empty() {
                w.set_mac(&mac);
            }
            w.present();
            return;
        }

        let parent = (self.cb.get_parent_window)();
        let this = self.clone();
        let w = RssiMonitorWindow::new(
            None,
            parent.as_ref(),
            &mac,
            &lang,
            Some(Box::new(move |active| {
                let mut st = this.st.borrow_mut();
                if active && !st.ble_paused_rssi {
                    st.ble_paused_rssi = true;
                    drop(st);
                    (this.cb.on_pause_osc_for_ble)(true);
                } else if !active && st.ble_paused_rssi {
                    st.ble_paused_rssi = false;
                    drop(st);
                    (this.cb.on_pause_osc_for_ble)(false);
                }
            })),
        );
        self.st.borrow_mut().rssi_win = Some(w.clone());
        w.present();
    }

    pub fn shutdown(&self) {
        if let Some(w) = self.st.borrow_mut().rssi_win.take() {
            w.shutdown();
            w.window.close();
        }
    }
}
