from pathlib import Path

import numpy as np
import pytest
from PIL import Image

from lumbarlabel.core import mcp_ops
from lumbarlabel.core.models import (
    Measurement,
    MissingRecord,
    Template,
    Transform,
    VERTEBRAE,
    frame_status,
)
from lumbarlabel.core.session import Session
from lumbarlabel.core.store import scan_subject


@pytest.fixture(autouse=True)
def _tmp_data_root(monkeypatch, tmp_path: Path):
    monkeypatch.setenv("LUMBARLABEL_DATA_ROOT", str(tmp_path))
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)


def _make_subject(tmp_path: Path, frames: int = 4) -> Path:
    root = tmp_path / "S01"
    high = root / "高剂量X线"
    low = root / "低剂量X线序列"
    high.mkdir(parents=True)
    low.mkdir(parents=True)
    Image.fromarray(np.full((120, 160), 25, dtype=np.uint8), mode="L").save(
        high / "R01.jpg"
    )
    yy, xx = np.mgrid[0:120, 0:160]
    pattern = (110 + 45 * np.sin(xx / 7.0) * np.cos(yy / 5.0)).astype(np.uint8)
    for index in range(1, frames + 1):
        Image.fromarray(pattern, mode="L").save(low / f"f{index:04d}.jpg")
    return root


def _save_template(root: Path, vertebra: str = "L3", source: str = "高剂量X线/R01.jpg"):
    session = Session(root)
    template = Template.build(
        vertebra,
        [[20, 20], [70, 20], [70, 80], [20, 80]],
        [0, 1],
        source,
        sign=-1,
    )
    session.save_template(template)
    return session, template


def _confirmed_measurement(template: Template, cx: float = 80.0, cy: float = 60.0):
    measurement = Measurement.from_template(
        template, Transform(cx=cx, cy=cy, lam=0.5, phi_deg=0.0)
    )
    measurement.review_state = "confirmed"
    return measurement


def _low_images(root: Path):
    return next(s for s in scan_subject(root) if s.kind == "low_dose").images


def test_confirmed_annotations_protected_until_explicit_overwrite(tmp_path: Path):
    root = _make_subject(tmp_path)
    session, template = _save_template(root)
    image = _low_images(root)[0]
    session.open_image(image, 160, 120)
    session.add_measurement(_confirmed_measurement(template))

    with pytest.raises(ValueError, match="confirmed"):
        mcp_ops.save_draft(
            str(root), "low_dose", image.name, "L3", 82, 62, 0.5, 0, template_version=1
        )
    with pytest.raises(ValueError, match="confirmed"):
        mcp_ops.mark_missing(str(root), "low_dose", image.name, "L3")

    saved = mcp_ops.save_draft(
        str(root),
        "low_dose",
        image.name,
        "L3",
        82,
        62,
        0.5,
        0,
        template_version=1,
        overwrite_confirmed=True,
    )
    assert saved["review_state"] == "draft"
    assert saved["source"] == "llm"


def test_mark_missing_from_mcp_is_draft_and_does_not_confirm_frame(tmp_path: Path):
    root = _make_subject(tmp_path)
    image = _low_images(root)[0]
    for vertebra in VERTEBRAE:
        result = mcp_ops.mark_missing(
            str(root), "low_dose", image.name, vertebra, reason="out_of_view"
        )
        assert result["review_state"] == "draft"
        assert result["source"] == "llm"
    session = Session(root)
    frame = session.open_image(image, 160, 120)
    assert frame_status(frame) == "draft"
    assert all(record.review_state == "draft" for record in frame.missing.values())
    assert frame.to_dict()["summary"]["draft"] == 6
    # Human-created missing records default to confirmed and complete the frame.
    confirm_test = _make_subject(tmp_path / "human")
    human_image = _low_images(confirm_test)[0]
    human_session = Session(confirm_test)
    human_session.open_image(human_image, 160, 120)
    for vertebra in VERTEBRAE:
        human_session.mark_missing(MissingRecord(vertebra=vertebra, reason="out_of_view"))
    assert frame_status(human_session.frame) == "confirmed"


