from __future__ import annotations

from pathlib import Path

from lumbarlabel.api import ApiState
from lumbarlabel.api.handlers_analytics import _analytics_curves_payload
from lumbarlabel.core import qc_settings
from lumbarlabel.core.models import (
    Measurement,
    MissingRecord,
    Transform,
    VERTEBRAE,
)
from lumbarlabel.core.session import Session


def _measurement(
    vertebra: str,
    angle: float,
    *,
    direction_status: str = "measured",
    lam: float = 1.0,
) -> Measurement:
    return Measurement(
        vertebra=vertebra,
        contour=[[90, 90], [110, 90], [110, 110], [90, 110]],
        centroid=[100.0, 100.0],
        angle_deg=angle,
        sign=1,
        area_px2=400.0,
        source="template",
        transform=Transform(cx=100.0, cy=100.0, lam=lam, phi_deg=0.0),
        direction_status=direction_status,
        review_state="confirmed",
        edge_score=0.9,
    )


def _build_subject(tmp_path: Path) -> tuple[Path, Path]:
    data_root = tmp_path / "data"
    root = data_root / "0001"
    low = root / "low_dose"
    low.mkdir(parents=True)
    for index in (1, 2, 3, 4):
        (low / f"f{index:04d}.jpg").write_bytes(b"x")
    session = Session(root)
    session.open_image(low / "f0001.jpg", 160, 120)
    session.add_measurement(_measurement("L1", 10.0))
    session.add_measurement(
        _measurement("L2", 15.0, direction_status="missing")
    )
    session.mark_missing(MissingRecord(vertebra="L4", reason="occluded"))
    session.open_image(low / "f0003.jpg", 160, 120)
    session.add_measurement(_measurement("L1", 80.0))
    session.add_measurement(_measurement("S1", 0.0))
    session.open_image(low / "f0004.jpg", 160, 120)
    session.add_measurement(_measurement("L1", 150.0))
    session.add_measurement(_measurement("S1", 0.0))
    return data_root, root


def test_curves_frames_measurements_missing_status_and_issues(tmp_path: Path):
    data_root, _ = _build_subject(tmp_path)
    state = ApiState(data_root=data_root)
    payload = _analytics_curves_payload(
        state, {"subject": ["0001"], "series": ["low_dose"]}
    )
    assert payload["subject"] == "0001"
    assert payload["series"] == "low_dose"
    assert payload["repeat"] is None
    assert payload["vertebrae"] == VERTEBRAE
    assert payload["thresholds"] == qc_settings.DEFAULT_THRESHOLDS
    assert len(payload["frames"]) == 4

    f1, f2, f3, f4 = payload["frames"]
    assert f1["index"] == 1
    assert f1["frame"] == "f0001.jpg"
    assert f1["stem"] == "f0001"
    assert f1["status"] == "partial"
    assert f1["recorded"] == 3  # L1, L2 measurements + L4 missing record
    assert f1["missing"] == ["L3", "L4", "L5", "S1"]
    assert set(f1["measurements"]) == {"L1", "L2"}
    l1 = f1["measurements"]["L1"]
    assert l1["angle_deg"] == 10.0
    assert l1["directed_angle_deg"] is not None
    assert l1["lam"] == 1.0
    assert l1["centroid"] == [100.0, 100.0]
    assert l1["area_px2"] == 400.0
    assert l1["review_state"] == "confirmed"
    assert l1["source"] == "template"
    l2 = f1["measurements"]["L2"]
    assert l2["directed_angle_deg"] is None

    assert f2["index"] == 2
    assert f2["status"] == "none"
    assert f2["recorded"] == 0
    assert f2["missing"] == VERTEBRAE
    assert f2["measurements"] == {}

    assert f3["index"] == 3
    assert f3["status"] == "partial"
    assert set(f3["measurements"]) == {"L1", "S1"}
    assert f4["index"] == 4
    assert f4["status"] == "partial"

    issues = payload["issues"]
    assert len(issues) == 1
    issue = issues[0]
    assert issue["series"] == "low_dose"
    assert issue["frame"] == "f0004.jpg"
    assert issue["vertebra"] == "L1"
    assert issue["kind"] == "angle_jump"
    assert issue["value"] == 70.0


def test_curves_repeat_isolation(tmp_path: Path):
    data_root, root = _build_subject(tmp_path)
    low = root / "low_dose"
    session = Session(root)
    session.open_repeat(low / "f0001.jpg", "R2", 160, 120)
    session.add_measurement(_measurement("L1", 5.0))
    state = ApiState(data_root=data_root)

    repeated = _analytics_curves_payload(
        state,
        {"subject": ["0001"], "series": ["low_dose"], "repeat": ["R2"]},
    )
    assert repeated["repeat"] == "R2"
    assert len(repeated["frames"]) == 4
    assert set(repeated["frames"][0]["measurements"]) == {"L1"}
    assert repeated["frames"][0]["measurements"]["L1"]["angle_deg"] == 5.0
    assert repeated["frames"][1]["measurements"] == {}
    assert repeated["frames"][2]["measurements"] == {}
    assert repeated["frames"][3]["measurements"] == {}
    assert repeated["issues"] == []

    primary = _analytics_curves_payload(
        state, {"subject": ["0001"], "series": ["low_dose"]}
    )
    assert len(primary["issues"]) == 1


def test_curves_thresholds_and_ignored_rules(tmp_path: Path):
    data_root, root = _build_subject(tmp_path)
    state = ApiState(data_root=data_root)
    query = {"subject": ["0001"], "series": ["low_dose"]}

    qc_settings.save_thresholds(root, {"angle_threshold": 100.0})
    payload = _analytics_curves_payload(state, query)
    assert payload["thresholds"]["angle_threshold"] == 100.0
    assert payload["thresholds"]["edge_threshold"] == 0.25
    assert payload["issues"] == []

    qc_settings.save_thresholds(root, {"angle_threshold": 25.0})
    qc_settings.add_ignored(
        root,
        {
            "series": "low_dose",
            "frame": "f0004.jpg",
            "vertebra": "L1",
            "kind": "angle_jump",
        },
    )
    payload = _analytics_curves_payload(state, query)
    assert payload["thresholds"]["angle_threshold"] == 25.0
    assert payload["issues"] == []


def test_curves_is_read_only_and_does_not_create_anno(tmp_path: Path):
    data_root = tmp_path / "data"
    root = data_root / "0002"
    low = root / "low_dose"
    low.mkdir(parents=True)
    (low / "f0001.jpg").write_bytes(b"x")
    state = ApiState(data_root=data_root)
    payload = _analytics_curves_payload(
        state, {"subject": ["0002"], "series": ["low_dose"]}
    )
    assert payload["frames"][0]["measurements"] == {}
    assert payload["issues"] == []
    assert not (root / ".anno").exists()
