from __future__ import annotations

from pathlib import Path

import pytest

from lumbarlabel.api import ApiState
from lumbarlabel.api.common import ApiError
from lumbarlabel.api.history import (
    _capture_history_files,
    _history_jump_payload,
    _history_log_payload,
    _history_step_payload,
    _record_history,
)
from lumbarlabel.core.models import Measurement
from lumbarlabel.core.session import Session


def _measurement(vertebra: str, angle: float) -> Measurement:
    return Measurement(
        vertebra=vertebra,
        contour=[[0, 0], [20, 0], [20, 10], [0, 10]],
        centroid=[10.0, 5.0],
        angle_deg=angle,
        sign=1,
        area_px2=200.0,
        review_state="confirmed",
    )


def _apply_measurement(
    state: ApiState, root: Path, image: Path, vertebra: str, angle: float, label: str
) -> None:
    session = Session(root)
    frame_path = session.store.frame_path(image)
    before = _capture_history_files([frame_path])
    session.open_image(image, 160, 120)
    session.add_measurement(_measurement(vertebra, angle))
    assert _record_history(state, root, label, before) is True


@pytest.fixture()
def history_env(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)
    data_root = tmp_path / "data"
    root = data_root / "0001"
    low = root / "low_dose"
    low.mkdir(parents=True)
    image = low / "f0001.jpg"
    image.write_bytes(b"x")
    state = ApiState(data_root=data_root)
    _apply_measurement(state, root, image, "L1", 10.0, "保存 L1")
    _apply_measurement(state, root, image, "L2", 20.0, "保存 L2")
    _apply_measurement(state, root, image, "L3", 30.0, "保存 L3")
    return state, root, image


def test_history_log_reflects_undo_and_redo(history_env):
    state, _root, _image = history_env
    log = _history_log_payload(state, {"subject": ["0001"]})
    assert log["subject"] == "0001"
    assert log["position"] == 3
    assert log["can_undo"] is True
    assert log["can_redo"] is False
    assert log["undo_count"] == 3
    assert log["redo_count"] == 0
    assert [entry["index"] for entry in log["entries"]] == [0, 1, 2]
    assert [entry["label"] for entry in log["entries"]] == [
        "保存 L1",
        "保存 L2",
        "保存 L3",
    ]
    assert [entry["state"] for entry in log["entries"]] == [
        "applied",
        "applied",
        "applied",
    ]
    assert all(entry["created_at"] for entry in log["entries"])
    assert all(entry["series"] is None for entry in log["entries"])
    assert all(entry["frame"] is None for entry in log["entries"])

    undo = _history_step_payload(state, {"subject": "0001"}, "undo")
    assert set(undo) == {"ok", "subject", "action", "history"}
    assert undo["action"] == "保存 L3"
    one_undone = _history_log_payload(state, {"subject": ["0001"]})
    assert one_undone["position"] == 2
    assert one_undone["can_redo"] is True
    assert [entry["state"] for entry in one_undone["entries"]] == [
        "applied",
        "applied",
        "undone",
    ]
    assert [entry["label"] for entry in one_undone["entries"]] == [
        "保存 L1",
        "保存 L2",
        "保存 L3",
    ]

    _history_step_payload(state, {"subject": "0001"}, "undo")
    two_undone = _history_log_payload(state, {"subject": ["0001"]})
    assert two_undone["position"] == 1
    assert [entry["state"] for entry in two_undone["entries"]] == [
        "applied",
        "undone",
        "undone",
    ]


