//! YAAS-style VR Headset status panel, 1-click USB→Wi-Fi ADB setup & OBS screen+audio mirror (scrcpy).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;
use vr_deck_core::config::AppConfig;
use vr_deck_core::headset::{
    connect_wifi_adb, enable_wireless_adb, install_scrcpy, probe_headset, HeadsetInfo,
    MirrorController,
};
use vr_deck_core::i18n::{tr, tr_fmt};

use super::headset_art::HeadsetArtWidget;
use super::icons::set_image_svg;
use super::theme::theme_tokens;
use super::widgets::{
    make_card_box, make_icon_button, set_dropdown_labels, spawn_bg, wrap_clamped_scroll,
    StatusPill, ToggleRow,
};

const CROP_KEYS: [&str; 3] = ["widescreen", "square", "full"];
const EYE_KEYS: [&str; 2] = ["left", "right"];
const FPS_VALUES: [u16; 4] = [60, 72, 90, 120];
const BITRATE_VALUES: [u16; 4] = [8, 16, 24, 32];
const CODEC_KEYS: [&str; 2] = ["h265", "h264"];

#[derive(Clone)]
pub struct HeadsetCallbacks {
    pub get_cfg: Rc<dyn Fn() -> AppConfig>,
    pub save_cfg: Rc<dyn Fn(AppConfig)>,
    pub append_log: Rc<dyn Fn(String)>,
    pub is_wivrn_connected: Rc<dyn Fn() -> bool>,
    pub on_headset_info: Rc<dyn Fn(HeadsetInfo)>,
}

struct HeadsetState {
    lang: String,
    syncing: bool,
    info: HeadsetInfo,
    tried_initial_reconnect: bool,
    alive: bool,
}

#[derive(Clone)]
pub struct HeadsetMirrorTab {
    pub root: gtk4::ScrolledWindow,
    cb: HeadsetCallbacks,
    st: Rc<RefCell<HeadsetState>>,
    mirror: Arc<MirrorController>,
    lbl_title: gtk4::Label,
    lbl_sub: gtk4::Label,
    btn_refresh: gtk4::Button,
    img_refresh: gtk4::Image,
    lbl_refresh: gtk4::Label,
    scrcpy_banner: gtk4::Box,
    lbl_scrcpy_warn: gtk4::Label,
    btn_install_scrcpy: gtk4::Button,
    art: HeadsetArtWidget,
    lbl_model: gtk4::Label,
    pill_conn: StatusPill,
    lbl_specs: gtk4::Label,
    lbl_bat_title: gtk4::Label,
    lbl_bat_val: gtk4::Label,
    bar_battery: gtk4::ProgressBar,
    lbl_sto_title: gtk4::Label,
    lbl_sto_val: gtk4::Label,
    bar_storage: gtk4::ProgressBar,
    btn_mirror: gtk4::Button,
    img_mirror: gtk4::Image,
    lbl_mirror: gtk4::Label,
    btn_usb_to_wifi: gtk4::Button,
    img_wifi: gtk4::Image,
    lbl_wifi_btn: gtk4::Label,
    lbl_status_msg: gtk4::Label,
    lbl_wifi_title: gtk4::Label,
    ed_wifi_ip: gtk4::Entry,
    btn_wifi_connect: gtk4::Button,
    lbl_wifi_hint: gtk4::Label,
    lbl_mir_title: gtk4::Label,
    lbl_crop: gtk4::Label,
    dd_crop: gtk4::DropDown,
    lbl_eye: gtk4::Label,
    dd_eye: gtk4::DropDown,
    lbl_fps: gtk4::Label,
    dd_fps: gtk4::DropDown,
    lbl_bitrate: gtk4::Label,
    dd_bitrate: gtk4::DropDown,
    lbl_codec: gtk4::Label,
    dd_codec: gtk4::DropDown,
    lbl_angle: gtk4::Label,
    spn_angle: gtk4::SpinButton,
    chk_audio: ToggleRow,
    chk_no_ctrl: ToggleRow,
    lbl_obs_tip: gtk4::Label,
    probing: Rc<Cell<bool>>,
    acting: Rc<Cell<bool>>,
    installing: Rc<Cell<bool>>,
}

