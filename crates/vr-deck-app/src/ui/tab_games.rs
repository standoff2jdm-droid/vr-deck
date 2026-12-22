//! Moonlight-style VR Games card deck with cover art, SVG icons, Steam sync, and per-game isolation.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk4::cairo;
use gtk4::gdk_pixbuf;
use gtk4::gio;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use sha2::{Digest, Sha256};
use vr_deck_core::config::AppConfig;
use vr_deck_core::games::{
    apply_game_steam_launch_options, build_steam_launch_options, discover_steam_games,
    is_global_openvr_polluted, is_steam_running, load_games, make_game_from_steam, save_games,
    sync_discovered_vr_games, DiscoveredSteamApp, GameEntry,
};
use vr_deck_core::i18n::{tr, tr_fmt};

use super::icons::{set_image_svg, svg_image};
use super::theme::{parse_hex_rgb, theme_tokens};
use super::widgets::{
    copy_to_clipboard, make_card_box, make_icon_button, spawn_bg, StatusPill, ToggleRow,
};

const RUNTIME_KEYS: [&str; 4] = ["xrizer", "openxr", "opencomposite", "none"];
const FILTER_KEYS: [&str; 4] = ["all", "vr", "steam", "custom"];

#[derive(Clone)]
pub struct GamesCallbacks {
    pub get_cfg: Rc<dyn Fn() -> AppConfig>,
    pub append_log: Rc<dyn Fn(String)>,
    pub on_launch_game: Rc<dyn Fn(GameEntry)>,
    pub on_games_changed: Rc<dyn Fn()>,
    pub on_isolate: Rc<dyn Fn()>,
    pub on_sync_steam_restart: Rc<dyn Fn()>,
    pub get_parent_window: Rc<dyn Fn() -> Option<gtk4::Window>>,
}

fn hsl_to_rgb(h_deg: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h = (h_deg / 60.0) % 6.0;
    let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
    let (r1, g1, b1) = match h as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    (r1 + m, g1 + m, b1 + m)
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, pi / 2.0);
    cr.arc(x + r, y + h - r, r, pi / 2.0, pi);
    cr.arc(x + r, y + r, r, pi, 3.0 * pi / 2.0);
    cr.close_path();
}

fn rounded_top_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.move_to(x, y + h);
    cr.line_to(x, y + r);
    cr.arc(x + r, y + r, r, pi, 3.0 * pi / 2.0);
    cr.arc(x + w - r, y + r, r, -pi / 2.0, 0.0);
    cr.line_to(x + w, y + h);
    cr.close_path();
}

fn build_game_card_widget(
    game: GameEntry,
    lang: String,
    running: bool,
    on_play: Rc<dyn Fn(String)>,
    on_settings: Rc<dyn Fn(String)>,
) -> gtk4::Box {
    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    card.add_css_class("game-card");
    card.set_size_request(192, -1);

    // Cover poster DrawingArea
    let cover = gtk4::DrawingArea::new();
    cover.set_content_width(190);
    cover.set_content_height(222);

    let pixbuf = if !game.cover_path.is_empty() && Path::new(&game.cover_path).is_file() {
        gdk_pixbuf::Pixbuf::from_file(&game.cover_path).ok()
    } else {
        None
    };

    let game_name = game.name.clone();
    let game_rt = game.vr_runtime.clone();
    let rt_text = tr(&lang, &format!("games.rt_{game_rt}"));
    let run_text = tr(&lang, "games.running");

    cover.set_draw_func(move |_area, cr, width, height| {
        let w = width as f64;
        let h = height as f64;
        cr.save().ok();
        rounded_top_rect(cr, 0.0, 0.0, w, h, 11.0);
        cr.clip();

        if let Some(ref pb) = pixbuf {
            let pw = pb.width() as f64;
            let ph = pb.height() as f64;
            if pw > 0.0 && ph > 0.0 {
                let scale = (w / pw).max(h / ph);
                let sw = pw * scale;
                let sh = ph * scale;
                let ox = (w - sw) / 2.0;
                let oy = (h - sh) / 2.0;
                cr.save().ok();
                cr.translate(ox, oy);
                cr.scale(scale, scale);
                cr.set_source_pixbuf(pb, 0.0, 0.0);
                let _ = cr.paint();
                cr.restore().ok();
            }
        } else {
            let digest = Sha256::digest(game_name.as_bytes());
            let hue1 = (digest[0] as f64 * 360.0) / 256.0;
            let hue2 = (hue1 + 38.0) % 360.0;
            let (r1, g1, b1) = hsl_to_rgb(hue1, 0.43, 0.24);
            let (r2, g2, b2) = hsl_to_rgb(hue2, 0.49, 0.14);
            let grad = cairo::LinearGradient::new(0.0, 0.0, w, h);
            grad.add_color_stop_rgb(0.0, r1, g1, b1);
            grad.add_color_stop_rgb(1.0, r2, g2, b2);
            let _ = cr.set_source(&grad);
            let _ = cr.paint();

            let initials: String = game_name
                .split_whitespace()
                .take(2)
                .filter_map(|word| word.chars().next())
                .collect::<String>()
                .to_uppercase();
            let init_txt = if initials.is_empty() { "VR" } else { &initials };
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.22);
            cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
            cr.set_font_size(42.0);
            if let Ok(ext) = cr.text_extents(init_txt) {
                cr.move_to((w - ext.width()) / 2.0, h * 0.48);
                let _ = cr.show_text(init_txt);
            }

            cr.set_source_rgba(1.0, 1.0, 1.0, 0.92);
            cr.set_font_size(13.0);
            let short_name: String = if game_name.chars().count() > 20 {
                format!("{}…", game_name.chars().take(19).collect::<String>())
            } else {
                game_name.clone()
            };
            if let Ok(ext) = cr.text_extents(&short_name) {
                cr.move_to(((w - ext.width()) / 2.0).max(8.0), h - 24.0);
                let _ = cr.show_text(&short_name);
            }
        }

        // Bottom dark scrim
        let scrim = cairo::LinearGradient::new(0.0, h - 52.0, 0.0, h);
        scrim.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
        scrim.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.56);
        let _ = cr.set_source(&scrim);
        cr.rectangle(0.0, h - 52.0, w, 52.0);
        let _ = cr.fill();

        // Top-left runtime badge
        let t = theme_tokens();
        let (bg_hex, fg_hex) = match game_rt.as_str() {
            "xrizer" => (t.info_bg, t.info_fg),
            "openxr" => (t.ok_bg, t.ok_fg),
            "opencomposite" => (t.warn_bg, t.warn_fg),
            _ => (t.card_alt, t.muted),
        };
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
        cr.set_font_size(10.5);
        let bw = cr
            .text_extents(&rt_text)
            .map(|e| e.width() + 14.0)
            .unwrap_or(54.0);
        let bh = 20.0;
        let (bgr, bgg, bgb) = parse_hex_rgb(bg_hex);
        rounded_rect(cr, 8.0, 8.0, bw, bh, 6.0);
        cr.set_source_rgba(bgr, bgg, bgb, 0.92);
        let _ = cr.fill();
        let (fgr, fgg, fgb) = parse_hex_rgb(fg_hex);
        cr.set_source_rgb(fgr, fgg, fgb);
        cr.move_to(15.0, 21.5);
        let _ = cr.show_text(&rt_text);

        // Top-right RUNNING badge
        if running {
            let rw = cr
                .text_extents(&run_text)
                .map(|e| e.width() + 14.0)
                .unwrap_or(56.0);
            rounded_rect(cr, w - rw - 8.0, 8.0, rw, bh, 6.0);
            cr.set_source_rgba(16.0 / 255.0, 185.0 / 255.0, 129.0 / 255.0, 0.94);
            let _ = cr.fill();
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.move_to(w - rw - 1.0, 21.5);
            let _ = cr.show_text(&run_text);
        }
        cr.restore().ok();
    });

    // Click on cover launches game
    let gesture = gtk4::GestureClick::new();
    let gid_cov = game.id.clone();
    let play_cov = on_play.clone();
    gesture.connect_released(move |_, _, _, _| play_cov(gid_cov.clone()));
    cover.add_controller(gesture);
    card.append(&cover);

    // Card footer
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 5);
    body.set_margin_start(10);
    body.set_margin_end(10);
    body.set_margin_bottom(10);

    let lbl_title = gtk4::Label::new(Some(&game.name));
    lbl_title.add_css_class("game-card-title");
    lbl_title.set_xalign(0.0);
    lbl_title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    lbl_title.set_max_width_chars(18);
    lbl_title.set_tooltip_text(Some(&game.name));
    body.append(&lbl_title);

    let mut meta = vec![if game.source == "steam" { "Steam" } else { "Custom" }];
    if game.use_osc {
        meta.push("OSC");
    }
    if game.use_slimevr {
        meta.push("FBT");
    }
    if game.auto_launch_on_connect {
        meta.push("Auto");
    }
    let lbl_meta = gtk4::Label::new(Some(&meta.join(" · ")));
    lbl_meta.add_css_class("muted");
    lbl_meta.set_xalign(0.0);
    body.append(&lbl_meta);

    let t = theme_tokens();
    let btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let (btn_play, _img_p, _lbl_p) =
        make_icon_button("play", &tr(&lang, "games.play"), t.accent_text, 13);
    btn_play.add_css_class("primary-btn");
    btn_play.set_hexpand(true);
    let gid_play = game.id.clone();
    btn_play.connect_clicked(move |_| on_play(gid_play.clone()));

    let btn_gear = gtk4::Button::new();
    btn_gear.add_css_class("icon-btn");
    btn_gear.set_child(Some(&svg_image("gear", t.text_sec, 16)));
    btn_gear.set_tooltip_text(Some(&tr(&lang, "games.settings_tip")));
    let gid_gear = game.id.clone();
    btn_gear.connect_clicked(move |_| on_settings(gid_gear.clone()));

    btns.append(&btn_play);
    btns.append(&btn_gear);
    body.append(&btns);
    card.append(&body);

    card
}

