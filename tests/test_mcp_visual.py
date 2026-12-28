from pathlib import Path
import math

import numpy as np
import pytest
from PIL import Image

from lumbarlabel.core import geometry, mcp_ops
from lumbarlabel.core.models import Template
from lumbarlabel.core.session import Session
from lumbarlabel.core.store import scan_subject


@pytest.fixture(autouse=True)
def _tmp_data_root(monkeypatch, tmp_path: Path):
    monkeypatch.setenv("LUMBARLABEL_DATA_ROOT", str(tmp_path))
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)


def _make_subject(tmp_path: Path, width: int = 240, height: int = 200) -> Path:
    root = tmp_path / "S01"
    high = root / "高剂量X线"
    low = root / "低剂量X线序列"
    high.mkdir(parents=True)
    low.mkdir(parents=True)
    Image.fromarray(np.full((height, width), 25, dtype=np.uint8), mode="L").save(
        high / "R01.jpg"
    )
    yy, xx = np.mgrid[0:height, 0:width]
    pattern = (
        120 + 50 * np.sin(xx / 9.0) * np.cos(yy / 7.0)
    ).astype(np.uint8)
    Image.fromarray(pattern, mode="L").save(low / "f0001.jpg")
    Image.fromarray(pattern, mode="L").save(low / "f0002.jpg")
    return root


def _save_template(
    root: Path,
    vertebra: str = "L3",
    source: str = "高剂量X线/R01.jpg",
    version: int = 1,
) -> Template:
    session = Session(root)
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


def test_candidate_from_bbox_unrotated_and_rotated():
    root_template = Template.build(
        "L3", [[20, 20], [70, 20], [70, 80], [20, 80]], [0, 1], "R01.jpg", sign=-1
    )
    # Template bbox is 50 x 60.  Target box is exactly 2x -> lam == 2.
    res = mcp_ops.candidate_from_bbox([80, 40, 180, 160], root_template)
    assert res["cx"] == pytest.approx(130.0)
    assert res["cy"] == pytest.approx(100.0)
    assert res["lam"] == pytest.approx(2.0)
    assert res["phi_deg"] == pytest.approx(0.0)
    assert res["bbox"] == [80.0, 40.0, 180.0, 160.0]
    assert res["lam_clamped"] is False

    phi = geometry.wrap_deg(30.0 - root_template.endplate.angle_deg)
    local = geometry.similarity_apply(
        root_template.contour_array(),
        root_template.centroid_array(),
        (0.0, 0.0),
        1.0,
        phi,
    )
    low = local.min(axis=0)
    high = local.max(axis=0)
    tw, th = float(high[0] - low[0]), float(high[1] - low[1])
    # Scale rotated template bbox by 2 -> least-squares lam must recover 2.
    target = [
        50.0 - tw,
        40.0 - th,
        50.0 + tw,
        40.0 + th,
    ]
    shifted = mcp_ops.candidate_from_bbox(
        target, root_template, endplate_angle_deg=30.0
    )
    assert shifted["phi_deg"] == pytest.approx(30.0)
    assert shifted["lam"] == pytest.approx(2.0, rel=1e-6)
    assert shifted["cx"] == pytest.approx(50.0)
    assert shifted["cy"] == pytest.approx(40.0)

    # Non-uniform box uses least-squares width/height fit, then clamps lam.
    res_nonuniform = mcp_ops.candidate_from_bbox([0, 0, 75, 150], root_template)
    expected = (75 * 50 + 150 * 60) / (50**2 + 60**2)
    assert res_nonuniform["lam"] == pytest.approx(expected)
    huge = mcp_ops.candidate_from_bbox([0, 0, 2000, 2000], root_template)
    assert huge["lam"] == pytest.approx(8.0)
    assert huge["lam_clamped"] is True


