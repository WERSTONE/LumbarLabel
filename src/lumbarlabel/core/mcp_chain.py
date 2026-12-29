"""Template-atlas based chain initialization proposals (read-only)."""
from __future__ import annotations

import math
from typing import Sequence

import numpy as np

from . import geometry
from .models import Template, VERTEBRAE
from .session import Session
from .mcp_candidates import (
    _normalize_sign,
    _normalize_transform,
    _resolve_candidate,
)
from .mcp_data import (
    _pick_template,
    _resolve_frame,
    _resolve_series,
    resolve_subject,
)

def propose_chain_from_seed(
    subject: str,
    series: str,
    frame: str,
    vertebra: str,
    *,
    candidate: dict | None = None,
    cx: float | None = None,
    cy: float | None = None,
    lam: float | None = None,
    phi_deg: float | None = None,
    sign: int | None = None,
    template_version: int | None = None,
    template_source: str | None = None,
    data_root: str | None = None,
) -> dict:
    """Propose rough placements for all vertebrae from one confident seed vertebra.

    All templates that share the seed template's ``source_image`` live in the
    same source-image coordinate frame, so applying the seed's similarity
    transform to the other templates' centroids preserves their relative
    layout (including the curve of the spine).  Only templates are read; frame
    annotations are never accessed, so this is safe in blind mode.  Posture and
    per-level angles may differ from the anchor source image — always render and
    visually verify/adjust before saving.
    """
    if vertebra not in VERTEBRAE:
        raise ValueError(f"unknown vertebra: {vertebra}")
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    session = Session(root)
    if isinstance(candidate, dict):
        if template_version is None:
            template_version = candidate.get("template_version")
        if template_source is None:
            template_source = candidate.get("template_source")
    seed_template = _pick_template(
        session, vertebra, template_version, template_source
    )
    if candidate is not None:
        if not isinstance(candidate, dict):
            raise ValueError("candidate must be an object")
        seed_cand = dict(candidate)
        seed_cand.setdefault("vertebra", vertebra)
        resolved = _resolve_candidate(
            seed_cand, seed_template, context=f"seed candidate ({vertebra})"
        )
        seed_cx = resolved["cx"]
        seed_cy = resolved["cy"]
        seed_lam = resolved["lam"]
        seed_phi = resolved["phi_deg"]
        seed_sign = resolved["sign"]
    else:
        for name, value in (
            ("cx", cx),
            ("cy", cy),
            ("lam", lam),
            ("phi_deg", phi_deg),
        ):
            if value is None:
                raise ValueError(
                    f"provide candidate or explicit cx/cy/lam/phi_deg (missing {name})"
                )
        seed_cx, seed_cy, seed_lam, seed_phi = _normalize_transform(
            cx, cy, lam, phi_deg, context=f"seed ({vertebra})"
        )
        seed_sign = _normalize_sign(
            sign, seed_template.endplate.sign, context=f"seed ({vertebra})"
        )
    angle = geometry.wrap_deg(
        float(seed_template.endplate.angle_deg) + float(seed_phi)
    )
    phi_rad = math.radians(float(seed_phi))
    c, s_ang = math.cos(phi_rad), math.sin(phi_rad)
    rot = np.array([[c, -s_ang], [s_ang, c]], dtype=float)
    seed_center = seed_template.centroid_array()
    source_image = seed_template.source_image
    candidates = []
    skipped = []
    for level in VERTEBRAE:
        variants = session.template_variants_for(level)
        same_source = [
            item
            for item in variants
            if item.source_image == source_image
        ]
        if not same_source:
            skipped.append(level)
            continue
        template = next(
            (item for item in same_source if item.version == seed_template.version),
            same_source[0],
        )
        delta = np.asarray(template.centroid, dtype=float) - seed_center
        target_delta = (rot @ delta) * seed_lam
        pred_cx = float(seed_cx + target_delta[0])
        pred_cy = float(seed_cy + target_delta[1])
        pred_angle = geometry.wrap_deg(
            float(template.endplate.angle_deg) + float(seed_phi)
        )
        candidates.append(
            {
                "vertebra": level,
                "cx": round(pred_cx, 4),
                "cy": round(pred_cy, 4),
                "lam": round(float(seed_lam), 6),
                "phi_deg": round(float(seed_phi), 4),
                "angle_deg": round(float(pred_angle), 4),
                "sign": int(
                    seed_sign if level == vertebra else template.endplate.sign
                ),
                "template_version": int(template.version),
                "template_source": template.source_image,
                "input_mode": "chain_seed",
                "is_seed": level == vertebra,
            }
        )
    return {
        "found": bool(candidates),
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "seed_vertebra": vertebra,
        "source_image": source_image,
        "candidates": candidates,
        "skipped": skipped,
        "note": (
            "proposed by mapping template atlas geometry through the seed transform; "
            "relative layout is preserved but posture/angles may differ — render and "
            "visually adjust every vertebra before saving"
        ),
    }


