from pathlib import Path

import numpy as np
import pytest
from PIL import Image

from lumbarlabel.core import mcp_ops
from lumbarlabel.core.models import FrameAnnotation
from lumbarlabel.core.session import Session
from lumbarlabel.core.store import scan_subject


@pytest.fixture(autouse=True)
def _tmp_data_root(monkeypatch, tmp_path: Path):
    monkeypatch.setenv("LUMBARLABEL_DATA_ROOT", str(tmp_path))
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)


def _make_subject(tmp_path: Path) -> Path:
    root = tmp_path / "S01"
    high = root / "高剂量X线"
    low = root / "低剂量X线序列"
    high.mkdir(parents=True)
    low.mkdir(parents=True)
    for i in range(1, 3):
        Image.fromarray(np.full((120, 160), 25, dtype=np.uint8), mode="L").save(
            high / f"R{i:02d}.jpg"
        )
    for i in range(1, 4):
        Image.fromarray(np.full((120, 160), 220, dtype=np.uint8), mode="L").save(
            low / f"f{i:04d}.jpg"
        )
    return root


def _save_template(root: Path, vertebra: str = "L3", source: str = "高剂量X线/R01.jpg", version: int = 1):
    session = Session(root)
    from lumbarlabel.core.models import Template

    template = Template.build(
        vertebra,
        [[20, 20], [70, 20], [70, 80], [20, 80]],
        [0, 1],
        source,
        sign=-1,
    )
    template.version = version
    session.templates[vertebra] = template
    session.template_variants.setdefault(vertebra, []).append(template)
    session._persist_templates()
    return template


def test_mcp_ops_subject_listing_and_context(tmp_path: Path):
    root = _make_subject(tmp_path)
    _save_template(root)
    subjects = mcp_ops.list_subjects(str(tmp_path))
    assert [item["name"] for item in subjects] == ["S01"]
    series = mcp_ops.list_series(str(root))
    assert {item["name"] for item in series} == {"高剂量X线", "低剂量X线序列"}

    low = next(s for s in scan_subject(root) if s.kind == "low_dose")
    frames = mcp_ops.list_frames(str(root), "low_dose", data_root=str(tmp_path))
    assert frames["count"] == 3
    assert frames["frames"][0]["name"] == "f0001.jpg"

    context = mcp_ops.get_frame_context(str(root), "low_dose", "f0002.jpg")
    assert context["image_size"] == [160, 120]
    assert context["frame_status"] == "none"
    assert context["templates"]["L3"][0]["version"] == 1
    assert context["templates"]["L3"][0]["angle_deg"] == pytest.approx(0.0)


def test_mcp_ops_render_and_save_draft_is_transactional_and_draft_only(tmp_path: Path):
    root = _make_subject(tmp_path)
    _save_template(root)
    candidate = {
        "vertebra": "L3",
        "cx": 80.0,
        "cy": 60.0,
        "lam": 0.5,
        "phi_deg": 5.0,
        "sign": -1,
        "template_version": 1,
    }
    out = tmp_path / "preview.png"
    meta = mcp_ops.render_frame(
        str(root),
        "low_dose",
        "f0002",
        candidates=[candidate],
        show_existing=False,
        grid=True,
        crop_bbox=[0, 0, 160, 120],
        output_path=str(out),
    )
    assert out.exists()
    assert meta["frame"] == "f0002.jpg"
    assert meta["overlays"][0]["label"] == "L3"

    saved = mcp_ops.save_draft(
        str(root),
        "low_dose",
        "f0002.jpg",
        "L3",
        cx=80.0,
        cy=60.0,
        lam=0.5,
        phi_deg=5.0,
        sign=-1,
        template_version=1,
        source="llm",
    )
    assert saved["ok"] is True
    assert saved["review_state"] == "draft"
    assert saved["source"] == "llm"
    assert saved["template_version"] == 1
    store = Session(root).store
    image = next(s for s in scan_subject(root) if s.kind == "low_dose").images[1]
    frame = store.load_frame(image, 160, 120)
    assert "L3" in frame.vertebrae
    measurement = frame.vertebrae["L3"]
    assert measurement.review_state == "draft"
    assert measurement.source == "llm"
    assert measurement.edge_score is not None
    assert frame.vertebrae["L3"].centroid == [80.0, 60.0]


