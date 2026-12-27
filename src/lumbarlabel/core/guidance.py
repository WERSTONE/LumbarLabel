"""Image-edge guidance for template placement (pure NumPy, no Qt)."""
from __future__ import annotations

import math

import numpy as np

from . import geometry


def _closed_points(contour, step: float = 3.0) -> np.ndarray:
    points = geometry.as_points(contour)
    if len(points) < 2:
        return points
    if not np.allclose(points[0], points[-1]):
        points = np.vstack([points, points[0]])
    return geometry.resample_polyline(points, step)


def _normals(points: np.ndarray) -> np.ndarray:
    tangent = np.gradient(points, axis=0)
    norm = np.linalg.norm(tangent, axis=1)
    norm[norm < 1e-9] = 1.0
    tangent = tangent / norm[:, None]
    return np.column_stack([-tangent[:, 1], tangent[:, 0]])


def _gradients(gray: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    if gray.ndim != 2:
        raise ValueError("gray image must be 2-D")
    data = gray.astype(np.float32)
    gy, gx = np.gradient(data)
    magnitude = np.hypot(gx, gy)
    return gx, gy, magnitude


def gradient_magnitude(gray: np.ndarray) -> np.ndarray:
    return _gradients(gray)[2]


def edge_score(gray: np.ndarray, contour) -> float:
    """0..1 alignment of contour samples with image gradient normals."""
    points = _closed_points(contour)
    if len(points) < 3 or gray.size == 0:
        return 0.0
    normals = _normals(points)
    gx, gy, magnitude = _gradients(gray)
    scale = float(np.percentile(magnitude, 99)) or 1.0
    xs = np.clip(np.rint(points[:, 0]).astype(int), 0, gray.shape[1] - 1)
    ys = np.clip(np.rint(points[:, 1]).astype(int), 0, gray.shape[0] - 1)
    gx_s = gx[ys, xs]
    gy_s = gy[ys, xs]
    mag_s = magnitude[ys, xs]
    alignment = np.abs(gx_s * normals[:, 0] + gy_s * normals[:, 1])
    alignment /= np.maximum(mag_s, 1e-6)
    strength = np.clip(mag_s / scale, 0.0, 1.0)
    return float(np.mean(strength * alignment))


def suggest_translation(
    gray: np.ndarray,
    contour,
    search: int = 8,
) -> tuple[int, int, float, float] | None:
    """Return (dx, dy, best_score, gain) for a small translation search.

    Candidate translations are scored like :func:`edge_score`: gradient
    magnitude scaled by alignment with the contour normal.  Samples that fall
    outside the image contribute zero (and still count in the mean), so moving
    points off-image cannot gain score by clipping to a strong border.
    """
    points = _closed_points(contour)
    if len(points) < 3 or gray.size == 0:
        return None
    if gray.ndim != 2:
        raise ValueError("gray image must be 2-D")
    normals = _normals(points)
    gx, gy, magnitude = _gradients(gray)
    scale = float(np.percentile(magnitude, 99)) or 1.0
    height, width = magnitude.shape
    base_x = np.rint(points[:, 0]).astype(int)
    base_y = np.rint(points[:, 1]).astype(int)
    sample_count = len(points)

    def score_at(dx: int, dy: int) -> float:
        xs = base_x + dx
        ys = base_y + dy
        inside = (xs >= 0) & (xs < width) & (ys >= 0) & (ys < height)
        if not np.any(inside):
            return 0.0
        xi = xs[inside]
        yi = ys[inside]
        gx_s = gx[yi, xi]
        gy_s = gy[yi, xi]
        mag_s = magnitude[yi, xi]
        alignment = np.abs(gx_s * normals[inside, 0] + gy_s * normals[inside, 1])
        alignment /= np.maximum(mag_s, 1e-6)
        strength = np.clip(mag_s / scale, 0.0, 1.0)
        return float(np.sum(strength * alignment) / sample_count)

    best: tuple[int, int, float] | None = None
    baseline = None
    for dy in range(-search, search + 1):
        for dx in range(-search, search + 1):
            score = score_at(dx, dy)
            if dx == 0 and dy == 0:
                baseline = score
            if best is None or score > best[2]:
                best = (dx, dy, score)
    if best is None:
        return None
    if best[2] <= 1e-9:
        return None
    return best[0], best[1], best[2], best[2] - float(baseline or 0.0)