def test_bbox_candidates_render_and_save_with_resolved_metadata(tmp_path: Path):
    root = _make_subject(tmp_path)
    _save_template(root)
    bbox_candidate = {
        "vertebra": "L3",
        "bbox": [70, 50, 170, 170],
        "endplate_angle_deg": 0.0,
        "template_version": 1,
    }
    out = tmp_path / "bbox_render.png"
    meta = mcp_ops.render_frame(
        str(root),
        "low_dose",
        "f0001",
        candidates=[bbox_candidate],
        show_existing=False,
        grid=False,
        output_path=str(out),
    )
    assert out.exists()
    assert meta["overlays"][0]["label"] == "L3"
    meta_candidate = meta["candidates"][0]
    assert meta_candidate["cx"] == pytest.approx(120.0)
    assert meta_candidate["cy"] == pytest.approx(110.0)
    assert meta_candidate["lam"] == pytest.approx(2.0)
    assert meta_candidate["phi_deg"] == pytest.approx(0.0)
    assert meta_candidate["bbox"] == [70.0, 50.0, 170.0, 170.0]
    assert meta_candidate["input_mode"] == "bbox"

    batch = mcp_ops.save_drafts(
        str(root), "low_dose", "f0001", [bbox_candidate]
    )
    assert batch["saved"] == 1
    row = batch["results"][0]
    assert row["cx"] == pytest.approx(120.0)
    assert row["cy"] == pytest.approx(110.0)
    assert row["lam"] == pytest.approx(2.0)
    assert row["phi_deg"] == pytest.approx(0.0)
    assert row["bbox"] == [70.0, 50.0, 170.0, 170.0]
    assert row["input_mode"] == "bbox"
    assert row["review_state"] == "draft"

    # save_draft also accepts bbox directly.
    single = mcp_ops.save_draft(
        str(root),
        "low_dose",
        "f0002",
        "L3",
        bbox=[70, 50, 170, 170],
    )
    assert single["cx"] == pytest.approx(120.0)
    assert single["lam"] == pytest.approx(2.0)

    # Persisted measurement already has the resolved transform parameters.
    store = Session(root).store
    image = next(s for s in scan_subject(root) if s.kind == "low_dose").images[1]
    frame = store.load_frame(image, 240, 200)
    measurement = frame.vertebrae["L3"]
    assert measurement.transform.cx == pytest.approx(120.0)
    assert measurement.transform.cy == pytest.approx(110.0)
    assert measurement.transform.lam == pytest.approx(2.0)


def test_adjust_candidate_relative_tuning_and_validation():
    candidate = {
        "vertebra": "L3",
        "cx": 100.0,
        "cy": 80.0,
        "lam": 0.5,
        "phi_deg": 85.0,
        "sign": -1,
        "template_version": 2,
        "template_source": "高剂量X线/R01.jpg",
    }
    adjusted = mcp_ops.adjust_candidate(
        candidate, dx=5.0, dy=-3.0, scale_factor=1.2, rotate_deg=10.0
    )
    assert adjusted["vertebra"] == "L3"
    assert adjusted["cx"] == pytest.approx(105.0)
    assert adjusted["cy"] == pytest.approx(77.0)
    assert adjusted["lam"] == pytest.approx(0.6)
    assert adjusted["phi_deg"] == pytest.approx(-85.0)
    assert adjusted["sign"] == -1
    assert adjusted["template_version"] == 2
    assert adjusted["template_source"] == "高剂量X线/R01.jpg"
    assert adjusted["deltas"]["dx"] == 5.0
    assert adjusted["deltas"]["lam_before"] == pytest.approx(0.5)
    assert adjusted["deltas"]["lam_clamped"] is False

    clamped = mcp_ops.adjust_candidate(candidate, scale_factor=100.0)
    assert clamped["lam"] == pytest.approx(8.0)
    assert clamped["deltas"]["lam_clamped"] is True
    assert clamped["deltas"]["lam_effective_scale"] == pytest.approx(16.0)

    with pytest.raises(ValueError, match="scale_factor"):
        mcp_ops.adjust_candidate(candidate, scale_factor=0)
    with pytest.raises(ValueError, match="finite"):
        mcp_ops.adjust_candidate(candidate, dx=float("nan"))
    with pytest.raises(ValueError, match="vertebra"):
        mcp_ops.adjust_candidate({**candidate, "vertebra": "XX"})
    with pytest.raises(ValueError, match="missing"):
        mcp_ops.adjust_candidate({"vertebra": "L3", "cx": 1, "cy": 2, "lam": 0.5})


