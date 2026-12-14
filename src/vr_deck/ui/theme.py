"""Native KDE/GNOME-aware theming for VR Deck."""
from __future__ import annotations

from PySide6.QtCore import Qt
from PySide6.QtGui import QColor, QPalette
from PySide6.QtWidgets import QApplication


def _blend(c1: QColor, c2: QColor, ratio: float) -> str:
    """Blend two QColors (0.0 = c1, 1.0 = c2) and return #rrggbb."""
    r = int(c1.red() * (1.0 - ratio) + c2.red() * ratio)
    g = int(c1.green() * (1.0 - ratio) + c2.green() * ratio)
    b = int(c1.blue() * (1.0 - ratio) + c2.blue() * ratio)
    return f"#{r:02x}{g:02x}{b:02x}"


def is_dark_palette(app: QApplication | None = None) -> bool:
    """Detect whether the active KDE/GNOME/Qt palette is dark."""
    inst = app or QApplication.instance()
    if isinstance(inst, QApplication):
        try:
            scheme = inst.styleHints().colorScheme()
            if scheme == Qt.ColorScheme.Dark:
                return True
            if scheme == Qt.ColorScheme.Light:
                return False
        except Exception:
            pass
        pal = inst.palette()
        return pal.color(QPalette.ColorRole.Window).lightness() < 128
    return True


def theme_tokens(app: QApplication | None = None) -> dict[str, str]:
    """Derive clean, native UI tokens from the active KDE/GNOME QPalette."""
    inst = app or QApplication.instance()
    pal = inst.palette() if isinstance(inst, QApplication) else QPalette()
    dark = is_dark_palette(inst if isinstance(inst, QApplication) else None)

    win = pal.color(QPalette.ColorRole.Window)
    base = pal.color(QPalette.ColorRole.Base)
    alt_base = pal.color(QPalette.ColorRole.AlternateBase)
    btn = pal.color(QPalette.ColorRole.Button)
    text = pal.color(QPalette.ColorRole.WindowText)
    btn_text = pal.color(QPalette.ColorRole.ButtonText)
    accent = pal.color(QPalette.ColorRole.Highlight)
    accent_text = pal.color(QPalette.ColorRole.HighlightedText)
    mid = pal.color(QPalette.ColorRole.Mid)

    # Guard against uninitialized/degenerate palettes in offscreen tests
    if not win.isValid() or win == text:
        win = QColor("#202328" if dark else "#f4f5f7")
        base = QColor("#181a1f" if dark else "#ffffff")
        alt_base = QColor("#252930" if dark else "#eef0f3")
        btn = QColor("#2b3038" if dark else "#e7e9ed")
        text = QColor("#eff1f5" if dark else "#1e2024")
        btn_text = text
        accent = QColor("#3daee9" if dark else "#1d70b8")
        accent_text = QColor("#ffffff")
        mid = QColor("#3b414b" if dark else "#cfd4dc")

    card = _blend(win, base, 0.45) if dark else base.name()
    side = _blend(win, base, 0.3)
    border = _blend(win, text, 0.14 if dark else 0.13)
    border_strong = _blend(win, text, 0.24 if dark else 0.22)
    muted = _blend(text, win, 0.38)
    hover = _blend(btn, text, 0.08)
    pressed = _blend(btn, text, 0.14)

    ok_fg = "#4ade80" if dark else "#15803d"
    ok_bg = _blend(win, QColor("#16a34a"), 0.20 if dark else 0.12)
    ok_bd = _blend(win, QColor("#22c55e"), 0.45 if dark else 0.35)

    warn_fg = "#fbbf24" if dark else "#b45309"
    warn_bg = _blend(win, QColor("#d97706"), 0.20 if dark else 0.12)
    warn_bd = _blend(win, QColor("#f59e0b"), 0.45 if dark else 0.35)

    err_fg = "#fb7185" if dark else "#be123c"
    err_bg = _blend(win, QColor("#e11d48"), 0.20 if dark else 0.10)
    err_bd = _blend(win, QColor("#f43f5e"), 0.45 if dark else 0.35)

    info_fg = accent.name()
    info_bg = _blend(win, accent, 0.18 if dark else 0.12)
    info_bd = _blend(win, accent, 0.45 if dark else 0.35)

    return {
        "dark": "1" if dark else "0",
        "win": win.name(),
        "base": base.name(),
        "alt_base": alt_base.name(),
        "card": card,
        "side": side,
        "btn": btn.name(),
        "btn_text": btn_text.name(),
        "hover": hover,
        "pressed": pressed,
        "text": text.name(),
        "muted": muted,
        "border": border,
        "border_strong": border_strong,
        "mid": mid.name(),
        "accent": accent.name(),
        "accent_hover": _blend(accent, QColor("#ffffff"), 0.12),
        "accent_text": accent_text.name(),
        "ok_fg": ok_fg,
        "ok_bg": ok_bg,
        "ok_bd": ok_bd,
        "warn_fg": warn_fg,
        "warn_bg": warn_bg,
        "warn_bd": warn_bd,
        "err_fg": err_fg,
        "err_bg": err_bg,
        "err_bd": err_bd,
        "info_fg": info_fg,
        "info_bg": info_bg,
        "info_bd": info_bd,
    }


