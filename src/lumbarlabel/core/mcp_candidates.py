"""Candidate transforms, geometry parsing and adjustment helpers (read-only)."""
from __future__ import annotations

import math
from typing import Any, Sequence

import numpy as np

from . import geometry
from .models import Template, VERTEBRAE


def _finite_number(value, name: str, context: str = "") -> float:
    try:
        number = float(value)
    except (TypeError, ValueError) as exc:
        raise ValueError(f"{context + ': ' if context else ''}{name} must be numeric") from exc
    if not math.isfinite(number):
        raise ValueError(f"{context + ': ' if context else ''}{name} must be finite")
    return number


def _normalize_transform(
    cx, cy, lam, phi_deg, *, context: str = ""
) -> tuple[float, float, float, float]:
    cx_f = _finite_number(cx, "cx", context)
    cy_f = _finite_number(cy, "cy", context)
    lam_f = _finite_number(lam, "lam", context)
    phi_f = _finite_number(phi_deg, "phi_deg", context)
    if lam_f <= 0:
        raise ValueError(f"{context + ': ' if context else ''}lam must be > 0")
    lam_f = max(0.15, min(8.0, lam_f))
    return cx_f, cy_f, lam_f, phi_f


def _normalize_sign(sign, default: int, *, context: str = "") -> int:
    if sign is None:
        return int(default)
    try:
        value = int(sign)
    except (TypeError, ValueError) as exc:
        raise ValueError(f"{context + ': ' if context else ''}sign must be +1 or -1") from exc
    if value not in (-1, 1):
        raise ValueError(f"{context + ': ' if context else ''}sign must be +1 or -1")
    return value


def candidate_from_bbox(
    bbox: Sequence[float],
    template: Template,
    endplate_angle_deg: float | None = None,
    *,
    context: str = "",
) -> dict:
    """Resolve an image-space bounding box into standard template parameters.

    Parameters
    ----------
    bbox:
        ``[x0, y0, x1, y1]`` in original image pixels (x right, y down),
        the approximate axis-aligned outer box of the target vertebral body.
        ``x1 > x0`` and ``y1 > y0`` are required.
    template:
        Template whose contour and endplate angle define the transform.
    endplate_angle_deg:
        Optional target upper-endplate line direction in degrees, with the
        same undirected-line convention as ``template.endplate.angle_deg``.
        It may be any finite angle and is wrapped internally.  When omitted,
        the target rotation ``phi_deg`` defaults to 0.

    Formula
    -------
    * ``cx = (x0 + x1) / 2``, ``cy = (y0 + y1) / 2``.
    * ``phi_deg = geometry.wrap_deg(endplate_angle_deg - template.endplate.angle_deg)``
      when ``endplate_angle_deg`` is given, otherwise ``0``.
    * Rotate the template contour around its centroid by ``phi_deg`` (no
      scale) and take the width/height ``(tw, th)`` of its axis-aligned
      bounding box.  Let the target box be ``w = x1 - x0``, ``h = y1 - y0``.
      The least-squares fit minimizing ``(lam*tw - w)^2 + (lam*th - h)^2``
      is::

          lam = (w*tw + h*th) / (tw**2 + th**2)

      The result is finally passed through the same validation/clamping
      (finite numbers, ``lam`` clipped to ``[0.15, 8.0]``) as explicit
      ``cx/cy/lam/phi_deg`` candidates.
    """
    prefix = f"{context + ': ' if context else ''}"
    if isinstance(bbox, (str, bytes)):
        raise ValueError(f"{prefix}bbox must be a list of 4 numbers [x0, y0, x1, y1]")
    try:
        values = list(bbox)
    except TypeError as exc:
        raise ValueError(
            f"{prefix}bbox must be a list of 4 numbers [x0, y0, x1, y1]"
        ) from exc
    if len(values) != 4:
        raise ValueError(
            f"{prefix}bbox must contain 4 numbers [x0, y0, x1, y1], got {len(values)}"
        )
    x0, y0, x1, y1 = (
        _finite_number(v, name, context)
        for v, name in zip(values, ("bbox x0", "bbox y0", "bbox x1", "bbox y1"))
    )
    width = x1 - x0
    height = y1 - y0
    if width <= 0 or height <= 0:
        raise ValueError(
            f"{prefix}bbox must satisfy x1 > x0 and y1 > y0; got {values}"
        )

    angle = None
    if endplate_angle_deg is not None:
        angle = _finite_number(
            endplate_angle_deg, "endplate_angle_deg", context
        )
        phi = geometry.wrap_deg(angle - float(template.endplate.angle_deg))
    else:
        phi = 0.0

    local = geometry.similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        (0.0, 0.0),
        1.0,
        phi,
    )
    low = local.min(axis=0)
    high = local.max(axis=0)
    tw = float(high[0] - low[0])
    th = float(high[1] - low[1])
    if tw <= 1e-9 or th <= 1e-9:
        raise ValueError(f"{prefix}template has degenerate bounding box")
    lam_raw = (width * tw + height * th) / (tw * tw + th * th)
    cx = 0.5 * (x0 + x1)
    cy = 0.5 * (y0 + y1)
    cx_f, cy_f, lam_f, phi_f = _normalize_transform(
        cx, cy, lam_raw, phi, context=context
    )
    return {
        "cx": cx_f,
        "cy": cy_f,
        "lam": lam_f,
        "phi_deg": phi_f,
        "bbox": [x0, y0, x1, y1],
        "endplate_angle_deg": angle,
        "lam_raw": float(lam_raw),
        "lam_clamped": bool(abs(lam_f - lam_raw) > 1e-9),
        "input_mode": "bbox",
    }


