//! Modern Obsidian Dark & Alabaster Light GTK4/libadwaita theme engine with OS/Night/Day sync.

use std::cell::RefCell;

use gtk4::gdk;
use libadwaita as adw;

#[derive(Clone, Copy, Debug)]
pub struct ThemeTokens {
    pub dark: bool,
    pub win: &'static str,
    pub side: &'static str,
    pub card: &'static str,
    pub card_alt: &'static str,
    pub base: &'static str,
    pub alt_base: &'static str,
    pub btn: &'static str,
    pub btn_text: &'static str,
    pub hover: &'static str,
    pub pressed: &'static str,
    pub text: &'static str,
    pub text_sec: &'static str,
    pub muted: &'static str,
    pub border: &'static str,
    pub border_strong: &'static str,
    pub accent: &'static str,
    pub accent_hover: &'static str,
    pub accent_pressed: &'static str,
    pub accent_soft: &'static str,
    pub accent_text: &'static str,
    pub ok_fg: &'static str,
    pub ok_bg: &'static str,
    pub ok_bd: &'static str,
    pub warn_fg: &'static str,
    pub warn_bg: &'static str,
    pub warn_bd: &'static str,
    pub err_fg: &'static str,
    pub err_bg: &'static str,
    pub err_bd: &'static str,
    pub info_fg: &'static str,
    pub info_bg: &'static str,
    pub info_bd: &'static str,
}

const DARK_TOKENS: ThemeTokens = ThemeTokens {
    dark: true,
    win: "#0d1016",
    side: "#12161f",
    card: "#161b26",
    card_alt: "#1b212f",
    base: "#10141d",
    alt_base: "#1a202e",
    btn: "#1e2534",
    btn_text: "#e6ebf5",
    hover: "#252e41",
    pressed: "#2c364c",
    text: "#eef2f9",
    text_sec: "#9aa6bc",
    muted: "#728099",
    border: "#232b3b",
    border_strong: "#323d54",
    accent: "#4f86ff",
    accent_hover: "#6697ff",
    accent_pressed: "#3d73eb",
    accent_soft: "#172542",
    accent_text: "#ffffff",
    ok_fg: "#34d399",
    ok_bg: "#102822",
    ok_bd: "#1b4d3e",
    warn_fg: "#fbbf24",
    warn_bg: "#2b2111",
    warn_bd: "#59411b",
    err_fg: "#fb7185",
    err_bg: "#2c151c",
    err_bd: "#5f2534",
    info_fg: "#7aa8ff",
    info_bg: "#152138",
    info_bd: "#284170",
};

const LIGHT_TOKENS: ThemeTokens = ThemeTokens {
    dark: false,
    win: "#f4f6fa",
    side: "#eaeef5",
    card: "#ffffff",
    card_alt: "#f7f9fc",
    base: "#f8f9fc",
    alt_base: "#eef1f7",
    btn: "#ffffff",
    btn_text: "#182030",
    hover: "#eef2f8",
    pressed: "#e2e8f2",
    text: "#111827",
    text_sec: "#475569",
    muted: "#64748b",
    border: "#dde3ee",
    border_strong: "#c6d0e1",
    accent: "#2563eb",
    accent_hover: "#1d4ed8",
    accent_pressed: "#1e40af",
    accent_soft: "#e8f0fe",
    accent_text: "#ffffff",
    ok_fg: "#15803d",
    ok_bg: "#ecfdf5",
    ok_bd: "#bbf7d0",
    warn_fg: "#b45309",
    warn_bg: "#fffbeb",
    warn_bd: "#fde68a",
    err_fg: "#be123c",
    err_bg: "#fff1f2",
    err_bd: "#fecdd3",
    info_fg: "#1d4ed8",
    info_bg: "#eff6ff",
    info_bd: "#bfdbfe",
};

thread_local! {
    static CSS_PROVIDER: RefCell<Option<gtk4::CssProvider>> = const { RefCell::new(None) };
    static THEME_MODE: RefCell<String> = RefCell::new("auto".to_string());
}

pub fn is_dark_theme() -> bool {
    let mode = THEME_MODE.with(|m| m.borrow().clone());
    match mode.as_str() {
        "dark" => true,
        "light" => false,
        _ => adw::StyleManager::default().is_dark(),
    }
}

