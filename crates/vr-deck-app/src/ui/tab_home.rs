//! Overview page: status pill, primary actions, conditional 1-click QuickFix banner, 2x2 StatusTiles, and System Checks.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use gtk4::prelude::*;
use vr_deck_core::config::AppConfig;
use vr_deck_core::fork_builder::{configure_vr_games_isolation, install_xrizer};
use vr_deck_core::headset::install_scrcpy;
use vr_deck_core::i18n::{tr, tr_fmt, tr_hr_status};
use vr_deck_core::osc_service::BridgeSnapshot;
use vr_deck_core::paths::find_xrizer_dir;
use vr_deck_core::performance::grant_wivrn_cap_sys_nice;
use vr_deck_core::preflight::{
    apply_rapl_permission_fix, open_wivrn_firewall_ports, run_preflight_checks, CheckResult,
};
use vr_deck_core::vr_session::{write_compact_wivrn_session_sh, VrStatus};

use super::icons::set_image_svg;
use super::theme::theme_tokens;
use super::widgets::{
    make_card_box, make_icon_button, spawn_bg, wrap_clamped_scroll, CollapsibleSection,
    StatusPill, StatusTile,
};

#[derive(Clone)]
pub struct HomeCallbacks {
    pub get_cfg: Rc<dyn Fn() -> AppConfig>,
    pub append_log: Rc<dyn Fn(String)>,
    pub on_launch_suite: Rc<dyn Fn()>,
    pub on_launch_wivrn: Rc<dyn Fn()>,
    pub on_open_games: Rc<dyn Fn()>,
    pub on_toggle_wayvr: Rc<dyn Fn(bool)>,
    pub on_toggle_osc: Rc<dyn Fn(bool)>,
    pub on_open_hr_tab: Rc<dyn Fn()>,
    pub on_open_wizard: Rc<dyn Fn()>,
}

struct HomeState {
    lang: String,
    checks: Vec<CheckResult>,
    last_vr: VrStatus,
    last_osc: BridgeSnapshot,
}

#[derive(Clone)]
pub struct HomeTab {
    pub root: gtk4::ScrolledWindow,
    cb: HomeCallbacks,
    st: Rc<RefCell<HomeState>>,
    lbl_page_title: gtk4::Label,
    hero_pill: StatusPill,
    lbl_hero_sub: gtk4::Label,
    btn_launch_vr: gtk4::Button,
    img_launch_vr: gtk4::Image,
    lbl_launch_vr: gtk4::Label,
    btn_open_wivrn: gtk4::Button,
    btn_open_games: gtk4::Button,
    warn_banner: gtk4::Box,
    lbl_warn_title: gtk4::Label,
    lbl_warn_sub: gtk4::Label,
    btn_fix_all: gtk4::Button,
    tile_wivrn: StatusTile,
    tile_wayvr: StatusTile,
    tile_hr: StatusTile,
    tile_osc: StatusTile,
    checks_section: CollapsibleSection,
    checks_list: gtk4::Box,
    btn_recheck: gtk4::Button,
    checking: Rc<Cell<bool>>,
    fixing: Rc<Cell<bool>>,
}

