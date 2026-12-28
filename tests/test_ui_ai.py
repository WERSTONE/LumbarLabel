import os
from pathlib import Path

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

import pytest
from PySide6.QtCore import QSettings, Qt
from PySide6.QtGui import QColor, QImage, QKeySequence
from PySide6.QtWidgets import QApplication

from lumbarlabel.core.models import Measurement, Transform
from lumbarlabel.core.session import Session
from lumbarlabel.ui.controller import Mode
from lumbarlabel.ui.main_window import MainWindow


@pytest.fixture(scope="module")
def qapp():
    app = QApplication.instance() or QApplication([])
    yield app


def _write_image(path: Path, width: int = 160, height: int = 120) -> None:
    image = QImage(width, height, QImage.Format_RGB32)
    image.fill(QColor(40, 60, 80))
    assert image.save(str(path))


def _measurement(
    vertebra: str,
    cx: float = 40.0,
    cy: float = 60.0,
    *,
    source: str = "llm",
    review_state: str = "draft",
) -> Measurement:
    return Measurement(
        vertebra=vertebra,
        contour=[
            [cx - 15.0, cy - 15.0],
            [cx + 15.0, cy - 15.0],
            [cx + 15.0, cy + 15.0],
            [cx - 15.0, cy + 15.0],
        ],
        centroid=[cx, cy],
        angle_deg=0.0,
        sign=1,
        area_px2=900.0,
        source=source,
        review_state=review_state,
        transform=Transform(cx=cx, cy=cy, lam=1.0, phi_deg=0.0),
    )


def _setup_subject(tmp_path: Path):
    root = tmp_path / "D01"
    series = root / "low_dose"
    series.mkdir(parents=True)
    image_path = series / "f0001.png"
    _write_image(image_path, 160, 120)
    session = Session(root)
    session.open_image(image_path, 160, 120)
    session.add_measurement(_measurement("L3"))
    return root, image_path


def _window(tmp_path: Path) -> MainWindow:
    settings = QSettings(str(tmp_path / "settings.ini"), QSettings.IniFormat)
    return MainWindow(settings=settings)


def _tree_item(window: MainWindow, vertebra: str):
    tree = window.measurement_tree
    for index in range(tree.topLevelItemCount()):
        item = tree.topLevelItem(index)
        if item.data(0, Qt.UserRole) == vertebra:
            return item
    return None


def test_main_window_marks_ai_drafts_and_reloads_on_f5(tmp_path: Path, qapp):
    root, image_path = _setup_subject(tmp_path)
    window = _window(tmp_path)
    try:
        window.open_subject(root)
        window.show()
        qapp.processEvents()
        assert window.session is not None
        assert window.current_path == image_path

        item = _tree_item(window, "L3")
        assert item is not None
        assert item.text(0) == "L3·AI"
        assert item.data(0, Qt.UserRole) == "L3"
        assert "AI 草稿" in item.toolTip(0)
        assert "1 AI草稿" in window.measurement_chip.text()
        assert "AI" in window.measurement_chip.toolTip()
        assert window.btn_accept_ai.isVisible()
        assert window.btn_accept_ai.isEnabled()
        assert window.btn_accept_ai.toolTip() == "把当前帧所有 AI 草稿确认为正式标注"

        # Simulate an external MCP write on disk while the window is open.
        external = Session(root)
        external.open_image(image_path, 160, 120)
        external.add_measurement(_measurement("L4"))

        f5_actions = [
            action
            for action in window.actions()
            if action.shortcut() == QKeySequence("F5")
        ]
        assert f5_actions
        base_image = window._base_image
        view_scale = window.view.transform().m11()
        f5_actions[0].trigger()
        qapp.processEvents()

        assert window._base_image is base_image
        assert window.view.transform().m11() == pytest.approx(view_scale)
        less = _tree_item(window, "L3")
        four = _tree_item(window, "L4")
        assert less is not None and less.text(0) == "L3·AI"
        assert four is not None and four.text(0) == "L4·AI"
        assert four.data(0, Qt.UserRole) == "L4"
        assert "AI 草稿" in four.toolTip(0)
        assert "2 AI草稿" in window.measurement_chip.text()
        assert window.btn_accept_ai.isVisible()
        assert "重新载入当前帧" in window.hint_label.text()

        window.btn_accept_ai.click()
        qapp.processEvents()
        assert window.btn_accept_ai.isHidden()
        assert not window.btn_accept_ai.isEnabled()
        assert "AI草稿" not in window.measurement_chip.text()
        assert _tree_item(window, "L3").text(0) == "L3·AI"
        assert "已确认" in _tree_item(window, "L4").toolTip(0)
        saved = Session(root).store.load_frame(image_path, 160, 120)
        assert saved.vertebrae["L3"].review_state == "confirmed"
        assert saved.vertebrae["L4"].review_state == "confirmed"
    finally:
        window.close()


