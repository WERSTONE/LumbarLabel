from pathlib import Path

import pytest

from lumbarlabel.core.models import FrameAnnotation, Measurement
from lumbarlabel.core.series import Branch, SeriesMeta, alpha_for_frame
from lumbarlabel.core.session import Session
from lumbarlabel.core.store import SubjectStore


def test_branch_membership_is_inclusive_and_can_overlap():
    meta = SeriesMeta(
        series="low",
        branches=[
            Branch("flexion", "outbound", "f0001", "f0150"),
            Branch("flexion", "return", "f0150", "f0300"),
        ],
    )
    assert meta.branches_for("f0001") == [meta.branches[0]]
    assert len(meta.branches_for("f0150")) == 2
    assert meta.branches_for("f0300") == [meta.branches[1]]
    assert meta.branches_for("f0301") == []
    assert meta.branches[0].label == "前屈去程"


def test_series_meta_roundtrip(tmp_path: Path):
    root = tmp_path / "0001"
    (root / "low").mkdir(parents=True)
    store = SubjectStore(root)
    meta = SeriesMeta(
        series="low",
        position="standing",
        visible_range="L1-S1",
        branches=[Branch("extension", "return", "f0001", "f0100")],
    )
    store.save_series_meta({"low": meta})
    loaded = store.load_series_meta()
    assert loaded["low"].position == "standing"
    assert loaded["low"].branches[0].action == "extension"
    assert loaded["low"].branches[0].phase == "return"


def test_session_series_meta(tmp_path: Path):
    root = tmp_path / "0001"
    (root / "low").mkdir(parents=True)
    session = Session(root)
    meta = session.series_meta_for("low")
    meta.branches.append(Branch("flexion", "outbound", "f0001", "f0010"))
    session.save_series_meta(meta)
    again = Session(root)
    assert again.series_meta["low"].branches[0].start == "f0001"


def test_branch_membership_uses_real_frame_indices_when_order_given():
    meta = SeriesMeta(
        series="low",
        branches=[Branch("flexion", "outbound", "f1", "f2")],
    )
    order = {"f1": 0, "f2": 1, "f10": 2}
    assert meta.branches_for("f1", order=order) == [meta.branches[0]]
    assert meta.branches_for("f2", order=order) == [meta.branches[0]]
    # Lexicographic comparison would wrongly include f10 between f1 and f2.
    assert meta.branches_for("f10", order=order) == []
    assert meta.branches_for("f2.jpg", order=order) == [meta.branches[0]]

    meta2 = SeriesMeta(
        series="low",
        branches=[Branch("flexion", "outbound", "f2", "f10")],
    )
    assert meta2.branches_for("f1", order=order) == []
    assert meta2.branches_for("f2", order=order) == [meta2.branches[0]]
    assert meta2.branches_for("f10", order=order) == [meta2.branches[0]]
    assert meta2.branches_for("f2") == []  # legacy string comparison


def _direction_measurement(vertebra: str, angle: float) -> Measurement:
    return Measurement(
        vertebra=vertebra,
        contour=[[0, 0], [10, 0], [10, 10], [0, 10]],
        centroid=[5, 5],
        angle_deg=angle,
        sign=1,
        area_px2=100.0,
        direction_status="measured",
    )


def test_alpha_wraps_across_angle_period():
    frame = FrameAnnotation(image="f.jpg", width=10, height=10)
    frame.vertebrae["L1"] = _direction_measurement("L1", 89.0)
    frame.vertebrae["S1"] = _direction_measurement("S1", -89.0)
    assert alpha_for_frame(frame) == pytest.approx(-2.0)

    frame.vertebrae["L1"] = _direction_measurement("L1", 80.0)
    frame.vertebrae["S1"] = _direction_measurement("S1", -80.0)
    assert alpha_for_frame(frame) == pytest.approx(-20.0)
