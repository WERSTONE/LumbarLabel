"""Fast local similarity tracking between adjacent frames.

Used as an optional warm-start helper for LLM/MCP visual annotation: a good
placement on an annotated frame can be propagated to the next frame by local
normalized cross-correlation.  Pure NumPy/Pillow, no OpenCV/SciPy dependency.
The result is a candidate; it is never written automatically.
"""
from __future__ import annotations

import math
from typing import Sequence

import numpy as np
from PIL import Image, ImageDraw


def _rotation(phi_deg: float) -> np.ndarray:
    phi = math.radians(float(phi_deg))
    c, s = math.cos(phi), math.sin(phi)
    return np.array([[c, -s], [s, c]], dtype=float)


def _bilinear(image: np.ndarray, xs: np.ndarray, ys: np.ndarray) -> np.ndarray:
    h, w = image.shape
    valid = (xs >= 0) & (xs <= w - 1) & (ys >= 0) & (ys <= h - 1)
    out = np.zeros(xs.shape, dtype=np.float32)
    if not np.any(valid):
        return out
    x = xs[valid]
    y = ys[valid]
    x0 = np.floor(x).astype(int)
    y0 = np.floor(y).astype(int)
    x1 = np.minimum(x0 + 1, w - 1)
    y1 = np.minimum(y0 + 1, h - 1)
    wx = (x - x0).astype(np.float32)
    wy = (y - y0).astype(np.float32)
    v00 = image[y0, x0].astype(np.float32)
    v10 = image[y0, x1].astype(np.float32)
    v01 = image[y1, x0].astype(np.float32)
    v11 = image[y1, x1].astype(np.float32)
    top = v00 * (1 - wx) + v10 * wx
    bottom = v01 * (1 - wx) + v11 * wx
    out[valid] = top * (1 - wy) + bottom * wy
    return out


def _contour_mask(shape: tuple[int, int], contour: np.ndarray, bbox) -> np.ndarray:
    h, w = shape
    x0, y0, x1, y1 = bbox
    local = np.zeros((h, w), dtype=np.uint8)
    img = Image.new("L", (w, h), 0)
    pts = [(float(p[0] - x0), float(p[1] - y0)) for p in contour]
    ImageDraw.Draw(img).polygon(pts, fill=255)
    local = np.asarray(img, dtype=np.uint8) > 0
    return local


def track_similarity(
    prev_image: np.ndarray,
    next_image: np.ndarray,
    template_contour: Sequence[Sequence[float]],
    template_centroid: Sequence[float],
    prev_transform: Sequence[float],
) -> tuple[dict, float]:
    """Track one template from prev frame to next frame.

    ``prev_transform`` is (cx, cy, lam, phi_deg). Returns (new_transform_dict,
    ncc_score). The previous frame image is sampled in canonical template
    coordinates, so this is a local patch/NCC tracker with similarity motion.
    """
    contour = np.asarray(template_contour, dtype=float)
    c_src = np.asarray(template_centroid, dtype=float)
    prev = [float(v) for v in prev_transform]
    pcx, pcy, plam, pphi = prev
    R_prev = _rotation(pphi)
    P_prev = (contour - c_src) @ R_prev.T * plam + np.array([pcx, pcy])
    height, width = next_image.shape
    span = max(
        float(P_prev[:, 0].max() - P_prev[:, 0].min()),
        float(P_prev[:, 1].max() - P_prev[:, 1].min()),
    )
    margin = max(10.0, span * 0.18)
    x0 = max(0, int(math.floor(float(P_prev[:, 0].min()) - margin)))
    y0 = max(0, int(math.floor(float(P_prev[:, 1].min()) - margin)))
    x1 = min(width, int(math.ceil(float(P_prev[:, 0].max()) + margin)) + 1)
    y1 = min(height, int(math.ceil(float(P_prev[:, 1].max()) + margin)) + 1)
    if x1 - x0 < 4 or y1 - y0 < 4:
        return {"cx": pcx, "cy": pcy, "lam": plam, "phi_deg": pphi}, 0.0

    mask = _contour_mask((y1 - y0, x1 - x0), P_prev, (x0, y0, x1, y1))
    if int(mask.sum()) < 8:
        return {"cx": pcx, "cy": pcy, "lam": plam, "phi_deg": pphi}, 0.0
    yy, xx = np.mgrid[y0:y1, x0:x1]
    dst_all = np.column_stack([xx.ravel(), yy.ravel()]).astype(np.float64)
    mask_indices = np.flatnonzero(mask.ravel())
    # Deterministic spatial subsample: local NCC remains stable, evaluation is
    # much faster for large vertebrae / full-sequence tracking.
    max_samples = 420
    if len(mask_indices) > max_samples:
        stride = int(math.ceil(len(mask_indices) / max_samples))
        mask_indices = mask_indices[::stride]
    dst_pts = dst_all[mask_indices]
    next_vals = next_image[y0:y1, x0:x1].ravel()[mask_indices].astype(np.float32)
    next_zero = next_vals - float(next_vals.mean())
    next_norm = float(np.sqrt(np.sum(next_zero * next_zero))) + 1e-6

    def score(transform: Sequence[float]) -> float:
        cx, cy, lam, phi = [float(v) for v in transform]
        if lam <= 0.05 or lam >= 2.5:
            return -1.0
        R = _rotation(phi)
        # inverse of candidate transform: dst -> template coords
        tpl_pts = ((dst_pts - np.array([cx, cy])) @ R) / lam + c_src
        # prev frame coords
        prev_pts = (tpl_pts - c_src) @ R_prev.T * plam + np.array([pcx, pcy])
        vals = _bilinear(prev_image, prev_pts[:, 0], prev_pts[:, 1])
        vals = vals - float(vals.mean())
        denom = float(np.sqrt(np.sum(vals * vals))) * next_norm + 1e-6
        return float(np.sum(vals * next_zero) / denom)

    best = prev[:]
    best_score = score(best)
    steps = [4.0, 4.0, 0.02, 1.5]
    for _round in range(5):
        improved = True
        guard = 0
        while improved and guard < 12:
            improved = False
            guard += 1
            for index, step in enumerate(steps):
                for sign in (1.0, -1.0):
                    candidate = best[:]
                    candidate[index] += sign * step
                    if index == 2:
                        candidate[index] = max(0.05, min(2.5, candidate[index]))
                    val = score(candidate)
                    if val > best_score + 1e-4:
                        best, best_score = candidate, val
                        improved = True
                        break
                if improved:
                    break
        steps = [s * 0.5 for s in steps]
    return (
        {
            "cx": float(best[0]),
            "cy": float(best[1]),
            "lam": float(best[2]),
            "phi_deg": float(best[3]),
        },
        float(best_score),
    )
