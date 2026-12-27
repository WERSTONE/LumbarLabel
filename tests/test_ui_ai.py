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
