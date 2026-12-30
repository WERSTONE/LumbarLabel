from __future__ import annotations

import json
from pathlib import Path

import pytest

from lumbarlabel.api import ApiState
from lumbarlabel.api.common import ApiError
from lumbarlabel.api.handlers_qc_settings import (
    _qc_ignore_clear_payload,
    _qc_ignore_payload,
    _qc_settings_get_payload,
    _qc_settings_update_payload,
)
from lumbarlabel.api.handlers_review import _qc_payload
from lumbarlabel.core import qc_settings
from lumbarlabel.core.models import Measurement, Transform
from lumbarlabel.core.qc import QCIssue
from lumbarlabel.core.session import Session


def _measurement(angle: float) -> Measurement:
    return Measurement(
        vertebra="L3",
        contour=[[90, 90], [110, 90], [110, 110], [90, 110]],
        centroid=[100.0, 100.0],
        angle_deg=angle,
        sign=1,
        area_px2=400.0,
        source="template",
        transform=Transform(cx=100.0, cy=100.0, lam=1.0, phi_deg=0.0),
        review_state="confirmed",
        edge_score=0.9,
    )


def _build_qc_subject(tmp_path: Path) -> Path:
    data_root = tmp_path / "data"
    root = data_root / "0001"
    low = root / "low_dose"
    low.mkdir(parents=True)
    session = Session(root)
    for index, angle in enumerate((0.0, 50.0, 100.0), start=1):
        image = low / f"f{index:04d}.jpg"
        image.write_bytes(b"x")
        session.open_image(image, 160, 120)
        session.add_measurement(_measurement(angle))
    return data_root


def test_qc_settings_defaults_partial_update_and_validation(tmp_path: Path):
    root = tmp_path / "subject"
    path = qc_settings.settings_path(root)
    assert path == root / ".anno" / "qc_settings.json"
    defaults = qc_settings.get_settings(root)
    assert defaults["thresholds"] == qc_settings.DEFAULT_THRESHOLDS
    assert defaults["ignored"] == []

    updated = qc_settings.save_thresholds(root, {"angle_threshold": 12.5})
    assert updated["thresholds"] == {
        **qc_settings.DEFAULT_THRESHOLDS,
        "angle_threshold": 12.5,
    }
    stored = json.loads(path.read_text(encoding="utf-8"))
    assert stored["schema"] == "lumbarlabel/qc-settings/1"
    assert stored["thresholds"]["angle_threshold"] == 12.5
    reloaded = qc_settings.get_settings(root)
    assert reloaded["thresholds"]["angle_threshold"] == 12.5
    assert reloaded["thresholds"]["shift_ratio"] == 0.35

    invalid_updates = [
        {"angle_threshold": 0},
        {"angle_threshold": 121},
        {"shift_ratio": 0.04},
        {"shift_ratio": 2.01},
        {"lam_ratio": 0.01},
        {"lam_ratio": 2.1},
        {"edge_threshold": -0.1},
        {"edge_threshold": 1.1},
        {"unknown": 1.0},
        {"angle_threshold": "25"},
        {"angle_threshold": True},
    ]
    for bad in invalid_updates:
        with pytest.raises(ValueError):
            qc_settings.save_thresholds(root, bad)
    assert qc_settings.get_settings(root)["thresholds"]["angle_threshold"] == 12.5


def test_corrupt_settings_falls_back_without_renaming(tmp_path: Path):
    root = tmp_path / "corrupt"
    path = qc_settings.settings_path(root)
    path.parent.mkdir(parents=True)
    path.write_text("{broken json", encoding="utf-8")
    settings = qc_settings.get_settings(root)
    assert settings["thresholds"] == qc_settings.DEFAULT_THRESHOLDS
    assert settings["ignored"] == []
    assert path.exists()
    assert path.read_text(encoding="utf-8") == "{broken json"
    assert not list(path.parent.glob("qc_settings.json.corrupt-*"))