def test_template_versions_stay_unique_and_measurements_record_source(tmp_path: Path):
    root = _make_subject(tmp_path)
    session, first = _save_template(root)
    second = Template.build(
        "L3", [[20, 20], [70, 20], [70, 80], [20, 80]], [0, 1], "高剂量X线/R02.jpg", sign=-1
    )
    session.save_template(second)
    assert [item.version for item in session.template_variants_for("L3")] == [1, 2]
    edited = Template.build(
        "L3", [[20, 20], [75, 20], [75, 85], [20, 85]], [0, 1], first.source_image, sign=-1
    )
    session.save_template(edited)
    versions = [item.version for item in session.template_variants_for("L3")]
    assert sorted(versions) == [2, 3]

    saved = mcp_ops.save_draft(
        str(root),
        "low_dose",
        _low_images(root)[0].name,
        "L3",
        80,
        60,
        0.5,
        0,
        template_version=3,
        template_source=first.source_image,
    )
    assert saved["template_source"] == first.source_image
    assert saved["lam"] == pytest.approx(0.5)
    with pytest.raises(ValueError):
        mcp_ops.save_draft(
            str(root),
            "low_dose",
            _low_images(root)[1].name,
            "L3",
            80,
            60,
            0.5,
            0,
            template_version=1,
            template_source="高剂量X线/R02.jpg",
        )


def test_render_output_cap_and_auto_crop_uses_candidates(tmp_path: Path):
    root = _make_subject(tmp_path)
    session = Session(root)
    l1 = Template.build(
        "L1", [[0, 0], [20, 0], [20, 20], [0, 20]], [0, 1], "高剂量X线/R01.jpg", sign=-1
    )
    l3 = Template.build(
        "L3", [[20, 20], [70, 20], [70, 80], [20, 80]], [0, 1], "高剂量X线/R01.jpg", sign=-1
    )
    session.save_template(l1)
    session.save_template(l3)
    image = _low_images(root)[0]
    # Existing annotation far on the left (should not influence candidate auto_crop)
    session.open_image(image, 160, 120)
    existing = Measurement.from_template(l1, Transform(cx=15, cy=15, lam=0.5, phi_deg=0))
    existing.review_state = "confirmed"
    session.add_measurement(existing)

    meta = mcp_ops.render_frame(
        str(root),
        "low_dose",
        image.name,
        candidates=[
            {
                "vertebra": "L3",
                "cx": 120,
                "cy": 80,
                "lam": 0.5,
                "phi_deg": 0,
                "template_version": 1,
            }
        ],
        show_existing=True,
        auto_crop=True,
        grid=False,
    )
    assert meta["crop_source"] == "candidates"
    x0, y0, x1, y1 = meta["view_bbox"]
    assert x0 > 60 and y0 > 30

    full = mcp_ops.render_frame(
        str(root),
        "low_dose",
        image.name,
        show_existing=False,
        crop_bbox=[0, 0, 160, 120],
        max_size=64,
        grid=False,
    )
    assert max(full["render_size"]) <= 64
    zoomed = mcp_ops.render_frame(
        str(root),
        "low_dose",
        image.name,
        show_existing=False,
        crop_bbox=[0, 0, 160, 120],
        zoom=500,
        max_size=64,
        grid=False,
    )
    assert max(zoomed["render_size"]) <= 64


def test_save_drafts_rejects_duplicates_invalid_values_and_ignores_candidate_source(
    tmp_path: Path,
):
    root = _make_subject(tmp_path)
    session, template = _save_template(root)
    image = _low_images(root)[0]
    base = {
        "vertebra": "L3",
        "cx": 80,
        "cy": 60,
        "lam": 0.5,
        "phi_deg": 0,
        "template_version": 1,
    }
    with pytest.raises(ValueError, match="duplicate"):
        mcp_ops.save_drafts(str(root), "low_dose", image.name, [base, dict(base)])
    assert not session.store.frame_path(image).exists()

    for bad in (
        {**base, "lam": 0},
        {**base, "lam": float("nan")},
        {**base, "sign": 0},
        {**base, "cx": float("inf")},
    ):
        with pytest.raises(ValueError):
            mcp_ops.save_drafts(str(root), "low_dose", image.name, [bad])
    assert not session.store.frame_path(image).exists()

    result = mcp_ops.save_drafts(
        str(root),
        "low_dose",
        image.name,
        [{**base, "source": "human"}],
        source="llm",
    )
    assert result["results"][0]["source"] == "llm"
    assert result["results"][0]["review_state"] == "draft"