def test_render_vertebra_workspace_image_and_metadata(tmp_path: Path):
    root = _make_subject(tmp_path)
    _save_template(root)
    out = tmp_path / "workspace.png"
    meta = mcp_ops.render_vertebra(
        str(root),
        "low_dose",
        "f0001",
        "L3",
        candidate={"bbox": [70, 50, 170, 170]},
        zoom=3.0,
        grid_step=25.0,
        show_existing=True,
        output_path=str(out),
    )
    assert out.exists()
    assert meta["path"] == str(out)
    assert meta["vertebra"] == "L3"
    assert meta["frame"] == "f0001.jpg"
    assert max(meta["render_size"]) <= 1200
    with Image.open(out) as im:
        assert max(im.size) <= 1200
        assert im.size == tuple(meta["render_size"])
    # Candidate contour is the 100x120 target box; view adds 25% padding.
    x0, y0, x1, y1 = meta["view_bbox"]
    assert x0 == pytest.approx(45.0)
    assert y0 == pytest.approx(20.0)
    assert x1 == pytest.approx(195.0)
    assert y1 == pytest.approx(200.0)
    assert meta["view_bbox"][2] - meta["view_bbox"][0] == pytest.approx(150.0)
    assert meta["candidate"]["cx"] == pytest.approx(120.0)
    assert meta["candidate"]["cy"] == pytest.approx(110.0)
    assert meta["candidate"]["lam"] == pytest.approx(2.0)
    assert meta["candidate"]["phi_deg"] == pytest.approx(0.0)
    assert meta["candidate"]["bbox"] == [70.0, 50.0, 170.0, 170.0]
    assert meta["template"]["version"] == 1
    assert meta["template"]["angle_deg"] == pytest.approx(0.0)
    assert meta["grid_step"] == pytest.approx(25.0)
    assert meta["existing"] is None
    assert any("candidate:" in line for line in meta["header_lines"])

    # Existing annotation status is echoed and existing workspace can use its transform.
    mcp_ops.save_draft(
        str(root),
        "low_dose",
        "f0001",
        "L3",
        cx=120,
        cy=110,
        lam=2.0,
        phi_deg=0.0,
        template_version=1,
    )
    existing_meta = mcp_ops.render_vertebra(
        str(root),
        "low_dose",
        "f0001",
        "L3",
        output_path=str(tmp_path / "workspace_existing.png"),
    )
    assert existing_meta["candidate"]["cx"] == pytest.approx(120.0)
    assert existing_meta["existing"]["review_state"] == "draft"
    assert any("existing=draft" in line for line in existing_meta["header_lines"])

    with pytest.raises(ValueError):
        mcp_ops.render_vertebra(
            str(root), "low_dose", "f0002", "L4"
        )
    with pytest.raises(ValueError, match="zoom"):
        mcp_ops.render_vertebra(
            str(root),
            "low_dose",
            "f0001",
            "L3",
            candidate={"bbox": [70, 50, 170, 170]},
            zoom=0,
        )
    with pytest.raises(ValueError, match="grid_step"):
        mcp_ops.render_vertebra(
            str(root),
            "low_dose",
            "f0001",
            "L3",
            candidate={"bbox": [70, 50, 170, 170]},
            grid_step=0,
        )


def test_invalid_bbox_angle_and_candidate_errors_are_clear(tmp_path: Path):
    root = _make_subject(tmp_path)
    _save_template(root)
    bad_bboxes = [
        [10, 10, 10, 50],
        [10, 10, 50],
        [10, 10, float("nan"), 50],
        ["a", 0, 10, 10],
    ]
    for bad in bad_bboxes:
        with pytest.raises(ValueError, match="bbox"):
            mcp_ops.render_frame(
                str(root),
                "low_dose",
                "f0001",
                candidates=[{"vertebra": "L3", "bbox": bad}],
                show_existing=False,
            )
        with pytest.raises(ValueError, match="bbox"):
            mcp_ops.save_drafts(
                str(root), "low_dose", "f0001", [{"vertebra": "L3", "bbox": bad}]
            )
    with pytest.raises(ValueError, match="endplate_angle_deg"):
        mcp_ops.render_frame(
            str(root),
            "low_dose",
            "f0001",
            candidates=[
                {
                    "vertebra": "L3",
                    "bbox": [70, 50, 170, 170],
                    "endplate_angle_deg": float("inf"),
                }
            ],
            show_existing=False,
        )
    with pytest.raises(ValueError, match="not both"):
        mcp_ops.render_frame(
            str(root),
            "low_dose",
            "f0001",
            candidates=[
                {
                    "vertebra": "L3",
                    "bbox": [70, 50, 170, 170],
                    "cx": 120,
                }
            ],
            show_existing=False,
        )
    with pytest.raises(ValueError, match="not both"):
        mcp_ops.save_drafts(
            str(root),
            "low_dose",
            "f0001",
            [
                {
                    "vertebra": "L3",
                    "bbox": [70, 50, 170, 170],
                    "phi_deg": 10,
                }
            ],
        )
    with pytest.raises(ValueError):
        mcp_ops.save_draft(
            str(root),
            "low_dose",
            "f0001",
            "L3",
            bbox=[70, 50, 170, 170],
            phi_deg=10,
        )
    # Nothing was written by any failed call.
    session = Session(root)
    image = next(s for s in scan_subject(root) if s.kind == "low_dose").images[0]
    assert not session.store.frame_path(image).exists()