def build_native_stylesheet(app: QApplication | None = None) -> str:
    """Build a restraint, native-feeling stylesheet bound to the KDE/GNOME palette."""
    t = theme_tokens(app)
    return f"""
QMainWindow, QWidget#CentralRoot, QDialog {{
    background-color: {t['win']};
    color: {t['text']};
    font-size: 13px;
}}

QTabWidget::pane {{
    border: none;
    background-color: {t['win']};
    margin-top: 6px;
}}

QTabBar::tab {{
    background-color: transparent;
    color: {t['muted']};
    border: none;
    border-radius: 8px;
    padding: 8px 16px;
    margin-right: 4px;
    font-size: 13px;
    font-weight: 600;
}}

QTabBar::tab:selected {{
    background-color: {t['card']};
    color: {t['text']};
    border: 1px solid {t['border']};
}}

QTabBar::tab:hover:!selected {{
    color: {t['text']};
    background-color: {t['hover']};
}}

QFrame#Card, QGroupBox {{
    background-color: {t['card']};
    border: 1px solid {t['border']};
    border-radius: 10px;
}}

QFrame#HeroCard {{
    background-color: {t['card']};
    border: 1px solid {t['border_strong']};
    border-radius: 12px;
}}

QFrame#WarnBanner {{
    background-color: {t['warn_bg']};
    border: 1px solid {t['warn_bd']};
    border-radius: 10px;
}}

QFrame#ChatPreview {{
    background-color: {t['base']};
    border: 1px solid {t['border_strong']};
    border-radius: 12px;
}}

QGroupBox {{
    margin-top: 10px;
    padding: 24px 12px 12px 12px;
    font-weight: 600;
    color: {t['text']};
}}

QGroupBox::title {{
    subcontrol-origin: border;
    subcontrol-position: top left;
    left: 12px;
    top: 6px;
    padding: 0 4px;
    background: transparent;
    color: {t['muted']};
}}

QLabel#Muted {{
    color: {t['muted']};
}}

QLabel#CardTitle {{
    color: {t['muted']};
    font-size: 11px;
    font-weight: 600;
}}

QLabel#CardValue {{
    color: {t['text']};
    font-size: 22px;
    font-weight: 700;
}}

QLabel#BrandTitle {{
    font-size: 16px;
    font-weight: 700;
    color: {t['text']};
}}

QLabel#SectionTitle {{
    font-size: 15px;
    font-weight: 700;
    color: {t['text']};
}}

QLabel#HintText {{
    color: {t['info_fg']};
}}

QLabel#CmdPreview {{
    background-color: {t['base']};
    color: {t['text']};
    border: 1px solid {t['border']};
    border-radius: 5px;
    padding: 6px 8px;
    font-family: monospace;
    font-size: 12px;
}}

QPushButton {{
    background-color: {t['btn']};
    color: {t['btn_text']};
    border: 1px solid {t['border_strong']};
    border-radius: 8px;
    padding: 7px 14px;
    min-height: 22px;
    font-weight: 600;
}}

QPushButton:hover {{
    background-color: {t['hover']};
}}

QPushButton:pressed {{
    background-color: {t['pressed']};
}}

QPushButton:disabled {{
    color: {t['muted']};
    background-color: {t['side']};
    border-color: {t['border']};
}}

QPushButton#Primary {{
    background-color: {t['accent']};
    color: {t['accent_text']};
    border: 1px solid {t['accent']};
}}

QPushButton#Primary:hover {{
    background-color: {t['accent_hover']};
}}

QPushButton#HeroPrimary {{
    background-color: {t['accent']};
    color: {t['accent_text']};
    border: 1px solid {t['accent']};
    border-radius: 10px;
    padding: 10px 22px;
    min-height: 28px;
    font-size: 14px;
    font-weight: 700;
}}

QPushButton#HeroPrimary:hover {{
    background-color: {t['accent_hover']};
}}

QPushButton#GhostLink {{
    background-color: transparent;
    color: {t['muted']};
    border: none;
    padding: 4px 6px;
    font-weight: 600;
}}

QPushButton#GhostLink:hover {{
    color: {t['text']};
}}

QPushButton#Success {{
    background-color: #16a34a;
    color: #ffffff;
    border: 1px solid #15803d;
}}

QPushButton#Success:hover {{
    background-color: #15803d;
}}

QPushButton#Danger {{
    background-color: #dc2626;
    color: #ffffff;
    border: 1px solid #b91c1c;
}}

QPushButton#Danger:hover {{
    background-color: #b91c1c;
}}

QLineEdit, QComboBox, QSpinBox, QDoubleSpinBox {{
    background-color: {t['base']};
    color: {t['text']};
    border: 1px solid {t['border_strong']};
    border-radius: 5px;
    padding: 5px 8px;
    min-height: 20px;
    selection-background-color: {t['accent']};
    selection-color: {t['accent_text']};
}}

QLineEdit:focus, QComboBox:focus, QSpinBox:focus, QDoubleSpinBox:focus {{
    border-color: {t['accent']};
}}

QComboBox::drop-down {{
    border: none;
    width: 22px;
}}

QPlainTextEdit#LogView, QPlainTextEdit#PreviewBox {{
    background-color: {t['base']};
    color: {t['text']};
    border: 1px solid {t['border']};
    border-radius: 6px;
    font-family: monospace;
    font-size: 12px;
    padding: 8px 10px;
}}

QPlainTextEdit#PreviewBox {{
    color: {t['text']};
    font-size: 13px;
}}

QScrollArea {{
    border: none;
    background: transparent;
}}

QWidget#ScrollBody {{
    background-color: {t['win']};
}}

QCheckBox, QRadioButton {{
    spacing: 8px;
}}

QCheckBox::indicator {{
    width: 16px;
    height: 16px;
    border-radius: 4px;
    border: 1px solid {t['border_strong']};
    background: {t['base']};
}}

QCheckBox::indicator:checked {{
    background: {t['accent']};
    border-color: {t['accent']};
}}

/* Setup wizard */
QFrame#WizardHeader {{
    background-color: {t['side']};
    border-bottom: 1px solid {t['border']};
}}

QFrame#WizardSide {{
    background-color: {t['side']};
    border-right: 1px solid {t['border']};
}}

QFrame#WizardFooter {{
    background-color: {t['side']};
    border-top: 1px solid {t['border']};
}}

QFrame#WizardStep {{
    background: transparent;
    border: none;
    border-radius: 6px;
}}

QScrollArea#WizardPage, QWidget#WizardPageBody {{
    background: {t['win']};
    border: none;
}}

QLabel#WizardTitle {{
    font-size: 18px;
    font-weight: 700;
    color: {t['text']};
}}

QLabel#WizardHero {{
    font-size: 20px;
    font-weight: 700;
    color: {t['text']};
}}

QLabel#WizardBadge {{
    background: {t['info_bg']};
    color: {t['info_fg']};
    border: 1px solid {t['info_bd']};
    border-radius: 6px;
    padding: 3px 9px;
    font-weight: 600;
}}
"""


DARK_STYLESHEET = build_native_stylesheet(None)


def apply_system_theme(app: QApplication) -> None:
    """Apply system-bound KDE/GNOME stylesheet and keep it synced on palette/scheme changes."""
    def _refresh(*_args: object) -> None:
        app.setStyleSheet(build_native_stylesheet(app))

    _refresh()
    if not getattr(app, "_vr_deck_theme_bound", False):
        app._vr_deck_theme_bound = True  # type: ignore[attr-defined]
        try:
            app.styleHints().colorSchemeChanged.connect(_refresh)
        except Exception:
            pass
        try:
            app.paletteChanged.connect(_refresh)
        except Exception:
            pass
