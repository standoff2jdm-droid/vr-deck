//! Reusable GTK4 custom widgets (StatusPill, StatusDot, StatusTile, NavItemButton, ToggleRow, CollapsibleSection, Charts, bg task helper).

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use gtk4::cairo;
use gtk4::glib;
use gtk4::prelude::*;

use super::icons::{set_image_svg, svg_image};
use super::theme::{parse_hex_rgb, theme_tokens};

/// Run blocking `work` on a dedicated OS thread and deliver its result to the GTK main loop.
pub fn spawn_bg<T, F, C>(work: F, on_done: C)
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    C: FnOnce(T) + 'static,
{
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let res = work();
        let _ = tx.send(res);
    });
    glib::MainContext::default().spawn_local(async move {
        if let Some(res) = rx.recv().await {
            on_done(res);
        }
    });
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

#[derive(Clone)]
pub struct StatusPill {
    pub label: gtk4::Label,
    state: Rc<RefCell<String>>,
}

impl StatusPill {
    pub fn new(text: &str, state: &str) -> Self {
        let label = gtk4::Label::new(Some(text));
        label.add_css_class("status-pill");
        label.set_halign(gtk4::Align::Center);
        label.set_valign(gtk4::Align::Center);
        let pill = Self {
            label,
            state: Rc::new(RefCell::new(String::new())),
        };
        pill.set_state(state, Some(text));
        pill
    }

    pub fn set_state(&self, state: &str, text: Option<&str>) {
        let norm = match state {
            "ok" | "warn" | "error" | "info" | "muted" => state,
            _ => "muted",
        };
        if let Some(t) = text {
            if self.label.text() != t {
                self.label.set_text(t);
            }
        }
        let prev = self.state.borrow().clone();
        if prev != norm {
            if !prev.is_empty() {
                self.label.remove_css_class(&format!("pill-{prev}"));
            }
            self.label.add_css_class(&format!("pill-{norm}"));
            *self.state.borrow_mut() = norm.to_string();
        }
    }
}

#[derive(Clone)]
pub struct StatusDot {
    pub area: gtk4::DrawingArea,
    state: Rc<RefCell<String>>,
}

impl StatusDot {
    pub fn new(state: &str) -> Self {
        let st = Rc::new(RefCell::new(state.to_string()));
        let area = gtk4::DrawingArea::new();
        area.set_content_width(10);
        area.set_content_height(10);
        area.set_valign(gtk4::Align::Center);
        let st_c = st.clone();
        area.set_draw_func(move |_a, cr, _w, _h| {
            let t = theme_tokens();
            let col = match st_c.borrow().as_str() {
                "ok" => t.ok_fg,
                "warn" => t.warn_fg,
                "error" => t.err_fg,
                "info" => t.accent,
                _ => t.muted,
            };
            let (r, g, b) = parse_hex_rgb(col);
            cr.set_source_rgb(r, g, b);
            cr.arc(5.0, 5.0, 4.0, 0.0, 2.0 * std::f64::consts::PI);
            let _ = cr.fill();
        });
        Self { area, state: st }
    }

    pub fn set_state(&self, state: &str) {
        if *self.state.borrow() != state {
            *self.state.borrow_mut() = state.to_string();
            self.area.queue_draw();
        }
    }

    pub fn queue_draw(&self) {
        self.area.queue_draw();
    }
}

#[derive(Clone)]
pub struct NavItemButton {
    pub button: gtk4::Button,
    icon_name: &'static str,
    icon_img: gtk4::Image,
    label: gtk4::Label,
    active: Rc<Cell<bool>>,
}

impl NavItemButton {
    pub fn new(icon_name: &'static str, text: &str) -> Self {
        let t = theme_tokens();
        let button = gtk4::Button::new();
        button.add_css_class("nav-item");
        button.set_hexpand(true);

        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 9);
        let icon_img = svg_image(icon_name, t.text_sec, 17);
        let label = gtk4::Label::new(Some(text));
        label.set_xalign(0.0);
        label.set_hexpand(true);
        row.append(&icon_img);
        row.append(&label);
        button.set_child(Some(&row));

        Self {
            button,
            icon_name,
            icon_img,
            label,
            active: Rc::new(Cell::new(false)),
        }
    }

    pub fn set_text(&self, text: &str) {
        self.label.set_text(text);
    }

    pub fn set_active(&self, active: bool) {
        self.active.set(active);
        if active {
            self.button.add_css_class("nav-active");
        } else {
            self.button.remove_css_class("nav-active");
        }
        self.refresh_theme();
    }

    pub fn refresh_theme(&self) {
        let t = theme_tokens();
        let col = if self.active.get() { t.accent } else { t.text_sec };
        set_image_svg(&self.icon_img, self.icon_name, col, 17);
    }
}

