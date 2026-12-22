//! VR Performance & WiVRn Encoder Auto-Tuning page.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use vr_deck_core::config::AppConfig;
use vr_deck_core::i18n::{tr, tr_fmt};
use vr_deck_core::performance::{
    apply_perf_profile_preset, grant_wivrn_cap_sys_nice, probe_performance_snapshot, PerfSnapshot,
};

use super::icons::set_image_svg;
use super::theme::theme_tokens;
use super::widgets::{
    make_card_box, make_icon_button, set_dropdown_labels, spawn_bg, wrap_clamped_scroll, StatusDot,
    StatusPill, ToggleRow,
};

const CODEC_KEYS: [&str; 4] = ["hevc", "h264", "av1", "auto"];
const BIT_VALUES: [u8; 2] = [8, 10];
const NVENC_KEYS: [&str; 7] = ["P1", "P2", "P3", "P4", "P5", "P6", "P7"];
const MP_KEYS: [&str; 3] = ["0", "1", "2"];

#[derive(Clone)]
pub struct PerfCallbacks {
    pub get_cfg: Rc<dyn Fn() -> AppConfig>,
    pub save_cfg: Rc<dyn Fn(AppConfig)>,
    pub append_log: Rc<dyn Fn(String)>,
    pub on_apply_perf: Rc<dyn Fn()>,
    pub on_perf_config_changed: Rc<dyn Fn()>,
}

#[derive(Clone)]
struct PresetCard {
    key: &'static str,
    button: gtk4::Button,
    lbl_title: gtk4::Label,
    lbl_sub: gtk4::Label,
    dot: StatusDot,
}

impl PresetCard {
    fn new(key: &'static str) -> Self {
        let button = gtk4::Button::new();
        button.add_css_class("preset-card");
        button.set_hexpand(true);

        let col = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        let hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let lbl_title = gtk4::Label::new(None);
        lbl_title.add_css_class("section-title");
        lbl_title.set_xalign(0.0);
        lbl_title.set_hexpand(true);
        let dot = StatusDot::new("muted");
        hdr.append(&lbl_title);
        hdr.append(&dot.area);

        let lbl_sub = gtk4::Label::new(None);
        lbl_sub.add_css_class("muted");
        lbl_sub.set_xalign(0.0);
        lbl_sub.set_wrap(true);

        col.append(&hdr);
        col.append(&lbl_sub);
        button.set_child(Some(&col));

        Self {
            key,
            button,
            lbl_title,
            lbl_sub,
            dot,
        }
    }

    fn set_selected(&self, selected: bool) {
        self.dot.set_state(if selected { "info" } else { "muted" });
        if selected {
            self.button.add_css_class("preset-selected");
        } else {
            self.button.remove_css_class("preset-selected");
        }
    }
}

struct PerfState {
    lang: String,
    syncing: bool,
    snap: PerfSnapshot,
}

#[derive(Clone)]
pub struct PerformanceTab {
    pub root: gtk4::ScrolledWindow,
    cb: PerfCallbacks,
    st: Rc<RefCell<PerfState>>,
    lbl_title: gtk4::Label,
    lbl_sub: gtk4::Label,
    btn_apply: gtk4::Button,
    img_apply: gtk4::Image,
    lbl_apply: gtk4::Label,
    preset_cards: Vec<PresetCard>,
    lbl_sys_title: gtk4::Label,
    lbl_hw_line: gtk4::Label,
    cap_pill: StatusPill,
    lbl_cap_desc: gtk4::Label,
    btn_grant_cap: gtk4::Button,
    lbl_wivrn_title: gtk4::Label,
    lbl_codec: gtk4::Label,
    dd_codec: gtk4::DropDown,
    lbl_bits: gtk4::Label,
    dd_bits: gtk4::DropDown,
    lbl_preset: gtk4::Label,
    dd_nvenc: gtk4::DropDown,
    lbl_mp: gtk4::Label,
    dd_mp: gtk4::DropDown,
    chk_aq: ToggleRow,
    chk_parallel: ToggleRow,
    lbl_proton_title: gtk4::Label,
    chk_overlay: ToggleRow,
    chk_ntsync: ToggleRow,
    chk_nvapi: ToggleRow,
    chk_shader: ToggleRow,
    chk_vblank: ToggleRow,
    chk_gamemode: ToggleRow,
    chk_power: ToggleRow,
    probing: Rc<Cell<bool>>,
    granting: Rc<Cell<bool>>,
}