fn open_file_picker(
    parent: Option<&gtk4::Window>,
    title: &str,
    images_only: bool,
    on_picked: impl Fn(String) + 'static,
) {
    let dlg = gtk4::FileDialog::builder().title(title).build();
    if images_only {
        let filter = gtk4::FileFilter::new();
        filter.set_name(Some("Images"));
        for pat in ["*.png", "*.jpg", "*.jpeg", "*.webp"] {
            filter.add_pattern(pat);
        }
        let filters = gio::ListStore::new::<gtk4::FileFilter>();
        filters.append(&filter);
        dlg.set_filters(Some(&filters));
    }
    dlg.open(parent, gio::Cancellable::NONE, move |res| {
        if let Ok(file) = res {
            if let Some(path) = file.path() {
                on_picked(path.to_string_lossy().to_string());
            }
        }
    });
}

fn open_game_settings_dialog(
    parent: Option<&gtk4::Window>,
    game: GameEntry,
    lang: &str,
    cfg: AppConfig,
    on_save: impl Fn(GameEntry) + 'static,
    on_delete: impl Fn(String) + 'static,
) {
    let win = adw::Window::new();
    if let Some(p) = parent {
        win.set_transient_for(Some(p));
    }
    win.set_modal(true);
    win.set_title(Some(&tr_fmt(lang, "gset.title", &[("name", &game.name)])));
    win.set_default_size(580, 620);

    let outer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let hdr = adw::HeaderBar::new();
    hdr.add_css_class("vr-header");
    outer.append(&hdr);

    let scroll = gtk4::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk4::PolicyType::Never);
    scroll.set_vexpand(true);

    let lay = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    lay.set_margin_start(18);
    lay.set_margin_end(18);
    lay.set_margin_top(14);
    lay.set_margin_bottom(14);

    let grid = gtk4::Grid::new();
    grid.set_row_spacing(9);
    grid.set_column_spacing(10);

    let mut row_i = 0;
    let ed_name = gtk4::Entry::new();
    ed_name.set_text(&game.name);
    ed_name.set_hexpand(true);
    grid.attach(&gtk4::Label::new(Some(&tr(lang, "gset.name"))), 0, row_i, 1, 1);
    grid.attach(&ed_name, 1, row_i, 1, 1);
    row_i += 1;

    let cover_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let ed_cover = gtk4::Entry::new();
    ed_cover.set_text(&game.cover_path);
    ed_cover.set_hexpand(true);
    let btn_cover = gtk4::Button::with_label(&tr(lang, "gset.cover_browse"));
    btn_cover.add_css_class("vr-btn");
    cover_row.append(&ed_cover);
    cover_row.append(&btn_cover);
    grid.attach(&gtk4::Label::new(Some(&tr(lang, "gset.cover"))), 0, row_i, 1, 1);
    grid.attach(&cover_row, 1, row_i, 1, 1);
    row_i += 1;

    let dd_runtime = gtk4::DropDown::from_strings(&[
        &tr(lang, "gset.rt_xrizer_opt"),
        &tr(lang, "gset.rt_openxr_opt"),
        &tr(lang, "gset.rt_oc_opt"),
        &tr(lang, "gset.rt_none_opt"),
    ]);
    dd_runtime.set_hexpand(true);
    let rt_idx = RUNTIME_KEYS
        .iter()
        .position(|&k| k == game.vr_runtime)
        .unwrap_or(0) as u32;
    dd_runtime.set_selected(rt_idx);
    grid.attach(&gtk4::Label::new(Some(&tr(lang, "gset.runtime"))), 0, row_i, 1, 1);
    grid.attach(&dd_runtime, 1, row_i, 1, 1);
    row_i += 1;

    let lbl_rt_hint = gtk4::Label::new(None);
    lbl_rt_hint.add_css_class("muted");
    lbl_rt_hint.set_xalign(0.0);
    lbl_rt_hint.set_wrap(true);
    grid.attach(&lbl_rt_hint, 1, row_i, 1, 1);
    row_i += 1;

    let chk_launch_vr = ToggleRow::new(&tr(lang, "gset.launch_vr_uri"));
    chk_launch_vr.set_active(game.launch_in_vr);
    if game.source == "steam" {
        grid.attach(&chk_launch_vr.container, 1, row_i, 1, 1);
        row_i += 1;
    }

    let ed_cmd = gtk4::Entry::new();
    ed_cmd.set_text(&game.launch_cmd);
    ed_cmd.set_hexpand(true);
    if game.source == "custom" {
        grid.attach(
            &gtk4::Label::new(Some(&tr(lang, "gset.launch_cmd"))),
            0,
            row_i,
            1,
            1,
        );
        grid.attach(&ed_cmd, 1, row_i, 1, 1);
        row_i += 1;
    }

    let ed_args = gtk4::Entry::new();
    ed_args.set_text(&game.extra_args);
    ed_args.set_hexpand(true);
    grid.attach(
        &gtk4::Label::new(Some(&tr(lang, "gset.extra_args"))),
        0,
        row_i,
        1,
        1,
    );
    grid.attach(&ed_args, 1, row_i, 1, 1);
    row_i += 1;

    let ed_env = gtk4::Entry::new();
    ed_env.set_text(&game.extra_env);
    ed_env.set_hexpand(true);
    grid.attach(
        &gtk4::Label::new(Some(&tr(lang, "gset.extra_env"))),
        0,
        row_i,
        1,
        1,
    );
    grid.attach(&ed_env, 1, row_i, 1, 1);
    row_i += 1;

    let ed_proc = gtk4::Entry::new();
    ed_proc.set_text(&game.process_match);
    ed_proc.set_hexpand(true);
    grid.attach(
        &gtk4::Label::new(Some(&tr(lang, "gset.process_match"))),
        0,
        row_i,
        1,
        1,
    );
    grid.attach(&ed_proc, 1, row_i, 1, 1);
    row_i += 1;

    let ed_companion = gtk4::Entry::new();
    ed_companion.set_text(&game.companion_cmd);
    ed_companion.set_hexpand(true);
    grid.attach(
        &gtk4::Label::new(Some(&tr(lang, "gset.companion"))),
        0,
        row_i,
        1,
        1,
    );
    grid.attach(&ed_companion, 1, row_i, 1, 1);
    lay.append(&grid);

    // Stack card
    let (stack_card, sc_in) = make_card_box(8);
    let lbl_st = gtk4::Label::new(Some(&tr(lang, "gset.stack_title")));
    lbl_st.add_css_class("card-title");
    lbl_st.set_xalign(0.0);
    sc_in.append(&lbl_st);

    let chk_wayvr = ToggleRow::new(&tr(lang, "gset.use_wayvr"));
    chk_wayvr.set_active(game.use_wayvr);
    let chk_osc = ToggleRow::new(&tr(lang, "gset.use_osc"));
    chk_osc.set_active(game.use_osc);
    let chk_slimevr = ToggleRow::new(&tr(lang, "gset.use_slimevr"));
    chk_slimevr.set_active(game.use_slimevr);
    let chk_auto_conn = ToggleRow::new(&tr(lang, "gset.auto_on_connect"));
    chk_auto_conn.set_active(game.auto_launch_on_connect);
    for w in [&chk_wayvr, &chk_osc, &chk_slimevr, &chk_auto_conn] {
        sc_in.append(&w.container);
    }
    lay.append(&stack_card);

    // Steam LaunchOptions live preview
    let opts_buf = gtk4::TextBuffer::new(None);
    if game.source == "steam" {
        let sp_hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let lbl_sp = gtk4::Label::new(Some(&tr(lang, "gset.steam_opts_lbl")));
        lbl_sp.add_css_class("muted");
        lbl_sp.set_xalign(0.0);
        lbl_sp.set_hexpand(true);
        let btn_copy = gtk4::Button::with_label(&tr(lang, "gset.copy_opts"));
        btn_copy.add_css_class("vr-btn");
        let buf_copy = opts_buf.clone();
        btn_copy.connect_clicked(move |_| {
            let (s, e) = buf_copy.bounds();
            copy_to_clipboard(buf_copy.text(&s, &e, false).as_str());
        });
        sp_hdr.append(&lbl_sp);
        sp_hdr.append(&btn_copy);
        lay.append(&sp_hdr);

        let tv = gtk4::TextView::with_buffer(&opts_buf);
        tv.add_css_class("log-view");
        tv.set_editable(false);
        tv.set_wrap_mode(gtk4::WrapMode::WordChar);
        tv.set_left_margin(8);
        tv.set_right_margin(8);
        tv.set_top_margin(6);
        tv.set_bottom_margin(6);
        let sc = gtk4::ScrolledWindow::new();
        sc.add_css_class("log-frame");
        sc.set_min_content_height(76);
        sc.set_child(Some(&tv));
        lay.append(&sc);
    }

    scroll.set_child(Some(&lay));
    outer.append(&scroll);

    // Footer buttons
    let foot = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    foot.set_margin_start(18);
    foot.set_margin_end(18);
    foot.set_margin_top(10);
    foot.set_margin_bottom(14);
    let btn_del = gtk4::Button::with_label(&tr(lang, "gset.delete"));
    btn_del.add_css_class("danger-btn");
    let sp = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    sp.set_hexpand(true);
    let btn_cancel = gtk4::Button::with_label(&tr(lang, "gset.cancel"));
    btn_cancel.add_css_class("vr-btn");
    let btn_save = gtk4::Button::with_label(&tr(lang, "gset.save"));
    btn_save.add_css_class("primary-btn");
    foot.append(&btn_del);
    foot.append(&sp);
    foot.append(&btn_cancel);
    foot.append(&btn_save);
    outer.append(&foot);
    win.set_content(Some(&outer));

    let base_game = Rc::new(game);
    let build_draft = {
        let base_game = base_game.clone();
        let ed_name = ed_name.clone();
        let ed_cover = ed_cover.clone();
        let dd_runtime = dd_runtime.clone();
        let chk_launch_vr = chk_launch_vr.clone();
        let ed_cmd = ed_cmd.clone();
        let ed_args = ed_args.clone();
        let ed_env = ed_env.clone();
        let ed_proc = ed_proc.clone();
        let ed_companion = ed_companion.clone();
        let chk_wayvr = chk_wayvr.clone();
        let chk_osc = chk_osc.clone();
        let chk_slimevr = chk_slimevr.clone();
        let chk_auto_conn = chk_auto_conn.clone();
        Rc::new(move || {
            let mut g = (*base_game).clone();
            let nm = ed_name.text().trim().to_string();
            if !nm.is_empty() {
                g.name = nm;
            }
            g.cover_path = ed_cover.text().trim().to_string();
            g.vr_runtime = RUNTIME_KEYS
                .get(dd_runtime.selected() as usize)
                .copied()
                .unwrap_or("xrizer")
                .to_string();
            g.launch_in_vr = chk_launch_vr.is_active();
            if g.source == "custom" {
                g.launch_cmd = ed_cmd.text().trim().to_string();
            }
            g.extra_args = ed_args.text().trim().to_string();
            g.extra_env = ed_env.text().trim().to_string();
            g.process_match = ed_proc.text().trim().to_string();
            g.companion_cmd = ed_companion.text().trim().to_string();
            g.use_wayvr = chk_wayvr.is_active();
            g.use_osc = chk_osc.is_active();
            g.use_slimevr = chk_slimevr.is_active();
            g.auto_launch_on_connect = chk_auto_conn.is_active();
            g.sanitized()
        })
    };

    let sync_preview = {
        let build_draft = build_draft.clone();
        let dd_runtime = dd_runtime.clone();
        let lbl_rt_hint = lbl_rt_hint.clone();
        let opts_buf = opts_buf.clone();
        let lang_s = lang.to_string();
        let is_steam = base_game.source == "steam";
        Rc::new(move || {
            let rt = RUNTIME_KEYS
                .get(dd_runtime.selected() as usize)
                .copied()
                .unwrap_or("xrizer");
            let key = match rt {
                "openxr" => "gset.rt_hint_openxr",
                "opencomposite" => "gset.rt_hint_oc",
                "none" => "gset.rt_hint_none",
                _ => "gset.rt_hint_xrizer",
            };
            lbl_rt_hint.set_text(&tr(&lang_s, key));
            if is_steam {
                let draft = build_draft();
                let opts = build_steam_launch_options(&draft, "", Some(&cfg));
                opts_buf.set_text(if opts.is_empty() {
                    "(default Steam launch)"
                } else {
                    &opts
                });
            }
        })
    };
    sync_preview();

    {
        let sp = sync_preview.clone();
        dd_runtime.connect_selected_notify(move |_| sp());
        let sp = sync_preview.clone();
        ed_args.connect_changed(move |_| sp());
        let sp = sync_preview.clone();
        ed_env.connect_changed(move |_| sp());
    }

    {
        let win_c = win.clone();
        let ed_cov = ed_cover.clone();
        let title = tr(lang, "gset.cover");
        btn_cover.connect_clicked(move |_| {
            let ed_c = ed_cov.clone();
            open_file_picker(
                Some(win_c.upcast_ref::<gtk4::Window>()),
                &title,
                true,
                move |p| ed_c.set_text(&p),
            );
        });
    }

    {
        let win_c = win.clone();
        let gid = base_game.id.clone();
        btn_del.connect_clicked(move |_| {
            on_delete(gid.clone());
            win_c.close();
        });
    }

    {
        let win_c = win.clone();
        btn_cancel.connect_clicked(move |_| win_c.close());
    }

    {
        let win_c = win.clone();
        let build_draft = build_draft.clone();
        btn_save.connect_clicked(move |_| {
            let updated = build_draft();
            on_save(updated);
            win_c.close();
        });
    }

    win.present();
}