pub fn theme_tokens() -> ThemeTokens {
    if is_dark_theme() {
        DARK_TOKENS
    } else {
        LIGHT_TOKENS
    }
}

pub fn parse_hex_rgb(hex: &str) -> (f64, f64, f64) {
    let s = hex.trim_start_matches('#');
    if s.len() >= 6 {
        let r = u8::from_str_radix(&s[0..2], 16).unwrap_or(128) as f64 / 255.0;
        let g = u8::from_str_radix(&s[2..4], 16).unwrap_or(128) as f64 / 255.0;
        let b = u8::from_str_radix(&s[4..6], 16).unwrap_or(128) as f64 / 255.0;
        (r, g, b)
    } else {
        (0.5, 0.5, 0.5)
    }
}

pub fn build_css(t: ThemeTokens) -> String {
    let popover_shadow = if t.dark {
        "0 10px 28px rgba(0, 0, 0, 0.55)"
    } else {
        "0 8px 24px rgba(15, 23, 42, 0.14)"
    };
    format!(
        r#"
/* Override GNOME/libadwaita system accent & surface variables so OS orange/brown never bleeds in */
@define-color accent_bg_color {accent};
@define-color accent_fg_color {accent_text};
@define-color accent_color {accent};
@define-color window_bg_color {win};
@define-color window_fg_color {text};
@define-color view_bg_color {base};
@define-color view_fg_color {text};
@define-color headerbar_bg_color {side};
@define-color headerbar_fg_color {text};
@define-color card_bg_color {card};
@define-color card_fg_color {text};
@define-color dialog_bg_color {win};
@define-color dialog_fg_color {text};
@define-color popover_bg_color {card};
@define-color popover_fg_color {text};
@define-color sidebar_bg_color {side};
@define-color sidebar_fg_color {text};
@define-color headerbar_backdrop_color {side};
@define-color sidebar_backdrop_color {side};

:root {{
    --accent-bg-color: {accent};
    --accent-fg-color: {accent_text};
    --accent-color: {accent};
    --window-bg-color: {win};
    --window-fg-color: {text};
    --view-bg-color: {base};
    --view-fg-color: {text};
    --headerbar-bg-color: {side};
    --headerbar-fg-color: {text};
    --card-bg-color: {card};
    --card-fg-color: {text};
    --dialog-bg-color: {win};
    --dialog-fg-color: {text};
    --popover-bg-color: {card};
    --popover-fg-color: {text};
}}

window, .vr-root, .scroll-body {{
    background-color: {win};
    color: {text};
    font-size: 13px;
}}

headerbar.vr-header {{
    background-color: {side};
    background-image: none;
    border-bottom: 1px solid {border};
    box-shadow: none;
    min-height: 36px;
}}

/* --- Left Navigation Sidebar --- */
.vr-sidebar {{
    background-color: {side};
    border-right: 1px solid {border};
}}

.brand-title {{
    font-size: 15px;
    font-weight: 700;
    color: {text};
    letter-spacing: 0.2px;
}}

.version-badge {{
    background-color: {card_alt};
    color: {muted};
    border: 1px solid {border};
    border-radius: 5px;
    padding: 2px 7px;
    font-size: 10.5px;
    font-weight: 600;
}}

button.nav-item {{
    background-color: transparent;
    background-image: none;
    color: {text_sec};
    border: 1px solid transparent;
    border-radius: 8px;
    padding: 8px 11px;
    min-height: 0px;
    font-size: 13px;
    font-weight: 600;
    box-shadow: none;
}}

button.nav-item:hover {{
    background-color: {hover};
    color: {text};
}}

button.nav-item.nav-active {{
    background-color: {accent_soft};
    color: {accent};
    border: 1px solid {info_bd};
}}

.sidebar-footer {{
    background-color: {card};
    border: 1px solid {border};
    border-radius: 10px;
    padding: 10px 11px;
}}

button.utility-btn {{
    background-color: {card_alt};
    background-image: none;
    color: {text_sec};
    border: 1px solid {border};
    border-radius: 7px;
    padding: 4px 8px;
    min-height: 0px;
    font-size: 11.5px;
    font-weight: 600;
    box-shadow: none;
}}

button.utility-btn:hover {{
    background-color: {hover};
    color: {text};
    border-color: {border_strong};
}}

/* --- Cards & Banners --- */
.vr-card {{
    background-color: {card};
    border: 1px solid {border};
    border-radius: 11px;
}}

.vr-hero-card {{
    background-color: {card};
    border: 1px solid {border};
    border-radius: 12px;
}}

.game-card {{
    background-color: {card};
    border: 1px solid {border};
    border-radius: 12px;
}}

.game-card:hover {{
    background-color: {card_alt};
    border-color: {accent};
}}

.game-card-title {{
    color: {text};
    font-size: 13px;
    font-weight: 700;
}}

button.preset-card {{
    background-color: {card};
    background-image: none;
    border: 1px solid {border};
    border-radius: 11px;
    padding: 12px 14px;
    box-shadow: none;
}}

button.preset-card:hover {{
    border-color: {border_strong};
    background-color: {card_alt};
}}

button.preset-card.preset-selected {{
    background-color: {accent_soft};
    border: 2px solid {accent};
}}

.info-banner {{
    background-color: {info_bg};
    border: 1px solid {info_bd};
    border-radius: 9px;
    padding: 9px 14px;
}}

.warn-banner {{
    background-color: {warn_bg};
    border: 1px solid {warn_bd};
    border-radius: 9px;
    padding: 10px 14px;
}}

.chat-preview {{
    background-color: {base};
    border: 1px solid {border};
    border-radius: 10px;
    padding: 12px 14px;
}}

/* --- Status Pills --- */
.status-pill {{
    border-radius: 6px;
    padding: 2px 8px;
    font-size: 11px;
    font-weight: 600;
    background-color: {card_alt};
    color: {muted};
    border: 1px solid {border};
}}

.status-pill.pill-ok {{
    background-color: {ok_bg};
    color: {ok_fg};
    border-color: {ok_bd};
}}

.status-pill.pill-warn {{
    background-color: {warn_bg};
    color: {warn_fg};
    border-color: {warn_bd};
}}

.status-pill.pill-error {{
    background-color: {err_bg};
    color: {err_fg};
    border-color: {err_bd};
}}

.status-pill.pill-info {{
    background-color: {info_bg};
    color: {info_fg};
    border-color: {info_bd};
}}

.status-pill.pill-muted {{
    background-color: {card_alt};
    color: {muted};
    border-color: {border};
}}

/* --- Typography --- */
.page-title {{
    font-size: 20px;
    font-weight: 700;
    color: {text};
}}

.section-title {{
    font-size: 14px;
    font-weight: 700;
    color: {text};
}}

.card-title {{
    font-size: 11.5px;
    font-weight: 600;
    color: {text_sec};
}}

.card-value {{
    font-size: 18px;
    font-weight: 700;
    color: {text};
}}

.bpm-big {{
    font-size: 26px;
    font-weight: 700;
    color: {text};
}}

.muted {{
    color: {muted};
}}

.secondary {{
    color: {text_sec};
}}

.hint-text {{
    color: {info_fg};
}}

.error-text {{
    color: {err_fg};
    font-weight: 600;
}}

.wizard-header {{
    background-color: {side};
    border-bottom: 1px solid {border};
    padding: 12px 20px;
}}

.wizard-footer {{
    background-color: {side};
    border-top: 1px solid {border};
    padding: 12px 20px;
}}

.wizard-hero {{
    font-size: 19px;
    font-weight: 700;
    color: {text};
}}

/* --- Clean Proportioned Buttons (GTK4 min-height is content-box, so keep 0 + crisp padding!) --- */
button.vr-btn {{
    background-color: {btn};
    background-image: none;
    color: {btn_text};
    border: 1px solid {border_strong};
    border-radius: 8px;
    padding: 6px 13px;
    min-height: 0px;
    font-size: 12.5px;
    font-weight: 600;
    box-shadow: none;
}}

button.vr-btn:hover {{
    background-color: {hover};
}}

button.vr-btn:active {{
    background-color: {pressed};
}}

button.vr-btn:disabled {{
    color: {muted};
    background-color: {card_alt};
    border-color: {border};
}}

button.primary-btn {{
    background-color: {accent};
    background-image: none;
    color: {accent_text};
    border: 1px solid {accent};
    border-radius: 8px;
    padding: 6px 14px;
    min-height: 0px;
    font-size: 12.5px;
    font-weight: 600;
    box-shadow: none;
}}

button.primary-btn:hover {{
    background-color: {accent_hover};
    border-color: {accent_hover};
}}

button.primary-btn:active {{
    background-color: {accent_pressed};
}}

button.primary-btn:disabled {{
    opacity: 0.55;
}}

button.hero-btn {{
    background-color: {accent};
    background-image: none;
    color: {accent_text};
    border: 1px solid {accent};
    border-radius: 9px;
    padding: 8px 16px;
    min-height: 0px;
    font-size: 13px;
    font-weight: 700;
    box-shadow: none;
}}

button.hero-btn:hover {{
    background-color: {accent_hover};
    border-color: {accent_hover};
}}

button.hero-btn:active {{
    background-color: {accent_pressed};
}}

button.danger-btn {{
    background-color: {err_bg};
    background-image: none;
    color: {err_fg};
    border: 1px solid {err_bd};
    border-radius: 8px;
    padding: 6px 14px;
    min-height: 0px;
    font-size: 12.5px;
    font-weight: 600;
    box-shadow: none;
}}

button.danger-btn:hover {{
    background-color: #dc2626;
    color: #ffffff;
    border-color: #dc2626;
}}

button.icon-btn {{
    background-color: {btn};
    background-image: none;
    color: {btn_text};
    border: 1px solid {border_strong};
    border-radius: 8px;
    padding: 6px;
    min-width: 0px;
    min-height: 0px;
    box-shadow: none;
}}

button.icon-btn:hover {{
    background-color: {hover};
    border-color: {accent};
}}

button.filter-chip {{
    background-color: transparent;
    background-image: none;
    color: {text_sec};
    border: 1px solid {border};
    border-radius: 7px;
    padding: 4px 11px;
    min-height: 0px;
    font-size: 12px;
    font-weight: 600;
    box-shadow: none;
}}

button.filter-chip:hover {{
    color: {text};
    background-color: {hover};
}}

button.filter-chip.filter-active {{
    background-color: {accent_soft};
    color: {accent};
    border-color: {info_bd};
}}

button.ghost-link {{
    background-color: transparent;
    background-image: none;
    color: {text_sec};
    border: none;
    padding: 4px 6px;
    min-height: 0px;
    font-weight: 600;
    box-shadow: none;
}}

button.ghost-link:hover {{
    color: {text};
}}

/* --- Popovers & Dropdown Menus (matching Obsidian/Alabaster, zero OS tint!) --- */
popover, popover.background {{
    background: transparent;
}}

popover > contents, popover.background > contents, popover.menu > contents {{
    background-color: {card};
    background-image: none;
    color: {text};
    border: 1px solid {border_strong};
    border-radius: 10px;
    padding: 5px;
    box-shadow: {popover_shadow};
}}

popover listview {{
    background-color: transparent;
    color: {text};
}}

popover listview > row {{
    background-color: transparent;
    color: {text};
    border-radius: 6px;
    padding: 6px 10px;
    margin: 1px 0;
}}

popover listview > row:hover {{
    background-color: {hover};
}}

popover listview > row:selected {{
    background-color: {accent_soft};
    color: {accent};
}}

/* --- Inputs, Dropdowns, SpinButtons --- */
entry, passwordentry, spinbutton {{
    background-color: {base};
    background-image: none;
    color: {text};
    border: 1px solid {border_strong};
    border-radius: 7px;
    min-height: 30px;
    box-shadow: none;
}}

passwordentry > text, spinbutton > text {{
    background: transparent;
    border: none;
    box-shadow: none;
}}

entry:focus-within, passwordentry:focus-within, spinbutton:focus-within {{
    border-color: {accent};
    outline: none;
}}

dropdown > button {{
    background-color: {base};
    background-image: none;
    color: {text};
    border: 1px solid {border_strong};
    border-radius: 7px;
    padding: 5px 10px;
    min-height: 0px;
    box-shadow: none;
}}

dropdown > button:hover {{
    background-color: {hover};
    border-color: {border_strong};
}}

/* --- Checkboxes & Compact Pill Toggle Switches --- */
checkbutton {{
    color: {text};
}}

checkbutton > check {{
    min-width: 17px;
    min-height: 17px;
    border-radius: 5px;
    border: 1.5px solid {border_strong};
    background-color: {base};
    background-image: none;
    box-shadow: none;
}}

checkbutton:hover > check {{
    border-color: {accent};
}}

checkbutton > check:checked {{
    background-color: {accent};
    border-color: {accent};
    color: #ffffff;
}}

switch {{
    min-width: 38px;
    min-height: 22px;
    border-radius: 11px;
    padding: 0;
    background-color: {card_alt};
    background-image: none;
    border: 1px solid {border_strong};
    box-shadow: none;
}}

switch:checked {{
    background-color: {accent};
    border-color: {accent};
}}

switch > slider {{
    min-width: 16px;
    min-height: 16px;
    margin: 2px;
    border-radius: 999px;
    background-color: {text_sec};
    background-image: none;
    box-shadow: none;
}}

switch:checked > slider {{
    background-color: #ffffff;
}}

/* --- TextViews & Logs --- */
textview.log-view, textview.log-view text {{
    background-color: {base};
    color: {text};
    font-family: monospace;
    font-size: 12px;
}}

scrolledwindow.log-frame {{
    border: 1px solid {border};
    border-radius: 8px;
    background-color: {base};
}}

/* --- Progress Bars --- */
progressbar trough {{
    background-color: {base};
    border: 1px solid {border};
    border-radius: 5px;
    min-height: 8px;
}}

progressbar progress {{
    background-color: {accent};
    border-radius: 4px;
    min-height: 8px;
}}

progressbar.rssi-bar trough, progressbar.rssi-bar progress {{
    min-height: 18px;
}}

/* --- Lists & Grids --- */
listbox {{
    background-color: {base};
    color: {text};
}}

listbox > row {{
    border-radius: 6px;
    margin: 1px 2px;
}}

listbox > row:selected {{
    background-color: {accent_soft};
    color: {accent};
}}

flowboxchild {{
    padding: 0px;
    background: transparent;
}}

flowboxchild:selected {{
    background: transparent;
}}

stackswitcher > button {{
    background-color: transparent;
    background-image: none;
    color: {text_sec};
    border: 1px solid transparent;
    border-radius: 7px;
    padding: 5px 12px;
    min-height: 22px;
    font-weight: 600;
    box-shadow: none;
}}

stackswitcher > button:checked {{
    background-color: {accent_soft};
    color: {accent};
    border-color: {info_bd};
}}
"#,
        win = t.win,
        side = t.side,
        card = t.card,
        card_alt = t.card_alt,
        base = t.base,
        btn = t.btn,
        btn_text = t.btn_text,
        hover = t.hover,
        pressed = t.pressed,
        text = t.text,
        text_sec = t.text_sec,
        muted = t.muted,
        border = t.border,
        border_strong = t.border_strong,
        accent = t.accent,
        accent_hover = t.accent_hover,
        accent_pressed = t.accent_pressed,
        accent_soft = t.accent_soft,
        accent_text = t.accent_text,
        ok_fg = t.ok_fg,
        ok_bg = t.ok_bg,
        ok_bd = t.ok_bd,
        warn_fg = t.warn_fg,
        warn_bg = t.warn_bg,
        warn_bd = t.warn_bd,
        err_fg = t.err_fg,
        err_bg = t.err_bg,
        err_bd = t.err_bd,
        info_fg = t.info_fg,
        info_bg = t.info_bg,
        info_bd = t.info_bd,
        popover_shadow = popover_shadow,
    )
}

pub fn apply_theme_mode(mode: &str) {
    let norm = match mode {
        "dark" | "light" => mode,
        _ => "auto",
    };
    THEME_MODE.with(|m| *m.borrow_mut() = norm.to_string());

    let sm = adw::StyleManager::default();
    sm.set_color_scheme(match norm {
        "dark" => adw::ColorScheme::ForceDark,
        "light" => adw::ColorScheme::ForceLight,
        _ => adw::ColorScheme::Default,
    });

    reload_css();
}

pub fn reload_css() {
    let css = build_css(theme_tokens());
    CSS_PROVIDER.with(|cell| {
        let mut opt = cell.borrow_mut();
        let provider = opt.get_or_insert_with(|| {
            let p = gtk4::CssProvider::new();
            if let Some(display) = gdk::Display::default() {
                gtk4::style_context_add_provider_for_display(
                    &display,
                    &p,
                    gtk4::STYLE_PROVIDER_PRIORITY_USER + 1,
                );
            }
            p
        });
        provider.load_from_string(&css);
    });
}