def test_ignored_rules_dedupe_filter_and_clear(tmp_path: Path):
    root = tmp_path / "subject"
    item = {
        "series": "low_dose",
        "frame": "f0003.jpg",
        "vertebra": "L3",
        "kind": "angle_jump",
        "note": "已知伪影",
    }
    first = qc_settings.add_ignored(root, item)
    assert len(first["ignored"]) == 1
    assert first["ignored"][0]["note"] == "已知伪影"
    assert first["ignored"][0]["created_at"]
    duplicate = qc_settings.add_ignored(
        root, {**item, "note": "另一个备注"}
    )
    assert len(duplicate["ignored"]) == 1
    assert duplicate["ignored"][0]["note"] == "已知伪影"

    issues = [
        QCIssue("low_dose", "f0003.jpg", "L3", "angle_jump", 50, "ref", "msg"),
        QCIssue("low_dose", "f0004.jpg", "L3", "angle_jump", 50, "ref", "msg"),
        QCIssue("low_dose", "f0003.jpg", "L2", "angle_jump", 50, "ref", "msg"),
    ]
    filtered = qc_settings.filter_issues(issues, duplicate["ignored"])
    assert [(issue.frame, issue.vertebra) for issue in filtered] == [
        ("f0004.jpg", "L3"),
        ("f0003.jpg", "L2"),
    ]
    cleared = qc_settings.clear_ignored(root)
    assert cleared["ignored"] == []
    assert qc_settings.get_settings(root)["ignored"] == []


def test_qc_settings_handlers_and_qc_payload_use_rules(tmp_path: Path):
    data_root = _build_qc_subject(tmp_path)
    state = ApiState(data_root=data_root)

    initial = _qc_settings_get_payload(state, {"subject": ["0001"]})
    assert initial == {
        "subject": "0001",
        "thresholds": qc_settings.DEFAULT_THRESHOLDS,
        "ignored": [],
    }
    updated = _qc_settings_update_payload(
        state,
        {"subject": "0001", "thresholds": {"edge_threshold": 0.5}},
    )
    assert updated["thresholds"]["edge_threshold"] == 0.5
    assert updated["thresholds"]["angle_threshold"] == 25.0
    with pytest.raises(ApiError) as exc:
        _qc_settings_update_payload(
            state, {"subject": "0001", "thresholds": {"angle_threshold": 999}}
        )
    assert exc.value.status == 400
    with pytest.raises(ApiError) as exc:
        _qc_settings_update_payload(
            state, {"subject": "0001", "thresholds": ["bad"]}
        )
    assert exc.value.status == 400

    default_qc = _qc_payload(state, {"subject": ["0001"]})
    assert default_qc["total"] == 2
    assert default_qc["count"] == 2
    assert default_qc["truncated"] is False
    assert len(default_qc["issues"]) == 2
    assert default_qc.get("ignored_count", 0) == 0

    limited = _qc_payload(state, {"subject": ["0001"], "limit": ["1"]})
    assert limited["total"] == 2
    assert limited["count"] == 2
    assert limited["truncated"] is True
    assert len(limited["issues"]) == 1

    _qc_settings_update_payload(
        state,
        {"subject": "0001", "thresholds": {"angle_threshold": 60.0}},
    )
    relaxed = _qc_payload(state, {"subject": ["0001"]})
    assert relaxed["total"] == 0
    assert relaxed["issues"] == []
    _qc_settings_update_payload(
        state,
        {"subject": "0001", "thresholds": {"angle_threshold": 25.0}},
    )

    ignored = _qc_ignore_payload(
        state,
        {
            "subject": "0001",
            "series": "low_dose",
            "frame": "f0003.jpg",
            "vertebra": "L3",
            "kind": "angle_jump",
            "note": "reviewed",
        },
    )
    assert len(ignored["ignored"]) == 1
    after_ignore = _qc_payload(state, {"subject": ["0001"]})
    assert after_ignore["total"] == 1
    assert len(after_ignore["issues"]) == 1
    assert after_ignore["issues"][0]["frame"] == "f0002.jpg"
    assert after_ignore["ignored_count"] == 1

    with pytest.raises(ApiError) as exc:
        _qc_ignore_payload(
            state,
            {
                "subject": "0001",
                "series": "low_dose",
                "frame": "f0003.jpg",
                "vertebra": "L3",
                "kind": "",
            },
        )
    assert exc.value.status == 400

    cleared = _qc_ignore_clear_payload(state, {"subject": "0001"})
    assert cleared["ignored"] == []
    restored = _qc_payload(state, {"subject": ["0001"]})
    assert restored["total"] == 2
    assert restored.get("ignored_count", 0) == 0