impl PerformanceTab {
    pub fn new(cb: PerfCallbacks) -> Self {
        let body = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
        body.add_css_class("scroll-body");
        body.set_margin_start(20);
        body.set_margin_end(20);
        body.set_margin_top(18);
        body.set_margin_bottom(22);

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

        let t = theme_tokens();
        let (btn_apply, img_apply, lbl_apply) =
            make_icon_button("perf", "Apply Profile", t.accent_text, 15);
        btn_apply.add_css_class("hero-btn");
        btn_apply.set_valign(gtk4::Align::Center);
        hdr.append(&hdr_text);
        hdr.append(&btn_apply);
        body.append(&hdr);

        // 3 Preset Cards
        let presets_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        presets_row.set_homogeneous(true);
        let preset_cards = vec![
            PresetCard::new("max_fps"),
            PresetCard::new("balanced"),
            PresetCard::new("quality"),
        ];
        for c in &preset_cards {
            presets_row.append(&c.button);
        }
        body.append(&presets_row);

        // Hardware & RT Priority Card
        let (sys_card, sc_inner) = make_card_box(10);
        let lbl_sys_title = gtk4::Label::new(None);
        lbl_sys_title.add_css_class("section-title");
        lbl_sys_title.set_xalign(0.0);
        let lbl_hw_line = gtk4::Label::new(None);
        lbl_hw_line.add_css_class("muted");
        lbl_hw_line.set_xalign(0.0);
        lbl_hw_line.set_wrap(true);
        sc_inner.append(&lbl_sys_title);
        sc_inner.append(&lbl_hw_line);

        let cap_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let cap_pill = StatusPill::new("--", "muted");
        let lbl_cap_desc = gtk4::Label::new(None);
        lbl_cap_desc.add_css_class("secondary");
        lbl_cap_desc.set_xalign(0.0);
        lbl_cap_desc.set_wrap(true);
        lbl_cap_desc.set_hexpand(true);
        let btn_grant_cap = gtk4::Button::new();
        btn_grant_cap.add_css_class("primary-btn");
        btn_grant_cap.set_valign(gtk4::Align::Center);
        cap_row.append(&cap_pill.label);
        cap_row.append(&lbl_cap_desc);
        cap_row.append(&btn_grant_cap);
        sc_inner.append(&cap_row);
        body.append(&sys_card);

        // WiVRn Encoder Card
        let (enc_card, enc_inner) = make_card_box(10);
        let lbl_wivrn_title = gtk4::Label::new(None);
        lbl_wivrn_title.add_css_class("section-title");
        lbl_wivrn_title.set_xalign(0.0);
        enc_inner.append(&lbl_wivrn_title);

        let form = gtk4::Grid::new();
        form.set_row_spacing(9);
        form.set_column_spacing(12);

        let lbl_codec = gtk4::Label::new(None);
        lbl_codec.set_xalign(0.0);
        let dd_codec =
            gtk4::DropDown::from_strings(&["HEVC (H.265)", "H.264 (AVC)", "AV1", "Auto"]);
        dd_codec.set_hexpand(true);

        let lbl_bits = gtk4::Label::new(None);
        lbl_bits.set_xalign(0.0);
        let dd_bits =
            gtk4::DropDown::from_strings(&["8-bit (faster)", "10-bit (richer color)"]);
        dd_bits.set_hexpand(true);

        let lbl_preset = gtk4::Label::new(None);
        lbl_preset.set_xalign(0.0);
        let dd_nvenc = gtk4::DropDown::from_strings(&NVENC_KEYS);
        dd_nvenc.set_hexpand(true);

        let lbl_mp = gtk4::Label::new(None);
        lbl_mp.set_xalign(0.0);
        let dd_mp = gtk4::DropDown::from_strings(&["0", "1", "2"]);
        dd_mp.set_hexpand(true);

        form.attach(&lbl_codec, 0, 0, 1, 1);
        form.attach(&dd_codec, 1, 0, 1, 1);
        form.attach(&lbl_bits, 0, 1, 1, 1);
        form.attach(&dd_bits, 1, 1, 1, 1);
        form.attach(&lbl_preset, 0, 2, 1, 1);
        form.attach(&dd_nvenc, 1, 2, 1, 1);
        form.attach(&lbl_mp, 0, 3, 1, 1);
        form.attach(&dd_mp, 1, 3, 1, 1);
        enc_inner.append(&form);

        let chk_aq = ToggleRow::new("");
        let chk_parallel = ToggleRow::new("");
        enc_inner.append(&chk_aq.container);
        enc_inner.append(&chk_parallel.container);
        body.append(&enc_card);

        // Proton VR Card
        let (pro_card, pro_inner) = make_card_box(10);
        let lbl_proton_title = gtk4::Label::new(None);
        lbl_proton_title.add_css_class("section-title");
        lbl_proton_title.set_xalign(0.0);
        pro_inner.append(&lbl_proton_title);

        let chk_overlay = ToggleRow::new("");
        let chk_ntsync = ToggleRow::new("");
        let chk_nvapi = ToggleRow::new("");
        let chk_shader = ToggleRow::new("");
        let chk_vblank = ToggleRow::new("");
        let chk_gamemode = ToggleRow::new("");
        let chk_power = ToggleRow::new("");
        for w in [
            &chk_overlay,
            &chk_ntsync,
            &chk_nvapi,
            &chk_shader,
            &chk_vblank,
            &chk_gamemode,
            &chk_power,
        ] {
            pro_inner.append(&w.container);
        }
        body.append(&pro_card);

        let scroll = wrap_clamped_scroll(&body, 1120);

        let st = Rc::new(RefCell::new(PerfState {
            lang: "ru".to_string(),
            syncing: false,
            snap: PerfSnapshot::default(),
        }));

        let this = Self {
            root: scroll,
            cb,
            st,
            lbl_title,
            lbl_sub,
            btn_apply,
            img_apply,
            lbl_apply,
            preset_cards,
            lbl_sys_title,
            lbl_hw_line,
            cap_pill,
            lbl_cap_desc,
            btn_grant_cap,
            lbl_wivrn_title,
            lbl_codec,
            dd_codec,
            lbl_bits,
            dd_bits,
            lbl_preset,
            dd_nvenc,
            lbl_mp,
            dd_mp,
            chk_aq,
            chk_parallel,
            lbl_proton_title,
            chk_overlay,
            chk_ntsync,
            chk_nvapi,
            chk_shader,
            chk_vblank,
            chk_gamemode,
            chk_power,
            probing: Rc::new(Cell::new(false)),
            granting: Rc::new(Cell::new(false)),
        };

        this.wire_signals();
        this.load_from_config();
        this
    }