def test_session_detects_external_frame_modification(tmp_path: Path):
    root = _make_subject(tmp_path)
    session, template = _save_template(root)
    image = _low_images(root)[0]
    first = Session(root)
    first.open_image(image, 160, 120)
    second = Session(root)
    second.open_image(image, 160, 120)
    second.add_measurement(_confirmed_measurement(template, cx=70, cy=50))
    with pytest.raises(OSError, match="外部修改"):
        first.add_measurement(_confirmed_measurement(template, cx=80, cy=60))
    # Existing memory state rolled back; a reload picks up the external write.
    first.open_image(image, 160, 120)
    assert first.measurement("L3") is not None
    assert first.measurement("L3").centroid == [70.0, 50.0]


def test_track_from_previous_reports_untracked_and_prefers_confirmed_anchor(
    tmp_path: Path,
):
    root = _make_subject(tmp_path, frames=4)
    session, l3_template = _save_template(root, "L3")
    l1 = Template.build(
        "L1", [[0, 0], [20, 0], [20, 20], [0, 20]], [0, 1], "高剂量X线/R01.jpg", sign=-1
    )
    session.save_template(l1)
    images = _low_images(root)
    # f0001: draft L3 anchor; f0002: confirmed L1 anchor; f0003 target.
    session.open_image(images[0], 160, 120)
    session.add_measurement(
        Measurement.from_template(l3_template, Transform(80, 60, 0.5, 0.0))
    )
    session.measurement("L3").source = "llm"
    session.measurement("L3").review_state = "draft"
    session.save_frame()
    session.open_image(images[1], 160, 120)
    confirmed_l1 = Measurement.from_template(l1, Transform(50, 50, 0.5, 0.0))
    confirmed_l1.review_state = "confirmed"
    session.add_measurement(confirmed_l1)

    result = mcp_ops.track_from_previous(
        str(root), "low_dose", images[2].name, max_lookback=3
    )
    assert result["found"] is True
    by_vertebra = {item["vertebra"]: item for item in result["candidates"]}
    assert "L3" in by_vertebra and "L1" in by_vertebra
    assert by_vertebra["L3"]["anchor_frame"] == images[0].name
    assert by_vertebra["L3"]["anchor_direction"] == "previous"
    assert by_vertebra["L3"]["anchor_is_draft"] is True
    assert by_vertebra["L1"]["anchor_frame"] == images[1].name
    assert by_vertebra["L1"]["anchor_direction"] == "previous"
    assert by_vertebra["L1"]["anchor_is_draft"] is False
    untracked = {item["vertebra"] for item in result["untracked"]}
    assert {"L2", "L4", "L5", "S1"} <= untracked


def test_render_distinguishes_draft_and_missing(tmp_path: Path):
    root = _make_subject(tmp_path)
    _save_template(root)
    image = _low_images(root)[0]
    mcp_ops.save_draft(
        str(root), "low_dose", image.name, "L3", 80, 60, 0.5, 0, template_version=1
    )
    mcp_ops.mark_missing(str(root), "low_dose", image.name, "L4", reason="occluded")
    meta = mcp_ops.render_frame(str(root), "low_dose", image.name, grid=False)
    overlay = next(item for item in meta["overlays"] if item["label"] == "L3")
    assert overlay["review_state"] == "draft"
    assert overlay["source"] == "llm"
    assert "draft" in overlay["detail"]
    assert any("missing L4" in line for line in meta["notes"])
    assert meta["missing"]["L4"]["review_state"] == "draft"


def test_subject_path_restricted_to_data_root(tmp_path: Path, monkeypatch):
    inside_root = tmp_path / "root"
    inside = inside_root / "S01" / "低剂量X线序列"
    inside.mkdir(parents=True)
    Image.fromarray(np.full((60, 80), 120, dtype=np.uint8), mode="L").save(
        inside / "f0001.jpg"
    )
    outside = tmp_path / "outside" / "S02"
    (outside / "low").mkdir(parents=True)
    Image.fromarray(np.full((60, 80), 120, dtype=np.uint8), mode="L").save(
        outside / "low" / "f0001.jpg"
    )
    monkeypatch.setenv("LUMBARLABEL_DATA_ROOT", str(inside_root))
    assert mcp_ops.resolve_subject("S01") == (inside_root / "S01").resolve()
    with pytest.raises(ValueError, match="inside data root"):
        mcp_ops.resolve_subject(str(outside))
    monkeypatch.setenv("LUMBARLABEL_ALLOW_ANY_PATH", "1")
    assert mcp_ops.resolve_subject(str(outside)) == outside.resolve()