fn open_add_game_dialog(
    parent: Option<&gtk4::Window>,
    existing_ids: HashSet<String>,
    discovered: Vec<DiscoveredSteamApp>,
    default_companion: String,
    lang: &str,
    on_created: impl Fn(GameEntry) + 'static,
) {
    let apps: Rc<Vec<DiscoveredSteamApp>> = Rc::new(
        discovered
            .into_iter()
            .filter(|a| !existing_ids.contains(&format!("steam:{}", a.appid)))
            .collect(),
    );

    let win = adw::Window::new();
    if let Some(p) = parent {
        win.set_transient_for(Some(p));
    }
    win.set_modal(true);
    win.set_title(Some(&tr(lang, "gadd.title")));
    win.set_default_size(560, 480);

    let outer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let hdr = adw::HeaderBar::new();
    hdr.add_css_class("vr-header");
    outer.append(&hdr);

    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    root.set_margin_start(16);
    root.set_margin_end(16);
    root.set_margin_top(12);
    root.set_margin_bottom(14);

    let stack = gtk4::Stack::new();
    stack.set_vexpand(true);
    let switcher = gtk4::StackSwitcher::new();
    switcher.set_stack(Some(&stack));
    switcher.set_halign(gtk4::Align::Start);
    root.append(&switcher);

    // Tab 1: Steam Library
    let steam_page = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    let lbl_sh = gtk4::Label::new(Some(&tr(lang, "gadd.steam_hint")));
    lbl_sh.add_css_class("muted");
    lbl_sh.set_xalign(0.0);
    lbl_sh.set_wrap(true);
    steam_page.append(&lbl_sh);

    let ed_steam_search = gtk4::Entry::new();
    ed_steam_search.set_placeholder_text(Some(&tr(lang, "games.search_ph")));
    steam_page.append(&ed_steam_search);

    let list_scroll = gtk4::ScrolledWindow::new();
    list_scroll.add_css_class("log-frame");
    list_scroll.set_vexpand(true);
    let list_box = gtk4::ListBox::new();
    list_box.set_selection_mode(gtk4::SelectionMode::Single);
    list_scroll.set_child(Some(&list_box));
    steam_page.append(&list_scroll);

    let steam_rt_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    steam_rt_row.append(&gtk4::Label::new(Some(&tr(lang, "gset.runtime"))));
    let dd_steam_rt = gtk4::DropDown::from_strings(&[
        &tr(lang, "gset.rt_xrizer_opt"),
        &tr(lang, "gset.rt_openxr_opt"),
        &tr(lang, "gset.rt_oc_opt"),
        &tr(lang, "gset.rt_none_opt"),
    ]);
    dd_steam_rt.set_hexpand(true);
    steam_rt_row.append(&dd_steam_rt);
    steam_page.append(&steam_rt_row);
    stack.add_titled(&steam_page, Some("steam"), &tr(lang, "gadd.tab_steam"));

    // Tab 2: Custom Game
    let custom_page = gtk4::Grid::new();
    custom_page.set_row_spacing(10);
    custom_page.set_column_spacing(10);
    custom_page.set_margin_top(6);

    let ed_custom_name = gtk4::Entry::new();
    ed_custom_name.set_placeholder_text(Some(&tr(lang, "gadd.custom_name_ph")));
    ed_custom_name.set_hexpand(true);
    custom_page.attach(&gtk4::Label::new(Some(&tr(lang, "gset.name"))), 0, 0, 1, 1);
    custom_page.attach(&ed_custom_name, 1, 0, 1, 1);

    let cmd_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let ed_custom_cmd = gtk4::Entry::new();
    ed_custom_cmd.set_placeholder_text(Some(&tr(lang, "gadd.custom_cmd_ph")));
    ed_custom_cmd.set_hexpand(true);
    let btn_exe = gtk4::Button::with_label(&tr(lang, "gadd.browse_exe"));
    btn_exe.add_css_class("vr-btn");
    cmd_row.append(&ed_custom_cmd);
    cmd_row.append(&btn_exe);
    custom_page.attach(
        &gtk4::Label::new(Some(&tr(lang, "gset.launch_cmd"))),
        0,
        1,
        1,
        1,
    );
    custom_page.attach(&cmd_row, 1, 1, 1, 1);

    let cov_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let ed_custom_cover = gtk4::Entry::new();
    ed_custom_cover.set_hexpand(true);
    let btn_cov = gtk4::Button::with_label(&tr(lang, "gset.cover_browse"));
    btn_cov.add_css_class("vr-btn");
    cov_row.append(&ed_custom_cover);
    cov_row.append(&btn_cov);
    custom_page.attach(&gtk4::Label::new(Some(&tr(lang, "gset.cover"))), 0, 2, 1, 1);
    custom_page.attach(&cov_row, 1, 2, 1, 1);

    let dd_custom_rt = gtk4::DropDown::from_strings(&[
        &tr(lang, "gset.rt_xrizer_opt"),
        &tr(lang, "gset.rt_openxr_opt"),
        &tr(lang, "gset.rt_oc_opt"),
        &tr(lang, "gset.rt_none_opt"),
    ]);
    dd_custom_rt.set_hexpand(true);
    custom_page.attach(
        &gtk4::Label::new(Some(&tr(lang, "gset.runtime"))),
        0,
        3,
        1,
        1,
    );
    custom_page.attach(&dd_custom_rt, 1, 3, 1, 1);
    stack.add_titled(&custom_page, Some("custom"), &tr(lang, "gadd.tab_custom"));
    root.append(&stack);

    // Footer
    let foot = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let sp = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    sp.set_hexpand(true);
    let btn_cancel = gtk4::Button::with_label(&tr(lang, "gset.cancel"));
    btn_cancel.add_css_class("vr-btn");
    let btn_add = gtk4::Button::with_label(&tr(lang, "gadd.add_confirm"));
    btn_add.add_css_class("primary-btn");
    foot.append(&sp);
    foot.append(&btn_cancel);
    foot.append(&btn_add);
    root.append(&foot);

    outer.append(&root);
    win.set_content(Some(&outer));

    let filtered_indices: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    let populate_list = {
        let apps = apps.clone();
        let list_box = list_box.clone();
        let ed_steam_search = ed_steam_search.clone();
        let filtered_indices = filtered_indices.clone();
        let lang_s = lang.to_string();
        Rc::new(move || {
            while let Some(ch) = list_box.first_child() {
                list_box.remove(&ch);
            }
            let q = ed_steam_search.text().trim().to_ascii_lowercase();
            let mut idxs = Vec::new();
            for (i, a) in apps.iter().enumerate() {
                if q.is_empty()
                    || a.name.to_ascii_lowercase().contains(&q)
                    || a.appid.contains(&q)
                {
                    idxs.push(i);
                }
            }
            if idxs.is_empty() {
                let lbl = gtk4::Label::new(Some(&tr(&lang_s, "gadd.steam_empty")));
                lbl.add_css_class("muted");
                lbl.set_margin_top(12);
                lbl.set_margin_bottom(12);
                let row = gtk4::ListBoxRow::new();
                row.set_selectable(false);
                row.set_child(Some(&lbl));
                list_box.append(&row);
            } else {
                let vr_tag = tr(&lang_s, "gadd.badge_vr");
                let flat_tag = tr(&lang_s, "gadd.badge_flat");
                for &i in &idxs {
                    let a = &apps[i];
                    let tag = if a.is_vr { &vr_tag } else { &flat_tag };
                    let lbl = gtk4::Label::new(Some(&format!(
                        "[{tag}] {}  (AppID {})",
                        a.name, a.appid
                    )));
                    lbl.set_xalign(0.0);
                    lbl.set_margin_start(8);
                    lbl.set_margin_end(8);
                    lbl.set_margin_top(6);
                    lbl.set_margin_bottom(6);
                    let row = gtk4::ListBoxRow::new();
                    row.set_child(Some(&lbl));
                    list_box.append(&row);
                }
                if let Some(first) = list_box.row_at_index(0) {
                    list_box.select_row(Some(&first));
                }
            }
            *filtered_indices.borrow_mut() = idxs;
        })
    };
    populate_list();

    {
        let pop = populate_list.clone();
        ed_steam_search.connect_changed(move |_| pop());
    }

    {
        let win_c = win.clone();
        let ed_cmd_c = ed_custom_cmd.clone();
        let ed_name_c = ed_custom_name.clone();
        let title = tr(lang, "gset.launch_cmd");
        btn_exe.connect_clicked(move |_| {
            let ec = ed_cmd_c.clone();
            let en = ed_name_c.clone();
            open_file_picker(
                Some(win_c.upcast_ref::<gtk4::Window>()),
                &title,
                false,
                move |p| {
                    ec.set_text(&p);
                    if en.text().trim().is_empty() {
                        if let Some(stem) = Path::new(&p).file_stem().and_then(|s| s.to_str()) {
                            en.set_text(stem);
                        }
                    }
                },
            );
        });
    }

    {
        let win_c = win.clone();
        let ed_cov_c = ed_custom_cover.clone();
        let title = tr(lang, "gset.cover");
        btn_cov.connect_clicked(move |_| {
            let ec = ed_cov_c.clone();
            open_file_picker(
                Some(win_c.upcast_ref::<gtk4::Window>()),
                &title,
                true,
                move |p| ec.set_text(&p),
            );
        });
    }

    {
        let win_c = win.clone();
        btn_cancel.connect_clicked(move |_| win_c.close());
    }

    let on_created_rc = Rc::new(on_created);
    let confirm = {
        let win_c = win.clone();
        let stack = stack.clone();
        let list_box = list_box.clone();
        let apps = apps.clone();
        let filtered_indices = filtered_indices.clone();
        let dd_steam_rt = dd_steam_rt.clone();
        let ed_custom_name = ed_custom_name.clone();
        let ed_custom_cmd = ed_custom_cmd.clone();
        let ed_custom_cover = ed_custom_cover.clone();
        let dd_custom_rt = dd_custom_rt.clone();
        let on_created_rc = on_created_rc.clone();
        Rc::new(move || {
            if stack.visible_child_name().as_deref() == Some("steam") {
                if let Some(row) = list_box.selected_row() {
                    let row_i = row.index();
                    if row_i >= 0 {
                        if let Some(&app_i) = filtered_indices.borrow().get(row_i as usize) {
                            let app = &apps[app_i];
                            let mut entry = make_game_from_steam(app, &default_companion);
                            entry.vr_runtime = RUNTIME_KEYS
                                .get(dd_steam_rt.selected() as usize)
                                .copied()
                                .unwrap_or("xrizer")
                                .to_string();
                            on_created_rc(entry.sanitized());
                            win_c.close();
                        }
                    }
                }
            } else {
                let name = ed_custom_name.text().trim().to_string();
                let cmd = ed_custom_cmd.text().trim().to_string();
                if name.is_empty() || cmd.is_empty() {
                    return;
                }
                let ts = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let entry = GameEntry {
                    id: format!("custom:{:08x}", (ts & 0xffff_ffff) as u32),
                    name,
                    source: "custom".into(),
                    launch_cmd: cmd,
                    vr_runtime: RUNTIME_KEYS
                        .get(dd_custom_rt.selected() as usize)
                        .copied()
                        .unwrap_or("xrizer")
                        .to_string(),
                    cover_path: ed_custom_cover.text().trim().to_string(),
                    ..Default::default()
                };
                on_created_rc(entry.sanitized());
                win_c.close();
            }
        })
    };

    {
        let conf = confirm.clone();
        btn_add.connect_clicked(move |_| conf());
    }
    {
        let conf = confirm.clone();
        list_box.connect_row_activated(move |_, _| conf());
    }

    win.present();
}