def test_history_jump_to_middle_zero_and_end(history_env):
    state, root, image = history_env
    frame_path = Session(root).store.frame_path(image)

    jumped = _history_jump_payload(state, {"subject": "0001", "position": 1})
    assert jumped == {
        "ok": True,
        "subject": "0001",
        "action": "跳到历史位置 1",
        "history": jumped["history"],
        "position": 1,
    }
    assert jumped["history"]["undo_count"] == 1
    assert jumped["history"]["redo_count"] == 2
    log = _history_log_payload(state, {"subject": ["0001"]})
    assert log["position"] == 1
    assert [entry["state"] for entry in log["entries"]] == [
        "applied",
        "undone",
        "undone",
    ]
    frame = Session(root).open_image(image, 160, 120)
    assert set(frame.vertebrae) == {"L1"}

    jumped_zero = _history_jump_payload(
        state, {"subject": "0001", "position": 0}
    )
    assert jumped_zero["position"] == 0
    assert jumped_zero["action"] == "跳到历史位置 0"
    assert jumped_zero["history"]["can_undo"] is False
    assert jumped_zero["history"]["can_redo"] is True
    log_zero = _history_log_payload(state, {"subject": ["0001"]})
    assert [entry["state"] for entry in log_zero["entries"]] == [
        "undone",
        "undone",
        "undone",
    ]
    assert not frame_path.exists()

    jumped_end = _history_jump_payload(
        state, {"subject": "0001", "position": 3}
    )
    assert jumped_end["position"] == 3
    assert jumped_end["action"] == "跳到历史位置 3"
    assert jumped_end["history"]["undo_count"] == 3
    assert jumped_end["history"]["redo_count"] == 0
    frame = Session(root).open_image(image, 160, 120)
    assert set(frame.vertebrae) == {"L1", "L2", "L3"}

    jumped_mid = _history_jump_payload(
        state, {"subject": "0001", "position": 2}
    )
    assert jumped_mid["position"] == 2
    log_mid = _history_log_payload(state, {"subject": ["0001"]})
    assert log_mid["position"] == 2
    assert [entry["state"] for entry in log_mid["entries"]] == [
        "applied",
        "applied",
        "undone",
    ]
    frame = Session(root).open_image(image, 160, 120)
    assert set(frame.vertebrae) == {"L1", "L2"}

    for bad_position in (-1, 4):
        with pytest.raises(ApiError) as exc:
            _history_jump_payload(
                state, {"subject": "0001", "position": bad_position}
            )
        assert exc.value.status == 400
    assert _history_log_payload(state, {"subject": ["0001"]})["position"] == 2


def test_history_jump_external_modification_returns_409_and_keeps_history(
    history_env,
):
    state, root, image = history_env
    frame_path = Session(root).store.frame_path(image)
    frame_path.write_text('{"tampered": true}', encoding="utf-8")

    with pytest.raises(ApiError) as exc:
        _history_jump_payload(state, {"subject": "0001", "position": 0})
    assert exc.value.status == 409
    log = _history_log_payload(state, {"subject": ["0001"]})
    assert log["position"] == 3
    assert [entry["state"] for entry in log["entries"]] == [
        "applied",
        "applied",
        "applied",
    ]
    assert frame_path.read_text(encoding="utf-8") == '{"tampered": true}'


def test_history_log_records_optional_series_and_frame(history_env):
    state, root, image = history_env
    frame_path = Session(root).store.frame_path(image)
    before = _capture_history_files([frame_path])
    session = Session(root)
    session.open_image(image, 160, 120)
    session.add_measurement(_measurement("L4", 40.0))
    assert _record_history(
        state,
        root,
        "带上下文操作",
        before,
        series="low_dose",
        frame="f0001.jpg",
    ) is True
    log = _history_log_payload(state, {"subject": ["0001"]})
    latest = log["entries"][log["position"] - 1]
    assert latest["label"] == "带上下文操作"
    assert latest["series"] == "low_dose"
    assert latest["frame"] == "f0001.jpg"
    assert latest["state"] == "applied"
    _history_step_payload(state, {"subject": "0001"}, "undo")
    undone = _history_log_payload(state, {"subject": ["0001"]})
    entry = undone["entries"][-1]
    assert entry["state"] == "undone"
    assert entry["series"] == "low_dose"
    assert entry["frame"] == "f0001.jpg"
