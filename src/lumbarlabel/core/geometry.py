"""Pure geometry for the lumbar annotation tool.

All coordinates are image pixels: x to the right, y downwards.
Angles are in degrees in the image frame.
This module must stay free of Qt imports so it can be tested and reused
from batch scripts.
"""
from __future__ import annotations

from dataclasses import dataclass
import math
from typing import Iterable, Sequence

import numpy as np


# --------------------------------------------------------------------------
# polygon primitives
# --------------------------------------------------------------------------
def as_points(points: Iterable[Sequence[float]]) -> np.ndarray:
    arr = np.asarray(points, dtype=float)
    if arr.ndim != 2 or arr.shape[1] != 2:
        raise ValueError(f"expected an (N, 2) array, got {arr.shape}")
    return arr


def polygon_signed_area(points: Iterable[Sequence[float]]) -> float:
    p = as_points(points)
    if len(p) < 3:
        return 0.0
    x, y = p[:, 0], p[:, 1]
    return 0.5 * float(np.dot(x, np.roll(y, -1)) - np.dot(y, np.roll(x, -1)))


def polygon_area(points: Iterable[Sequence[float]]) -> float:
    return abs(polygon_signed_area(points))


def polygon_centroid(points: Iterable[Sequence[float]]) -> np.ndarray:
    """Area-weighted centroid; falls back to the vertex mean for degenerate input."""
    p = as_points(points)
    if len(p) == 0:
        raise ValueError("empty polygon")
    if len(p) < 3:
        return p.mean(axis=0)
    x, y = p[:, 0], p[:, 1]
    xn, yn = np.roll(x, -1), np.roll(y, -1)
    cross = x * yn - xn * y
    signed = 0.5 * float(cross.sum())
    if abs(signed) < 1e-12:
        return p.mean(axis=0)
    cx = float(((x + xn) * cross).sum() / (6.0 * signed))
    cy = float(((y + yn) * cross).sum() / (6.0 * signed))
    return np.array([cx, cy])


def _segments_cross(a, b, c, d, eps: float = 1e-9) -> bool:
    """True only for a proper crossing (shared endpoints do not count)."""
    ab = b - a
    cd = d - c
    denom = ab[0] * cd[1] - ab[1] * cd[0]
    if abs(denom) < eps:
        return False
    ac = c - a
    t = (ac[0] * cd[1] - ac[1] * cd[0]) / denom
    u = (ac[0] * ab[1] - ac[1] * ab[0]) / denom
    return eps < t < 1.0 - eps and eps < u < 1.0 - eps


def is_self_intersecting(points: Iterable[Sequence[float]]) -> bool:
    p = as_points(points)
    n = len(p)
    if n < 4:
        return False
    for i in range(n):
        a, b = p[i], p[(i + 1) % n]
        for j in range(i + 1, n):
            if j == i or (j + 1) % n == i or (i + 1) % n == j:
                continue
            c, d = p[j], p[(j + 1) % n]
            if _segments_cross(a, b, c, d):
                return True
    return False


def point_in_polygon(point: Sequence[float], points: Iterable[Sequence[float]]) -> bool:
    """Ray casting, boundary counts as inside (approximate)."""
    x, y = float(point[0]), float(point[1])
    p = as_points(points)
    inside = False
    n = len(p)
    for i in range(n):
        x1, y1 = p[i]
        x2, y2 = p[(i + 1) % n]
        if (y1 > y) != (y2 > y):
            xin = x1 + (y - y1) * (x2 - x1) / (y2 - y1)
            if xin > x:
                inside = not inside
    return inside


def nearest_vertex(points: Iterable[Sequence[float]], point: Sequence[float]):
    p = as_points(points)
    d = np.linalg.norm(p - np.asarray(point, dtype=float), axis=1)
    idx = int(np.argmin(d))
    return idx, float(d[idx])


# --------------------------------------------------------------------------
# arcs and lines
# --------------------------------------------------------------------------
def resample_polyline(points: Iterable[Sequence[float]], step: float = 2.0) -> np.ndarray:
    p = as_points(points)
    if len(p) < 2:
        return p.copy()
    seg = np.linalg.norm(np.diff(p, axis=0), axis=1)
    keep = np.r_[True, seg > 1e-9]
    p = p[keep]
    if len(p) < 2:
        return p
    seg = np.linalg.norm(np.diff(p, axis=0), axis=1)
    cum = np.r_[0.0, np.cumsum(seg)]
    total = float(cum[-1])
    if total <= 0:
        return p[:1].copy()
    count = max(2, int(math.ceil(total / max(step, 0.1))) + 1)
    t = np.linspace(0.0, total, count)
    x = np.interp(t, cum, p[:, 0])
    y = np.interp(t, cum, p[:, 1])
    return np.column_stack([x, y])