impl HomeTab {
    pub fn new(cb: HomeCallbacks) -> Self {
        let body = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
        body.add_css_class("scroll-body");
        body.set_margin_start(20);
        body.set_margin_end(20);
        body.set_margin_top(18);
        body.set_margin_bottom(22);

        // Header
        let hdr_col = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        let title_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let lbl_page_title = gtk4::Label::new(None);
        lbl_page_title.add_css_class("page-title");
        lbl_page_title.set_xalign(0.0);
        let hero_pill = StatusPill::new("...", "muted");
        title_row.append(&lbl_page_title);
        title_row.append(&hero_pill.label);
        hdr_col.append(&title_row);

        let lbl_hero_sub = gtk4::Label::new(None);
        lbl_hero_sub.add_css_class("muted");
        lbl_hero_sub.set_xalign(0.0);
        lbl_hero_sub.set_wrap(true);
        hdr_col.append(&lbl_hero_sub);

        let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let t = theme_tokens();
        let (btn_launch_vr, img_launch_vr, lbl_launch_vr) =
            make_icon_button("play", "Start VR", t.accent_text, 14);
        btn_launch_vr.add_css_class("hero-btn");
        btn_launch_vr.set_valign(gtk4::Align::Center);
        let btn_open_wivrn = gtk4::Button::new();
        btn_open_wivrn.add_css_class("vr-btn");
        btn_open_wivrn.set_valign(gtk4::Align::Center);
        let btn_open_games = gtk4::Button::new();
        btn_open_games.add_css_class("vr-btn");
        btn_open_games.set_valign(gtk4::Align::Center);
        actions.append(&btn_launch_vr);
        actions.append(&btn_open_wivrn);
        actions.append(&btn_open_games);
        hdr_col.append(&actions);
        body.append(&hdr_col);

        // Conditional Warning Banner
        let warn_banner = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        warn_banner.add_css_class("warn-banner");
        warn_banner.set_visible(false);
        let wb_text = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        wb_text.set_hexpand(true);
        let lbl_warn_title = gtk4::Label::new(None);
        lbl_warn_title.add_css_class("section-title");
        lbl_warn_title.set_xalign(0.0);
        let lbl_warn_sub = gtk4::Label::new(None);
        lbl_warn_sub.add_css_class("muted");
        lbl_warn_sub.set_xalign(0.0);
        lbl_warn_sub.set_wrap(true);
        wb_text.append(&lbl_warn_title);
        wb_text.append(&lbl_warn_sub);
        let btn_fix_all = gtk4::Button::new();
        btn_fix_all.add_css_class("primary-btn");
        btn_fix_all.set_valign(gtk4::Align::Center);
        warn_banner.append(&wb_text);
        warn_banner.append(&btn_fix_all);
        body.append(&warn_banner);

        // 2x2 Status Tile Grid
        let tile_grid = gtk4::Grid::new();
        tile_grid.set_row_spacing(12);
        tile_grid.set_column_spacing(12);
        tile_grid.set_column_homogeneous(true);

        let tile_wivrn = StatusTile::new("", "Open");
        let tile_wayvr = StatusTile::new("", "Turn On");
        let tile_hr = StatusTile::new("", "Configure");
        let tile_osc = StatusTile::new("", "Turn On");
        tile_grid.attach(&tile_wivrn.container, 0, 0, 1, 1);
        tile_grid.attach(&tile_wayvr.container, 1, 0, 1, 1);
        tile_grid.attach(&tile_hr.container, 0, 1, 1, 1);
        tile_grid.attach(&tile_osc.container, 1, 1, 1, 1);
        body.append(&tile_grid);

        // Collapsible System Checks
        let checks_section = CollapsibleSection::new("", false);
        let (checks_card, cc_inner) = make_card_box(8);
        let checks_list = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        cc_inner.append(&checks_list);

        let chk_foot = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let sp = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        sp.set_hexpand(true);
        let btn_recheck = gtk4::Button::new();
        btn_recheck.add_css_class("vr-btn");
        chk_foot.append(&sp);
        chk_foot.append(&btn_recheck);
        cc_inner.append(&chk_foot);
        checks_section.body.append(&checks_card);
        body.append(&checks_section.container);

        let scroll = wrap_clamped_scroll(&body, 1120);

        let st = Rc::new(RefCell::new(HomeState {
            lang: "ru".to_string(),
            checks: Vec::new(),
            last_vr: VrStatus::default(),
            last_osc: BridgeSnapshot::default(),
        }));

        let this = Self {
            root: scroll,
            cb,
            st,
            lbl_page_title,
            hero_pill,
            lbl_hero_sub,
            btn_launch_vr,
            img_launch_vr,
            lbl_launch_vr,
            btn_open_wivrn,
            btn_open_games,
            warn_banner,
            lbl_warn_title,
            lbl_warn_sub,
            btn_fix_all,
            tile_wivrn,
            tile_wayvr,
            tile_hr,
            tile_osc,
            checks_section,
            checks_list,
            btn_recheck,
            checking: Rc::new(Cell::new(false)),
            fixing: Rc::new(Cell::new(false)),
        };

        this.wire_signals();
        this
    }

