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


def gradient_magnitude(gray: np.ndarray) -> np.ndarray:
    if gray.ndim != 2:
        raise ValueError("gray image must be 2-D")
    data = gray.astype(np.float32)
    gy, gx = np.gradient(data)
    return np.hypot(gx, gy)


def edge_score(gray: np.ndarray, contour) -> float:
    """0..1 alignment of contour samples with image gradient normals."""
    points = _closed_points(contour)
    if len(points) < 3 or gray.size == 0:
        return 0.0
    normals = _normals(points)
    gy, gx = np.gradient(gray.astype(np.float32))
    magnitude = np.hypot(gx, gy)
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
    """Return (dx, dy, best_score, gain) for a small translation search."""
    points = _closed_points(contour)
    if len(points) < 3 or gray.size == 0:
        return None
    normals = _normals(points)
    magnitude = gradient_magnitude(gray)
    scale = float(np.percentile(magnitude, 99)) or 1.0
    magnitude = np.clip(magnitude / scale, 0.0, 1.0)
    height, width = magnitude.shape
    base_x = np.clip(np.rint(points[:, 0]).astype(int), 0, width - 1)
    base_y = np.clip(np.rint(points[:, 1]).astype(int), 0, height - 1)
    best = None
    baseline = None
    for dy in range(-search, search + 1):
        ys = np.clip(base_y + dy, 0, height - 1)
        for dx in range(-search, search + 1):
            xs = np.clip(base_x + dx, 0, width - 1)
            score = float(np.mean(magnitude[ys, xs]))
            if dx == 0 and dy == 0:
                baseline = score
            if best is None or score > best[2]:
                best = (dx, dy, score)
    if best is None:
        return None
    if best[2] <= 1e-9:
        return None
    return best[0], best[1], best[2], best[2] - float(baseline or 0.0)
