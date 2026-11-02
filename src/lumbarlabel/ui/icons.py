"""Vector icon set rendered from inline SVG (no external font dependency)."""
from __future__ import annotations

from functools import lru_cache

from PySide6.QtCore import QByteArray, QPointF, QRectF, Qt
from PySide6.QtGui import (
    QColor,
    QGuiApplication,
    QIcon,
    QLinearGradient,
    QPainter,
    QPainterPath,
    QPen,
    QPixmap,
)
from PySide6.QtSvg import QSvgRenderer

from .theme import COLORS

_SVG = {
    "folder": '<path d="M3.5 7.5A2 2 0 0 1 5.5 5.5h3.6l2 2h7.4a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/>',
    "save": (
        '<path d="M5 4h10l4 4v11a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 3 19V5.5A1.5 1.5 0 0 1 4.5 4z"/>'
        '<path d="M8 4v5h7V4"/><path d="M7.5 14h9v6h-9z"/>'
    ),
    "help": (
        '<circle cx="12" cy="12" r="8.5"/>'
        '<path d="M9.6 9.2a2.6 2.6 0 1 1 3.7 2.4c-.7.3-1.2 1-1.2 1.8"/>'
        '<path d="M12 17v.01" stroke-width="2.6"/>'
    ),
    "left": '<path d="M14.5 6 8.5 12l6 6"/>',
    "right": '<path d="M9.5 6l6 6-6 6"/>',
    "fit": (
        '<path d="M4 9V5.5A1.5 1.5 0 0 1 5.5 4H9"/>'
        '<path d="M15 4h3.5A1.5 1.5 0 0 1 20 5.5V9"/>'
        '<path d="M20 15v3.5a1.5 1.5 0 0 1-1.5 1.5H15"/>'
        '<path d="M9 20H5.5A1.5 1.5 0 0 1 4 18.5V15"/>'
    ),
    "contrast": (
        '<circle cx="12" cy="12" r="8.5"/>'
        '<path d="M12 3.5a8.5 8.5 0 0 1 0 17z" fill="@c" stroke="none"/>'
    ),
    "eye": (
        '<path d="M2.5 12S6 6.5 12 6.5 21.5 12 21.5 12 18 17.5 12 17.5 2.5 12 2.5 12z"/>'
        '<circle cx="12" cy="12" r="2.6"/>'
    ),
    "polygon": (
        '<path d="M4 18.5 6.5 6.5l7-3 6 5-2 9.5-8 1z"/>'
        '<circle cx="12" cy="12" r="1" fill="@c" stroke="none"/>'
    ),
    "template": (
        '<rect x="4" y="5" width="16" height="14" rx="2"/>'
        '<path d="M8 12h8"/><path d="M13 9l3 3-3 3"/>'
    ),
    "flip": (
        '<path d="M4 8h9"/><path d="M9 4 4 8l5 4"/>'
        '<path d="M20 16h-9"/><path d="M15 12l5 4-5 4"/>'
    ),
    "edit": (
        '<path d="M5 19l1-4.5L16.5 4a2 2 0 0 1 2.8 0l.7.7a2 2 0 0 1 0 2.8L9.5 18z"/>'
        '<path d="M14.5 6.5 17.5 9.5"/>'
    ),
    "trash": (
        '<path d="M4.5 7h15"/><path d="M9 7V4.5h6V7"/>'
        '<path d="M6.5 7l1 13h9l1-13"/><path d="M10 11v5M14 11v5"/>'
    ),
    "plus": '<path d="M12 5v14M5 12h14"/>',
    "minus": '<path d="M5 12h14"/>',
    "search": '<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4 4"/>',
    "crosshair": (
        '<circle cx="12" cy="12" r="7"/>'
        '<path d="M12 2v4M12 18v4M2 12h4M18 12h4"/>'
    ),
    "close": '<path d="M6 6l12 12M18 6 6 18"/>',
    "check": '<path d="M5 12.5 9.5 17 19 7"/>',
    "film": (
        '<rect x="3" y="5" width="18" height="14" rx="2"/>'
        '<path d="M7 5v14M17 5v14M3 9h4M17 9h4M3 15h4M17 15h4"/>'
    ),
    "target": (
        '<circle cx="12" cy="12" r="7.5"/><circle cx="12" cy="12" r="3"/>'
        '<path d="M12 2v3M12 19v3M2 12h3M19 12h3"/>'
    ),
    "flipH": (
        '<path d="M12 3v18" stroke-dasharray="2 3"/>'
        '<path d="M9 7 4.5 12 9 17z"/><path d="M15 7l4.5 5-4.5 5z"/>'
    ),
    "undo": '<path d="M9 6 4 11l5 5"/><path d="M4 11h9a6 6 0 0 1 6 6v1"/>',
    "redo": '<path d="M15 6l5 5-5 5"/><path d="M20 11h-9a6 6 0 0 0-6 6v1"/>',
    "skip": (
        '<path d="M4 6l8 6-8 6z"/>'
        '<path d="M16 6l8 6-8 6z"/>'
        '<path d="M22 5v14"/>'
    ),
    "export": (
        '<path d="M12 3v11"/>'
        '<path d="M8 7l4-4 4 4"/>'
        '<path d="M4 15v4a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-4"/>'
    ),
    "stack": (
        '<rect x="3" y="8" width="13" height="11" rx="2"/>'
        '<path d="M7 5h12a2 2 0 0 1 2 2v9"/>'
    ),
    "repeat": (
        '<path d="M4 12a8 8 0 0 1 13.5-5.8L20 8"/>'
        '<path d="M20 4v4h-4"/>'
        '<path d="M20 12a8 8 0 0 1-13.5 5.8L4 16"/>'
        '<path d="M4 20v-4h4"/>'
    ),
    "copy": (
        '<rect x="8" y="8" width="12" height="12" rx="2"/>'
        '<path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2"/>'
    ),
}


