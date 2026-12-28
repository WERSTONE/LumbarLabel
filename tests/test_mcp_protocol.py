import asyncio
import json
from pathlib import Path

import numpy as np
import pytest
from PIL import Image

from lumbarlabel.core.models import Template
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
    Image.fromarray(np.full((120, 160), 25, dtype=np.uint8), mode="L").save(
        high / "R01.jpg"
    )
    yy, xx = np.mgrid[0:120, 0:160]
    pattern = (110 + 45 * np.sin(xx / 7.0) * np.cos(yy / 5.0)).astype(np.uint8)
    for index in range(1, 4):
        Image.fromarray(pattern, mode="L").save(low / f"f{index:04d}.jpg")
    session = Session(root)
    template = Template.build(
        "L3", [[20, 20], [70, 20], [70, 80], [20, 80]], [0, 1], "高剂量X线/R01.jpg", sign=-1
    )
    session.save_template(template)
    return root


def test_mcp_schema_exposes_all_candidate_modes_for_single_and_batch_save():
    pytest.importorskip("mcp")
    from lumbarlabel import mcp_server

    tools = {tool.name: tool for tool in mcp_server.server._tool_manager.list_tools()}
    save_draft = tools["save_draft"]
    props = save_draft.parameters["properties"]
    for field in (
        "cx",
        "cy",
        "lam",
        "phi_deg",
        "bbox",
        "quad",
        "endplate_points",
        "endplate_angle_deg",
        "template_version",
        "template_source",
    ):
        assert field in props, field
    assert props["quad"]["anyOf"][0]["type"] == "array"
    assert props["endplate_points"]["anyOf"][0]["type"] == "array"
    assert "quad" in save_draft.description
    assert "endplate_points" in save_draft.description
    assert "quad" in tools["save_drafts"].description
    assert "endplate_points" in tools["save_drafts"].description
    assert "endplate_points" in tools["render_vertebra"].description
    assert "endplate_points" in tools["render_frame"].description
    assert "quad" in tools["render_frame"].description
    assert "endplate_points" in mcp_server.instructions
    assert "quad" in mcp_server.instructions


def test_mcp_protocol_save_single_quad_and_endplate_points_roundtrip(tmp_path: Path):
    pytest.importorskip("mcp")
    from lumbarlabel import mcp_server

    root = _make_subject(tmp_path)
    quad = [[60, 40], [160, 40], [160, 160], [60, 160]]
    res = asyncio.run(
        mcp_server.server.call_tool(
            "save_draft",
            {
                "subject": str(root),
                "series": "低剂量X线序列",
                "frame": "f0001.jpg",
                "vertebra": "L3",
                "quad": quad,
                "template_version": 1,
            },
        )
    )
    assert not res.is_error
    payload = json.loads(res.content[0].text)
    assert payload["ok"] is True
    assert payload["review_state"] == "draft"
    assert payload["input_mode"] == "quad"
    assert payload["cx"] == pytest.approx(110.0)
    assert payload["cy"] == pytest.approx(100.0)
    assert payload["lam"] == pytest.approx(2.0)

    # Protect the quad draft by confirming it, then verify the single-save
    # endpoint path still refuses to overwrite confirmed records over MCP.
    confirm_session = Session(root)
    confirm_session.open_image(root / "低剂量X线序列" / "f0001.jpg", 160, 120)
    confirm_session.frame.vertebrae["L3"].review_state = "confirmed"
    confirm_session.save_frame()
    with pytest.raises(Exception) as exc_info:
        asyncio.run(
            mcp_server.server.call_tool(
                "save_draft",
                {
                    "subject": str(root),
                    "series": "低剂量X线序列",
                    "frame": "f0001.jpg",
                    "vertebra": "L3",
                    "endplate_points": [[60, 40], [160, 40]],
                    "template_version": 1,
                },
            )
        )
    error_text = repr(exc_info.value) + repr(exc_info.value.__cause__)
    assert "confirmed" in error_text

    res3 = asyncio.run(
        mcp_server.server.call_tool(
            "save_draft",
            {
                "subject": str(root),
                "series": "低剂量X线序列",
                "frame": "f0002.jpg",
                "vertebra": "L3",
                "endplate_points": [[60, 40], [160, 40]],
                "template_version": 1,
            },
        )
    )
    assert not res3.is_error
    payload3 = json.loads(res3.content[0].text)
    assert payload3["input_mode"] == "endplate_points"
    assert payload3["review_state"] == "draft"
    assert payload3["lam"] > 0

    # Stored measurement uses resolved parameters, not raw endpoint row.
    session = Session(root)
    image = next(s for s in scan_subject(root) if s.kind == "low_dose").images[1]
    frame = session.store.load_frame(image, 160, 120)
    stored = frame.vertebrae["L3"]
    assert stored.review_state == "draft"
    assert stored.source == "llm"
    assert stored.transform.cx == pytest.approx(payload3["cx"])
    assert stored.transform.cy == pytest.approx(payload3["cy"])
    assert stored.transform.lam == pytest.approx(payload3["lam"])