def test_annotation_guide_and_new_mcp_tools_registered():
    guide = mcp_ops.get_annotation_guide()
    assert isinstance(guide, str) and len(guide) > 500
    for keyword in (
        "bbox",
        "endplate_angle_deg",
        "adjust_candidate",
        "render_vertebra",
        "save_drafts",
        "mark_missing",
        "overwrite_confirmed",
        "trusted",
        "low_confidence",
        "untracked",
    ):
        assert keyword in guide

    pytest.importorskip("mcp")
    from lumbarlabel import mcp_server

    tools = mcp_server.server._tool_manager.list_tools()
    names = {tool.name for tool in tools}
    assert {
        "render_vertebra",
        "adjust_candidate",
        "get_annotation_guide",
    } <= names
    # The guide is also reachable through the registered server tool function.
    assert mcp_server.get_annotation_guide() == guide
    assert "adjust_candidate" in mcp_server.instructions
    assert "bbox" in mcp_server.instructions


def test_candidate_from_quad_recovers_rotation_scale_and_center():
    template = Template.build(
        "L3", [[20, 20], [70, 20], [70, 80], [20, 80]], [0, 1], "R01.jpg", sign=-1
    )
    cx, cy = 120.0, 100.0
    half_w, half_h = 50.0, 60.0
    angle = math.radians(30.0)
    c, s = math.cos(angle), math.sin(angle)
    corners = [(-half_w, -half_h), (half_w, -half_h), (half_w, half_h), (-half_w, half_h)]
    quad = [
        [cx + x * c - y * s, cy + x * s + y * c]
        for x, y in corners
    ]
    res = mcp_ops.candidate_from_quad(quad, template)
    assert res["input_mode"] == "quad"
    assert res["cx"] == pytest.approx(cx, abs=1e-4)
    assert res["cy"] == pytest.approx(cy, abs=1e-4)
    assert res["lam"] == pytest.approx(2.0, rel=1e-4)
    assert res["phi_deg"] == pytest.approx(30.0, abs=1e-4)
    # Endplate angle override also works.
    override = mcp_ops.candidate_from_quad(quad, template, endplate_angle_deg=15.0)
    assert override["phi_deg"] == pytest.approx(15.0, abs=1e-4)


def test_render_and_save_accept_quad_candidates(tmp_path: Path):
    root = _make_subject(tmp_path)
    _save_template(root)
    quad = [[60, 40], [160, 40], [160, 160], [60, 160]]
    meta = mcp_ops.render_frame(
        str(root),
        "low_dose",
        "f0001",
        candidates=[{"vertebra": "L3", "quad": quad, "template_version": 1}],
        show_existing=False,
        auto_crop=True,
        output_path=str(tmp_path / "quad.png"),
    )
    candidate = meta["candidates"][0]
    assert candidate["input_mode"] == "quad"
    assert candidate["cx"] == pytest.approx(110.0)
    assert candidate["cy"] == pytest.approx(100.0)
    saved = mcp_ops.save_draft(
        str(root),
        "low_dose",
        "f0001",
        "L3",
        cx=0,
        cy=0,
        lam=1.0,
        phi_deg=0,
    ) if False else mcp_ops.save_drafts(
        str(root),
        "low_dose",
        "f0001",
        [{"vertebra": "L3", "quad": quad, "template_version": 1}],
    )
    assert saved["results"][0]["cx"] == pytest.approx(110.0)
    assert saved["results"][0]["input_mode"] == "quad"


def test_multi_variant_requires_explicit_selection_and_metadata(tmp_path: Path):
    root = _make_subject(tmp_path)
    first = _save_template(root, version=1)
    session = Session(root)
    second = Template.build(
        "L3", [[20, 20], [70, 20], [70, 80], [20, 80]], [0, 1], "高剂量X线/R02.jpg", sign=-1
    )
    second.version = 2
    session.template_variants["L3"].append(second)
    session.templates["L3"] = second
    session._persist_templates()

    with pytest.raises(ValueError, match="multiple template variants"):
        mcp_ops.render_frame(
            str(root),
            "low_dose",
            "f0001",
            candidates=[{"vertebra": "L3", "cx": 80, "cy": 60, "lam": 0.5, "phi_deg": 0}],
            show_existing=False,
        )
    tpl_meta = mcp_ops.render_template(str(root), "L3", version=1)
    assert tpl_meta["template_coordinate_frame"] == "source_image"
    assert tpl_meta["template"]["area_px2"] > 0
    assert tpl_meta["template"]["source_image_size"] == [240, 200]
    assert "template_centroid_in_source_image" in tpl_meta


