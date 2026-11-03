"""Offscreen GUI smoke test: drives the real controller through a full workflow.

Run with the project python:
    D:\\Anaconda3\\envs\\lumbarlabel\\python.exe scripts\\gui_smoke.py
"""
from __future__ import annotations

import math
import os
from pathlib import Path
import shutil
import sys
import tempfile

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))

import numpy as np
from PySide6.QtCore import QEvent, QPoint, QPointF, QSettings, Qt
from PySide6.QtGui import QKeyEvent
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QApplication

from lumbarlabel.core.models import MissingRecord
from lumbarlabel.core.series import Branch
from lumbarlabel.core.session import Session
from lumbarlabel.core.store import scan_subject
from lumbarlabel.ui.app import apply_theme
from lumbarlabel.ui.canvas import handle_positions
from lumbarlabel.ui.controller import Controller, Mode
from lumbarlabel.ui.main_window import MainWindow

SOURCE = Path(os.environ.get("LUMBARLABEL_SMOKE_SUBJECT", r"D:\lumber\data\raw\0001"))
OUT = ROOT / "docs"
OUT.mkdir(exist_ok=True)


def check(condition, message: str) -> None:
    if not condition:
        raise AssertionError(message)
    print(f"ok  {message}")


def main() -> int:
    if not SOURCE.is_dir():
        print(f"source subject not found: {SOURCE}")
        return 2

    tmp = Path(tempfile.mkdtemp(prefix="lumbarlabel-"))
    subject = tmp / "D01"
    shutil.copytree(SOURCE, subject)
    shutil.rmtree(subject / ".anno", ignore_errors=True)
    series = scan_subject(subject)
    high_images = next(s.images for s in series if s.kind == "high_dose")
    low_images = next(s.images for s in series if s.kind == "low_dose")

    app = QApplication([])
    apply_theme(app)
    test_settings = QSettings("lumbarlabel-test", "lumbarlabel-test")
    test_settings.clear()
    window = MainWindow(settings=test_settings)
    window.resize(1500, 1050)
    window.show()
    app.processEvents()
    window.grab().save(str(OUT / "screenshot_empty.png"))

    window.open_subject(subject)
    app.processEvents()
    check(window.session is not None, "session opened")
    check(window.view.image_size[0] > 0, "image displayed")

    controller: Controller = window.controller
    width, height = window.view.image_size

    # 1) draw a realistic multi-vertex L3 contour (polygon, not a box)
    controller.set_vertebra("L3")
    controller.start_contour()
    check(controller.mode is Mode.CONTOUR, "contour mode")
    cx, cy = width * 0.475, height * 0.59
    offsets = [
        (-90, -108), (-30, -114), (30, -112), (85, -102),
        (108, -55), (112, 10), (106, 70),
        (70, 105), (10, 114), (-50, 110), (-95, 92),
        (-112, 40), (-110, -35),
    ]
    points = [(cx + dx, cy + dy) for dx, dy in offsets]
    for x, y in points:
        controller.on_press(QPointF(x, y), Qt.LeftButton)
    check(len(controller.points) == len(points), "multi-vertex polygon points")
    controller.on_move(QPointF(points[0][0] + 2, points[0][1] + 2))
    app.processEvents()
    check(controller.state.close_hint, "closing hint near first vertex")
    window.grab().save(str(OUT / "screenshot_polygon.png"))
    controller.on_press(QPointF(points[0][0] + 2, points[0][1] + 2), Qt.LeftButton)
    controller.on_release(QPointF(points[0][0] + 2, points[0][1] + 2), Qt.LeftButton)
    app.processEvents()
    check(controller.mode is Mode.ENDPOINT_A, "closed contour -> endpoint picking")
    check(controller.start_index is None, "closing click did not pick endpoint")
    check(controller.area is not None and controller.area > 0, "area computed")
    check(controller.centroid is not None, "centroid computed")
    check(controller.state.show_vertices, "polygon vertices visible")

    # 1b) edit a vertex by dragging, then Alt+click an edge to insert a vertex
    before = len(controller.points)
    drag_from = points[5]
    drag_to = (drag_from[0] + 14, drag_from[1] + 14)
    controller.on_press(QPointF(*drag_from), Qt.LeftButton)
    controller.on_move(QPointF(*drag_to))
    controller.on_release(QPointF(*drag_to), Qt.LeftButton)
    app.processEvents()
    check(controller.points[5] != drag_from, "vertex drag updates polygon")
    check(controller.mode is Mode.ENDPOINT_A, "vertex drag keeps edit mode")

    edge_mid = (
        (controller.points[7][0] + controller.points[8][0]) / 2,
        (controller.points[7][1] + controller.points[8][1]) / 2,
    )
    controller.on_press(QPointF(*edge_mid), Qt.LeftButton, Qt.AltModifier)
    controller.on_release(QPointF(*edge_mid), Qt.LeftButton)
    app.processEvents()
    check(len(controller.points) == before + 1, "Alt+click edge inserts vertex")
    check(controller.mode is Mode.ENDPOINT_A, "insert keeps edit mode")

    before_delete = len(controller.points)
    delete_target = controller.points[9]
    controller.on_press(QPointF(*delete_target), Qt.LeftButton, Qt.AltModifier)
    controller.on_release(QPointF(*delete_target), Qt.LeftButton)
    app.processEvents()
    check(len(controller.points) == before_delete - 1, "Alt+click vertex deletes vertex")
    check(controller.start_index is None, "Alt edit does not pick endpoint")
    controller.undo_polygon_edit()
    app.processEvents()
    check(len(controller.points) == before_delete, "undo restores deleted vertex")

    # 2) pick both endplate endpoints (press + release = click)
    start_point = controller.points[0]
    end_point = controller.points[3]
    controller.on_press(QPointF(*start_point), Qt.LeftButton)
    controller.on_release(QPointF(*start_point), Qt.LeftButton)
    check(controller.mode is Mode.ENDPOINT_B, "first endpoint accepted")
    escape = QKeyEvent(QEvent.KeyPress, Qt.Key_Escape, Qt.NoModifier)
    controller.on_key(escape)
    app.processEvents()
    check(controller.mode is Mode.ENDPOINT_A, "Esc returns from endpoint to contour")
    check(controller.start_index is None, "Esc clears endpoint start")
    controller.on_press(QPointF(*start_point), Qt.LeftButton)
    controller.on_release(QPointF(*start_point), Qt.LeftButton)
    check(controller.mode is Mode.ENDPOINT_B, "first endpoint re-accepted")
    controller.on_press(QPointF(*end_point), Qt.LeftButton)
    controller.on_release(QPointF(*end_point), Qt.LeftButton)
    app.processEvents()
    check(controller.mode is Mode.TEMPLATE_READY, "second endpoint -> ready")
    check(controller.draft is not None, "template draft built")
    angle_before = controller.draft.endplate.angle_deg
    window.grab().save(str(OUT / "screenshot_template.png"))

    # 3) flip and flip back
    initial_sign = controller.draft.endplate.sign
    controller.flip()
    app.processEvents()
    check(controller.draft.endplate.sign == -initial_sign, "arrow flipped")
    controller.flip()
    check(controller.draft.endplate.sign == initial_sign, "arrow restored")

    # 4) save template
    controller._save_draft_template()
    app.processEvents()
    check(controller.mode is Mode.IDLE, "saved back to idle")
    check("L3" in window.session.templates, "template stored")
    check("L3" in window.session.frame.vertebrae, "source frame annotated")
    check(abs(window.session.templates["L3"].endplate.angle_deg - angle_before) < 1e-6, "angle stable")

    # 4b) re-open the saved template contour for editing, then cancel
    controller.edit_template()
    app.processEvents()
    check(controller.mode is Mode.ENDPOINT_A, "edit template enters contour mode")
    check(len(controller.points) == len(window.session.templates["L3"].contour), "edit template loads contour")
    controller.cancel()

    # 5) open a low dose frame and apply the template
    check(bool(low_images), "low dose frames found")
    window.open_image(low_images[0])
    app.processEvents()
    branch_meta = window.session.series_meta_for(window.current_series_name)
    from lumbarlabel.ui.dialogs import BranchDialog

    branch_dialog = BranchDialog(
        window.current_series_name,
        low_images[:10],
        start=low_images[0].stem,
        end=low_images[5].stem,
    )
    check(
        branch_dialog.value().start == low_images[0].stem
        and branch_dialog.value().end == low_images[5].stem,
        "branch dialog values",
    )
    branch_dialog.close()
    from lumbarlabel.core.qc import scan_subject_qc
    from lumbarlabel.ui.dialogs import QCDialog

    qc_issues = scan_subject_qc(subject)
    qc_dialog = QCDialog(qc_issues)
    check(qc_dialog.table.rowCount() == len(qc_issues), "QC dialog rows")
    qc_dialog.close()
    branch_meta.branches.append(
        Branch(
            "flexion",
            "outbound",
            low_images[0].stem,
            low_images[min(149, len(low_images) - 1)].stem,
        )
    )
    branch_meta.branches.append(
        Branch(
            "flexion",
            "return",
            low_images[min(149, len(low_images) - 1)].stem,
            low_images[-1].stem,
        )
    )
    window.session.save_series_meta(branch_meta)
    window._update_filmstrip()
    check(bool(window.filmstrip._branches), "branch data populated")
    from lumbarlabel.ui.widgets import FilmstripDelegate

    check(
        bool(window.filmstrip.list.item(0).data(FilmstripDelegate.BRANCH_ROLE)),
        "thumbnail branch ribbon data",
    )
    strip = window.filmstrip.branch_strip
    span = strip._image_span(0)
    cell = window.filmstrip.list.visualItemRect(window.filmstrip.list.item(0))
    offset = window.filmstrip.list.viewport().mapTo(strip, QPoint(0, 0)).x()
    expected_center = cell.center().x() + offset
    check(span is not None, "branch strip image span")
    check(
        abs((span[0] + span[1]) / 2 - expected_center) <= 1.1
        and abs((span[1] - span[0]) - window.filmstrip.list.iconSize().width()) <= 1.1,
        "branch strip aligns to thumbnail image, not cell",
    )
    window.filmstrip.branch_button.setChecked(True)
    for index in range(min(2, window.filmstrip.list.count())):
        window.filmstrip.list.item(index).setSelected(True)
    app.processEvents()
    check(window.filmstrip.branch_apply.isVisible(), "branch selection enables apply")
    viewport = window.filmstrip.list.viewport()
    first = window.filmstrip.list.visualItemRect(window.filmstrip.list.item(0)).center()
    last = window.filmstrip.list.visualItemRect(window.filmstrip.list.item(3)).center()
    QTest.mousePress(viewport, Qt.LeftButton, pos=first)
    QTest.mouseMove(viewport, last, delay=10)
    QTest.mouseRelease(viewport, Qt.LeftButton, pos=last)
    app.processEvents()
    check(
        len(window.filmstrip.selected_images()) >= 4,
        "drag across filmstrip selects branch range",
    )
    window.filmstrip.leave_branch_mode()
    width, height = window.view.image_size
    controller.set_vertebra("L3")
    controller.apply_template()
    app.processEvents()
    check(controller.mode is Mode.PLACE, "template placement mode")
    controller.on_press(QPointF(width * 0.47, height * 0.59), Qt.LeftButton)
    app.processEvents()
    check(controller.mode is Mode.TRANSFORM, "placed -> transform mode")
    check(controller.state.preview is not None, "preview built")

    # drag the scale handle outward by 20%
    preview = controller.state.preview
    rotate_handle, scale_handle, _ = handle_positions(preview)
    center = np.asarray(preview.centroid, dtype=float)
    lam0 = controller.transform.lam
    target = center + (scale_handle - center) * 1.2
    controller.on_press(QPointF(float(scale_handle[0]), float(scale_handle[1])), Qt.LeftButton)
    check(controller.drag_kind == "scale", "scale handle grabbed")
    controller.on_move(QPointF(float(target[0]), float(target[1])))
    controller.on_release(QPointF(float(target[0]), float(target[1])), Qt.LeftButton)
    app.processEvents()
    check(abs(controller.transform.lam - lam0 * 1.2) < 1e-3, "scale handle updates lambda")

    # drag the rotate handle by +15 degrees
    preview = controller.state.preview
    rotate_handle, scale_handle, _ = handle_positions(preview)
    center = np.asarray(preview.centroid, dtype=float)
    vec = rotate_handle - center
    angle = math.atan2(vec[1], vec[0]) + math.radians(15.0)
    target = center + np.linalg.norm(vec) * np.array([math.cos(angle), math.sin(angle)])
    phi0 = controller.transform.phi_deg
    controller.on_press(QPointF(float(rotate_handle[0]), float(rotate_handle[1])), Qt.LeftButton)
    check(controller.drag_kind == "rotate", "rotate handle grabbed")
    controller.on_move(QPointF(float(target[0]), float(target[1])))
    controller.on_release(QPointF(float(target[0]), float(target[1])), Qt.LeftButton)
    app.processEvents()
    expected_phi = (phi0 + 15.0 + 180.0) % 360.0 - 180.0
    check(abs(controller.transform.phi_deg - expected_phi) < 0.2, "rotate handle updates phi")
    window.grab().save(str(OUT / "screenshot_transform.png"))

    controller._scale_step(1.1)
    controller._rotate_step(3.0)
    app.processEvents()
    lam = controller.transform.lam
    phi = controller.transform.phi_deg
    controller._confirm_transform()
    app.processEvents()
    measurement = window.session.frame.vertebrae.get("L3")
    check(measurement is not None, "measurement confirmed")
    check(abs(measurement.transform.lam - lam) < 1e-6, "scale persisted")
    check(abs(measurement.angle_deg - (angle_before + phi)) < 1e-6, "angle = template + rotation")

    saved_frame = window.session.store.frame_path(low_images[0])
    check(saved_frame.exists(), "frame json written")

    # 5b) undo / redo the committed measurement
    check(controller.can_undo, "undo available after confirm")
    controller.undo()
    app.processEvents()
    check("L3" not in window.session.frame.vertebrae, "undo removes measurement")
    check(controller.can_redo, "redo available after undo")
    controller.redo()
    app.processEvents()
    check("L3" in window.session.frame.vertebrae, "redo restores measurement")
    check(abs(window.session.frame.vertebrae["L3"].transform.lam - lam) < 1e-6, "redo restores lambda")

    # 6) reload from disk
    reloaded = Session(subject)
    reloaded.open_image(low_images[0], width, height)
    check("L3" in reloaded.frame.vertebrae, "frame reload")
    check(abs(reloaded.frame.vertebrae["L3"].transform.lam - lam) < 1e-6, "reload transform")
    check(len(reloaded.templates) == 1, "template reload")

    # 7) screenshot with annotations visible
    controller.select_measurement("L3")
    window.refresh_panels()
    app.processEvents()
    window.view.fit_image()
    app.processEvents()
    check(bool(window.view.overlay.state.measurements), "overlay has measurements")
    check(window.view.overlay.state.show_measurements, "overlay visible")
    shot = OUT / "screenshot_main.png"
    window.grab().save(str(shot))
    check(shot.exists() and shot.stat().st_size > 10000, "screenshot saved")

    # 8) template panel state
    check(window.btn_apply.isEnabled(), "apply button enabled")
    check(window.measurement_tree.topLevelItemCount() == 1, "measurement list row")

    # 8a0) partial visibility: keep position, mark direction missing
    controller.apply_visibility(
        MissingRecord(
            vertebra="L3",
            position="measured",
            direction="missing",
            reason="endplate_not_visible",
        )
    )
    app.processEvents()
    check("L3" in window.session.frame.vertebrae, "direction missing keeps measurement")
    check(window.session.frame.vertebrae["L3"].direction_status == "missing", "direction status missing")
    check(window.theta_label.text() == "方向缺失", "readout shows direction missing")
    controller.undo()
    app.processEvents()
    check(window.session.frame.vertebrae["L3"].direction_status == "measured", "undo restores direction")
    controller.redo()
    app.processEvents()
    check(window.session.frame.vertebrae["L3"].direction_status == "missing", "redo re-applies direction missing")
    controller.clear_visibility("L3")
    app.processEvents()
    check(window.session.frame.vertebrae["L3"].direction_status == "measured", "clear visibility restores direction")

    # 8a) missing / visibility record + undo
    controller.set_vertebra("L4")
    controller.apply_missing(MissingRecord(vertebra="L4", reason="occluded"))
    app.processEvents()
    check("L4" in window.session.frame.missing, "missing recorded")
    check("L4" not in window.session.frame.vertebrae, "missing removes measurement")
    check(window.measurement_tree.topLevelItemCount() == 2, "missing row visible")
    controller.undo()
    app.processEvents()
    check("L4" not in window.session.frame.missing, "undo removes missing")
    controller.redo()
    app.processEvents()
    check("L4" in window.session.frame.missing, "redo restores missing")
    controller.clear_missing("L4")
    app.processEvents()
    check("L4" not in window.session.frame.missing, "missing cleared")
    check(window.measurement_tree.topLevelItemCount() == 1, "missing row cleared")

    # 8b) jump to the next unannotated frame in the same series
    current = window.current_path
    previous_transform = window.session.frame.vertebrae["L3"].transform
    window.goto_next_unannotated()
    app.processEvents()
    check(window.current_path is not None and window.current_path != current, "next unannotated moved")
    check(not window.session.store.is_annotated(window.current_path), "next unannotated is unannotated")

    # 8c) applying on the next frame inherits the previous frame's transform
    controller.set_vertebra("L3")
    controller.apply_template()
    app.processEvents()
    check(controller.mode is Mode.PLACE, "apply inherits previous frame")
    check(abs(controller.transform.lam - previous_transform.lam) < 1e-9, "inherits previous lambda")
    check(abs(controller.transform.phi_deg - previous_transform.phi_deg) < 1e-9, "inherits previous phi")
    check(abs(controller.transform.cx - previous_transform.cx) < 1e-9, "inherits previous center")
    controller.cancel()

    # 9) UI wiring: the create button must enter contour mode (bool arg is ignored)
    window.open_image(low_images[0])
    app.processEvents()
    controller.select_measurement("L3")
    controller.edit_selected()
    app.processEvents()
    check(controller.mode is Mode.TRANSFORM, "edit enters transform mode")
    check(abs(controller.transform.lam - lam) < 1e-9, "edit restores lambda")
    controller.cancel()

    controller.set_vertebra("L4")
    window.btn_create.click()
    app.processEvents()
    check(controller.mode is Mode.CONTOUR, "create button starts contour")
    controller.cancel()

    # 10) Shift+Enter confirms and advances to the next frame
    window.open_image(low_images[1])
    app.processEvents()
    window.onion_action.setChecked(True)
    app.processEvents()
    check(bool(controller.onion_contours), "onion skin loads previous contours")
    window.onion_action.setChecked(False)
    controller.set_vertebra("L3")
    controller.apply_template()
    controller.on_press(QPointF(width * 0.47, height * 0.59), Qt.LeftButton)
    check(controller.mode is Mode.TRANSFORM, "shift+enter setup transform")
    before = window.current_path
    shift_enter = QKeyEvent(QEvent.KeyPress, Qt.Key_Return, Qt.ShiftModifier)
    controller.on_key(shift_enter)
    app.processEvents()
    check(window.current_path != before, "shift+enter advances frame")
    check(window.session.store.is_annotated(before), "shift+enter saved current frame")

    # 11) crosshair toggle
    window.toggle_crosshair()
    check(window.view.show_crosshair, "crosshair enabled")
    window.view.viewport().grab()
    window.toggle_crosshair()
    check(not window.view.show_crosshair, "crosshair disabled")

    # 11b) batch apply as drafts, then review/confirm one draft
    r01, r02, r03 = high_images[:3]
    window.open_image(r01)
    app.processEvents()
    controller.set_vertebra("L3")
    controller.batch_apply("L3", 2)
    app.processEvents()
    check(window.session.store.frame_status(r02) == "draft", "batch creates draft frame")
    check(window.session.store.frame_status(r03) == "draft", "batch creates second draft")
    window.grab().save(str(OUT / "screenshot_draft.png"))
    window.goto_next_unannotated()
    app.processEvents()
    check(window.current_path == r02, "next unfinished opens draft")
    controller.select_measurement("L3")
    check(window.session.frame.vertebrae["L3"].review_state == "draft", "draft selected")
    controller.confirm_selected()
    app.processEvents()
    check(window.session.store.frame_status(r02) == "partial", "frame remains partial after one vertebra")
    check(window.session.frame.vertebrae["L3"].review_state == "confirmed", "review state confirmed")

    # 12) export current subject
    export_dir = tmp / "export"
    exported = window.export_subject("all", export_dir)
    check(Path(exported["csv"]).exists(), "export csv exists")
    check(exported["csv_rows"] >= 4, "export csv rows")
    check(Path(exported["labelme_dir"]).exists(), "export labelme dir exists")
    check(exported["labelme_images"] >= 3, "export labelme images")

    # 13) blind repeat: annotate without seeing the primary, then compare
    primary_centroid = tuple(window.session.measurement("L3").centroid)
    controller.start_repeat("R2")
    app.processEvents()
    check(window.session.active_repeat == "R2", "repeat mode active")
    check(window.session.frame.vertebrae == {}, "repeat starts blank")
    window.grab().save(str(OUT / "screenshot_blind.png"))
    controller.set_vertebra("L3")
    controller.apply_template()
    controller.on_press(
        QPointF(primary_centroid[0] + 12.0, primary_centroid[1] - 8.0),
        Qt.LeftButton,
    )
    controller.transform.lam = 1.04
    controller.transform.phi_deg = 2.5
    controller.on_key(QKeyEvent(QEvent.KeyPress, Qt.Key_Return, Qt.NoModifier))
    app.processEvents()
    check("L3" in window.session.frame.vertebrae, "repeat annotation saved")
    check("R2" in window.session.repeat_ids(), "repeat file exists")
    comparison = controller.compare_repeat("R2")
    check(comparison is not None and comparison["summary"]["n"] >= 1, "repeat comparison rows")
    from lumbarlabel.ui.dialogs import RepeatCompareDialog

    compare_dialog = RepeatCompareDialog("R02 · 原始 vs 盲标 R2", comparison)
    compare_dialog.show()
    app.processEvents()
    compare_dialog.grab().save(str(OUT / "screenshot_repeat.png"))
    compare_dialog.close()
    from lumbarlabel.core.repeatability import aggregate_repeatability
    from lumbarlabel.ui.dialogs import RepeatAggregateDialog

    aggregate = aggregate_repeatability(subject)
    check(aggregate["summary"]["frames"] >= 1, "repeat aggregate frames")
    aggregate_dialog = RepeatAggregateDialog(aggregate)
    check(aggregate_dialog.table.rowCount() == 6, "repeat aggregate dialog rows")
    aggregate_dialog.show()
    app.processEvents()
    aggregate_dialog.grab().save(str(OUT / "screenshot_repeat_aggregate.png"))
    aggregate_dialog.close()
    controller.exit_repeat()
    app.processEvents()
    check(window.session.active_repeat is None, "repeat exited")
    check("L3" in window.session.frame.vertebrae, "primary annotation intact")

    # 14) real mouse events must reach the controller (viewport wiring)
    QTest.mouseClick(window.btn_create, Qt.LeftButton)
    app.processEvents()
    check(controller.mode is Mode.CONTOUR, "real button click enters contour")
    viewport = window.view.viewport()
    QTest.mouseClick(
        viewport,
        Qt.LeftButton,
        pos=QPoint(viewport.width() // 2, viewport.height() // 2),
    )
    app.processEvents()
    check(len(controller.points) == 1, "real canvas click adds contour point")
    controller.cancel()

    print(f"\nGUI SMOKE PASSED\nscreenshot: {shot}")
    print(f"annotation root: {window.session.storage_dir}")
    sys.stdout.flush()
    window.close()
    app.processEvents()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

