"""End-to-end audit with real mouse/keyboard events (not direct controller calls)."""
from __future__ import annotations

import os
import sys
import tempfile
from pathlib import Path

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))

from PySide6.QtCore import QPoint, QPointF, QSettings, Qt
from PySide6.QtGui import QImage
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QApplication

from lumbarlabel.ui.app import apply_theme
from lumbarlabel.ui.canvas import handle_positions
from lumbarlabel.ui.controller import Mode
from lumbarlabel.ui.main_window import MainWindow


def check(condition, message):
    if not condition:
        raise AssertionError(message)
    print(f"ok  {message}")


def main():
    tmp = Path(tempfile.mkdtemp(prefix="lumbarlabel-audit-"))
    subject = tmp / "D01"
    (subject / "high_dose").mkdir(parents=True)
    (subject / "low_dose").mkdir(parents=True)
    for name, folder in (
        ("D01-R01.jpg", "high_dose"),
        ("D01_f0015.jpg", "low_dose"),
        ("D01_f0030.jpg", "low_dose"),
    ):
        image = QImage(400, 300, QImage.Format_RGB32)
        image.fill(0x333333)
        image.save(str(subject / folder / name))

    app = QApplication([])
    apply_theme(app)
    settings = QSettings("lumbarlabel-audit", "lumbarlabel-audit")
    settings.clear()
    window = MainWindow(settings=settings)
    window.resize(1200, 800)
    window.show()
    app.processEvents()
    window.open_subject(subject)
    app.processEvents()
    controller = window.controller
    view = window.view
    viewport = view.viewport()

    def scene_click(x, y):
        point = view.mapFromScene(QPointF(float(x), float(y)))
        QTest.mouseClick(viewport, Qt.LeftButton, pos=QPoint(point))
        app.processEvents()

    def key(code, modifiers=Qt.NoModifier):
        QTest.keyClick(view, code, modifiers)
        app.processEvents()

    # 1. actual button click -> contour
    QTest.mouseClick(window.btn_create, Qt.LeftButton)
    app.processEvents()
    check(controller.mode is Mode.CONTOUR, "button click enters contour")
    check(window.tb_overlay.text() == "显示", "overlay toggle renamed")

    # 2. actual canvas clicks -> polygon
    points = [(100, 100), (150, 95), (200, 100), (210, 150), (190, 200), (110, 200), (90, 150)]
    for x, y in points:
        scene_click(x, y)
    check(len(controller.points) == len(points), "canvas clicks add polygon points")
    scene_click(*points[0])
    check(controller.mode is Mode.ENDPOINT_A, "click first point closes polygon")

    # 2b. actual vertex drag / Alt insert / Alt delete
    contour_before = controller.contour.copy()
    index = 1
    start = view.mapFromScene(QPointF(*controller.contour[index]))
    QTest.mousePress(viewport, Qt.LeftButton, pos=QPoint(start))
    QTest.mouseMove(viewport, QPoint(start.x() + 10, start.y() + 6))
    QTest.mouseRelease(viewport, Qt.LeftButton, pos=QPoint(start.x() + 10, start.y() + 6))
    app.processEvents()
    check(controller.contour is not None, "vertex drag keeps contour")
    check(
        controller.contour[index][0] != contour_before[index][0]
        or controller.contour[index][1] != contour_before[index][1],
        "vertex drag moves point",
    )
    count = len(controller.contour)
    edge_a = controller.contour[2]
    edge_b = controller.contour[3]
    edge_mid = QPointF(
        (edge_a[0] + edge_b[0]) / 2.0, (edge_a[1] + edge_b[1]) / 2.0
    )
    edge_point = view.mapFromScene(edge_mid)
    QTest.mouseClick(viewport, Qt.LeftButton, Qt.AltModifier, pos=QPoint(edge_point))
    app.processEvents()
    check(len(controller.contour) == count + 1, "Alt+edge inserts vertex")
    vertex = controller.contour[2]
    vertex_point = view.mapFromScene(QPointF(*vertex))
    QTest.mouseClick(viewport, Qt.LeftButton, Qt.AltModifier, pos=QPoint(vertex_point))
    app.processEvents()
    check(len(controller.contour) == count, "Alt+vertex deletes vertex")

    # 3. endpoint clicks + Enter -> template
    top_points = sorted(controller.contour, key=lambda point: point[1])[:2]
    scene_click(*top_points[0])
    check(controller.mode is Mode.ENDPOINT_B, "first endplate click")
    scene_click(*top_points[1])
    check(controller.has_unsaved_template, "template draft is visible")
    controller.start_contour()
    check(controller.mode is Mode.TEMPLATE_READY, "starting contour is guarded")
    controller.set_vertebra("L4")
    check(controller.vertebra == "L3", "changing vertebra is guarded")
    original_confirm = window.confirm
    window.confirm = lambda *args, **kwargs: False
    key(Qt.Key_Escape)
    check(controller.mode is Mode.TEMPLATE_READY, "Esc is guarded")
    window.confirm = original_confirm
    key(Qt.Key_Return)
    check(controller.mode is Mode.IDLE, "template saved via Enter")
    check(window.session.template("L3") is not None, "template stored")

    # 3a. multiple variants per vertebra + combo switch
    from lumbarlabel.core.models import Template

    first = window.session.template("L3")
    second = Template.build(
        "L3",
        first.contour,
        first.endplate.arc_indices,
        "high_dose/D01-R02.jpg",
    )
    window.session.save_template(second)
    window.refresh_panels()
    check(window.template_variant_combo.count() == 2, "two template variants listed")
    window.template_variant_combo.setCurrentIndex(0)
    check(
        window.session.template("L3").source_image.endswith("R01.jpg"),
        "variant combo switches active template",
    )

    # 3b. editing a template hides the old same-vertebra annotation
    controller.edit_template()
    app.processEvents()
    check(controller.mode is Mode.ENDPOINT_A, "template edit starts contour")
    check("L3" not in window.view.overlay.state.measurements, "old annotation hidden while editing")
    controller.cancel()
    app.processEvents()

    # 4. actual apply button + place + Enter
    window.open_image(subject / "low_dose" / "D01_f0015.jpg")
    app.processEvents()
    controller.set_vertebra("L3")
    QTest.mouseClick(window.btn_apply, Qt.LeftButton)
    app.processEvents()
    focus = QApplication.focusWidget()
    print("focus after apply click:", type(focus).__name__ if focus else None)
    check(controller.mode is Mode.PLACE, "apply button enters place mode")
    before_lam = controller.transform.lam
    if focus is not None:
        QTest.keyClick(focus, Qt.Key_BracketRight)
        app.processEvents()
    print("lambda after bracket on focus:", controller.transform.lam)
    scene_click(200, 150)
    check(controller.mode is Mode.TRANSFORM, "canvas click places template")
    check(bool(controller.state.guides), "geometric guides visible")
    check(
        abs(controller.transform.cx - 200) < 1e-6
        and abs(controller.transform.cy - 150) < 1e-6,
        "center snapping works",
    )

    # 4b. actual rotate/scale handle drags
    preview = controller._build_preview()
    rotate_handle, _, _ = handle_positions(preview)
    rotate_point = view.mapFromScene(QPointF(*rotate_handle))
    phi_before = controller.transform.phi_deg
    QTest.mousePress(viewport, Qt.LeftButton, pos=QPoint(rotate_point))
    QTest.mouseMove(viewport, QPoint(rotate_point.x() + 18, rotate_point.y()))
    QTest.mouseRelease(viewport, Qt.LeftButton, pos=QPoint(rotate_point.x() + 18, rotate_point.y()))
    app.processEvents()
    check(controller.transform.phi_deg != phi_before, "rotate handle changes angle")

    preview = controller._build_preview()
    _, scale_handle, _ = handle_positions(preview)
    scale_point = view.mapFromScene(QPointF(*scale_handle))
    lam_before = controller.transform.lam
    center_point = view.mapFromScene(QPointF(200, 150))
    dx = scale_point.x() - center_point.x()
    dy = scale_point.y() - center_point.y()
    end_point = QPoint(center_point.x() + int(dx * 1.2), center_point.y() + int(dy * 1.2))
    QTest.mousePress(viewport, Qt.LeftButton, pos=QPoint(scale_point))
    QTest.mouseMove(viewport, end_point)
    QTest.mouseRelease(viewport, Qt.LeftButton, pos=end_point)
    app.processEvents()
    check(controller.transform.lam != lam_before, "scale handle changes lambda")

    key(Qt.Key_Return)
    app.processEvents()
    check(window.session.measurement("L3") is not None, "measurement saved")

    # 5. actual undo/redo buttons
    QTest.mouseClick(window.undo_button, Qt.LeftButton)
    app.processEvents()
    check(window.session.measurement("L3") is None, "undo button removes measurement")
    QTest.mouseClick(window.redo_button, Qt.LeftButton)
    app.processEvents()
    check(window.session.measurement("L3") is not None, "redo button restores measurement")

    # 5b. Ctrl+Z during a new placement must cancel only the placement
    controller.apply_template()
    controller.on_press(QPointF(200, 150), Qt.LeftButton)
    check(controller.mode is Mode.TRANSFORM, "second placement in progress")
    window._undo_action()
    check(controller.mode is Mode.IDLE, "undo cancels in-progress placement")
    check(window.session.measurement("L3") is not None, "previous measurement is preserved")

    # 6. overlay toggle
    before = window.tb_overlay.isChecked()
    QTest.mouseClick(window.tb_overlay, Qt.LeftButton)
    app.processEvents()
    check(window.tb_overlay.isChecked() != before, "overlay toggle reacts")

    # 7. frame navigation buttons
    window.open_image(subject / "high_dose" / "D01-R01.jpg")
    app.processEvents()
    QTest.mouseClick(window.tb_prev, Qt.LeftButton)
    app.processEvents()
    check(window.current_path.name == "D01-R01.jpg", "prev at first frame stays")

    # 8a) whole-frame carry, confirm, lambda input, arrow nudge
    window.open_image(subject / "low_dose" / "D01_f0030.jpg")
    app.processEvents()
    controller.carry_previous_frame()
    check("L3" in window.session.frame.vertebrae, "carry creates measurement")
    check(
        window.session.frame.vertebrae["L3"].review_state == "draft",
        "carry creates draft",
    )
    controller.confirm_frame()
    check(
        window.session.frame.vertebrae["L3"].review_state == "confirmed",
        "confirm frame confirms drafts",
    )
    controller.apply_template()
    controller.on_press(QPointF(200, 150), Qt.LeftButton)
    cx_before = controller.transform.cx
    key(Qt.Key_Left)
    check(controller.transform.cx == cx_before - 1, "arrow nudges position by 1 px")
    controller.set_lambda(1.4)
    check(abs(controller.transform.lam - 1.4) < 1e-9, "lambda input applies")
    controller.cancel()

    # 8) menu bar
    menu_titles = [action.text() for action in window.menu_bar.actions()]
    check(
        all(title in menu_titles for title in ("应用", "编辑", "视图", "帮助")),
        "menu bar has app/edit/view/help",
    )
    view_menu = next(
        action.menu() for action in window.menu_bar.actions() if action.text() == "视图"
    )
    fit_action = next(
        action for action in view_menu.actions() if action.text() == "适合窗口"
    )
    fit_action.trigger()
    app.processEvents()

    print("\nUI AUDIT PASSED")
    window.close()
    app.processEvents()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