def test_candidate_unknown_keys_and_workspace_legend(tmp_path: Path):
    root = _make_subject(tmp_path)
    _save_template(root)
    with pytest.raises(ValueError, match="unknown candidate field"):
        mcp_ops.render_frame(
            str(root),
            "low_dose",
            "f0001",
            candidates=[
                {
                    "vertebra": "L3",
                    "cx": 80,
                    "cy": 60,
                    "lam": 0.5,
                    "phi_deg": 0,
                    "version": 1,
                }
            ],
            show_existing=False,
        )
    meta = mcp_ops.render_vertebra(
        str(root),
        "low_dose",
        "f0001",
        "L3",
        candidate={"bbox": [60, 40, 130, 130]},
        template_version=1,
        show_existing=False,
        output_path=str(tmp_path / "ws.png"),
    )
    assert any("legend:" in line for line in meta["header_lines"])
    assert max(meta["render_size"]) <= 768


def test_render_grid_hierarchical_cells_and_zoom(tmp_path: Path):
    root = _make_subject(tmp_path)
    out = tmp_path / "grid.png"
    meta = mcp_ops.render_grid(
        str(root),
        "low_dose",
        "f0001",
        rows=4,
        cols=4,
        max_size=600,
        output_path=str(out),
        title="grid test",
    )
    assert out.exists()
    assert max(meta["render_size"]) <= 600
    assert meta["rows"] == 4 and meta["cols"] == 4
    assert len(meta["cells"]) == 16
    by_id = {cell["id"]: cell for cell in meta["cells"]}
    assert set(by_id) >= {"A1", "D4"}
    cell = by_id["B3"]
    x0, y0, x1, y1 = cell["bbox"]
    assert 0 <= x0 < x1 <= meta["image_size"][0]
    assert 0 <= y0 < y1 <= meta["image_size"][1]
    child = mcp_ops.render_grid(
        str(root),
        "low_dose",
        "f0001",
        bbox=[x0, y0, x1, y1],
        rows=2,
        cols=2,
        max_size=500,
    )
    assert child["view_bbox"] == [x0, y0, x1, y1]
    assert len(child["cells"]) == 4
    cell_w = child["cells"][0]["bbox"]
    assert cell_w[2] - cell_w[0] == pytest.approx((x1 - x0) / 2.0, abs=1e-3)
    with pytest.raises(ValueError):
        mcp_ops.render_grid(str(root), "low_dose", "f0001", rows=0)
    with pytest.raises(ValueError):
        mcp_ops.render_grid(str(root), "low_dose", "f0001", bbox=[10, 10, 5, 20])
    # Tool is registered on the MCP server
    pytest.importorskip("mcp")
    from lumbarlabel import mcp_server

    names = {tool.name for tool in mcp_server.server._tool_manager.list_tools()}
    assert {"render_grid", "render_vertebra", "adjust_candidate"}.issubset(names)


def test_blind_redaction_hides_existing_annotations_and_status(tmp_path: Path):
    from lumbarlabel.core.models import Measurement, Transform

    root = _make_subject(tmp_path)
    template = _save_template(root)
    session = Session(root)
    image = next(s for s in scan_subject(root) if s.kind == "low_dose").images[0]
    session.open_image(image, 240, 200)
    existing = Measurement.from_template(
        template, Transform(cx=120, cy=100, lam=1.4, phi_deg=5)
    )
    existing.review_state = "confirmed"
    session.add_measurement(existing)

    hidden = mcp_ops.get_frame_context(
        str(root), "low_dose", image.name, include_annotations=False
    )
    assert hidden["existing_hidden"] is True
    assert hidden["frame_status"] == "hidden"
    assert hidden["annotations"] == {}
    assert hidden["missing"] == {}
    assert hidden["unrecorded"] == ["L1", "L2", "L3", "L4", "L5", "S1"]
    assert hidden["previous_annotated_frames"] == []
    assert hidden["templates"]["L3"][0]["version"] == 1

    rendered = mcp_ops.render_frame(
        str(root),
        "low_dose",
        image.name,
        show_existing=False,
        candidates=[
            {
                "vertebra": "L3",
                "quad": [[50, 40], [150, 40], [150, 140], [50, 140]],
                "template_version": 1,
            }
        ],
        auto_crop=True,
    )
    assert rendered["frame_status"] == "hidden"
    assert rendered["missing"] == {}
    assert rendered["notes"] == []
    assert all(item["review_state"] != "confirmed" for item in rendered["overlays"])

    workspace = mcp_ops.render_vertebra(
        str(root),
        "low_dose",
        image.name,
        "L3",
        candidate={"bbox": [50, 40, 150, 140], "template_version": 1},
        show_existing=False,
        denoise=True,
    )
    assert workspace["frame_status"] == "hidden"
    assert workspace["existing"] is None
    assert workspace["missing"] == {}
    assert "existing=hidden" in workspace["header_lines"][0]
    assert any("legend:" in line for line in workspace["header_lines"])

    with pytest.raises(ValueError):
        mcp_ops.render_vertebra(
            str(root),
            "low_dose",
            image.name,
            "L3",
            template_version=1,
            show_existing=False,
        )