#[derive(Clone)]
pub struct StatusTile {
    pub container: gtk4::Box,
    pub dot: StatusDot,
    pub lbl_title: gtk4::Label,
    pub pill: StatusPill,
    pub lbl_value: gtk4::Label,
    pub lbl_sub: gtk4::Label,
    pub btn_action: gtk4::Button,
}

impl StatusTile {
    pub fn new(title: &str, action_text: &str) -> Self {
        let container = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        container.add_css_class("vr-card");
        container.set_margin_top(0);
        container.set_hexpand(true);

        let inner = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        inner.set_margin_start(15);
        inner.set_margin_end(15);
        inner.set_margin_top(13);
        inner.set_margin_bottom(13);

        let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 7);
        let dot = StatusDot::new("muted");
        let lbl_title = gtk4::Label::new(Some(title));
        lbl_title.add_css_class("card-title");
        lbl_title.set_xalign(0.0);
        lbl_title.set_hexpand(true);
        let pill = StatusPill::new("--", "muted");
        pill.label.set_visible(false);
        top.append(&dot.area);
        top.append(&lbl_title);
        top.append(&pill.label);
        inner.append(&top);

        let mid = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let val_col = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        val_col.set_hexpand(true);
        let lbl_value = gtk4::Label::new(Some("--"));
        lbl_value.add_css_class("card-value");
        lbl_value.set_xalign(0.0);
        let lbl_sub = gtk4::Label::new(None);
        lbl_sub.add_css_class("muted");
        lbl_sub.set_xalign(0.0);
        lbl_sub.set_wrap(true);
        lbl_sub.set_visible(false);
        val_col.append(&lbl_value);
        val_col.append(&lbl_sub);

        let btn_action = gtk4::Button::with_label(action_text);
        btn_action.add_css_class("vr-btn");
        btn_action.set_valign(gtk4::Align::Center);
        if action_text.is_empty() {
            btn_action.set_visible(false);
        }
        mid.append(&val_col);
        mid.append(&btn_action);
        inner.append(&mid);

        container.append(&inner);

        Self {
            container,
            dot,
            lbl_title,
            pill,
            lbl_value,
            lbl_sub,
            btn_action,
        }
    }

    pub fn set_status(&self, state: &str, pill_text: &str, value_text: &str, sub_text: &str) {
        self.dot.set_state(state);
        self.pill.set_state(state, Some(pill_text));
        let show_pill = !pill_text.is_empty()
            && pill_text.trim().to_ascii_lowercase() != value_text.trim().to_ascii_lowercase();
        self.pill.label.set_visible(show_pill);
        if self.lbl_value.text() != value_text {
            self.lbl_value.set_text(value_text);
        }
        if self.lbl_sub.text() != sub_text {
            self.lbl_sub.set_text(sub_text);
        }
        self.lbl_sub.set_visible(!sub_text.is_empty());
    }
}

#[derive(Clone)]
pub struct ToggleRow {
    pub container: gtk4::Box,
    pub switch: gtk4::Switch,
    pub label: gtk4::Label,
}

impl ToggleRow {
    pub fn new(text: &str) -> Self {
        let container = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let switch = gtk4::Switch::new();
        switch.set_hexpand(false);
        switch.set_halign(gtk4::Align::Start);
        switch.set_valign(gtk4::Align::Center);
        let label = gtk4::Label::new(Some(text));
        label.set_xalign(0.0);
        label.set_wrap(true);
        label.set_hexpand(true);
        label.set_valign(gtk4::Align::Center);
        container.append(&switch);
        container.append(&label);
        Self {
            container,
            switch,
            label,
        }
    }

    pub fn set_text(&self, text: &str) {
        self.label.set_text(text);
    }

    pub fn is_active(&self) -> bool {
        self.switch.is_active()
    }

    pub fn set_active(&self, active: bool) {
        self.switch.set_active(active);
    }
}

#[derive(Clone)]
pub struct CollapsibleSection {
    pub container: gtk4::Box,
    pub body: gtk4::Box,
    btn_toggle: gtk4::Button,
    title: Rc<RefCell<String>>,
    expanded: Rc<Cell<bool>>,
    on_changed: Rc<RefCell<Option<Box<dyn Fn(bool)>>>>,
}

