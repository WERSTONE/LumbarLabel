"""Visual design system: colors, palette, global stylesheet, fonts."""
from __future__ import annotations

import os
from pathlib import Path

from PySide6.QtGui import QColor, QFont, QFontDatabase, QPalette
from PySide6.QtWidgets import QApplication

COLORS = {
    # macOS dark appearance-inspired neutral surfaces + system accent colors.
    "bg": "#161617",
    "bg_deep": "#0f1011",
    "bg_panel": "#1c1c1e",
    "bg_card": "#262628",
    "bg_elev": "#303033",
    "bg_hover": "#3a3a3d",
    "border": "#3a3a3d",
    "border_soft": "#2c2c2f",
    "text": "#f5f5f7",
    "muted": "#a1a1a6",
    "faint": "#98989d",
    "accent": "#0a84ff",
    "accent_hover": "#409cff",
    "accent_soft": "#163a5f",
    "cyan": "#64d2ff",
    "green": "#30d158",
    "yellow": "#ffd60a",
    "pink": "#ff375f",
    "orange": "#ff9f0a",
    "red": "#ff453a",
    "purple": "#bf5af2",
}

# 4pt spacing grid shared by UI panels/widgets (SwiftUI-like rhythm).
GRID_UNIT = 4
GAP_XS = 4
GAP_SM = 8
GAP_MD = 12
GAP_LG = 16
RADIUS_CARD = 12
RADIUS_CONTROL = 8


def _register_fonts() -> None:
    windows = Path(os.environ.get("WINDIR", r"C:\Windows")) / "Fonts"
    for name in ("msyh.ttc", "msyhbd.ttc", "simhei.ttf", "simsun.ttc"):
        candidate = windows / name
        if candidate.exists():
            QFontDatabase.addApplicationFont(str(candidate))