def propose_chain_from_seeds(
    subject: str,
    series: str,
    frame: str,
    seeds: Sequence[dict],
    *,
    template_version: int | None = None,
    template_source: str | None = None,
    data_root: str | None = None,
) -> dict:
    """Propose rough placements for all vertebrae from two or more seed candidates.

    Fits a similarity transform from template source coordinates (seed
    template centroids) to the seed target centroids and fits a linear
    per-level rotation trend from the seed phi values. Only templates are read;
    frame annotations are never accessed (blind-safe). Always verify/adjust the
    proposals visually — posture changes are non-rigid and angles may differ.
    """
    if not seeds:
        raise ValueError("seeds must not be empty")
    root = resolve_subject(subject, data_root)
    entry = _resolve_series(root, series)
    image_path = _resolve_frame(entry, frame)
    session = Session(root)
    resolved_seeds: list[tuple[str, dict, Template]] = []
    for index, seed in enumerate(seeds):
        if not isinstance(seed, dict):
            raise ValueError(f"seed {index} must be an object")
        level = str(seed.get("vertebra", ""))
        if level not in VERTEBRAE:
            raise ValueError(f"seed {index} has invalid vertebra: {level!r}")
        tpl = _pick_template(
            session,
            level,
            seed.get("template_version", template_version),
            seed.get("template_source", template_source),
        )
        resolved = _resolve_candidate(
            seed, tpl, context=f"seed {index} ({level})"
        )
        resolved_seeds.append((level, resolved, tpl))
    if not resolved_seeds:
        raise ValueError("no usable seeds")
    source_image = resolved_seeds[0][2].source_image
    resolved_seeds = [
        item for item in resolved_seeds if item[2].source_image == source_image
    ]
    if not resolved_seeds:
        raise ValueError("seeds must share the same template source_image")

    # Fit similarity mapping template source coordinates -> target coordinates.
    source_pts = np.array([item[2].centroid for item in resolved_seeds], dtype=float)
    target_pts = np.array(
        [[item[1]["cx"], item[1]["cy"]] for item in resolved_seeds], dtype=float
    )
    if len(resolved_seeds) >= 2:
        # Procrustes/least-squares similarity: dst = lam R src + t
        src_c = source_pts.mean(axis=0)
        dst_c = target_pts.mean(axis=0)
        src_centered = source_pts - src_c
        dst_centered = target_pts - dst_c
        denominator = float(np.sum(src_centered * src_centered))
        if denominator < 1e-9:
            raise ValueError("seed template centroids are degenerate")
        # complex / 2D similarity fit
        a = float(
            np.sum(
                src_centered[:, 0] * dst_centered[:, 0]
                + src_centered[:, 1] * dst_centered[:, 1]
            )
            / denominator
        )
        b = float(
            np.sum(
                src_centered[:, 0] * dst_centered[:, 1]
                - src_centered[:, 1] * dst_centered[:, 0]
            )
            / denominator
        )
        fit_rot = np.array([[a, -b], [b, a]])

        def map_center(point: Sequence[float]) -> list[float]:
            delta = np.asarray(point, dtype=float) - src_c
            mapped = fit_rot @ delta + dst_c
            return [float(mapped[0]), float(mapped[1])]

        scale_fit = math.hypot(a, b)
    else:
        level, resolved, template = resolved_seeds[0]
        seed_c = np.asarray(template.centroid, dtype=float)
        target_c = np.array([resolved["cx"], resolved["cy"]], dtype=float)
        phi_rad = math.radians(float(resolved["phi_deg"]))
        rot = np.array(
            [
                [math.cos(phi_rad), -math.sin(phi_rad)],
                [math.sin(phi_rad), math.cos(phi_rad)],
            ]
        ) * float(resolved["lam"])

        def map_center(point: Sequence[float]) -> list[float]:
            mapped = rot @ (np.asarray(point, dtype=float) - seed_c) + target_c
            return [float(mapped[0]), float(mapped[1])]

        scale_fit = float(resolved["lam"])

    # Linear trend for phi across vertebral levels from the seed rotations.
    seed_levels = [VERTEBRAE.index(level) for level, _, _ in resolved_seeds]
    seed_phis = [float(item[1]["phi_deg"]) for item in resolved_seeds]
    if len(set(seed_levels)) >= 2:
        coeffs = np.polyfit(np.array(seed_levels, float), np.array(seed_phis, float), 1)

        def predict_phi(level: str) -> float:
            level_index = VERTEBRAE.index(level)
            return float(geometry.wrap_deg(coeffs[0] * level_index + coeffs[1]))
    else:
        constant_phi = float(sum(seed_phis) / len(seed_phis))

        def predict_phi(level: str) -> float:
            return constant_phi

    candidates = []
    skipped = []
    seed_by_level = {level: resolved for level, resolved, _ in resolved_seeds}
    for level in VERTEBRAE:
        variants = session.template_variants_for(level)
        same_source = [item for item in variants if item.source_image == source_image]
        if not same_source:
            skipped.append(level)
            continue
        template = next(
            (item for item in same_source if item.version == resolved_seeds[0][2].version),
            same_source[0],
        )
        if level in seed_by_level:
            seed = seed_by_level[level]
            candidates.append(
                {
                    "vertebra": level,
                    "cx": round(float(seed["cx"]), 4),
                    "cy": round(float(seed["cy"]), 4),
                    "lam": round(float(seed["lam"]), 6),
                    "phi_deg": round(float(seed["phi_deg"]), 4),
                    "angle_deg": round(
                        float(
                            geometry.wrap_deg(
                                template.endplate.angle_deg + seed["phi_deg"]
                            )
                        ),
                        4,
                    ),
                    "sign": int(seed["sign"]),
                    "template_version": int(template.version),
                    "template_source": template.source_image,
                    "input_mode": "chain_seed",
                    "is_seed": True,
                }
            )
            continue
        center = map_center(template.centroid)
        phi_deg = predict_phi(level)
        candidates.append(
            {
                "vertebra": level,
                "cx": round(center[0], 4),
                "cy": round(center[1], 4),
                "lam": round(float(scale_fit), 6),
                "phi_deg": round(float(phi_deg), 4),
                "angle_deg": round(
                    float(
                        geometry.wrap_deg(
                            template.endplate.angle_deg + phi_deg
                        )
                    ),
                    4,
                ),
                "sign": int(template.endplate.sign),
                "template_version": int(template.version),
                "template_source": template.source_image,
                "input_mode": "chain_seeds",
                "is_seed": False,
            }
        )
    return {
        "found": bool(candidates),
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "source_image": source_image,
        "seeds": [level for level, _, _ in resolved_seeds],
        "candidates": candidates,
        "skipped": skipped,
        "note": (
            "proposed by fitting template atlas coordinates to >=2 seed placements and "
            "a linear angle trend; posture is non-rigid — render and refine every vertebra"
        ),
    }
