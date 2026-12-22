//! Vector SVG hardware stage widget for VR headsets (Quest 2, Quest 3, Quest 3S, Quest Pro, Pico 4).

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::cairo;
use gtk4::gdk_pixbuf;
use gtk4::prelude::*;

use super::icons::render_svg_pixbuf;
use super::theme::{parse_hex_rgb, theme_tokens};

fn headset_svg(model_key: &str) -> &'static str {
    match model_key {
        "quest2" => r##"<svg viewBox="0 0 220 140" xmlns="http://www.w3.org/2000/svg">
  <defs>
    <linearGradient id="q2body" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#f4f6fa"/><stop offset="55%" stop-color="#e3e8f0"/><stop offset="100%" stop-color="#cbd3e1"/></linearGradient>
    <linearGradient id="q2strap" x1="0" y1="0" x2="1" y2="0"><stop offset="0%" stop-color="#c3ccd9"/><stop offset="100%" stop-color="#dce2ec"/></linearGradient>
    <linearGradient id="q2foam" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#2a303c"/><stop offset="100%" stop-color="#171b24"/></linearGradient>
  </defs>
  <path d="M44 58 C46 22, 174 22, 176 58" fill="none" stroke="#9aa5b8" stroke-width="9" stroke-linecap="round" opacity="0.55"/>
  <path d="M36 66 L52 60 L52 84 L36 80 Z" fill="url(#q2strap)"/>
  <path d="M184 66 L168 60 L168 84 L184 80 Z" fill="url(#q2strap)"/>
  <rect x="44" y="42" width="132" height="66" rx="22" fill="url(#q2foam)"/>
  <rect x="48" y="40" width="124" height="66" rx="22" fill="url(#q2body)" stroke="#ffffff" stroke-opacity="0.7" stroke-width="1.5"/>
  <path d="M96 106 Q110 92 124 106" fill="#171b24" opacity="0.85"/>
  <circle cx="62" cy="54" r="4.2" fill="#181c24" stroke="#94a3b8" stroke-width="1"/><circle cx="62" cy="54" r="1.6" fill="#4f86ff" opacity="0.85"/>
  <circle cx="158" cy="54" r="4.2" fill="#181c24" stroke="#94a3b8" stroke-width="1"/><circle cx="158" cy="54" r="1.6" fill="#4f86ff" opacity="0.85"/>
  <circle cx="62" cy="92" r="4.2" fill="#181c24" stroke="#94a3b8" stroke-width="1"/><circle cx="62" cy="92" r="1.5" fill="#64748b"/>
  <circle cx="158" cy="92" r="4.2" fill="#181c24" stroke="#94a3b8" stroke-width="1"/><circle cx="158" cy="92" r="1.5" fill="#64748b"/>
  <path d="M74 52 H146" stroke="#ffffff" stroke-width="2" stroke-linecap="round" opacity="0.7"/>
  <circle cx="164" cy="73" r="2.3" fill="{led}"/>
</svg>"##,
        "quest3" => r##"<svg viewBox="0 0 220 140" xmlns="http://www.w3.org/2000/svg">
  <defs>
    <linearGradient id="q3body" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#f6f8fb"/><stop offset="60%" stop-color="#e4e9f2"/><stop offset="100%" stop-color="#c9d2e0"/></linearGradient>
    <linearGradient id="q3pill" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#1e2430"/><stop offset="100%" stop-color="#0d1016"/></linearGradient>
  </defs>
  <path d="M42 60 C46 24, 174 24, 178 60" fill="none" stroke="#94a3b8" stroke-width="8" stroke-linecap="round" opacity="0.5"/>
  <rect x="34" y="64" width="18" height="16" rx="5" fill="#cfd6e3"/>
  <rect x="168" y="64" width="18" height="16" rx="5" fill="#cfd6e3"/>
  <rect x="46" y="42" width="128" height="62" rx="21" fill="url(#q3body)" stroke="#ffffff" stroke-opacity="0.75" stroke-width="1.5"/>
  <path d="M97 104 Q110 92 123 104" fill="#171b24" opacity="0.88"/>
  <rect x="66" y="55" width="15" height="34" rx="7.5" fill="url(#q3pill)" stroke="#64748b" stroke-width="0.9"/>
  <circle cx="73.5" cy="64" r="3.4" fill="#0b0e14" stroke="#4f86ff" stroke-width="1"/>
  <circle cx="73.5" cy="80" r="3.2" fill="#0b0e14" stroke="#64748b" stroke-width="0.9"/>
  <rect x="102.5" y="56" width="15" height="30" rx="7.5" fill="url(#q3pill)" stroke="#64748b" stroke-width="0.9"/>
  <circle cx="110" cy="66" r="2.8" fill="#1e293b"/><circle cx="110" cy="77" r="2.2" fill="#334155"/>
  <rect x="139" y="55" width="15" height="34" rx="7.5" fill="url(#q3pill)" stroke="#64748b" stroke-width="0.9"/>
  <circle cx="146.5" cy="64" r="3.4" fill="#0b0e14" stroke="#4f86ff" stroke-width="1"/>
  <circle cx="146.5" cy="80" r="3.2" fill="#0b0e14" stroke="#64748b" stroke-width="0.9"/>
  <circle cx="166" cy="72" r="2.3" fill="{led}"/>
</svg>"##,
        "quest3s" => r##"<svg viewBox="0 0 220 140" xmlns="http://www.w3.org/2000/svg">
  <defs><linearGradient id="q3sbody" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#f5f7fb"/><stop offset="100%" stop-color="#cbd3e1"/></linearGradient></defs>
  <path d="M44 58 C48 22, 172 22, 176 58" fill="none" stroke="#94a3b8" stroke-width="8" stroke-linecap="round" opacity="0.5"/>
  <rect x="46" y="40" width="128" height="66" rx="22" fill="url(#q3sbody)" stroke="#ffffff" stroke-opacity="0.75" stroke-width="1.5"/>
  <path d="M97 106 Q110 92 123 106" fill="#171b24" opacity="0.88"/>
  <g fill="#12161f" stroke="#64748b" stroke-width="1">
    <circle cx="66" cy="64" r="4"/><circle cx="77" cy="64" r="4"/><circle cx="71.5" cy="75" r="4"/>
    <circle cx="143" cy="64" r="4"/><circle cx="154" cy="64" r="4"/><circle cx="148.5" cy="75" r="4"/>
  </g>
  <circle cx="71.5" cy="75" r="1.5" fill="#4f86ff"/><circle cx="148.5" cy="75" r="1.5" fill="#4f86ff"/>
  <circle cx="166" cy="72" r="2.3" fill="{led}"/>
</svg>"##,
        "questpro" => r##"<svg viewBox="0 0 220 140" xmlns="http://www.w3.org/2000/svg">
  <defs><linearGradient id="qpglass" x1="0" y1="0" x2="1" y2="1"><stop offset="0%" stop-color="#2b3344"/><stop offset="45%" stop-color="#141821"/><stop offset="100%" stop-color="#090b10"/></linearGradient></defs>
  <path d="M38 66 C44 26, 176 26, 182 66" fill="none" stroke="#3b4559" stroke-width="10" stroke-linecap="round"/>
  <rect x="44" y="45" width="132" height="58" rx="24" fill="url(#qpglass)" stroke="#4f86ff" stroke-opacity="0.55" stroke-width="1.5"/>
  <path d="M62 56 Q110 49 158 56" fill="none" stroke="#93c5fd" stroke-width="1.5" opacity="0.45"/>
  <circle cx="110" cy="73" r="4.5" fill="#0d1016" stroke="#64748b" stroke-width="1"/>
  <circle cx="64" cy="73" r="3.5" fill="#0d1016" stroke="#4f86ff" stroke-width="1"/>
  <circle cx="156" cy="73" r="3.5" fill="#0d1016" stroke="#4f86ff" stroke-width="1"/>
  <circle cx="168" cy="74" r="2.3" fill="{led}"/>
</svg>"##,
        "pico4" => r##"<svg viewBox="0 0 220 140" xmlns="http://www.w3.org/2000/svg">
  <defs>
    <linearGradient id="p4shell" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#f2f5fa"/><stop offset="100%" stop-color="#cdd5e2"/></linearGradient>
    <linearGradient id="p4visor" x1="0" y1="0" x2="1" y2="1"><stop offset="0%" stop-color="#262f40"/><stop offset="100%" stop-color="#10141c"/></linearGradient>
  </defs>
  <path d="M40 64 C44 24, 176 24, 180 64" fill="none" stroke="#9aa5b8" stroke-width="8" stroke-linecap="round" opacity="0.5"/>
  <rect x="44" y="42" width="132" height="60" rx="22" fill="url(#p4shell)"/>
  <rect x="52" y="48" width="116" height="48" rx="17" fill="url(#p4visor)" stroke="#475569" stroke-width="1.2"/>
  <path d="M68 57 H152" stroke="#93c5fd" stroke-width="1.4" stroke-linecap="round" opacity="0.35"/>
  <circle cx="110" cy="72" r="4.2" fill="#090c12" stroke="#4f86ff" stroke-width="1.1"/>
  <circle cx="166" cy="72" r="2.3" fill="{led}"/>
</svg>"##,
        _ => r##"<svg viewBox="0 0 220 140" xmlns="http://www.w3.org/2000/svg">
  <defs><linearGradient id="gbody" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#2d374b"/><stop offset="100%" stop-color="#161b26"/></linearGradient></defs>
  <path d="M42 62 C46 24, 174 24, 178 62" fill="none" stroke="#475569" stroke-width="8" stroke-linecap="round"/>
  <rect x="44" y="42" width="132" height="62" rx="22" fill="url(#gbody)" stroke="#4f86ff" stroke-opacity="0.6" stroke-width="1.6"/>
  <path d="M96 104 Q110 90 124 104" fill="#0d1016"/>
  <circle cx="80" cy="72" r="6" fill="#0d1016" stroke="#4f86ff" stroke-width="1.4"/>
  <circle cx="140" cy="72" r="6" fill="#0d1016" stroke="#4f86ff" stroke-width="1.4"/>
  <circle cx="166" cy="72" r="2.3" fill="{led}"/>
</svg>"##,
    }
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