    fn wire_signals(&self) {
        for card in &self.preset_cards {
            let t = self.clone();
            let key = card.key;
            card.button.connect_clicked(move |_| {
                let mut cfg = (t.cb.get_cfg)();
                apply_perf_profile_preset(&mut cfg, key);
                (t.cb.save_cfg)(cfg);
                t.load_from_config();
                (t.cb.on_perf_config_changed)();
            });
        }

        for dd in [&self.dd_codec, &self.dd_bits, &self.dd_nvenc, &self.dd_mp] {
            let t = self.clone();
            dd.connect_selected_notify(move |_| t.on_field_edited());
        }

        for sw in [
            &self.chk_aq.switch,
            &self.chk_parallel.switch,
            &self.chk_overlay.switch,
            &self.chk_ntsync.switch,
            &self.chk_nvapi.switch,
            &self.chk_shader.switch,
            &self.chk_vblank.switch,
            &self.chk_gamemode.switch,
            &self.chk_power.switch,
        ] {
            let t = self.clone();
            sw.connect_state_set(move |_, _| {
                if t.st.borrow().syncing {
                    return gtk4::glib::Propagation::Proceed;
                }
                let t2 = t.clone();
                gtk4::glib::idle_add_local_once(move || t2.on_field_edited());
                gtk4::glib::Propagation::Proceed
            });
        }

        let t = self.clone();
        self.btn_apply.connect_clicked(move |_| {
            let lang = t.st.borrow().lang.clone();
            t.btn_apply.set_sensitive(false);
            t.lbl_apply.set_text(&tr(&lang, "perf.applying"));
            (t.cb.on_apply_perf)();
        });

        let t = self.clone();
        self.btn_grant_cap.connect_clicked(move |_| t.on_grant_cap());
    }

