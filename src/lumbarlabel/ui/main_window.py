"""Main window: modern shell around the annotation canvas.

UI only: measurement logic lives in ``core``, interaction state in
``controller`` and small reusable visuals in ``widgets``.
"""
from __future__ import annotations

import html
import ctypes
import sys
from ctypes import wintypes
from pathlib import Path

import numpy as np

from PySide6.QtCore import QEvent, QSettings, QSize, Qt
from PySide6.QtGui import (
    QAction,
    QColor,
    QCursor,
    QImage,
    QImageReader,
    QKeySequence,
)
from PySide6.QtWidgets import (
    QAbstractItemView,
    QDialog,
    QComboBox,
    QFileDialog,
    QInputDialog,
    QFrame,
    QGridLayout,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QLineEdit,
    QMainWindow,
    QMenu,
    QMenuBar,
    QMessageBox,
    QPushButton,
    QScrollArea,
    QSizePolicy,
    QSplitter,
    QStatusBar,
    QToolButton,
    QTreeWidget,
    QTreeWidgetItem,
    QVBoxLayout,
    QWidget,
)

from ..core.export import export_all, export_branch_csv, export_csv, export_labelme
from ..core.qc import scan_subject_qc
from ..core.repeatability import aggregate_repeatability
from ..core.session import Session
from ..core.store import scan_subject
from .canvas import CanvasView
from .controller import Controller, VERTEBRAE
from .dialogs import REASONS, BatchApplyDialog, BranchDialog, MissingDialog, QCDialog, RepeatAggregateDialog, RepeatCompareDialog
from .icons import dot_icon, logo_pixmap, svg_icon
from .theme import COLORS
from .widgets import Card, Filmstrip, TemplatePreview, Toast, VertebraSelector, WindowTitleBar


def _elide(text: str, widget: QWidget, width: int) -> str:
    return widget.fontMetrics().elidedText(text, Qt.ElideMiddle, width)


