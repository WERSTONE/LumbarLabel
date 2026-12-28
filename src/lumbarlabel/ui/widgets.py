"""Reusable UI widgets: cards, template preview, filmstrip, toast."""
from __future__ import annotations

import colorsys
import hashlib
import math
import re
from pathlib import Path

import numpy as np
from PySide6.QtCore import QEvent, QPoint, QPointF, QPropertyAnimation, QRectF, QSize, Qt, QTimer, Signal
from PySide6.QtGui import (
    QColor,
    QIcon,
    QImageReader,
    QPainter,
    QPen,
    QPixmap,
    QPolygonF,
)
from PySide6.QtWidgets import (
    QAbstractItemView,
    QButtonGroup,
    QFrame,
    QGraphicsOpacityEffect,
    QGridLayout,
    QHBoxLayout,
    QLabel,
    QListWidget,
    QListWidgetItem,
    QMenu,
    QProgressBar,
    QSizePolicy,
    QStyle,
    QStyledItemDelegate,
    QStyleOptionViewItem,
    QToolButton,
    QVBoxLayout,
    QWidget,
)

from ..core import geometry
from ..core.models import Template
from ..core.series import PHASE_LABELS, Branch
from .icons import dot_icon
from .theme import COLORS, GAP_SM, GAP_XS, RADIUS_CARD


class Card(QFrame):
    """Rounded panel with a small section title."""

    def __init__(self, title: str, parent=None) -> None:
        super().__init__(parent)
        self.setObjectName("Card")
        root = QVBoxLayout(self)
        root.setContentsMargins(12, 12, 12, 12)
        root.setSpacing(GAP_SM)
        header = QHBoxLayout()
        header.setSpacing(GAP_SM)
        self.title_label = QLabel(title.upper())
        self.title_label.setObjectName("SectionTitle")
        header.addWidget(self.title_label)
        header.addStretch(1)
        root.addLayout(header)
        self.header = header
        self.body = QVBoxLayout()
        self.body.setSpacing(GAP_SM)
        root.addLayout(self.body)
        self.root = root

    def add_header_widget(self, widget: QWidget) -> None:
        self.header.addWidget(widget)

    def add(self, widget: QWidget) -> None:
        self.body.addWidget(widget)


class VertebraSelector(QWidget):
    """Compact 3x2 selector for L1-S1 with template status."""

    changed = Signal(str)

    def __init__(self, parent=None) -> None:
        super().__init__(parent)
        self.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Fixed)
        grid = QGridLayout(self)
        grid.setContentsMargins(0, 0, 0, 0)
        grid.setSpacing(GAP_XS)
        self._buttons: dict[str, QToolButton] = {}
        self._group = QButtonGroup(self)
        self._group.setExclusive(True)
        for index, level in enumerate(["L1", "L2", "L3", "L4", "L5", "S1"]):
            button = QToolButton()
            button.setObjectName("VertebraButton")
            button.setCheckable(True)
            button.setToolButtonStyle(Qt.ToolButtonTextBesideIcon)
            button.setIconSize(QSize(8, 8))
            button.setFixedHeight(28)
            button.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Fixed)
            button.clicked.connect(lambda _=False, name=level: self.changed.emit(name))
            grid.addWidget(button, index // 3, index % 3)
            self._group.addButton(button)
            self._buttons[level] = button
        self.set_state({}, "L3")

    def set_state(self, templates: dict, selected: str) -> None:
        for level, button in self._buttons.items():
            template = templates.get(level)
            if template is None:
                button.setText(level)
                button.setIcon(dot_icon(COLORS["border"], 7))
                button.setToolTip(f"{level} · 未创建模板")
            else:
                button.setText(f"{level}  {template.endplate.angle_deg:+.0f}°")
                button.setIcon(dot_icon(COLORS["green"], 7))
                button.setToolTip(
                    f"{level} · v{template.version} · 角度 {template.endplate.angle_deg:+.1f}°"
                    f" · 面积 {template.area_px2:.0f} px²"
                )
            button.setChecked(level == selected)


class TemplatePreview(QWidget):
    """Miniature rendering of the selected vertebral template."""

    def __init__(self, parent=None) -> None:
        super().__init__(parent)
        self.setMinimumSize(112, 64)
        self.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Fixed)
        self.setFixedHeight(64)
        self._template: Template | None = None
        self._draft = False

    def set_template(self, template: Template | None, draft: bool = False) -> None:
        self._template = template
        self._draft = draft
        self.update()

    def paintEvent(self, event) -> None:  # noqa: N802
        painter = QPainter(self)
        painter.setRenderHint(QPainter.Antialiasing, True)
        rect = QRectF(self.rect()).adjusted(0.5, 0.5, -0.5, -0.5)
        painter.setPen(QPen(QColor(COLORS["border_soft"]), 1))
        painter.setBrush(QColor(COLORS["bg_deep"]))
        painter.drawRoundedRect(rect, 8, 8)

        inner = rect.adjusted(8, 6, -8, -6)
        painter.setPen(QPen(QColor(255, 255, 255, 12), 1))
        for i in range(1, 4):
            x = inner.left() + inner.width() * i / 4
            painter.drawLine(x, inner.top(), x, inner.bottom())
        for i in range(1, 3):
            y = inner.top() + inner.height() * i / 3
            painter.drawLine(inner.left(), y, inner.right(), y)

        if self._template is None:
            painter.setPen(QColor(COLORS["faint"]))
            font = painter.font()
            font.setPixelSize(11)
            painter.setFont(font)
            painter.drawText(inner, Qt.AlignCenter, "该椎体无模板")
            return

        template = self._template
        contour = template.contour_array()
        if len(contour) < 3:
            return
        low = contour.min(axis=0)
        high = contour.max(axis=0)
        span = np.maximum(high - low, 1.0)
        scale = min(inner.width() / span[0], inner.height() / span[1]) * 0.82
        offset = np.array([
            inner.left() + (inner.width() - span[0] * scale) / 2,
            inner.top() + (inner.height() - span[1] * scale) / 2,
        ])
        mapped = (contour - low) * scale + offset
        centroid = (template.centroid_array() - low) * scale + offset

        color = COLORS["pink"] if self._draft else COLORS["cyan"]
        fill = QColor(color)
        fill.setAlpha(26)
        painter.setPen(QPen(QColor(color), 1.6))
        painter.setBrush(fill)
        painter.drawPolygon(QPolygonF([QPointF(float(x), float(y)) for x, y in mapped]))

        painter.setPen(QPen(QColor(color), 1.4))
        r = 4.0
        painter.drawLine(QPointF(centroid[0] - r, centroid[1]), QPointF(centroid[0] + r, centroid[1]))
        painter.drawLine(QPointF(centroid[0], centroid[1] - r), QPointF(centroid[0], centroid[1] + r))

        theta = math.radians(geometry.directed_angle_deg(template.endplate.angle_deg, template.endplate.sign))
        direction = np.array([math.cos(theta), math.sin(theta)])
        length = min(inner.width(), inner.height()) * 0.3
        tip = centroid + direction * length
        head = 5.0
        side = np.array([-direction[1], direction[0]]) * head * 0.5
        base = tip - direction * head
        painter.setPen(QPen(QColor(color), 1.8))
        painter.drawLine(QPointF(centroid[0], centroid[1]), QPointF(base[0], base[1]))
        painter.setBrush(QColor(color))
        painter.setPen(Qt.NoPen)
        painter.drawPolygon(
            QPolygonF([
                QPointF(float(tip[0]), float(tip[1])),
                QPointF(float(base[0] + side[0]), float(base[1] + side[1])),
                QPointF(float(base[0] - side[0]), float(base[1] - side[1])),
            ])
        )

        font = painter.font()
        font.setPixelSize(10)
        painter.setFont(font)
        painter.setPen(QColor(COLORS["muted"]))
        label = f"{template.vertebra} · v{template.version}"
        if self._draft:
            label += " · 未保存"
        painter.drawText(rect.adjusted(9, 0, -9, -4), Qt.AlignLeft | Qt.AlignBottom, label)


