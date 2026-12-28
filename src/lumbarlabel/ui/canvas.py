"""Canvas: image item plus one overlay item that paints every annotation.

The overlay is a single QGraphicsItem so the interaction state machine
(controller.py) only has to update one state object.  Rendering uses cosmetic
pens and screen-constant text sizes so overlays stay readable at any zoom.
"""
from __future__ import annotations

from dataclasses import dataclass, field
import math

import numpy as np
from PySide6.QtCore import QPointF, QRectF, QSize, Qt, Signal
from PySide6.QtGui import (
    QColor,
    QFont,
    QImage,
    QPainter,
    QPen,
    QPixmap,
    QPolygonF,
)
from PySide6.QtWidgets import (
    QFrame,
    QGraphicsItem,
    QGraphicsPixmapItem,
    QGraphicsScene,
    QGraphicsView,
    QHBoxLayout,
    QLabel,
    QPushButton,
    QToolButton,
    QVBoxLayout,
)

from ..core import geometry
from .icons import svg_icon
from .theme import COLORS


# --------------------------------------------------------------------------
# state containers
# --------------------------------------------------------------------------
@dataclass
class Preview:
    contour: np.ndarray
    centroid: tuple[float, float]
    angle_deg: float
    sign: int
    lam: float
    phi_deg: float
    area_px2: float
    source_version: int = 1


@dataclass
class CanvasState:
    measurements: dict[str, object] = field(default_factory=dict)
    selected: str | None = None
    draft_points: list[tuple[float, float]] = field(default_factory=list)
    closed_contour: np.ndarray | None = None
    centroid: tuple[float, float] | None = None
    area: float | None = None
    start_index: int | None = None
    hover_index: int | None = None
    arc: np.ndarray | None = None
    draft_arrow: tuple[tuple[float, float], float, int, float] | None = None
    preview: Preview | None = None
    hud: str = ""
    cursor: tuple[float, float] | None = None
    show_vertices: bool = False
    close_hint: bool = False
    show_measurements: bool = True
    label_mode: str = "compact"  # full | compact | off
    display_filter: str = "all"  # all | draft | confirmed
    only_selected: bool = False
    guides: list[tuple[float, float, float, float, str]] = field(default_factory=list)
    ghost: np.ndarray | None = None
    ghost_label: str = ""
    onion_contours: list[np.ndarray] = field(default_factory=list)


def handle_positions(preview: Preview):
    """Return (rotate_handle, scale_handle, radius) in image coordinates."""
    c = np.asarray(preview.centroid, dtype=float)
    radius = geometry.radius_from_centroid(preview.contour, c)
    radius = max(radius, 1.0)
    phi = math.radians(preview.phi_deg)
    rot = np.array([[math.cos(phi), -math.sin(phi)], [math.sin(phi), math.cos(phi)]])
    rotate_handle = c + rot @ np.array([0.0, -1.6 * radius])
    scale_handle = c + rot @ np.array([1.6 * radius, 0.0])
    return rotate_handle, scale_handle, radius


# --------------------------------------------------------------------------
# overlay
# --------------------------------------------------------------------------
C_MEASURE = COLORS["green"]
C_SELECTED = COLORS["yellow"]
C_DRAFT = COLORS["cyan"]
C_ARC = COLORS["orange"]
C_PREVIEW = COLORS["pink"]
C_TEXT = COLORS["text"]


