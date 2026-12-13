"""Dark modern Qt stylesheet with uniform input/box alignment for VR Deck."""
from __future__ import annotations

DARK_STYLESHEET = """
QMainWindow, QWidget#CentralRoot {
    background-color: #0d1117;
    color: #e6edf3;
    font-family: "Noto Sans", "Inter", "Segoe UI", sans-serif;
    font-size: 13px;
}

QTabWidget::pane {
    border: 1px solid #262c36;
    border-radius: 10px;
    background-color: #0d1117;
    margin-top: 4px;
}

QTabBar::tab {
    background-color: #161b22;
    color: #8b949e;
    border: 1px solid #262c36;
    border-bottom: none;
    border-top-left-radius: 8px;
    border-top-right-radius: 8px;
    padding: 8px 16px;
    margin-right: 4px;
    font-weight: 600;
}

QTabBar::tab:selected {
    background-color: #1f2633;
    color: #38bdf8;
    border-color: #38bdf8;
}

QTabBar::tab:hover:!selected {
    color: #e6edf3;
    background-color: #1b212b;
}

QFrame#Card, QGroupBox {
    background-color: #161b22;
    border: 1px solid #262c36;
    border-radius: 10px;
}

QGroupBox {
    margin-top: 8px;
    padding: 28px 14px 12px 14px;
    font-weight: 700;
    color: #cbd5e1;
}

QGroupBox::title {
    subcontrol-origin: border;
    subcontrol-position: top left;
    left: 14px;
    top: 7px;
    padding: 0 2px;
    background: transparent;
    color: #94a3b8;
}

QLabel#Muted {
    color: #8b949e;
}

QLabel#CardTitle {
    color: #94a3b8;
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.6px;
    text-transform: uppercase;
}

QLabel#CardValue {
    color: #f8fafc;
    font-size: 24px;
    font-weight: 700;
}

QPushButton {
    background-color: #21262d;
    color: #e6edf3;
    border: 1px solid #30363d;
    border-radius: 7px;
    padding: 6px 14px;
    min-height: 20px;
    font-weight: 600;
}

QPushButton:hover {
    background-color: #2c333d;
    border-color: #485362;
}

QPushButton:pressed {
    background-color: #1a2027;
}

QPushButton:disabled {
    color: #6e7681;
    background-color: #161b22;
    border-color: #21262d;
}

QPushButton#Primary {
    background-color: #0284c7;
    color: #ffffff;
    border: 1px solid #38bdf8;
}

QPushButton#Primary:hover {
    background-color: #0ea5e9;
}

QPushButton#Success {
    background-color: #059669;
    color: #ffffff;
    border: 1px solid #34d399;
}

QPushButton#Success:hover {
    background-color: #10b981;
}

QPushButton#Danger {
    background-color: #9f1239;
    color: #ffffff;
    border: 1px solid #fb7185;
}

QPushButton#Danger:hover {
    background-color: #be123c;
}

QLineEdit, QComboBox, QSpinBox, QDoubleSpinBox {
    background-color: #0b0e14;
    color: #e6edf3;
    border: 1px solid #30363d;
    border-radius: 6px;
    padding: 6px 10px;
    min-height: 20px;
    selection-background-color: #0284c7;
    selection-color: #ffffff;
}

QLineEdit:focus, QComboBox:focus, QSpinBox:focus, QDoubleSpinBox:focus {
    border-color: #38bdf8;
}

QComboBox::drop-down {
    border: none;
    width: 24px;
}

QPlainTextEdit#LogView, QPlainTextEdit#PreviewBox {
    background-color: #090c10;
    color: #d1d5db;
    border: 1px solid #262c36;
    border-radius: 8px;
    font-family: "JetBrains Mono", "Fira Code", monospace;
    font-size: 12px;
    padding: 8px 10px;
}

QPlainTextEdit#PreviewBox {
    color: #7dd3fc;
    font-size: 13px;
}

QScrollArea {
    border: none;
    background: transparent;
}

QWidget#ScrollBody {
    background-color: #0d1117;
}

QCheckBox, QRadioButton {
    spacing: 8px;
}

QCheckBox::indicator {
    width: 17px;
    height: 17px;
    border-radius: 4px;
    border: 1px solid #475569;
    background: #0b0e14;
}

QCheckBox::indicator:checked {
    background: #0284c7;
    border-color: #38bdf8;
}

/* Setup wizard */
QDialog {
    background-color: #0d1117;
    color: #e6edf3;
    font-family: "Noto Sans", "Inter", "Segoe UI", sans-serif;
    font-size: 13px;
}

QDialog QLabel {
    color: #e6edf3;
}

QDialog QCheckBox {
    color: #e6edf3;
    spacing: 8px;
}

QFrame#WizardHeader {
    background-color: #111827;
    border-bottom: 1px solid #262c36;
}

QFrame#WizardSide {
    background-color: #0f141c;
    border-right: 1px solid #262c36;
}

QFrame#WizardFooter {
    background-color: #111827;
    border-top: 1px solid #262c36;
}

QFrame#WizardStep {
    background: transparent;
    border: none;
    border-radius: 8px;
}

QScrollArea#WizardPage {
    background: #0d1117;
    border: none;
}

QWidget#WizardPageBody {
    background: #0d1117;
}

QLabel#WizardTitle {
    font-size: 20px;
    font-weight: 800;
    color: #f8fafc;
}

QLabel#WizardHero {
    font-size: 22px;
    font-weight: 800;
    color: #f8fafc;
}

QLabel#WizardBadge {
    background: #1f2633;
    color: #7dd3fc;
    border: 1px solid #30363d;
    border-radius: 10px;
    padding: 4px 10px;
    font-weight: 700;
}
"""