struct GamesState {
    lang: String,
    filter_key: String,
    games: Vec<GameEntry>,
    running_ids: HashSet<String>,
    discovered_cache: Vec<DiscoveredSteamApp>,
    steam_needs_restart: bool,
}

#[derive(Clone)]
pub struct GamesTab {
    pub root: gtk4::Box,
    cb: GamesCallbacks,
    st: Rc<RefCell<GamesState>>,
    lbl_title: gtk4::Label,
    pill_count: StatusPill,
    btn_scan: gtk4::Button,
    img_scan: gtk4::Image,
    lbl_scan: gtk4::Label,
    btn_add: gtk4::Button,
    img_add: gtk4::Image,
    lbl_add: gtk4::Label,
    ed_search: gtk4::Entry,
    filter_btns: Rc<HashMap<&'static str, gtk4::Button>>,
    iso_banner: gtk4::Box,
    lbl_iso: gtk4::Label,
    btn_iso: gtk4::Button,
    steam_banner: gtk4::Box,
    lbl_steam_hint: gtk4::Label,
    btn_sync_steam: gtk4::Button,
    flow: gtk4::FlowBox,
    empty_card: gtk4::Box,
    lbl_empty_title: gtk4::Label,
    lbl_empty_sub: gtk4::Label,
    btn_empty_scan: gtk4::Button,
    scanning: Rc<Cell<bool>>,
}