class OverlayItem(QGraphicsItem):
    def __init__(self) -> None:
        super().__init__()
        self.setZValue(10)
        self.setAcceptedMouseButtons(Qt.NoButton)
        self.state = CanvasState()
        self.view_scale = 1.0
        self._rect = QRectF(0, 0, 1, 1)

    def set_image_rect(self, width: float, height: float) -> None:
        margin = max(width, height) * 0.1
        self.prepareGeometryChange()
        self._rect = QRectF(-margin, -margin, width + 2 * margin, height + 2 * margin)
        self.update()

    def boundingRect(self) -> QRectF:  # noqa: N802 (Qt API)
        return self._rect

    # -- painting helpers ---------------------------------------------------
    def _pen(self, color: str, width: float = 2.0, dashed: bool = False) -> QPen:
        pen = QPen(QColor(color))
        pen.setWidthF(width)
        pen.setCosmetic(True)
        pen.setCapStyle(Qt.RoundCap)
        pen.setJoinStyle(Qt.RoundJoin)
        if dashed:
            pen.setStyle(Qt.DashLine)
            pen.setDashPattern([6, 4])
        return pen

    def _polygon(self, points) -> QPolygonF:
        return QPolygonF([QPointF(float(x), float(y)) for x, y in points])

    def _draw_text(
        self,
        painter: QPainter,
        pos: QPointF,
        text: str,
        color: str,
        size_px: int = 13,
        chip: bool = True,
    ) -> None:
        scale = max(self.view_scale, 1e-6)
        font = QFont("Microsoft YaHei")
        font.setPixelSize(max(1, int(round(size_px / scale))))
        painter.setFont(font)
        if chip:
            metrics = painter.fontMetrics()
            width = metrics.horizontalAdvance(text)
            height = metrics.height()
            pad = 5.0 / scale
            rect = QRectF(
                pos.x() - pad,
                pos.y() - metrics.ascent() - pad * 0.7,
                width + 2 * pad,
                height + pad * 1.4,
            )
            background = QColor(7, 11, 16, 205)
            painter.setBrush(background)
            border = QColor(color)
            border.setAlpha(95)
            painter.setPen(QPen(border, 1.0 / scale))
            painter.drawRoundedRect(rect, 4.0 / scale, 4.0 / scale)
            painter.setBrush(Qt.NoBrush)
        else:
            painter.setPen(QColor(0, 0, 0, 190))
            painter.drawText(pos + QPointF(1.0 / scale, 1.0 / scale), text)
        painter.setPen(QColor(color))
        painter.drawText(pos, text)

    def _draw_cross(self, painter: QPainter, point, color: str, radius: float = 7.0) -> None:
        x, y = float(point[0]), float(point[1])
        r = radius / self.view_scale
        painter.setPen(self._pen(color, 1.8))
        painter.drawLine(QPointF(x - r, y), QPointF(x + r, y))
        painter.drawLine(QPointF(x, y - r), QPointF(x, y + r))
        painter.setBrush(QColor(color))
        painter.setPen(Qt.NoPen)
        painter.drawEllipse(QPointF(x, y), 1.7 / self.view_scale, 1.7 / self.view_scale)
        painter.setBrush(Qt.NoBrush)

    def _draw_arrow(
        self,
        painter: QPainter,
        centroid,
        angle_deg: float,
        sign: int,
        area: float,
        color: str,
    ) -> None:
        if area <= 0:
            return
        theta = math.radians(geometry.directed_angle_deg(angle_deg, sign))
        u = np.array([math.cos(theta), math.sin(theta)])
        c = np.asarray(centroid, dtype=float)
        length = max(0.5 * math.sqrt(area), 18.0)
        tip = c + u * length
        head = min(14.0 / self.view_scale, length * 0.45)
        side = np.array([-u[1], u[0]]) * (head * 0.45)
        base = tip - u * head
        painter.setPen(self._pen(color, 2.2))
        painter.drawLine(QPointF(c[0], c[1]), QPointF(base[0], base[1]))
        painter.setBrush(QColor(color))
        painter.setPen(Qt.NoPen)
        painter.drawPolygon(self._polygon([tip, base + side, base - side]))
        painter.setBrush(Qt.NoBrush)

    def _label_point(self, contour) -> QPointF:
        pts = np.asarray(contour, dtype=float)
        x = float(pts[:, 0].min())
        y = float(pts[:, 1].min()) - 26.0 / self.view_scale
        if y < 14.0 / self.view_scale:
            y = float(pts[:, 1].max()) + 34.0 / self.view_scale
        return QPointF(x, y)

    # -- main paint ---------------------------------------------------------
    def paint(self, painter: QPainter, option, widget=None) -> None:  # noqa: N802
        st = self.state
        painter.setRenderHint(QPainter.Antialiasing, True)
        painter.setRenderHint(QPainter.SmoothPixmapTransform, True)
        painter.setBrush(Qt.NoBrush)

        for contour in st.onion_contours:
            pen = QPen(QColor(167, 139, 250, 105), 1.2, Qt.DashLine)
            pen.setCosmetic(True)
            painter.setPen(pen)
            painter.setBrush(Qt.NoBrush)
            painter.drawPolygon(self._polygon(contour))

        if st.show_measurements:
            for vertebra, measurement in st.measurements.items():
                selected = vertebra == st.selected
                state = getattr(measurement, "review_state", "confirmed")
                if st.display_filter == "draft" and state == "confirmed":
                    continue
                if st.display_filter == "confirmed" and state != "confirmed":
                    continue
                if st.only_selected and st.selected is not None and not selected:
                    continue
                color = C_SELECTED if selected else C_MEASURE
                if selected:
                    painter.setPen(self._pen(color, 6.0))
                    painter.setOpacity(0.18)
                    painter.drawPolygon(self._polygon(measurement.contour))
                    painter.setOpacity(1.0)
                painter.setPen(self._pen(color, 2.4 if selected else 1.7))
                painter.drawPolygon(self._polygon(measurement.contour))
                self._draw_cross(painter, measurement.centroid, color)
                direction_missing = (
                    getattr(measurement, "direction_status", "measured") != "measured"
                )
                if not direction_missing:
                    self._draw_arrow(
                        painter,
                        measurement.centroid,
                        measurement.angle_deg,
                        measurement.sign,
                        measurement.area_px2,
                        color,
                    )
                if st.label_mode == "off":
                    label = None
                elif not selected and st.label_mode == "compact":
                    label = vertebra
                elif direction_missing:
                    label = f"{vertebra}  方向缺失"
                else:
                    label = f"{vertebra}  {measurement.angle_deg:+.1f}°"
                    if measurement.transform is not None:
                        label += f"  ×{measurement.transform.lam:.3f}"
                if label is not None:
                    self._draw_text(
                        painter,
                        self._label_point(measurement.contour),
                        label,
                        color,
                        size_px=13 if selected or st.label_mode == "full" else 11,
                    )

        if st.closed_contour is not None:
            painter.setPen(self._pen(C_DRAFT, 2.0))
            painter.drawPolygon(self._polygon(st.closed_contour))
            if st.centroid is not None:
                self._draw_cross(painter, st.centroid, C_DRAFT)
                if st.area:
                    points = np.asarray(st.closed_contour, dtype=float)
                    self._draw_text(
                        painter,
                        QPointF(
                            float(points[:, 0].min()),
                            float(points[:, 1].max()) + 26 / self.view_scale,
                        ),
                        f"面积 {st.area:.0f} px²",
                        C_DRAFT,
                    )

        if st.show_vertices and st.closed_contour is not None:
            points = np.asarray(st.closed_contour, dtype=float)
            for index, point in enumerate(points):
                radius = 3.8 / self.view_scale
                painter.setBrush(QColor(C_DRAFT))
                painter.setPen(self._pen("#0b0f14", 1.0))
                painter.drawEllipse(QPointF(float(point[0]), float(point[1])), radius, radius)
                if index == st.hover_index:
                    painter.setBrush(Qt.NoBrush)
                    painter.setPen(self._pen(C_ARC, 1.8))
                    painter.drawEllipse(
                        QPointF(float(point[0]), float(point[1])),
                        9.0 / self.view_scale,
                        9.0 / self.view_scale,
                    )
            painter.setBrush(Qt.NoBrush)

        if st.arc is not None and len(st.arc) >= 2:
            painter.setPen(self._pen(C_ARC, 5.0))
            painter.drawPolyline(self._polygon(st.arc))
            for pt in (st.arc[0], st.arc[-1]):
                r = 5.5 / self.view_scale
                painter.setBrush(QColor(C_ARC))
                painter.setPen(self._pen("#0b0f14", 1.2))
                painter.drawEllipse(QPointF(float(pt[0]), float(pt[1])), r, r)
            painter.setBrush(Qt.NoBrush)

        if (
            st.closed_contour is not None
            and st.hover_index is not None
            and 0 <= st.hover_index < len(st.closed_contour)
        ):
            point = st.closed_contour[st.hover_index]
            painter.setPen(self._pen(C_ARC, 2.0))
            painter.setBrush(Qt.NoBrush)
            painter.drawEllipse(
                QPointF(float(point[0]), float(point[1])),
                9.0 / self.view_scale,
                9.0 / self.view_scale,
            )

        if st.draft_arrow is not None:
            centroid, angle_deg, sign, area = st.draft_arrow
            self._draw_arrow(painter, centroid, angle_deg, sign, area, C_PREVIEW)
            contour = st.closed_contour
            pos = (
                self._label_point(contour)
                if contour is not None
                else QPointF(
                    float(centroid[0]) + 14 / self.view_scale,
                    float(centroid[1]) - 16 / self.view_scale,
                )
            )
            self._draw_text(painter, pos, f"上终板 {angle_deg:+.1f}°", C_PREVIEW)

        if st.draft_points:
            pts = [QPointF(float(x), float(y)) for x, y in st.draft_points]
            painter.setPen(self._pen(C_DRAFT, 2.0))
            if len(pts) >= 2:
                painter.drawPolyline(QPolygonF(pts))
            if st.cursor is not None:
                cursor = QPointF(*st.cursor)
                painter.setPen(self._pen(C_DRAFT, 1.4, dashed=True))
                painter.drawLine(pts[-1], cursor)
                painter.setPen(self._pen(C_DRAFT, 1.0))
                r = 4.0 / self.view_scale
                painter.drawEllipse(cursor, r, r)
            r = 4.0 / self.view_scale
            painter.setBrush(QColor(C_DRAFT))
            painter.setPen(self._pen("#0b0f14", 1.0))
            for pt in pts:
                painter.drawEllipse(pt, r, r)
            painter.setBrush(Qt.NoBrush)
            if st.close_hint and len(pts) >= 3:
                painter.setPen(self._pen(C_ARC, 2.0))
                painter.setBrush(Qt.NoBrush)
                painter.drawEllipse(
                    pts[0], 11.0 / self.view_scale, 11.0 / self.view_scale
                )
                self._draw_text(
                    painter,
                    QPointF(
                        pts[0].x() + 15 / self.view_scale,
                        pts[0].y() - 12 / self.view_scale,
                    ),
                    "点击闭合",
                    C_ARC,
                    11,
                )

        if st.preview is not None:
            preview = st.preview
            painter.setPen(self._pen(C_PREVIEW, 2.2, dashed=True))
            painter.drawPolygon(self._polygon(preview.contour))
            self._draw_cross(painter, preview.centroid, C_PREVIEW)
            self._draw_arrow(
                painter,
                preview.centroid,
                preview.angle_deg,
                preview.sign,
                preview.area_px2,
                C_PREVIEW,
            )

            rotate_handle, scale_handle, _ = handle_positions(preview)
            c = np.asarray(preview.centroid, dtype=float)
            rx, ry = float(rotate_handle[0]), float(rotate_handle[1])
            sx, sy = float(scale_handle[0]), float(scale_handle[1])
            painter.setPen(self._pen(C_PREVIEW, 1.2, dashed=True))
            painter.drawLine(QPointF(c[0], c[1]), QPointF(rx, ry))
            painter.drawLine(QPointF(c[0], c[1]), QPointF(sx, sy))
            hr = 8.0 / self.view_scale
            painter.setPen(self._pen("#0b0f14", 1.5))
            painter.setBrush(QColor(C_PREVIEW))
            painter.drawEllipse(QPointF(rx, ry), hr, hr)
            painter.setBrush(QColor(COLORS["purple"]))
            painter.drawRect(QRectF(sx - hr, sy - hr, 2 * hr, 2 * hr))
            painter.setBrush(Qt.NoBrush)
            self._draw_text(
                painter,
                QPointF(rx, ry - 18 / self.view_scale),
                "旋转",
                C_PREVIEW,
                11,
                chip=False,
            )
            self._draw_text(
                painter,
                QPointF(sx + 14 / self.view_scale, sy),
                "缩放",
                COLORS["purple"],
                11,
                chip=False,
            )

            if st.hud:
                x = float(np.min(preview.contour[:, 0]))
                y = float(np.min(preview.contour[:, 1])) - 32 / self.view_scale
                if y < 12 / self.view_scale:
                    y = float(np.max(preview.contour[:, 1])) + 36 / self.view_scale
                self._draw_text(painter, QPointF(x, y), st.hud, C_PREVIEW, 14)

        if st.ghost is not None:
            painter.setPen(self._pen(COLORS["green"], 1.6, dashed=True))
            painter.drawPolygon(self._polygon(st.ghost))
            if st.ghost_label:
                points = np.asarray(st.ghost, dtype=float)
                self._draw_text(
                    painter,
                    QPointF(
                        float(points[:, 0].max()) + 8 / self.view_scale,
                        float(points[:, 1].min()),
                    ),
                    st.ghost_label,
                    COLORS["green"],
                    11,
                )

        for x1, y1, x2, y2, label in st.guides:
            pen = QPen(QColor(56, 189, 248, 95), 1.0, Qt.DashLine)
            pen.setCosmetic(True)
            painter.setPen(pen)
            painter.drawLine(QPointF(x1, y1), QPointF(x2, y2))
            if label:
                self._draw_text(
                    painter,
                    QPointF((x1 + x2) / 2.0, (y1 + y2) / 2.0 - 4.0 / self.view_scale),
                    label,
                    COLORS["cyan"],
                    10,
                    chip=False,
                )


