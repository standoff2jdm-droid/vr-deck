//! Real-time low-latency BLE RSSI meter window (`vr-deck --rssi [MAC]` and in-app modal).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use miband7_ble_hr::{rssi_quality, stream_ble_rssi, RssiSample};
use vr_deck_core::config::load_config;
use vr_deck_core::i18n::{detect_language, tr};

use super::theme::{apply_theme_mode, theme_tokens};
use super::widgets::RssiChart;

struct RssiInner {
    lang: String,
    stop_flag: Option<Arc<AtomicBool>>,
    history: VecDeque<i16>,
    pkt_times: VecDeque<f64>,
    on_active_changed: Option<Box<dyn Fn(bool)>>,
}

#[derive(Clone)]
pub struct RssiMonitorWindow {
    pub window: adw::Window,
    ed_mac: gtk4::Entry,
    btn_apply: gtk4::Button,
    lbl_dbm: gtk4::Label,
    lbl_dev: gtk4::Label,
    bar: gtk4::ProgressBar,
    lbl_stats: gtk4::Label,
    chart: RssiChart,
    inner: Rc<RefCell<RssiInner>>,
}

impl RssiMonitorWindow {
    pub fn new(
        app: Option<&adw::Application>,
        parent: Option<&impl IsA<gtk4::Window>>,
        initial_mac: &str,
        lang: &str,
        on_active_changed: Option<Box<dyn Fn(bool)>>,
    ) -> Self {
        let window = adw::Window::new();
        if let Some(a) = app {
            window.set_application(Some(a));
        }
        if let Some(p) = parent {
            window.set_transient_for(Some(p));
        }
        window.set_default_size(470, 320);

        let outer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let hdr = adw::HeaderBar::new();
        hdr.add_css_class("vr-header");
        outer.append(&hdr);

        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        root.set_margin_start(14);
        root.set_margin_end(14);
        root.set_margin_top(12);
        root.set_margin_bottom(14);

        let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let ed_mac = gtk4::Entry::new();
        ed_mac.set_hexpand(true);
        ed_mac.set_text(&initial_mac.trim().to_ascii_uppercase());
        let btn_apply = gtk4::Button::new();
        btn_apply.add_css_class("primary-btn");
        top.append(&ed_mac);
        top.append(&btn_apply);
        root.append(&top);

        let val_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let lbl_dbm = gtk4::Label::new(Some("-- dBm"));
        lbl_dbm.add_css_class("bpm-big");
        lbl_dbm.set_xalign(0.0);
        let lbl_dev = gtk4::Label::new(Some("--"));
        lbl_dev.add_css_class("muted");
        lbl_dev.set_hexpand(true);
        lbl_dev.set_xalign(1.0);
        val_row.append(&lbl_dbm);
        val_row.append(&lbl_dev);
        root.append(&val_row);

        let bar = gtk4::ProgressBar::new();
        bar.add_css_class("rssi-bar");
        bar.set_show_text(true);
        root.append(&bar);

        let lbl_stats = gtk4::Label::new(None);
        lbl_stats.add_css_class("muted");
        lbl_stats.set_xalign(0.0);
        lbl_stats.set_wrap(true);
        root.append(&lbl_stats);

        let chart = RssiChart::new(120);
        root.append(&chart.area);

        outer.append(&root);
        window.set_content(Some(&outer));

        let inner = Rc::new(RefCell::new(RssiInner {
            lang: lang.to_string(),
            stop_flag: None,
            history: VecDeque::with_capacity(60),
            pkt_times: VecDeque::with_capacity(40),
            on_active_changed,
        }));

        let this = Self {
            window,
            ed_mac,
            btn_apply,
            lbl_dbm,
            lbl_dev,
            bar,
            lbl_stats,
            chart,
            inner,
        };

        this.set_language(lang);

        let t_apply = this.clone();
        this.btn_apply.connect_clicked(move |_| {
            t_apply.restart_stream();
        });

        let t_close = this.clone();
        this.window.connect_close_request(move |_| {
            t_close.shutdown();
            glib::Propagation::Proceed
        });

        this
    }

    pub fn set_language(&self, lang: &str) {
        self.inner.borrow_mut().lang = lang.to_string();
        self.window.set_title(Some(&tr(lang, "rssi.title")));
        self.ed_mac
            .set_placeholder_text(Some(&tr(lang, "rssi.mac_ph")));
        self.btn_apply.set_label(&tr(lang, "rssi.apply"));
        self.chart.set_waiting_text(&tr(lang, "rssi.chart_wait"));
        if self.inner.borrow().history.is_empty() {
            self.lbl_stats.set_text(&tr(lang, "rssi.waiting"));
        }
    }

    pub fn set_mac(&self, mac: &str) {
        let cleaned = mac.trim().to_ascii_uppercase();
        if !cleaned.is_empty() && cleaned != self.ed_mac.text().trim().to_ascii_uppercase() {
            self.ed_mac.set_text(&cleaned);
        }
    }