    fn wire_signals(&self) {
        let cb = self.cb.clone();
        self.btn_launch_vr
            .connect_clicked(move |_| (cb.on_launch_suite)());

        let cb = self.cb.clone();
        self.btn_open_wivrn
            .connect_clicked(move |_| (cb.on_launch_wivrn)());

        let cb = self.cb.clone();
        self.btn_open_games
            .connect_clicked(move |_| (cb.on_open_games)());

        let t = self.clone();
        self.tile_wivrn.btn_action.connect_clicked(move |_| {
            let missing = t
                .st
                .borrow()
                .checks
                .iter()
                .any(|c| c.check_id == "wivrn" && c.status == "error");
            if missing {
                (t.cb.on_open_wizard)();
            } else {
                (t.cb.on_launch_wivrn)();
            }
        });

        let t = self.clone();
        self.tile_wayvr.btn_action.connect_clicked(move |_| {
            let active = t.st.borrow().last_vr.wayvr_active;
            (t.cb.on_toggle_wayvr)(!active);
        });

        let cb = self.cb.clone();
        self.tile_hr
            .btn_action
            .connect_clicked(move |_| (cb.on_open_hr_tab)());

        let t = self.clone();
        self.tile_osc.btn_action.connect_clicked(move |_| {
            let running = t.st.borrow().last_osc.running;
            (t.cb.on_toggle_osc)(!running);
        });

        let t = self.clone();
        self.btn_fix_all.connect_clicked(move |_| t.on_fix_clicked());

        let t = self.clone();
        self.btn_recheck.connect_clicked(move |_| t.run_checks());
    }

    pub fn refresh_theme(&self) {
        let t = theme_tokens();
        set_image_svg(&self.img_launch_vr, "play", t.accent_text, 14);
        self.tile_wivrn.dot.queue_draw();
        self.tile_wayvr.dot.queue_draw();
        self.tile_hr.dot.queue_draw();
        self.tile_osc.dot.queue_draw();
    }

    pub fn retranslate(&self, lang: &str) {
        self.st.borrow_mut().lang = lang.to_string();
        self.lbl_page_title.set_text(&tr(lang, "home.title"));
        self.lbl_launch_vr.set_text(&tr(lang, "home.launch_vr"));
        self.btn_open_wivrn.set_label(&tr(lang, "home.open_wivrn"));
        self.btn_open_games.set_label(&tr(lang, "home.open_games"));
        self.btn_fix_all.set_label(&tr(
            lang,
            if self.fixing.get() {
                "home.fixing"
            } else {
                "home.fix_one_click"
            },
        ));
        self.btn_recheck.set_label(&tr(lang, "home.recheck"));

        self.tile_wivrn
            .lbl_title
            .set_text(&tr(lang, "home.tile_headset"));
        self.tile_wayvr
            .lbl_title
            .set_text(&tr(lang, "home.tile_overlay"));
        self.tile_hr.lbl_title.set_text(&tr(lang, "home.tile_hr"));
        self.tile_hr
            .btn_action
            .set_label(&tr(lang, "home.btn_configure"));
        self.tile_osc.lbl_title.set_text(&tr(lang, "home.tile_osc"));

        self.render_checks();
        let (vr, osc) = {
            let s = self.st.borrow();
            (s.last_vr.clone(), s.last_osc.clone())
        };
        self.update_status(&vr, &osc);
        self.refresh_theme();
    }

    pub fn run_checks(&self) {
        if self.checking.get() {
            return;
        }
        self.checking.set(true);
        let cfg = (self.cb.get_cfg)();
        let this = self.clone();
        spawn_bg(
            move || run_preflight_checks(&cfg),
            move |results| {
                this.checking.set(false);
                this.st.borrow_mut().checks = results;
                this.render_checks();
                let (vr, osc) = {
                    let s = this.st.borrow();
                    (s.last_vr.clone(), s.last_osc.clone())
                };
                this.update_status(&vr, &osc);
            },
        );
    }