def test_render_template_atlas_source_overlay_and_blind_safe(tmp_path: Path):
    from lumbarlabel.core.models import Measurement, Transform

    root = _make_subject(tmp_path)
    _save_template(root, "L3", version=1)
    _save_template(root, "L4", version=1)
    session = Session(root)
    image = next(s for s in scan_subject(root) if s.kind == "low_dose").images[0]
    session.open_image(image, 240, 200)
    session.add_measurement(
        Measurement.from_template(
            session.template("L3"), Transform(cx=120, cy=100, lam=1.5, phi_deg=3)
        )
    )
    atlas = mcp_ops.render_template_atlas(str(root), template_version=1)
    assert atlas["mode"] == "source_image_overlay"
    assert atlas["source_image"] == "高剂量X线/R01.jpg"
    assert {item["vertebra"] for item in atlas["templates"]} == {"L3", "L4"}
    with Image.open(atlas["path"]) as im:
        assert im.size == tuple(atlas["render_size"])
    assert "overlays" in atlas
    # Atlas metadata must not contain frame annotation values
    assert "annotations" not in atlas
    assert "existing" not in atlas
    pytest.importorskip("mcp")
    from lumbarlabel import mcp_server

    names = {tool.name for tool in mcp_server.server._tool_manager.list_tools()}
    assert "render_template_atlas" in names


def test_propose_chain_from_seed_uses_template_relative_geometry(tmp_path: Path):
    root = _make_subject(tmp_path)
    _save_template(root, "L3", version=1)
    _save_template(root, "L4", version=1)
    result = mcp_ops.propose_chain_from_seed(
        str(root),
        "low_dose",
        "f0001",
        "L3",
        cx=120,
        cy=100,
        lam=1.5,
        phi_deg=90.0,
        template_version=1,
    )
    assert result["found"] is True
    by_vertebra = {item["vertebra"]: item for item in result["candidates"]}
    assert set(by_vertebra) == {"L3", "L4"}
    # L3 and L4 templates share the same contour/centroid in _save_template,
    # so relative offset is zero and the proposal equals the seed.
    assert by_vertebra["L3"]["cx"] == pytest.approx(120.0)
    assert by_vertebra["L3"]["cy"] == pytest.approx(100.0)
    assert by_vertebra["L4"]["cx"] == pytest.approx(120.0)
    assert by_vertebra["L4"]["cy"] == pytest.approx(100.0)
    assert by_vertebra["L4"]["phi_deg"] == pytest.approx(90.0)
    assert by_vertebra["L4"]["input_mode"] == "chain_seed"
    assert by_vertebra["L3"]["is_seed"] is True
    # Rendered frame accepts chain candidates and grid cells include centers
    meta = mcp_ops.render_frame(
        str(root),
        "low_dose",
        "f0001",
        candidates=result["candidates"],
        show_existing=False,
    )
    assert len(meta["candidates"]) == 2
    grid = mcp_ops.render_grid(str(root), "low_dose", "f0001", rows=2, cols=2)
    assert all("center" in cell for cell in grid["cells"])
    pytest.importorskip("mcp")
    from lumbarlabel import mcp_server

    names = {tool.name for tool in mcp_server.server._tool_manager.list_tools()}
    assert "propose_chain_from_seed" in names