class FilmstripDelegate(QStyledItemDelegate):
    """Draws a branch ribbon directly under/over each thumbnail."""

    BRANCH_ROLE = Qt.UserRole + 20
    IMAGE_INSET = 3
    IMAGE_WIDTH = 72
    IMAGE_HEIGHT = 86
    CELL_WIDTH = 84
    CELL_HEIGHT = 116

    def __init__(self, parent=None, compact: bool = False) -> None:
        super().__init__(parent)
        self.compact = bool(compact)
        self.image_inset = 3
        self.image_width = 72
        self.image_height = 86
        self.cell_width = 84
        self.cell_height = 116
        self.set_compact(self.compact)

    def set_compact(self, compact: bool) -> None:
        self.compact = bool(compact)
        if self.compact:
            self.image_inset = 2
            self.image_width = 56
            self.image_height = 66
            self.cell_width = 66
            self.cell_height = 88
        else:
            self.image_inset = self.IMAGE_INSET
            self.image_width = self.IMAGE_WIDTH
            self.image_height = self.IMAGE_HEIGHT
            self.cell_width = self.CELL_WIDTH
            self.cell_height = self.CELL_HEIGHT

    def sizeHint(self, option, index):  # noqa: N802
        return QSize(self.cell_width, self.cell_height)

    def paint(self, painter, option, index) -> None:
        painter.save()
        cell = option.rect
        selected = bool(option.state & QStyle.State_Selected)
        hovered = bool(option.state & QStyle.State_MouseOver)
        background = QColor(COLORS["accent_soft"]) if selected else QColor(COLORS["bg_card"])
        if selected or hovered:
            painter.setPen(QPen(QColor("#2b5f96" if selected else COLORS["border"]), 1))
            painter.setBrush(background)
            painter.drawRoundedRect(cell.adjusted(1, 1, -1, -1), 7, 7)
        image = QRectF(
            cell.left() + self.image_inset,
            cell.top() + self.image_inset,
            self.image_width,
            self.image_height,
        )
        icon = index.data(Qt.DecorationRole)
        if isinstance(icon, QIcon):
            painter.drawPixmap(image.toRect(), icon.pixmap(image.size().toSize()))
        branches = index.data(self.BRANCH_ROLE) or []
        text_rect = QRectF(
            cell.left() + 2,
            image.bottom() + 1,
            cell.width() - 4,
            cell.bottom() - image.bottom() - 5,
        )
        if selected and branches:
            label = " / ".join(item[1] for item in branches)
            color = QColor(branches[0][0])
            fill = QColor(color)
            fill.setAlpha(185)
            painter.setPen(Qt.NoPen)
            painter.setBrush(fill)
            painter.drawRoundedRect(text_rect.adjusted(1, 0, -1, 0), 3, 3)
            painter.setPen(QColor("#ffffff"))
            font = painter.font()
            font.setPointSize(8)
            painter.setFont(font)
            painter.drawText(
                text_rect.adjusted(2, 0, -2, 0),
                Qt.AlignVCenter | Qt.AlignHCenter,
                label,
            )
        else:
            painter.setPen(QColor(COLORS["muted"]))
            font = painter.font()
            font.setPointSize(9)
            painter.setFont(font)
            painter.drawText(
                text_rect,
                Qt.AlignVCenter | Qt.AlignHCenter,
                str(index.data(Qt.DisplayRole) or ""),
            )
        if branches:
            height = 5 if selected else 3
            y = cell.bottom() - height
            segment = max(1.0, self.image_width / len(branches))
            for position, (color, _label) in enumerate(branches):
                x = image.left() + position * segment
                width = (
                    self.image_width - position * segment
                    if position == len(branches) - 1
                    else segment
                )
                painter.fillRect(QRectF(x, y, width, height), QColor(color))
        painter.restore()