def candidate_from_quad(
    quad: Sequence[Sequence[float]],
    template: Template,
    endplate_angle_deg: float | None = None,
    *,
    context: str = "",
) -> dict:
    """Fit a similarity transform from four approximate vertebral body corners.

    ``quad`` order is expected to be
    ``[superior-anterior, superior-posterior, inferior-posterior, inferior-anterior]``
    in image pixels.  The superior/bottom edges define the target endplate
    direction; width/height ratios are fitted to the template's endplate-aligned
    bounding box by least squares.  An optional ``endplate_angle_deg`` overrides
    the angle estimated from the quad's superior/inferior edges.
    """
    prefix = f"{context + ': ' if context else ''}"
    if isinstance(quad, (str, bytes)):
        raise ValueError(f"{prefix}quad must be 4 points [[x,y], ...]")
    try:
        rows = list(quad)
    except TypeError as exc:
        raise ValueError(f"{prefix}quad must be 4 points [[x,y], ...]") from exc
    if len(rows) != 4:
        raise ValueError(f"{prefix}quad must contain exactly 4 points, got {len(rows)}")
    points = []
    for index, point in enumerate(rows):
        if isinstance(point, (str, bytes)):
            raise ValueError(f"{prefix}quad point {index} must be [x, y]")
        try:
            coords = list(point)
        except TypeError as exc:
            raise ValueError(f"{prefix}quad point {index} must be [x, y]") from exc
        if len(coords) != 2:
            raise ValueError(f"{prefix}quad point {index} must be [x, y]")
        points.append(
            (
                _finite_number(coords[0], f"quad[{index}].x", context),
                _finite_number(coords[1], f"quad[{index}].y", context),
            )
        )
    q0, q1, q2, q3 = points
    center_x = sum(p[0] for p in points) / 4.0
    center_y = sum(p[1] for p in points) / 4.0
    top = (q1[0] - q0[0], q1[1] - q0[1])
    bottom = (q2[0] - q3[0], q2[1] - q3[1])
    left = (q3[0] - q0[0], q3[1] - q0[1])
    right = (q2[0] - q1[0], q2[1] - q1[1])
    width = 0.5 * (math.hypot(*top) + math.hypot(*bottom))
    height = 0.5 * (math.hypot(*left) + math.hypot(*right))
    if width <= 1e-6 or height <= 1e-6:
        raise ValueError(f"{prefix}quad has degenerate width/height")
    if endplate_angle_deg is not None:
        target_angle = _finite_number(
            endplate_angle_deg, "endplate_angle_deg", context
        )
    else:
        angles = []
        for vector in (top, bottom):
            if math.hypot(*vector) > 1e-6:
                angles.append(math.atan2(vector[1], vector[0]))
        if not angles:
            target_angle = 0.0
        else:
            sum_c = sum(math.cos(2.0 * a) for a in angles)
            sum_s = sum(math.sin(2.0 * a) for a in angles)
            target_angle = math.degrees(0.5 * math.atan2(sum_s, sum_c))
    target_angle = float(geometry.wrap_deg(target_angle))
    phi = geometry.wrap_deg(target_angle - float(template.endplate.angle_deg))
    # Canonical template dimensions with endplate aligned horizontally.
    aligned = geometry.similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        (0.0, 0.0),
        1.0,
        -float(template.endplate.angle_deg),
    )
    low = aligned.min(axis=0)
    high = aligned.max(axis=0)
    tw = float(high[0] - low[0])
    th = float(high[1] - low[1])
    if tw <= 1e-9 or th <= 1e-9:
        raise ValueError(f"{prefix}template has degenerate bounding box")
    lam_raw = (width * tw + height * th) / (tw * tw + th * th)
    cx_f, cy_f, lam_f, phi_f = _normalize_transform(
        center_x, center_y, lam_raw, phi, context=context
    )
    xs = [p[0] for p in points]
    ys = [p[1] for p in points]
    return {
        "cx": cx_f,
        "cy": cy_f,
        "lam": lam_f,
        "phi_deg": phi_f,
        "bbox": [min(xs), min(ys), max(xs), max(ys)],
        "quad": [[float(x), float(y)] for x, y in points],
        "endplate_angle_deg": target_angle,
        "lam_raw": float(lam_raw),
        "lam_clamped": bool(abs(lam_f - lam_raw) > 1e-9),
        "input_mode": "quad",
    }


