//! Crisp monochrome SVG icon renderer for GTK4 & ksni tray icon.

use gtk4::gdk;
use gtk4::gdk_pixbuf::{self, prelude::PixbufLoaderExt};
use vr_deck_core::assets::APP_ICON_SVG;

fn svg_template(name: &str) -> &'static str {
    match name {
        "brand" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="6" width="20" height="12" rx="4"/><path d="M9 18l1.6-2.8a1.6 1.6 0 0 1 2.8 0L15 18"/><circle cx="8" cy="12" r="1.4" fill="{c}" stroke="none"/><circle cx="16" cy="12" r="1.4" fill="{c}" stroke="none"/></svg>"#
        }
        "games" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="7" height="8" rx="1.8"/><rect x="14" y="3" width="7" height="8" rx="1.8"/><rect x="3" y="14" width="7" height="7" rx="1.8"/><rect x="14" y="14" width="7" height="7" rx="1.8"/></svg>"#
        }
        "home" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M3 10.5L12 3l9 7.5"/><path d="M5 9.5V20a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V9.5"/></svg>"#
        }
        "perf" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M13 2L4 14h7l-1 8 10-12h-7l0-8z"/></svg>"#
        }
        "heart" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M22 12h-4l-3 8-4-16-3 8H2"/></svg>"#
        }
        "settings" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><line x1="4" y1="6" x2="20" y2="6"/><circle cx="9" cy="6" r="2.2" fill="{c}"/><line x1="4" y1="12" x2="20" y2="12"/><circle cx="15" cy="12" r="2.2" fill="{c}"/><line x1="4" y1="18" x2="20" y2="18"/><circle cx="10" cy="18" r="2.2" fill="{c}"/></svg>"#
        }
        "play" => {
            r#"<svg viewBox="0 0 24 24" fill="{c}" stroke="none"><path d="M7 5.2a1.2 1.2 0 0 1 1.82-1.03l11.2 6.8a1.2 1.2 0 0 1 0 2.06l-11.2 6.8A1.2 1.2 0 0 1 7 18.8V5.2z"/></svg>"#
        }
        "plus" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="2.2" stroke-linecap="round"><line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/></svg>"#
        }
        "refresh" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12a9 9 0 1 1-2.64-6.36"/><polyline points="21 3 21 9 15 9"/></svg>"#
        }
        "shield" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/><polyline points="9 12 11 14 15 10"/></svg>"#
        }
        "moon" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z"/></svg>"#
        }
        "sun" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="4"/><line x1="12" y1="2" x2="12" y2="5"/><line x1="12" y1="19" x2="12" y2="22"/><line x1="4.22" y1="4.22" x2="6.34" y2="6.34"/><line x1="17.66" y1="17.66" x2="19.78" y2="19.78"/><line x1="2" y1="12" x2="5" y2="12"/><line x1="19" y1="12" x2="22" y2="12"/><line x1="4.22" y1="19.78" x2="6.34" y2="17.66"/><line x1="17.66" y1="6.34" x2="19.78" y2="4.22"/></svg>"#
        }
        "auto_theme" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 3a9 9 0 0 0 0 18z" fill="{c}" stroke="none"/></svg>"#
        }
        "check" => {
            r#"<svg viewBox="0 0 16 16" fill="none" stroke="{c}" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><polyline points="3.2 8.4 6.5 11.7 12.8 4.4"/></svg>"#
        }
        "headset" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="7" width="20" height="10" rx="3.5"/><path d="M9.5 17l1.3-2.2a1.4 1.4 0 0 1 2.4 0L14.5 17"/></svg>"#
        }
        "warning" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M10.3 3.9L1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/><line x1="12" y1="9" x2="12" y2="13"/><circle cx="12" cy="17" r="0.8" fill="{c}"/></svg>"#
        }
        "cast" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M2 8V6a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-6"/><path d="M2 12a9 9 0 0 1 8 8"/><path d="M2 16a5 5 0 0 1 4 4"/><line x1="2" y1="20" x2="2.01" y2="20"/></svg>"#
        }
        "wifi" => {
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.6a10 10 0 0 1 14 0"/><path d="M8.5 16.1a5.5 5.5 0 0 1 7 0"/><circle cx="12" cy="19.5" r="1" fill="{c}"/></svg>"#
        }
        "stop" => {
            r#"<svg viewBox="0 0 24 24" fill="{c}" stroke="none"><rect x="6" y="6" width="12" height="12" rx="2.2"/></svg>"#
        }
        _ => {
            // "gear"
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="{c}" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg>"#
        }
    }
}

pub fn render_svg_pixbuf(svg_markup: &str, width: i32, height: i32) -> Option<gdk_pixbuf::Pixbuf> {
    let loader = gdk_pixbuf::PixbufLoader::with_mime_type("image/svg+xml").ok()?;
    loader.set_size(width.max(1), height.max(1));
    loader.write(svg_markup.as_bytes()).ok()?;
    loader.close().ok()?;
    loader.pixbuf()
}

pub fn svg_texture(name: &str, color: &str, size: i32) -> Option<gdk::Texture> {
    let svg = svg_template(name).replace("{c}", color);
    let pb = render_svg_pixbuf(&svg, size * 2, size * 2)?;
    Some(gdk::Texture::for_pixbuf(&pb))
}

pub fn svg_image(name: &str, color: &str, size: i32) -> gtk4::Image {
    let img = gtk4::Image::new();
    img.set_pixel_size(size);
    set_image_svg(&img, name, color, size);
    img
}

pub fn set_image_svg(img: &gtk4::Image, name: &str, color: &str, size: i32) {
    img.set_pixel_size(size);
    if let Some(tex) = svg_texture(name, color, size) {
        img.set_paintable(Some(&tex));
    }
}

/// Render the embedded VR Deck SVG icon to ARGB32 network-order bytes for StatusNotifierItem (`ksni`).
pub fn render_app_icon_argb32(size: i32) -> Option<Vec<u8>> {
    let pb = render_svg_pixbuf(APP_ICON_SVG, size, size)?;
    let w = pb.width() as usize;
    let h = pb.height() as usize;
    let stride = pb.rowstride() as usize;
    let n_ch = pb.n_channels() as usize;
    let pixels = unsafe { pb.pixels() };
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        let row = &pixels[y * stride..];
        for x in 0..w {
            let src = x * n_ch;
            let dst = (y * w + x) * 4;
            let r = row[src];
            let g = row[src + 1];
            let b = row[src + 2];
            let a = if n_ch >= 4 { row[src + 3] } else { 255 };
            out[dst] = a;
            out[dst + 1] = r;
            out[dst + 2] = g;
            out[dst + 3] = b;
        }
    }
    Some(out)
}