def test_mcp_ops_explicit_template_version_is_respected(tmp_path: Path):
    root = _make_subject(tmp_path)
    _save_template(root, version=1)
    from lumbarlabel.core.models import Template

    second = Template.build(
        "L3",
        [[0, 0], [20, 0], [20, 20], [0, 20]],
        [0, 1],
        "高剂量X线/R02.jpg",
        sign=1,
    )
    second.version = 2
    session = Session(root)
    session.template_variants["L3"].append(second)
    session.templates["L3"] = second
    session._persist_templates()

    meta = mcp_ops.render_frame(
        str(root),
        "low_dose",
        "f0001",
        candidates=[
            {
                "vertebra": "L3",
                "cx": 80.0,
                "cy": 60.0,
                "lam": 0.5,
                "phi_deg": 0.0,
                "template_version": 1,
            }
        ],
        show_existing=False,
    )
    assert meta["overlays"][0]["label"] == "L3"
    # Explicitly selecting the first variant must not fail and must use its area.
    saved = mcp_ops.save_draft(
        str(root),
        "low_dose",
        "f0001",
        "L3",
        cx=80.0,
        cy=60.0,
        lam=0.5,
        phi_deg=0.0,
        template_version=1,
    )
    assert saved["template_version"] == 1
    with pytest.raises(ValueError):
        mcp_ops.save_draft(
            str(root),
            "low_dose",
            "f0001",
            "L3",
            cx=80.0,
            cy=60.0,
            lam=0.5,
            phi_deg=0.0,
            template_version=99,
        )


def test_mcp_server_registers_tools():
    pytest.importorskip("mcp")
    from lumbarlabel import mcp_server

    tools = mcp_server.server._tool_manager.list_tools()
    names = {tool.name for tool in tools}
    assert {
        "render_frame",
        "render_template",
        "save_draft",
        "save_drafts",
        "mark_missing",
        "track_from_previous",
        "get_frame_context",
    } <= names


def test_save_drafts_auto_crop_missing_and_tracking(tmp_path: Path):
    root = _make_subject(tmp_path)
    # identical patterned f0001/f0002 so simple tracking stays near the seed
    image_path = next(s for s in scan_subject(root) if s.kind == "low_dose").images[0]
    yy, xx = np.mgrid[0:120, 0:160]
    pattern = (110 + 45 * np.sin(xx / 7.0) * np.cos(yy / 5.0)).astype(np.uint8)
    Image.fromarray(pattern, mode="L").save(image_path)
    Image.fromarray(pattern, mode="L").save(image_path.with_name("f0002.jpg"))
    _save_template(root)
    _save_template(root, "L1")
    mcp_ops.save_draft(
        str(root),
        "low_dose",
        "f0001",
        "L3",
        80.0,
        60.0,
        0.5,
        5.0,
        sign=-1,
        template_version=1,
    )
    tracked = mcp_ops.track_from_previous(str(root), "low_dose", "f0002", vertebrae=["L3"])
    assert tracked["found"] is True
    assert tracked["anchor_frame"] == "f0001.jpg"
    assert tracked["candidates"][0]["vertebra"] == "L3"
    assert tracked["candidates"][0]["confidence"] > 0.8

    out = tmp_path / "auto.png"
    meta = mcp_ops.render_frame(
        str(root),
        "low_dose",
        "f0002",
        candidates=[tracked["candidates"][0]],
        show_existing=False,
        auto_crop=True,
        grid=False,
        output_path=str(out),
    )
    assert out.exists()
    x0, y0, x1, y1 = meta["view_bbox"]
    assert x1 - x0 < 160 and y1 - y0 < 120

    batch = mcp_ops.save_drafts(
        str(root),
        "low_dose",
        "f0002",
        [
            {
                "vertebra": "L3",
                "cx": 80.0,
                "cy": 60.0,
                "lam": 0.5,
                "phi_deg": 5.0,
                "template_version": 1,
            },
            {
                "vertebra": "L1",
                "cx": 60.0,
                "cy": 40.0,
                "lam": 0.5,
                "phi_deg": 0.0,
                "template_version": 1,
            },
        ],
    )
    assert batch["saved"] == 2
    assert batch["frame_status"] == "draft"
    assert {item["vertebra"] for item in batch["results"]} == {"L1", "L3"}

    missing = mcp_ops.mark_missing(
        str(root), "low_dose", "f0002", "S1", reason="out_of_view", note="not visible"
    )
    assert missing["frame_status"] == "draft"
    context = mcp_ops.get_frame_context(str(root), "low_dose", "f0002")
    assert context["missing"]["S1"]["reason"] == "out_of_view"
    with pytest.raises(ValueError):
        mcp_ops.mark_missing(str(root), "low_dose", "f0002", "S1", reason="bogus")