impl GamesTab {
    pub fn new(cb: GamesCallbacks) -> Self {
        let outer = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        outer.add_css_class("scroll-body");
        outer.set_margin_start(20);
        outer.set_margin_end(20);
        outer.set_margin_top(18);
        outer.set_margin_bottom(16);
        outer.set_hexpand(true);
        outer.set_vexpand(true);

        let t = theme_tokens();

        // Page header
        let hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let lbl_title = gtk4::Label::new(None);
        lbl_title.add_css_class("page-title");
        lbl_title.set_xalign(0.0);
        let pill_count = StatusPill::new("0", "muted");
        let sp = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        sp.set_hexpand(true);

        let (btn_scan, img_scan, lbl_scan) = make_icon_button("refresh", "Scan", t.text_sec, 14);
        btn_scan.add_css_class("vr-btn");
        btn_scan.set_valign(gtk4::Align::Center);
        let (btn_add, img_add, lbl_add) = make_icon_button("plus", "Add", t.accent_text, 14);
        btn_add.add_css_class("primary-btn");
        btn_add.set_valign(gtk4::Align::Center);

        hdr.append(&lbl_title);
        hdr.append(&pill_count.label);
        hdr.append(&sp);
        hdr.append(&btn_scan);
        hdr.append(&btn_add);
        outer.append(&hdr);

        // Search
        let ed_search = gtk4::Entry::new();
        outer.append(&ed_search);

        // Filter chips
        let chips = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let mut filter_btns = HashMap::new();
        for fkey in FILTER_KEYS {
            let btn = gtk4::Button::new();
            btn.add_css_class("filter-chip");
            chips.append(&btn);
            filter_btns.insert(fkey, btn);
        }
        outer.append(&chips);

        // Conditional OpenVR pollution warning banner
        let iso_banner = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        iso_banner.add_css_class("warn-banner");
        iso_banner.set_visible(false);
        let lbl_iso = gtk4::Label::new(None);
        lbl_iso.set_xalign(0.0);
        lbl_iso.set_wrap(true);
        lbl_iso.set_hexpand(true);
        let btn_iso = gtk4::Button::new();
        btn_iso.add_css_class("primary-btn");
        btn_iso.set_valign(gtk4::Align::Center);
        iso_banner.append(&lbl_iso);
        iso_banner.append(&btn_iso);
        outer.append(&iso_banner);

        // Conditional Steam restart info banner
        let steam_banner = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        steam_banner.add_css_class("info-banner");
        steam_banner.set_visible(false);
        let lbl_steam_hint = gtk4::Label::new(None);
        lbl_steam_hint.set_xalign(0.0);
        lbl_steam_hint.set_wrap(true);
        lbl_steam_hint.set_hexpand(true);
        let btn_sync_steam = gtk4::Button::new();
        btn_sync_steam.add_css_class("primary-btn");
        btn_sync_steam.set_valign(gtk4::Align::Center);
        steam_banner.append(&lbl_steam_hint);
        steam_banner.append(&btn_sync_steam);
        outer.append(&steam_banner);

        // Scrollable responsive poster deck
        let scroll = gtk4::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk4::PolicyType::Never);
        scroll.set_hexpand(true);
        scroll.set_vexpand(true);