def test_propose_chain_from_seeds_and_candidate_sweep(tmp_path: Path):
    from lumbarlabel.core.models import Template

    root = _make_subject(tmp_path)
    session = Session(root)
    l3 = Template.build(
        "L3", [[20, 60], [60, 60], [60, 100], [20, 100]], [0, 1], "高剂量X线/R01.jpg", sign=-1
    )
    l4 = Template.build(
        "L4", [[20, 120], [60, 120], [60, 160], [20, 160]], [0, 1], "高剂量X线/R01.jpg", sign=-1
    )
    l5 = Template.build(
        "L5", [[20, 180], [60, 180], [60, 220], [20, 220]], [0, 1], "高剂量X线/R01.jpg", sign=-1
    )
    for tpl in (l3, l4, l5):
        session.save_template(tpl)
    seeds = [
        {
            "vertebra": "L3",
            "cx": 100,
            "cy": 100,
            "lam": 1.0,
            "phi_deg": 0.0,
            "template_version": l3.version,
        },
        {
            "vertebra": "L4",
            "cx": 100,
            "cy": 160,
            "lam": 1.0,
            "phi_deg": 10.0,
            "template_version": l4.version,
        },
    ]
    chain = mcp_ops.propose_chain_from_seeds(str(root), "low_dose", "f0001", seeds)
    by_vertebra = {item["vertebra"]: item for item in chain["candidates"]}
    assert set(by_vertebra) == {"L3", "L4", "L5"}
    assert by_vertebra["L3"]["is_seed"] is True
    assert by_vertebra["L4"]["is_seed"] is True
    # L5 template is 60 px below L4 in source coordinates -> predicted 60 px below in target
    assert by_vertebra["L5"]["cx"] == pytest.approx(100.0, abs=1e-3)
    assert by_vertebra["L5"]["cy"] == pytest.approx(220.0, abs=1e-3)
    # Linear phi trend from L3=0 to L4=10 extrapolates L5=20
    assert by_vertebra["L5"]["phi_deg"] == pytest.approx(20.0, abs=1e-3)

    sweep = mcp_ops.render_candidate_sweep(
        str(root),
        "low_dose",
        "f0001",
        "L3",
        candidate={
            "vertebra": "L3",
            "cx": 110,
            "cy": 110,
            "lam": 0.6,
            "phi_deg": 5.0,
            "template_version": l3.version,
        },
        angle_offsets=(-10, 0, 10),
        scale_factors=(0.95, 1.05),
    )
    assert len(sweep["tiles"]) == 6
    with Image.open(sweep["path"]) as im:
        assert im.size == tuple(sweep["render_size"])
    assert max(sweep["render_size"]) <= 1100
    angles = {round(tile["angle_deg"], 1) for tile in sweep["tiles"]}
    assert len(angles) == 3
    assert all("candidate" in tile for tile in sweep["tiles"])
    pytest.importorskip("mcp")
    from lumbarlabel import mcp_server

    names = {tool.name for tool in mcp_server.server._tool_manager.list_tools()}
    assert {"propose_chain_from_seeds", "render_candidate_sweep"} <= names


def test_candidate_from_endplate_points_recovers_transform():
    from lumbarlabel.core.models import Transform

    template = Template.build(
        "L3", [[20, 20], [70, 20], [70, 80], [20, 80]], [0, 1], "R01.jpg", sign=-1
    )
    cx, cy, lam, phi = 120.0, 90.0, 1.6, 20.0
    tr = Transform(cx=cx, cy=cy, lam=lam, phi_deg=phi)
    from lumbarlabel.core.models import Measurement

    m = Measurement.from_template(template, tr)
    arc = template.endplate.arc_points
    p1, p2 = geometry.similarity_apply(
        [arc[0], arc[-1]], template.centroid, (cx, cy), lam, phi
    )
    res = mcp_ops.candidate_from_endplate_points([[p1[0], p1[1]], [p2[0], p2[1]]], template)
    assert res["input_mode"] == "endplate_points"
    assert res["cx"] == pytest.approx(cx, abs=1e-3)
    assert res["cy"] == pytest.approx(cy, abs=1e-3)
    assert res["lam"] == pytest.approx(lam, rel=1e-3)
    assert res["phi_deg"] == pytest.approx(phi, abs=1e-3)
    # Endpoint order reversal must yield the same transform
    rev = mcp_ops.candidate_from_endplate_points([[p2[0], p2[1]], [p1[0], p1[1]]], template)
    assert rev["cx"] == pytest.approx(cx, abs=1e-3)
    assert rev["cy"] == pytest.approx(cy, abs=1e-3)
    assert rev["lam"] == pytest.approx(lam, rel=1e-3)
    assert rev["phi_deg"] == pytest.approx(phi, abs=1e-3)