impl CollapsibleSection {
    pub fn new(title: &str, expanded: bool) -> Self {
        let container = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        let btn_toggle = gtk4::Button::new();
        btn_toggle.add_css_class("ghost-link");
        btn_toggle.set_halign(gtk4::Align::Start);

        let body = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        body.set_visible(expanded);

        container.append(&btn_toggle);
        container.append(&body);

        let sec = Self {
            container,
            body,
            btn_toggle: btn_toggle.clone(),
            title: Rc::new(RefCell::new(title.to_string())),
            expanded: Rc::new(Cell::new(expanded)),
            on_changed: Rc::new(RefCell::new(None)),
        };
        sec.sync_label();

        let sec_c = sec.clone();
        btn_toggle.connect_clicked(move |_| {
            let next = !sec_c.expanded.get();
            sec_c.set_expanded(next);
        });

        sec
    }

    pub fn set_title(&self, title: &str) {
        *self.title.borrow_mut() = title.to_string();
        self.sync_label();
    }

    pub fn set_expanded(&self, expanded: bool) {
        if expanded == self.expanded.get() {
            return;
        }
        self.expanded.set(expanded);
        self.body.set_visible(expanded);
        self.sync_label();
        if let Some(cb) = self.on_changed.borrow().as_ref() {
            cb(expanded);
        }
    }

    pub fn connect_expanded_changed<F: Fn(bool) + 'static>(&self, cb: F) {
        *self.on_changed.borrow_mut() = Some(Box::new(cb));
    }

    fn sync_label(&self) {
        let arrow = if self.expanded.get() { "▾" } else { "▸" };
        let t = self.title.borrow();
        self.btn_toggle.set_label(&format!("{arrow} {t}"));
    }
}

/// Smooth live BPM sparkline rendered with Cairo.
#[derive(Clone)]
pub struct HeartRateChart {
    pub area: gtk4::DrawingArea,
    samples: Rc<RefCell<VecDeque<u16>>>,
    waiting_text: Rc<RefCell<String>>,
}

impl HeartRateChart {
    pub fn new(max_points: usize) -> Self {
        let samples = Rc::new(RefCell::new(VecDeque::with_capacity(max_points)));
        let waiting_text = Rc::new(RefCell::new("Waiting for heart rate samples...".to_string()));
        let area = gtk4::DrawingArea::new();
        area.set_content_height(96);
        area.set_hexpand(true);

        let samples_c = samples.clone();
        let wait_c = waiting_text.clone();
        area.set_draw_func(move |_area, cr, width, height| {
            let t = theme_tokens();
            let w = width as f64;
            let h = height as f64;

            rounded_rect(cr, 1.5, 1.5, (w - 3.0).max(4.0), (h - 3.0).max(4.0), 8.0);
            let (br, bg, bb) = parse_hex_rgb(t.base);
            cr.set_source_rgb(br, bg, bb);
            let _ = cr.fill_preserve();
            let (bdr, bdg, bdb) = parse_hex_rgb(t.border);
            cr.set_source_rgb(bdr, bdg, bdb);
            cr.set_line_width(1.0);
            let _ = cr.stroke();

            let data = samples_c.borrow();
            let valid: Vec<u16> = data.iter().copied().filter(|&v| v > 0).collect();
            if valid.len() < 2 {
                let txt = wait_c.borrow();
                let (mr, mg, mb) = parse_hex_rgb(t.muted);
                cr.set_source_rgb(mr, mg, mb);
                cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
                cr.set_font_size(12.0);
                if let Ok(ext) = cr.text_extents(&txt) {
                    cr.move_to((w - ext.width()) / 2.0, (h + ext.height()) / 2.0);
                    let _ = cr.show_text(&txt);
                }
                return;
            }

            let min_v = *valid.iter().min().unwrap();
            let max_v = *valid.iter().max().unwrap();
            let lo = (min_v as i32 - 8).max(35) as f64;
            let hi = (max_v as i32 + 8).min(220) as f64;
            let span = (hi - lo).max(20.0);

            let left = 10.0;
            let right = w - 10.0;
            let top = 22.0;
            let bottom = h - 10.0;
            let pw = (right - left).max(4.0);
            let ph = (bottom - top).max(4.0);
            let n = valid.len();

            let pts: Vec<(f64, f64)> = valid
                .iter()
                .enumerate()
                .map(|(i, &val)| {
                    let x = left + pw * (i as f64) / ((n - 1).max(1) as f64);
                    let y = bottom - ((val as f64 - lo) / span) * ph;
                    (x, y)
                })
                .collect();

            let (lr, lg, lb) = parse_hex_rgb(t.err_fg);
            let grad = cairo::LinearGradient::new(0.0, top, 0.0, bottom);
            grad.add_color_stop_rgba(0.0, lr, lg, lb, 0.30);
            grad.add_color_stop_rgba(1.0, lr, lg, lb, 0.0);

            cr.move_to(pts[0].0, bottom);
            for &(x, y) in &pts {
                cr.line_to(x, y);
            }
            cr.line_to(pts[pts.len() - 1].0, bottom);
            cr.close_path();
            let _ = cr.set_source(&grad);
            let _ = cr.fill();

            cr.move_to(pts[0].0, pts[0].1);
            for &(x, y) in &pts[1..] {
                cr.line_to(x, y);
            }
            cr.set_source_rgb(lr, lg, lb);
            cr.set_line_width(2.2);
            let _ = cr.stroke();

            let avg = valid.iter().map(|&v| v as f64).sum::<f64>() / valid.len() as f64;
            let summary = format!("min {min_v} · avg {avg:.0} · max {max_v} BPM");
            let (mr, mg, mb) = parse_hex_rgb(t.muted);
            cr.set_source_rgb(mr, mg, mb);
            cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
            cr.set_font_size(11.0);
            if let Ok(ext) = cr.text_extents(&summary) {
                cr.move_to(w - ext.width() - 10.0, 15.0);
                let _ = cr.show_text(&summary);
            }
        });

        Self {
            area,
            samples,
            waiting_text,
        }
    }

