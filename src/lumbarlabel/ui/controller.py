"""Interaction state machine: contour drawing, endplate picking, template
placement and transform editing.

The controller owns the editing state; the canvas only paints it.  All geometry
comes from ``core`` so the same operations can be replayed in tests/scripts.
"""
from __future__ import annotations

from enum import Enum
import math

import numpy as np
from PySide6.QtCore import QPointF, Qt

from ..core import geometry
from ..core.guidance import edge_score, suggest_translation
from ..core.models import FrameAnnotation, Measurement, MissingRecord, Template, Transform
from ..core.repeatability import compare_frames
from ..core.store import classify_series
from .canvas import CanvasState, Preview, handle_positions


class Mode(Enum):
    IDLE = "idle"
    CONTOUR = "contour"
    ENDPOINT_A = "endpoint_a"
    ENDPOINT_B = "endpoint_b"
    TEMPLATE_READY = "template_ready"
    PLACE = "place"
    TRANSFORM = "transform"


VERTEBRAE = ["L1", "L2", "L3", "L4", "L5", "S1"]
KEY_TO_VERTEBRA = {
    Qt.Key_1: "L1",
    Qt.Key_2: "L2",
    Qt.Key_3: "L3",
    Qt.Key_4: "L4",
    Qt.Key_5: "L5",
    Qt.Key_6: "S1",
}


def _normalize_deg(angle: float) -> float:
    return (float(angle) + 180.0) % 360.0 - 180.0