def candidate_from_endplate_points(
    points: Sequence[Sequence[float]],
    template: Template,
    *,
    context: str = "",
) -> dict:
    """Derive full similarity transform from the two endpoints of the upper endplate.

    ``points`` = ``[[x1, y1], [x2, y2]]`` in original image pixels, the two
    visible ends of the superior endplate.  The template endplate arc endpoints
    define a chord; the target chord gives ``lam`` (chord length ratio) and
    ``phi_deg`` (line angle difference, wrapped to [-90, 90], so endpoint order
    reversal yields the same transform).  The template centroid offset from the
    template arc midpoint is transformed the same way to obtain ``cx/cy``.
    This avoids asking the model to estimate absolute angles or lam directly.
    """
    prefix = f"{context + ': ' if context else ''}"
    if isinstance(points, (str, bytes)):
        raise ValueError(f"{prefix}endplate_points must be 2 points [[x1,y1],[x2,y2]]")
    try:
        rows = list(points)
    except TypeError as exc:
        raise ValueError(
            f"{prefix}endplate_points must be 2 points [[x1,y1],[x2,y2]]"
        ) from exc
    if len(rows) != 2:
        raise ValueError(
            f"{prefix}endplate_points must contain exactly 2 points, got {len(rows)}"
        )
    coords = []
    for index, point in enumerate(rows):
        if isinstance(point, (str, bytes)):
            raise ValueError(f"{prefix}endplate_points[{index}] must be [x, y]")
        try:
            pair = list(point)
        except TypeError as exc:
            raise ValueError(f"{prefix}endplate_points[{index}] must be [x, y]") from exc
        if len(pair) != 2:
            raise ValueError(f"{prefix}endplate_points[{index}] must be [x, y]")
        coords.append(
            (
                _finite_number(pair[0], f"endplate_points[{index}].x", context),
                _finite_number(pair[1], f"endplate_points[{index}].y", context),
            )
        )
    p1, p2 = coords
    target_chord = np.array([p2[0] - p1[0], p2[1] - p1[1]], dtype=float)
    target_len = float(np.linalg.norm(target_chord))
    if target_len < 1e-6:
        raise ValueError(f"{prefix}endplate_points must be distinct points")
    arc = np.asarray(template.endplate.arc_points, dtype=float)
    if arc.ndim != 2 or len(arc) < 2:
        raise ValueError(f"{prefix}template has no endplate arc points")
    t1, t2 = arc[0], arc[-1]
    template_chord = np.asarray(t2 - t1, dtype=float)
    template_len = float(np.linalg.norm(template_chord))
    if template_len < 1e-6:
        raise ValueError(f"{prefix}template endplate arc chord is degenerate")
    template_angle = math.degrees(math.atan2(template_chord[1], template_chord[0]))
    target_angle = math.degrees(math.atan2(target_chord[1], target_chord[0]))
    phi = geometry.wrap_deg(target_angle - template_angle)
    lam_raw = target_len / template_len
    phi_rad = math.radians(float(phi))
    rot = np.array(
        [
            [math.cos(phi_rad), -math.sin(phi_rad)],
            [math.sin(phi_rad), math.cos(phi_rad)],
        ]
    )
    template_mid = 0.5 * (t1 + t2)
    target_mid = np.array([(p1[0] + p2[0]) / 2.0, (p1[1] + p2[1]) / 2.0])
    offset = template.centroid_array() - template_mid
    target_centroid = target_mid + (rot @ offset) * lam_raw
    cx_f, cy_f, lam_f, phi_f = _normalize_transform(
        target_centroid[0], target_centroid[1], lam_raw, phi, context=context
    )
    tilt = geometry.wrap_deg(
        float(template.endplate.angle_deg) + float(phi_f)
    )
    return {
        "cx": cx_f,
        "cy": cy_f,
        "lam": lam_f,
        "phi_deg": phi_f,
        "endplate_points": [[p1[0], p1[1]], [p2[0], p2[1]]],
        "endplate_angle_deg": float(tilt),
        "target_endplate_line_angle_deg": float(geometry.wrap_deg(target_angle)),
        "bbox": None,
        "lam_raw": float(lam_raw),
        "lam_clamped": bool(abs(lam_f - lam_raw) > 1e-9),
        "input_mode": "endplate_points",
    }