# --------------------------------------------------------------------------
# view
# --------------------------------------------------------------------------
class CanvasView(QGraphicsView):
    zoomChanged = Signal(float)
    cursorMoved = Signal(QPointF)
    openRequested = Signal()

    def __init__(self, parent=None) -> None:
        super().__init__(parent)
        self.setObjectName("CanvasView")
        self.setScene(QGraphicsScene(self))
        self.setBackgroundBrush(QColor(COLORS["bg_deep"]))
        self.setRenderHints(QPainter.Antialiasing | QPainter.SmoothPixmapTransform)
        self.setTransformationAnchor(QGraphicsView.AnchorUnderMouse)
        self.setResizeAnchor(QGraphicsView.AnchorViewCenter)
        self.setViewportUpdateMode(QGraphicsView.FullViewportUpdate)
        self.setDragMode(QGraphicsView.NoDrag)
        self.setMouseTracking(True)
        self.setFocusPolicy(Qt.StrongFocus)
        self.setFrameShape(QFrame.NoFrame)
        self.setCursor(Qt.ArrowCursor)

        self._pixmap_item = QGraphicsPixmapItem()
        self._pixmap_item.setZValue(0)
        self._pixmap_item.setTransformationMode(Qt.SmoothTransformation)
        self.scene().addItem(self._pixmap_item)
        self.overlay = OverlayItem()
        self.scene().addItem(self.overlay)

        self.controller = None
        self._panning = False
        self._pan_last = None
        self._image_size = (0, 0)
        self._mode_color = COLORS["accent"]
        self.show_crosshair = False
        self._hover_scene: QPointF | None = None

        self._build_mode_badge()
        self.mode_badge.hide()
        self._build_zoom_panel()
        self._build_empty_state()
        self.zoom_panel.setVisible(False)
        self._position_overlays()

    # -- floating widgets ---------------------------------------------------
    def _build_mode_badge(self) -> None:
        self.mode_badge = QLabel("浏览", self)
        self.mode_badge.setObjectName("ModeBadge")
        self.mode_badge.setAttribute(Qt.WA_TransparentForMouseEvents, True)

    def _build_zoom_panel(self) -> None:
        self.zoom_panel = QFrame(self)
        self.zoom_panel.setObjectName("ZoomPanel")
        layout = QVBoxLayout(self.zoom_panel)
        layout.setContentsMargins(4, 6, 4, 6)
        layout.setSpacing(4)
        self.zoom_text = QLabel("—")
        self.zoom_text.setAlignment(Qt.AlignCenter)
        self.zoom_text.setStyleSheet(
            f"color:{COLORS['muted']}; font-size:11px; font-weight:600;"
        )
        self.zoom_text.setAttribute(Qt.WA_TransparentForMouseEvents, True)
        layout.addWidget(self.zoom_text)
        for tooltip, icon_name, callback, text in [
            ("放大", "plus", lambda: self.zoom_by(1.25), ""),
            ("缩小", "minus", lambda: self.zoom_by(1 / 1.25), ""),
            ("适合窗口 (Ctrl+0)", "fit", self.fit_image, ""),
            ("原始比例 (Ctrl+1)", None, self.reset_zoom, "1:1"),
        ]:
            button = QToolButton(self.zoom_panel)
            button.setObjectName("ZoomButton")
            button.setFixedSize(32, 28)
            button.setToolTip(tooltip)
            if icon_name:
                button.setIcon(svg_icon(icon_name, COLORS["muted"], 14))
                button.setIconSize(QSize(14, 14))
            else:
                button.setText(text)
            button.clicked.connect(lambda _=False, cb=callback: (cb(), self.setFocus(Qt.MouseFocusReason)))
            layout.addWidget(button, 0, Qt.AlignHCenter)
        self.zoom_panel.adjustSize()

    def _build_empty_state(self) -> None:
        self.empty_state = QFrame(self)
        self.empty_state.setObjectName("EmptyState")
        self.empty_state.setFixedSize(380, 248)
        layout = QVBoxLayout(self.empty_state)
        layout.setContentsMargins(24, 24, 24, 24)
        layout.setSpacing(12)
        icon_box = QFrame()
        icon_box.setObjectName("EmptyIcon")
        icon_box.setFixedSize(56, 56)
        icon_layout = QVBoxLayout(icon_box)
        icon_layout.setContentsMargins(0, 0, 0, 0)
        icon = QLabel()
        icon.setPixmap(svg_icon("folder", COLORS["muted"], 28).pixmap(28, 28))
        icon.setAlignment(Qt.AlignCenter)
        icon_layout.addWidget(icon)
        icon_row = QHBoxLayout()
        icon_row.addStretch(1)
        icon_row.addWidget(icon_box)
        icon_row.addStretch(1)
        layout.addLayout(icon_row)
        title = QLabel("打开患者文件夹")
        title.setObjectName("EmptyTitle")
        title.setAlignment(Qt.AlignCenter)
        layout.addWidget(title)
        subtitle = QLabel("选择或拖入一个对象文件夹\n自动识别高剂量与低剂量序列")
        subtitle.setObjectName("EmptySubtitle")
        subtitle.setAlignment(Qt.AlignCenter)
        subtitle.setWordWrap(True)
        subtitle.setMaximumWidth(300)
        layout.addWidget(subtitle, 0, Qt.AlignHCenter)
        layout.addSpacing(8)
        button = QPushButton("打开文件夹")
        button.setObjectName("Primary")
        button.setFixedSize(148, 36)
        button.clicked.connect(self.openRequested.emit)
        row = QHBoxLayout()
        row.addStretch(1)
        row.addWidget(button)
        row.addStretch(1)
        layout.addLayout(row)

    # -- geometry -----------------------------------------------------------
    def resizeEvent(self, event) -> None:  # noqa: N802
        super().resizeEvent(event)
        self._position_overlays()

    def _position_overlays(self) -> None:
        width = self.viewport().width()
        height = self.viewport().height()
        if hasattr(self, "mode_badge"):
            self.mode_badge.adjustSize()
            self.mode_badge.move(max(8, (width - self.mode_badge.width()) // 2), 12)
        if hasattr(self, "zoom_panel"):
            self.zoom_panel.adjustSize()
            self.zoom_panel.move(
                max(8, width - self.zoom_panel.width() - 16),
                max(8, height - self.zoom_panel.height() - 16),
            )
        if hasattr(self, "empty_state"):
            self.empty_state.move(
                max(0, (width - self.empty_state.width()) // 2),
                max(0, int(height * 0.46 - self.empty_state.height() / 2)),
            )

    # -- public API ---------------------------------------------------------
    @property
    def image_size(self) -> tuple[int, int]:
        return self._image_size

    def set_image(self, image: QImage) -> None:
        self._image_size = (image.width(), image.height())
        self._hover_scene = None
        self._pixmap_item.setPixmap(QPixmap.fromImage(image))
        rect = QRectF(0, 0, image.width(), image.height())
        self.scene().setSceneRect(rect)
        self.overlay.set_image_rect(image.width(), image.height())
        self.empty_state.hide()
        self.zoom_panel.setVisible(True)
        self.fit_image()

    def replace_image(self, image: QImage) -> None:
        if (image.width(), image.height()) != self._image_size:
            self._image_size = (image.width(), image.height())
            self.scene().setSceneRect(QRectF(0, 0, image.width(), image.height()))
            self.overlay.set_image_rect(image.width(), image.height())
        self._pixmap_item.setPixmap(QPixmap.fromImage(image))
        self.overlay.update()

    def clear_image(self) -> None:
        self._pixmap_item.setPixmap(QPixmap())
        self._image_size = (0, 0)
        self._hover_scene = None
        self.zoom_panel.setVisible(False)
        self.mode_badge.hide()
        self.empty_state.show()
        self.empty_state.raise_()

    def fit_image(self) -> None:
        rect = self.scene().sceneRect()
        if rect.isEmpty():
            return
        margin = max(rect.width(), rect.height()) * 0.02
        self.fitInView(rect.adjusted(-margin, -margin, margin, margin), Qt.KeepAspectRatio)
        self._sync_zoom()

    def reset_zoom(self) -> None:
        self.resetTransform()
        self.centerOn(self.scene().sceneRect().center())
        self._sync_zoom()

    def zoom_by(self, factor: float) -> None:
        current = float(self.transform().m11())
        target = current * factor
        if target < 0.02 or target > 40.0:
            return
        self.scale(factor, factor)
        self._sync_zoom()

    def apply_cursor(self, mode: str, drag_kind: str | None = None) -> None:
        if drag_kind == "rotate":
            self.setCursor(Qt.SizeBDiagCursor)
            return
        if drag_kind == "scale":
            self.setCursor(Qt.SizeFDiagCursor)
            return
        if drag_kind == "body":
            self.setCursor(Qt.SizeAllCursor)
            return
        if mode in ("contour", "endpoint_a", "endpoint_b", "place"):
            self.setCursor(Qt.CrossCursor)
        elif mode == "transform":
            self.setCursor(Qt.SizeAllCursor)
        else:
            self.setCursor(Qt.ArrowCursor)

    def set_mode_badge(self, text: str, color: str, visible: bool = True) -> None:
        self._mode_color = color
        self.mode_badge.setText(text)
        self.mode_badge.setStyleSheet(
            f"QLabel#ModeBadge {{ border-color: {color}; color: {color}; }}"
        )
        self.mode_badge.adjustSize()
        self.mode_badge.setVisible(bool(visible))
        if visible:
            self.mode_badge.raise_()
        self._position_overlays()

    def set_label_mode(self, mode: str) -> None:
        if mode not in ("full", "compact", "off"):
            mode = "compact"
        self.overlay.state.label_mode = mode
        self.overlay.update()

    def set_display_filter(self, mode: str) -> None:
        if mode not in ("all", "draft", "confirmed"):
            mode = "all"
        self.overlay.state.display_filter = mode
        self.overlay.update()

    def set_only_selected(self, enabled: bool) -> None:
        self.overlay.state.only_selected = bool(enabled)
        self.overlay.update()

    def set_crosshair(self, enabled: bool) -> None:
        self.show_crosshair = bool(enabled)
        self.viewport().update()

    def drawForeground(self, painter: QPainter, rect: QRectF) -> None:  # noqa: N802
        super().drawForeground(painter, rect)
        if not self.show_crosshair or self._hover_scene is None:
            return
        width, height = self._image_size
        if width <= 0 or height <= 0:
            return
        x = min(max(float(self._hover_scene.x()), 0.0), float(width))
        y = min(max(float(self._hover_scene.y()), 0.0), float(height))
        pen = QPen(QColor(255, 255, 255, 48), 1.0, Qt.DashLine)
        pen.setCosmetic(True)
        painter.setPen(pen)
        painter.drawLine(QPointF(x, 0), QPointF(x, height))
        painter.drawLine(QPointF(0, y), QPointF(width, y))
        painter.setPen(QPen(QColor(255, 255, 255, 120), 1.0))
        painter.drawEllipse(QPointF(x, y), 3.0 / max(self.transform().m11(), 1e-6), 3.0 / max(self.transform().m11(), 1e-6))

    def _sync_zoom(self) -> None:
        scale = float(self.transform().m11())
        self.overlay.view_scale = max(scale, 1e-6)
        self.overlay.update()
        if hasattr(self, "zoom_text"):
            self.zoom_text.setText(f"{scale * 100:.0f}%")
        self.zoomChanged.emit(scale)

    # -- events -------------------------------------------------------------
    def wheelEvent(self, event) -> None:  # noqa: N802
        delta = event.angleDelta().y()
        if delta == 0:
            return
        factor = 1.18 if delta > 0 else 1.0 / 1.18
        current = float(self.transform().m11())
        target = current * factor
        if target < 0.02 or target > 40.0:
            return
        self.scale(factor, factor)
        self._sync_zoom()
        event.accept()

    def mousePressEvent(self, event) -> None:  # noqa: N802
        self.setFocus(Qt.MouseFocusReason)
        if event.button() == Qt.MiddleButton:
            self._panning = True
            self._pan_last = event.position()
            self.setCursor(Qt.ClosedHandCursor)
            event.accept()
            return
        pos = self.mapToScene(event.position().toPoint())
        handled = False
        if self.controller is not None:
            handled = self.controller.on_press(
                QPointF(pos), event.button(), event.modifiers()
            )
        if handled:
            event.accept()
        else:
            super().mousePressEvent(event)

    def mouseMoveEvent(self, event) -> None:  # noqa: N802
        pos = self.mapToScene(event.position().toPoint())
        self._hover_scene = QPointF(pos)
        if self.show_crosshair:
            self.viewport().update()
        self.cursorMoved.emit(QPointF(pos))
        if self._panning and self._pan_last is not None:
            delta = event.position() - self._pan_last
            self._pan_last = event.position()
            self.horizontalScrollBar().setValue(self.horizontalScrollBar().value() - int(delta.x()))
            self.verticalScrollBar().setValue(self.verticalScrollBar().value() - int(delta.y()))
            event.accept()
            return
        if self.controller is not None:
            self.controller.on_move(QPointF(pos))
        super().mouseMoveEvent(event)

    def mouseReleaseEvent(self, event) -> None:  # noqa: N802
        if event.button() == Qt.MiddleButton and self._panning:
            self._panning = False
            self.setCursor(Qt.ArrowCursor)
            event.accept()
            return
        pos = self.mapToScene(event.position().toPoint())
        if self.controller is not None:
            self.controller.on_release(QPointF(pos), event.button())
        super().mouseReleaseEvent(event)

    def mouseDoubleClickEvent(self, event) -> None:  # noqa: N802
        pos = self.mapToScene(event.position().toPoint())
        handled = False
        if self.controller is not None:
            handled = self.controller.on_double_click(QPointF(pos))
        if handled:
            event.accept()
        else:
            super().mouseDoubleClickEvent(event)

    def contextMenuEvent(self, event) -> None:  # noqa: N802
        if self.controller is not None:
            pos = self.mapToScene(event.pos())
            if self.controller.on_context_menu(QPointF(pos), event.globalPos()):
                event.accept()
                return
        super().contextMenuEvent(event)

    def keyPressEvent(self, event) -> None:  # noqa: N802
        if self.controller is not None and self.controller.on_key(event):
            event.accept()
            return
        super().keyPressEvent(event)

    def leaveEvent(self, event) -> None:  # noqa: N802
        self._hover_scene = None
        if self.show_crosshair:
            self.viewport().update()
        if self.controller is not None:
            self.controller.on_leave()
        super().leaveEvent(event)