    fn render_checks(&self) {
        while let Some(child) = self.checks_list.first_child() {
            self.checks_list.remove(&child);
        }

        let (checks, lang) = {
            let s = self.st.borrow();
            (s.checks.clone(), s.lang.clone())
        };
        let ok_count = checks.iter().filter(|c| c.status == "ok").count();
        let total = checks.len();
        self.checks_section.set_title(&tr_fmt(
            &lang,
            "home.checks_toggle",
            &[("ok", &ok_count.to_string()), ("total", &total.to_string())],
        ));

        for c in &checks {
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            let (tag, state) = match c.status.as_str() {
                "ok" => ("OK", "ok"),
                "error" => ("ERR", "error"),
                _ => ("!", "warn"),
            };
            let badge = StatusPill::new(tag, state);
            badge.label.set_width_request(44);
            let lbl = gtk4::Label::new(None);
            lbl.set_xalign(0.0);
            lbl.set_wrap(true);
            lbl.set_hexpand(true);
            let title_esc = gtk4::glib::markup_escape_text(&c.title);
            let sum_esc = gtk4::glib::markup_escape_text(&c.summary);
            lbl.set_markup(&format!("<b>{title_esc}</b> — {sum_esc}"));
            row.append(&badge.label);
            row.append(&lbl);
            self.checks_list.append(&row);
        }

        let failed: Vec<&CheckResult> = checks.iter().filter(|c| c.status != "ok").collect();
        if checks.is_empty() {
            self.lbl_hero_sub.set_text(&tr(&lang, "home.ready_sub"));
            self.hero_pill.set_state("muted", Some("..."));
            self.warn_banner.set_visible(false);
        } else if failed.is_empty() {
            self.lbl_hero_sub.set_text(&format!(
                "{} — {}",
                tr(&lang, "home.ready_title"),
                tr(&lang, "home.ready_sub")
            ));
            self.hero_pill
                .set_state("ok", Some(&format!("{ok_count}/{total} OK")));
            self.warn_banner.set_visible(false);
        } else {
            self.lbl_hero_sub.set_text(&tr(&lang, "home.need_setup_sub"));
            let has_err = failed.iter().any(|c| c.status == "error");
            self.hero_pill.set_state(
                if has_err { "error" } else { "warn" },
                Some(&format!("{ok_count}/{total}")),
            );
            self.lbl_warn_title.set_text(&tr_fmt(
                &lang,
                "home.need_setup_title",
                &[("n", &failed.len().to_string())],
            ));
            let names: Vec<&str> = failed.iter().take(4).map(|c| c.title.as_str()).collect();
            self.lbl_warn_sub.set_text(&names.join(", "));
            self.warn_banner.set_visible(true);
        }
    }

    pub fn update_status(&self, vr: &VrStatus, osc: &BridgeSnapshot) {
        let (lang, wivrn_missing) = {
            let mut s = self.st.borrow_mut();
            s.last_vr = vr.clone();
            s.last_osc = osc.clone();
            let miss = s
                .checks
                .iter()
                .any(|c| c.check_id == "wivrn" && c.status == "error");
            (s.lang.clone(), miss)
        };

        if vr.headset_connected {
            self.tile_wivrn
                .set_status("ok", "", &tr(&lang, "home.st_connected"), "");
            self.tile_wivrn
                .btn_action
                .set_label(&tr(&lang, "home.btn_open"));
        } else if vr.wivrn_server_active {
            self.tile_wivrn
                .set_status("info", "", &tr(&lang, "home.st_waiting"), "");
            self.tile_wivrn
                .btn_action
                .set_label(&tr(&lang, "home.btn_open"));
        } else if wivrn_missing {
            self.tile_wivrn
                .set_status("error", "", &tr(&lang, "home.st_missing"), "");
            self.tile_wivrn
                .btn_action
                .set_label(&tr(&lang, "home.btn_install"));
        } else {
            self.tile_wivrn
                .set_status("info", "", &tr(&lang, "home.st_ready"), "");
            self.tile_wivrn
                .btn_action
                .set_label(&tr(&lang, "home.btn_open"));
        }

        if vr.wayvr_active {
            self.tile_wayvr
                .set_status("ok", "", &tr(&lang, "home.st_on"), "");
            self.tile_wayvr
                .btn_action
                .set_label(&tr(&lang, "home.btn_turn_off"));
        } else {
            self.tile_wayvr
                .set_status("muted", "", &tr(&lang, "home.st_off"), "");
            self.tile_wayvr
                .btn_action
                .set_label(&tr(&lang, "home.btn_turn_on"));
        }

        let cfg = (self.cb.get_cfg)();
        if cfg.hr_source == "none" {
            self.tile_hr.set_status(
                "muted",
                "",
                &tr(&lang, "home.st_off"),
                &tr(&lang, "hr.src_none"),
            );
        } else if osc.bpm > 0 {
            self.tile_hr
                .set_status("ok", "LIVE", &format!("{} BPM", osc.bpm), &cfg.hr_source);
        } else {
            let st_lbl = if osc.running && !osc.hr_status.is_empty() {
                tr_hr_status(&lang, &osc.hr_status)
            } else {
                cfg.hr_source.clone()
            };
            self.tile_hr.set_status(
                if osc.running { "warn" } else { "muted" },
                "",
                "-- BPM",
                &st_lbl,
            );
        }

        if osc.running {
            let sub = if osc.packets_sent > 0 {
                format!("{} msg", osc.packets_sent)
            } else {
                String::new()
            };
            self.tile_osc
                .set_status("ok", "LIVE", &tr(&lang, "home.st_on"), &sub);
            self.tile_osc
                .btn_action
                .set_label(&tr(&lang, "home.btn_turn_off"));
        } else {
            self.tile_osc
                .set_status("muted", "", &tr(&lang, "home.st_off"), "");
            self.tile_osc
                .btn_action
                .set_label(&tr(&lang, "home.btn_turn_on"));
        }
    }