def _resolve_candidate(
    candidate: dict,
    template: Template,
    *,
    context: str = "",
) -> dict:
    """Validate one candidate and resolve it to canonical transform params.

    Accepts either ``{cx, cy, lam, phi_deg}`` (``endplate_angle_deg`` may
    replace ``phi_deg``) or ``{bbox, optional endplate_angle_deg}``.  Mixing
    both input styles is rejected to avoid silently ignoring a field.
    """
    if not isinstance(candidate, dict):
        raise ValueError(f"{context + ': ' if context else ''}candidate must be an object")
    prefix = f"{context + ': ' if context else ''}"
    allowed_keys = {
        "vertebra",
        "cx",
        "cy",
        "lam",
        "phi_deg",
        "sign",
        "template_version",
        "template_source",
        "bbox",
        "quad",
        "endplate_points",
        "endplate_angle_deg",
        "label",
        "color",
        "detail",
        "width",
        "source",
        # diagnostic fields returned by track_from_previous; accepted so pending
        # candidates can be passed straight into render_frame/save_drafts
        "confidence",
        "min_confidence",
        "mean_confidence",
        "low_confidence",
        "trusted",
        "chain_broken",
        "geometry_warning",
        "anchor_frame",
        "anchor_direction",
        "anchor_review_state",
        "anchor_source",
        "anchor_is_draft",
        "frames_tracked",
        "max_step_px",
        "max_step_scale_pct",
        "max_step_rot_deg",
        "lam_drift_ratio",
        # read-only metadata accepted when passing previous outputs back in
        "deltas",
        "angle_deg",
        "area_px2",
        "contour_bbox",
        "input_mode",
        "lam_clamped",
        "lam_raw",
        "resolution",
        "template",
        "warnings",
        "is_seed",
        "seed_vertebra",
        "source_image",
    }
    unknown = sorted(k for k in candidate if k not in allowed_keys)
    if unknown:
        hints = {
            "version": "template_version",
            "template": "template_version",
            "source_image": "template_source",
            "rotation": "phi_deg",
            "rotate": "phi_deg",
            "theta": "phi_deg",
            "angle_deg": "endplate_angle_deg",
            "scale": "lam",
            "center": "cx, cy",
        }
        hint_text = "; ".join(
            f"{key} -> {hints[key]}" for key in unknown if key in hints
        )
        raise ValueError(
            f"{prefix}unknown candidate field(s): {', '.join(unknown)}"
            + (f" ({hint_text})" if hint_text else "")
            + f"; allowed: {', '.join(sorted(allowed_keys))}"
        )
    has_bbox = candidate.get("bbox") is not None
    has_quad = candidate.get("quad") is not None
    has_endplate = candidate.get("endplate_points") is not None
    present = [
        key
        for key in ("cx", "cy", "lam", "phi_deg")
        if candidate.get(key) is not None
    ]
    angle = candidate.get("endplate_angle_deg")
    modes = sum((bool(has_bbox), bool(has_quad), bool(has_endplate)))
    if modes > 1:
        raise ValueError(f"{prefix}provide only one of bbox / quad / endplate_points")
    if modes >= 1:
        if present:
            kind = (
                "bbox"
                if has_bbox
                else "quad"
                if has_quad
                else "endplate_points"
            )
            raise ValueError(
                f"{prefix}provide either {kind} (+ optional endplate_angle_deg) "
                f"or cx/cy/lam/phi_deg, not both (got {', '.join(present)} with {kind})"
            )
        if has_endplate:
            if angle is not None:
                raise ValueError(
                    f"{prefix}endplate_points already defines the endplate angle; "
                    "do not pass endplate_angle_deg"
                )
            resolved = candidate_from_endplate_points(
                candidate["endplate_points"], template, context=context
            )
        elif has_quad:
            resolved = candidate_from_quad(
                candidate["quad"], template, angle, context=context
            )
        else:
            resolved = candidate_from_bbox(
                candidate["bbox"], template, angle, context=context
            )
    else:
        if angle is not None and candidate.get("phi_deg") is not None:
            raise ValueError(
                f"{prefix}provide either phi_deg or endplate_angle_deg, not both"
            )
        for key in ("cx", "cy", "lam"):
            if candidate.get(key) is None:
                raise ValueError(
                    f"{prefix}missing field {key!r} (provide bbox/quad or cx/cy/lam/phi_deg)"
                )
        phi_value = candidate.get("phi_deg")
        if phi_value is None:
            if angle is None:
                raise ValueError(
                    f"{prefix}missing field 'phi_deg' "
                    "(provide bbox/quad, phi_deg, or endplate_angle_deg)"
                )
            angle_f = _finite_number(angle, "endplate_angle_deg", context)
            phi_value = geometry.wrap_deg(
                angle_f - float(template.endplate.angle_deg)
            )
        cx, cy, lam, phi = _normalize_transform(
            candidate["cx"],
            candidate["cy"],
            candidate["lam"],
            phi_value,
            context=context,
        )
        resolved = {
            "cx": cx,
            "cy": cy,
            "lam": lam,
            "phi_deg": phi,
            "bbox": None,
            "endplate_angle_deg": (
                _finite_number(angle, "endplate_angle_deg", context)
                if angle is not None
                else None
            ),
            "lam_raw": lam,
            "lam_clamped": False,
            "input_mode": "transform",
        }
    resolved["sign"] = _normalize_sign(
        candidate.get("sign"), template.endplate.sign, context=context
    )
    resolved["vertebra"] = template.vertebra
    resolved["template_version"] = int(template.version)
    resolved["template_source"] = template.source_image
    return resolved