    pub fn restart_stream(&self) {
        self.stop_stream_only();
        {
            let mut st = self.inner.borrow_mut();
            st.history.clear();
            st.pkt_times.clear();
        }
        self.chart.clear();
        self.lbl_dbm.set_markup("-- dBm");
        let lang = self.inner.borrow().lang.clone();
        self.lbl_stats.set_text(&tr(&lang, "rssi.waiting"));

        let mac_str = self.ed_mac.text().trim().to_ascii_uppercase();
        let target_mac = if mac_str.is_empty() {
            None
        } else {
            Some(mac_str)
        };

        let stop_flag = Arc::new(AtomicBool::new(false));
        self.inner.borrow_mut().stop_flag = Some(stop_flag.clone());
        if let Some(cb) = self.inner.borrow().on_active_changed.as_ref() {
            cb(true);
        }

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<RssiSample>();
        let stop_bg = stop_flag.clone();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                let _ = rt.block_on(stream_ble_rssi(
                    target_mac,
                    Arc::new(move |sample| {
                        let _ = tx.send(sample);
                    }),
                    stop_bg,
                ));
            }
        });

        let this = self.clone();
        let expected = stop_flag;
        glib::MainContext::default().spawn_local(async move {
            while let Some(sample) = rx.recv().await {
                if expected.load(Ordering::Relaxed) {
                    break;
                }
                this.on_sample(sample);
            }
        });
    }

    fn on_sample(&self, sample: RssiSample) {
        let (avg, min_r, max_r, rate, lang) = {
            let mut st = self.inner.borrow_mut();
            if st.history.len() >= 60 {
                st.history.pop_front();
            }
            st.history.push_back(sample.rssi);
            if st.pkt_times.len() >= 40 {
                st.pkt_times.pop_front();
            }
            st.pkt_times.push_back(sample.ts_secs);
            let sum: f64 = st.history.iter().map(|&v| v as f64).sum();
            let avg = sum / st.history.len().max(1) as f64;
            let min_r = *st.history.iter().min().unwrap_or(&sample.rssi);
            let max_r = *st.history.iter().max().unwrap_or(&sample.rssi);
            let rate = if st.pkt_times.len() >= 2 {
                let dt = (st.pkt_times.back().unwrap() - st.pkt_times.front().unwrap()).max(0.05);
                (st.pkt_times.len() - 1) as f64 / dt
            } else {
                0.0
            };
            (avg, min_r, max_r, rate, st.lang.clone())
        };

        let (label, pct) = rssi_quality(sample.rssi);
        let t = theme_tokens();
        let color = if sample.rssi >= -65 {
            t.ok_fg
        } else if sample.rssi >= -78 {
            t.warn_fg
        } else {
            t.err_fg
        };
        self.lbl_dbm
            .set_markup(&format!("<span foreground=\"{color}\">{} dBm</span>", sample.rssi));
        self.lbl_dev
            .set_text(&format!("{} ({})", sample.name, sample.mac));
        self.bar.set_fraction(pct as f64 / 100.0);
        self.bar.set_text(Some(&format!("{pct}% · {label}")));

        let dt_txt = if sample.connected {
            tr(&lang, "rssi.connected")
        } else if let Some(ms) = sample.dt_ms {
            format!("{ms:.0} ms")
        } else {
            "--".to_string()
        };
        self.lbl_stats.set_text(&format!(
            "min {min_r} · avg {avg:.1} · max {max_r} dBm  |  dt: {dt_txt} · {rate:.1} pkt/s"
        ));
        self.chart.push(sample.rssi);
    }

    fn stop_stream_only(&self) {
        if let Some(flag) = self.inner.borrow_mut().stop_flag.take() {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn shutdown(&self) {
        let was_running = self.inner.borrow().stop_flag.is_some();
        self.stop_stream_only();
        if was_running {
            if let Some(cb) = self.inner.borrow().on_active_changed.as_ref() {
                cb(false);
            }
        }
    }

    pub fn present(&self) {
        self.window.present();
        if self.inner.borrow().stop_flag.is_none() {
            self.restart_stream();
        }
    }
}

pub fn run_rssi_gui(mac: &str) -> i32 {
    let cfg = load_config(None);
    let resolved = if !mac.trim().is_empty() {
        mac.trim().to_ascii_uppercase()
    } else if !cfg.miband7_mac.is_empty() {
        cfg.miband7_mac.clone()
    } else {
        cfg.ble_hr_mac.clone()
    };
    let lang = detect_language(&cfg.language).to_string();
    let theme_mode = cfg.theme_mode.clone();

    let app = adw::Application::builder()
        .application_id("io.github.vr_deck.rs.rssi")
        .build();
    let mac_owned = resolved;
    app.connect_activate(move |app| {
        apply_theme_mode(&theme_mode);
        let win = RssiMonitorWindow::new(Some(app), Option::<&gtk4::Window>::None, &mac_owned, &lang, None);
        win.present();
    });
    let code = app.run_with_args::<&str>(&[]);
    code.into()
}