        let deck_box = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
        let flow = gtk4::FlowBox::new();
        flow.set_selection_mode(gtk4::SelectionMode::None);
        flow.set_column_spacing(16);
        flow.set_row_spacing(16);
        flow.set_homogeneous(false);
        flow.set_min_children_per_line(2);
        flow.set_max_children_per_line(12);
        flow.set_hexpand(true);
        flow.set_valign(gtk4::Align::Start);
        flow.set_halign(gtk4::Align::Start);
        deck_box.append(&flow);

        let (empty_card, ec_in) = make_card_box(10);
        ec_in.set_margin_top(28);
        ec_in.set_margin_bottom(28);
        let lbl_empty_title = gtk4::Label::new(None);
        lbl_empty_title.add_css_class("section-title");
        let lbl_empty_sub = gtk4::Label::new(None);
        lbl_empty_sub.add_css_class("muted");
        lbl_empty_sub.set_wrap(true);
        lbl_empty_sub.set_justify(gtk4::Justification::Center);
        let btn_empty_scan = gtk4::Button::new();
        btn_empty_scan.add_css_class("primary-btn");
        btn_empty_scan.set_halign(gtk4::Align::Center);
        ec_in.append(&lbl_empty_title);
        ec_in.append(&lbl_empty_sub);
        ec_in.append(&btn_empty_scan);
        empty_card.set_visible(false);
        deck_box.append(&empty_card);

