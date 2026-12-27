import numpy as np

from lumbarlabel.core.guidance import edge_score, suggest_translation


def _rectangle(x1, y1, x2, y2):
    return [[x1, y1], [x2, y1], [x2, y2], [x1, y2]]


def test_edge_guidance_moves_contour_to_edges():
    gray = np.zeros((100, 100), dtype=np.uint8)
    gray[30:70, 30:70] = 220
    shifted = _rectangle(34, 34, 74, 74)
    aligned = _rectangle(30, 30, 70, 70)
    assert edge_score(gray, aligned) > edge_score(gray, shifted)
    dx, dy, score, gain = suggest_translation(gray, shifted, search=8)
    assert dx <= -2 and dy <= -2
    assert gain > 0


def test_empty_guidance_is_safe():
    gray = np.zeros((20, 20), dtype=np.uint8)
    assert suggest_translation(gray, [[0, 0], [1, 0], [1, 1]], search=2) is None


def test_suggest_translation_does_not_clip_outside_samples_to_border():
    gray = np.zeros((40, 40), dtype=np.uint8)
    gray[:, 39] = 255
    # Entire contour lies outside the image even after the search shift.
    contour = _rectangle(46, 10, 50, 30)
    assert suggest_translation(gray, contour, search=4) is None
