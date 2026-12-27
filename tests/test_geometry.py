import math

import numpy as np
import pytest

from lumbarlabel.core import geometry


SQUARE = [[0, 0], [10, 0], [10, 10], [0, 10]]


def test_area_and_centroid_of_square():
    assert geometry.polygon_area(SQUARE) == pytest.approx(100.0)
    c = geometry.polygon_centroid(SQUARE)
    assert c == pytest.approx([5.0, 5.0])


def test_area_is_orientation_independent():
    assert geometry.polygon_area(list(reversed(SQUARE))) == pytest.approx(100.0)


def test_centroid_matches_triangle_mean():
    tri = [[0, 0], [6, 0], [0, 6]]
    c = geometry.polygon_centroid(tri)
    assert c == pytest.approx([2.0, 2.0])


def test_self_intersection_detects_bowtie():
    bowtie = [[0, 0], [10, 10], [10, 0], [0, 10]]
    assert geometry.is_self_intersecting(bowtie)
    assert not geometry.is_self_intersecting(SQUARE)


def test_nearest_vertex():
    idx, dist = geometry.nearest_vertex(SQUARE, [9.0, 1.0])
    assert idx == 1
    assert dist == pytest.approx(math.sqrt(2.0))


def test_arc_indices_short_and_long():
    short = geometry.arc_indices(10, 2, 5)
    assert short == [2, 3, 4, 5]
    long = geometry.arc_indices(10, 2, 5, long=True)
    assert long == [2, 1, 0, 9, 8, 7, 6, 5]
    # wrapping arc
    assert geometry.arc_indices(10, 8, 1) == [8, 9, 0, 1]


def test_arc_points_follow_contour_order():
    contour = [[float(i), float(i * 2)] for i in range(6)]
    pts = geometry.arc_points(contour, [1, 2, 3])
    assert pts.tolist() == [[1.0, 2.0], [2.0, 4.0], [3.0, 6.0]]


def test_wrap_deg():
    assert geometry.wrap_deg(10.0) == pytest.approx(10.0)
    assert geometry.wrap_deg(100.0) == pytest.approx(-80.0)
    assert geometry.wrap_deg(-100.0) == pytest.approx(80.0)
    assert abs(geometry.wrap_deg(90.0)) == pytest.approx(90.0)


def test_fit_line_angle_and_rms():
    pts = [[float(i), float(i) * math.tan(math.radians(30.0))] for i in range(20)]
    line = geometry.fit_line(pts)
    assert math.degrees(line.angle_rad) == pytest.approx(30.0, abs=1e-6)
    assert line.rms == pytest.approx(0.0, abs=1e-9)
    assert line.span == pytest.approx(math.hypot(19.0, 19.0 * math.tan(math.radians(30.0))))


def test_arc_angle_uses_resampling():
    pts = [[0.0, 0.0], [10.0, 0.0], [20.0, 0.0]]
    angle, rms, span = geometry.arc_angle_deg(pts)
    assert angle == pytest.approx(0.0)
    assert span == pytest.approx(20.0)
    assert rms == pytest.approx(0.0)


def test_similarity_apply():
    out = geometry.similarity_apply([[1.0, 0.0]], [0.0, 0.0], [10.0, 0.0], 2.0, 90.0)
    assert out[0] == pytest.approx([10.0, 2.0])


def test_curved_endplate_fit_angle():
    # symmetric shallow arc rotated by 20 degrees: PCA direction ~ chord direction
    t = np.linspace(-10.0, 10.0, 41)
    arc = np.column_stack([t, 0.02 * t ** 2])
    angle_deg = math.radians(20.0)
    rot = np.array([[math.cos(angle_deg), -math.sin(angle_deg)],
                    [math.sin(angle_deg), math.cos(angle_deg)]])
    pts = arc @ rot.T
    fitted, rms, span = geometry.arc_angle_deg(pts, step=1.0)
    assert fitted == pytest.approx(20.0, abs=1.0)
    assert span > 15.0
    assert rms >= 0.0


def test_directed_angle_and_unit_vector():
    assert geometry.directed_angle_deg(10.0, 1) == pytest.approx(10.0)
    assert geometry.directed_angle_deg(10.0, -1) == pytest.approx(190.0)
    u = geometry.unit_vector(90.0)
    assert u == pytest.approx([0.0, 1.0])


def test_resample_polyline_step():
    pts = geometry.resample_polyline([[0.0, 0.0], [10.0, 0.0]], step=1.0)
    assert len(pts) == 11
    assert pts[0].tolist() == [0.0, 0.0]
    assert pts[-1].tolist() == [10.0, 0.0]


def test_point_in_polygon():
    assert geometry.point_in_polygon([5, 5], SQUARE)
    assert not geometry.point_in_polygon([15, 5], SQUARE)


def test_radius_from_centroid():
    assert geometry.radius_from_centroid(SQUARE, [5.0, 5.0]) == pytest.approx(math.hypot(5, 5))


def test_arc_indices_uses_polyline_length_with_uneven_vertices():
    points = [
        [0, 0],
        [20, -100],
        [40, -100],
        [60, -100],
        [80, -100],
        [100, 0],
        [80, 0],
        [60, 0],
        [40, 0],
        [20, 0],
    ]
    # Both arcs have 6 vertices; only the lower straight side is shorter.
    assert geometry.arc_indices(points, 0, 5) == [0, 9, 8, 7, 6, 5]
    assert geometry.arc_indices(points, 0, 5, long=True) == [0, 1, 2, 3, 4, 5]
    # Integer vertex counts still use the legacy count-based rule.
    assert geometry.arc_indices(len(points), 0, 5) == [0, 1, 2, 3, 4, 5]