    pub fn set_waiting_text(&self, text: &str) {
        *self.waiting_text.borrow_mut() = text.to_string();
        self.area.queue_draw();
    }

    pub fn push(&self, bpm: u16) {
        if bpm > 0 {
            let mut s = self.samples.borrow_mut();
            if s.len() >= 80 {
                s.pop_front();
            }
            s.push_back(bpm);
            drop(s);
            self.area.queue_draw();
        }
    }
}

/// Low-latency Cairo sparkline for BLE RSSI (-95..-35 dBm).
#[derive(Clone)]
pub struct RssiChart {
    pub area: gtk4::DrawingArea,
    samples: Rc<RefCell<VecDeque<i16>>>,
    waiting_text: Rc<RefCell<String>>,
}

impl RssiChart {
    pub fn new(max_points: usize) -> Self {
        let samples = Rc::new(RefCell::new(VecDeque::with_capacity(max_points)));
        let waiting_text = Rc::new(RefCell::new("Waiting for BLE packets (~100ms)...".to_string()));
        let area = gtk4::DrawingArea::new();
        area.set_content_height(104);
        area.set_hexpand(true);
        area.set_vexpand(true);

        let samples_c = samples.clone();
        let wait_c = waiting_text.clone();
        area.set_draw_func(move |_area, cr, width, height| {
            let t = theme_tokens();
            let w = width as f64;
            let h = height as f64;

            rounded_rect(cr, 1.5, 1.5, (w - 3.0).max(4.0), (h - 3.0).max(4.0), 6.0);
            let (br, bg, bb) = parse_hex_rgb(t.base);
            cr.set_source_rgb(br, bg, bb);
            let _ = cr.fill_preserve();
            let (bdr, bdg, bdb) = parse_hex_rgb(t.border);
            cr.set_source_rgb(bdr, bdg, bdb);
            cr.set_line_width(1.0);
            let _ = cr.stroke();

            let data = samples_c.borrow();
            if data.len() < 2 {
                let txt = wait_c.borrow();
                let (mr, mg, mb) = parse_hex_rgb(t.muted);
                cr.set_source_rgb(mr, mg, mb);
                cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
                cr.set_font_size(12.0);
                if let Ok(ext) = cr.text_extents(&txt) {
                    cr.move_to((w - ext.width()) / 2.0, (h + ext.height()) / 2.0);
                    let _ = cr.show_text(&txt);
                }
                return;
            }

            let lo = -95.0_f64;
            let hi = -35.0_f64;
            let left = 8.0;
            let right = w - 8.0;
            let top = 10.0;
            let bottom = h - 10.0;
            let pw = (right - left).max(4.0);
            let ph = (bottom - top).max(4.0);
            let n = data.len();

            let pts: Vec<(f64, f64)> = data
                .iter()
                .enumerate()
                .map(|(i, &v)| {
                    let clamped = (v as f64).clamp(lo, hi);
                    let x = left + pw * (i as f64) / ((n - 1).max(1) as f64);
                    let y = bottom - ((clamped - lo) / (hi - lo)) * ph;
                    (x, y)
                })
                .collect();

            let latest = *data.back().unwrap();
            let col_hex = if latest >= -65 {
                t.ok_fg
            } else if latest >= -78 {
                t.warn_fg
            } else {
                t.err_fg
            };
            let (lr, lg, lb) = parse_hex_rgb(col_hex);

            let grad = cairo::LinearGradient::new(0.0, top, 0.0, bottom);
            grad.add_color_stop_rgba(0.0, lr, lg, lb, 0.32);
            grad.add_color_stop_rgba(1.0, lr, lg, lb, 0.0);

            cr.move_to(pts[0].0, bottom);
            for &(x, y) in &pts {
                cr.line_to(x, y);
            }
            cr.line_to(pts[pts.len() - 1].0, bottom);
            cr.close_path();
            let _ = cr.set_source(&grad);
            let _ = cr.fill();

            cr.move_to(pts[0].0, pts[0].1);
            for &(x, y) in &pts[1..] {
                cr.line_to(x, y);
            }
            cr.set_source_rgb(lr, lg, lb);
            cr.set_line_width(2.2);
            let _ = cr.stroke();
        });

        Self {
            area,
            samples,
            waiting_text,
        }
    }