def test_endplate_candidate_and_focus_workspace(tmp_path: Path):
    root = _make_subject(tmp_path)
    tpl = _save_template(root)
    endplate = [[80, 70], [160, 70]]
    cand = {
        "vertebra": "L3",
        "endplate_points": endplate,
        "template_version": tpl.version,
    }
    frame_meta = mcp_ops.render_frame(
        str(root),
        "low_dose",
        "f0001",
        candidates=[cand],
        show_existing=False,
        auto_crop=True,
    )
    cm = frame_meta["candidates"][0]
    assert cm["input_mode"] == "endplate_points"
    assert cm["endplate_angle_deg"] == pytest.approx(0.0, abs=1e-3)
    assert cm["endplate_points"] and len(cm["endplate_points"]) >= 2
    overlay = [o for o in frame_meta["overlays"] if o["review_state"] == "candidate"][0]
    assert overlay["endplate_points"] is not None

    workspace = mcp_ops.render_vertebra(
        str(root),
        "low_dose",
        "f0001",
        "L3",
        candidate=cand,
        temporal_window=0,
        show_existing=False,
        focus_endplate=True,
        grid_step=10.0,
    )
    assert workspace["candidate"]["input_mode"] == "endplate_points"
    assert workspace["candidate"]["endplate_points"] is not None
    assert any("candidate:" in line for line in workspace["header_lines"])
    pytest.importorskip("mcp")
    from lumbarlabel import mcp_server

    tool = next(t for t in mcp_server.server._tool_manager.list_tools() if t.name == "render_vertebra")
    assert "focus_endplate" in getattr(tool, "inputSchema", {}).get("properties", {}) or "focus_endplate" in getattr(tool, "parameters", {}).get("properties", {})


def test_render_landmarks_draws_markers_and_metadata(tmp_path: Path):
    root = _make_subject(tmp_path)
    out = tmp_path / "landmarks.png"
    meta = mcp_ops.render_landmarks(
        str(root),
        "low_dose",
        "f0001",
        [{"label": "S1", "x": 50, "y": 150}, {"label": "L5", "x": 60, "y": 110}],
        max_size=500,
        output_path=str(out),
        temporal_window=0,
    )
    assert out.exists()
    assert meta["markers"] == [{"label": "S1", "x": 50.0, "y": 150.0}, {"label": "L5", "x": 60.0, "y": 110.0}]
    with Image.open(out) as im:
        assert max(im.size) <= 500
    with pytest.raises(ValueError):
        mcp_ops.render_landmarks(str(root), "low_dose", "f0001", [{"label": "L5"}])
    pytest.importorskip("mcp")
    from lumbarlabel import mcp_server

    names = {tool.name for tool in mcp_server.server._tool_manager.list_tools()}
    assert "render_landmarks" in names


def test_single_save_draft_accepts_quad_and_endplate_points(tmp_path: Path):
    root = _make_subject(tmp_path)
    _save_template(root)
    quad = [[60, 40], [160, 40], [160, 160], [60, 160]]
    saved_quad = mcp_ops.save_draft(
        str(root),
        "low_dose",
        "f0001",
        "L3",
        quad=quad,
        template_version=1,
    )
    assert saved_quad["input_mode"] == "quad"
    assert saved_quad["cx"] == pytest.approx(110.0)
    assert saved_quad["cy"] == pytest.approx(100.0)
    assert saved_quad["lam"] == pytest.approx(2.0)
    assert saved_quad["review_state"] == "draft"

    saved_ep = mcp_ops.save_draft(
        str(root),
        "low_dose",
        "f0002",
        "L3",
        endplate_points=[[60, 40], [160, 40]],
        template_version=1,
    )
    assert saved_ep["input_mode"] == "endplate_points"
    assert saved_ep["review_state"] == "draft"
    # Endpoint mode resolves a positive lam and finite transform.
    assert saved_ep["lam"] > 0
    assert math.isfinite(saved_ep["cx"]) and math.isfinite(saved_ep["cy"])

    with pytest.raises(ValueError, match="only one"):
        mcp_ops.save_draft(
            str(root),
            "low_dose",
            "f0001",
            "L3",
            quad=quad,
            endplate_points=[[60, 40], [160, 40]],
        )
    with pytest.raises(ValueError, match="not both"):
        mcp_ops.save_draft(
            str(root),
            "low_dose",
            "f0001",
            "L3",
            quad=quad,
            cx=110.0,
        )