def test_track_guard_stops_on_scale_anomaly(tmp_path: Path, monkeypatch):
    root = _make_subject(tmp_path, frames=3)
    session, template = _save_template(root)
    images = _low_images(root)
    session.open_image(images[0], 160, 120)
    session.add_measurement(_confirmed_measurement(template, cx=80, cy=60))
    # Force every tracked step to shrink to 40% of its previous scale.
    original = mcp_ops.track_similarity

    def drifting(prev_img, next_img, contour, centroid, prev_transform):
        cx, cy, lam, phi = prev_transform
        return {"cx": cx, "cy": cy, "lam": lam * 0.4, "phi_deg": phi}, 0.99

    monkeypatch.setattr(mcp_ops, "track_similarity", drifting)
    try:
        result = mcp_ops.track_from_previous(
            str(root), "low_dose", images[1].name, vertebrae=["L3"], max_lookback=2
        )
    finally:
        monkeypatch.setattr(mcp_ops, "track_similarity", original)
    assert result["found"] is False
    assert result["candidates"] == []
    assert result["untracked"][0]["vertebra"] == "L3"
    assert "tracking anomaly" in result["untracked"][0]["reason"]


def test_show_existing_false_has_no_image_metadata_or_header_leak(tmp_path: Path):
    import json

    root = _make_subject(tmp_path)
    session, template = _save_template(root)
    images = _low_images(root)
    image = images[0]
    candidate = {"vertebra": "L3", "quad": [[60, 40], [140, 40], [140, 110], [60, 110]]}
    clean_frame_img = tmp_path / "clean_frame.png"
    clean_ws_img = tmp_path / "clean_ws.png"
    mcp_ops.render_frame(
        str(root),
        "low_dose",
        image.name,
        candidates=[candidate],
        show_existing=False,
        grid=False,
        output_path=str(clean_frame_img),
    )
    mcp_ops.render_vertebra(
        str(root),
        "low_dose",
        image.name,
        "L3",
        candidate=candidate,
        grid=False,
        show_existing=False,
        output_path=str(clean_ws_img),
    )

    # Add a confirmed current-frame annotation, a draft missing record, and
    # an adjacent annotated frame; none may leak in blind rendering.
    session.open_image(image, 160, 120)
    session.add_measurement(_confirmed_measurement(template, cx=90, cy=70))
    session.mark_missing(
        MissingRecord(
            vertebra="L4",
            reason="blurred",
            review_state="confirmed",
            source="human",
        )
    )
    session.open_image(images[1], 160, 120)
    session.add_measurement(_confirmed_measurement(template, cx=91, cy=71))

    hidden_frame_img = tmp_path / "hidden_frame.png"
    meta = mcp_ops.render_frame(
        str(root),
        "low_dose",
        image.name,
        candidates=[candidate],
        show_existing=False,
        grid=False,
        output_path=str(hidden_frame_img),
    )
    assert np.array_equal(
        np.asarray(Image.open(clean_frame_img)), np.asarray(Image.open(hidden_frame_img))
    )
    serialized = json.dumps(meta, ensure_ascii=False)
    assert "confirmed" not in serialized
    assert "draft" not in serialized
    assert "missing L4" not in serialized
    assert "blurred" not in serialized
    assert meta["frame_status"] == "hidden"
    assert meta["missing"] == {}
    assert meta["notes"] == []
    assert [o["label"] for o in meta["overlays"]] == ["L3"]

    hidden_ws_img = tmp_path / "hidden_ws.png"
    ws_meta = mcp_ops.render_vertebra(
        str(root),
        "low_dose",
        image.name,
        "L3",
        candidate=candidate,
        grid=False,
        show_existing=False,
        output_path=str(hidden_ws_img),
    )
    assert np.array_equal(
        np.asarray(Image.open(clean_ws_img)), np.asarray(Image.open(hidden_ws_img))
    )
    assert ws_meta["frame_status"] == "hidden"
    assert ws_meta["existing"] is None
    assert ws_meta["existing_hidden"] is True
    assert ws_meta["missing"] == {}
    assert ws_meta["header_lines"][0].endswith("| existing=hidden")
    header_text = "\n".join(ws_meta["header_lines"])
    assert "existing=confirmed" not in header_text
    assert "source=human" not in header_text
    assert "source=llm" not in header_text
    assert "L4" not in header_text
    assert "blurred" not in header_text

    hidden_ctx = mcp_ops.get_frame_context(
        str(root), "low_dose", image.name, include_annotations=False
    )
    ctx_text = json.dumps(hidden_ctx, ensure_ascii=False)
    assert hidden_ctx["frame_status"] == "hidden"
    assert hidden_ctx["annotations"] == {}
    assert hidden_ctx["missing"] == {}
    assert hidden_ctx["previous_annotated_frames"] == []
    assert hidden_ctx["next_annotated_frames"] == []
    assert "90.0" not in ctx_text
    assert "confirmed" not in ctx_text
    assert hidden_ctx["unrecorded"] == list(VERTEBRAE)
    assert hidden_ctx["templates"]["L3"][0]["version"] == 1
    with pytest.raises(ValueError):
        mcp_ops.render_vertebra(
            str(root),
            "low_dose",
            image.name,
            "L3",
            template_version=template.version,
            show_existing=False,
        )