    pub fn set_waiting_text(&self, text: &str) {
        *self.waiting_text.borrow_mut() = text.to_string();
        self.area.queue_draw();
    }

    pub fn push(&self, rssi: i16) {
        let mut s = self.samples.borrow_mut();
        if s.len() >= 120 {
            s.pop_front();
        }
        s.push_back(rssi.clamp(-100, -30));
        drop(s);
        self.area.queue_draw();
    }

    pub fn clear(&self) {
        self.samples.borrow_mut().clear();
        self.area.queue_draw();
    }
}

/// Helper to create a GtkDropDown backed by (display_label, key) items.
pub fn make_keyed_dropdown(items: &[(&str, &str)]) -> gtk4::DropDown {
    let labels: Vec<&str> = items.iter().map(|(lbl, _)| *lbl).collect();
    let list = gtk4::StringList::new(&labels);
    let dd = gtk4::DropDown::new(Some(list), gtk4::Expression::NONE);
    dd.set_hexpand(true);
    dd
}

pub fn set_dropdown_labels(dd: &gtk4::DropDown, labels: &[String], selected_idx: u32) {
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let list = gtk4::StringList::new(&refs);
    dd.set_model(Some(&list));
    if !labels.is_empty() {
        dd.set_selected(selected_idx.min((labels.len() - 1) as u32));
    }
}

pub fn make_card_box(spacing: i32) -> (gtk4::Box, gtk4::Box) {
    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    card.add_css_class("vr-card");
    let inner = gtk4::Box::new(gtk4::Orientation::Vertical, spacing);
    inner.set_margin_start(16);
    inner.set_margin_end(16);
    inner.set_margin_top(14);
    inner.set_margin_bottom(14);
    card.append(&inner);
    (card, inner)
}

pub fn make_icon_button(
    icon_name: &'static str,
    text: &str,
    icon_color: &str,
    size: i32,
) -> (gtk4::Button, gtk4::Image, gtk4::Label) {
    let btn = gtk4::Button::new();
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 7);
    row.set_halign(gtk4::Align::Center);
    let img = svg_image(icon_name, icon_color, size);
    let lbl = gtk4::Label::new(Some(text));
    row.append(&img);
    row.append(&lbl);
    btn.set_child(Some(&row));
    (btn, img, lbl)
}

pub fn copy_to_clipboard(text: &str) {
    if let Some(display) = gtk4::gdk::Display::default() {
        display.clipboard().set_text(text);
    }
}

/// Wrap a scrollable page body inside an `adw::Clamp` so maximized / ultrawide windows stay well-proportioned.
pub fn wrap_clamped_scroll(body: &gtk4::Box, max_width: i32) -> gtk4::ScrolledWindow {
    let scroll = gtk4::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk4::PolicyType::Never);
    scroll.set_hexpand(true);
    scroll.set_vexpand(true);

    let clamp = libadwaita::Clamp::builder()
        .maximum_size(max_width)
        .tightening_threshold((max_width * 3) / 4)
        .child(body)
        .build();
    clamp.add_css_class("scroll-body");
    scroll.set_child(Some(&clamp));
    scroll
}