@lru_cache(maxsize=256)
def svg_icon(name: str, color: str = COLORS["text"], size: int = 18) -> QIcon:
    body = _SVG[name].replace("@c", color)
    svg = (
        '<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" '
        'viewBox="0 0 24 24" fill="none" stroke="%s" stroke-width="1.8" '
        'stroke-linecap="round" stroke-linejoin="round">%s</svg>' % (color, body)
    )
    renderer = QSvgRenderer(QByteArray(svg.encode("utf-8")))
    screen = QGuiApplication.primaryScreen()
    ratio = float(screen.devicePixelRatio()) if screen is not None else 1.0
    pixmap = QPixmap(int(round(size * ratio)), int(round(size * ratio)))
    pixmap.fill(Qt.transparent)
    painter = QPainter(pixmap)
    painter.setRenderHint(QPainter.Antialiasing, True)
    renderer.render(painter, QRectF(0, 0, size * ratio, size * ratio))
    painter.end()
    pixmap.setDevicePixelRatio(ratio)
    return QIcon(pixmap)


@lru_cache(maxsize=8)
def logo_pixmap(size: int = 30) -> QPixmap:
    screen = QGuiApplication.primaryScreen()
    ratio = float(screen.devicePixelRatio()) if screen is not None else 1.0
    px = int(round(size * ratio))
    pixmap = QPixmap(px, px)
    pixmap.fill(Qt.transparent)
    painter = QPainter(pixmap)
    painter.setRenderHint(QPainter.Antialiasing, True)
    painter.scale(px / 32.0, px / 32.0)

    gradient = QLinearGradient(0, 0, 32, 32)
    gradient.setColorAt(0.0, QColor("#2f6fed"))
    gradient.setColorAt(1.0, QColor("#22d3ee"))
    path = QPainterPath()
    path.addRoundedRect(QRectF(1, 1, 30, 30), 9, 9)
    painter.fillPath(path, gradient)

    painter.setPen(Qt.NoPen)
    painter.setBrush(QColor("#ffffff"))
    # stylised vertebral stack
    widths = [15, 18, 17, 13]
    y = 7.0
    for width in widths:
        rect = QRectF(16 - width / 2, y, width, 3.6)
        painter.drawRoundedRect(rect, 1.6, 1.6)
        y += 5.0
    painter.setPen(QPen(QColor(255, 255, 255, 150), 1.0))
    painter.drawLine(QPointF(16, 6.2), QPointF(16, 25.8))
    painter.end()
    pixmap.setDevicePixelRatio(ratio)
    return pixmap


def dot_icon(color: str = COLORS["green"], size: int = 8) -> QIcon:
    screen = QGuiApplication.primaryScreen()
    ratio = float(screen.devicePixelRatio()) if screen is not None else 1.0
    pixmap = QPixmap(int(size * ratio), int(size * ratio))
    pixmap.fill(Qt.transparent)
    painter = QPainter(pixmap)
    painter.setRenderHint(QPainter.Antialiasing, True)
    painter.setPen(Qt.NoPen)
    painter.setBrush(QColor(color))
    painter.drawEllipse(QRectF(0, 0, size * ratio, size * ratio))
    painter.end()
    pixmap.setDevicePixelRatio(ratio)
    return QIcon(pixmap)