    pub fn load_from_config(&self) {
        self.st.borrow_mut().syncing = true;
        let cfg = (self.cb.get_cfg)();
        for card in &self.preset_cards {
            card.set_selected(cfg.perf_profile == card.key);
        }
        let codec_i = CODEC_KEYS
            .iter()
            .position(|&k| k == cfg.wivrn_codec)
            .unwrap_or(0) as u32;
        self.dd_codec.set_selected(codec_i);
        let bits_i = BIT_VALUES
            .iter()
            .position(|&v| v == cfg.wivrn_bit_depth)
            .unwrap_or(0) as u32;
        self.dd_bits.set_selected(bits_i);
        let nv_i = NVENC_KEYS
            .iter()
            .position(|&k| k == cfg.wivrn_nvenc_preset)
            .unwrap_or(0) as u32;
        self.dd_nvenc.set_selected(nv_i);
        let mp_i = MP_KEYS
            .iter()
            .position(|&k| k == cfg.wivrn_nvenc_multipass)
            .unwrap_or(0) as u32;
        self.dd_mp.set_selected(mp_i);

        self.chk_aq.set_active(cfg.wivrn_nvenc_aq);
        self.chk_parallel.set_active(cfg.wivrn_parallel_encode);
        self.chk_overlay.set_active(cfg.vr_disable_steam_overlay);
        self.chk_ntsync.set_active(cfg.vr_use_ntsync);
        self.chk_nvapi.set_active(cfg.vr_enable_nvapi);
        self.chk_shader.set_active(cfg.vr_shader_cache);
        self.chk_vblank.set_active(cfg.vr_disable_vblank);
        self.chk_gamemode.set_active(cfg.vr_use_gamemode);
        self.chk_power.set_active(cfg.vr_auto_power_profile);
        self.st.borrow_mut().syncing = false;
    }

    pub fn refresh_theme(&self) {
        let t = theme_tokens();
        set_image_svg(&self.img_apply, "perf", t.accent_text, 15);
        for c in &self.preset_cards {
            c.dot.queue_draw();
        }
    }

    pub fn retranslate(&self, lang: &str) {
        self.st.borrow_mut().lang = lang.to_string();
        self.lbl_title.set_text(&tr(lang, "perf.title"));
        self.lbl_sub.set_text(&tr(lang, "perf.sub"));
        self.lbl_apply.set_text(&tr(lang, "perf.apply_btn"));

        self.preset_cards[0]
            .lbl_title
            .set_text(&tr(lang, "perf.p_max_title"));
        self.preset_cards[0]
            .lbl_sub
            .set_text(&tr(lang, "perf.p_max_sub"));
        self.preset_cards[1]
            .lbl_title
            .set_text(&tr(lang, "perf.p_bal_title"));
        self.preset_cards[1]
            .lbl_sub
            .set_text(&tr(lang, "perf.p_bal_sub"));
        self.preset_cards[2]
            .lbl_title
            .set_text(&tr(lang, "perf.p_qual_title"));
        self.preset_cards[2]
            .lbl_sub
            .set_text(&tr(lang, "perf.p_qual_sub"));

        self.lbl_sys_title.set_text(&tr(lang, "perf.sys_title"));
        self.btn_grant_cap.set_label(&tr(lang, "perf.cap_btn"));

        self.lbl_wivrn_title.set_text(&tr(lang, "perf.wivrn_title"));
        self.lbl_codec.set_text(&tr(lang, "perf.codec"));
        self.lbl_bits.set_text(&tr(lang, "perf.bit_depth"));
        self.lbl_preset.set_text(&tr(lang, "perf.nvenc_preset"));
        self.lbl_mp.set_text(&tr(lang, "perf.nvenc_multipass"));

        self.st.borrow_mut().syncing = true;
        let cur_mp = self.dd_mp.selected();
        let mp_labels = vec![
            tr(lang, "perf.mp_0"),
            tr(lang, "perf.mp_1"),
            tr(lang, "perf.mp_2"),
        ];
        set_dropdown_labels(&self.dd_mp, &mp_labels, cur_mp);
        self.st.borrow_mut().syncing = false;

        self.chk_aq.set_text(&tr(lang, "perf.nvenc_aq"));
        self.chk_parallel.set_text(&tr(lang, "perf.parallel_encode"));

        self.lbl_proton_title
            .set_text(&tr(lang, "perf.proton_title"));
        self.chk_overlay.set_text(&tr(lang, "perf.disable_overlay"));
        self.chk_ntsync.set_text(&tr(lang, "perf.use_ntsync"));
        self.chk_nvapi.set_text(&tr(lang, "perf.enable_nvapi"));
        self.chk_shader.set_text(&tr(lang, "perf.shader_cache"));
        self.chk_vblank.set_text(&tr(lang, "perf.disable_vblank"));
        self.chk_gamemode.set_text(&tr(lang, "perf.use_gamemode"));
        self.chk_power.set_text(&tr(lang, "perf.auto_power"));

        self.render_snapshot();
        self.refresh_theme();
    }

