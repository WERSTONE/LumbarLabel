"""Tests for template listing/import and read-only batch apply preview."""
from __future__ import annotations

from pathlib import Path
from types import SimpleNamespace

import numpy as np
from PIL import Image
import pytest

from lumbarlabel.api import ApiState
from lumbarlabel.api.common import ApiError
from lumbarlabel.api.handlers_templates_batch import (
    _batch_apply_payload,
    _batch_preview_payload,
    _import_templates_payload,
    _templates_get_payload,
)
from lumbarlabel.api.history import _history_log_payload, _history_step_payload
from lumbarlabel.core.models import (
    Measurement,
    MissingRecord,
    Template,
    Transform,
    VERTEBRAE,
)
from lumbarlabel.core.session import Session


def _make_image(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    yy, xx = np.mgrid[0:120, 0:160]
    array = (110 + 45 * np.sin(xx / 7.0) * np.cos(yy / 5.0)).astype(
        np.uint8
    )
    Image.fromarray(array, mode="L").save(path)


def _save_template(
    root: Path, vertebra: str, source: str, *, sign: int = 1
) -> Template:
    session = Session(root)
    template = Template.build(
        vertebra,
        [[20, 20], [70, 20], [70, 80], [20, 80]],
        [0, 1],
        source,
        sign=sign,
    )
    session.save_template(template)
    return template


def _draft(
    root: Path,
    image: Path,
    vertebra: str,
    *,
    cx: float = 70.0,
    cy: float = 50.0,
    review_state: str,
    source: str = "human",
) -> None:
    session = Session(root)
    session.open_image(image, 160, 120)
    template = session.template(vertebra)
    assert template is not None
    measurement = Measurement.from_template(
        template, Transform(cx=cx, cy=cy, lam=0.8, phi_deg=0.0)
    )
    measurement.review_state = review_state
    measurement.source = source
    session.add_measurement(measurement)


def _missing(
    root: Path,
    image: Path,
    vertebra: str,
    *,
    review_state: str,
    source: str = "human",
) -> None:
    session = Session(root)
    session.open_image(image, 160, 120)
    session.mark_missing(
        MissingRecord(
            vertebra=vertebra,
            reason="occluded",
            review_state=review_state,
            source=source,
        )
    )


def _snapshot_tree(root: Path) -> dict[str, bytes]:
    return {
        path.relative_to(root).as_posix(): path.read_bytes()
        for path in sorted(root.rglob("*"))
        if path.is_file()
    }


@pytest.fixture()
def env(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)
    data_root = tmp_path / "data"
    data_root.mkdir()
    state = ApiState(data_root=data_root)
    try:
        yield SimpleNamespace(
            state=state,
            data_root=data_root,
            tmp_path=tmp_path,
        )
    finally:
        state.agent_manager.shutdown()


def _create_subject(data_root: Path, name: str) -> Path:
    root = data_root / name
    root.mkdir(parents=True, exist_ok=True)
    return root


def test_templates_get_payload_returns_all_vertebrae(env):
    source = _create_subject(env.data_root, "source")
    _save_template(source, "L1", "高剂量X线/R01.jpg", sign=-1)
    payload = _templates_get_payload(
        env.state, {"subject": ["source"]}
    )
    assert payload["subject"] == "source"
    assert set(payload["templates"]) == set(VERTEBRAE)
    assert len(payload["templates"]["L1"]) == 1
    variant = payload["templates"]["L1"][0]
    assert variant["source_image"] == "高剂量X线/R01.jpg"
    assert variant["version"] == 1
    assert variant["active"] is True
    assert variant["sign"] == -1
    assert payload["templates"]["L2"] == []
    with pytest.raises(ApiError) as missing:
        _templates_get_payload(env.state, {})
    assert missing.value.status == 400


def test_import_into_empty_target_versions_active_and_undo(env):
    source = _create_subject(env.data_root, "source")
    target = _create_subject(env.data_root, "target")
    _save_template(source, "L1", "高剂量X线/R01.jpg", sign=1)
    _save_template(source, "L1", "高剂量X线/R02.jpg", sign=-1)
    _save_template(source, "L2", "高剂量X线/R03.jpg", sign=1)
    source_session = Session(source)
    source_active = source_session.template("L1")
    assert source_active is not None
    assert source_active.source_image == "高剂量X线/R02.jpg"
    assert source_active.version == 2

    result = _import_templates_payload(
        env.state,
        {"subject": "target", "source_subject": "source"},
    )
    assert result["ok"] is True
    assert result["subject"] == "target"
    assert result["source_subject"] == "source"
    assert [item["version"] for item in result["imported"]["L1"]] == [1, 2]
    assert [item["source_image"] for item in result["imported"]["L1"]] == [
        "高剂量X线/R01.jpg",
        "高剂量X线/R02.jpg",
    ]
    assert len(result["imported"]["L2"]) == 1
    no_source = [
        item for item in result["skipped"] if item["reason"] == "no_source_template"
    ]
    assert {item["vertebra"] for item in no_source} == set(VERTEBRAE) - {"L1", "L2"}
    assert all(item["source_image"] == "" for item in no_source)

    target_session = Session(target)
    assert [v.version for v in target_session.template_variants_for("L1")] == [1, 2]
    active = target_session.template("L1")
    assert active is not None
    assert active.source_image == source_active.source_image
    assert active.version == source_active.version
    assert target_session.template("L2") is not None
    assert result["templates"]["L1"][1]["active"] is True

    import_log = _history_log_payload(env.state, {"subject": ["target"]})
    import_entry = import_log["entries"][import_log["position"] - 1]
    assert import_entry["series"] is None
    assert import_entry["frame"] is None

    undo = _history_step_payload(env.state, {"subject": "target"}, "undo")
    assert undo["action"] == "导入模板（来自 source）"
    restored = Session(target)
    assert restored.template("L1") is None
    assert restored.template_variants_for("L1") == []
    assert not restored.store.templates_path.exists()
    redo = _history_step_payload(env.state, {"subject": "target"}, "redo")
    assert redo["ok"] is True
    assert Session(target).template("L2") is not None


def test_import_skips_existing_and_all_skipped_is_read_only(env):
    source = _create_subject(env.data_root, "source")
    target = _create_subject(env.data_root, "target")
    _save_template(source, "L1", "高剂量X线/R01.jpg", sign=1)
    _save_template(source, "L1", "高剂量X线/R02.jpg", sign=1)
    _save_template(target, "L1", "高剂量X线/R01.jpg", sign=-1)
    target_session = Session(target)
    assert target_session.template("L1") is not None
    assert target_session.template("L1").version == 1

    result = _import_templates_payload(
        env.state,
        {
            "subject": "target",
            "source_subject": "source",
            "vertebrae": ["L1"],
        },
    )
    assert result["skipped"] == [
        {
            "vertebra": "L1",
            "source_image": "高剂量X线/R01.jpg",
            "reason": "source_exists",
        }
    ]
    assert result["imported"]["L1"] == [
        {"version": 2, "source_image": "高剂量X线/R02.jpg"}
    ]
    reloaded = Session(target)
    by_source = {
        item.source_image: item
        for item in reloaded.template_variants_for("L1")
    }
    assert by_source["高剂量X线/R01.jpg"].endplate.sign == -1
    assert by_source["高剂量X线/R01.jpg"].version == 1
    assert by_source["高剂量X线/R02.jpg"].version == 2
    # Original target active selection is preserved when another variant is added.
    active = reloaded.template("L1")
    assert active is not None
    assert active.source_image == "高剂量X线/R01.jpg"
    assert active.version == 1

    templates_before = reloaded.store.templates_path.read_bytes()
    history_before = len(env.state.history_for(target).undo)
    second = _import_templates_payload(
        env.state,
        {
            "subject": "target",
            "source_subject": "source",
            "vertebrae": ["L1"],
        },
    )
    assert second["imported"] == {}
    assert {item["reason"] for item in second["skipped"]} == {"source_exists"}
    assert len(second["skipped"]) == 2
    assert reloaded.store.templates_path.read_bytes() == templates_before
    assert len(env.state.history_for(target).undo) == history_before


def test_import_overwrite_existing_replaces_and_keeps_target_active(env):
    source = _create_subject(env.data_root, "source")
    target = _create_subject(env.data_root, "target")
    _save_template(source, "L1", "高剂量X线/R01.jpg", sign=1)
    _save_template(target, "L1", "高剂量X线/R01.jpg", sign=-1)
    _save_template(target, "L1", "高剂量X线/R02.jpg", sign=-1)
    before = Session(target)
    active_before = before.template("L1")
    assert active_before is not None
    assert active_before.source_image == "高剂量X线/R02.jpg"
    assert active_before.version == 2

    result = _import_templates_payload(
        env.state,
        {
            "subject": "target",
            "source_subject": "source",
            "vertebrae": ["L1"],
            "overwrite_existing": True,
        },
    )
    assert result["imported"]["L1"] == [
        {"version": 3, "source_image": "高剂量X线/R01.jpg"}
    ]
    assert result["skipped"] == []
    reloaded = Session(target)
    variants = reloaded.template_variants_for("L1")
    assert len(variants) == 2
    by_source = {item.source_image: item for item in variants}
    assert by_source["高剂量X线/R01.jpg"].endplate.sign == 1
    assert by_source["高剂量X线/R01.jpg"].version == 3
    assert by_source["高剂量X线/R02.jpg"].endplate.sign == -1
    assert by_source["高剂量X线/R02.jpg"].version == 2
    active = reloaded.template("L1")
    assert active is not None
    assert active.source_image == "高剂量X线/R02.jpg"
    assert active.version == 2

    # Importing the same source again with overwrite bumps the version without
    # duplicating the variant.
    again = _import_templates_payload(
        env.state,
        {
            "subject": "target",
            "source_subject": "source",
            "vertebrae": ["L1"],
            "overwrite_existing": True,
        },
    )
    assert again["imported"]["L1"] == [
        {"version": 4, "source_image": "高剂量X线/R01.jpg"}
    ]
    assert len(Session(target).template_variants_for("L1")) == 2


def test_import_validation_and_no_source_templates(env):
    source = _create_subject(env.data_root, "source")
    target = _create_subject(env.data_root, "target")
    with pytest.raises(ApiError) as same:
        _import_templates_payload(
            env.state,
            {"subject": "target", "source_subject": "target"},
        )
    assert same.value.status == 400
    assert same.value.message == "source and target subject must differ"
    with pytest.raises(ApiError) as bad_vertebra:
        _import_templates_payload(
            env.state,
            {
                "subject": "target",
                "source_subject": "source",
                "vertebrae": ["L9"],
            },
        )
    assert bad_vertebra.value.status == 400
    with pytest.raises(ApiError) as bad_type:
        _import_templates_payload(
            env.state,
            {
                "subject": "target",
                "source_subject": "source",
                "vertebrae": "L1",
            },
        )
    assert bad_type.value.status == 400

    result = _import_templates_payload(
        env.state,
        {"subject": "target", "source_subject": "source"},
    )
    assert result["imported"] == {}
    assert len(result["skipped"]) == len(VERTEBRAE)
    assert {item["reason"] for item in result["skipped"]} == {
        "no_source_template"
    }
    assert not (target / ".anno" / "templates.json").exists()
    assert env.state.history_for(target).undo == []


def _preview_dataset(env):
    subject = _create_subject(env.data_root, "0001")
    series_dir = subject / "低剂量X线序列"
    frames = []
    for index in range(1, 6):
        image = series_dir / f"f{index:04d}.jpg"
        _make_image(image)
        frames.append(image)
    _save_template(subject, "L1", "低剂量X线序列/f0001.jpg", sign=1)
    _save_template(subject, "L2", "低剂量X线序列/f0001.jpg", sign=1)
    # f0002: confirmed L1, draft L2 -> both skipped, reasons confirmed/existing.
    _draft(subject, frames[1], "L1", review_state="confirmed")
    _draft(subject, frames[1], "L2", review_state="draft")
    # f0003: confirmed missing L1; L2 planned.
    _missing(subject, frames[2], "L1", review_state="confirmed")
    # f0004: draft missing L1 -> reason missing; confirmed L2.
    _missing(subject, frames[3], "L1", review_state="draft")
    _draft(subject, frames[3], "L2", review_state="confirmed")
    return subject, frames


def test_batch_preview_matches_apply_and_is_read_only(env):
    subject, _frames = _preview_dataset(env)
    body = {
        "subject": "0001",
        "series": "低剂量X线序列",
        "frame": "f0001.jpg",
        "vertebra": "L1",
        "count": 4,
        "all_templates": True,
    }
    tree_before = _snapshot_tree(subject)
    undo_before = len(env.state.history_for(subject).undo)
    preview = _batch_preview_payload(env.state, body)
    assert _snapshot_tree(subject) == tree_before
    assert len(env.state.history_for(subject).undo) == undo_before

    assert preview["ok"] is True
    assert preview["subject"] == "0001"
    assert preview["series"] == "低剂量X线序列"
    assert preview["frame"] == "f0001.jpg"
    assert preview["repeat"] is None
    assert preview["count_requested"] == 4
    assert preview["count_actual"] == 4
    assert preview["all_templates"] is True
    assert preview["vertebrae"] == ["L1", "L2"]
    assert preview["total_planned"] == 3
    assert preview["total_skipped"] == 5
    assert preview["frames"] == [
        {
            "frame": "f0002.jpg",
            "index": 2,
            "planned": [],
            "overwritten": [],
            "skipped": [
                {"vertebra": "L1", "reason": "confirmed"},
                {"vertebra": "L2", "reason": "existing"},
            ],
        },
        {
            "frame": "f0003.jpg",
            "index": 3,
            "planned": ["L2"],
            "overwritten": [],
            "skipped": [{"vertebra": "L1", "reason": "confirmed"}],
        },
        {
            "frame": "f0004.jpg",
            "index": 4,
            "planned": [],
            "overwritten": [],
            "skipped": [
                {"vertebra": "L1", "reason": "missing"},
                {"vertebra": "L2", "reason": "confirmed"},
            ],
        },
        {
            "frame": "f0005.jpg",
            "index": 5,
            "planned": ["L1", "L2"],
            "overwritten": [],
            "skipped": [],
        },
    ]

    applied = _batch_apply_payload(env.state, body)
    assert applied["created"] == preview["total_planned"]
    assert applied["skipped"] == preview["total_skipped"]
    assert applied["failed"] == 0


def test_batch_preview_single_vertebra_repeat_and_edge_cases(env):
    subject = _create_subject(env.data_root, "0001")
    series_dir = subject / "高剂量X线"
    frames = []
    for index in range(1, 4):
        image = series_dir / f"R{index:02d}.jpg"
        _make_image(image)
        frames.append(image)
    _save_template(subject, "L1", "高剂量X线/R01.jpg", sign=1)
    _draft(subject, frames[1], "L1", review_state="confirmed")
    # A repeat-scope draft on the same frame must not leak into primary preview.
    repeat_session = Session(subject)
    repeat_session.open_repeat(frames[1], "R2", 160, 120)
    template = repeat_session.template("L1")
    assert template is not None
    repeat_measurement = Measurement.from_template(
        template, Transform(cx=70, cy=50, lam=0.8, phi_deg=0.0)
    )
    repeat_measurement.review_state = "draft"
    repeat_measurement.source = "human"
    repeat_session.add_measurement(repeat_measurement)

    primary = _batch_preview_payload(
        env.state,
        {
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R01.jpg",
            "vertebra": "L1",
            "count": 2,
        },
    )
    assert primary["all_templates"] is False
    assert primary["vertebrae"] == ["L1"]
    assert primary["frames"][0]["planned"] == []
    assert primary["frames"][0]["skipped"] == [
        {"vertebra": "L1", "reason": "confirmed"}
    ]
    assert primary["frames"][1]["planned"] == ["L1"]
    assert primary["total_planned"] == 1
    assert primary["total_skipped"] == 1

    repeat = _batch_preview_payload(
        env.state,
        {
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R01.jpg",
            "vertebra": "L1",
            "count": 1,
            "repeat": "R2",
        },
    )
    assert repeat["repeat"] == "R2"
    assert repeat["frames"][0]["planned"] == []
    assert repeat["frames"][0]["skipped"] == [
        {"vertebra": "L1", "reason": "existing"}
    ]

    # No frames after the current one returns an empty preview, not an error.
    empty = _batch_preview_payload(
        env.state,
        {
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R03.jpg",
            "vertebra": "L1",
            "count": 2,
        },
    )
    assert empty["frames"] == []
    assert empty["count_requested"] == 2
    assert empty["count_actual"] == 0
    assert empty["total_planned"] == 0
    assert empty["total_skipped"] == 0

    for bad_count in (0, 51, -1, "x", True):
        with pytest.raises(ApiError) as invalid:
            _batch_preview_payload(
                env.state,
                {
                    "subject": "0001",
                    "series": "高剂量X线",
                    "frame": "R01.jpg",
                    "vertebra": "L1",
                    "count": bad_count,
                },
            )
        assert invalid.value.status == 400


def test_batch_preview_rejects_missing_templates(env):
    subject = _create_subject(env.data_root, "0001")
    image = subject / "高剂量X线" / "R01.jpg"
    _make_image(image)
    _make_image(subject / "高剂量X线" / "R02.jpg")
    base = {
        "subject": "0001",
        "series": "高剂量X线",
        "frame": "R01.jpg",
        "vertebra": "L1",
        "count": 1,
    }
    with pytest.raises(ApiError) as all_missing:
        _batch_preview_payload(
            env.state, {**base, "all_templates": True}
        )
    assert all_missing.value.status == 400
    assert all_missing.value.message == "no active templates available"
    with pytest.raises(ApiError) as single_missing:
        _batch_preview_payload(env.state, base)
    assert single_missing.value.status == 400
    assert "L1 has no active template" in single_missing.value.message


def test_batch_overwrite_drafts_preview_apply_protection_and_undo(env):
    subject, frames = _preview_dataset(env)
    body = {
        "subject": "0001",
        "series": "低剂量X线序列",
        "frame": "f0001.jpg",
        "vertebra": "L1",
        "count": 4,
        "all_templates": True,
    }
    original_session = Session(subject)
    original_frames = {
        image.name: original_session.open_image(image, 160, 120).to_dict()
        for image in frames[1:4]
    }

    tree_before = _snapshot_tree(subject)
    undo_before = len(env.state.history_for(subject).undo)
    preview = _batch_preview_payload(env.state, body)
    assert preview["overwrite_drafts"] is False
    assert preview["total_overwritten"] == 0
    assert preview["total_planned"] == 3
    assert preview["total_skipped"] == 5
    assert all(item["overwritten"] == [] for item in preview["frames"])
    assert _snapshot_tree(subject) == tree_before
    assert len(env.state.history_for(subject).undo) == undo_before

    overwrite_body = {**body, "overwrite_drafts": True}
    preview_overwrite = _batch_preview_payload(env.state, overwrite_body)
    assert preview_overwrite["overwrite_drafts"] is True
    assert preview_overwrite["total_planned"] == 3
    assert preview_overwrite["total_overwritten"] == 1
    assert preview_overwrite["total_skipped"] == 4
    assert _snapshot_tree(subject) == tree_before
    assert len(env.state.history_for(subject).undo) == undo_before

    by_frame = {
        item["frame"]: item for item in preview_overwrite["frames"]
    }
    assert by_frame["f0002.jpg"]["planned"] == []
    assert by_frame["f0002.jpg"]["overwritten"] == ["L2"]
    assert by_frame["f0002.jpg"]["skipped"] == [
        {"vertebra": "L1", "reason": "confirmed"}
    ]
    assert by_frame["f0003.jpg"]["planned"] == ["L2"]
    assert by_frame["f0003.jpg"]["overwritten"] == []
    assert by_frame["f0003.jpg"]["skipped"] == [
        {"vertebra": "L1", "reason": "confirmed"}
    ]
    assert by_frame["f0004.jpg"]["planned"] == []
    assert by_frame["f0004.jpg"]["overwritten"] == []
    assert by_frame["f0004.jpg"]["skipped"] == [
        {"vertebra": "L1", "reason": "missing"},
        {"vertebra": "L2", "reason": "confirmed"},
    ]
    assert by_frame["f0005.jpg"]["planned"] == ["L1", "L2"]
    assert by_frame["f0005.jpg"]["overwritten"] == []
    assert by_frame["f0005.jpg"]["skipped"] == []

    applied = _batch_apply_payload(env.state, overwrite_body)
    assert applied["overwrite_drafts"] is True
    assert applied["created"] == preview_overwrite["total_planned"] == 3
    assert applied["overwritten"] == preview_overwrite["total_overwritten"] == 1
    assert applied["total_overwritten"] == 1
    assert applied["skipped"] == preview_overwrite["total_skipped"] == 4
    assert applied["failed"] == 0
    assert applied["by_vertebra"]["L2"]["overwritten"] == 1
    assert applied["by_vertebra"]["L2"]["created"] == 2
    assert applied["by_vertebra"]["L2"]["skipped"] == 1
    assert applied["by_vertebra"]["L1"]["overwritten"] == 0
    assert applied["by_vertebra"]["L1"]["created"] == 1
    assert applied["by_vertebra"]["L1"]["skipped"] == 3

    after_session = Session(subject)
    f0002 = after_session.open_image(frames[1], 160, 120).to_dict()
    f0003 = after_session.open_image(frames[2], 160, 120).to_dict()
    f0004 = after_session.open_image(frames[3], 160, 120).to_dict()
    f0005 = after_session.open_image(frames[4], 160, 120).to_dict()

    # Confirmed records and missing records are untouched.
    assert f0002["vertebrae"]["L1"] == original_frames["f0002.jpg"]["vertebrae"]["L1"]
    assert f0003["missing"]["L1"] == original_frames["f0003.jpg"]["missing"]["L1"]
    assert f0004["vertebrae"]["L2"] == original_frames["f0004.jpg"]["vertebrae"]["L2"]
    assert f0004["missing"]["L1"] == original_frames["f0004.jpg"]["missing"]["L1"]
    assert "L2" not in original_frames["f0003.jpg"]["vertebrae"]
    assert original_frames["f0002.jpg"]["vertebrae"]["L2"]["review_state"] == "draft"
    assert f0002["vertebrae"]["L2"] != original_frames["f0002.jpg"]["vertebrae"]["L2"]

    # Existing draft on f0002 was replaced with an interpolated fresh draft.
    overwritten_draft = f0002["vertebrae"]["L2"]
    assert overwritten_draft["review_state"] == "draft"
    assert overwritten_draft["transform"]["cx"] == pytest.approx(76.6667, abs=1e-3)
    assert overwritten_draft["transform"]["cy"] == pytest.approx(56.6667, abs=1e-3)
    assert overwritten_draft["transform"]["lam"] == pytest.approx(0.9333, abs=1e-3)
    assert overwritten_draft["centroid"][0] != pytest.approx(70.0)

    assert f0003["vertebrae"]["L2"]["review_state"] == "draft"
    assert f0005["vertebrae"]["L2"]["review_state"] == "draft"
    assert set(f0005["vertebrae"]) == {"L1", "L2"}
    assert f0002["vertebrae"]["L1"]["review_state"] == "confirmed"
    assert f0004["vertebrae"]["L2"]["review_state"] == "confirmed"
    assert f0003["missing"]["L1"]["review_state"] == "confirmed"
    assert f0004["missing"]["L1"]["review_state"] == "draft"

    log = _history_log_payload(env.state, {"subject": ["0001"]})
    latest = log["entries"][log["position"] - 1]
    assert latest["label"] == "批量应用全部模板"
    assert latest["series"] == "低剂量X线序列"
    assert latest["frame"] == "f0001.jpg"

    undo = _history_step_payload(env.state, {"subject": "0001"}, "undo")
    assert undo["action"] == "批量应用全部模板"
    reverted = Session(subject)
    for image in frames[1:4]:
        assert reverted.open_image(image, 160, 120).to_dict() == original_frames[image.name]
    assert not reverted.store.frame_path(frames[4]).exists()
    assert reverted.open_image(frames[1], 160, 120).vertebrae["L2"].centroid[0] == pytest.approx(70.0)