_QSS = """
QWidget#AppRoot { background: @bg; }
QWidget { color: @text; }

QWidget#Header {
    background: @bg_panel;
    border-bottom: 1px solid @border_soft;
}
QWidget#ToolStrip {
    background: @bg_panel;
    border-bottom: 1px solid @border_soft;
}
QWidget#LeftPanel, QWidget#RightPanel { background: @bg_panel; }
QWidget#CanvasCard { background: @bg_deep; border: 1px solid @border_soft; border-radius: 12px; }
QGraphicsView#CanvasView { background: @bg_deep; border: 0; }

QLabel { background: transparent; }
QLabel#AppTitle { font-size: 15px; font-weight: 700; color: @text; }
QLabel#AppSubtitle { font-size: 10px; color: @faint; letter-spacing: 1px; }
QLabel#Breadcrumb { font-size: 11px; color: @muted; }
QLabel#SectionTitle { font-size: 11px; font-weight: 700; color: @muted; letter-spacing: 0.8px; }
QLabel#Muted { color: @muted; font-size: 11px; }
QLabel#Faint { color: @faint; font-size: 11px; }
QLabel#Chip {
    background: @bg_elev; border: 1px solid @border; border-radius: 9px;
    padding: 2px 8px; color: @muted; font-size: 11px;
}
QLabel#Lambda {
    color: @text; font-size: 24px; font-weight: 600;
}
QLabel#Metric { color: @text; font-size: 11px; font-weight: 600; }
QLabel#MetricMuted { color: @muted; font-size: 11px; }
QLabel#Toast {
    background: @bg_elev; border: 1px solid @border; border-radius: 8px;
    padding: 9px 16px; color: @text; font-size: 11px;
}
QLabel#ModeBadge {
    background: rgba(28, 28, 30, 0.86);
    border: 1px solid @border;
    border-radius: 13px;
    padding: 4px 14px;
    color: @text;
    font-size: 11px;
    font-weight: 600;
}

QFrame#Card {
    background: @bg_card;
    border: 1px solid @border_soft;
    border-radius: 12px;
}
QFrame#Separator { background: @border_soft; }
QFrame#ZoomPanel {
    background: rgba(38, 38, 40, 0.92);
    border: 1px solid @border;
    border-radius: 12px;
}
QFrame#EmptyState {
    background: rgba(38, 38, 40, 0.78);
    border: 1px solid @border;
    border-radius: 16px;
}
QFrame#EmptyIcon {
    background: @bg_elev;
    border: 1px solid @border;
    border-radius: 16px;
}
QLabel#EmptyTitle { color: @text; font-size: 17px; font-weight: 600; }
QLabel#EmptySubtitle { color: @muted; font-size: 11px; }

QToolButton {
    background: transparent;
    border: 1px solid transparent;
    border-radius: 8px;
    padding: 4px 8px;
    color: @muted;
    font-size: 11px;
}
QToolButton:hover { background: @bg_hover; color: @text; }
QToolButton:pressed { background: @bg_deep; }
QToolButton:checked {
    background: @accent_soft;
    border: 1px solid #2b5f96;
    color: #ffffff;
}
QToolButton:disabled { color: @faint; }
QToolButton:focus { border: 1px solid @accent; }
QToolButton#HeaderButton {
    padding: 6px 10px;
    border: 1px solid @border;
    border-radius: 8px;
    background: @bg_card;
    color: @text;
    font-size: 11px;
}
QToolButton#HeaderButton:hover { background: @bg_hover; border-color: #4a4a4e; }
QToolButton#HeaderButton:disabled {
    color: @faint;
    border-color: @border_soft;
    background: @bg_panel;
}
QToolButton#Primary {
    background: @accent;
    border: 1px solid @accent;
    color: #ffffff;
}
QToolButton#Primary:hover { background: @accent_hover; }
QToolButton#ZoomButton {
    padding: 0;
    border-radius: 7px;
    color: @muted;
    font-size: 15px;
}
QToolButton#ZoomButton:hover { background: @bg_hover; color: @text; }
QToolButton#VertebraButton {
    background: @bg_deep;
    border: 1px solid @border_soft;
    border-radius: 7px;
    padding: 2px 6px;
    color: @muted;
    font-size: 10px;
}
QToolButton#VertebraButton:hover { background: @bg_hover; color: @text; }
QToolButton#VertebraButton:checked {
    background: @accent_soft;
    border: 1px solid #2b5f96;
    color: #ffffff;
}
QToolButton#IconButton {
    padding: 0;
    border: 1px solid transparent;
    border-radius: 5px;
}
QToolButton#IconButton:hover { background: @bg_hover; border-color: @border; }

QPushButton {
    background: @bg_elev;
    border: 1px solid @border;
    border-radius: 8px;
    padding: 5px 10px;
    color: @text;
    font-size: 11px;
}
QPushButton:hover { background: @bg_hover; border-color: #4a4a4e; }
QPushButton:focus { border: 1px solid @accent; }
QPushButton:pressed { background: @bg_deep; }
QPushButton:disabled { color: @faint; border-color: @border_soft; background: @bg_panel; }
QPushButton#Primary {
    background: @accent;
    border: 1px solid @accent;
    color: #ffffff;
    font-weight: 600;
}
QPushButton#Primary:hover { background: @accent_hover; }
QPushButton#Primary:disabled {
    background: #24364a;
    border-color: #2b4058;
    color: #7d8791;
}
QPushButton#Danger {
    color: #ffb3b8;
    background: #3a1a1d;
    border: 1px solid #6b2b30;
}
QPushButton#Danger:hover { background: #4a1f23; }
QPushButton#Danger:disabled {
    color: #7a4a4f;
    background: #241416;
    border-color: #332025;
}
QPushButton#Ghost {
    background: transparent;
    border: 1px solid transparent;
    color: @muted;
}

QDialog { background: @bg_card; }
QComboBox {
    background: @bg_deep;
    border: 1px solid @border;
    border-radius: 8px;
    padding: 4px 8px;
    color: @text;
    font-size: 11px;
    min-height: 20px;
}
QComboBox:hover { border-color: #4a4a4e; }
QComboBox:focus { border-color: @accent; }
QComboBox QAbstractItemView {
    background: @bg_card;
    border: 1px solid @border;
    border-radius: 8px;
    padding: 4px;
    selection-background-color: @accent_soft;
    color: @text;
    outline: 0;
}
QComboBox QAbstractItemView::item {
    min-height: 22px;
    padding: 4px 8px;
    border-radius: 5px;
    background: @bg_card;
    color: @text;
}
QComboBox QAbstractItemView::item:hover { background: @bg_hover; color: @text; }
QComboBox QAbstractItemView::item:selected {
    background: @accent_soft;
    border: 1px solid #2b5f96;
    color: #ffffff;
}

QLineEdit {
    background: @bg_deep;
    border: 1px solid @border;
    border-radius: 8px;
    padding: 6px 10px;
    color: @text;
    selection-background-color: #2f6fed;
    font-size: 11px;
}
QLineEdit:disabled { color: @faint; background: @bg_panel; }
QLineEdit:focus { border: 1px solid @accent; }
QLineEdit::placeholder { color: @faint; }

QTreeWidget, QListWidget {
    background: transparent;
    border: 1px solid transparent;
    border-radius: 8px;
    outline: 0;
    alternate-background-color: rgba(255, 255, 255, 0.02);
    font-size: 11px;
}
QTreeWidget:focus, QListWidget:focus { border-color: @accent; }
QTreeWidget::item { padding: 4px 6px; border-radius: 6px; }
QTreeWidget::item:hover { background: @bg_hover; }
QTreeWidget::item:selected { background: @accent_soft; color: #ffffff; }
QTreeWidget::branch { background: transparent; }
QHeaderView::section {
    background: transparent;
    color: @faint;
    border: 0;
    border-bottom: 1px solid @border_soft;
    padding: 4px 6px;
    font-size: 11px;
}
QListWidget#Filmstrip { background: transparent; border: 1px solid transparent; }
QListWidget#Filmstrip:focus { border-color: @accent; }
QListWidget#Filmstrip::item {
    border: 1px solid transparent;
    border-radius: 7px;
    padding: 3px;
    color: @muted;
}
QListWidget#Filmstrip::item:hover { background: @bg_hover; }
QListWidget#Filmstrip::item:selected {
    background: @accent_soft;
    border: 1px solid #2b5f96;
    color: @text;
}
#BranchBar { background: transparent; }
QToolButton#BranchButton, QToolButton#BranchApply {
    background: transparent;
    color: @muted;
    border: 1px solid transparent;
    border-radius: 6px;
    padding: 3px 8px;
    font-size: 11px;
}
QToolButton#BranchButton:hover, QToolButton#BranchApply:hover {
    color: @text;
    background: @bg_hover;
}
QToolButton#BranchButton:checked {
    background: @accent_soft;
    color: @text;
    border-color: #2b5f96;
}
QToolButton#BranchApply {
    background: @accent_soft;
    color: @text;
    border-color: #2b5f96;
}
QLabel#BranchHint {
    color: #c4b5fd;
    background: rgba(167, 139, 250, 0.12);
    border: 1px solid rgba(167, 139, 250, 0.35);
    border-radius: 4px;
    padding: 1px 7px;
    font-size: 10px;
}

QScrollArea { background: transparent; border: 0; }
QScrollBar:vertical {
    background: transparent; width: 8px; margin: 2px;
}
QScrollBar::handle:vertical {
    background: #48484c; min-height: 30px; border-radius: 4px;
}
QScrollBar::handle:vertical:hover { background: #5c5c61; }
QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical { height: 0; }
QScrollBar:horizontal {
    background: transparent; height: 8px; margin: 2px;
}
QScrollBar::handle:horizontal {
    background: #48484c; min-width: 30px; border-radius: 4px;
}
QScrollBar::handle:horizontal:hover { background: #5c5c61; }
QScrollBar::add-line:horizontal, QScrollBar::sub-line:horizontal { width: 0; }

QSplitter::handle { background: transparent; }
QSplitter::handle:hover { background: @border_soft; }

QStatusBar {
    background: @bg_panel;
    border-top: 1px solid @border_soft;
    color: @faint;
    font-size: 10px;
}
QStatusBar QLabel { color: @muted; font-size: 11px; padding: 0 6px; }

QMenuBar {
    background: transparent;
    color: @muted;
    border: 0;
    padding: 2px 6px;
}
QMenuBar::item {
    background: transparent;
    padding: 4px 10px;
    border-radius: 4px;
}
QMenuBar::item:selected { background: @bg_hover; color: @text; }
QMenuBar::item:pressed { background: @accent_soft; color: @text; }
#WindowTitleBar {
    background: @bg_panel;
    border-bottom: 1px solid @border;
}
QToolButton#TrafficClose, QToolButton#TrafficMin, QToolButton#TrafficMax {
    min-width: 12px;
    max-width: 12px;
    min-height: 12px;
    max-height: 12px;
    border-radius: 6px;
    border: 1px solid rgba(0, 0, 0, 0.28);
    padding: 0;
}
QToolButton#TrafficClose { background: #ff5f57; }
QToolButton#TrafficMin { background: #febc2e; }
QToolButton#TrafficMax { background: #28c840; }
QToolButton#TrafficClose:hover { background: #ff6b63; }
QToolButton#TrafficMin:hover { background: #ffca4f; }
QToolButton#TrafficMax:hover { background: #3ad550; }
#WindowTitle {
    color: @text;
    font-size: 11px;
    font-weight: 600;
    padding: 0 4px;
}
#WindowContext { color: @faint; font-size: 10px; padding: 0 8px; }
QToolButton#WindowButton, QToolButton#CloseWindowButton {
    background: transparent;
    color: @muted;
    border: 0;
    border-radius: 3px;
    font-size: 13px;
}
QToolButton#WindowButton:hover { background: @bg_hover; color: @text; }
QToolButton#CloseWindowButton:hover { background: #b91c1c; color: white; }

QMenu {
    background: @bg_card;
    border: 1px solid @border;
    border-radius: 8px;
    padding: 5px;
}
QMenu::item {
    padding: 6px 22px 6px 12px;
    border-radius: 6px;
    color: @text;
    font-size: 12px;
}
QMenu::item:disabled { color: @faint; }
QMenu::item:selected { background: @accent_soft; color: #ffffff; }
QMenu::separator { height: 1px; background: @border_soft; margin: 4px 6px; }

QToolTip {
    background: @bg_card;
    color: @text;
    border: 1px solid @border;
    border-radius: 6px;
    padding: 5px 8px;
    font-size: 11px;
}

QProgressBar {
    background: @bg_elev;
    border: 0;
    border-radius: 2px;
    max-height: 4px;
    text-align: center;
}
QProgressBar::chunk { background: @accent; border-radius: 2px; }

QMessageBox { background: @bg_card; }
QMessageBox QLabel { color: @text; font-size: 12px; }
"""