        scroll.set_child(Some(&deck_box));
        outer.append(&scroll);

        let initial_games = load_games(None);
        let st = Rc::new(RefCell::new(GamesState {
            lang: "ru".to_string(),
            filter_key: "all".to_string(),
            games: initial_games,
            running_ids: HashSet::new(),
            discovered_cache: Vec::new(),
            steam_needs_restart: false,
        }));

        let this = Self {
            root: outer,
            cb,
            st,
            lbl_title,
            pill_count,
            btn_scan,
            img_scan,
            lbl_scan,
            btn_add,
            img_add,
            lbl_add,
            ed_search,
            filter_btns: Rc::new(filter_btns),
            iso_banner,
            lbl_iso,
            btn_iso,
            steam_banner,
            lbl_steam_hint,
            btn_sync_steam,
            flow,
            empty_card,
            lbl_empty_title,
            lbl_empty_sub,
            btn_empty_scan,
            scanning: Rc::new(Cell::new(false)),
        };

        this.wire_signals();
        this.set_filter("all");
        this.refresh_isolation_banner();
        this
    }

    fn wire_signals(&self) {
        let t = self.clone();
        self.btn_scan.connect_clicked(move |_| t.scan_steam_games());
        let t = self.clone();
        self.btn_empty_scan
            .connect_clicked(move |_| t.scan_steam_games());
        let t = self.clone();
        self.btn_add.connect_clicked(move |_| t.on_add_game());
        let t = self.clone();
        self.ed_search.connect_changed(move |_| t.rebuild_grid());

        for (&fkey, btn) in self.filter_btns.iter() {
            let t = self.clone();
            btn.connect_clicked(move |_| t.set_filter(fkey));
        }

        let cb = self.cb.clone();
        self.btn_iso.connect_clicked(move |_| (cb.on_isolate)());
        let cb = self.cb.clone();
        self.btn_sync_steam
            .connect_clicked(move |_| (cb.on_sync_steam_restart)());
    }

    pub fn games(&self) -> Vec<GameEntry> {
        self.st.borrow().games.clone()
    }

    pub fn set_steam_needs_restart(&self, needed: bool) {
        self.st.borrow_mut().steam_needs_restart = needed;
        self.steam_banner.set_visible(needed);
    }

    pub fn reload_games(&self) {
        self.st.borrow_mut().games = load_games(None);
        self.refresh_isolation_banner();
        self.rebuild_grid();
    }

    pub fn update_running_games(&self, ids: &[String]) {
        let new_set: HashSet<String> = ids.iter().cloned().collect();
        let changed = {
            let mut s = self.st.borrow_mut();
            if s.running_ids != new_set {
                s.running_ids = new_set;
                true
            } else {
                false
            }
        };
        if changed {
            self.rebuild_grid();
        }
    }

    pub fn refresh_theme(&self) {
        let t = theme_tokens();
        set_image_svg(&self.img_scan, "refresh", t.text_sec, 14);
        set_image_svg(&self.img_add, "plus", t.accent_text, 14);
        self.rebuild_grid();
    }

    pub fn retranslate(&self, lang: &str) {
        self.st.borrow_mut().lang = lang.to_string();
        self.lbl_title.set_text(&tr(lang, "games.title"));
        self.lbl_scan.set_text(&tr(
            lang,
            if self.scanning.get() {
                "games.scanning"
            } else {
                "games.scan_btn"
            },
        ));
        self.lbl_add.set_text(&tr(lang, "games.add_btn"));
        self.ed_search
            .set_placeholder_text(Some(&tr(lang, "games.search_ph")));

        for (k, tr_key) in [
            ("all", "games.filter_all"),
            ("vr", "games.filter_vr"),
            ("steam", "games.filter_steam"),
            ("custom", "games.filter_custom"),
        ] {
            if let Some(btn) = self.filter_btns.get(k) {
                btn.set_label(&tr(lang, tr_key));
            }
        }

        self.lbl_iso.set_text(&tr(lang, "games.isolation_warn"));
        self.btn_iso.set_label(&tr(lang, "games.isolate_btn"));
        self.lbl_steam_hint
            .set_text(&tr(lang, "games.steam_sync_hint"));
        self.btn_sync_steam
            .set_label(&tr(lang, "games.sync_steam_btn"));

        self.lbl_empty_title
            .set_text(&tr(lang, "games.empty_title"));
        self.lbl_empty_sub.set_text(&tr(lang, "games.empty_sub"));
        self.btn_empty_scan.set_label(&tr(lang, "games.scan_btn"));

        self.rebuild_grid();
    }

    fn set_filter(&self, key: &str) {
        self.st.borrow_mut().filter_key = key.to_string();
        for (&k, btn) in self.filter_btns.iter() {
            if k == key {
                btn.add_css_class("filter-active");
            } else {
                btn.remove_css_class("filter-active");
            }
        }
        self.rebuild_grid();
    }

    fn refresh_isolation_banner(&self) {
        let (polluted, _reason) = is_global_openvr_polluted();
        self.iso_banner.set_visible(polluted);
        self.steam_banner
            .set_visible(self.st.borrow().steam_needs_restart);
    }

    fn rebuild_grid(&self) {
        while let Some(ch) = self.flow.first_child() {
            self.flow.remove(&ch);
        }

        let q = self.ed_search.text().trim().to_ascii_lowercase();
        let (filtered, total_count, lang, running_ids) = {
            let s = self.st.borrow();
            let list: Vec<GameEntry> = s
                .games
                .iter()
                .filter(|g| {
                    if !q.is_empty()
                        && !g.name.to_ascii_lowercase().contains(&q)
                        && !g.steam_appid.contains(&q)
                    {
                        return false;
                    }
                    match s.filter_key.as_str() {
                        "vr" => g.vr_runtime != "none",
                        "steam" => g.source == "steam",
                        "custom" => g.source == "custom",
                        _ => true,
                    }
                })
                .cloned()
                .collect();
            (list, s.games.len(), s.lang.clone(), s.running_ids.clone())
        };

        self.pill_count
            .set_state("muted", Some(&total_count.to_string()));
        self.empty_card.set_visible(filtered.is_empty());
        self.flow.set_visible(!filtered.is_empty());

        for g in filtered {
            let is_run = running_ids.contains(&g.id);
            let this_p = self.clone();
            let on_play: Rc<dyn Fn(String)> = Rc::new(move |gid| {
                let found = this_p
                    .st
                    .borrow()
                    .games
                    .iter()
                    .find(|x| x.id == gid)
                    .cloned();
                if let Some(entry) = found {
                    (this_p.cb.on_launch_game)(entry);
                }
            });
            let this_s = self.clone();
            let on_settings: Rc<dyn Fn(String)> = Rc::new(move |gid| {
                this_s.on_edit_game(&gid);
            });
            let card = build_game_card_widget(g, lang.clone(), is_run, on_play, on_settings);
            self.flow.insert(&card, -1);
        }
    }

    pub fn scan_steam_games(&self) {
        if self.scanning.get() {
            return;
        }
        self.scanning.set(true);
        let lang = self.st.borrow().lang.clone();
        self.btn_scan.set_sensitive(false);
        self.lbl_scan.set_text(&tr(&lang, "games.scanning"));

        let cur_games = self.st.borrow().games.clone();
        let default_comp = (self.cb.get_cfg)().companion_cmd;
        let this = self.clone();
        spawn_bg(
            move || {
                let all_apps = discover_steam_games();
                let (updated, changed) = sync_discovered_vr_games(cur_games, &default_comp);
                if changed {
                    let _ = save_games(&updated, None);
                }
                (all_apps, updated, changed)
            },
            move |(all_apps, updated, changed)| {
                this.scanning.set(false);
                let lang = this.st.borrow().lang.clone();
                this.btn_scan.set_sensitive(true);
                this.lbl_scan.set_text(&tr(&lang, "games.scan_btn"));
                {
                    let mut s = this.st.borrow_mut();
                    s.discovered_cache = all_apps;
                    s.games = updated;
                }
                this.refresh_isolation_banner();
                this.rebuild_grid();
                if changed {
                    (this.cb.on_games_changed)();
                }
            },
        );
    }

    fn on_edit_game(&self, gid: &str) {
        let Some(game) = self.st.borrow().games.iter().find(|g| g.id == gid).cloned() else {
            return;
        };
        let lang = self.st.borrow().lang.clone();
        let cfg = (self.cb.get_cfg)();
        let parent = (self.cb.get_parent_window)();

        let this_save = self.clone();
        let this_del = self.clone();
        open_game_settings_dialog(
            parent.as_ref(),
            game,
            &lang,
            cfg,
            move |updated| {
                let is_steam = updated.source == "steam";
                let updated_c = updated.clone();
                {
                    let mut s = this_save.st.borrow_mut();
                    if updated.auto_launch_on_connect {
                        for other in &mut s.games {
                            if other.id != updated.id {
                                other.auto_launch_on_connect = false;
                            }
                        }
                    }
                    if let Some(slot) = s.games.iter_mut().find(|g| g.id == updated.id) {
                        *slot = updated;
                    }
                    let _ = save_games(&s.games, None);
                }
                this_save.rebuild_grid();
                (this_save.cb.on_games_changed)();

                if is_steam {
                    let cfg_c = (this_save.cb.get_cfg)();
                    let this_bg = this_save.clone();
                    spawn_bg(
                        move || {
                            let (_ok, msg) =
                                apply_game_steam_launch_options(&updated_c, None, Some(&cfg_c));
                            (msg, is_steam_running())
                        },
                        move |(msg, steam_up)| {
                            if !msg.is_empty() {
                                (this_bg.cb.append_log)(format!("Steam: {msg}"));
                            }
                            if steam_up {
                                this_bg.set_steam_needs_restart(true);
                            }
                        },
                    );
                }
            },
            move |del_id| {
                {
                    let mut s = this_del.st.borrow_mut();
                    s.games.retain(|g| g.id != del_id);
                    let _ = save_games(&s.games, None);
                }
                this_del.rebuild_grid();
                (this_del.cb.on_games_changed)();
            },
        );
    }

    fn on_add_game(&self) {
        let cached = self.st.borrow().discovered_cache.clone();
        if !cached.is_empty() {
            self.show_add_dialog(cached);
            return;
        }
        let this = self.clone();
        spawn_bg(discover_steam_games, move |apps| {
            this.st.borrow_mut().discovered_cache = apps.clone();
            this.show_add_dialog(apps);
        });
    }

    fn show_add_dialog(&self, discovered: Vec<DiscoveredSteamApp>) {
        let existing: HashSet<String> =
            self.st.borrow().games.iter().map(|g| g.id.clone()).collect();
        let lang = self.st.borrow().lang.clone();
        let parent = (self.cb.get_parent_window)();
        let default_comp = (self.cb.get_cfg)().companion_cmd;
        let this = self.clone();

        open_add_game_dialog(
            parent.as_ref(),
            existing,
            discovered,
            default_comp,
            &lang,
            move |created| {
                let is_steam = created.source == "steam";
                let created_c = created.clone();
                {
                    let mut s = this.st.borrow_mut();
                    s.games.push(created);
                    let _ = save_games(&s.games, None);
                }
                this.rebuild_grid();
                (this.cb.on_games_changed)();

                if is_steam {
                    let cfg_c = (this.cb.get_cfg)();
                    let this_bg = this.clone();
                    spawn_bg(
                        move || {
                            let (_ok, msg) =
                                apply_game_steam_launch_options(&created_c, None, Some(&cfg_c));
                            (msg, is_steam_running())
                        },
                        move |(msg, steam_up)| {
                            if !msg.is_empty() {
                                (this_bg.cb.append_log)(format!("Steam: {msg}"));
                            }
                            if steam_up {
                                this_bg.set_steam_needs_restart(true);
                            }
                        },
                    );
                }
            },
        );
    }
}