def test_main_window_accept_ai_hidden_for_ordinary_draft(tmp_path: Path, qapp):
    root = tmp_path / "D02"
    series = root / "low_dose"
    series.mkdir(parents=True)
    image_path = series / "f0001.png"
    _write_image(image_path, 160, 120)
    session = Session(root)
    session.open_image(image_path, 160, 120)
    session.add_measurement(_measurement("L3", source="carry", review_state="draft"))
    window = _window(tmp_path)
    try:
        window.open_subject(root)
        window.show()
        qapp.processEvents()
        assert _tree_item(window, "L3").text(0) == "L3"
        assert "AI草稿" not in window.measurement_chip.text()
        assert window.btn_accept_ai.isHidden()
        assert not window.btn_accept_ai.isEnabled()
    finally:
        window.close()


def test_main_window_reload_rejects_non_idle_and_blind_mode_uses_repeat(
    tmp_path: Path, qapp
):
    root, image_path = _setup_subject(tmp_path)
    window = _window(tmp_path)
    try:
        window.open_subject(root)
        assert window.session is not None
        window.controller.mode = Mode.CONTOUR
        assert window.reload_current_frame() is False
        assert "请先完成或取消当前操作，再重新载入" in window.hint_label.text()

        window.controller.reset()
        repeat_frame = _measurement("L5", cx=70.0, source="llm", review_state="draft")
        window.session.open_repeat(image_path, "R2", 160, 120)
        window.session.frame.vertebrae["L5"] = repeat_frame
        window.session.save_frame()
        window.session.frame.vertebrae.clear()
        assert window.reload_current_frame() is True
        assert window.session.active_repeat == "R2"
        assert "L5" in window.session.frame.vertebrae
    finally:
        window.close()


def test_ai_missing_draft_is_marked_and_accepted(tmp_path: Path, qapp):
    from lumbarlabel.core.models import MissingRecord

    root, image_path = _setup_subject(tmp_path)
    session = Session(root)
    session.open_image(image_path, 160, 120)
    session.mark_missing(
        MissingRecord(
            vertebra="L4",
            reason="occluded",
            review_state="draft",
            source="llm",
            note="AI test",
        )
    )
    window = _window(tmp_path)
    try:
        window.open_subject(root)
        window.show()
        qapp.processEvents()
        item = _tree_item(window, "L4")
        assert item is not None
        assert item.text(0) == "L4·AI"
        assert item.text(1) == "缺失"
        assert "AI 缺失草稿" in item.toolTip(0)
        assert "2 AI草稿" in window.measurement_chip.text()
        window.btn_accept_ai.click()
        qapp.processEvents()
        assert window.btn_accept_ai.isHidden()
        saved = Session(root).store.load_frame(image_path, 160, 120)
        assert saved.missing["L4"].review_state == "confirmed"
    finally:
        window.close()
        window.deleteLater()
        qapp.processEvents()


def test_idle_mode_badge_hides_on_canvas_and_active_mode_shows(tmp_path: Path, qapp):
    root, _image_path = _setup_subject(tmp_path)
    window = _window(tmp_path)
    try:
        window.open_subject(root)
        window.show()
        qapp.processEvents()
        assert window.controller is not None
        assert not window.view.mode_badge.isVisible()
        window.controller.mode = Mode.CONTOUR
        window.controller._push()
        qapp.processEvents()
        assert window.view.mode_badge.isVisible()
        assert "绘制椎体轮廓" in window.view.mode_badge.text()
        window.controller.mode = Mode.IDLE
        window.controller._push()
        qapp.processEvents()
        assert not window.view.mode_badge.isVisible()
    finally:
        window.close()
        window.deleteLater()
        qapp.processEvents()


