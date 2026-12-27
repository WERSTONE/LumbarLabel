import math

import numpy as np

from lumbarlabel.core.tracking import track_similarity


def _make_frame(cx: float, cy: float, lam: float, phi: float) -> np.ndarray:
    height = width = 200
    yy, xx = np.mgrid[0:height, 0:width]
    rad = math.radians(phi)
    c, s = math.cos(rad), math.sin(rad)
    x = ((xx - cx) * c + (yy - cy) * s) / lam
    y = (-(xx - cx) * s + (yy - cy) * c) / lam
    mask = (np.abs(x) < 22) & (np.abs(y) < 14)
    stripe = (np.abs(x - 7) < 3) & (np.abs(y) < 12)
    background = 40 + 20 * np.sin(x * 0.3) * np.cos(y * 0.4)
    out = np.where(mask, 180 + 40 * np.cos(x * 0.2), background)
    out = np.where(stripe, 90, out)
    return out.astype(np.float32)


def test_tracking_recovers_similarity_motion():
    first = _make_frame(100.0, 100.0, 1.0, 0.0)
    second = _make_frame(104.0, 96.0, 1.08, 4.0)
    contour = [[-22, -14], [22, -14], [22, 14], [-22, 14]]
    result, score = track_similarity(
        first, second, contour, [0.0, 0.0], [100.0, 100.0, 1.0, 0.0]
    )
    assert score > 0.85
    assert abs(result["cx"] - 104.0) < 1.5
    assert abs(result["cy"] - 96.0) < 1.5
    assert abs(result["lam"] - 1.08) < 0.05
    assert abs(result["phi_deg"] - 4.0) < 0.6