    pub fn refresh_hardware(&self) {
        if self.probing.get() {
            return;
        }
        self.probing.set(true);
        let cfg = (self.cb.get_cfg)();
        let this = self.clone();
        spawn_bg(
            move || probe_performance_snapshot(&cfg),
            move |snap| {
                this.probing.set(false);
                this.st.borrow_mut().snap = snap;
                this.render_snapshot();
            },
        );
    }

    fn render_snapshot(&self) {
        let (s, lang) = {
            let st = self.st.borrow();
            (st.snap.clone(), st.lang.clone())
        };
        let gpu = if s.gpu_name.is_empty() {
            s.gpu_vendor.to_ascii_uppercase()
        } else {
            s.gpu_name.clone()
        };
        self.lbl_hw_line.set_text(&tr_fmt(
            &lang,
            "perf.hw_line",
            &[
                ("gpu", &gpu),
                ("ntsync", if s.ntsync_available { "OK" } else { "—" }),
                (
                    "power",
                    if s.power_profile.is_empty() {
                        "—"
                    } else {
                        &s.power_profile
                    },
                ),
            ],
        ));
        if s.cap_sys_nice_ok {
            self.cap_pill.set_state("ok", Some("RT OK"));
            self.lbl_cap_desc.set_text(&tr(&lang, "perf.cap_ok"));
            self.btn_grant_cap.set_visible(false);
        } else {
            self.cap_pill.set_state("warn", Some("RT OFF"));
            self.lbl_cap_desc.set_text(&tr(&lang, "perf.cap_missing"));
            self.btn_grant_cap
                .set_visible(!s.wivrn_server_path.is_empty());
        }
    }

    fn on_field_edited(&self) {
        if self.st.borrow().syncing {
            return;
        }
        let mut cfg = (self.cb.get_cfg)();
        cfg.perf_profile = "custom".to_string();
        cfg.wivrn_codec = CODEC_KEYS
            .get(self.dd_codec.selected() as usize)
            .copied()
            .unwrap_or("hevc")
            .to_string();
        cfg.wivrn_bit_depth = BIT_VALUES
            .get(self.dd_bits.selected() as usize)
            .copied()
            .unwrap_or(8);
        cfg.wivrn_nvenc_preset = NVENC_KEYS
            .get(self.dd_nvenc.selected() as usize)
            .copied()
            .unwrap_or("P1")
            .to_string();
        cfg.wivrn_nvenc_multipass = MP_KEYS
            .get(self.dd_mp.selected() as usize)
            .copied()
            .unwrap_or("0")
            .to_string();
        cfg.wivrn_nvenc_aq = self.chk_aq.is_active();
        cfg.wivrn_parallel_encode = self.chk_parallel.is_active();
        cfg.vr_disable_steam_overlay = self.chk_overlay.is_active();
        cfg.vr_use_ntsync = self.chk_ntsync.is_active();
        cfg.vr_enable_nvapi = self.chk_nvapi.is_active();
        cfg.vr_shader_cache = self.chk_shader.is_active();
        cfg.vr_disable_vblank = self.chk_vblank.is_active();
        cfg.vr_use_gamemode = self.chk_gamemode.is_active();
        cfg.vr_auto_power_profile = self.chk_power.is_active();
        (self.cb.save_cfg)(cfg);
        for c in &self.preset_cards {
            c.set_selected(false);
        }
        (self.cb.on_perf_config_changed)();
    }

    pub fn finish_apply(&self) {
        let lang = self.st.borrow().lang.clone();
        self.btn_apply.set_sensitive(true);
        self.lbl_apply.set_text(&tr(&lang, "perf.apply_btn"));
        self.refresh_hardware();
    }

    fn on_grant_cap(&self) {
        if self.granting.get() {
            return;
        }
        self.granting.set(true);
        self.btn_grant_cap.set_sensitive(false);
        let this = self.clone();
        spawn_bg(
            move || grant_wivrn_cap_sys_nice(None),
            move |(_ok, msg)| {
                this.granting.set(false);
                this.btn_grant_cap.set_sensitive(true);
                if !msg.is_empty() {
                    (this.cb.append_log)(format!("CAP_SYS_NICE: {msg}"));
                }
                this.refresh_hardware();
            },
        );
    }
}