def test_label_density_and_display_filters_update_canvas_state(tmp_path: Path, qapp):
    root, _image_path = _setup_subject(tmp_path)
    window = _window(tmp_path)
    try:
        window.open_subject(root)
        qapp.processEvents()
        assert window.view.overlay.state.label_mode == "compact"
        window._set_label_mode("full")
        assert window.view.overlay.state.label_mode == "full"
        assert window.label_actions["full"].isChecked()
        window._set_label_mode("off")
        assert window.view.overlay.state.label_mode == "off"
        window._set_display_filter("draft")
        assert window.view.overlay.state.display_filter == "draft"
        assert window.filter_actions["draft"].isChecked()
        window.only_selected_action.setChecked(True)
        assert window.view.overlay.state.only_selected is True
        window._set_display_filter("confirmed")
        assert window.view.overlay.state.display_filter == "confirmed"
        window._set_label_mode("compact")
        window._set_display_filter("all")
    finally:
        window.close()
        window.deleteLater()
        qapp.processEvents()


def test_measurement_template_is_distinct_from_active_template(tmp_path: Path, qapp):
    from lumbarlabel.core.models import Template

    root, image_path = _setup_subject(tmp_path)
    session = Session(root)
    session.open_image(image_path, 160, 120)
    template = Template.build(
        "L3", [[20, 20], [45, 20], [45, 45], [20, 45]], [0, 1], "high_dose/f1.jpg", sign=-1
    )
    session.save_template(template)
    measurement = session.frame.vertebrae["L3"]
    measurement.template_version = 2
    measurement.template_source = "high_dose/f2.jpg"
    session.save_frame()
    window = _window(tmp_path)
    try:
        window.open_subject(root)
        window.show()
        qapp.processEvents()
        item = _tree_item(window, "L3")
        assert item is not None
        assert item.text(3) == "v2≠"
        assert "测量模板：v2" in item.toolTip(3)
        assert "活动模板：v1" in item.toolTip(3)
        assert "不一致" in item.toolTip(3)
        window.controller.select_measurement("L3")
        qapp.processEvents()
        label = window.measurement_template_label.text()
        assert "L3 测量模板：v2" in label
        assert "f2.jpg" in label
        assert "活动模板 v1 不同" in label
    finally:
        window.close()
        window.deleteLater()
        qapp.processEvents()


def test_filmstrip_compact_and_branch_collapse_reduce_height(tmp_path: Path, qapp):
    from lumbarlabel.core.series import Branch
    from lumbarlabel.ui.widgets import Filmstrip

    p1 = tmp_path / "f0001.jpg"
    p2 = tmp_path / "f0002.jpg"
    _write_image(p1)
    _write_image(p2)
    strip = Filmstrip()
    try:
        branch = Branch(
            action="flexion", phase="outbound", start="f0001", end="f0002"
        )
        strip.set_series(
            "low_dose", [p1, p2], p1, set(), set(), set(), branches=[branch]
        )
        assert not strip.branch_toggle.isHidden()
        full_with_branch = strip.height()
        assert full_with_branch > 184
        strip.branch_toggle.setChecked(False)
        assert strip.branch_strip.isHidden()
        assert strip.height() == 184
        strip.set_compact(True)
        assert strip.height() == 132
        assert strip.list.iconSize().width() < 72
        strip.branch_toggle.setChecked(True)
        assert not strip.branch_strip.isHidden()
        assert strip.height() > 132
        strip.set_compact(False)
        assert strip.height() > 184
    finally:
        strip.close()
        strip.deleteLater()
        qapp.processEvents()


def test_empty_chrome_hides_right_panel_and_disables_search(tmp_path: Path, qapp):
    root, _image_path = _setup_subject(tmp_path)
    window = _window(tmp_path)
    try:
        window.show()
        qapp.processEvents()
        assert window.right_panel.isHidden()
        assert not window.search.isEnabled()
        assert not window.only_unannotated.isEnabled()
        assert "0 帧" in window.subject_count.text()
        window.open_subject(root)
        qapp.processEvents()
        assert not window.right_panel.isHidden()
        assert window.search.isEnabled()
        assert window.only_unannotated.isEnabled()
        # Measurement card is now above the active-template card so the
        # current-frame workflow stays visible at normal desktop heights.
        assert window.measurement_card.y() < window.template_card.y()
    finally:
        window.close()
        window.deleteLater()
        qapp.processEvents()