def qss() -> str:
    text = _QSS
    for key in sorted(COLORS, key=len, reverse=True):
        text = text.replace("@" + key, COLORS[key])
    return text


def apply_theme(app: QApplication) -> None:
    _register_fonts()
    app.setStyle("Fusion")
    palette = QPalette()
    palette.setColor(QPalette.Window, QColor(COLORS["bg_panel"]))
    palette.setColor(QPalette.WindowText, QColor(COLORS["text"]))
    palette.setColor(QPalette.Base, QColor(COLORS["bg_deep"]))
    palette.setColor(QPalette.AlternateBase, QColor(COLORS["bg_card"]))
    palette.setColor(QPalette.ToolTipBase, QColor(COLORS["bg_card"]))
    palette.setColor(QPalette.ToolTipText, QColor(COLORS["text"]))
    palette.setColor(QPalette.Text, QColor(COLORS["text"]))
    palette.setColor(QPalette.Button, QColor(COLORS["bg_elev"]))
    palette.setColor(QPalette.ButtonText, QColor(COLORS["text"]))
    palette.setColor(QPalette.BrightText, QColor(COLORS["red"]))
    palette.setColor(QPalette.Highlight, QColor(COLORS["accent"]))
    palette.setColor(QPalette.HighlightedText, QColor("#ffffff"))
    for role in (QPalette.Text, QPalette.ButtonText, QPalette.WindowText):
        palette.setColor(QPalette.Disabled, role, QColor(COLORS["faint"]))
    app.setPalette(palette)
    font = QFont("Microsoft YaHei UI", 9)
    font.setStyleStrategy(QFont.PreferAntialias)
    app.setFont(font)
    app.setStyleSheet(qss())