struct ArtState {
    model_key: String,
    connected: bool,
    cached_key: String,
    cached_pb: Option<gdk_pixbuf::Pixbuf>,
}

#[derive(Clone)]
pub struct HeadsetArtWidget {
    pub area: gtk4::DrawingArea,
    state: Rc<RefCell<ArtState>>,
}

impl HeadsetArtWidget {
    pub fn new(model_key: &str, connected: bool) -> Self {
        let state = Rc::new(RefCell::new(ArtState {
            model_key: model_key.to_string(),
            connected,
            cached_key: String::new(),
            cached_pb: None,
        }));
        let area = gtk4::DrawingArea::new();
        area.set_content_width(188);
        area.set_content_height(122);
        area.set_valign(gtk4::Align::Center);

        let st = state.clone();
        area.set_draw_func(move |_area, cr, width, height| {
            let t = theme_tokens();
            let w = width as f64;
            let h = height as f64;

            // Stage surface
            rounded_rect(cr, 1.0, 1.0, (w - 2.0).max(4.0), (h - 2.0).max(4.0), 11.0);
            let (br, bg, bb) = parse_hex_rgb(t.base);
            cr.set_source_rgb(br, bg, bb);
            let _ = cr.fill_preserve();
            let (bdr, bdg, bdb) = parse_hex_rgb(t.border);
            cr.set_source_rgb(bdr, bdg, bdb);
            cr.set_line_width(1.0);
            let _ = cr.stroke();

            // Radial ambient glow
            let (connected, model_key) = {
                let s = st.borrow();
                (s.connected, s.model_key.clone())
            };
            let glow_hex = if connected { t.ok_fg } else { t.accent };
            let (gr, gg, gb) = parse_hex_rgb(glow_hex);
            let grad = cairo::RadialGradient::new(w * 0.5, h * 0.52, 2.0, w * 0.5, h * 0.52, w * 0.48);
            grad.add_color_stop_rgba(0.0, gr, gg, gb, if connected { 0.22 } else { 0.10 });
            grad.add_color_stop_rgba(1.0, gr, gg, gb, 0.0);
            rounded_rect(cr, 2.0, 2.0, (w - 4.0).max(4.0), (h - 4.0).max(4.0), 10.0);
            let _ = cr.set_source(&grad);
            let _ = cr.fill();

            let led = if connected { t.ok_fg } else { t.muted };
            let target_w = ((w - 16.0).max(16.0) as i32) * 2;
            let target_h = ((h - 8.0).max(16.0) as i32) * 2;
            let cache_k = format!("{model_key}:{led}:{target_w}x{target_h}");

            let pb = {
                let mut s = st.borrow_mut();
                if s.cached_key != cache_k {
                    let markup = headset_svg(&model_key).replace("{led}", led);
                    s.cached_pb = render_svg_pixbuf(&markup, target_w, target_h);
                    s.cached_key = cache_k;
                }
                s.cached_pb.clone()
            };

            if let Some(pb) = pb {
                cr.save().ok();
                cr.translate(8.0, 4.0);
                cr.scale(0.5, 0.5);
                cr.set_source_pixbuf(&pb, 0.0, 0.0);
                let _ = cr.paint_with_alpha(if connected { 1.0 } else { 0.72 });
                cr.restore().ok();
            }
        });

        Self { area, state }
    }

    pub fn set_headset(&self, model_key: &str, connected: bool) {
        let changed = {
            let mut s = self.state.borrow_mut();
            if s.model_key != model_key || s.connected != connected {
                s.model_key = model_key.to_string();
                s.connected = connected;
                true
            } else {
                false
            }
        };
        if changed {
            self.area.queue_draw();
        }
    }

    pub fn queue_draw(&self) {
        self.area.queue_draw();
    }
}