class MainWindow(QMainWindow):
    def __init__(self, settings: QSettings | None = None) -> None:
        super().__init__()
        self.setWindowTitle("LumbarLabel — 腰椎 X 线标注")
        self.setWindowFlag(Qt.FramelessWindowHint, True)
        self.resize(1520, 960)
        self.setMinimumSize(1120, 720)
        self.settings = settings or QSettings("lumbarlabel", "lumbarlabel")
        self._last_export_dir = str(self.settings.value("export_dir", "") or "")
        self.anterior_side = str(self.settings.value("anterior_side", "left"))
        self.onion_enabled = str(self.settings.value("onion_enabled", "false")).lower() in (
            "true",
            "1",
        )
        self.label_mode = str(self.settings.value("label_mode", "compact") or "compact")
        if self.label_mode not in ("full", "compact", "off"):
            self.label_mode = "compact"
        self.display_filter = str(self.settings.value("display_filter", "all") or "all")
        if self.display_filter not in ("all", "draft", "confirmed"):
            self.display_filter = "all"
        self.only_selected = False
        self.compact_filmstrip = str(
            self.settings.value("filmstrip_compact", "false")
        ).lower() in ("true", "1")

        self.session: Session | None = None
        self.controller: Controller | None = None
        self.current_path: Path | None = None
        self.current_series_name: str | None = None
        self._images: list[Path] = []
        self._image_items: dict[Path, QTreeWidgetItem] = {}
        self._series_entries: list[dict] = []
        self._base_image: QImage | None = None
        self._gray_image: np.ndarray | None = None
        self._status_cache: dict[Path, tuple[tuple, str]] = {}
        self._inverted = False
        self._mode_key: str | None = None
        self._recent: list[str] = []

        self._build_ui()
        self._build_shortcuts()
        self._connect()
        self._restore_state()
        self._set_actions_enabled(False)
        self._apply_empty_chrome(True)
        self._update_responsive_chrome(self.width())
        self.setAcceptDrops(True)

    # ------------------------------------------------------------------
    # construction
    # ------------------------------------------------------------------
    def _build_ui(self) -> None:
        root = QWidget()
        root.setObjectName("AppRoot")
        outer = QVBoxLayout(root)
        outer.setContentsMargins(0, 0, 0, 0)
        outer.setSpacing(0)

        self.header = self._build_header()
        self.header.hide()
        outer.addWidget(self.header)
        self.menu_bar = self._build_menubar()
        self.title_bar = WindowTitleBar(self, self.menu_bar)
        self.title_bar.set_context("未打开对象")
        outer.addWidget(self.title_bar)
        outer.addWidget(self._build_toolstrip())

        self.view = CanvasView(self)
        self.controller = Controller(self, self.view)

        self.splitter = QSplitter(Qt.Horizontal)
        self.splitter.setChildrenCollapsible(False)
        self.splitter.addWidget(self._build_left_panel())
        canvas_card = QFrame()
        canvas_card.setObjectName("CanvasCard")
        card_layout = QVBoxLayout(canvas_card)
        card_layout.setContentsMargins(1, 1, 1, 1)
        card_layout.addWidget(self.view)
        self.splitter.addWidget(canvas_card)
        self.splitter.addWidget(self._build_right_panel())
        self.splitter.setStretchFactor(0, 0)
        self.splitter.setStretchFactor(1, 1)
        self.splitter.setStretchFactor(2, 0)
        self.splitter.setSizes([280, 880, 360])
        outer.addWidget(self.splitter, 1)

        self.filmstrip = Filmstrip()
        outer.addWidget(self.filmstrip)
        self.setCentralWidget(root)

        status = QStatusBar()
        status.setSizeGripEnabled(False)
        self.setStatusBar(status)
        self.hint_label = QLabel("就绪")
        self.hint_label.setObjectName("Muted")
        self.hint_label.setSizePolicy(QSizePolicy.Ignored, QSizePolicy.Preferred)
        status.addWidget(self.hint_label, 1)
        self.progress_label = QLabel("0 / 0")
        self.cursor_label = QLabel("x=—  y=—")
        self.zoom_label = QLabel("缩放 —")
        status.addPermanentWidget(self.progress_label)
        status.addPermanentWidget(self.cursor_label)
        status.addPermanentWidget(self.zoom_label)

        self.toast = Toast(self)
        self.toast.set_bottom_offset(30)

    def _build_header(self) -> QWidget:
        header = QWidget()
        header.setObjectName("Header")
        header.setFixedHeight(62)
        layout = QHBoxLayout(header)
        layout.setContentsMargins(16, 8, 16, 8)
        layout.setSpacing(10)

        logo = QLabel()
        logo.setPixmap(logo_pixmap(30))
        logo.setFixedSize(30, 30)
        layout.addWidget(logo)

        titles = QVBoxLayout()
        titles.setSpacing(0)
        title = QLabel("LumbarLabel")
        title.setObjectName("AppTitle")
        subtitle = QLabel("LUMBAR X-RAY ANNOTATION")
        subtitle.setObjectName("AppSubtitle")
        titles.addWidget(title)
        titles.addWidget(subtitle)
        layout.addLayout(titles)

        layout.addSpacing(16)
        self.breadcrumb = QLabel("未打开对象")
        self.breadcrumb.setObjectName("Breadcrumb")
        self.breadcrumb.setTextFormat(Qt.RichText)
        layout.addWidget(self.breadcrumb, 1)

        self.undo_button = QToolButton()
        self.undo_button.setObjectName("IconButton")
        self.undo_button.setIcon(svg_icon("undo", COLORS["text"], 16))
        self.undo_button.setIconSize(QSize(16, 16))
        self.undo_button.setFixedSize(26, 26)
        self.undo_button.setToolTip("撤销（Ctrl+Z）")
        self.undo_button.clicked.connect(self._undo_action)
        layout.addWidget(self.undo_button)

        self.redo_button = QToolButton()
        self.redo_button.setObjectName("IconButton")
        self.redo_button.setIcon(svg_icon("redo", COLORS["text"], 16))
        self.redo_button.setIconSize(QSize(16, 16))
        self.redo_button.setFixedSize(26, 26)
        self.redo_button.setToolTip("重做（Ctrl+Y）")
        self.redo_button.clicked.connect(self._redo_action)
        layout.addWidget(self.redo_button)
        layout.addSpacing(6)

        self.open_menu = QMenu(self)
        self.open_menu.aboutToShow.connect(self._rebuild_recent_menu)
        self.open_button = QToolButton()
        self.open_button.setObjectName("HeaderButton")
        self.open_button.setText("打开")
        self.open_button.setIcon(svg_icon("folder", COLORS["muted"], 16))
        self.open_button.setToolButtonStyle(Qt.ToolButtonTextBesideIcon)
        self.open_button.setPopupMode(QToolButton.MenuButtonPopup)
        self.open_button.setMenu(self.open_menu)
        self.open_button.setToolTip("打开患者/对象文件夹（Ctrl+O）")
        layout.addWidget(self.open_button)

        self.save_button = QToolButton()
        self.save_button.setObjectName("HeaderButton")
        self.save_button.setText("保存")
        self.save_button.setIcon(svg_icon("save", COLORS["muted"], 16))
        self.save_button.setToolButtonStyle(Qt.ToolButtonTextBesideIcon)
        self.save_button.setToolTip("保存当前帧（Ctrl+S）")
        layout.addWidget(self.save_button)

        self.export_menu = QMenu(self)
        self.export_menu.addAction("导出训练 CSV…", lambda: self._export_dialog("csv"))
        self.export_menu.addAction("导出 LabelMe 多边形…", lambda: self._export_dialog("labelme"))
        self.export_menu.addAction("导出动作分支 CSV…", lambda: self._export_dialog("branches"))
        self.export_menu.addAction("导出全部…", lambda: self._export_dialog("all"))
        self.export_menu.addSeparator()
        self.export_menu.addAction("打开导出目录", self._open_export_dir)
        self.export_button = QToolButton()
        self.export_button.setObjectName("HeaderButton")
        self.export_button.setText("导出")
        self.export_button.setIcon(svg_icon("export", COLORS["muted"], 16))
        self.export_button.setToolButtonStyle(Qt.ToolButtonTextBesideIcon)
        self.export_button.setPopupMode(QToolButton.InstantPopup)
        self.export_button.setMenu(self.export_menu)
        self.export_button.setToolTip("导出训练 CSV / LabelMe 多边形")
        layout.addWidget(self.export_button)

        self.repeat_menu = QMenu(self)
        self.repeat_menu.addAction("进入/新建盲标…", self.start_repeat_dialog)
        self.repeat_menu.addAction("对比盲标…", self.compare_repeat_dialog)
        self.repeat_menu.addAction("全部盲标汇总…", self.repeat_aggregate_dialog)
        self.repeat_menu.addAction("退出盲标", self._run(self.exit_repeat))
        self.repeat_button = QToolButton()
        self.repeat_button.setObjectName("HeaderButton")
        self.repeat_button.setText("盲标")
        self.repeat_button.setIcon(svg_icon("repeat", COLORS["muted"], 16))
        self.repeat_button.setToolButtonStyle(Qt.ToolButtonTextBesideIcon)
        self.repeat_button.setPopupMode(QToolButton.InstantPopup)
        self.repeat_button.setMenu(self.repeat_menu)
        self.repeat_button.setToolTip("盲标副本 / 重复性对比")
        layout.addWidget(self.repeat_button)

        help_button = QToolButton()
        help_button.setObjectName("HeaderButton")
        help_button.setIcon(svg_icon("help", COLORS["muted"], 16))
        help_button.setToolTip("快捷键（F1）")
        help_button.clicked.connect(self._show_help)
        layout.addWidget(help_button)
        return header

    def _build_menubar(self) -> QMenuBar:
        bar = QMenuBar()
        bar.setObjectName("AppMenuBar")
        bar.setNativeMenuBar(False)

        app_menu = bar.addMenu("应用")
        app_menu.addAction("打开文件夹…", lambda: self.open_subject(None, ask=True))
        self.open_menu.setTitle("最近打开")
        app_menu.addMenu(self.open_menu)
        app_menu.addAction("保存当前帧", self._save_now)
        self.reload_action = app_menu.addAction(
            "重新载入当前帧", lambda: self.reload_current_frame()
        )
        self.reload_action.setShortcut(QKeySequence("F5"))
        self.export_menu.setTitle("导出")
        app_menu.addMenu(self.export_menu)
        app_menu.addSeparator()
        app_menu.addAction("退出", self.close)

        edit_menu = bar.addMenu("编辑")
        edit_menu.addAction("撤销", self._undo_action)
        edit_menu.addAction("重做", self._redo_action)
        edit_menu.addAction("确认整帧", lambda: self.controller.confirm_frame())
        edit_menu.addAction("设置 λ…", self._set_lambda_dialog)
        edit_menu.addSeparator()
        edit_menu.addAction(
            "删除选中标注",
            lambda: self.controller.delete_selected() if self.controller else None,
        )
        edit_menu.addAction("标记/修改缺失", self.mark_missing)
        self.repeat_menu.setTitle("盲标 / 重复性")
        edit_menu.addMenu(self.repeat_menu)

        view_menu = bar.addMenu("视图")
        view_menu.addAction("适合窗口", lambda: self.view.fit_image())
        view_menu.addAction("原始比例 1:1", lambda: self.view.reset_zoom())
        view_menu.addSeparator()
        view_menu.addAction("显示/隐藏标注", self.toggle_overlay)
        self.label_actions = {}
        label_menu = view_menu.addMenu("轮廓标签")
        for mode, label in (
            ("full", "完整读数"),
            ("compact", "仅编号/选中完整（默认）"),
            ("off", "隐藏标签"),
        ):
            action = label_menu.addAction(label)
            action.setCheckable(True)
            action.setChecked(mode == self.label_mode)
            action.triggered.connect(
                lambda _checked=False, value=mode: self._set_label_mode(value)
            )
            self.label_actions[mode] = action
        self.only_selected_action = view_menu.addAction("隐藏未选中标注")
        self.only_selected_action.setCheckable(True)
        self.only_selected_action.toggled.connect(self._set_only_selected)
        filter_menu = view_menu.addMenu("显示筛选")
        self.filter_actions = {}
        for mode, label in (("all", "全部"), ("draft", "仅草稿"), ("confirmed", "仅已确认")):
            action = filter_menu.addAction(label)
            action.setCheckable(True)
            action.setChecked(mode == self.display_filter)
            action.triggered.connect(
                lambda _checked=False, value=mode: self._set_display_filter(value)
            )
            self.filter_actions[mode] = action
        view_menu.addAction("反色", self.toggle_invert)
        view_menu.addAction("十字参考线", self.toggle_crosshair)
        view_menu.addAction("胶片条", lambda: self.tb_film.toggle())
        self.compact_film_action = view_menu.addAction("紧凑胶片")
        self.compact_film_action.setCheckable(True)
        self.compact_film_action.setChecked(self.compact_filmstrip)
        self.compact_film_action.toggled.connect(self._set_compact_filmstrip)
        view_menu.addAction("可疑帧检查…", self.check_suspicious)
        self.onion_action = view_menu.addAction("洋葱皮")
        self.onion_action.setCheckable(True)
        self.onion_action.setChecked(self.onion_enabled)
        self.onion_action.toggled.connect(self._set_onion)
        view_menu.addSeparator()
        self.anterior_action = view_menu.addAction("前方在图像左侧")
        self.anterior_action.setCheckable(True)
        self.anterior_action.setChecked(self.anterior_side == "left")
        self.anterior_action.toggled.connect(self._set_anterior_side)

        help_menu = bar.addMenu("帮助")
        help_menu.addAction("快捷键", self._show_help)
        help_menu.addAction("MCP / AI 标注说明", self._show_mcp_help)
        return bar

    def _build_toolstrip(self) -> QWidget:
        strip = QWidget()
        strip.setObjectName("ToolStrip")
        strip.setFixedHeight(48)
        layout = QHBoxLayout(strip)
        layout.setContentsMargins(16, 8, 16, 8)
        layout.setSpacing(4)

        def tool(text: str, icon: str, tip: str, color: str | None = None) -> QToolButton:
            button = QToolButton()
            button.setText(text)
            button.setIcon(svg_icon(icon, color or COLORS["muted"], 16))
            button.setToolButtonStyle(Qt.ToolButtonTextBesideIcon)
            button.setToolTip(tip)
            button.setFixedHeight(32)
            button.setObjectName("ToolStripButton")
            layout.addWidget(button)
            return button

        def separator() -> None:
            line = QFrame()
            line.setObjectName("Separator")
            line.setFrameShape(QFrame.VLine)
            line.setFixedWidth(1)
            line.setFixedHeight(24)
            layout.addSpacing(4)
            layout.addWidget(line)
            layout.addSpacing(4)

        self.tb_contour = tool("画轮廓", "polygon", "创建椎体模板：绘制闭合轮廓（C）")
        self.tb_apply = tool("应用模板", "template", "把当前椎体模板放到图像上（T）")
        self.tb_flip = tool("反转", "flip", "反转方向箭头（F）")
        self.tb_carry = tool("沿用", "copy", "把上一帧全部椎体复制成当前帧草稿")
        separator()
        self.tb_prev = QToolButton()
        self.tb_prev.setIcon(svg_icon("left", COLORS["muted"], 16))
        self.tb_prev.setToolTip("上一帧（←）")
        self.tb_prev.setFixedSize(32, 32)
        self.tb_prev.setEnabled(False)
        layout.addWidget(self.tb_prev)
        self.frame_label = QLabel("— / —")
        self.frame_label.setObjectName("Muted")
        self.frame_label.setAlignment(Qt.AlignCenter)
        self.frame_label.setFixedWidth(56)
        layout.addWidget(self.frame_label)
        self.tb_next = QToolButton()
        self.tb_next.setIcon(svg_icon("right", COLORS["muted"], 16))
        self.tb_next.setToolTip("下一帧（→）")
        self.tb_next.setFixedSize(32, 32)
        self.tb_next.setEnabled(False)
        layout.addWidget(self.tb_next)
        self.tb_next_unlabeled = QToolButton()
        self.tb_next_unlabeled.setText("未完成")
        self.tb_next_unlabeled.setIcon(svg_icon("target", COLORS["muted"], 16))
        self.tb_next_unlabeled.setToolButtonStyle(Qt.ToolButtonTextBesideIcon)
        self.tb_next_unlabeled.setToolTip("跳到下一个未完成帧（未标注或草稿，N）")
        self.tb_next_unlabeled.setFixedHeight(32)
        self.tb_next_unlabeled.setEnabled(False)
        layout.addWidget(self.tb_next_unlabeled)
        separator()
        self.tb_fit = tool("适合", "fit", "适合窗口（Ctrl+0）")
        self.tb_actual = QToolButton()
        self.tb_actual.setText("1:1")
        self.tb_actual.setToolTip("原始像素比例（Ctrl+1）")
        self.tb_actual.setFixedHeight(32)
        layout.addWidget(self.tb_actual)
        self.tb_invert = tool("反色", "contrast", "反色显示（I）")
        self.tb_invert.setCheckable(True)
        self.tb_overlay = tool("显示", "eye", "显示/隐藏已有标注（H）")
        self.tb_overlay.setCheckable(True)
        self.tb_overlay.setChecked(True)
        self.tb_crosshair = tool("十字", "crosshair", "十字参考线（G）")
        self.tb_crosshair.setCheckable(True)
        self.repeat_badge = QLabel("盲标")
        self.repeat_badge.setObjectName("Chip")
        self.repeat_badge.setVisible(False)
        layout.addWidget(self.repeat_badge)
        layout.addStretch(1)
        self.annotated_label = QLabel("已标注 0 / 0")
        self.annotated_label.setObjectName("Chip")
        # Progress is already shown in the filmstrip header and status bar;
        # keep this widget hidden so the toolbar stays uncluttered.
        self.annotated_label.setVisible(False)
        layout.addSpacing(4)
        self.tb_film = QToolButton()
        self.tb_film.setText("胶片")
        self.tb_film.setIcon(svg_icon("film", COLORS["muted"], 16))
        self.tb_film.setToolButtonStyle(Qt.ToolButtonTextBesideIcon)
        self.tb_film.setCheckable(True)
        self.tb_film.setChecked(True)
        self.tb_film.setToolTip("显示/隐藏底部帧胶片")
        self.tb_film.setFixedHeight(32)
        layout.addWidget(self.tb_film)
        self._toolbar_text_buttons = [
            self.tb_carry,
            self.tb_next_unlabeled,
            self.tb_fit,
            self.tb_invert,
            self.tb_overlay,
            self.tb_crosshair,
        ]
        return strip

    def _build_left_panel(self) -> QWidget:
        panel = QWidget()
        panel.setObjectName("LeftPanel")
        panel.setMinimumWidth(240)
        layout = QVBoxLayout(panel)
        layout.setContentsMargins(12, 12, 12, 12)
        layout.setSpacing(8)

        header = QHBoxLayout()
        title = QLabel("对象")
        title.setObjectName("SectionTitle")
        header.addWidget(title)
        header.addStretch(1)
        self.subject_count = QLabel("0 帧")
        self.subject_count.setObjectName("Faint")
        header.addWidget(self.subject_count)
        layout.addLayout(header)

        self.subject_label = QLabel("未打开对象")
        self.subject_label.setStyleSheet("font-size:15px; font-weight:600;")
        layout.addWidget(self.subject_label)
        self.path_label = QLabel("选择或拖入一个患者/对象文件夹")
        self.path_label.setObjectName("Faint")
        self.path_label.setWordWrap(False)
        self.path_label.setFixedHeight(16)
        self.path_label.setMaximumHeight(30)
        layout.addWidget(self.path_label)

        search_row = QHBoxLayout()
        search_row.setSpacing(6)
        self.search = QLineEdit()
        self.search.setPlaceholderText("搜索帧号 / 文件名")
        self.search.setClearButtonEnabled(True)
        self.search.addAction(svg_icon("search", COLORS["faint"], 14), QLineEdit.LeadingPosition)
        self.search.setFixedHeight(32)
        self.search.installEventFilter(self)
        search_row.addWidget(self.search, 1)
        self.only_unannotated = QToolButton()
        self.only_unannotated.setIcon(svg_icon("eye", COLORS["muted"], 15))
        self.only_unannotated.setToolTip("只显示未完成帧（隐藏已确认）")
        self.only_unannotated.setCheckable(True)
        self.only_unannotated.setFixedSize(32, 32)
        search_row.addWidget(self.only_unannotated)
        layout.addLayout(search_row)

        self.tree = QTreeWidget()
        self.tree.setHeaderHidden(True)
        self.tree.setIndentation(8)
        self.tree.setAnimated(True)
        self.tree.setUniformRowHeights(True)
        self.tree.setIconSize(QSize(9, 9))
        self.tree.setExpandsOnDoubleClick(True)
        self.tree.setVerticalScrollMode(QTreeWidget.ScrollPerPixel)
        layout.addWidget(self.tree, 1)

        hint = QLabel("双击闭合 · 右键菜单 · ←→ 帧 · Ctrl+F 搜索")
        hint.setObjectName("Faint")
        hint.setWordWrap(False)
        layout.addWidget(hint)
        return panel

    def _build_right_panel(self) -> QWidget:
        scroll = QScrollArea()
        scroll.setWidgetResizable(True)
        scroll.setFrameShape(QFrame.NoFrame)
        scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        scroll.viewport().setAutoFillBackground(False)

        content = QWidget()
        content.setObjectName("RightPanel")
        content.setAutoFillBackground(False)
        content.setMinimumWidth(320)
        layout = QVBoxLayout(content)
        layout.setContentsMargins(12, 12, 12, 12)
        layout.setSpacing(8)

        # template card -----------------------------------------------------
        template_card = Card("活动模板")
        self.template_card = template_card
        self.vertebra_chip = QLabel("L3")
        self.vertebra_chip.setObjectName("Chip")
        template_card.add_header_widget(self.vertebra_chip)
        self.btn_batch = QToolButton()
        self.btn_batch.setObjectName("IconButton")
        self.btn_batch.setIcon(svg_icon("stack", COLORS["muted"], 14))
        self.btn_batch.setIconSize(QSize(14, 14))
        self.btn_batch.setFixedSize(24, 24)
        self.btn_batch.setToolTip("批量应用当前模板到后续帧（生成草稿）")
        self.btn_batch.setVisible(False)
        template_card.add_header_widget(self.btn_batch)
        self.btn_edit_template = QToolButton()
        self.btn_edit_template.setObjectName("IconButton")
        self.btn_edit_template.setIcon(svg_icon("edit", COLORS["muted"], 14))
        self.btn_edit_template.setIconSize(QSize(14, 14))
        self.btn_edit_template.setFixedSize(24, 24)
        self.btn_edit_template.setToolTip("编辑当前模板的轮廓（需在源图像上）")
        self.btn_edit_template.setVisible(False)
        template_card.add_header_widget(self.btn_edit_template)
        self.btn_delete_template = QToolButton()
        self.btn_delete_template.setObjectName("IconButton")
        self.btn_delete_template.setIcon(svg_icon("trash", COLORS["red"], 14))
        self.btn_delete_template.setIconSize(QSize(14, 14))
        self.btn_delete_template.setFixedSize(24, 24)
        self.btn_delete_template.setToolTip("删除当前来源的模板（其他来源保留）")
        self.btn_delete_template.setVisible(False)
        template_card.add_header_widget(self.btn_delete_template)
        self.template_preview = TemplatePreview()
        template_card.add(self.template_preview)
        self.template_variant_combo = QComboBox()
        self.template_variant_combo.setObjectName("TemplateVariant")
        self.template_variant_combo.setToolTip("选择该椎体使用哪一个参考模板")
        self.template_variant_combo.setFixedHeight(26)
        self.template_variant_combo.setMinimumWidth(120)
        self.template_variant_combo.setMaximumWidth(168)
        self.template_variant_combo.setVisible(False)
        template_card.header.insertWidget(1, self.template_variant_combo)

        metrics = QGridLayout()
        metrics.setHorizontalSpacing(16)
        metrics.setVerticalSpacing(4)
        self.metric_version = QLabel("—")
        self.metric_angle = QLabel("—")
        self.metric_area = QLabel("—")
        self.metric_size = QLabel("—")
        for label, value, row, col in [
            ("版本", self.metric_version, 0, 0),
            ("角度", self.metric_angle, 0, 1),
            ("面积", self.metric_area, 1, 0),
            ("线性尺寸", self.metric_size, 1, 1),
        ]:
            key = QLabel(label)
            key.setObjectName("MetricMuted")
            value.setObjectName("Metric")
            metrics.addWidget(key, row * 2, col)
            metrics.addWidget(value, row * 2 + 1, col)
        template_card.body.addLayout(metrics)

        self.vertebra_selector = VertebraSelector()
        template_card.add(self.vertebra_selector)

        grid = QGridLayout()
        grid.setSpacing(6)
        self.btn_create = QPushButton("创建")
        self.btn_create.setIcon(svg_icon("polygon", COLORS["muted"], 14))
        self.btn_save_draft = QPushButton("保存模板")
        self.btn_save_draft.setIcon(svg_icon("save", COLORS["muted"], 14))
        self.btn_apply = QPushButton("应用模板")
        self.btn_apply.setObjectName("Primary")
        self.btn_apply.setIcon(svg_icon("template", "#ffffff", 14))
        self.btn_flip = QPushButton("反转")
        self.btn_flip.setIcon(svg_icon("flip", COLORS["muted"], 14))
        for button in (self.btn_create, self.btn_save_draft, self.btn_apply, self.btn_flip):
            button.setFixedHeight(30)
        grid.addWidget(self.btn_create, 0, 0)
        grid.addWidget(self.btn_save_draft, 0, 1)
        grid.addWidget(self.btn_apply, 1, 0)
        grid.addWidget(self.btn_flip, 1, 1)
        template_card.body.addLayout(grid)

        # measurement card --------------------------------------------------
        measurement_card = Card("当前帧测量")
        self.measurement_card = measurement_card
        measurement_card.setMinimumHeight(168)
        measurement_card.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Expanding)
        self.measurement_chip = QLabel("0 个")
        self.measurement_chip.setObjectName("Chip")
        measurement_card.add_header_widget(self.measurement_chip)
        self.btn_accept_ai = QToolButton()
        self.btn_accept_ai.setText("接受 AI")
        self.btn_accept_ai.setToolButtonStyle(Qt.ToolButtonTextOnly)
        self.btn_accept_ai.setFixedHeight(22)
        self.btn_accept_ai.setToolTip("把当前帧所有 AI 草稿确认为正式标注")
        self.btn_accept_ai.setVisible(False)
        measurement_card.add_header_widget(self.btn_accept_ai)
        self.measurement_tree = QTreeWidget()
        self.measurement_tree.setColumnCount(4)
        self.measurement_tree.setHeaderLabels(["椎体", "角度", "缩放", "模板"])
        self.measurement_tree.setRootIsDecorated(False)
        self.measurement_tree.setAlternatingRowColors(True)
        self.measurement_tree.setUniformRowHeights(True)
        self.measurement_tree.setMinimumHeight(64)
        self.measurement_tree.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Expanding)
        self.measurement_tree.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        mheader = self.measurement_tree.header()
        mheader.setSectionResizeMode(0, QHeaderView.ResizeToContents)
        mheader.setSectionResizeMode(1, QHeaderView.ResizeToContents)
        mheader.setSectionResizeMode(2, QHeaderView.ResizeToContents)
        mheader.setSectionResizeMode(3, QHeaderView.Stretch)
        measurement_card.body.addWidget(self.measurement_tree, 1)
        self.frame_summary = QLabel("")
        self.frame_summary.setObjectName("Faint")
        self.frame_summary.setWordWrap(True)
        self.measurement_template_label = QLabel("—")
        self.measurement_template_label.setObjectName("Faint")
        self.measurement_template_label.setWordWrap(True)
        self.measurement_template_label.setToolTip(
            "当前选中椎体的测量模板版本/来源与状态；上方模板卡是活动模板"
        )
        measurement_card.body.addWidget(self.measurement_template_label)
        measurement_card.body.addWidget(self.frame_summary)
        row = QHBoxLayout()
        row.setSpacing(6)
        self.btn_edit = QPushButton("编辑")
        self.btn_edit.setIcon(svg_icon("edit", COLORS["muted"], 14))
        self.btn_confirm = QPushButton("确认")
        self.btn_confirm.setIcon(svg_icon("check", COLORS["muted"], 14))
        self.btn_missing = QPushButton("缺失")
        self.btn_missing.setIcon(svg_icon("target", COLORS["muted"], 14))
        self.btn_delete = QPushButton("删除")
        self.btn_delete.setObjectName("Danger")
        self.btn_delete.setIcon(svg_icon("trash", COLORS["red"], 14))
        row.addWidget(self.btn_edit)
        row.addWidget(self.btn_confirm)
        row.addWidget(self.btn_missing)
        row.addWidget(self.btn_delete)
        measurement_card.body.addLayout(row)
        measurement_card.body.removeItem(row)
        measurement_card.body.insertLayout(0, row)
        measurement_card.body.removeWidget(self.frame_summary)
        measurement_card.body.insertWidget(1, self.frame_summary)

        # readout card ------------------------------------------------------
        readout_card = Card("读数")
        self.readout_card = readout_card
        lambda_row = QHBoxLayout()
        lambda_row.setSpacing(6)
        self.lambda_label = QLabel("—")
        self.lambda_label.setObjectName("Lambda")
        self.lambda_percent = QLabel("")
        self.lambda_percent.setObjectName("Muted")
        lambda_row.addWidget(self.lambda_label)
        lambda_row.addWidget(self.lambda_percent, 0, Qt.AlignBottom)
        lambda_row.addStretch(1)
        readout_card.body.addLayout(lambda_row)

        theta_row = QHBoxLayout()
        theta_row.setSpacing(10)
        theta_caption = QLabel("方向 θ")
        theta_caption.setObjectName("MetricMuted")
        self.theta_label = QLabel("—")
        self.theta_label.setObjectName("Metric")
        area_caption = QLabel("面积")
        area_caption.setObjectName("MetricMuted")
        self.area_label = QLabel("—")
        self.area_label.setObjectName("Metric")
        theta_row.addWidget(theta_caption)
        theta_row.addWidget(self.theta_label)
        theta_row.addSpacing(10)
        theta_row.addWidget(area_caption)
        theta_row.addWidget(self.area_label)
        theta_row.addStretch(1)
        readout_card.body.addLayout(theta_row)
        lambda_tip = "λ = 目标线性尺寸 / 模板线性尺寸；面积比 = λ²"
        self.lambda_label.setToolTip(lambda_tip)
        self.lambda_percent.setToolTip(lambda_tip)
        layout.addWidget(readout_card, 0)
        layout.addWidget(measurement_card, 1)
        layout.addWidget(template_card, 0)

        self.right_content = content
        scroll.setWidget(content)
        self.right_panel = scroll
        return scroll

    # ------------------------------------------------------------------
    # shortcuts / wiring
    # ------------------------------------------------------------------
    def _build_shortcuts(self) -> None:
        def shortcut(sequence: str, slot) -> None:
            action = QAction(self)
            action.setShortcut(QKeySequence(sequence))
            action.triggered.connect(slot)
            self.addAction(action)

        shortcut("Ctrl+O", lambda: self.open_subject(None, ask=True))
        shortcut("Ctrl+S", self._save_now)
        shortcut("Ctrl+Z", self._undo_action)
        shortcut("Ctrl+Y", self._redo_action)
        shortcut("Ctrl+Shift+Z", self._redo_action)
        shortcut("Ctrl+Return", self.controller.confirm_frame)
        shortcut("Ctrl+L", self._set_lambda_dialog)
        shortcut("Ctrl+0", self.view.fit_image)
        shortcut("Ctrl+1", self.view.reset_zoom)
        shortcut("Ctrl+F", self._focus_search)
        shortcut("F1", self._show_help)
        self.addAction(self.reload_action)

    def _connect(self) -> None:
        self.open_button.clicked.connect(lambda: self.open_subject(None, ask=True))
        self.save_button.clicked.connect(self._save_now)
        self.view.openRequested.connect(lambda: self.open_subject(None, ask=True))
        self.view.zoomChanged.connect(self._on_zoom)
        self.view.cursorMoved.connect(self._on_cursor)
        self.filmstrip.imageActivated.connect(lambda path: self.open_image(Path(path)))
        self.filmstrip.branchRequested.connect(self.create_branch_from_selection)
        self.filmstrip.branchActivated.connect(self.edit_branch)
        self.filmstrip.branchJumpRequested.connect(self.jump_to_branch)

        self.tree.itemClicked.connect(self._on_tree_clicked)
        self.search.textChanged.connect(self._apply_filter)
        self.only_unannotated.toggled.connect(self._apply_filter)

        self.tb_contour.clicked.connect(self._run(self.controller.start_contour))
        self.tb_carry.clicked.connect(self._run(self.controller.carry_previous_frame))
        self.tb_apply.clicked.connect(self._run(self.controller.apply_template))
        self.tb_flip.clicked.connect(self._run(self.controller.flip))
        self.tb_prev.clicked.connect(lambda: self._step_image(-1))
        self.tb_next.clicked.connect(lambda: self._step_image(1))
        self.tb_next_unlabeled.clicked.connect(self.goto_next_unannotated)
        self.tb_fit.clicked.connect(self.view.fit_image)
        self.tb_actual.clicked.connect(self.view.reset_zoom)
        self.tb_invert.toggled.connect(self._apply_invert)
        self.tb_overlay.toggled.connect(self._apply_overlay_visibility)
        self.tb_crosshair.toggled.connect(self._apply_crosshair)
        self.tb_film.toggled.connect(self._toggle_filmstrip)

        self.vertebra_selector.changed.connect(self._on_vertebra_selected)
        self.measurement_tree.itemClicked.connect(self._on_measurement_clicked)
        self.measurement_tree.itemDoubleClicked.connect(self._on_measurement_double_clicked)

        self.btn_create.clicked.connect(self._run(self.controller.start_contour))
        self.btn_save_draft.clicked.connect(self._run(self.controller.save_draft))
        self.template_variant_combo.currentIndexChanged.connect(
            self._on_template_variant_changed
        )
        self.btn_apply.clicked.connect(self._run(self.controller.apply_template))
        self.btn_flip.clicked.connect(self._run(self.controller.flip))
        self.btn_delete_template.clicked.connect(self._delete_template)
        self.btn_edit_template.clicked.connect(self._run(self.controller.edit_template))
        self.btn_batch.clicked.connect(self._run(self.batch_apply_current))
        self.btn_edit.clicked.connect(self._run(self.controller.edit_selected))
        self.btn_confirm.clicked.connect(self._run(self.controller.confirm_selected))
        self.btn_accept_ai.clicked.connect(self._run(self.controller.confirm_ai_drafts))
        self.btn_missing.clicked.connect(self._run(self.mark_missing))
        self.btn_delete.clicked.connect(self._run(self.controller.delete_selected))

    # ------------------------------------------------------------------
    # shortcuts used by the controller
    # ------------------------------------------------------------------
    def _run(self, function):
        def wrapped(*args, **kwargs):
            function()
            self.view.setFocus(Qt.OtherFocusReason)

        return wrapped

    def _apply_empty_chrome(self, empty: bool) -> None:
        """De-noise the empty state: no fake/placeholder right panel or active search."""
        self.search.setEnabled(not empty)
        self.only_unannotated.setEnabled(not empty)
        if empty:
            self.subject_count.setText("0 帧")
        right_panel = getattr(self, "right_panel", None)
        if right_panel is None:
            return
        if empty:
            if not right_panel.isHidden():
                self._splitter_sizes_before_empty = self.splitter.sizes()
            right_panel.hide()
        else:
            was_hidden = right_panel.isHidden()
            right_panel.show()
            if was_hidden:
                sizes = getattr(self, "_splitter_sizes_before_empty", None)
                if sizes and len(sizes) == 3 and sum(sizes) > 0:
                    if sizes[2] < 280:
                        sizes[2] = 360
                        sizes[1] = max(320, sum(sizes) - sizes[0] - sizes[2])
                    self.splitter.setSizes(sizes)

    def _update_responsive_chrome(self, width: int | None = None) -> None:
        """Keep the toolstrip intact at narrow desktop widths."""
        width = int(self.width() if width is None else width)
        compact = width < 1280
        annotated = getattr(self, "annotated_label", None)
        if annotated is not None:
            annotated.setVisible(False)
        style = Qt.ToolButtonIconOnly if compact else Qt.ToolButtonTextBesideIcon
        for button in getattr(self, "_toolbar_text_buttons", []):
            button.setToolButtonStyle(style)

    def _set_actions_enabled(self, enabled: bool) -> None:
        for widget in (
            self.btn_create,
            self.btn_apply,
            self.btn_delete_template,
            self.btn_edit_template,
            self.btn_batch,
            self.btn_confirm,
            self.btn_flip,
            self.btn_save_draft,
            self.btn_edit,
            self.btn_missing,
            self.btn_delete,
            self.tb_contour,
            self.tb_apply,
            self.tb_flip,
            self.tb_carry,
            self.tb_next_unlabeled,
            self.save_button,
            self.undo_button,
            self.redo_button,
        ):
            widget.setEnabled(enabled)

    def _undo_action(self) -> None:
        if self.search.hasFocus():
            self.search.undo()
            return
        if self.controller is None:
            return
        mode = self.controller.mode.value
        if mode == "contour":
            if self.controller.points:
                self.controller.pop_last_point()
            else:
                self.show_message("当前轮廓还没有加点；不会撤销上一条已确认标注")
        elif mode in ("endpoint_a", "endpoint_b", "template_ready"):
            if self.controller.has_draft_history:
                self.controller.undo_polygon_edit()
            else:
                self.show_message("当前轮廓没有可撤销的编辑；按 Esc 取消本次标注")
        elif mode in ("place", "transform"):
            self.controller.cancel()
            self.show_message("已取消本次放置；上一条已确认标注保持不变")
        else:
            self.controller.undo()
        self.update_history_buttons()

    def _redo_action(self) -> None:
        if self.search.hasFocus():
            self.search.redo()
            return
        if self.controller is None:
            return
        if self.controller.mode.value != "idle":
            self.show_message("请先回车确认或按 Esc 取消当前操作，再重做")
            return
        self.controller.redo()
        self.update_history_buttons()

    def update_history_buttons(self) -> None:
        if self.controller is None:
            return
        mode = self.controller.mode.value
        drawing = mode == "contour" and bool(self.controller.points)
        draft_edit = (
            mode in ("endpoint_a", "endpoint_b", "template_ready")
            and self.controller.has_draft_history
        )
        self.undo_button.setEnabled(self.controller.can_undo or drawing or draft_edit)
        self.redo_button.setEnabled(self.controller.can_redo)

    def step_image(self, delta: int) -> None:
        self._step_image(delta)

    def toggle_invert(self) -> None:
        self.tb_invert.setChecked(not self.tb_invert.isChecked())

    def toggle_overlay(self) -> None:
        self.tb_overlay.setChecked(not self.tb_overlay.isChecked())

    def toggle_crosshair(self) -> None:
        self.tb_crosshair.setChecked(not self.tb_crosshair.isChecked())

    def _set_label_mode(self, mode: str) -> None:
        if mode not in ("full", "compact", "off"):
            mode = "compact"
        self.label_mode = mode
        for key, action in getattr(self, "label_actions", {}).items():
            action.blockSignals(True)
            action.setChecked(key == mode)
            action.blockSignals(False)
        self.view.set_label_mode(mode)
        self.settings.setValue("label_mode", mode)
        self.show_message(
            {"full": "轮廓标签：完整读数", "compact": "轮廓标签：仅编号（选中椎体显示完整读数）", "off": "轮廓标签：隐藏"}[mode]
        )

    def _set_display_filter(self, mode: str) -> None:
        if mode not in ("all", "draft", "confirmed"):
            mode = "all"
        self.display_filter = mode
        for key, action in getattr(self, "filter_actions", {}).items():
            action.blockSignals(True)
            action.setChecked(key == mode)
            action.blockSignals(False)
        self.view.set_display_filter(mode)
        self.settings.setValue("display_filter", mode)
        self.show_message(
            {"all": "显示全部标注", "draft": "仅显示草稿标注", "confirmed": "仅显示已确认标注"}[mode]
        )
        if self.controller is not None:
            self.controller._push()

    def _set_only_selected(self, enabled: bool) -> None:
        self.only_selected = bool(enabled)
        self.view.set_only_selected(self.only_selected)
        if self.controller is not None:
            self.controller._push()

    def _set_compact_filmstrip(self, enabled: bool) -> None:
        self.compact_filmstrip = bool(enabled)
        if hasattr(self, "compact_film_action"):
            self.compact_film_action.blockSignals(True)
            self.compact_film_action.setChecked(self.compact_filmstrip)
            self.compact_film_action.blockSignals(False)
        self.filmstrip.set_compact(self.compact_filmstrip)
        self.settings.setValue("filmstrip_compact", "true" if self.compact_filmstrip else "false")
        self._position_toast()

    def _set_anterior_side(self, left: bool) -> None:
        self.anterior_side = "left" if left else "right"
        self.settings.setValue("anterior_side", self.anterior_side)
        self.show_message(
            f"前方已设为图像{'左侧' if left else '右侧'}；新模板生效，已有模板可用 F 调整"
        )

    def _set_onion(self, enabled: bool) -> None:
        self.onion_enabled = bool(enabled)
        self.settings.setValue("onion_enabled", self.onion_enabled)
        if self.controller is not None:
            update_onion = getattr(self.controller, "update_onion", None)
            if callable(update_onion):
                update_onion()
            else:
                # Compatibility with builds where the controller does not
                # expose update_onion yet: refresh only the onion contours
                # without touching undo history or the current selection.
                self._refresh_onion_only()
        self.show_message("洋葱皮已开启" if enabled else "洋葱皮已关闭")

    def _refresh_onion_only(self) -> None:
        controller = self.controller
        if controller is None:
            return
        controller.onion_contours = []
        if self.onion_enabled and (
            self.session is None or self.session.active_repeat is None
        ):
            previous = self.previous_frame()
            if previous is not None:
                controller.onion_contours = [
                    np.asarray(measurement.contour, dtype=float)
                    for measurement in previous.vertebrae.values()
                ]
        push = getattr(controller, "_push", None)
        if callable(push):
            push()

    def sign_for_angle(self, angle_deg: float) -> int:
        import math

        cosine = math.cos(math.radians(float(angle_deg)))
        if abs(cosine) < 0.08:
            return 1
        if self.anterior_side == "left":
            return 1 if cosine < 0 else -1
        return 1 if cosine > 0 else -1

    def _focus_search(self) -> None:
        self.search.setFocus(Qt.ShortcutFocusReason)
        self.search.selectAll()

    # ------------------------------------------------------------------
    # messaging
    # ------------------------------------------------------------------
    def show_hint(self, text: str) -> None:
        self.hint_label.setText(text)

    def show_message(self, text: str) -> None:
        self.hint_label.setText(text)
        self.statusBar().showMessage(text, 5000)
        if hasattr(self, "toast"):
            self.toast.show_message(text)

    def confirm(self, title: str, text: str) -> bool:
        answer = QMessageBox.question(
            self, title, text, QMessageBox.Yes | QMessageBox.No, QMessageBox.No
        )
        return answer == QMessageBox.Yes

    # ------------------------------------------------------------------
    # readout / mode
    # ------------------------------------------------------------------
    def update_mode(self, mode) -> None:
        mapping = {
            "idle": ("浏览", COLORS["muted"]),
            "contour": ("① 绘制椎体轮廓 · 任意多边形，点击加点", COLORS["cyan"]),
            "endpoint_a": ("② 拖顶点微调 · Alt+点击边插入 · 点击上终板起点", COLORS["orange"]),
            "endpoint_b": ("② 移动预览弧段 · 点击终点（Tab/X 切长短弧）", COLORS["orange"]),
            "template_ready": ("③ 回车保存模板 · F 反转 · Esc 取消", COLORS["pink"]),
            "place": ("放置模板 · 单击定位中心", COLORS["pink"]),
            "transform": ("调整模板 · 拖动 / R 旋转 / S 缩放 · 回车确认", COLORS["purple"]),
        }
        text, color = mapping.get(mode.value, ("浏览", COLORS["muted"]))
        if mode.value == self._mode_key:
            return
        self._mode_key = mode.value
        # Keep the idle "browse" hint out of the image canvas; the toolbar and
        # status bar already communicate the idle state. Active modes still
        # show a compact badge above the image.
        self.view.set_mode_badge(text, color, visible=mode.value != "idle")

    def update_readout(self, preview, measurement=None) -> None:
        if preview is not None:
            lam = preview.lam
            self.lambda_label.setText(f"×{lam:.4f}")
            self.lambda_percent.setText(f"{lam * 100:.1f}%")
            self.theta_label.setText(f"{preview.angle_deg:+.1f}°")
            self.area_label.setText(f"{preview.area_px2:.0f} px²")
            return
        if measurement is not None:
            lam = measurement.transform.lam if measurement.transform is not None else None
            self.lambda_label.setText(f"×{lam:.4f}" if lam else "—")
            self.lambda_percent.setText(f"{lam * 100:.1f}%" if lam else "")
            if measurement.direction_status != "measured":
                self.theta_label.setText("方向缺失")
            else:
                self.theta_label.setText(f"{measurement.angle_deg:+.1f}°")
            self.area_label.setText(f"{measurement.area_px2:.0f} px²")
            return
        self.lambda_label.setText("—")
        self.lambda_percent.setText("")
        self.theta_label.setText("—")
        self.area_label.setText("—")

    # ------------------------------------------------------------------
    # subject / images
    # ------------------------------------------------------------------
    def _busy(self) -> bool:
        if self.controller is not None and self.controller.mode.value != "idle":
            self.show_message("请先按回车确认或 Esc 取消当前操作")
            return True
        return False

    def open_subject(self, path, ask: bool = False) -> None:
        if self._busy():
            return
        if ask or path is None:
            start = self.settings.value("last_dir", str(Path.home()))
            chosen = QFileDialog.getExistingDirectory(self, "选择患者/对象文件夹", str(start))
            if not chosen:
                return
            path = chosen
        root = Path(path)
        series = scan_subject(root)
        if not series:
            QMessageBox.warning(self, "无法打开", f"该文件夹下没有找到图像序列：\n{root}")
            return
        try:
            session = Session(root)
        except OSError as exc:
            QMessageBox.critical(self, "无法打开", f"初始化标注存储失败：\n{exc}")
            return

        # Reset the previously opened subject before populating the new one.
        self.current_path = None
        self.current_series_name = None
        self._base_image = None
        self._gray_image = None
        self._status_cache.clear()
        self.view.clear_image()

        self.session = session
        self._apply_empty_chrome(False)
        self.controller.attach_session(session)
        self.settings.setValue("last_dir", str(root))
        self._remember_recent(root)

        fallback = bool(getattr(session.store, "fallback", False))
        load_errors = list(getattr(session.store, "load_errors", []) or [])
        storage_dir = session.storage_dir

        self.subject_label.setText(root.name)
        self.subject_label.setToolTip(str(root))
        if fallback:
            label_text = f"{root}  →  标注回退目录：{storage_dir}"
        else:
            label_text = str(root)
        self.path_label.setText(_elide(label_text, self.path_label, 260))
        tooltip = f"{root}\n标注目录：{storage_dir}"
        if fallback:
            tooltip += "\n注意：对象目录不可写，标注改存到本地应用数据目录"
            self.path_label.setStyleSheet(f"color:{COLORS['yellow']};")
        else:
            self.path_label.setStyleSheet("")
        if load_errors:
            tooltip += f"\n检测到 {len(load_errors)} 个损坏/无法读取的标注文件（已隔离）"
        self.path_label.setToolTip(tooltip)
        self.subject_count.setText(f"{sum(s.count for s in series)} 帧")
        self._populate_tree(series)
        self.refresh_tree_marks()
        self._apply_filter()
        self._update_breadcrumb()
        self.filmstrip.set_series("", [], None, set())
        self.filmstrip.setVisible(self.tb_film.isChecked())

        preferred = next((s for s in series if s.kind == "high_dose"), series[0])
        candidates = list(preferred.images) + [
            image
            for entry in series
            if entry is not preferred
            for image in entry.images
        ]
        opened = False
        last_error = ""
        for image in candidates:
            if self.open_image(image):
                opened = True
                break
            last_error = image.name
        if not opened:
            self.current_path = None
            self.current_series_name = None
            self._base_image = None
            self._gray_image = None
            self.view.clear_image()
            self.filmstrip.set_series("", [], None, set())
            self._update_nav()
            self._update_tree_selection()
            self._update_breadcrumb()
            self.show_message(
                f"无法读取任何图像：{root}（最后尝试 {last_error}）"
            )
            return

        self.update_repeat_badge()
        notes = []
        if fallback:
            notes.append(f"注意：对象目录不可写，标注改存于 {storage_dir}")
        if load_errors:
            notes.append(
                f"检测到 {len(load_errors)} 个损坏/无法读取的标注文件（已隔离）"
            )
        if fallback:
            message = f"已打开 {root.name} · 标注保存于 {storage_dir}"
        else:
            message = f"已打开 {root.name} · 标注保存于 .anno"
        if notes:
            message = message + "；" + "；".join(notes)
        self.show_message(message)

    def _populate_tree(self, series) -> None:
        self.tree.clear()
        self._image_items = {}
        self._images = []
        self._series_entries = []
        for entry in series:
            top = QTreeWidgetItem([entry.name])
            font = top.font(0)
            font.setBold(True)
            top.setFont(0, font)
            top.setForeground(0, QColor(COLORS["accent_hover"]))
            top.setData(0, Qt.UserRole, None)
            top.setToolTip(0, str(entry.path))
            self.tree.addTopLevelItem(top)
            images = []
            for image in entry.images:
                item = QTreeWidgetItem([image.stem])
                item.setData(0, Qt.UserRole, str(image))
                item.setToolTip(0, image.name)
                item.setIcon(0, dot_icon(COLORS["border"]))
                top.addChild(item)
                self._image_items[image] = item
                self._images.append(image)
                images.append(image)
            top.setExpanded(True)
            self._series_entries.append(
                {"series": entry, "item": top, "images": images}
            )
        self._update_series_counts()

    def _on_tree_clicked(self, item: QTreeWidgetItem, column: int) -> None:
        data = item.data(0, Qt.UserRole)
        if data:
            self.open_image(Path(str(data)))

    def create_branch_from_selection(self) -> None:
        if self.session is None or self.current_path is None:
            self.show_message("请先打开一个序列")
            return
        entry = self._entry_for(self.current_path)
        if entry is None:
            return
        selected = self.filmstrip.selected_images()
        if len(selected) < 2:
            self.show_message("请先点第一张，再 Shift+点最后一张，然后点“建分支”")
            return
        images = entry["images"]
        indices = [images.index(path) for path in selected if path in images]
        if not indices:
            return
        start = images[min(indices)]
        end = images[max(indices)]
        dialog = BranchDialog(
            entry["series"].name,
            images,
            start=start.stem,
            end=end.stem,
            parent=self,
        )
        if dialog.exec() != QDialog.Accepted:
            return
        branch = dialog.value()
        branch = self._normalize_branch(branch, images)
        meta = self.session.series_meta_for(entry["series"].name)
        previous_branches = list(meta.branches)
        meta.branches.append(branch)
        if not self._persist_branch_meta(meta):
            meta.branches[:] = previous_branches
            self._update_filmstrip()
            return
        self.filmstrip.leave_branch_mode()
        self.show_message(
            f"已建分支：{branch.label} {branch.start}–{branch.end}"
        )

    def jump_to_branch(self, branch) -> None:
        entries = []
        if self.current_path is not None:
            current_entry = self._entry_for(self.current_path)
            if current_entry is not None:
                entries.append(current_entry)
        entries.extend(
            entry
            for entry in self._series_entries
            if all(entry is not existing for existing in entries)
        )
        for entry in entries:
            for image in entry["images"]:
                if image.stem == branch.start:
                    self.open_image(image)
                    return
        self.show_message(f"找不到分支起点：{branch.start}")

    def edit_branch(self, branch) -> None:
        if self.session is None or self.current_path is None:
            return
        entry = self._entry_for(self.current_path)
        if entry is None:
            return
        meta = self.session.series_meta_for(entry["series"].name)
        if branch not in meta.branches:
            return
        index = meta.branches.index(branch)
        dialog = BranchDialog(
            entry["series"].name,
            entry["images"],
            branch=branch,
            parent=self,
        )
        if dialog.exec() != QDialog.Accepted:
            return
        previous_branches = list(meta.branches)
        if dialog.delete_requested:
            meta.branches.pop(index)
            message = f"已删除分支：{branch.label}"
        else:
            meta.branches[index] = self._normalize_branch(dialog.value(), entry["images"])
            message = (
                f"已更新分支：{meta.branches[index].label} "
                f"{meta.branches[index].start}–{meta.branches[index].end}"
            )
        if not self._persist_branch_meta(meta):
            meta.branches[:] = previous_branches
            self._update_filmstrip()
            return
        self.show_message(message)

    def _normalize_branch(self, branch, images):
        order = {path.stem: index for index, path in enumerate(images)}
        start = order.get(branch.start)
        end = order.get(branch.end)
        if start is not None and end is not None and end < start:
            branch.start, branch.end = branch.end, branch.start
        return branch

    def _persist_branch_meta(self, meta) -> bool:
        try:
            self.session.save_series_meta(meta)
        except OSError as exc:
            self.show_message(f"分支保存失败：{exc}")
            return False
        self._update_filmstrip()
        return True

    def check_suspicious(self) -> None:
        if self.session is None:
            self.show_message("请先打开对象")
            return
        issues = scan_subject_qc(self.session.root)
        dialog = QCDialog(issues, self)
        if dialog.exec() != QDialog.Accepted:
            return
        issue = dialog.selected_issue()
        if issue is None:
            self.show_message("请选择一行可疑记录")
            return
        for entry in self._series_entries:
            if entry["series"].name != issue.series:
                continue
            for image in entry["images"]:
                if image.name == issue.frame:
                    self.open_image(image)
                    return
        self.show_message(f"找不到帧：{issue.series} / {issue.frame}")

    def open_image(self, path: Path) -> bool:
        if self.session is None:
            return False
        if self._busy():
            return False
        if self.session.active_repeat is not None:
            self.show_message("盲标模式下不能切换帧，请先退出盲标")
            return False
        path = Path(path)
        reader = QImageReader(str(path))
        reader.setAutoTransform(True)
        image = reader.read()
        if image.isNull():
            self.show_message(f"无法读取图像：{path.name}（{reader.errorString()}）")
            return False
        self.current_path = path
        self.current_series_name = path.parent.name if path.parent != self.session.root else "images"
        self._base_image = image.convertToFormat(QImage.Format_RGB32)
        self._gray_image = None
        self.view.set_image(self._display_image())
        frame = self.session.open_image(
            path, self._base_image.width(), self._base_image.height()
        )
        self.controller.refresh()
        self._update_nav()
        self._update_tree_selection()
        self._update_breadcrumb()
        self._update_filmstrip()
        self.setWindowTitle(
            f"LumbarLabel — {self.session.subject_name} / {self.current_series_name} / {path.name}"
        )
        self.title_bar.set_context(
            f"{self.session.subject_name} / {self.current_series_name} / {path.name}"
        )
        if frame.width and (
            frame.width != self._base_image.width() or frame.height != self._base_image.height()
        ):
            self.show_message(
                f"注意：该帧标注尺寸 {frame.width}×{frame.height} 与图像 "
                f"{self._base_image.width()}×{self._base_image.height()} 不一致"
            )
        else:
            self.show_hint("就绪：C 创建模板 · T 应用模板 · 1–6 选椎体")
        self.view.setFocus(Qt.OtherFocusReason)
        self._position_toast()
        return True

    def reload_current_frame(self) -> bool:
        if self.session is None or self.current_path is None:
            self.show_message("请先打开对象和图像帧")
            return False
        if self.controller is None:
            return False
        if self.controller.mode.value != "idle":
            self.show_message("请先完成或取消当前操作，再重新载入")
            return False
        path = self.current_path
        width = height = 0
        if self._base_image is not None and not self._base_image.isNull():
            width = self._base_image.width()
            height = self._base_image.height()
        else:
            reader = QImageReader(str(path))
            reader.setAutoTransform(True)
            size = reader.size()
            if size.isValid():
                width, height = size.width(), size.height()
            else:
                image = reader.read()
                if not image.isNull():
                    width, height = image.width(), image.height()
        if width <= 0 or height <= 0:
            self.show_message(f"无法读取图像尺寸：{path.name}")
            return False
        if self.session.active_repeat is not None:
            self.session.open_repeat(
                path, self.session.active_repeat, width, height
            )
        else:
            self.session.open_image(path, width, height)
        self.controller.refresh()
        self._update_nav()
        self._update_breadcrumb()
        self._update_tree_selection()
        self.refresh_tree_marks()
        self._update_filmstrip()
        self.update_repeat_badge()
        self.show_message("已从磁盘重新载入当前帧（含外部 AI 草稿）")
        return True

    def _display_image(self) -> QImage:
        if self._base_image is None:
            return QImage()
        if not self._inverted:
            return self._base_image
        inverted = QImage(self._base_image)
        inverted.invertPixels(QImage.InvertRgb)
        return inverted

    def image_gray(self):
        if self._base_image is None:
            return None
        if self._gray_image is not None:
            return self._gray_image
        image = self._base_image.convertToFormat(QImage.Format_Grayscale8)
        width, height = image.width(), image.height()
        if width <= 0 or height <= 0:
            return None
        data = np.frombuffer(image.bits(), dtype=np.uint8)
        rows = data.reshape((height, image.bytesPerLine()))
        self._gray_image = np.ascontiguousarray(rows[:, :width])
        return self._gray_image

    def _apply_invert(self, checked: bool) -> None:
        self._inverted = bool(checked)
        if self._base_image is not None:
            self.view.replace_image(self._display_image())

    def _apply_overlay_visibility(self, checked: bool) -> None:
        self.view.overlay.state.show_measurements = bool(checked)
        self.view.overlay.update()
        if self.session is None:
            return
        count = len(self.session.frame.vertebrae) + len(self.session.frame.missing)
        if not checked:
            self.show_message("已隐藏标注；按 H 或再点“显示”恢复显示")
        elif count:
            self.show_message(f"已显示当前帧标注（{count} 项）")
        else:
            self.show_message("当前帧还没有标注：按 C 画轮廓，或按 T 应用模板")

    def _apply_crosshair(self, checked: bool) -> None:
        self.view.set_crosshair(bool(checked))
        self.settings.setValue("crosshair", "true" if checked else "false")

    def _toggle_filmstrip(self, checked: bool) -> None:
        self.filmstrip.setVisible(bool(checked))
        self.settings.setValue("filmstrip", "true" if checked else "false")
        self._position_toast()

    def _update_tree_selection(self) -> None:
        if self.current_path is None:
            return
        item = self._image_items.get(self.current_path)
        if item is not None:
            self.tree.setCurrentItem(item)
            self.tree.scrollToItem(item, QAbstractItemView.PositionAtCenter)

    def _nav_images(self) -> list[Path]:
        if self.current_path is not None:
            entry = self._entry_for(self.current_path)
            if entry is not None:
                return entry["images"]
        return self._images

    def previous_frame(self):
        """The previous frame of the current series, if any."""
        if self.session is None or self.current_path is None:
            return None
        images = self._nav_images()
        try:
            index = images.index(self.current_path)
        except ValueError:
            return None
        if index <= 0:
            return None
        try:
            return self.session.store.load_frame(images[index - 1], 0, 0)
        except OSError:
            return None

    def previous_frame_measurement(self, vertebra: str):
        """The same vertebra's measurement on the previous frame of this series."""
        frame = self.previous_frame()
        return frame.vertebrae.get(vertebra) if frame is not None else None

    def upcoming_images(self, count: int) -> list[Path]:
        if self.current_path is None:
            return []
        images = self._nav_images()
        try:
            index = images.index(self.current_path)
        except ValueError:
            return []
        return images[index + 1:index + 1 + max(0, int(count))]

    def _step_image(self, delta: int) -> None:
        images = self._nav_images()
        if not images or self.current_path is None:
            return
        try:
            index = images.index(self.current_path)
        except ValueError:
            index = 0
        index = max(0, min(len(images) - 1, index + delta))
        self.open_image(images[index])

    def goto_next_unannotated(self) -> None:
        if self.session is None:
            return
        images = self._nav_images()
        if not images:
            return
        try:
            start = images.index(self.current_path) if self.current_path else -1
        except ValueError:
            start = -1
        for offset in range(1, len(images) + 1):
            path = images[(start + offset) % len(images)]
            if path == self.current_path:
                continue
            if self._frame_status(path) != "confirmed":
                self.open_image(path)
                self.show_message(f"已跳到未完成帧：{path.name}")
                return
        self.show_message("当前序列没有其他未完成帧")

    def _update_nav(self) -> None:
        images = self._nav_images()
        self.tb_next_unlabeled.setEnabled(bool(images))
        if not images or self.current_path is None:
            self.tb_prev.setEnabled(False)
            self.tb_next.setEnabled(False)
            self.frame_label.setText("— / —")
            return
        try:
            index = images.index(self.current_path)
        except ValueError:
            index = 0
        self.tb_prev.setEnabled(index > 0)
        self.tb_next.setEnabled(index < len(images) - 1)
        self.frame_label.setText(f"{index + 1} / {len(images)}")

    def _set_lambda_dialog(self) -> None:
        if self.controller is None or self.controller.transform is None:
            self.show_message("先应用模板或进入调整模式，再设置 λ")
            return
        if self.controller.mode.value not in ("place", "transform"):
            self.show_message("先应用模板或进入调整模式，再设置 λ")
            return
        current = float(self.controller.transform.lam)
        value, ok = QInputDialog.getDouble(
            self, "设置缩放", "线性缩放 λ（0.15–8.0）：", current, 0.15, 8.0, 3
        )
        if ok:
            self.controller.set_lambda(value)

    def _save_now(self) -> None:
        if self.session is None:
            return
        if self.controller.mode.value == "template_ready":
            self.controller.save_draft()
            return
        if self.controller.mode.value != "idle":
            self.show_message("当前操作尚未确认，请按回车确认或 Esc 取消")
            return
        try:
            self.session.save_frame()
        except OSError as exc:
            self.show_message(f"保存失败：{exc}")
            return
        self.refresh_tree_marks()
        self.show_message("当前帧已保存")

    # ------------------------------------------------------------------
    # left panel / filmstrip bookkeeping
    # ------------------------------------------------------------------
    def _frame_status(self, path: Path) -> str:
        if self.session is None:
            return "none"
        annotation = self.session.store.frame_path(path)
        try:
            stat = annotation.stat()
            key: tuple = (stat.st_mtime_ns, stat.st_size)
        except OSError:
            key = ("missing",)
        cached = self._status_cache.get(path)
        if cached is not None and cached[0] == key:
            return cached[1]
        status = self.session.store.frame_status(path)
        self._status_cache[path] = (key, status)
        return status

    def _status_maps(self, images) -> tuple[set[str], set[str], set[str]]:
        confirmed: set[str] = set()
        drafts: set[str] = set()
        partial: set[str] = set()
        if self.session is None:
            return confirmed, drafts, partial
        for path in images:
            status = self._frame_status(path)
            if status == "confirmed":
                confirmed.add(path.stem)
            elif status == "draft":
                drafts.add(path.stem)
            elif status == "partial":
                partial.add(path.stem)
        return confirmed, drafts, partial

    def refresh_tree_marks(self) -> None:
        if self.session is None:
            return
        for path, item in self._image_items.items():
            status = self._frame_status(path)
            color = {
                "confirmed": COLORS["green"],
                "draft": COLORS["yellow"],
                "partial": COLORS["orange"],
            }.get(status, COLORS["border"])
            label = {
                "confirmed": "已确认（6/6）",
                "draft": "草稿（待确认）",
                "partial": "未标注完毕（部分椎体）",
            }.get(status, "未标注")
            item.setIcon(0, dot_icon(color))
            item.setToolTip(0, f"{path.name}\n{label}")
        self._update_series_counts()
        self._update_filmstrip()

    def _update_series_counts(self) -> None:
        if self.session is None:
            return
        for entry in self._series_entries:
            images = entry["images"]
            confirmed, drafts, partial = self._status_maps(images)
            suffix = ""
            if partial:
                suffix += f" · {len(partial)}部分"
            if drafts:
                suffix += f" · {len(drafts)}草"
            entry["item"].setText(
                0, f"{entry['series'].name}   {len(confirmed)}/{len(images)}{suffix}"
            )
        self._update_progress()

    def _update_filmstrip(self) -> None:
        if self.session is None or self.current_path is None:
            return
        entry = self._entry_for(self.current_path)
        if entry is None:
            return
        images = entry["images"]
        confirmed, drafts, partial = self._status_maps(images)
        meta = self.session.series_meta_for(entry["series"].name)
        self.filmstrip.set_series(
            entry["series"].name,
            images,
            self.current_path,
            confirmed,
            drafts,
            partial,
            meta.branches,
        )

    def _entry_for(self, path: Path):
        for entry in self._series_entries:
            if path in entry["images"]:
                return entry
        return None

    def _update_progress(self) -> None:
        if self.session is None:
            return
        images = self._nav_images()
        total = len(images)
        confirmed, drafts, partial = self._status_maps(images)
        text = f"已确认 {len(confirmed)} / {total}"
        if partial:
            text += f" · 部分 {len(partial)}"
        if drafts:
            text += f" · 草稿 {len(drafts)}"
        self.annotated_label.setText(text)
        self.progress_label.setText(text)

    def _apply_filter(self, *args) -> None:
        if self.session is None:
            return
        query = self.search.text().strip().lower()
        only_unannotated = self.only_unannotated.isChecked()
        for entry in self._series_entries:
            any_visible = False
            for image in entry["images"]:
                item = self._image_items.get(image)
                if item is None:
                    continue
                annotated = self._frame_status(image) == "confirmed"
                match = not query or query in image.name.lower()
                hidden = (not match) or (only_unannotated and annotated)
                item.setHidden(hidden)
                any_visible = any_visible or not hidden
            entry["item"].setHidden(not any_visible)
            if any_visible:
                entry["item"].setExpanded(True)

    # ------------------------------------------------------------------
    # panels
    # ------------------------------------------------------------------
    def _on_template_variant_changed(self, index: int) -> None:
        if self.session is None or self.controller is None or index < 0:
            return
        source = self.template_variant_combo.itemData(index)
        if source:
            self.controller.select_template(str(source))

    def refresh_panels(self) -> None:
        if self.session is None or self.controller is None:
            return
        vertebra = self.controller.vertebra
        self.vertebra_chip.setText(vertebra)
        self.vertebra_selector.set_state(self.session.templates, vertebra)
        self.btn_create.setEnabled(True)
        self.tb_contour.setEnabled(True)
        self.save_button.setEnabled(True)

        draft = self.controller.draft if self.controller.mode.value == "template_ready" else None
        template = draft or self.session.template(vertebra)
        variants = self.session.template_variants_for(vertebra)
        self.template_variant_combo.blockSignals(True)
        self.template_variant_combo.clear()
        for variant in variants:
            label = f"{Path(variant.source_image).name} · v{variant.version}"
            self.template_variant_combo.addItem(label, variant.source_image)
        if template is not None and not draft:
            for index in range(self.template_variant_combo.count()):
                if self.template_variant_combo.itemData(index) == template.source_image:
                    self.template_variant_combo.setCurrentIndex(index)
                    break
        self.template_variant_combo.blockSignals(False)
        self.template_variant_combo.setVisible(bool(variants))
        self.template_variant_combo.setEnabled(
            len(variants) > 1 and self.controller.mode.value == "idle"
        )
        self.template_preview.set_template(template, draft=draft is not None)
        if template is None:
            self.metric_version.setText("—")
            self.metric_angle.setText("—")
            self.metric_area.setText("—")
            self.metric_size.setText("—")
        else:
            self.metric_version.setText(f"v{template.version}")
            self.metric_angle.setText(f"{template.endplate.angle_deg:+.1f}°")
            self.metric_area.setText(f"{template.area_px2:.0f} px²")
            self.metric_size.setText(f"{template.linear_size_px:.1f} px")

        self.measurement_tree.blockSignals(True)
        self.measurement_tree.clear()
        frame = self.session.frame
        reason_labels = {value: label for label, value in REASONS}
        count = 0
        missing_count = 0
        draft_count = 0
        ai_draft_count = 0
        for level in VERTEBRAE:
            measurement = frame.vertebrae.get(level)
            if measurement is not None:
                count += 1
                is_draft = measurement.review_state != "confirmed"
                is_ai = str(measurement.source).lower().startswith("llm")
                if is_draft:
                    draft_count += 1
                if is_ai and is_draft:
                    ai_draft_count += 1
                lam = measurement.transform.lam if measurement.transform is not None else 1.0
                direction_missing = measurement.direction_status != "measured"
                angle_text = "方向缺失" if direction_missing else f"{measurement.angle_deg:+.1f}°"
                display_level = f"{level}·AI" if is_ai else level
                tpl_version = int(measurement.template_version)
                tpl_source = measurement.template_source or ""
                item = QTreeWidgetItem(
                    [display_level, angle_text, f"×{lam:.3f}", f"v{tpl_version}"]
                )
                item.setData(0, Qt.UserRole, level)
                item.setTextAlignment(1, Qt.AlignCenter)
                item.setTextAlignment(2, Qt.AlignCenter)
                item.setTextAlignment(3, Qt.AlignCenter)
                active_tpl = self.session.template(level)
                active_differs = bool(
                    active_tpl is not None
                    and (
                        int(active_tpl.version) != tpl_version
                        or active_tpl.source_image != tpl_source
                    )
                )
                state_label = "已确认" if not is_draft else ("AI草稿" if is_ai else "草稿")
                tpl_tip = (
                    f"测量模板：v{tpl_version} · {Path(tpl_source).name if tpl_source else '未知来源'}"
                    f" · {state_label}"
                )
                if active_tpl is not None:
                    tpl_tip += (
                        f"\n活动模板：v{active_tpl.version} · "
                        f"{Path(active_tpl.source_image).name}"
                    )
                if active_differs:
                    tpl_tip += "\n注意：测量模板与活动模板不一致"
                    item.setForeground(3, QColor(COLORS["orange"]))
                    item.setText(3, f"v{tpl_version}≠")
                item.setToolTip(3, tpl_tip)
                if is_draft:
                    if is_ai:
                        item.setToolTip(0, "AI 草稿（由 MCP/LLM 生成，待人工确认）")
                    else:
                        item.setToolTip(0, "草稿：批量生成或尚未确认")
                    item.setForeground(0, QColor(COLORS["yellow"]))
                elif is_ai:
                    item.setToolTip(0, "AI 标注（由 MCP/LLM 生成，已确认）")
                if direction_missing:
                    reason = reason_labels.get(measurement.missing_reason or "", "方向缺失")
                    item.setToolTip(1, measurement.missing_note or reason)
                    item.setForeground(1, QColor(COLORS["muted"]))
                if level == self.controller.selected:
                    item.setForeground(0, QColor(COLORS["yellow"]))
                self.measurement_tree.addTopLevelItem(item)
                continue
            record = frame.missing.get(level)
            if record is not None:
                missing_count += 1
                missing_draft = record.review_state != "confirmed"
                missing_ai = str(record.source).lower().startswith("llm")
                if missing_draft:
                    draft_count += 1
                if missing_ai and missing_draft:
                    ai_draft_count += 1
                reason = reason_labels.get(record.reason, record.reason)
                display_level = f"{level}·AI" if missing_ai else level
                item = QTreeWidgetItem([display_level, "缺失", reason, ""])
                item.setData(0, Qt.UserRole, level)
                item.setData(1, Qt.UserRole, "missing")
                if missing_draft:
                    if missing_ai:
                        item.setToolTip(0, "AI 缺失草稿（由 MCP/LLM 生成，待人工确认）")
                    else:
                        item.setToolTip(0, "缺失草稿（待确认）")
                elif missing_ai:
                    item.setToolTip(0, "AI 缺失记录（已确认）")
                item.setToolTip(1, record.note or reason)
                for column in range(4):
                    item.setForeground(column, QColor(COLORS["muted"]))
                if missing_draft:
                    item.setForeground(0, QColor(COLORS["yellow"]))
                if level == self.controller.selected:
                    item.setForeground(0, QColor(COLORS["yellow"]))
                self.measurement_tree.addTopLevelItem(item)
        self.measurement_tree.blockSignals(False)
        recorded = count + missing_count
        chip_parts = [f"{recorded}/{len(VERTEBRAE)} 椎体"]
        if draft_count:
            chip_parts.append(f"{draft_count} 草稿")
        if ai_draft_count:
            chip_parts.append(f"{ai_draft_count} AI草稿")
        if missing_count:
            chip_parts.append(f"{missing_count} 缺失")
        self.measurement_chip.setText(" · ".join(chip_parts))
        unrecorded = [
            level
            for level in VERTEBRAE
            if level not in frame.vertebrae and level not in frame.missing
        ]
        chip_tooltip = (
            f"本帧已记录 {recorded}/{len(VERTEBRAE)} 个椎体（测量或缺失）；"
            f"未记录：{'、'.join(unrecorded) if unrecorded else '无'}"
        )
        if ai_draft_count:
            chip_tooltip += (
                f"\n{ai_draft_count} AI草稿：由 MCP/LLM 生成，待人工确认"
            )
        self.measurement_chip.setToolTip(chip_tooltip)
        if unrecorded:
            self.frame_summary.setText(f"未记录：{'、'.join(unrecorded)}")
            self.frame_summary.setStyleSheet(f"color:{COLORS['orange']}; font-size:11px;")
        else:
            self.frame_summary.setText("本帧 6/6 椎体已记录")
            self.frame_summary.setStyleSheet(f"color:{COLORS['green']}; font-size:11px;")

        has_template = self.session.template(vertebra) is not None
        selected_measurement = frame.vertebrae.get(self.controller.selected)
        selected_missing = frame.missing.get(self.controller.selected)
        if selected_measurement is not None:
            level = selected_measurement.vertebra
            tpl_ver = int(selected_measurement.template_version)
            tpl_src = selected_measurement.template_source or ""
            is_draft = selected_measurement.review_state != "confirmed"
            is_ai = str(selected_measurement.source).lower().startswith("llm")
            state = "已确认" if not is_draft else ("AI草稿" if is_ai else "草稿")
            active_tpl = self.session.template(level)
            mismatch = bool(
                active_tpl is not None
                and (
                    int(active_tpl.version) != tpl_ver
                    or active_tpl.source_image != tpl_src
                )
            )
            text = (
                f"{level} 测量模板：v{tpl_ver} · "
                f"{Path(tpl_src).name if tpl_src else '未知来源'} · {state}"
            )
            if mismatch and active_tpl is not None:
                text += f"（活动模板 v{active_tpl.version} 不同）"
                self.measurement_template_label.setStyleSheet(
                    f"color:{COLORS['orange']}; font-size:11px;"
                )
            else:
                self.measurement_template_label.setStyleSheet(
                    f"color:{COLORS['muted']}; font-size:11px;"
                )
            self.measurement_template_label.setText(text)
        elif selected_missing is not None:
            state = "已确认" if selected_missing.review_state == "confirmed" else "草稿"
            self.measurement_template_label.setText(
                f"{selected_missing.vertebra} 缺失记录：{selected_missing.reason} · {state}"
            )
            self.measurement_template_label.setStyleSheet(
                f"color:{COLORS['muted']}; font-size:11px;"
            )
        else:
            self.measurement_template_label.setText(
                "选中椎体无测量；上方卡片显示当前活动模板"
            )
            self.measurement_template_label.setStyleSheet(
                f"color:{COLORS['faint']}; font-size:11px;"
            )
        has_measurement = selected_measurement is not None
        has_draft = (
            (has_measurement and selected_measurement.review_state != "confirmed")
            or (
                selected_missing is not None
                and selected_missing.review_state != "confirmed"
            )
        )
        has_selection = has_measurement or selected_missing is not None
        self.btn_apply.setEnabled(has_template)
        self.btn_batch.setEnabled(
            has_template
            and self.controller.mode.value == "idle"
            and self.session.active_repeat is None
        )
        self.btn_batch.setVisible(has_template)
        self.btn_delete_template.setEnabled(has_template)
        self.btn_delete_template.setVisible(has_template)
        self.btn_edit_template.setEnabled(has_template)
        self.btn_edit_template.setVisible(has_template)
        self.btn_save_draft.setEnabled(self.controller.mode.value == "template_ready")
        self.btn_flip.setEnabled(
            self.controller.mode.value in ("template_ready", "place", "transform")
            or has_measurement
        )
        self.btn_edit.setEnabled(has_measurement)
        self.btn_confirm.setEnabled(has_draft)
        show_accept_ai = (
            ai_draft_count > 0 and self.controller.mode.value == "idle"
        )
        self.btn_accept_ai.setVisible(show_accept_ai)
        self.btn_accept_ai.setEnabled(show_accept_ai)
        self.btn_missing.setEnabled(self.controller.mode.value == "idle")
        self.btn_delete.setEnabled(has_selection)
        self.tb_apply.setEnabled(has_template)
        self.tb_flip.setEnabled(
            self.controller.mode.value in ("template_ready", "place", "transform")
            or has_measurement
        )
        self.tb_carry.setEnabled(
            self.controller.mode.value == "idle"
            and self.session.active_repeat is None
        )
        self._update_progress()
        self.update_history_buttons()

    def _on_vertebra_selected(self, vertebra: str) -> None:
        self.controller.set_vertebra(vertebra)
        self.view.setFocus(Qt.OtherFocusReason)

    def _on_measurement_clicked(self, item: QTreeWidgetItem, column: int) -> None:
        vertebra = item.data(0, Qt.UserRole)
        if vertebra:
            self.controller.select_measurement(str(vertebra))
        self.view.setFocus(Qt.OtherFocusReason)

    def _on_measurement_double_clicked(self, item: QTreeWidgetItem, column: int) -> None:
        vertebra = item.data(0, Qt.UserRole)
        if vertebra:
            self.controller.select_measurement(str(vertebra))
            self.controller.edit_selected()

    def start_repeat_dialog(self) -> None:
        if self.session is None or self.session.image_path is None:
            self.show_message("请先打开一帧")
            return
        if self.session.active_repeat is not None:
            self.show_message("已经在盲标模式，请先退出")
            return
        ids = self.session.repeat_ids()
        suggested = "R2"
        index = 2
        while suggested in ids:
            index += 1
            suggested = f"R{index}"
        text, ok = QInputDialog.getText(
            self,
            "盲标副本",
            "副本 ID（如 R2；同一帧可建多个）：",
            QLineEdit.Normal,
            suggested,
        )
        repeat_id = text.strip() if ok else ""
        if not repeat_id:
            return
        if repeat_id in ids:
            if not self.confirm("进入盲标", f"{repeat_id} 已存在，进入继续编辑？"):
                return
        self.controller.start_repeat(repeat_id)

    def repeat_aggregate_dialog(self) -> None:
        if self.session is None:
            self.show_message("请先打开对象")
            return
        result = aggregate_repeatability(self.session.root)
        if not result["summary"]["frames"]:
            self.show_message("还没有盲标副本可汇总")
            return
        dialog = RepeatAggregateDialog(result, self)
        dialog.exec()

    def compare_repeat_dialog(self) -> None:
        if self.session is None or self.session.image_path is None:
            self.show_message("请先打开一帧")
            return
        ids = self.session.repeat_ids()
        if not ids:
            self.show_message("当前帧还没有盲标副本")
            return
        target = ids[-1]
        if len(ids) > 1:
            target, ok = QInputDialog.getItem(
                self, "对比盲标", "选择副本：", ids, len(ids) - 1, False
            )
            if not ok:
                return
        result = self.controller.compare_repeat(target)
        if result is None:
            return
        dialog = RepeatCompareDialog(
            f"{self.session.image_path.name} · 原始 vs 盲标 {target}",
            result,
            parent=self,
        )
        dialog.exec()

    def exit_repeat(self) -> None:
        if self.session is None or self.session.active_repeat is None:
            self.show_message("当前不在盲标模式")
            return
        self.controller.exit_repeat()

    def update_repeat_badge(self) -> None:
        active = self.session.active_repeat if self.session is not None else None
        self.repeat_badge.setVisible(active is not None)
        if active:
            self.repeat_badge.setText(f"盲标 {active}")
            self.repeat_badge.setStyleSheet(
                f"color:{COLORS['yellow']}; border-color:{COLORS['yellow']};"
            )
            self.repeat_button.setText(f"盲标 {active}")
        else:
            self.repeat_button.setText("盲标")

    def batch_apply_current(self) -> None:
        if self.session is None or self.controller is None:
            return
        if self.session.active_repeat is not None:
            self.show_message("盲标模式下不能批量应用，请先退出盲标")
            return
        if self.controller.mode.value != "idle":
            self.show_message("请先完成或取消当前操作，再做批量应用")
            return
        vertebra = self.controller.vertebra
        if self.session.template(vertebra) is None:
            self.show_message(f"{vertebra} 还没有模板")
            return
        entry = self._entry_for(self.current_path) if self.current_path is not None else None
        if entry is not None and entry["series"].kind == "high_dose":
            if not self.confirm(
                "批量应用",
                "当前是高剂量参考序列，批量草稿通常会写在参考帧上。\n"
                "建议在 low_dose 序列执行批量；仍要继续？",
            ):
                return
        dialog = BatchApplyDialog(vertebra, parent=self)
        if dialog.exec() != QDialog.Accepted:
            return
        self.controller.batch_apply(vertebra, dialog.value())

    def mark_missing(self) -> None:
        if self.session is None or self.controller is None:
            return
        if self.controller.mode.value != "idle":
            self.show_message("请先完成或取消当前操作，再标记缺失")
            return
        vertebra = self.controller.vertebra
        measurement = self.session.measurement(vertebra)
        record = self.session.missing_record(vertebra)
        dialog = MissingDialog(
            vertebra,
            record,
            measurement=measurement,
            parent=self,
        )
        if dialog.exec() != QDialog.Accepted:
            return
        if dialog.clear_requested:
            if record is not None:
                self.controller.clear_missing(vertebra)
            else:
                self.controller.clear_visibility(vertebra)
            return
        self.controller.apply_visibility(dialog.value())

    def export_subject(self, fmt: str, out_dir) -> dict:
        if self.session is None:
            return {}
        if self.session.active_repeat is not None:
            self.show_message("盲标模式下不导出，请先退出盲标")
            return {}
        out = Path(out_dir)
        if fmt == "csv":
            path, rows = export_csv(self.session.root, out)
            return {"csv": str(path), "rows": rows}
        if fmt == "labelme":
            path, images = export_labelme(self.session.root, out)
            return {"labelme": str(path), "images": images}
        if fmt == "branches":
            branch_path, u_path, count = export_branch_csv(self.session.root, out)
            return {
                "branches": str(branch_path),
                "branch_u": str(u_path),
                "branch_rows": count,
            }
        result = export_all(self.session.root, out)
        return result

    def _export_dialog(self, fmt: str) -> None:
        if self.session is None:
            self.show_message("请先打开一个对象")
            return
        if self.session.active_repeat is not None:
            self.show_message("盲标模式下不导出，请先退出盲标")
            return
        default = self._last_export_dir or str(
            self.session.root.parent / f"{self.session.root.name}_export"
        )
        chosen = QFileDialog.getExistingDirectory(self, "选择导出目录", default)
        if not chosen:
            return
        self._last_export_dir = chosen
        self.settings.setValue("export_dir", chosen)
        try:
            result = self.export_subject(fmt, chosen)
        except OSError as exc:
            self.show_message(f"导出失败：{exc}")
            return
        if fmt == "csv":
            self.show_message(f"已导出 CSV：{result['rows']} 行 → {result['csv']}")
        elif fmt == "labelme":
            self.show_message(f"已导出 LabelMe：{result['images']} 张 → {result['labelme']}")
        elif fmt == "branches":
            self.show_message(
                f"已导出动作分支：{result['branch_rows']} 条 → {result['branches']}"
            )
        else:
            self.show_message(
                f"已导出 CSV {result['csv_rows']} 行 + LabelMe {result['labelme_images']} 张"
                f" + 分支 {result.get('branch_rows', 0)} 条"
            )

    def _open_export_dir(self) -> None:
        import os

        if not self._last_export_dir:
            self.show_message("还没有导出目录")
            return
        target = Path(self._last_export_dir)
        if not target.exists():
            self.show_message(f"导出目录不存在：{target}")
            return
        os.startfile(str(target))  # noqa: S606 - Windows-only tool

    def _delete_template(self) -> None:
        if self.session is None or self.controller is None:
            return
        vertebra = self.controller.vertebra
        template = self.session.template(vertebra)
        if template is None:
            self.show_message(f"{vertebra} 没有模板")
            return
        if not self.confirm(
            "删除模板",
            f"删除 {vertebra} 当前模板 {template.source_image} · v{template.version}？"
            "其他来源的模板会保留，已标注帧不受影响。",
        ):
            return
        self.controller.checkpoint("删除模板")
        try:
            self.session.delete_template(vertebra, template.source_image)
        except OSError as exc:
            self.show_message(f"删除模板失败：{exc}")
            return
        self.controller.refresh(clear_history=False)
        self.refresh_panels()
        self.show_message(f"{vertebra} 模板已删除")

    # ------------------------------------------------------------------
    # header / breadcrumb / recent
    # ------------------------------------------------------------------
    def _update_breadcrumb(self) -> None:
        if self.session is None:
            self.breadcrumb.setText("未打开对象")
            return
        subject = html.escape(self.session.subject_name)
        parts = [f"<span style='color:{COLORS['text']};font-weight:600'>{subject}</span>"]
        if self.current_path is not None:
            series = html.escape(self.current_series_name or "")
            frame = html.escape(self.current_path.name)
            parts.append(f"<span style='color:{COLORS['faint']}'> / </span>{series}")
            parts.append(f"<span style='color:{COLORS['faint']}'> / </span>{frame}")
        self.breadcrumb.setText("".join(parts))

    def _remember_recent(self, root: Path) -> None:
        value = self.settings.value("recent", [])
        if isinstance(value, str):
            value = [value]
        recent = [str(item) for item in (value or []) if item]
        text = str(root)
        if text in recent:
            recent.remove(text)
        recent.insert(0, text)
        recent = recent[:6]
        self._recent = recent
        self.settings.setValue("recent", recent)

    def _rebuild_recent_menu(self) -> None:
        self.open_menu.clear()
        action = self.open_menu.addAction("打开文件夹…")
        action.triggered.connect(lambda: self.open_subject(None, ask=True))
        value = self.settings.value("recent", [])
        if isinstance(value, str):
            value = [value]
        recent = [str(item) for item in (value or []) if item and Path(str(item)).is_dir()]
        if recent:
            self.open_menu.addSeparator()
            for item in recent[:6]:
                label = f"{Path(item).name}  ·  {_elide(item, self, 240)}"
                action = self.open_menu.addAction(label)
                action.triggered.connect(lambda _=False, p=item: self.open_subject(Path(p)))
        self.open_menu.addSeparator()
        action = self.open_menu.addAction("在资源管理器中打开")
        action.setEnabled(self.session is not None)
        action.triggered.connect(self._reveal_subject)

    def _reveal_subject(self) -> None:
        if self.session is None:
            return
        import os

        os.startfile(str(self.session.root))  # noqa: S606 - Windows-only tool

    # ------------------------------------------------------------------
    # status / misc
    # ------------------------------------------------------------------
    def _on_zoom(self, scale: float) -> None:
        self.zoom_label.setText(f"缩放 {scale * 100:.0f}%")

    def _on_cursor(self, point) -> None:
        self.cursor_label.setText(f"x={point.x():.0f}  y={point.y():.0f}")

    def _position_toast(self) -> None:
        if not hasattr(self, "toast"):
            return
        offset = 30 + (self.filmstrip.height() if self.filmstrip.isVisible() else 0)
        self.toast.set_bottom_offset(offset)
        self.toast.place(self.rect())

    def nativeEvent(self, event_type, message):  # noqa: N802
        if sys.platform == "win32" and event_type == b"windows_generic_MSG":
            try:
                msg = wintypes.MSG.from_address(int(message))
                if msg.message == 0x0084 and not self.isMaximized() and not self.isFullScreen():
                    point = QCursor.pos()
                    rect = self.frameGeometry()
                    border = 6
                    left = point.x() <= rect.left() + border
                    right = point.x() >= rect.right() - border
                    top = point.y() <= rect.top() + border
                    bottom = point.y() >= rect.bottom() - border
                    hit = 0
                    if top and left:
                        hit = 13
                    elif top and right:
                        hit = 14
                    elif bottom and left:
                        hit = 16
                    elif bottom and right:
                        hit = 17
                    elif left:
                        hit = 10
                    elif right:
                        hit = 11
                    elif top:
                        hit = 12
                    elif bottom:
                        hit = 15
                    if hit:
                        return True, hit
            except Exception:
                pass
        return super().nativeEvent(event_type, message)

    def showEvent(self, event) -> None:  # noqa: N802
        super().showEvent(event)
        # Avoid an arbitrary toolbar button receiving initial focus on the
        # empty state; keep keyboard focus in the canvas until a control is
        # deliberately focused or a subject is opened.
        if self.session is None and self.controller is not None:
            self.view.setFocus(Qt.OtherFocusReason)

    def resizeEvent(self, event) -> None:  # noqa: N802
        super().resizeEvent(event)
        self._update_responsive_chrome(event.size().width())
        self._position_toast()

    def dragEnterEvent(self, event) -> None:  # noqa: N802
        if event.mimeData().hasUrls():
            for url in event.mimeData().urls():
                if url.isLocalFile() and Path(url.toLocalFile()).is_dir():
                    event.acceptProposedAction()
                    return
        super().dragEnterEvent(event)

    def dropEvent(self, event) -> None:  # noqa: N802
        for url in event.mimeData().urls():
            if url.isLocalFile():
                path = Path(url.toLocalFile())
                if path.is_dir():
                    self.open_subject(path)
                    event.acceptProposedAction()
                    return
        super().dropEvent(event)

    def _restore_state(self) -> None:
        geometry = self.settings.value("geometry")
        if geometry is not None:
            self.restoreGeometry(geometry)
        sizes = self.settings.value("splitter")
        if sizes:
            try:
                self.splitter.setSizes([int(value) for value in sizes])
            except (TypeError, ValueError):
                pass
        visible = str(self.settings.value("filmstrip", "true")).lower() in ("true", "1")
        self.tb_film.blockSignals(True)
        self.tb_film.setChecked(visible)
        self.tb_film.blockSignals(False)
        self.filmstrip.setVisible(False)
        crosshair = str(self.settings.value("crosshair", "false")).lower() in ("true", "1")
        self.tb_crosshair.blockSignals(True)
        self.tb_crosshair.setChecked(crosshair)
        self.tb_crosshair.blockSignals(False)
        self.view.set_crosshair(crosshair)
        self.view.set_label_mode(self.label_mode)
        self.view.set_display_filter(self.display_filter)
        self.view.set_only_selected(self.only_selected)
        self.filmstrip.set_compact(self.compact_filmstrip)
        self._position_toast()

    def _save_state(self) -> None:
        self.settings.setValue("geometry", self.saveGeometry())
        self.settings.setValue("splitter", self.splitter.sizes())
        self.settings.setValue("filmstrip", "true" if self.tb_film.isChecked() else "false")
        self.settings.setValue("crosshair", "true" if self.tb_crosshair.isChecked() else "false")
        self.settings.setValue("label_mode", self.label_mode)
        self.settings.setValue("display_filter", self.display_filter)
        self.settings.setValue(
            "filmstrip_compact", "true" if self.compact_filmstrip else "false"
        )

    def _show_help(self) -> None:
        QMessageBox.information(
            self,
            "快捷键",
            "1–6：选择 L1–L5 / S1\n"
            "C：创建模板（画任意多边形）\n"
            "双击/回车/点击起点：闭合轮廓\n"
            "轮廓调整：拖顶点微调，Alt+点击边插入，Alt+点击顶点删除\n"
            "端点选择：点击两个轮廓点，Tab/X 切换长短弧，Esc 返回轮廓调整\n"
            "回车：保存模板 / 确认放置；Shift+回车：确认并下一帧\n"
            "F：反转箭头方向\n"
            "T：应用模板\n"
            "拖动轮廓：平移；R 手柄：旋转；S 手柄：缩放\n"
            "[ / ]：缩放 ±1%；, / .：旋转 ±1°\n"
            "E：编辑选中标注；Delete：删除选中标注\n"
            "N：跳到下一个未完成帧（未标注或草稿）\n"
            "M：标记当前椎体缺失（位置/方向/原因）\n"
            "Ctrl+Z / Ctrl+Y：撤销 / 重做\n"
            "Ctrl+S：保存；Ctrl+O：打开；Ctrl+0：适合窗口；Ctrl+1：1:1\n"
            "F5：从磁盘重新载入当前帧（接收外部 MCP/AI 草稿）\n"
            "I：反色；H：显示/隐藏标注；G：十字参考线\n"
            "←/→：上一帧/下一帧；Ctrl+F：搜索\n"
            "Esc：取消当前操作",
        )

    def _show_mcp_help(self) -> None:
        QMessageBox.information(
            self,
            "MCP / AI 标注说明",
            "启动 MCP 服务（stdio）：\n"
            "  python -m lumbarlabel.mcp_server\n"
            "需先安装可选依赖：pip install -e \".[mcp]\"\n\n"
            "• MCP 写入的标注以 source=llm、review_state=draft 保存，不会自动确认。\n"
            "• 桌面端测量列表会显示 ·AI 标记；可在“当前帧”卡片点“接受 AI”\n"
            "  一次确认当前帧所有 AI 草稿，或逐条选中后点“确认”。\n"
            "• 外部写入标注后，在桌面端按 F5 重新载入当前帧。\n"
            "• 详细文档见 docs/mcp.md",
        )

    def eventFilter(self, obj, event) -> bool:  # noqa: N802
        if obj is self.search and event.type() == QEvent.KeyPress:
            if event.key() in (Qt.Key_Escape, Qt.Key_Return, Qt.Key_Enter):
                self.view.setFocus(Qt.ShortcutFocusReason)
                return True
        return super().eventFilter(obj, event)

    def closeEvent(self, event) -> None:  # noqa: N802
        if self.controller is not None and self.controller.mode.value != "idle":
            if not self.confirm("退出", "当前操作尚未确认，退出将丢失本帧未保存的编辑。确定退出？"):
                event.ignore()
                return
        self._save_state()
        event.accept()