class FilmstripBranchStrip(QWidget):
    """Branch bars aligned to the visible filmstrip item positions."""

    branchActivated = Signal(int)
    ROW_HEIGHT = 16

    def __init__(self, list_widget: QListWidget, parent=None) -> None:
        super().__init__(parent)
        self.setObjectName("BranchStrip")
        self._list = list_widget
        self._images: list[Path] = []
        self._branches: list[Branch] = []
        self._current = -1
        self._collapsed = False
        self.setMouseTracking(True)

    def set_collapsed(self, collapsed: bool) -> None:
        self._collapsed = bool(collapsed)
        self.setVisible(bool(self._branches) and not self._collapsed)
        self.setFixedHeight(
            0
            if (not self._branches or self._collapsed)
            else 4 + len(self._branches) * self.ROW_HEIGHT
        )
        self.update()

    def set_data(self, images, branches, current: Path | None) -> None:
        self._images = list(images)
        self._branches = list(branches)
        self._current = self._images.index(current) if current in self._images else -1
        self.setVisible(bool(self._branches) and not self._collapsed)
        self.setFixedHeight(
            0
            if (not self._branches or self._collapsed)
            else 4 + len(self._branches) * self.ROW_HEIGHT
        )
        self.update()

    def _image_span(self, index: int):
        """Return (left, right) of the visible thumbnail image, not the cell."""
        if index < 0 or index >= self._list.count():
            return None
        item = self._list.item(index)
        cell = self._list.visualItemRect(item)
        if cell.isNull():
            return None
        delegate = self._list.itemDelegate()
        offset = self._list.x() + self._list.viewport().x() - self.x()
        left = float(cell.left() + offset + getattr(delegate, "image_inset", FilmstripDelegate.IMAGE_INSET))
        width = float(getattr(delegate, "image_width", FilmstripDelegate.IMAGE_WIDTH))
        return left, left + width

    def paintEvent(self, event) -> None:  # noqa: N802
        if not self._branches:
            return
        painter = QPainter(self)
        painter.setRenderHint(QPainter.Antialiasing, True)
        rect = self.rect().adjusted(0, 2, 0, -2)
        painter.setPen(Qt.NoPen)
        painter.setBrush(QColor(COLORS["bg_deep"]))
        painter.drawRoundedRect(rect, 4, 4)
        index = {path.stem: i for i, path in enumerate(self._images)}
        current_branch = None
        for row, branch in enumerate(self._branches):
            start_index = index.get(branch.start)
            end_index = index.get(branch.end)
            if start_index is None or end_index is None:
                continue
            if start_index > end_index:
                start_index, end_index = end_index, start_index
            start_span = self._image_span(start_index)
            end_span = self._image_span(end_index)
            if start_span is None or end_span is None:
                continue
            raw_left = start_span[0]
            raw_right = end_span[1]
            left = max(2.0, raw_left)
            right = min(float(self.width()) - 2.0, raw_right)
            y = rect.top() + row * self.ROW_HEIGHT
            if (
                self._current >= start_index
                and self._current <= end_index
            ):
                current_branch = row
            color = QColor(BranchBar.color_for(branch.action, branch.phase))
            if raw_right < 2 or raw_left > self.width() - 2:
                # The whole branch is outside the visible viewport: show a
                # compact edge chip instead of pretending it spans the view.
                chip_width = min(float(self.width()) - 12.0, 300.0)
                chip_x = (
                    6.0
                    if raw_right < 2
                    else float(self.width()) - 6.0 - chip_width
                )
                fill = QColor(color)
                fill.setAlpha(65)
                painter.setPen(QPen(color, 1))
                painter.setBrush(fill)
                painter.drawRoundedRect(
                    QRectF(chip_x, y, chip_width, self.ROW_HEIGHT - 4),
                    3,
                    3,
                )
                arrow = "◀ " if raw_right < 2 else ""
                suffix = " ▶" if raw_left > self.width() - 2 else ""
                painter.setPen(QColor(COLORS["text"]))
                font = painter.font()
                font.setPixelSize(10)
                painter.setFont(font)
                painter.drawText(
                    QRectF(
                        chip_x + 5,
                        y,
                        chip_width - 10,
                        self.ROW_HEIGHT - 4,
                    ),
                    Qt.AlignVCenter | Qt.AlignLeft,
                    f"{arrow}{branch.label} {branch.start}–{branch.end}{suffix}",
                )
                continue
            fill = QColor(color)
            fill.setAlpha(150 if current_branch == row else 95)
            painter.setBrush(fill)
            painter.setPen(
                QPen(color, 2.0 if current_branch == row else 1.0)
            )
            if right > left:
                painter.drawRoundedRect(
                    QRectF(left, y, right - left, self.ROW_HEIGHT - 4),
                    3,
                    3,
                )
            painter.setPen(QColor(COLORS["text"]))
            font = painter.font()
            font.setPixelSize(10)
            painter.setFont(font)
            label = f"{branch.label} {branch.start}–{branch.end}"
            if raw_left < 0:
                label = "◀ " + label
            if raw_right > self.width():
                label = label + " ▶"
            text_x = left + 4
            painter.drawText(
                QRectF(
                    text_x,
                    y,
                    max(30.0, right - text_x - 4),
                    self.ROW_HEIGHT - 4,
                ),
                Qt.AlignVCenter | Qt.AlignLeft,
                label,
            )
        if 0 <= self._current < len(self._images):
            current_span = self._image_span(self._current)
            if current_span is not None:
                x = (current_span[0] + current_span[1]) / 2.0
                painter.setPen(QPen(QColor(COLORS["yellow"]), 1.5))
                painter.drawLine(
                    QPointF(x, rect.top()),
                    QPointF(x, rect.bottom()),
                )
        painter.end()

    def mouseDoubleClickEvent(self, event) -> None:  # noqa: N802
        row = int(event.position().y() // self.ROW_HEIGHT)
        if 0 <= row < len(self._branches):
            self.branchActivated.emit(row)
            event.accept()


class BranchBar(QWidget):
    """Multi-row action-branch timeline aligned with the filmstrip frames."""

    branchActivated = Signal(int)

    COLORS = {
        ("flexion", "outbound"): "#0a84ff",
        ("flexion", "return"): "#64d2ff",
        ("flexion", "whole"): "#5ac8fa",
        ("extension", "outbound"): "#ff9f0a",
        ("extension", "return"): "#ffb340",
        ("extension", "whole"): "#ffd60a",
        ("neutral", "outbound"): "#8e8e93",
        ("neutral", "return"): "#aeaeb2",
        ("neutral", "whole"): "#98989d",
        ("other", "outbound"): "#bf5af2",
        ("other", "return"): "#da8fff",
        ("other", "whole"): "#cf82f5",
    }

    @classmethod
    def color_for(cls, action: str, phase: str) -> str:
        key = (str(action), str(phase))
        color = cls.COLORS.get(key)
        if color is not None:
            return color
        digest = hashlib.sha1(f"{key[0]}|{key[1]}".encode("utf-8")).digest()
        hue = int.from_bytes(digest[:2], "big") % 360 / 360.0
        red, green, blue = colorsys.hls_to_rgb(hue, 0.6, 0.65)
        return "#{:02x}{:02x}{:02x}".format(
            round(red * 255), round(green * 255), round(blue * 255)
        )

    ROW_HEIGHT = 22
    AXIS_HEIGHT = 14

    def __init__(self, parent=None) -> None:
        super().__init__(parent)
        self.setObjectName("BranchBar")
        self.setFixedHeight(28)
        self.setMouseTracking(True)
        self._images: list[Path] = []
        self._branches: list[Branch] = []
        self._current = -1
        self._spans: list[tuple[int, int, int]] = []

    def set_data(self, images, branches, current: Path | None) -> None:
        self._images = list(images)
        self._branches = list(branches)
        self._current = self._images.index(current) if current in self._images else -1
        self._rebuild()
        rows = max(1, len(self._branches))
        self.setFixedHeight(8 + self.AXIS_HEIGHT + rows * self.ROW_HEIGHT)
        self.update()

    def _rebuild(self) -> None:
        self._spans = []
        if not self._images:
            return
        index = {path.stem: i for i, path in enumerate(self._images)}
        for branch_index, branch in enumerate(self._branches):
            start = index.get(branch.start)
            end = index.get(branch.end)
            if start is None or end is None:
                continue
            if end < start:
                start, end = end, start
            self._spans.append((start, end, branch_index))

    def _x_for(self, index: int, rect) -> float:
        total = max(len(self._images) - 1, 1)
        return rect.left() + rect.width() * index / total

    def paintEvent(self, event) -> None:  # noqa: N802
        painter = QPainter(self)
        painter.setRenderHint(QPainter.Antialiasing, True)
        rect = self.rect().adjusted(6, 4, -6, -4)
        painter.setPen(Qt.NoPen)
        painter.setBrush(QColor(COLORS["bg_deep"]))
        painter.drawRoundedRect(rect, 4, 4)
        if not self._images:
            painter.end()
            return
        if not self._branches:
            painter.setPen(QColor(COLORS["muted"]))
            font = painter.font()
            font.setPointSize(8)
            painter.setFont(font)
            painter.drawText(
                rect,
                Qt.AlignCenter,
                "进入“分支”后，在胶片上拖动选择起止帧",
            )
            painter.end()
            return
        current_branch = None
        for start, end, branch_index in self._spans:
            if self._current >= 0 and start <= self._current <= end:
                current_branch = branch_index
                break
        font = painter.font()
        font.setPointSize(8)
        painter.setFont(font)
        tick_count = min(5, max(2, len(self._images)))
        for tick in range(tick_count):
            index = round((len(self._images) - 1) * tick / max(tick_count - 1, 1))
            x = self._x_for(index, rect)
            painter.setPen(QPen(QColor(90, 110, 135, 80), 1))
            painter.drawLine(
                QPointF(x, rect.top() + self.AXIS_HEIGHT - 3),
                QPointF(x, rect.bottom()),
            )
            painter.setPen(QColor(COLORS["muted"]))
            if tick == 0:
                label_rect = QRectF(x, rect.top(), 64, self.AXIS_HEIGHT - 2)
                align = Qt.AlignLeft | Qt.AlignVCenter
            elif tick == tick_count - 1:
                label_rect = QRectF(x - 64, rect.top(), 64, self.AXIS_HEIGHT - 2)
                align = Qt.AlignRight | Qt.AlignVCenter
            else:
                label_rect = QRectF(x - 32, rect.top(), 64, self.AXIS_HEIGHT - 2)
                align = Qt.AlignHCenter | Qt.AlignVCenter
            painter.drawText(
                label_rect,
                align,
                self._images[index].stem,
            )
        for start, end, branch_index in self._spans:
            branch = self._branches[branch_index]
            y = (
                rect.top()
                + self.AXIS_HEIGHT
                + branch_index * self.ROW_HEIGHT
                + 1
            )
            x1 = self._x_for(start, rect)
            x2 = self._x_for(end, rect)
            width = max(4.0, x2 - x1)
            color = QColor(self.color_for(branch.action, branch.phase))
            fill = QColor(color)
            fill.setAlpha(150 if branch_index == current_branch else 95)
            painter.setBrush(fill)
            painter.setPen(
                QPen(color, 2.0 if branch_index == current_branch else 1.0)
            )
            painter.drawRoundedRect(
                QRectF(x1, y, width, self.ROW_HEIGHT - 5), 3, 3
            )
            painter.setPen(QColor(COLORS["text"]))
            label = branch.label
            if width > 150:
                label = f"{label} · {branch.start}–{branch.end}"
            if width > 38:
                painter.drawText(
                    QRectF(x1 + 5, y, width - 10, self.ROW_HEIGHT - 5),
                    Qt.AlignVCenter | Qt.AlignLeft,
                    label,
                )
        if 0 <= self._current < len(self._images):
            x = self._x_for(self._current, rect)
            painter.setPen(QPen(QColor(COLORS["yellow"]), 1.5))
            painter.drawLine(
                QPointF(x, rect.top()),
                QPointF(x, rect.bottom()),
            )
        painter.end()

    def _branch_at(self, point) -> int | None:
        rect = self.rect().adjusted(6, 4, -6, -4)
        row = int(
            (point.y() - rect.top() - self.AXIS_HEIGHT) // self.ROW_HEIGHT
        )
        if row < 0 or row >= len(self._branches):
            return None
        for start, end, branch_index in self._spans:
            if branch_index != row:
                continue
            x1 = self._x_for(start, rect)
            x2 = self._x_for(end, rect)
            if x1 - 2 <= point.x() <= x2 + 2:
                return branch_index
        return None

    def mouseMoveEvent(self, event) -> None:  # noqa: N802
        index = self._branch_at(event.position())
        self.setToolTip(
            self._branches[index].label if index is not None else ""
        )
        super().mouseMoveEvent(event)

    def mouseDoubleClickEvent(self, event) -> None:  # noqa: N802
        index = self._branch_at(event.position())
        if index is not None:
            self.branchActivated.emit(index)
            event.accept()


class Filmstrip(QWidget):
    """Horizontal thumbnail strip with annotation progress and branch bar."""

    imageActivated = Signal(str)
    branchRequested = Signal()
    branchActivated = Signal(object)
    branchJumpRequested = Signal(object)
    THUMB_CACHE_LIMIT = 600

    def __init__(self, parent=None) -> None:
        super().__init__(parent)
        self.setFixedHeight(184)
        root = QVBoxLayout(self)
        root.setContentsMargins(12, 8, 12, 8)
        root.setSpacing(GAP_XS)

        header = QHBoxLayout()
        header.setSpacing(GAP_SM)
        self.series_label = QLabel("帧序列")
        self.series_label.setObjectName("SectionTitle")
        header.addWidget(self.series_label)
        self.branch_button = QToolButton()
        self.branch_button.setObjectName("BranchButton")
        self.branch_button.setText("分支")
        self.branch_button.setCheckable(True)
        self.branch_button.setToolTip(
            "进入分支选择：在胶片上拖动选起止帧，或点第一张后 Shift+点最后一张"
        )
        header.addWidget(self.branch_button)
        self.branch_apply = QToolButton()
        self.branch_apply.setObjectName("BranchApply")
        self.branch_apply.setText("建分支")
        self.branch_apply.setVisible(False)
        header.addWidget(self.branch_apply)
        self.branch_hint = QLabel("")
        self.branch_hint.setObjectName("BranchHint")
        self.branch_hint.setVisible(False)
        header.addWidget(self.branch_hint)
        self.branch_overview = QToolButton()
        self.branch_overview.setObjectName("BranchButton")
        self.branch_overview.setText("总览")
        self.branch_overview.setPopupMode(QToolButton.InstantPopup)
        self.branch_overview.setVisible(False)
        self.branch_overview.setMenu(QMenu(self.branch_overview))
        header.addWidget(self.branch_overview)
        self.branch_toggle = QToolButton()
        self.branch_toggle.setObjectName("BranchButton")
        self.branch_toggle.setText("分支栏")
        self.branch_toggle.setCheckable(True)
        self.branch_toggle.setChecked(True)
        self.branch_toggle.setToolTip("折叠/展开胶片下方的分支条")
        self.branch_toggle.setVisible(False)
        header.addWidget(self.branch_toggle)
        header.addStretch(1)
        self.count_label = QLabel("0 / 0")
        self.count_label.setObjectName("Faint")
        header.addWidget(self.count_label)
        self.progress = QProgressBar()
        self.progress.setTextVisible(False)
        self.progress.setFixedWidth(72)
        self.progress.setRange(0, 1)
        header.addWidget(self.progress)
        root.addLayout(header)

        self.list = QListWidget()
        self.list.setObjectName("Filmstrip")
        self.list.setViewMode(QListWidget.IconMode)
        self.list.setFlow(QListWidget.LeftToRight)
        self.list.setWrapping(False)
        self.list.setMovement(QListWidget.Static)
        self.list.setResizeMode(QListWidget.Adjust)
        self.list.setSpacing(4)
        self.list.setIconSize(QSize(72, 86))
        self.list.setGridSize(QSize(84, 116))
        self._delegate = FilmstripDelegate(self.list)
        self.list.setItemDelegate(self._delegate)
        self.list.setVerticalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        self.list.setHorizontalScrollBarPolicy(Qt.ScrollBarAsNeeded)
        root.addWidget(self.list, 1)
        self.branch_strip = FilmstripBranchStrip(self.list)
        root.addWidget(self.branch_strip)
        self.list.horizontalScrollBar().valueChanged.connect(
            lambda _value: self.branch_strip.update()
        )

        self._paths: list[Path] = []
        self._annotated: set[str] = set()
        self._drafts: set[str] = set()
        self._partial: set[str] = set()
        self._branches: list = []
        self._series_key: tuple | None = None
        self._syncing = False
        self._branch_mode = False
        self._compact = False
        self._branch_collapsed = False
        self._thumb_cache: dict[tuple, QPixmap] = {}
        self._drag_anchor: int | None = None
        self._drag_active = False
        self._current_path: Path | None = None

        self.list.itemClicked.connect(self._on_item_clicked)
        self.list.viewport().installEventFilter(self)
        self.list.itemSelectionChanged.connect(self._update_branch_apply)
        self.branch_button.toggled.connect(self._set_branch_mode)
        self.branch_apply.clicked.connect(self.branchRequested.emit)
        self.branch_strip.branchActivated.connect(self._on_branch_double_clicked)
        self.branch_toggle.toggled.connect(self._set_branch_collapsed)
        self.set_series("", [], None, set(), set(), set())

    def _set_branch_mode(self, enabled: bool) -> None:
        self._branch_mode = enabled
        self._drag_anchor = None
        self._drag_active = False
        self.list.setSelectionMode(
            QAbstractItemView.ExtendedSelection if enabled else QAbstractItemView.SingleSelection
        )
        if not enabled:
            self.list.clearSelection()
        self._update_branch_apply()

    def eventFilter(self, obj, event):
        if obj is self.list.viewport() and self._branch_mode:
            if event.type() == QEvent.MouseButtonPress and event.button() == Qt.LeftButton:
                item = self.list.itemAt(event.position().toPoint())
                if item is not None:
                    self._drag_anchor = self.list.row(item)
                    if event.modifiers() & Qt.ShiftModifier:
                        selected = sorted(
                            self.list.row(entry) for entry in self.list.selectedItems()
                        )
                        if selected:
                            self._drag_anchor = selected[0]
                    self._drag_active = True
                    self._select_range(self._drag_anchor, self.list.row(item))
                    return True
            if event.type() == QEvent.MouseMove and self._drag_active:
                item = self.list.itemAt(event.position().toPoint())
                if item is not None and self._drag_anchor is not None:
                    self._select_range(self._drag_anchor, self.list.row(item))
                bar = self.list.horizontalScrollBar()
                if event.position().x() < 24:
                    bar.setValue(bar.value() - 18)
                elif event.position().x() > self.list.viewport().width() - 24:
                    bar.setValue(bar.value() + 18)
                return True
            if event.type() == QEvent.MouseButtonRelease and self._drag_active:
                self._drag_active = False
                self._drag_anchor = None
                self._update_branch_apply()
                return True
        return super().eventFilter(obj, event)

    def _select_range(self, start: int, end: int) -> None:
        first, last = sorted((start, end))
        self._syncing = True
        self.list.clearSelection()
        for index in range(first, last + 1):
            item = self.list.item(index)
            if item is not None:
                item.setSelected(True)
        self._syncing = False
        self._update_branch_apply()

    def _sync_height(self) -> None:
        strip_height = (
            self.branch_strip.height() if not self.branch_strip.isHidden() else 0
        )
        base = 132 if self._compact else 184
        self.setFixedHeight(base + strip_height)

    def set_compact(self, compact: bool) -> None:
        self._compact = bool(compact)
        self._delegate.set_compact(self._compact)
        if self._compact:
            self.list.setSpacing(2)
            self.list.setIconSize(QSize(56, 66))
            self.list.setGridSize(QSize(66, 88))
        else:
            self.list.setSpacing(4)
            self.list.setIconSize(QSize(72, 86))
            self.list.setGridSize(QSize(84, 116))
        self._sync_height()
        self.update()

    def _set_branch_collapsed(self, checked: bool) -> None:
        self._branch_collapsed = not bool(checked)
        self.branch_toggle.setText(
            "展开分支" if self._branch_collapsed else "分支栏"
        )
        self.branch_strip.set_collapsed(self._branch_collapsed)
        self._sync_height()

    def set_branch_collapsed(self, collapsed: bool) -> None:
        self.branch_toggle.setChecked(not bool(collapsed))

    def _update_branch_overview(self) -> None:
        self.branch_toggle.setVisible(bool(self._branches))
        menu = self.branch_overview.menu()
        menu.clear()
        for branch in self._branches:
            action = menu.addAction(
                f"{branch.label}  {branch.start}–{branch.end}"
            )
            action.triggered.connect(
                lambda checked=False, value=branch: self.branchJumpRequested.emit(value)
            )
            edit = menu.addAction(f"编辑/删除：{branch.label}")
            edit.triggered.connect(
                lambda checked=False, value=branch: self.branchActivated.emit(value)
            )
        self.branch_overview.setVisible(bool(self._branches))

    def _path_order(self) -> dict[str, int]:
        return {path.stem: index for index, path in enumerate(self._paths)}

    def _branch_matches(
        self, path: Path, order: dict[str, int]
    ) -> list:
        index = order.get(path.stem)
        if index is None:
            return []
        matches = []
        for branch in self._branches:
            start = order.get(branch.start)
            end = order.get(branch.end)
            if start is None or end is None:
                continue
            low, high = (start, end) if start <= end else (end, start)
            if low <= index <= high:
                matches.append(branch)
        return matches

    def _refresh_item_branches(self) -> None:
        order = self._path_order()
        for index in range(self.list.count()):
            item = self.list.item(index)
            path = Path(str(item.data(Qt.UserRole)))
            matches = self._branch_matches(path, order)
            entries = [
                (
                    BranchBar.color_for(branch.action, branch.phase),
                    branch.label,
                )
                for branch in matches
            ]
            item.setData(FilmstripDelegate.BRANCH_ROLE, entries)
            if matches:
                item.setToolTip(
                    path.name
                    + "\n"
                    + "\n".join(
                        f"{branch.label} · {branch.start}–{branch.end}"
                        for branch in matches
                    )
                )
            else:
                item.setToolTip(path.name)

    def _update_branch_hint(self) -> None:
        if not self._branches or not self._paths:
            self.branch_hint.setVisible(False)
            return
        current = self._current_path
        if current is None:
            self.branch_hint.setVisible(False)
            return
        matches = self._branch_matches(current, self._path_order())
        if matches:
            self.branch_hint.setText("当前：" + " / ".join(branch.label for branch in matches))
            self.branch_hint.setVisible(True)
        else:
            self.branch_hint.setVisible(False)


    def _update_branch_apply(self) -> None:
        self.branch_apply.setVisible(self._branch_mode and len(self.list.selectedItems()) >= 2)

    def _on_branch_double_clicked(self, index: int) -> None:
        if 0 <= index < len(self._branches):
            self.branchActivated.emit(self._branches[index])

    def selected_images(self) -> list[Path]:
        items = sorted(self.list.selectedItems(), key=self.list.row)
        return [Path(str(item.data(Qt.UserRole))) for item in items]

    def leave_branch_mode(self) -> None:
        self.branch_button.setChecked(False)

    # -- data ---------------------------------------------------------------
    def set_series(
        self,
        name: str,
        images,
        current: Path | None,
        annotated: set[str],
        drafts: set[str] | None = None,
        partial: set[str] | None = None,
        branches=None,
    ) -> None:
        paths = [Path(p) for p in images]
        drafts = set(drafts or ())
        partial = set(partial or ())
        self._branches = list(branches or ())
        key = (name, tuple(str(p) for p in paths))
        if key != self._series_key:
            self._series_key = key
            self._paths = paths
            self._annotated = set(annotated)
            self._drafts = drafts
            self._partial = partial
            self.series_label.setText((name or "帧序列").upper())
            self._syncing = True
            self.list.clear()
            for path in self._paths:
                item = QListWidgetItem()
                item.setIcon(QIcon(self._thumb(path)))
                item.setText(self._short_name(path))
                item.setToolTip(path.name)
                item.setData(Qt.UserRole, str(path))
                item.setTextAlignment(Qt.AlignHCenter | Qt.AlignBottom)
                self.list.addItem(item)
            self._syncing = False
        elif (
            set(annotated) != self._annotated
            or drafts != self._drafts
            or partial != self._partial
        ):
            self._annotated = set(annotated)
            self._drafts = drafts
            self._partial = partial
            for index in range(self.list.count()):
                item = self.list.item(index)
                path = Path(str(item.data(Qt.UserRole)))
                item.setIcon(self._thumb(path))
        total = len(self._paths)
        done = len(self._annotated)
        self.progress.setRange(0, max(1, total))
        self.progress.setValue(done)
        label = f"{done} / {total} 已确认"
        if partial:
            label += f" · {len(partial)} 部分"
        if drafts:
            label += f" · {len(drafts)} 草稿"
        self.count_label.setText(label)
        self._update_branch_overview()
        self._refresh_item_branches()
        self.branch_strip.set_data(self._paths, self._branches, current)
        self._sync_height()
        self.set_current(current)

    def set_current(self, path: Path | None) -> None:
        if path is None:
            return
        self._current_path = path
        self._refresh_item_branches()
        self.branch_strip.set_data(self._paths, self._branches, path)
        self._sync_height()
        target = str(path)
        for index in range(self.list.count()):
            item = self.list.item(index)
            if item.data(Qt.UserRole) == target:
                self._syncing = True
                self.list.setCurrentItem(item)
                self.list.scrollToItem(item, QAbstractItemView.PositionAtCenter)
                self._syncing = False
                self._update_branch_hint()
                return

    def refresh_annotations(
        self,
        annotated: set[str],
        drafts: set[str] | None = None,
        partial: set[str] | None = None,
    ) -> None:
        self._annotated = set(annotated)
        self._drafts = set(drafts or ())
        self._partial = set(partial or ())
        for index in range(self.list.count()):
            item = self.list.item(index)
            path = Path(str(item.data(Qt.UserRole)))
            item.setIcon(QIcon(self._thumb(path)))
        total = len(self._paths)
        label = f"{len(self._annotated)} / {total} 已确认"
        if self._partial:
            label += f" · {len(self._partial)} 部分"
        if self._drafts:
            label += f" · {len(self._drafts)} 草稿"
        self.count_label.setText(label)
        self.progress.setValue(len(self._annotated))

    # -- helpers ------------------------------------------------------------
    def _short_name(self, path: Path) -> str:
        match = re.search(r"_f(\d+)$", path.stem)
        if match:
            return f"f{match.group(1)}"
        match = re.search(r"[-_]([RFN])(\d+)$", path.stem)
        if match:
            return f"{match.group(1)}{match.group(2)}"
        return path.stem[-6:]

    def _thumb(self, path: Path) -> QPixmap:
        try:
            mtime = path.stat().st_mtime_ns
        except OSError:
            mtime = 0
        draft = path.stem in self._drafts
        partial = path.stem in self._partial and not draft
        annotated = path.stem in self._annotated and not draft and not partial
        key = (str(path), mtime, annotated, draft, partial)
        if key in self._thumb_cache:
            return self._thumb_cache[key]

        reader = QImageReader(str(path))
        reader.setAutoTransform(True)
        size = reader.size()
        if size.isValid():
            target = size.scaled(72, 88, Qt.KeepAspectRatio)
            reader.setScaledSize(target)
        image = reader.read()
        canvas = QPixmap(72, 88)
        canvas.fill(QColor(COLORS["bg_deep"]))
        painter = QPainter(canvas)
        painter.setRenderHint(QPainter.Antialiasing, True)
        if not image.isNull():
            pixmap = QPixmap.fromImage(image)
            x = (72 - pixmap.width()) // 2
            y = (88 - pixmap.height()) // 2
            painter.drawPixmap(x, y, pixmap)
        painter.setPen(QPen(QColor(COLORS["border"]), 1))
        painter.setBrush(Qt.NoBrush)
        painter.drawRect(0, 0, 71, 87)
        if draft:
            painter.setPen(QPen(QColor(COLORS["bg_deep"]), 2))
            painter.setBrush(QColor(COLORS["yellow"]))
            painter.drawEllipse(QRectF(60, 4, 8, 8))
        elif partial:
            painter.setPen(QPen(QColor(COLORS["bg_deep"]), 2))
            painter.setBrush(QColor(COLORS["orange"]))
            painter.drawEllipse(QRectF(60, 4, 8, 8))
        elif annotated:
            painter.setPen(QPen(QColor(COLORS["bg_deep"]), 2))
            painter.setBrush(QColor(COLORS["green"]))
            painter.drawEllipse(QRectF(60, 4, 8, 8))
        painter.end()
        if len(self._thumb_cache) >= self.THUMB_CACHE_LIMIT:
            stale = list(self._thumb_cache)[: max(1, len(self._thumb_cache) // 6)]
            for old_key in stale:
                self._thumb_cache.pop(old_key, None)
        self._thumb_cache[key] = canvas
        return canvas

    def _on_item_clicked(self, item: QListWidgetItem) -> None:
        if self._syncing or self._branch_mode:
            return
        self.imageActivated.emit(str(item.data(Qt.UserRole)))


class WindowTitleBar(QWidget):
    """Frameless-window title bar with macOS-style traffic light controls."""

    def __init__(self, window, menu_bar, parent=None) -> None:
        super().__init__(parent)
        self.window = window
        self.setObjectName("WindowTitleBar")
        self.setFixedHeight(38)
        self._drag_offset = None
        layout = QHBoxLayout(self)
        layout.setContentsMargins(12, 0, 12, 0)
        layout.setSpacing(8)

        self.close_button = QToolButton()
        self.close_button.setObjectName("TrafficClose")
        self.close_button.setToolTip("关闭")
        self.close_button.setFocusPolicy(Qt.NoFocus)
        self.close_button.clicked.connect(window.close)
        self.min_button = QToolButton()
        self.min_button.setObjectName("TrafficMin")
        self.min_button.setToolTip("最小化")
        self.min_button.setFocusPolicy(Qt.NoFocus)
        self.min_button.clicked.connect(window.showMinimized)
        self.max_button = QToolButton()
        self.max_button.setObjectName("TrafficMax")
        self.max_button.setToolTip("最大化/还原")
        self.max_button.setFocusPolicy(Qt.NoFocus)
        self.max_button.clicked.connect(self.toggle_maximize)
        for button in (self.close_button, self.min_button, self.max_button):
            button.setFixedSize(12, 12)
            layout.addWidget(button)

        layout.addSpacing(6)
        title = QLabel("LumbarLabel")
        title.setObjectName("WindowTitle")
        layout.addWidget(title)
        layout.addWidget(menu_bar, 1)
        self.context = QLabel("")
        self.context.setObjectName("WindowContext")
        self.context.setMinimumWidth(180)
        self.context.setMaximumWidth(420)
        self.context.setSizePolicy(QSizePolicy.Preferred, QSizePolicy.Preferred)
        layout.addWidget(self.context)

    def set_context(self, text: str) -> None:
        self.context.setText(text)
        self.context.setToolTip(text)

    def toggle_maximize(self) -> None:
        if self.window.isMaximized():
            self.window.showNormal()
        else:
            self.window.showMaximized()

    def mousePressEvent(self, event) -> None:  # noqa: N802
        if event.button() != Qt.LeftButton:
            return
        if self.window.isMaximized():
            ratio = event.position().x() / max(self.width(), 1)
            self.window.showNormal()
            self.window.move(
                int(event.globalPosition().x() - self.window.width() * ratio),
                int(event.globalPosition().y() - 10),
            )
        self._drag_offset = event.globalPosition().toPoint() - self.window.frameGeometry().topLeft()
        event.accept()

    def mouseMoveEvent(self, event) -> None:  # noqa: N802
        if self._drag_offset is None or not (event.buttons() & Qt.LeftButton):
            return
        self.window.move(event.globalPosition().toPoint() - self._drag_offset)
        event.accept()

    def mouseReleaseEvent(self, event) -> None:  # noqa: N802
        self._drag_offset = None
        event.accept()

    def mouseDoubleClickEvent(self, event) -> None:  # noqa: N802
        if event.button() == Qt.LeftButton:
            self.toggle_maximize()
            event.accept()


class Toast(QLabel):
    """Non-blocking message that fades in and out at the bottom of the window."""

    def __init__(self, parent=None) -> None:
        super().__init__(parent)
        self.setObjectName("Toast")
        self.setAlignment(Qt.AlignCenter)
        self.setWordWrap(False)
        self.setAttribute(Qt.WA_TransparentForMouseEvents, True)
        self.hide()
        self._effect = QGraphicsOpacityEffect(self)
        self._effect.setOpacity(0.0)
        self.setGraphicsEffect(self._effect)
        self._animation = QPropertyAnimation(self._effect, b"opacity", self)
        self._animation.setDuration(160)
        self._timer = QTimer(self)
        self._timer.setSingleShot(True)
        self._timer.timeout.connect(self._fade_out)
        self._bottom_offset = 46

    def set_bottom_offset(self, offset: int) -> None:
        self._bottom_offset = max(0, int(offset))

    def place(self, parent_rect) -> None:
        self.adjustSize()
        x = parent_rect.center().x() - self.width() // 2
        y = parent_rect.bottom() - self.height() - self._bottom_offset
        self.move(max(8, x), max(8, y))

    def show_message(self, text: str, duration: int = 2400) -> None:
        self.setText(text)
        self.adjustSize()
        parent = self.parentWidget()
        if parent is not None:
            self.place(parent.rect())
        self.show()
        self.raise_()
        self._animation.stop()
        self._animation.setStartValue(self._effect.opacity())
        self._animation.setEndValue(1.0)
        self._animation.setDuration(140)
        self._animation.start()
        self._timer.start(duration)

    def _fade_out(self) -> None:
        self._animation.stop()
        self._animation.setStartValue(self._effect.opacity())
        self._animation.setEndValue(0.0)
        self._animation.setDuration(260)
        self._animation.finished.connect(self._after_fade)
        self._animation.start()

    def _after_fade(self) -> None:
        try:
            self._animation.finished.disconnect(self._after_fade)
        except (RuntimeError, TypeError):
            pass
        if self._effect.opacity() <= 0.01:
            self.hide()