def test_responsive_toolstrip_collapses_text_without_losing_controls(
    tmp_path: Path, qapp
):
    root, _image_path = _setup_subject(tmp_path)
    window = _window(tmp_path)
    try:
        window.open_subject(root)
        window.show()
        qapp.processEvents()
        window._update_responsive_chrome(1600)
        assert not window.annotated_label.isVisible()
        assert window.tb_overlay.toolButtonStyle() == Qt.ToolButtonTextBesideIcon
        window._update_responsive_chrome(1120)
        assert not window.annotated_label.isVisible()
        assert window.tb_overlay.toolButtonStyle() == Qt.ToolButtonIconOnly
        assert window.tb_fit.toolButtonStyle() == Qt.ToolButtonIconOnly
        assert window.tb_film.text() == "胶片"
        for button in (
            window.tb_carry,
            window.tb_next_unlabeled,
            window.tb_fit,
            window.tb_invert,
            window.tb_overlay,
            window.tb_crosshair,
        ):
            assert not button.isHidden()
    finally:
        window.close()
        window.deleteLater()
        qapp.processEvents()


def test_focus_and_combo_popup_styles_are_defined(tmp_path: Path, qapp):
    from lumbarlabel.ui.theme import qss

    sheet = qss()
    for selector in (
        "QToolButton:focus",
        "QPushButton:focus",
        "QComboBox:focus",
        "QComboBox QAbstractItemView::item:selected",
        "QTreeWidget:focus",
        "QListWidget#Filmstrip:focus",
        "QMenu::item:disabled",
    ):
        assert selector in sheet
    assert "#98989d" in sheet


def test_template_variant_combo_popup_keeps_committed_value(tmp_path: Path, qapp):
    from lumbarlabel.core.models import Template

    root, image_path = _setup_subject(tmp_path)
    session = Session(root)
    session.open_image(image_path, 160, 120)
    first = Template.build(
        "L3", [[20, 20], [45, 20], [45, 45], [20, 45]], [0, 1], "high_dose/f1.jpg", sign=-1
    )
    session.save_template(first)
    second = Template.build(
        "L3", [[20, 20], [50, 20], [50, 48], [20, 48]], [0, 1], "high_dose/f2.jpg", sign=-1
    )
    session.save_template(second)
    window = _window(tmp_path)
    try:
        window.open_subject(root)
        window.show()
        qapp.processEvents()
        combo = window.template_variant_combo
        assert combo.count() == 2
        assert combo.isVisible()
        target = next(
            i for i in range(combo.count()) if "f1.jpg" in combo.itemText(i)
        )
        combo.setCurrentIndex(target)
        qapp.processEvents()
        assert window.session.template("L3").source_image == "high_dose/f1.jpg"
        combo.showPopup()
        qapp.processEvents()
        assert combo.view().model().rowCount() == 2
        combo.hidePopup()
        qapp.processEvents()
        assert combo.currentIndex() == target
    finally:
        window.close()
        window.deleteLater()
        qapp.processEvents()


def test_selected_frame_scrolls_into_view_and_uses_clean_name(tmp_path: Path, qapp):
    import shutil

    from PySide6.QtCore import QPoint

    root = tmp_path / "D01"
    series_dir = root / "low_dose"
    series_dir.mkdir(parents=True)
    first = series_dir / "f0001.png"
    _write_image(first)
    for index in range(2, 36):
        shutil.copyfile(first, series_dir / f"f{index:04d}.png")
    session = Session(root)
    # Populate a frame annotation so opening writes no side effects.
    window = _window(tmp_path)
    try:
        window.open_subject(root)
        window.resize(1000, 620)
        window.show()
        qapp.processEvents()
        target = series_dir / "f0030.png"
        assert window.open_image(target)
        qapp.processEvents()
        item = window._image_items[target]
        assert item.text(0) == "f0030"
        assert item.toolTip(0).startswith("f0030.png")
        rect = window.tree.visualItemRect(item)
        assert window.tree.viewport().rect().intersects(rect)
    finally:
        window.close()
        window.deleteLater()
        qapp.processEvents()


def test_macos_traffic_lights_and_initial_canvas_focus(tmp_path: Path, qapp):
    window = _window(tmp_path)
    try:
        assert window.title_bar.close_button.objectName() == "TrafficClose"
        assert window.title_bar.min_button.objectName() == "TrafficMin"
        assert window.title_bar.max_button.objectName() == "TrafficMax"
        assert window.title_bar.close_button.size().width() == 12
        assert window.title_bar.height() == 38
        window.show()
        qapp.processEvents()
        assert window.view.hasFocus()
        assert not window.tb_fit.hasFocus()
    finally:
        window.close()
        window.deleteLater()
        qapp.processEvents()