def adjust_candidate(
    candidate: dict,
    dx: float = 0.0,
    dy: float = 0.0,
    scale_factor: float = 1.0,
    rotate_deg: float = 0.0,
) -> dict:
    """Apply relative adjustments to a standard candidate (pure, no I/O).

    ``cx += dx``, ``cy += dy``, ``lam = clip(lam * scale_factor, 0.15, 8.0)``
    and ``phi_deg = wrap_deg(phi_deg + rotate_deg)``.  Template selection and
    sign fields from the input are preserved so the result can be fed
    directly back into ``render_frame`` / ``render_vertebra`` / ``save_drafts``.
    The returned ``deltas`` dict reports both requested and actual changes,
    including whether ``lam`` was clamped.
    """
    if not isinstance(candidate, dict):
        raise ValueError("candidate must be an object")
    vertebra = str(candidate.get("vertebra", ""))
    if vertebra not in VERTEBRAE:
        raise ValueError(f"invalid vertebra: {vertebra!r}")
    for key in ("cx", "cy", "lam", "phi_deg"):
        if candidate.get(key) is None:
            raise ValueError(f"candidate missing field {key!r}")
    cx, cy, lam, phi = _normalize_transform(
        candidate["cx"],
        candidate["cy"],
        candidate["lam"],
        candidate["phi_deg"],
        context="candidate",
    )
    dx_f = _finite_number(dx, "dx")
    dy_f = _finite_number(dy, "dy")
    scale_f = _finite_number(scale_factor, "scale_factor")
    if scale_f <= 0:
        raise ValueError("scale_factor must be > 0")
    rotate_f = _finite_number(rotate_deg, "rotate_deg")
    new_cx = cx + dx_f
    new_cy = cy + dy_f
    lam_unclamped = lam * scale_f
    lam_clamped = not (0.15 <= lam_unclamped <= 8.0)
    new_lam = max(0.15, min(8.0, lam_unclamped))
    new_phi = geometry.wrap_deg(phi + rotate_f)
    result: dict[str, Any] = {
        "vertebra": vertebra,
        "cx": round(float(new_cx), 4),
        "cy": round(float(new_cy), 4),
        "lam": round(float(new_lam), 6),
        "phi_deg": round(float(new_phi), 4),
        "deltas": {
            "dx": dx_f,
            "dy": dy_f,
            "scale_factor": scale_f,
            "rotate_deg": rotate_f,
            "cx_before": round(float(cx), 4),
            "cy_before": round(float(cy), 4),
            "lam_before": round(float(lam), 6),
            "phi_deg_before": round(float(phi), 4),
            "lam_effective_scale": round(float(new_lam / lam), 6),
            "phi_delta_effective": round(
                float((new_phi - phi + 180.0) % 360.0 - 180.0), 4
            ),
            "lam_clamped": bool(lam_clamped),
        },
    }
    if "sign" in candidate and candidate.get("sign") is not None:
        result["sign"] = _normalize_sign(candidate.get("sign"), 1, context="candidate")
    for key in ("template_version", "template_source"):
        if key in candidate:
            result[key] = candidate[key]
    for key in ("color", "label", "detail", "width"):
        if key in candidate:
            result[key] = candidate[key]
    return result