def test_mcp_repeat_scope_isolated_for_reads_writes_qc_and_tracking(tmp_path: Path):
    root = _make_subject(tmp_path)
    session, template = _save_template(root)
    _save_template(root, "L1")
    _save_template(root, "L2")
    _save_template(root, "S1")
    images = _low_images(root)
    image = images[0]
    primary = _confirmed_measurement(template, cx=80, cy=60)
    session.open_image(image, 160, 120)
    session.add_measurement(primary)
    repeat_measurement = _confirmed_measurement(template, cx=110, cy=90)
    repeat_measurement.review_state = "confirmed"
    session.open_repeat(image, "R2", 160, 120)
    session.add_measurement(repeat_measurement)
    # Repeat on next frame with same angle as repeat f0001 (no angle jump).
    repeat_next = _confirmed_measurement(template, cx=110, cy=90)
    repeat_next.review_state = "confirmed"
    session.open_repeat(images[1], "R2", 160, 120)
    session.add_measurement(repeat_next)
    # Primary next frame creates a large angle jump on primary only.
    primary_next = _confirmed_measurement(template, cx=80, cy=60)
    primary_next.angle_deg = 70.0
    primary_next.review_state = "confirmed"
    session.open_image(images[1], 160, 120)
    session.add_measurement(primary_next)

    # Context repeat reads only repeat annotations.
    ctx = mcp_ops.get_frame_context(
        str(root), "low_dose", image.name, repeat="R2"
    )
    assert ctx["repeat"] == "R2"
    assert ctx["annotations"]["L3"]["centroid"] == [110.0, 90.0]
    assert ctx["previous_annotated_frames"] == []

    # list_frames repeat reports repeat status only.
    frames = mcp_ops.list_frames(
        str(root), "low_dose", data_root=str(tmp_path), repeat="R2"
    )
    by_name = {row["name"]: row for row in frames["frames"]}
    assert by_name[image.name]["status"] == "partial"
    assert by_name[images[2].name]["status"] == "none"

    # Render with repeat must not change when primary changes.
    before = tmp_path / "repeat_before.png"
    after = tmp_path / "repeat_after.png"
    meta_before = mcp_ops.render_frame(
        str(root),
        "low_dose",
        image.name,
        repeat="R2",
        show_existing=True,
        grid=False,
        output_path=str(before),
    )
    assert meta_before["repeat"] == "R2"
    session.open_image(image, 160, 120)
    session.add_measurement(
        _confirmed_measurement(template, cx=20, cy=20),  # overwrite primary via session directly
    )
    # Direct session add replaces L3 in-memory; force primary write via new session
    writer = Session(root)
    writer.open_image(image, 160, 120)
    writer.frame.vertebrae["L3"] = _confirmed_measurement(template, cx=25, cy=25)
    writer.save_frame()
    meta_after = mcp_ops.render_frame(
        str(root),
        "low_dose",
        image.name,
        repeat="R2",
        show_existing=True,
        grid=False,
        output_path=str(after),
    )
    assert before.read_bytes() == after.read_bytes()
    assert meta_after["repeat"] == "R2"

    ws = mcp_ops.render_vertebra(
        str(root),
        "low_dose",
        image.name,
        "L3",
        candidate={"vertebra": "L3", "cx": 110, "cy": 90, "lam": 0.5, "phi_deg": 0},
        repeat="R2",
        show_existing=True,
        grid=False,
    )
    assert ws["repeat"] == "R2"
    assert ws["existing"]["centroid"] == [110.0, 90.0]

    # save_draft/save_drafts/mark_missing with repeat write repeat only.
    saved = mcp_ops.save_draft(
        str(root),
        "low_dose",
        image.name,
        "L1",
        70,
        50,
        0.5,
        0,
        template_version=1,
        repeat="R2",
    )
    assert saved["repeat"] == "R2"
    batch = mcp_ops.save_drafts(
        str(root),
        "low_dose",
        image.name,
        [
            {
                "vertebra": "L2",
                "cx": 60,
                "cy": 50,
                "lam": 0.5,
                "phi_deg": 0,
                "template_version": 1,
            }
        ],
        repeat="R2",
    )
    assert batch["repeat"] == "R2"
    missing = mcp_ops.mark_missing(
        str(root), "low_dose", image.name, "S1", reason="out_of_view", repeat="R2"
    )
    assert missing["repeat"] == "R2"

    primary_frame = Session(root).store.load_frame(image, 160, 120)
    assert set(primary_frame.vertebrae) == {"L3"}
    assert "L1" not in primary_frame.vertebrae
    assert "S1" not in primary_frame.missing
    repeat_frame = Session(root).store.load_repeat(image, "R2", 160, 120)
    assert {"L1", "L2", "L3"} <= set(repeat_frame.vertebrae)
    assert "S1" in repeat_frame.missing

    # get_qc_issues repeat does not leak primary QC issues.
    primary_qc = mcp_ops.get_qc_issues(str(root), data_root=str(tmp_path))
    assert any(issue["frame"] == images[1].name for issue in primary_qc["issues"])
    repeat_qc = mcp_ops.get_qc_issues(
        str(root), data_root=str(tmp_path), repeat="R2"
    )
    assert repeat_qc["repeat"] == "R2"
    assert not any(
        issue["kind"] == "angle_jump" and issue["frame"] == images[1].name
        for issue in repeat_qc["issues"]
    )

    # track_from_previous rejects repeat scope.
    with pytest.raises(ValueError, match="repeat"):
        mcp_ops.track_from_previous(
            str(root), "low_dose", image.name, repeat="R2"
        )

    # Invalid repeat ids are rejected by MCP ops too.
    with pytest.raises(ValueError, match="invalid repeat"):
        mcp_ops.save_draft(
            str(root), "low_dose", image.name, "L3", 80, 60, 0.5, 0,
            template_version=1, repeat="R[2]",
        )