class Controller:
    def __init__(self, window, view) -> None:
        self.window = window
        self.view = view
        view.controller = self
        self.session = None
        self.mode = Mode.IDLE
        self.vertebra = "L3"

        self.points: list[tuple[float, float]] = []
        self.contour: np.ndarray | None = None
        self.centroid: tuple[float, float] | None = None
        self.area: float | None = None

        self.start_index: int | None = None
        self.hover_index: int | None = None
        self.arc_long = False
        self.draft: Template | None = None

        self.template: Template | None = None
        self.transform: Transform | None = None
        self.preview_sign = 1
        self.template_radius = 1.0

        self.drag_kind: str | None = None
        self.drag_offset = np.zeros(2)
        self.edit_vertebra: str | None = None
        self.selected: str | None = None
        self.cursor_pos: tuple[float, float] | None = None
        self.guide_delta: tuple[int, int] | None = None
        self.guide_score = 0.0
        self.guide_ghost: np.ndarray | None = None
        self.onion_contours: list[np.ndarray] = []

        self._left_down = False
        self.vertex_drag_index: int | None = None
        self.vertex_drag_start: np.ndarray | None = None
        self.vertex_drag_moved = False
        self.vertex_drag_history = False
        self._suppress_release_pick = False
        self._draft_history: list[list[tuple[float, float]]] = []
        self._undo: list[dict] = []
        self._redo: list[dict] = []

        self.state = CanvasState()
        self.view.overlay.state = self.state

    # ------------------------------------------------------------------
    # session / frame
    # ------------------------------------------------------------------
    def attach_session(self, session) -> None:
        self.session = session
        self._undo.clear()
        self._redo.clear()
        self.reset()

    def reset(self) -> None:
        self.mode = Mode.IDLE
        self.points = []
        self.contour = None
        self.centroid = None
        self.area = None
        self.start_index = None
        self.hover_index = None
        self.arc_long = False
        self.draft = None
        self.template = None
        self.transform = None
        self.preview_sign = 1
        self.drag_kind = None
        self.edit_vertebra = None
        self.selected = None
        self.cursor_pos = None
        self.guide_delta = None
        self.guide_score = 0.0
        self.guide_ghost = None
        self.onion_contours = []
        self._left_down = False
        self.vertex_drag_index = None
        self.vertex_drag_start = None
        self.vertex_drag_moved = False
        self.vertex_drag_history = False
        self._suppress_release_pick = False
        self._draft_history = []
        self.state.measurements = {}
        self._push()

    def set_vertebra(self, vertebra: str, select_measurement: bool = True) -> None:
        if vertebra not in VERTEBRAE:
            return
        if self.mode is not Mode.IDLE:
            if vertebra != self.vertebra:
                if self.has_unsaved_template:
                    self._guard_unsaved_template()
                else:
                    self.window.show_message("请先完成或取消当前操作，再切换椎体")
            return
        self.vertebra = vertebra
        if (
            select_measurement
            and self.session is not None
            and (vertebra in self.session.frame.vertebrae or vertebra in self.session.frame.missing)
        ):
            self.selected = vertebra
        self._push()
        self.window.refresh_panels()

    def _compute_onion(self) -> None:
        self.onion_contours = []
        if self.session is None or self.session.active_repeat is not None:
            return
        if not getattr(self.window, "onion_enabled", False):
            return
        previous = self.window.previous_frame()
        if previous is not None:
            self.onion_contours = [
                np.asarray(measurement.contour, dtype=float)
                for measurement in previous.vertebrae.values()
            ]

    def refresh(self, clear_history: bool = True) -> None:
        """Reload widgets after a frame change (measurements come from session)."""
        self.selected = None
        self._compute_onion()
        if clear_history:
            self._undo.clear()
            self._redo.clear()
        self._push()
        self.window.refresh_panels()

    def update_onion(self) -> None:
        """Recompute onion-skin contours without touching selection or history."""
        self._compute_onion()
        self._push()

    # ------------------------------------------------------------------
    # state -> canvas
    # ------------------------------------------------------------------
    def _current_arc(self) -> np.ndarray | None:
        if self.mode not in (Mode.ENDPOINT_B, Mode.TEMPLATE_READY) or self.contour is None:
            return None
        if self.start_index is None or self.hover_index is None:
            return None
        indices = geometry.arc_indices(
            self.contour, self.start_index, self.hover_index, long=self.arc_long
        )
        if len(indices) < 2:
            return None
        return geometry.arc_points(self.contour, indices)

    def _build_guides(self, preview: Preview) -> list[tuple[float, float, float, float, str]]:
        if preview is None:
            return []
        width, height = self.view.image_size
        cx, cy = float(preview.centroid[0]), float(preview.centroid[1])
        radius = max(geometry.radius_from_centroid(preview.contour, preview.centroid), 1.0)
        length = max(radius * 1.6, 48.0)
        guides: list[tuple[float, float, float, float, str]] = [
            (cx, max(0.0, cy - length), cx, min(float(height), cy + length), ""),
            (max(0.0, cx - length), cy, min(float(width), cx + length), cy, ""),
        ]
        if abs(cx - width / 2.0) <= 8:
            guides.append((width / 2.0, 0.0, width / 2.0, float(height), "图像中心"))
        if abs(cy - height / 2.0) <= 8:
            guides.append((0.0, height / 2.0, float(width), height / 2.0, "图像中心"))
        nearest = None
        nearest_distance = float("inf")
        for level, measurement in self.session.frame.vertebrae.items():
            if level == self.vertebra:
                continue
            distance = math.hypot(
                measurement.centroid[0] - cx, measurement.centroid[1] - cy
            )
            if distance < nearest_distance:
                nearest = measurement
                nearest_distance = distance
        if nearest is not None and nearest_distance < radius * 8:
            guides.append(
                (
                    cx,
                    cy,
                    float(nearest.centroid[0]),
                    float(nearest.centroid[1]),
                    f"{nearest_distance:.0f} px",
                )
            )
        return guides

    def _snap_center(self) -> None:
        if self.transform is None:
            return
        width, height = self.view.image_size
        if abs(self.transform.cx - width / 2.0) <= 6:
            self.transform.cx = width / 2.0
        if abs(self.transform.cy - height / 2.0) <= 6:
            self.transform.cy = height / 2.0

    def _clear_guidance(self) -> None:
        self.guide_delta = None
        self.guide_score = 0.0
        self.guide_ghost = None

    def _refresh_guidance(self) -> None:
        if (
            self.mode not in (Mode.PLACE, Mode.TRANSFORM)
            or self.transform is None
            or self.template is None
        ):
            self._clear_guidance()
            return
        preview = self._build_preview()
        gray = self.window.image_gray()
        if preview is None or gray is None:
            self._clear_guidance()
            return
        result = suggest_translation(gray, preview.contour, search=8)
        if result is None:
            self._clear_guidance()
        else:
            dx, dy, score, gain = result
            if gain < 0.015 or (abs(dx) < 1 and abs(dy) < 1):
                self._clear_guidance()
            else:
                self.guide_delta = (int(dx), int(dy))
                self.guide_score = float(score)
                self.guide_ghost = np.asarray(preview.contour, dtype=float) + np.array(
                    [dx, dy], dtype=float
                )
        self._push()

    def apply_guidance(self) -> None:
        if self.guide_delta is None or self.transform is None:
            self.window.show_message("当前没有边缘贴合建议")
            return
        dx, dy = self.guide_delta
        self.transform.cx += dx
        self.transform.cy += dy
        self._clear_guidance()
        self._push()
        self.window.show_hint(f"已接受贴合建议：{dx:+d}, {dy:+d} px")

    def _build_preview(self) -> Preview | None:
        if self.template is None or self.transform is None:
            return None
        tpl = self.template
        tr = self.transform
        contour = geometry.similarity_apply(
            tpl.contour_array(),
            tpl.centroid_array(),
            (tr.cx, tr.cy),
            tr.lam,
            tr.phi_deg,
        )
        area = float(tpl.area_px2) * float(tr.lam) ** 2
        angle = geometry.wrap_deg(float(tpl.endplate.angle_deg) + float(tr.phi_deg))
        return Preview(
            contour=contour,
            centroid=(float(tr.cx), float(tr.cy)),
            angle_deg=angle,
            sign=int(self.preview_sign),
            lam=float(tr.lam),
            phi_deg=float(tr.phi_deg),
            area_px2=area,
            source_version=int(tpl.version),
        )

    def _push(self) -> None:
        st = self.state
        if self.session is not None:
            st.measurements = dict(self.session.frame.vertebrae)
            if self.mode in (
                Mode.CONTOUR,
                Mode.ENDPOINT_A,
                Mode.ENDPOINT_B,
                Mode.TEMPLATE_READY,
            ):
                # While drawing/editing a template, hide the old annotation of
                # the same vertebra so it does not overlap the new contour.
                st.measurements.pop(self.vertebra, None)
        st.selected = self.selected
        st.draft_points = list(self.points)
        st.closed_contour = self.contour if self.mode in (
            Mode.ENDPOINT_A,
            Mode.ENDPOINT_B,
            Mode.TEMPLATE_READY,
        ) else None
        st.centroid = self.centroid if st.closed_contour is not None else None
        st.area = self.area if st.closed_contour is not None else None
        st.show_vertices = self.mode is Mode.ENDPOINT_A and self.contour is not None
        st.start_index = self.start_index
        st.hover_index = self.hover_index
        st.arc = self._current_arc()
        st.draft_arrow = None
        if self.draft is not None and self.mode is Mode.TEMPLATE_READY:
            st.draft_arrow = (
                (float(self.draft.centroid[0]), float(self.draft.centroid[1])),
                float(self.draft.endplate.angle_deg),
                int(self.draft.endplate.sign),
                float(self.draft.area_px2),
            )
        st.preview = self._build_preview() if self.mode in (Mode.PLACE, Mode.TRANSFORM) else None
        st.guides = self._build_guides(st.preview) if st.preview is not None else []
        st.ghost = self.guide_ghost if st.preview is not None else None
        st.onion_contours = list(self.onion_contours)
        if st.ghost is not None and self.guide_delta is not None:
            st.ghost_label = (
                f"建议 {self.guide_delta[0]:+d},{self.guide_delta[1]:+d} px"
                f" · 贴合 {self.guide_score:.2f} · A 接受"
            )
        else:
            st.ghost_label = ""
        st.cursor = self.cursor_pos if self.mode is Mode.CONTOUR else None
        st.close_hint = False
        if self.mode is Mode.CONTOUR and len(self.points) >= 3 and self.cursor_pos is not None:
            first = np.asarray(self.points[0], dtype=float)
            current = np.asarray(self.cursor_pos, dtype=float)
            st.close_hint = bool(
                np.linalg.norm(current - first) <= 12.0 / self._apply_zoom()
            )
        if st.preview is not None:
            st.hud = (
                f"缩放 ×{st.preview.lam:.3f}（{st.preview.lam * 100:.1f}%）   "
                f"旋转 {_normalize_deg(st.preview.phi_deg):+.1f}°"
            )
        else:
            st.hud = ""
        self.view.overlay.state = st
        self.view.overlay.update()
        self.view.apply_cursor(self.mode.value, self.drag_kind)
        self.window.update_mode(self.mode)
        measurement = None
        if self.session is not None and self.selected is not None:
            measurement = self.session.frame.vertebrae.get(self.selected)
        self.window.update_readout(st.preview, measurement)
        self.window.update_history_buttons()

    # ------------------------------------------------------------------
    # contour drawing
    # ------------------------------------------------------------------
    def start_contour(self) -> None:
        if not self._ready():
            return
        if not self._require_idle("创建模板"):
            return
        rel = self.session.store.rel(self.session.image_path)
        series = rel.split("/", 1)[0] if "/" in rel else "images"
        if classify_series(series) != "high_dose" and self.session.template(self.vertebra) is None:
            self.window.show_message(
                "提示：模板通常在高剂量参考帧创建；当前不是高剂量序列，仍可继续"
            )
        self.reset()
        self.mode = Mode.CONTOUR
        self.window.show_hint("左键依次加点，双击或回车闭合轮廓，右键退点，Esc 取消")
        self.window.refresh_panels()

    def _close_contour(self) -> None:
        if len(self.points) < 3:
            self.window.show_message("至少需要 3 个点才能闭合轮廓")
            return
        arr = np.asarray(self.points, dtype=float)
        if geometry.is_self_intersecting(arr):
            self.window.show_message("轮廓自交，请退点后重新闭合")
            return
        area = geometry.polygon_area(arr)
        if area < 10.0:
            self.window.show_message("轮廓面积过小，请重新绘制")
            return
        self.contour = arr
        self.area = float(area)
        self.centroid = tuple(float(v) for v in geometry.polygon_centroid(arr))
        self.mode = Mode.ENDPOINT_A
        self.start_index = None
        self.hover_index = None
        self.window.show_hint(
            f"轮廓 {len(self.points)} 点 · 拖顶点微调 · Alt+点击边插入 · Alt+点击顶点删除 · 点击上终板起点"
        )
        self._push()
        self.window.refresh_panels()

    def _pick_endpoint(self, pos: QPointF) -> None:
        if self.contour is None:
            return
        scale = max(self.view.overlay.view_scale, 1e-6)
        tolerance = 14.0 / scale
        idx, dist = geometry.nearest_vertex(self.contour, (pos.x(), pos.y()))
        if dist > tolerance:
            self.window.show_message("请点击轮廓顶点（靠近骨轮廓）")
            return

        if self.mode is Mode.ENDPOINT_A:
            self.start_index = idx
            self.hover_index = idx
            self.mode = Mode.ENDPOINT_B
            self.window.show_hint(
                "移动鼠标预览上终板弧段，点击终点；Tab/X 切换长短弧；Esc 返回轮廓调整"
            )
            self._push()
            return

        if idx == self.start_index:
            self.window.show_message("两个端点不能是同一个点")
            return
        indices = geometry.arc_indices(
            self.contour, int(self.start_index), idx, long=self.arc_long
        )
        if len(indices) < 2:
            self.window.show_message("上终板弧段过短，请重新选择")
            return
        try:
            existing_template = self.session.template(self.vertebra)
            draft = Template.build(
                self.vertebra,
                self.contour,
                indices,
                self.session.store.rel(self.session.image_path),
                sign=existing_template.endplate.sign if existing_template else 1,
            )
            if existing_template is None:
                draft.endplate.sign = self.window.sign_for_angle(draft.endplate.angle_deg)
        except ValueError as exc:
            self.window.show_message(f"拟合失败：{exc}")
            return
        if draft.endplate.span_px < 20.0:
            self.window.show_message("上终板弧段太短（<20 px），请选择更长的骨轮廓段")
            return
        self.draft = draft
        self.mode = Mode.TEMPLATE_READY
        self.hover_index = idx
        self.window.show_hint(
            f"上终板拟合残差 {draft.endplate.rms_px:.1f} px；回车保存模板，F 反转方向，Esc 取消"
        )
        self.window.show_message(
            "方向已生成：按回车或点“保存模板”才会写入；Esc 会放弃未保存模板"
        )
        if draft.endplate.rms_px > 3.0:
            self.window.show_message(
                f"注意：上终板拟合残差 {draft.endplate.rms_px:.1f} px，必要时重新选择端点"
            )
        self._push()
        self.window.refresh_panels()

    def _toggle_arc(self) -> None:
        if self.mode is Mode.ENDPOINT_B and self.hover_index is not None:
            self.arc_long = not self.arc_long
            self._push()

    # ------------------------------------------------------------------
    # polygon vertex editing (ENDPOINT_A)
    # ------------------------------------------------------------------
    def _vertex_tolerance(self) -> float:
        return 10.0 / self._apply_zoom()

    @property
    def has_unsaved_template(self) -> bool:
        return self.mode is Mode.TEMPLATE_READY and self.draft is not None

    def _guard_unsaved_template(self) -> bool:
        if self.has_unsaved_template:
            self.window.show_message(
                "模板尚未保存：按回车保存，或按 Esc 放弃当前模板后再继续"
            )
            return False
        return True

    @property
    def has_draft_history(self) -> bool:
        return bool(self._draft_history)

    def _remember_draft(self) -> None:
        self._draft_history.append(list(self.points))
        if len(self._draft_history) > 50:
            self._draft_history = self._draft_history[-50:]

    def undo_polygon_edit(self) -> None:
        if not self._draft_history:
            self.window.show_message("没有可撤销的轮廓编辑")
            return
        self.points = list(self._draft_history.pop())
        self._recompute_contour()
        self.mode = Mode.ENDPOINT_A
        self.start_index = None
        self.hover_index = None
        self.draft = None
        self.window.show_hint(
            f"已撤销轮廓编辑（{len(self.points)} 点）· 拖顶点 / Alt+点击边插入"
        )
        self._push()
        self.window.refresh_panels()

    def _recompute_contour(self) -> None:
        if len(self.points) < 3:
            return
        arr = np.asarray(self.points, dtype=float)
        self.contour = arr
        self.area = float(geometry.polygon_area(arr))
        self.centroid = tuple(float(v) for v in geometry.polygon_centroid(arr))
        self.start_index = None
        self.hover_index = None
        self.draft = None

    def _nearest_edge(self, pos: QPointF):
        pts = self.contour
        if pts is None or len(pts) < 3:
            return 0, None, float("inf")
        p = np.array([float(pos.x()), float(pos.y())])
        best_index, best_point, best_dist = 0, None, float("inf")
        for index in range(len(pts)):
            a = pts[index]
            b = pts[(index + 1) % len(pts)]
            ab = b - a
            denominator = float(np.dot(ab, ab))
            if denominator < 1e-9:
                continue
            t = float(np.clip(np.dot(p - a, ab) / denominator, 0.0, 1.0))
            projected = a + t * ab
            distance = float(np.linalg.norm(p - projected))
            if distance < best_dist:
                best_index, best_point, best_dist = index, projected, distance
        return best_index, best_point, best_dist

    def _insert_vertex(self, pos: QPointF) -> None:
        if self.contour is None:
            return
        edge, projected, distance = self._nearest_edge(pos)
        if projected is None or distance > self._vertex_tolerance():
            self.window.show_message("Alt+点击轮廓边以插入顶点")
            return
        self._remember_draft()
        index = (edge + 1) % len(self.points)
        self.points.insert(index, (float(projected[0]), float(projected[1])))
        self._recompute_contour()
        self.window.show_hint(
            f"已插入顶点（共 {len(self.points)} 点）· 拖顶点微调 · Alt+点击顶点删除"
        )
        self._push()

    def _delete_vertex(self, index: int) -> None:
        if len(self.points) <= 3:
            self.window.show_message("轮廓至少保留 3 个顶点")
            return
        self._remember_draft()
        self.points.pop(index)
        self._recompute_contour()
        self.window.show_hint(
            f"已删除顶点（共 {len(self.points)} 点）· 拖顶点微调 · Alt+点击边插入"
        )
        self._push()

    def _begin_vertex_drag(self, pos: QPointF) -> bool:
        if self.contour is None:
            return False
        index, distance = geometry.nearest_vertex(self.contour, (pos.x(), pos.y()))
        if distance > self._vertex_tolerance():
            return False
        self.vertex_drag_index = index
        self.vertex_drag_start = np.array([float(pos.x()), float(pos.y())])
        self.vertex_drag_moved = False
        self.vertex_drag_history = False
        return True

    def _drag_vertex(self, pos: QPointF) -> None:
        if self.vertex_drag_index is None or self.vertex_drag_start is None:
            return
        delta = np.array([pos.x(), pos.y()]) - self.vertex_drag_start
        if not self.vertex_drag_moved and float(np.linalg.norm(delta)) < 2.0 / self._apply_zoom():
            return
        if not self.vertex_drag_history:
            self._remember_draft()
            self.vertex_drag_history = True
        self.vertex_drag_moved = True
        width, height = self.view.image_size
        x = min(max(float(pos.x()), 0.0), float(width))
        y = min(max(float(pos.y()), 0.0), float(height))
        self.points[self.vertex_drag_index] = (x, y)
        self._recompute_contour()
        self._push()

    def _finish_vertex_drag(self) -> bool:
        moved = self.vertex_drag_moved
        self.vertex_drag_index = None
        self.vertex_drag_start = None
        self.vertex_drag_moved = False
        self.vertex_drag_history = False
        if moved:
            self.area = float(geometry.polygon_area(np.asarray(self.points, dtype=float)))
            self.window.show_hint(
                f"顶点已调整（{len(self.points)} 点）· Alt+点击边插入 · Alt+点击顶点删除"
            )
            self._push()
        return moved

    def save_draft(self) -> None:
        """Public hook for the panel button; same as Enter in TEMPLATE_READY."""
        if self.mode is Mode.TEMPLATE_READY:
            self._save_draft_template()
        else:
            self.window.show_message("请先完成轮廓与上终板端点选择")

    def select_measurement(self, vertebra: str) -> None:
        if self.session is None:
            return
        if vertebra not in self.session.frame.vertebrae and vertebra not in self.session.frame.missing:
            return
        self.vertebra = vertebra
        self.selected = vertebra
        self._push()
        self.window.refresh_panels()

    # ------------------------------------------------------------------
    # undo / redo (committed frame + templates)
    # ------------------------------------------------------------------
    @property
    def can_undo(self) -> bool:
        return bool(self._undo)

    @property
    def can_redo(self) -> bool:
        return bool(self._redo)

    def pop_last_point(self) -> None:
        if self.mode is Mode.CONTOUR and self.points:
            self.points.pop()
            self.window.show_hint(
                f"已退点，剩 {len(self.points)} 个点 · 双击/回车闭合"
            )
            self._push()

    def _snapshot(self, label: str) -> dict | None:
        if self.session is None:
            return None
        return {
            "label": label,
            "frame": self.session.frame.to_dict(),
            "templates": {
                key: template.to_dict() for key, template in self.session.templates.items()
            },
            "template_variants": {
                key: [template.to_dict() for template in items]
                for key, items in self.session.template_variants.items()
            },
            "selected": self.selected,
            "vertebra": self.vertebra,
        }

    def checkpoint(self, label: str) -> None:
        snapshot = self._snapshot(label)
        if snapshot is None:
            return
        self._undo.append(snapshot)
        if len(self._undo) > 50:
            self._undo = self._undo[-50:]
        self._redo.clear()

    def _restore(self, snapshot: dict) -> None:
        if self.session is None:
            return
        self.session.frame = FrameAnnotation.from_dict(snapshot["frame"])
        self.session.templates = {
            key: Template.from_dict(key, value)
            for key, value in snapshot.get("templates", {}).items()
        }
        self.session.template_variants = {
            key: [Template.from_dict(key, value) for value in items]
            for key, items in snapshot.get("template_variants", {}).items()
        }
        for vertebra, template in self.session.templates.items():
            variants = self.session.template_variants.setdefault(vertebra, [])
            if not any(item.source_image == template.source_image for item in variants):
                variants.append(template)
        try:
            self.session.save_frame()
            self.session.store.save_templates(
                self.session.templates, self.session.template_variants
            )
        except OSError as exc:
            self.window.show_message(f"撤销/重做写入失败：{exc}")
        self.selected = snapshot.get("selected")
        self.vertebra = snapshot.get("vertebra", self.vertebra)
        self.mode = Mode.IDLE
        self.start_index = None
        self.hover_index = None
        self.points = []
        self.contour = None
        self.centroid = None
        self.area = None
        self.draft = None
        self.template = None
        self.transform = None
        self.edit_vertebra = None
        self.cursor_pos = None
        self._left_down = False
        self.vertex_drag_index = None
        self.vertex_drag_start = None
        self.vertex_drag_moved = False
        self.vertex_drag_history = False
        self._suppress_release_pick = False
        self._draft_history = []
        self._push()
        self.window.refresh_tree_marks()
        self.window.refresh_panels()

    def undo(self) -> None:
        if self.session is None:
            return
        if not self._undo:
            self.window.show_message("没有可撤销的操作")
            return
        current = self._snapshot("当前状态")
        target = self._undo.pop()
        if current is not None:
            self._redo.append(current)
        self._restore(target)
        self.window.show_message(f"已撤销：{target['label']}")

    def redo(self) -> None:
        if self.session is None:
            return
        if not self._redo:
            self.window.show_message("没有可重做的操作")
            return
        current = self._snapshot("当前状态")
        target = self._redo.pop()
        if current is not None:
            self._undo.append(current)
        self._restore(target)
        self.window.show_message("已重做")

    # ------------------------------------------------------------------
    # template creation / application
    def _persist(self, action, label: str) -> bool:
        try:
            action()
            return True
        except OSError as exc:
            self.window.show_message(f"{label}失败：{exc}")
            return False

    def _save_frame_mutation(self, label: str, mutate) -> bool:
        """Apply an in-memory frame edit and persist it, rolling back on failure.

        Some annotations are mutated in place (confirm state, visibility flags,
        sign); serializing the frame first lets us restore the exact prior
        state if the disk write raises.
        """
        if self.session is None:
            return False
        snapshot = self.session.frame.to_dict()
        try:
            mutate()
            self.session.save_frame()
            return True
        except OSError as exc:
            self.session.frame = FrameAnnotation.from_dict(snapshot)
            self.window.show_message(f"{label}失败：{exc}")
            return False

    # ------------------------------------------------------------------
    def _fill_edge_scores(self, measurements: list[Measurement]) -> None:
        pending = [item for item in measurements if item.edge_score is None]
        if not pending:
            return
        gray = self.window.image_gray()
        if gray is None:
            return
        for item in pending:
            item.edge_score = edge_score(gray, item.contour)

    def _save_draft_template(self) -> None:
        if self.draft is None or self.session is None:
            return
        self.checkpoint("保存模板")
        try:
            saved = self.session.save_template(self.draft)
        except OSError as exc:
            self.window.show_message(f"保存模板失败：{exc}")
            return
        measurement = Measurement.from_template(
            saved, Transform(cx=float(saved.centroid[0]), cy=float(saved.centroid[1]), lam=1.0, phi_deg=0.0)
        )
        measurement.sign = int(saved.endplate.sign)
        self._fill_edge_scores([measurement])
        if not self._persist(lambda: self.session.add_measurement(measurement), "保存源帧标注"):
            return
        self.selected = saved.vertebra
        self.mode = Mode.IDLE
        self.draft = None
        self.contour = None
        self.points = []
        self.start_index = None
        self.hover_index = None
        self._push()
        self.window.refresh_tree_marks()
        self.window.refresh_panels()
        self.window.show_message(f"{saved.vertebra} 模板已保存（v{saved.version}）")

    def apply_template(self) -> None:
        if not self._ready():
            return
        if not self._require_idle("应用模板"):
            return
        tpl = self.session.template(self.vertebra)
        if tpl is None:
            self.window.show_message(f"{self.vertebra} 还没有模板，请先创建模板")
            return
        overwrite = self.session.measurement(self.vertebra) is not None
        previous = (
            None
            if self.session.active_repeat is not None
            else self.window.previous_frame_measurement(self.vertebra)
        )
        initial = None
        if previous is not None and previous.transform is not None:
            candidate = Transform.from_dict(previous.transform.to_dict())
            width, height = self.view.image_size
            if 0 <= candidate.cx <= width and 0 <= candidate.cy <= height:
                initial = candidate
        self._begin_apply(tpl, initial)
        hint = (
            "已沿用上一帧的中心/缩放/角度，拖动微调后回车确认"
            if initial is not None
            else "移动鼠标定位模板中心，单击放置"
        )
        if overwrite:
            hint += "；当前帧已有该椎体标注，确认后将覆盖"
        self.window.show_hint(hint)

    def start_repeat(self, repeat_id: str = "R2") -> None:
        if not self._ready():
            return
        if not self._require_idle("进入盲标"):
            return
        width, height = self.view.image_size
        self.session.open_repeat(self.session.image_path, repeat_id, width, height)
        self.reset()
        self.selected = None
        self.refresh()
        self.window.update_repeat_badge()
        self.window.show_message(
            f"盲标 {repeat_id}：原始标注已隐藏，当前编辑的是重复标注"
        )

    def exit_repeat(self) -> None:
        if self.session is None or self.session.active_repeat is None:
            return
        path = self.session.image_path
        if path is None:
            return
        if self.mode is not Mode.IDLE:
            if self.has_unsaved_template and not self.window.confirm(
                "放弃模板", "模板尚未保存，确定放弃当前模板并退出盲标？"
            ):
                return
            self.reset()
        width, height = self.view.image_size
        self.session.open_image(path, width, height)
        self.reset()
        self.refresh()
        self.window.update_repeat_badge()
        self.window.show_message("已退出盲标，回到原始标注")

    def compare_repeat(self, repeat_id: str | None = None) -> dict | None:
        if self.session is None or self.session.image_path is None:
            return None
        ids = self.session.repeat_ids()
        if not ids:
            self.window.show_message("当前帧还没有盲标副本")
            return None
        target = repeat_id if repeat_id in ids else ids[-1]
        width, height = self.view.image_size
        primary = self.session.store.load_frame(self.session.image_path, width, height)
        repeat = self.session.store.load_repeat(
            self.session.image_path, target, width, height
        )
        return compare_frames(primary, repeat)

    def batch_apply(self, vertebra: str, count: int) -> None:
        if not self._ready():
            return
        if not self._require_idle("批量应用"):
            return
        if self.session.active_repeat is not None:
            self.window.show_message("盲标模式下不能批量应用，请先退出盲标")
            return
        tpl = self.session.template(vertebra)
        if tpl is None:
            self.window.show_message(f"{vertebra} 还没有模板，请先创建模板")
            return
        targets = self.window.upcoming_images(count)
        if not targets:
            self.window.show_message("当前序列后面没有可用帧")
            return
        width, height = self.view.image_size
        target_frames = []
        for image in targets:
            frame = self.session.store.load_frame(image, width, height)
            if frame.width <= 0:
                frame.width = width
            if frame.height <= 0:
                frame.height = height
            target_frames.append((image, frame))
        seed = None
        current = self.session.measurement(vertebra)
        if current is not None and current.transform is not None:
            seed = Transform.from_dict(current.transform.to_dict())
        else:
            previous = self.window.previous_frame_measurement(vertebra)
            if previous is not None and previous.transform is not None:
                seed = Transform.from_dict(previous.transform.to_dict())
        if seed is None:
            seed = Transform(cx=width * 0.5, cy=height * 0.5, lam=1.0, phi_deg=0.0)
        seed_pos = -1
        created = skipped = failed = 0
        anchors: list[int] = []
        pending = []
        aborted = False

        def write_draft(image, frame, placement) -> bool:
            nonlocal created, failed
            measurement = Measurement.from_template(tpl, placement)
            measurement.review_state = "draft"
            frame.vertebrae[vertebra] = measurement
            try:
                self.session.store.save_frame(image, frame)
            except OSError as exc:
                failed += 1
                self.window.show_message(f"批量写盘失败：{exc}")
                return False
            created += 1
            return True

        for index, (image, frame) in enumerate(target_frames):
            existing = frame.vertebrae.get(vertebra)
            if existing is not None or vertebra in frame.missing:
                skipped += 1
                if (
                    existing is not None
                    and existing.review_state == "confirmed"
                    and existing.transform is not None
                ):
                    anchor_transform = Transform.from_dict(existing.transform.to_dict())
                    span = float(index - seed_pos)
                    for pindex, pimage, pframe in pending:
                        step = float(pindex - seed_pos) / span
                        placement = seed.interpolate(anchor_transform, step)
                        if not write_draft(pimage, pframe, placement):
                            aborted = True
                            break
                    pending = []
                    if aborted:
                        break
                    anchors.append(index)
                    seed = anchor_transform
                    seed_pos = index
                continue
            pending.append((index, image, frame))

        if not aborted:
            for _pindex, pimage, pframe in pending:
                placement = Transform.from_dict(seed.to_dict())
                if not write_draft(pimage, pframe, placement):
                    break

        self.window.refresh_tree_marks()
        self.window.refresh_panels()
        if anchors:
            names = "、".join(targets[index].name for index in anchors)
            where = f"，插值锚点 {names}"
        else:
            where = "，无锚点（沿用起点）"
        self.window.show_message(
            f"{vertebra} 批量草稿：生成 {created}，跳过 {skipped}，失败 {failed}{where}"
        )

    def carry_previous_frame(self) -> None:
        if not self._ready():
            return
        if not self._require_idle("沿用上一帧"):
            return
        if self.session.active_repeat is not None:
            self.window.show_message("盲标模式下不能整帧沿用，请先退出盲标")
            return
        previous = self.window.previous_frame()
        if previous is None:
            self.window.show_message("当前序列已经是第一帧，没有上一帧可沿用")
            return
        copies: dict[str, Measurement] = {}
        skipped = 0
        for vertebra in VERTEBRAE:
            source = previous.vertebrae.get(vertebra)
            if source is None:
                continue
            if vertebra in self.session.frame.vertebrae or vertebra in self.session.frame.missing:
                skipped += 1
                continue
            copied = Measurement.from_dict(vertebra, source.to_dict())
            copied.review_state = "draft"
            copied.source = "carry"
            copies[vertebra] = copied
        if not copies:
            self.window.show_message("上一帧没有可沿用的椎体（或当前帧已全部有记录）")
            return
        self.checkpoint("沿用上一帧")
        if not self._save_frame_mutation(
            "沿用整帧", lambda: self.session.frame.vertebrae.update(copies)
        ):
            return
        first = next(iter(copies))
        self.selected = first
        self.vertebra = first
        self._push()
        self.window.refresh_tree_marks()
        self.window.refresh_panels()
        self.window.show_message(
            f"已沿用上一帧 {len(copies)} 个椎体草稿（跳过 {skipped}）；"
            "微调后按 Ctrl+Enter 确认整帧"
        )

    def confirm_frame(self) -> None:
        if not self._require_idle("确认整帧"):
            return
        if self.session is None:
            return
        drafts = [
            measurement
            for measurement in self.session.frame.vertebrae.values()
            if measurement.review_state != "confirmed"
        ]
        draft_missing = [
            record
            for record in self.session.frame.missing.values()
            if record.review_state != "confirmed"
        ]
        if not drafts and not draft_missing:
            self.window.show_message("当前帧没有待确认的草稿")
            return
        self.checkpoint("确认整帧")

        def confirm_all() -> None:
            self._fill_edge_scores(list(self.session.frame.vertebrae.values()))
            for measurement in self.session.frame.vertebrae.values():
                if measurement.review_state != "confirmed":
                    measurement.review_state = "confirmed"
            for record in self.session.frame.missing.values():
                if record.review_state != "confirmed":
                    record.review_state = "confirmed"

        if not self._save_frame_mutation("确认整帧", confirm_all):
            return
        self._push()
        self.window.refresh_tree_marks()
        self.window.refresh_panels()
        self.window.show_message(
            f"已确认当前帧 {len(drafts) + len(draft_missing)} 个草稿"
        )

    def confirm_ai_drafts(self) -> None:
        if not self._require_idle("接受 AI 草稿"):
            return
        if self.session is None:
            return
        ai_drafts = [
            measurement
            for measurement in self.session.frame.vertebrae.values()
            if measurement.review_state != "confirmed"
            and str(measurement.source).lower().startswith("llm")
        ]
        ai_missing = [
            record
            for record in self.session.frame.missing.values()
            if record.review_state != "confirmed"
            and str(record.source).lower().startswith("llm")
        ]
        if not ai_drafts and not ai_missing:
            self.window.show_message("当前帧没有待确认的 AI 草稿")
            return
        self.checkpoint("接受 AI 草稿")

        def accept_ai() -> None:
            self._fill_edge_scores(ai_drafts)
            for measurement in ai_drafts:
                measurement.review_state = "confirmed"
            for record in ai_missing:
                record.review_state = "confirmed"

        if not self._save_frame_mutation("接受 AI 草稿", accept_ai):
            return
        self._push()
        self.window.refresh_tree_marks()
        self.window.refresh_panels()
        self.window.show_message(
            f"已接受当前帧 {len(ai_drafts) + len(ai_missing)} 个 AI 草稿"
        )

    def confirm_selected(self) -> None:
        if not self._require_idle("确认标注"):
            return
        if self.session is None or self.selected is None:
            self.window.show_message("请选择一个已标注椎体")
            return
        measurement = self.session.measurement(self.selected)
        record = self.session.missing_record(self.selected)
        if measurement is None and record is None:
            self.window.show_message("当前选中不是测量或缺失记录")
            return
        target = measurement if measurement is not None else record
        assert target is not None
        if target.review_state == "confirmed":
            self.window.show_message("该记录已经是确认状态")
            return
        self.checkpoint("确认草稿")

        def confirm_one() -> None:
            if measurement is not None:
                self._fill_edge_scores([measurement])
                measurement.review_state = "confirmed"
                self.session.frame.missing.pop(measurement.vertebra, None)
                self.session.frame.vertebrae[measurement.vertebra] = measurement
            else:
                assert record is not None
                record.review_state = "confirmed"
                self.session.frame.missing[record.vertebra] = record

        if not self._save_frame_mutation("确认标注", confirm_one):
            return
        self._push()
        self.window.refresh_tree_marks()
        self.window.refresh_panels()
        self.window.show_message(f"{self.selected} 已确认")

    def select_template(self, source_image: str) -> None:
        if self.session is None:
            return
        try:
            selected = self.session.select_template(self.vertebra, source_image)
        except OSError as exc:
            self.window.show_message(f"切换模板失败：{exc}")
            self.window.refresh_panels()
            return
        if not selected:
            self.window.show_message("没有找到该来源的模板")
            return
        self.window.refresh_panels()
        template = self.session.template(self.vertebra)
        if template is not None:
            self.window.show_message(
                f"{self.vertebra} 当前模板：{template.source_image} · v{template.version}"
            )

    def edit_template(self) -> None:
        if not self._ready():
            return
        if not self._require_idle("编辑模板"):
            return
        tpl = self.session.template(self.vertebra)
        if tpl is None:
            self.window.show_message(f"{self.vertebra} 还没有模板，请先创建模板")
            return
        source = self.session.store.rel(self.session.image_path)
        if source != tpl.source_image:
            self.window.show_message(
                f"该模板创建于 {tpl.source_image}，请打开该图像后再编辑轮廓"
            )
            return
        self.reset()
        self.points = [(float(x), float(y)) for x, y in tpl.contour]
        self._recompute_contour()
        self.mode = Mode.ENDPOINT_A
        self.window.show_hint(
            f"编辑 {self.vertebra} 模板轮廓 · 拖顶点微调 · Alt+点击边插入 · 点击上终板起点"
        )
        self._push()
        self.window.refresh_panels()

    def _begin_apply(self, tpl: Template, initial: Transform | None = None) -> None:
        width, height = self.view.image_size
        self.reset()
        self.template = tpl
        if initial is not None:
            lam = max(0.15, min(8.0, float(initial.lam)))
            self.transform = Transform(
                cx=float(initial.cx),
                cy=float(initial.cy),
                lam=lam,
                phi_deg=float(initial.phi_deg),
            )
        else:
            self.transform = Transform(cx=width * 0.5, cy=height * 0.5, lam=1.0, phi_deg=0.0)
        self.preview_sign = int(tpl.endplate.sign)
        self.template_radius = geometry.radius_from_centroid(tpl.contour_array(), tpl.centroid_array())
        self.mode = Mode.PLACE
        self.edit_vertebra = None
        self.window.show_hint("移动鼠标定位模板中心，单击放置；Esc 取消")
        self._push()
        self.window.refresh_panels()

    def _place(self, pos: QPointF) -> None:
        if self.transform is None:
            return
        self.transform.cx = float(pos.x())
        self.transform.cy = float(pos.y())
        self._snap_center()
        self.mode = Mode.TRANSFORM
        self.window.show_hint(
            "拖动轮廓平移；拖 R 手柄旋转；拖 S 手柄缩放；[ ] 缩放，, . 旋转；回车确认，Esc 取消"
        )
        self._push()
        self._refresh_guidance()

    def _apply_zoom(self) -> float:
        return max(self.view.overlay.view_scale, 1e-6)

    def _begin_transform_hit(self, pos: QPointF) -> bool:
        preview = self.state.preview
        if preview is None:
            return False
        p = np.array([pos.x(), pos.y()])
        rotate_handle, scale_handle, _ = handle_positions(preview)
        tolerance = 12.0 / self._apply_zoom()
        if np.linalg.norm(p - rotate_handle) <= tolerance:
            self.drag_kind = "rotate"
            return True
        if np.linalg.norm(p - scale_handle) <= tolerance:
            self.drag_kind = "scale"
            return True
        if geometry.point_in_polygon(p, preview.contour):
            self.drag_kind = "body"
            self.drag_offset = p - np.array(preview.centroid, dtype=float)
            return True
        self.drag_kind = None
        return False

    def _drag_transform(self, pos: QPointF) -> None:
        if self.transform is None or self.drag_kind is None:
            return
        self._clear_guidance()
        p = np.array([pos.x(), pos.y()])
        c = np.array([self.transform.cx, self.transform.cy])
        if self.drag_kind == "body":
            self.transform.cx = float(p[0] - self.drag_offset[0])
            self.transform.cy = float(p[1] - self.drag_offset[1])
            self._snap_center()
        elif self.drag_kind == "rotate":
            vec = p - c
            if np.linalg.norm(vec) > 1e-6:
                self.transform.phi_deg = _normalize_deg(
                    math.degrees(math.atan2(vec[1], vec[0])) + 90.0
                )
        elif self.drag_kind == "scale":
            vec = p - c
            lam = float(np.linalg.norm(vec) / max(1.6 * self.template_radius, 1e-6))
            self.transform.lam = max(0.15, min(8.0, lam))
        self._push()

    def _next_template_vertebra(self, after: str) -> str | None:
        if self.session is None:
            return None
        try:
            start = (VERTEBRAE.index(after) + 1) % len(VERTEBRAE)
        except ValueError:
            start = 0
        order = VERTEBRAE[start:] + VERTEBRAE[:start]
        for level in order:
            if (
                self.session.template(level) is not None
                and level not in self.session.frame.vertebrae
                and level not in self.session.frame.missing
            ):
                return level
        return None

    def _confirm_transform(self) -> None:
        if self.template is None or self.transform is None:
            return
        self.checkpoint("保存标注")
        measurement = Measurement.from_template(self.template, self.transform)
        measurement.review_state = "confirmed"
        measurement.sign = int(self.preview_sign)
        gray = self.window.image_gray()
        if gray is not None:
            measurement.edge_score = edge_score(gray, measurement.contour)
        if self.edit_vertebra is not None:
            measurement.vertebra = self.edit_vertebra
        if not self._persist(lambda: self.session.add_measurement(measurement), "保存标注"):
            return
        self.selected = measurement.vertebra
        self.vertebra = measurement.vertebra
        self.mode = Mode.IDLE
        self.template = None
        self.transform = None
        self.edit_vertebra = None
        self._push()
        self.window.refresh_tree_marks()
        self.window.refresh_panels()
        previous = self.window.previous_frame_measurement(measurement.vertebra)
        sign_warning = (
            previous is not None
            and previous.direction_status == "measured"
            and measurement.direction_status == "measured"
            and previous.sign != measurement.sign
        )
        next_level = self._next_template_vertebra(measurement.vertebra)
        if sign_warning:
            self.window.show_message(
                f"{measurement.vertebra} 已保存；方向与上一帧相反，已保留选中，"
                "按 F 反转（或确认无误后继续）"
            )
            return
        if next_level is not None:
            self.vertebra = next_level
            self.selected = None
            self._push()
            self.window.refresh_panels()
            self.window.show_message(
                f"{measurement.vertebra} 已保存；已切换到 {next_level}，按 T 应用模板"
            )
        else:
            self.window.show_message(
                f"{measurement.vertebra} 已保存：λ={measurement.transform.lam:.3f}，"
                f"θ={measurement.angle_deg:+.1f}°"
            )

    def edit_selected(self) -> None:
        if not self._require_idle("编辑标注"):
            return
        if self.session is None or self.selected is None:
            self.window.show_message("请先在右侧列表或画布上选择一个已标注椎体")
            return
        measurement = self.session.measurement(self.selected)
        if measurement is None:
            if self.session.missing_record(self.selected) is not None:
                self.window.show_message("该椎体已标记缺失；请先清除缺失再标注")
            else:
                self.window.show_message("当前帧没有该椎体的标注")
            return
        measurement_source = str(getattr(measurement, "template_source", "") or "")
        tpl = next(
            (
                candidate
                for candidate in self.session.template_variants_for(measurement.vertebra)
                if candidate.version == measurement.template_version
                and (
                    not measurement_source
                    or candidate.source_image.replace("\\", "/")
                    == measurement_source.replace("\\", "/")
                )
            ),
            None,
        )
        if tpl is None and measurement_source:
            tpl = next(
                (
                    candidate
                    for candidate in self.session.template_variants_for(measurement.vertebra)
                    if candidate.version == measurement.template_version
                ),
                None,
            )
        fallback_warning = False
        if tpl is None:
            tpl = self.session.template(measurement.vertebra)
            if tpl is None:
                self.window.show_message("缺少对应模板，无法重新编辑")
                return
            fallback_warning = True
            self.window.show_message("原模板版本不可用，将使用当前模板")
        if measurement.transform is not None:
            transform = Transform.from_dict(measurement.transform.to_dict())
        else:
            transform = Transform(
                cx=float(measurement.centroid[0]), cy=float(measurement.centroid[1]), lam=1.0, phi_deg=0.0
            )
        self.reset()
        self.template = tpl
        self.transform = transform
        self.preview_sign = int(measurement.sign)
        self.template_radius = geometry.radius_from_centroid(tpl.contour_array(), tpl.centroid_array())
        self.edit_vertebra = measurement.vertebra
        self.vertebra = measurement.vertebra
        self.mode = Mode.TRANSFORM
        hint = "编辑中：拖动/旋转/缩放，回车保存，Esc 取消"
        if fallback_warning:
            hint += "；原模板版本不可用，将使用当前模板"
        self.window.show_hint(hint)
        self._push()
        self.window.refresh_panels()

    # ------------------------------------------------------------------
    # selection / deletion / direction
    # ------------------------------------------------------------------
    def _measurement_at(self, pos: QPointF) -> str | None:
        if self.session is None:
            return None
        p = np.array([pos.x(), pos.y()])
        scale = self._apply_zoom()
        best = None
        best_dist = float("inf")
        for vertebra, measurement in self.session.frame.vertebrae.items():
            c = np.asarray(measurement.centroid, dtype=float)
            dist = float(np.linalg.norm(p - c))
            inside = geometry.point_in_polygon(p, measurement.contour)
            if (inside or dist <= 30.0 / scale) and dist < best_dist:
                best = vertebra
                best_dist = dist
        return best

    def _select_at(self, pos: QPointF) -> bool:
        best = self._measurement_at(pos)
        self.selected = best
        if best is not None:
            self.vertebra = best
        self._push()
        self.window.refresh_panels()
        return best is not None

    def on_context_menu(self, pos: QPointF, global_pos) -> bool:
        if self.mode is not Mode.IDLE or self.session is None:
            return False
        from PySide6.QtGui import QAction
        from PySide6.QtWidgets import QMenu

        found = self._measurement_at(pos)
        if found is not None:
            self.selected = found
            self.vertebra = found
            self._push()
            self.window.refresh_panels()
        menu = QMenu(self.view)
        if found is not None:
            edit = QAction("编辑标注", menu)
            edit.setShortcut("E")
            edit.triggered.connect(self.edit_selected)
            menu.addAction(edit)
            flip = QAction("反转方向", menu)
            flip.setShortcut("F")
            flip.triggered.connect(self.flip)
            menu.addAction(flip)
            menu.addSeparator()
            remove = QAction("删除标注", menu)
            remove.setShortcut("Del")
            remove.triggered.connect(self.delete_selected)
            menu.addAction(remove)
            menu.addSeparator()
        missing = QAction("标记缺失…", menu)
        missing.setShortcut("M")
        missing.triggered.connect(self.window.mark_missing)
        menu.addAction(missing)
        create = QAction("创建椎体模板", menu)
        create.setShortcut("C")
        create.triggered.connect(self.start_contour)
        menu.addAction(create)
        apply = QAction("应用模板", menu)
        apply.setShortcut("T")
        apply.setEnabled(self.session.template(self.vertebra) is not None)
        apply.triggered.connect(self.apply_template)
        menu.addAction(apply)
        menu.exec(global_pos)
        return True

    def apply_visibility(self, record: MissingRecord) -> None:
        if self.session is None:
            return
        existing = self.session.measurement(record.vertebra)
        if record.position == "measured":
            if existing is None:
                self.window.show_message("位置为已测量，但当前帧还没有该椎体标注；请先应用模板")
                return
            self.checkpoint("更新可见性")

            def update_visibility() -> None:
                existing.position_status = "measured"
                existing.direction_status = record.direction
                if record.direction == "measured":
                    existing.missing_reason = None
                    existing.missing_note = ""
                else:
                    existing.missing_reason = record.reason
                    existing.missing_note = record.note
                self.session.frame.missing.pop(record.vertebra, None)
                self.session.frame.vertebrae[record.vertebra] = existing

            if not self._save_frame_mutation("保存可见性", update_visibility):
                return
            self.selected = record.vertebra
            self.vertebra = record.vertebra
            self._push()
            self.window.refresh_tree_marks()
            self.window.refresh_panels()
            label = "方向缺失" if record.direction != "measured" else "可见性已更新"
            self.window.show_message(f"{record.vertebra} {label}")
            return
        self.checkpoint("标记缺失")
        if not self._persist(lambda: self.session.mark_missing(record), "标记缺失"):
            return
        self.selected = record.vertebra
        self.vertebra = record.vertebra
        self._push()
        self.window.refresh_tree_marks()
        self.window.refresh_panels()
        self.window.show_message(f"{record.vertebra} 已标记缺失（{record.reason}）")

    def apply_missing(self, record: MissingRecord) -> None:
        self.apply_visibility(record)

    def clear_visibility(self, vertebra: str) -> None:
        if self.session is None:
            return
        existing = self.session.measurement(vertebra)
        if existing is None:
            self.clear_missing(vertebra)
            return
        self.checkpoint("清除可见性标记")

        def clear_flags() -> None:
            existing.position_status = "measured"
            existing.direction_status = "measured"
            existing.missing_reason = None
            existing.missing_note = ""
            self.session.frame.missing.pop(vertebra, None)
            self.session.frame.vertebrae[vertebra] = existing

        if not self._save_frame_mutation("清除可见性", clear_flags):
            return
        self.selected = vertebra
        self._push()
        self.window.refresh_tree_marks()
        self.window.refresh_panels()
        self.window.show_message(f"{vertebra} 可见性标记已清除")

    def clear_missing(self, vertebra: str | None = None) -> None:
        if self.session is None:
            return
        target = vertebra or self.selected
        if target is None or self.session.missing_record(target) is None:
            self.window.show_message("当前椎体没有缺失标记")
            return
        self.checkpoint("清除缺失")
        if not self._persist(lambda: self.session.clear_missing(target), "清除缺失"):
            return
        self.selected = target
        self._push()
        self.window.refresh_tree_marks()
        self.window.refresh_panels()
        self.window.show_message(f"{target} 缺失标记已清除")

    def delete_selected(self) -> None:
        if not self._require_idle("删除标注"):
            return
        if self.session is None or self.selected is None:
            self.window.show_message("没有选中的椎体标注")
            return
        vertebra = self.selected
        if self.session.missing_record(vertebra) is not None:
            if not self.window.confirm("清除缺失", f"清除 {vertebra} 的缺失标记？"):
                return
            self.clear_missing(vertebra)
            return
        if not self.window.confirm("删除标注", f"删除 {vertebra} 在当前帧的标注？"):
            return
        self.checkpoint("删除标注")
        if not self._persist(lambda: self.session.remove_measurement(vertebra), "删除标注"):
            return
        self.selected = None
        self._push()
        self.window.refresh_tree_marks()
        self.window.refresh_panels()
        self.window.show_message(f"{vertebra} 的当前帧标注已删除")

    def flip(self) -> None:
        if self.mode is Mode.TEMPLATE_READY and self.draft is not None:
            self.draft.endplate.sign *= -1
            self._push()
            self.window.refresh_panels()
            return
        if self.mode in (Mode.PLACE, Mode.TRANSFORM):
            self.preview_sign *= -1
            self._push()
            return
        if self.selected is not None and self.session is not None:
            measurement = self.session.measurement(self.selected)
            if measurement is not None:
                if measurement.direction_status != "measured":
                    self.window.show_message("该椎体方向缺失，无法反转；请先清除方向缺失")
                    return
                self.checkpoint("反转方向")

                def flip_sign() -> None:
                    measurement.sign *= -1
                    self.session.frame.vertebrae[measurement.vertebra] = measurement

                if not self._save_frame_mutation("保存方向", flip_sign):
                    return
                self._push()
                self.window.refresh_panels()
                self.window.show_message(f"{measurement.vertebra} 方向已反转")

    def cancel(self) -> None:
        if self.mode is Mode.IDLE:
            return
        if self.has_unsaved_template and not self.window.confirm(
            "放弃模板", "模板尚未保存，确定放弃当前模板？"
        ):
            return
        was_edit = self.edit_vertebra
        self.reset()
        self.window.refresh_panels()
        self.window.show_hint("已取消" + ("编辑" if was_edit else ""))

    # ------------------------------------------------------------------
    # events
    # ------------------------------------------------------------------
    def _ready(self) -> bool:
        if self.session is None or self.session.image_path is None:
            self.window.show_message("请先打开一个对象和图像")
            return False
        return True

    def _require_idle(self, action: str) -> bool:
        if self.mode is Mode.IDLE:
            return True
        if self.has_unsaved_template:
            self._guard_unsaved_template()
        else:
            self.window.show_message(f"请先完成或取消当前操作，再{action}")
        return False

    def on_press(self, pos: QPointF, button, modifiers=Qt.NoModifier) -> bool:
        if not self._ready():
            return False
        if button == Qt.LeftButton:
            self._left_down = True
            if not (modifiers & Qt.AltModifier):
                self._suppress_release_pick = False
        if button == Qt.RightButton:
            if self.mode is Mode.CONTOUR:
                if self.points:
                    self.points.pop()
                    self.window.show_hint(
                        f"已退点，剩 {len(self.points)} 个点 · 双击/回车闭合"
                    )
                    self._push()
                return True
            if self.mode is not Mode.IDLE:
                self.cancel()
                return True
            return False
        if button != Qt.LeftButton:
            return False

        if self.mode is Mode.CONTOUR:
            width, height = self.view.image_size
            if not (0 <= pos.x() <= width and 0 <= pos.y() <= height):
                self.window.show_message("请在图像范围内点击")
                return True
            if len(self.points) >= 3:
                first = np.asarray(self.points[0])
                if float(np.linalg.norm(np.array([pos.x(), pos.y()]) - first)) <= 12.0 / self._apply_zoom():
                    self._suppress_release_pick = True
                    self._close_contour()
                    return True
            self.points.append((float(pos.x()), float(pos.y())))
            self.window.show_hint(
                f"已添加 {len(self.points)} 个点 · 双击/回车或点击起点闭合 · 右键退点"
            )
            self._push()
            return True
        if self.mode is Mode.ENDPOINT_A:
            if modifiers & Qt.AltModifier:
                self._suppress_release_pick = True
                if self.contour is None:
                    return True
                index, vertex_distance = geometry.nearest_vertex(
                    self.contour, (pos.x(), pos.y())
                )
                _, _, edge_distance = self._nearest_edge(pos)
                if vertex_distance <= max(2.0 / self._apply_zoom(), edge_distance):
                    self._delete_vertex(index)
                else:
                    self._insert_vertex(pos)
                return True
            self._begin_vertex_drag(pos)
            return True
        if self.mode is Mode.ENDPOINT_B:
            self._pick_endpoint(pos)
            return True
        if self.mode is Mode.PLACE:
            self._place(pos)
            return True
        if self.mode is Mode.TRANSFORM:
            self._begin_transform_hit(pos)
            return True
        if self.mode is Mode.IDLE:
            hit = self._select_at(pos)
            if (
                not hit
                and not self.session.frame.vertebrae
                and not self.session.frame.missing
            ):
                self.window.show_message(
                    "当前帧还没有标注：按 C 画轮廓，或按 T 应用模板；“显示”按钮只控制显示"
                )
            return hit
        return False

    def on_move(self, pos: QPointF) -> None:
        if self.session is None or self.session.image_path is None:
            return
        if self.mode is Mode.CONTOUR:
            self.cursor_pos = (float(pos.x()), float(pos.y()))
            self._push()
            return
        if self.mode is Mode.ENDPOINT_A and self.contour is not None:
            if self._left_down and self.vertex_drag_index is not None:
                self._drag_vertex(pos)
                return
            tolerance = self._vertex_tolerance()
            index, distance = geometry.nearest_vertex(
                self.contour, (pos.x(), pos.y())
            )
            new_hover = index if distance <= tolerance else None
            if new_hover != self.hover_index:
                self.hover_index = new_hover
                self._push()
            return
        if self.mode is Mode.PLACE and self.transform is not None:
            self.transform.cx = float(pos.x())
            self.transform.cy = float(pos.y())
            self._push()
            return
        if self.mode is Mode.TRANSFORM and self.drag_kind is not None:
            self._drag_transform(pos)
            return
        if self.mode is Mode.ENDPOINT_B and self.contour is not None:
            tolerance = 14.0 / self._apply_zoom()
            idx, dist = geometry.nearest_vertex(self.contour, (pos.x(), pos.y()))
            new_hover = idx if dist <= tolerance else None
            if new_hover != self.hover_index:
                self.hover_index = new_hover
                self._push()

    def on_release(self, pos: QPointF, button) -> None:
        if button != Qt.LeftButton:
            return
        self._left_down = False
        if self.mode is Mode.ENDPOINT_A:
            if self._suppress_release_pick:
                self._suppress_release_pick = False
                return
            if self.vertex_drag_index is not None:
                moved = self._finish_vertex_drag()
                if moved:
                    return
            self._pick_endpoint(pos)
            return
        if self.drag_kind is not None:
            self.drag_kind = None
            self._push()
            if self.mode is Mode.TRANSFORM:
                self._refresh_guidance()

    def on_double_click(self, pos: QPointF) -> bool:
        if self.mode is Mode.CONTOUR:
            if len(self.points) >= 2:
                last = np.asarray(self.points[-1])
                prev = np.asarray(self.points[-2])
                if np.linalg.norm(last - prev) < 3.0:
                    self.points.pop()
            self._suppress_release_pick = True
            self._close_contour()
            return True
        if self.mode is Mode.IDLE:
            if self._select_at(pos):
                self.edit_selected()
                return True
        return False

    def on_key(self, event) -> bool:
        key = event.key()
        modifiers = event.modifiers()
        if modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier):
            return False

        if key == Qt.Key_Escape:
            if self.mode is Mode.TEMPLATE_READY and self.has_unsaved_template:
                if not self.window.confirm(
                    "放弃模板", "模板尚未保存，确定放弃当前方向、返回轮廓调整？"
                ):
                    return True
            if self.mode in (Mode.ENDPOINT_B, Mode.TEMPLATE_READY):
                self.mode = Mode.ENDPOINT_A
                self.start_index = None
                self.hover_index = None
                self.draft = None
                self.arc_long = False
                self.window.show_hint(
                    "已返回轮廓调整 · 拖顶点微调 · Alt+点击边插入 · Alt+点击顶点删除"
                )
                self._push()
                self.window.refresh_panels()
                return True
            if self.mode is not Mode.IDLE:
                self.cancel()
                return True
            return False

        if self.mode is Mode.CONTOUR:
            if key in (Qt.Key_Return, Qt.Key_Enter):
                self._suppress_release_pick = True
                self._close_contour()
                return True
            if key == Qt.Key_Backspace:
                if self.points:
                    self.points.pop()
                    self._push()
                return True
            return False

        if self.mode in (Mode.ENDPOINT_A, Mode.ENDPOINT_B):
            if key in (Qt.Key_Tab, Qt.Key_X):
                self._toggle_arc()
                return True
            if key in (Qt.Key_Return, Qt.Key_Enter) and self.mode is Mode.ENDPOINT_A:
                self.window.show_message("请先在轮廓上点击上终板的两个端点")
                return True
            return False

        if self.mode is Mode.TEMPLATE_READY:
            if key in (Qt.Key_Return, Qt.Key_Enter):
                self._save_draft_template()
                return True
            if key == Qt.Key_F:
                self.flip()
                return True
            return False

        if self.mode in (Mode.PLACE, Mode.TRANSFORM):
            if key in (Qt.Key_Return, Qt.Key_Enter):
                advance = bool(event.modifiers() & Qt.ShiftModifier)
                self._confirm_transform()
                if advance and self.mode is Mode.IDLE:
                    self.window.step_image(1)
                return True
            if key == Qt.Key_F:
                self.flip()
                return True
            if key == Qt.Key_A:
                self.apply_guidance()
                return True
            if key in (Qt.Key_Left, Qt.Key_Right, Qt.Key_Up, Qt.Key_Down):
                if self.transform is not None:
                    self._clear_guidance()
                    step = 10.0 if event.modifiers() & Qt.ShiftModifier else 1.0
                    if key == Qt.Key_Left:
                        self.transform.cx -= step
                    elif key == Qt.Key_Right:
                        self.transform.cx += step
                    elif key == Qt.Key_Up:
                        self.transform.cy -= step
                    else:
                        self.transform.cy += step
                    self._push()
                return True
            if key == Qt.Key_BracketLeft:
                self._scale_step(0.99)
                return True
            if key == Qt.Key_BracketRight:
                self._scale_step(1.01)
                return True
            if key == Qt.Key_Comma:
                self._rotate_step(-1.0)
                return True
            if key == Qt.Key_Period:
                self._rotate_step(1.0)
                return True
            return False

        if self.mode is Mode.IDLE:
            if key in KEY_TO_VERTEBRA:
                self.set_vertebra(KEY_TO_VERTEBRA[key])
                return True
            if key == Qt.Key_C:
                self.start_contour()
                return True
            if key == Qt.Key_T:
                self.apply_template()
                return True
            if key == Qt.Key_E:
                self.edit_selected()
                return True
            if key == Qt.Key_Delete:
                self.delete_selected()
                return True
            if key == Qt.Key_F and self.selected is not None:
                self.flip()
                return True
            if key == Qt.Key_Left:
                self.window.step_image(-1)
                return True
            if key == Qt.Key_Right:
                self.window.step_image(1)
                return True
            if key == Qt.Key_I:
                self.window.toggle_invert()
                return True
            if key == Qt.Key_H:
                self.window.toggle_overlay()
                return True
            if key == Qt.Key_N:
                self.window.goto_next_unannotated()
                return True
            if key == Qt.Key_M:
                self.window.mark_missing()
                return True
            if key == Qt.Key_G:
                self.window.toggle_crosshair()
                return True
            return False
        return False

    def _scale_step(self, factor: float) -> None:
        if self.transform is None:
            return
        self._clear_guidance()
        self.transform.lam = max(0.15, min(8.0, self.transform.lam * factor))
        self._push()

    def set_lambda(self, value: float) -> None:
        if self.transform is None or self.mode not in (Mode.PLACE, Mode.TRANSFORM):
            self.window.show_message("先应用模板或进入调整模式，再设置 λ")
            return
        self._clear_guidance()
        self.transform.lam = max(0.15, min(8.0, float(value)))
        self._push()

    def _rotate_step(self, delta: float) -> None:
        if self.transform is None:
            return
        self._clear_guidance()
        self.transform.phi_deg = _normalize_deg(self.transform.phi_deg + delta)
        self._push()

    def on_leave(self) -> None:
        changed = False
        if self.drag_kind is None and self.mode is Mode.ENDPOINT_B:
            self.hover_index = None
            changed = True
        if self.cursor_pos is not None:
            self.cursor_pos = None
            changed = True
        if changed:
            self._push()