def arc_indices(
    n: int | Iterable[Sequence[float]], a: int, b: int, long: bool = False
) -> list[int]:
    """Ordered vertex indices from a to b along the polygon boundary.

    ``n`` may be the polygon point array (preferred) or a vertex count.  When
    points are available the shorter arc is chosen by actual polyline length,
    which handles contours with uneven vertex density correctly.  With an
    integer count the legacy vertex-count rule is used for compatibility.

    With ``long=False`` the shorter direction is returned; ``long=True``
    returns the complementary arc.  The result includes both endpoints.
    """
    points = None
    if isinstance(n, (int, np.integer)):
        count = int(n)
    else:
        points = as_points(n)
        count = len(points)
    if count < 2:
        raise ValueError("polygon needs at least two vertices")
    a %= count
    b %= count
    forward = [(a + k) % count for k in range((b - a) % count + 1)]
    backward = [(a - k) % count for k in range((a - b) % count + 1)]
    if points is None:
        shorter = forward if len(forward) <= len(backward) else backward
    else:
        def path_length(indices: list[int]) -> float:
            if len(indices) < 2:
                return 0.0
            pts = points[indices]
            return float(np.sum(np.linalg.norm(np.diff(pts, axis=0), axis=1)))

        shorter = forward if path_length(forward) <= path_length(backward) else backward
    longer = backward if shorter is forward else forward
    return longer if long else shorter


def arc_points(points: Iterable[Sequence[float]], indices: Sequence[int]) -> np.ndarray:
    p = as_points(points)
    return p[list(indices)]


@dataclass
class LineFit:
    center: np.ndarray
    direction: np.ndarray
    normal: np.ndarray
    angle_rad: float
    span: float
    rms: float


def fit_line(points: Iterable[Sequence[float]]) -> LineFit:
    """Total-least-squares (PCA) line fit."""
    p = as_points(points)
    if len(p) < 2 or np.unique(p, axis=0).shape[0] < 2:
        raise ValueError("line fit needs at least two distinct points")
    center = p.mean(axis=0)
    centered = p - center
    _, _, vh = np.linalg.svd(centered, full_matrices=False)
    direction = vh[0]
    norm = float(np.linalg.norm(direction))
    if norm < 1e-12:
        raise ValueError("degenerate line fit")
    direction = direction / norm
    normal = np.array([-direction[1], direction[0]])
    proj = centered @ direction
    resid = centered @ normal
    return LineFit(
        center=center,
        direction=direction,
        normal=normal,
        angle_rad=float(math.atan2(direction[1], direction[0])),
        span=float(proj.max() - proj.min()),
        rms=float(np.sqrt(np.mean(resid ** 2))),
    )


def wrap_deg(angle_deg: float) -> float:
    """Wrap an undirected line angle into [-90, 90] degrees."""
    a = math.radians(float(angle_deg))
    return math.degrees(0.5 * math.atan2(math.sin(2.0 * a), math.cos(2.0 * a)))


def arc_angle_deg(points: Iterable[Sequence[float]], step: float = 2.0) -> tuple[float, float, float]:
    """Fit the endplate arc and return (wrapped angle, rms, span)."""
    pts = resample_polyline(points, step=step)
    line = fit_line(pts)
    return wrap_deg(math.degrees(line.angle_rad)), line.rms, line.span


def directed_angle_deg(angle_deg: float, sign: int) -> float:
    """Turn the undirected line angle into the arrow direction."""
    return float(angle_deg) + (180.0 if sign < 0 else 0.0)


def unit_vector(angle_deg: float) -> np.ndarray:
    a = math.radians(float(angle_deg))
    return np.array([math.cos(a), math.sin(a)])


# --------------------------------------------------------------------------
# similarity transforms
# --------------------------------------------------------------------------
def similarity_apply(
    points,
    src_center: Sequence[float],
    dst_center: Sequence[float],
    lam: float,
    phi_deg: float,
) -> np.ndarray:
    """p' = dst + lam * R(phi) * (p - src)."""
    p = as_points(points)
    phi = math.radians(float(phi_deg))
    c, s = math.cos(phi), math.sin(phi)
    rot = np.array([[c, -s], [s, c]])
    return (p - np.asarray(src_center, float)) @ rot.T * float(lam) + np.asarray(dst_center, float)


def radius_from_centroid(points, centroid: Sequence[float]) -> float:
    p = as_points(points)
    if len(p) == 0:
        return 1.0
    return float(np.max(np.linalg.norm(p - np.asarray(centroid, float), axis=1)))