    fn on_fix_clicked(&self) {
        if self.fixing.get() {
            return;
        }
        let (target_fixes, lang) = {
            let s = self.st.borrow();
            let failed: HashSet<String> = s
                .checks
                .iter()
                .filter(|c| c.status != "ok")
                .map(|c| c.check_id.clone())
                .collect();
            let fixable: HashSet<&str> = [
                "wivrn",
                "wivrn_rt",
                "firewall",
                "rapl",
                "steam",
                "wivrn_hook",
                "headset_tools",
            ]
            .into_iter()
            .collect();
            let wivrn_err = s
                .checks
                .iter()
                .any(|c| c.check_id == "wivrn" && c.status == "error");
            let mut targets: HashSet<String> = failed
                .into_iter()
                .filter(|k| fixable.contains(k.as_str()))
                .collect();
            if wivrn_err {
                targets.remove("wivrn");
            }
            (targets, s.lang.clone())
        };

        if target_fixes.is_empty() {
            (self.cb.on_open_wizard)();
            return;
        }

        self.fixing.set(true);
        self.btn_fix_all.set_sensitive(false);
        self.btn_fix_all.set_label(&tr(&lang, "home.fixing"));

        let cfg = (self.cb.get_cfg)();
        let this = self.clone();
        spawn_bg(
            move || {
                let mut msgs = Vec::new();
                let mut all_ok = true;
                if target_fixes.contains("firewall") {
                    let (ok, m) = open_wivrn_firewall_ports();
                    all_ok &= ok;
                    msgs.push(m);
                }
                if target_fixes.contains("rapl") {
                    let (ok, m) = apply_rapl_permission_fix();
                    all_ok &= ok;
                    msgs.push(m);
                }
                if target_fixes.contains("wivrn_rt") {
                    let (ok, m) = grant_wivrn_cap_sys_nice(None);
                    all_ok &= ok;
                    msgs.push(m);
                }
                if target_fixes.contains("headset_tools") {
                    let (ok, m) = install_scrcpy(&|_| {}, None);
                    all_ok &= ok;
                    msgs.push(m);
                }
                if target_fixes.contains("steam") || target_fixes.contains("wivrn") {
                    if find_xrizer_dir().is_none() && target_fixes.contains("steam") {
                        let (ok, m) = install_xrizer(&|_| {}, None);
                        all_ok &= ok;
                        msgs.push(m);
                    }
                    let (ok, m) = configure_vr_games_isolation(&cfg, &|_| {});
                    all_ok &= ok;
                    msgs.push(m);
                }
                if target_fixes.contains("wivrn_hook") {
                    let (ok, m) = write_compact_wivrn_session_sh(&cfg, None);
                    all_ok &= ok;
                    msgs.push(m);
                }
                let joined = msgs
                    .into_iter()
                    .filter(|m| !m.is_empty())
                    .collect::<Vec<_>>()
                    .join(" | ");
                (all_ok, if joined.is_empty() { "OK".into() } else { joined })
            },
            move |(ok, msg)| {
                this.fixing.set(false);
                let lang = this.st.borrow().lang.clone();
                this.btn_fix_all.set_sensitive(true);
                this.btn_fix_all.set_label(&tr(&lang, "home.fix_one_click"));
                (this.cb.append_log)(format!("QuickFix ({}): {msg}", if ok { "OK" } else { "WARN" }));
                if !ok {
                    (this.cb.on_open_wizard)();
                }
                this.run_checks();
            },
        );
    }
}