impl HeadsetMirrorTab {
    pub fn new(cb: HeadsetCallbacks) -> Self {
        let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let cb_log = cb.append_log.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Some(m) = log_rx.recv().await {
                cb_log(m);
            }
        });
        let mirror = Arc::new(MirrorController::new(Some(Arc::new(move |m| {
            let _ = log_tx.send(m);
        }))));

        let body = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
        body.add_css_class("scroll-body");
        body.set_margin_start(20);
        body.set_margin_end(20);
        body.set_margin_top(18);
        body.set_margin_bottom(22);

        let t = theme_tokens();

        // Header
        let hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        let hdr_text = gtk4::Box::new(gtk4::Orientation::Vertical, 3);
        hdr_text.set_hexpand(true);
        let lbl_title = gtk4::Label::new(None);
        lbl_title.add_css_class("page-title");
        lbl_title.set_xalign(0.0);
        let lbl_sub = gtk4::Label::new(None);
        lbl_sub.add_css_class("muted");
        lbl_sub.set_xalign(0.0);
        lbl_sub.set_wrap(true);
        hdr_text.append(&lbl_title);
        hdr_text.append(&lbl_sub);

        let (btn_refresh, img_refresh, lbl_refresh) =
            make_icon_button("refresh", "Refresh", t.text_sec, 14);
        btn_refresh.add_css_class("vr-btn");
        btn_refresh.set_valign(gtk4::Align::Center);
        hdr.append(&hdr_text);
        hdr.append(&btn_refresh);
        body.append(&hdr);

        // Missing scrcpy banner
        let scrcpy_banner = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        scrcpy_banner.add_css_class("warn-banner");
        scrcpy_banner.set_visible(false);
        let lbl_scrcpy_warn = gtk4::Label::new(None);
        lbl_scrcpy_warn.set_xalign(0.0);
        lbl_scrcpy_warn.set_wrap(true);
        lbl_scrcpy_warn.set_hexpand(true);
        let btn_install_scrcpy = gtk4::Button::new();
        btn_install_scrcpy.add_css_class("primary-btn");
        btn_install_scrcpy.set_valign(gtk4::Align::Center);
        scrcpy_banner.append(&lbl_scrcpy_warn);
        scrcpy_banner.append(&btn_install_scrcpy);
        body.append(&scrcpy_banner);

        // YAAS Hero Card
        let hero = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        hero.add_css_class("vr-hero-card");
        let hero_in = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        hero_in.set_margin_start(16);
        hero_in.set_margin_end(16);
        hero_in.set_margin_top(14);
        hero_in.set_margin_bottom(14);

        let hero_top = gtk4::Box::new(gtk4::Orientation::Horizontal, 16);
        let art = HeadsetArtWidget::new("generic", false);
        hero_top.append(&art.area);

        let info_col = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        info_col.set_hexpand(true);
        let name_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let lbl_model = gtk4::Label::new(Some("VR Headset"));
        lbl_model.add_css_class("card-value");
        lbl_model.set_xalign(0.0);
        let pill_conn = StatusPill::new("--", "muted");
        name_row.append(&lbl_model);
        name_row.append(&pill_conn.label);
        info_col.append(&name_row);

        let lbl_specs = gtk4::Label::new(None);
        lbl_specs.add_css_class("muted");
        lbl_specs.set_xalign(0.0);
        lbl_specs.set_wrap(true);
        info_col.append(&lbl_specs);

        // Battery
        let bat_hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let lbl_bat_title = gtk4::Label::new(None);
        lbl_bat_title.add_css_class("card-title");
        lbl_bat_title.set_xalign(0.0);
        lbl_bat_title.set_hexpand(true);
        let lbl_bat_val = gtk4::Label::new(Some("--%"));
        bat_hdr.append(&lbl_bat_title);
        bat_hdr.append(&lbl_bat_val);
        let bar_battery = gtk4::ProgressBar::new();
        info_col.append(&bat_hdr);
        info_col.append(&bar_battery);

        // Storage
        let sto_hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let lbl_sto_title = gtk4::Label::new(None);
        lbl_sto_title.add_css_class("card-title");
        lbl_sto_title.set_xalign(0.0);
        lbl_sto_title.set_hexpand(true);
        let lbl_sto_val = gtk4::Label::new(Some("--"));
        lbl_sto_val.add_css_class("secondary");
        sto_hdr.append(&lbl_sto_title);
        sto_hdr.append(&lbl_sto_val);
        let bar_storage = gtk4::ProgressBar::new();
        info_col.append(&sto_hdr);
        info_col.append(&bar_storage);

        hero_top.append(&info_col);
        hero_in.append(&hero_top);

        // Primary action buttons
        let act_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        act_row.set_homogeneous(true);
        let (btn_mirror, img_mirror, lbl_mirror) =
            make_icon_button("cast", "Start Mirror", t.accent_text, 15);
        btn_mirror.add_css_class("hero-btn");
        btn_mirror.set_valign(gtk4::Align::Center);
        let (btn_usb_to_wifi, img_wifi, lbl_wifi_btn) =
            make_icon_button("wifi", "USB -> Wi-Fi ADB", t.text_sec, 14);
        btn_usb_to_wifi.add_css_class("vr-btn");
        btn_usb_to_wifi.set_valign(gtk4::Align::Center);
        act_row.append(&btn_mirror);
        act_row.append(&btn_usb_to_wifi);
        hero_in.append(&act_row);

        let lbl_status_msg = gtk4::Label::new(None);
        lbl_status_msg.add_css_class("hint-text");
        lbl_status_msg.set_xalign(0.0);
        lbl_status_msg.set_wrap(true);
        lbl_status_msg.set_visible(false);
        hero_in.append(&lbl_status_msg);

        hero.append(&hero_in);
        body.append(&hero);

        // Wireless ADB Quick Connect Card
        let (wifi_card, wc_in) = make_card_box(8);
        let lbl_wifi_title = gtk4::Label::new(None);
        lbl_wifi_title.add_css_class("section-title");
        lbl_wifi_title.set_xalign(0.0);
        wc_in.append(&lbl_wifi_title);

        let wifi_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let ed_wifi_ip = gtk4::Entry::new();
        ed_wifi_ip.set_hexpand(true);
        let btn_wifi_connect = gtk4::Button::new();
        btn_wifi_connect.add_css_class("vr-btn");
        wifi_row.append(&ed_wifi_ip);
        wifi_row.append(&btn_wifi_connect);
        wc_in.append(&wifi_row);

        let lbl_wifi_hint = gtk4::Label::new(None);
        lbl_wifi_hint.add_css_class("muted");
        lbl_wifi_hint.set_xalign(0.0);
        lbl_wifi_hint.set_wrap(true);
        wc_in.append(&lbl_wifi_hint);
        body.append(&wifi_card);

        // OBS Mirror & Audio Settings Card
        let (mir_card, mc_in) = make_card_box(10);
        let lbl_mir_title = gtk4::Label::new(None);
        lbl_mir_title.add_css_class("section-title");
        lbl_mir_title.set_xalign(0.0);
        mc_in.append(&lbl_mir_title);

        let mir_grid = gtk4::Grid::new();
        mir_grid.set_row_spacing(8);
        mir_grid.set_column_spacing(12);

        let lbl_crop = gtk4::Label::new(None);
        lbl_crop.set_xalign(0.0);
        let dd_crop = gtk4::DropDown::from_strings(&["16:9", "1:1", "Full"]);
        dd_crop.set_hexpand(true);

        let lbl_eye = gtk4::Label::new(None);
        lbl_eye.set_xalign(0.0);
        let dd_eye = gtk4::DropDown::from_strings(&["Left", "Right"]);
        dd_eye.set_hexpand(true);

        let lbl_fps = gtk4::Label::new(None);
        lbl_fps.set_xalign(0.0);
        let dd_fps = gtk4::DropDown::from_strings(&["60 FPS", "72 FPS", "90 FPS", "120 FPS"]);
        dd_fps.set_hexpand(true);

        let lbl_bitrate = gtk4::Label::new(None);
        lbl_bitrate.set_xalign(0.0);
        let dd_bitrate =
            gtk4::DropDown::from_strings(&["8 Mbps", "16 Mbps", "24 Mbps", "32 Mbps"]);
        dd_bitrate.set_hexpand(true);

        let lbl_codec = gtk4::Label::new(None);
        lbl_codec.set_xalign(0.0);
        let dd_codec = gtk4::DropDown::from_strings(&["H.265 (HEVC)", "H.264 (AVC)"]);
        dd_codec.set_hexpand(true);

        let lbl_angle = gtk4::Label::new(None);
        lbl_angle.set_xalign(0.0);
        let spn_angle = gtk4::SpinButton::with_range(-30.0, 30.0, 1.0);
        spn_angle.set_hexpand(true);

        mir_grid.attach(&lbl_crop, 0, 0, 1, 1);
        mir_grid.attach(&dd_crop, 1, 0, 1, 1);
        mir_grid.attach(&lbl_eye, 2, 0, 1, 1);
        mir_grid.attach(&dd_eye, 3, 0, 1, 1);
        mir_grid.attach(&lbl_fps, 0, 1, 1, 1);
        mir_grid.attach(&dd_fps, 1, 1, 1, 1);
        mir_grid.attach(&lbl_bitrate, 2, 1, 1, 1);
        mir_grid.attach(&dd_bitrate, 3, 1, 1, 1);
        mir_grid.attach(&lbl_codec, 0, 2, 1, 1);
        mir_grid.attach(&dd_codec, 1, 2, 1, 1);
        mir_grid.attach(&lbl_angle, 2, 2, 1, 1);
        mir_grid.attach(&spn_angle, 3, 2, 1, 1);
        mc_in.append(&mir_grid);

        let chk_audio = ToggleRow::new("");
        let chk_no_ctrl = ToggleRow::new("");
        mc_in.append(&chk_audio.container);
        mc_in.append(&chk_no_ctrl.container);

        let lbl_obs_tip = gtk4::Label::new(None);
        lbl_obs_tip.add_css_class("muted");
        lbl_obs_tip.set_xalign(0.0);
        lbl_obs_tip.set_wrap(true);
        mc_in.append(&lbl_obs_tip);
        body.append(&mir_card);

        let scroll = wrap_clamped_scroll(&body, 1120);

        let st = Rc::new(RefCell::new(HeadsetState {
            lang: "ru".to_string(),
            syncing: false,
            info: HeadsetInfo::default(),
            tried_initial_reconnect: false,
            alive: true,
        }));

        let this = Self {
            root: scroll,
            cb,
            st,
            mirror,
            lbl_title,
            lbl_sub,
            btn_refresh,
            img_refresh,
            lbl_refresh,
            scrcpy_banner,
            lbl_scrcpy_warn,
            btn_install_scrcpy,
            art,
            lbl_model,
            pill_conn,
            lbl_specs,
            lbl_bat_title,
            lbl_bat_val,
            bar_battery,
            lbl_sto_title,
            lbl_sto_val,
            bar_storage,
            btn_mirror,
            img_mirror,
            lbl_mirror,
            btn_usb_to_wifi,
            img_wifi,
            lbl_wifi_btn,
            lbl_status_msg,
            lbl_wifi_title,
            ed_wifi_ip,
            btn_wifi_connect,
            lbl_wifi_hint,
            lbl_mir_title,
            lbl_crop,
            dd_crop,
            lbl_eye,
            dd_eye,
            lbl_fps,
            dd_fps,
            lbl_bitrate,
            dd_bitrate,
            lbl_codec,
            dd_codec,
            lbl_angle,
            spn_angle,
            chk_audio,
            chk_no_ctrl,
            lbl_obs_tip,
            probing: Rc::new(Cell::new(false)),
            acting: Rc::new(Cell::new(false)),
            installing: Rc::new(Cell::new(false)),
        };

        this.wire_signals();
        this.load_from_config();
        this.start_timers();
        this
    }

    fn wire_signals(&self) {
        let t = self.clone();
        self.btn_refresh
            .connect_clicked(move |_| t.refresh_headset(true));

        let t = self.clone();
        self.btn_install_scrcpy
            .connect_clicked(move |_| t.on_install_scrcpy());

        let t = self.clone();
        self.btn_mirror
            .connect_clicked(move |_| t.on_toggle_mirror());

        let t = self.clone();
        self.btn_usb_to_wifi
            .connect_clicked(move |_| t.on_enable_wifi_adb());

        let t = self.clone();
        self.btn_wifi_connect
            .connect_clicked(move |_| t.on_connect_wifi());

        let t = self.clone();
        self.ed_wifi_ip.connect_activate(move |_| {
            t.save_fields();
            t.on_connect_wifi();
        });

        for dd in [
            &self.dd_crop,
            &self.dd_eye,
            &self.dd_fps,
            &self.dd_bitrate,
            &self.dd_codec,
        ] {
            let t = self.clone();
            dd.connect_selected_notify(move |_| t.save_fields());
        }

        let t = self.clone();
        self.spn_angle
            .connect_value_changed(move |_| t.save_fields());

        for sw in [&self.chk_audio.switch, &self.chk_no_ctrl.switch] {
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
    }

    fn start_timers(&self) {
        let t1 = self.clone();
        glib::timeout_add_local(Duration::from_millis(1200), move || {
            if !t1.st.borrow().alive {
                return glib::ControlFlow::Break;
            }
            t1.sync_mirror_button();
            glib::ControlFlow::Continue
        });

        let t2 = self.clone();
        glib::timeout_add_local(Duration::from_millis(2600), move || {
            if !t2.st.borrow().alive {
                return glib::ControlFlow::Break;
            }
            if t2.root.is_mapped() && !t2.acting.get() {
                t2.refresh_headset(false);
            }
            glib::ControlFlow::Continue
        });
    }

    pub fn on_shown(&self) {
        let auto_rec = {
            let mut s = self.st.borrow_mut();
            let r = !s.tried_initial_reconnect;
            s.tried_initial_reconnect = true;
            r
        };
        self.refresh_headset(auto_rec);
    }

    pub fn load_from_config(&self) {
        self.st.borrow_mut().syncing = true;
        let cfg = (self.cb.get_cfg)();
        self.ed_wifi_ip.set_text(&cfg.headset_wifi_ip);
        self.dd_crop.set_selected(
            CROP_KEYS
                .iter()
                .position(|&k| k == cfg.mirror_crop)
                .unwrap_or(0) as u32,
        );
        self.dd_eye.set_selected(
            EYE_KEYS
                .iter()
                .position(|&k| k == cfg.mirror_eye)
                .unwrap_or(0) as u32,
        );
        self.dd_fps.set_selected(
            FPS_VALUES
                .iter()
                .position(|&v| v == cfg.mirror_fps)
                .unwrap_or(0) as u32,
        );
        self.dd_bitrate.set_selected(
            BITRATE_VALUES
                .iter()
                .position(|&v| v == cfg.mirror_bitrate_mbps)
                .unwrap_or(1) as u32,
        );
        self.dd_codec.set_selected(
            CODEC_KEYS
                .iter()
                .position(|&k| k == cfg.mirror_codec)
                .unwrap_or(0) as u32,
        );
        self.spn_angle.set_value(cfg.mirror_angle as f64);
        self.chk_audio.set_active(cfg.mirror_audio);
        self.chk_no_ctrl.set_active(cfg.mirror_no_control);
        self.st.borrow_mut().syncing = false;
    }

    pub fn refresh_theme(&self) {
        let t = theme_tokens();
        set_image_svg(&self.img_refresh, "refresh", t.text_sec, 14);
        self.sync_wifi_button();
        self.sync_mirror_button();
        self.art.queue_draw();
    }

    pub fn retranslate(&self, lang: &str) {
        self.st.borrow_mut().lang = lang.to_string();
        self.lbl_title.set_text(&tr(lang, "hmd.title"));
        self.lbl_sub.set_text(&tr(lang, "hmd.sub"));
        self.lbl_refresh.set_text(&tr(lang, "hmd.refresh"));
        self.lbl_scrcpy_warn
            .set_text(&tr(lang, "hmd.scrcpy_missing"));
        self.btn_install_scrcpy
            .set_label(&tr(lang, "hmd.install_scrcpy"));

        self.lbl_bat_title.set_text(&tr(lang, "hmd.battery"));
        self.lbl_sto_title.set_text(&tr(lang, "hmd.storage"));
        self.lbl_wifi_btn.set_text(&tr(lang, "hmd.usb_to_wifi"));

        self.lbl_wifi_title.set_text(&tr(lang, "hmd.wifi_title"));
        self.ed_wifi_ip
            .set_placeholder_text(Some(&tr(lang, "hmd.wifi_ip_ph")));
        self.btn_wifi_connect
            .set_label(&tr(lang, "hmd.wifi_connect"));
        self.lbl_wifi_hint.set_text(&tr(lang, "hmd.wifi_hint"));

        self.lbl_mir_title.set_text(&tr(lang, "hmd.mirror_title"));
        self.lbl_crop.set_text(&tr(lang, "hmd.crop"));
        self.lbl_eye.set_text(&tr(lang, "hmd.eye"));
        self.lbl_fps.set_text(&tr(lang, "hmd.fps"));
        self.lbl_bitrate.set_text(&tr(lang, "hmd.bitrate"));
        self.lbl_codec.set_text(&tr(lang, "hmd.codec"));
        self.lbl_angle.set_text(&tr(lang, "hmd.angle"));
        self.chk_audio.set_text(&tr(lang, "hmd.audio"));
        self.chk_no_ctrl.set_text(&tr(lang, "hmd.no_control"));

        self.st.borrow_mut().syncing = true;
        let cur_crop = self.dd_crop.selected();
        set_dropdown_labels(
            &self.dd_crop,
            &[
                tr(lang, "hmd.crop_wide"),
                tr(lang, "hmd.crop_square"),
                tr(lang, "hmd.crop_full"),
            ],
            cur_crop,
        );
        let cur_eye = self.dd_eye.selected();
        set_dropdown_labels(
            &self.dd_eye,
            &[tr(lang, "hmd.eye_left"), tr(lang, "hmd.eye_right")],
            cur_eye,
        );
        self.st.borrow_mut().syncing = false;

        self.render_info();
        self.refresh_theme();
    }

    pub fn refresh_headset(&self, auto_reconnect: bool) {
        if self.probing.get() {
            return;
        }
        self.probing.set(true);
        let last_ip = (self.cb.get_cfg)().headset_wifi_ip;
        let wivrn_up = (self.cb.is_wivrn_connected)();
        let this = self.clone();
        spawn_bg(
            move || probe_headset(&last_ip, wivrn_up, auto_reconnect),
            move |info| {
                this.probing.set(false);
                if !info.wifi_ip.is_empty() && info.wifi_ip != (this.cb.get_cfg)().headset_wifi_ip {
                    let mut c = (this.cb.get_cfg)();
                    c.headset_wifi_ip = info.wifi_ip.clone();
                    (this.cb.save_cfg)(c);
                    this.st.borrow_mut().syncing = true;
                    this.ed_wifi_ip.set_text(&info.wifi_ip);
                    this.st.borrow_mut().syncing = false;
                }
                this.st.borrow_mut().info = info.clone();
                this.render_info();
                (this.cb.on_headset_info)(info);
            },
        );
    }

    fn render_info(&self) {
        let (info, lang) = {
            let s = self.st.borrow();
            (s.info.clone(), s.lang.clone())
        };
        self.art.set_headset(&info.model_key, info.connected);
        let name = if !info.display_name.is_empty() {
            info.display_name.clone()
        } else if !info.known_name.is_empty() {
            info.known_name.clone()
        } else {
            "VR Headset".to_string()
        };
        self.lbl_model.set_text(&name);
        self.scrcpy_banner.set_visible(!info.scrcpy_available);

        if info.needs_auth {
            self.pill_conn
                .set_state("warn", Some(&tr(&lang, "hmd.st_auth")));
        } else if info.usb_and_wifi {
            self.pill_conn
                .set_state("ok", Some(&format!("USB + Wi-Fi · {}", info.wifi_ip)));
        } else if info.connection_type == "usb" {
            self.pill_conn.set_state("ok", Some("USB · ADB"));
        } else if info.connection_type == "wifi" {
            self.pill_conn
                .set_state("ok", Some(&format!("Wi-Fi · {}", info.wifi_ip)));
        } else if info.connection_type == "wivrn" {
            self.pill_conn.set_state("info", Some("WiVRn (PCVR)"));
        } else {
            self.pill_conn
                .set_state("muted", Some(&tr(&lang, "hmd.st_offline")));
        }

        let mut specs = Vec::new();
        if !info.android_version.is_empty() {
            specs.push(format!("Android {}", info.android_version));
        }
        if info.resolution.0 > 0 {
            specs.push(format!("{}×{}", info.resolution.0, info.resolution.1));
        }
        if !info.wifi_ip.is_empty() && info.connection_type != "wifi" && !info.usb_and_wifi {
            specs.push(format!("IP {}", info.wifi_ip));
        }
        if specs.is_empty() {
            specs.push(tr(
                &lang,
                if info.needs_auth {
                    "hmd.auth_hint"
                } else {
                    "hmd.connect_hint"
                },
            ));
        }
        self.lbl_specs.set_text(&specs.join("  ·  "));

        if let Some(pct) = info.battery_pct {
            let chg = if info.charging { " ⚡" } else { "" };
            self.lbl_bat_val.set_text(&format!("{pct}%{chg}"));
            self.bar_battery
                .set_fraction((pct as f64 / 100.0).clamp(0.0, 1.0));
        } else {
            self.lbl_bat_val.set_text("--%");
            self.bar_battery.set_fraction(0.0);
        }

        if let (Some(free), Some(total)) = (info.storage_free_gb, info.storage_total_gb) {
            if total > 0.0 {
                let used = ((total - free) / total).clamp(0.0, 1.0);
                self.lbl_sto_val.set_text(&tr_fmt(
                    &lang,
                    "hmd.storage_val",
                    &[
                        ("free", &format!("{free:.1}")),
                        ("total", &format!("{total:.0}")),
                    ],
                ));
                self.bar_storage.set_fraction(used);
            } else {
                self.lbl_sto_val.set_text("--");
                self.bar_storage.set_fraction(0.0);
            }
        } else {
            self.lbl_sto_val.set_text("--");
            self.bar_storage.set_fraction(0.0);
        }

        self.sync_wifi_button();
        self.lbl_obs_tip.set_text(&tr_fmt(
            &lang,
            "hmd.obs_tip",
            &[("title", &format!("VR Deck — Mirror ({name})"))],
        ));
        self.sync_mirror_button();
    }

    fn sync_wifi_button(&self) {
        let t = theme_tokens();
        let is_usb_ready = {
            let s = self.st.borrow();
            s.info.connection_type == "usb" && !s.info.usb_and_wifi
        };
        if is_usb_ready {
            self.btn_usb_to_wifi.remove_css_class("vr-btn");
            self.btn_usb_to_wifi.add_css_class("primary-btn");
            set_image_svg(&self.img_wifi, "wifi", t.accent_text, 14);
        } else {
            self.btn_usb_to_wifi.remove_css_class("primary-btn");
            self.btn_usb_to_wifi.add_css_class("vr-btn");
            set_image_svg(&self.img_wifi, "wifi", t.text_sec, 14);
        }
    }

    fn sync_mirror_button(&self) {
        let t = theme_tokens();
        let lang = self.st.borrow().lang.clone();
        if self.mirror.is_running() {
            self.btn_mirror.remove_css_class("hero-btn");
            self.btn_mirror.add_css_class("danger-btn");
            self.lbl_mirror.set_text(&tr(&lang, "hmd.stop_mirror"));
            set_image_svg(&self.img_mirror, "stop", t.err_fg, 14);
        } else {
            self.btn_mirror.remove_css_class("danger-btn");
            self.btn_mirror.add_css_class("hero-btn");
            self.lbl_mirror.set_text(&tr(&lang, "hmd.start_mirror"));
            set_image_svg(&self.img_mirror, "cast", t.accent_text, 15);
        }
    }

    fn show_feedback(&self, msg: &str, is_error: bool) {
        self.lbl_status_msg.remove_css_class("hint-text");
        self.lbl_status_msg.remove_css_class("error-text");
        self.lbl_status_msg
            .add_css_class(if is_error { "error-text" } else { "hint-text" });
        self.lbl_status_msg.set_text(msg);
        self.lbl_status_msg.set_visible(!msg.is_empty());
    }

    fn save_fields(&self) {
        if self.st.borrow().syncing {
            return;
        }
        let mut cfg = (self.cb.get_cfg)();
        cfg.headset_wifi_ip = self.ed_wifi_ip.text().trim().to_string();
        cfg.mirror_crop = CROP_KEYS
            .get(self.dd_crop.selected() as usize)
            .copied()
            .unwrap_or("widescreen")
            .to_string();
        cfg.mirror_eye = EYE_KEYS
            .get(self.dd_eye.selected() as usize)
            .copied()
            .unwrap_or("left")
            .to_string();
        cfg.mirror_fps = FPS_VALUES
            .get(self.dd_fps.selected() as usize)
            .copied()
            .unwrap_or(60);
        cfg.mirror_bitrate_mbps = BITRATE_VALUES
            .get(self.dd_bitrate.selected() as usize)
            .copied()
            .unwrap_or(16);
        cfg.mirror_codec = CODEC_KEYS
            .get(self.dd_codec.selected() as usize)
            .copied()
            .unwrap_or("h265")
            .to_string();
        cfg.mirror_angle = self.spn_angle.value_as_int();
        cfg.mirror_audio = self.chk_audio.is_active();
        cfg.mirror_no_control = self.chk_no_ctrl.is_active();
        (self.cb.save_cfg)(cfg);
    }

    fn on_toggle_mirror(&self) {
        self.save_fields();
        if self.mirror.is_running() {
            let (ok, msg) = self.mirror.stop();
            (self.cb.append_log)(msg.clone());
            self.show_feedback(&msg, !ok);
            self.sync_mirror_button();
            return;
        }

        let info = self.st.borrow().info.clone();
        if info.adb_connected {
            let cfg = (self.cb.get_cfg)();
            let (ok, msg) = self.mirror.start(&info, &cfg);
            (self.cb.append_log)(msg.clone());
            self.show_feedback(&msg, !ok);
            self.sync_mirror_button();
            return;
        }

        if self.acting.get() {
            return;
        }
        self.acting.set(true);
        let cfg = (self.cb.get_cfg)();
        let wivrn_up = (self.cb.is_wivrn_connected)();
        let mir = self.mirror.clone();
        let this = self.clone();
        spawn_bg(
            move || {
                let fresh = probe_headset(&cfg.headset_wifi_ip, wivrn_up, true);
                let (ok, msg) = mir.start(&fresh, &cfg);
                (fresh, ok, msg)
            },
            move |(fresh, ok, msg)| {
                this.acting.set(false);
                this.st.borrow_mut().info = fresh.clone();
                this.render_info();
                (this.cb.on_headset_info)(fresh);
                (this.cb.append_log)(msg.clone());
                this.show_feedback(&msg, !ok);
                this.sync_mirror_button();
            },
        );
    }

    fn on_enable_wifi_adb(&self) {
        if self.acting.get() {
            return;
        }
        self.acting.set(true);
        let lang = self.st.borrow().lang.clone();
        self.btn_usb_to_wifi.set_sensitive(false);
        self.lbl_wifi_btn
            .set_text(&tr(&lang, "hmd.usb_to_wifi_busy"));
        let serial = self.st.borrow().info.adb_serial.clone();
        let this = self.clone();
        spawn_bg(
            move || enable_wireless_adb(&serial),
            move |(ok, msg, ip)| {
                this.acting.set(false);
                let lang = this.st.borrow().lang.clone();
                this.btn_usb_to_wifi.set_sensitive(true);
                this.lbl_wifi_btn.set_text(&tr(&lang, "hmd.usb_to_wifi"));
                if !ip.is_empty() {
                    let mut c = (this.cb.get_cfg)();
                    c.headset_wifi_ip = ip.clone();
                    (this.cb.save_cfg)(c);
                    this.st.borrow_mut().syncing = true;
                    this.ed_wifi_ip.set_text(&ip);
                    this.st.borrow_mut().syncing = false;
                }
                (this.cb.append_log)(format!("ADB Wi-Fi: {msg}"));
                this.show_feedback(&msg, !ok);
                this.refresh_headset(false);
            },
        );
    }

    fn on_connect_wifi(&self) {
        if self.acting.get() {
            return;
        }
        self.save_fields();
        let ip = self.ed_wifi_ip.text().trim().to_string();
        self.acting.set(true);
        let this = self.clone();
        spawn_bg(
            move || connect_wifi_adb(&ip),
            move |(ok, msg)| {
                this.acting.set(false);
                (this.cb.append_log)(format!("ADB Wi-Fi: {msg}"));
                this.show_feedback(&msg, !ok);
                this.refresh_headset(false);
            },
        );
    }

    fn on_install_scrcpy(&self) {
        if self.installing.get() {
            return;
        }
        self.installing.set(true);
        let lang = self.st.borrow().lang.clone();
        self.btn_install_scrcpy.set_sensitive(false);
        self.btn_install_scrcpy
            .set_label(&tr(&lang, "hmd.installing_scrcpy"));
        let this = self.clone();
        spawn_bg(
            move || install_scrcpy(&|_| {}, None),
            move |(ok, msg)| {
                this.installing.set(false);
                let lang = this.st.borrow().lang.clone();
                this.btn_install_scrcpy.set_sensitive(true);
                this.btn_install_scrcpy
                    .set_label(&tr(&lang, "hmd.install_scrcpy"));
                (this.cb.append_log)(format!("scrcpy: {msg}"));
                this.show_feedback(&msg, !ok);
                this.refresh_headset(false);
            },
        );
    }

    pub fn shutdown(&self) {
        self.st.borrow_mut().alive = false;
        let _ = self.mirror.stop();
    }
}