def test_mcp_server_schemas_expose_repeat_and_call_tool_uses_repeat(tmp_path: Path):
    pytest.importorskip("mcp")
    import asyncio
    import json

    from lumbarlabel import mcp_server

    tools = {
        tool.name: tool
        for tool in mcp_server.server._tool_manager.list_tools()
    }
    for name in (
        "list_frames",
        "get_frame_context",
        "render_frame",
        "render_vertebra",
        "get_qc_issues",
        "track_from_previous",
        "save_draft",
        "save_drafts",
        "mark_missing",
    ):
        assert "repeat" in tools[name].parameters["properties"], name
    assert "repeat" in mcp_server.instructions

    root = _make_subject(tmp_path)
    _save_template(root)
    image = _low_images(root)[0]
    res = asyncio.run(
        mcp_server.server.call_tool(
            "save_draft",
            {
                "subject": str(root),
                "series": "low_dose",
                "frame": image.name,
                "vertebra": "L3",
                "cx": 80,
                "cy": 60,
                "lam": 0.5,
                "phi_deg": 0,
                "template_version": 1,
                "repeat": "R2",
            },
        )
    )
    assert not res.is_error
    payload = json.loads(res.content[0].text)
    assert payload["repeat"] == "R2"
    store = Session(root).store
    assert store.frame_path(image).exists() is False
    assert "L3" in store.load_repeat(image, "R2", 160, 120).vertebrae
