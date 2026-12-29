from __future__ import annotations

from pathlib import Path

from PIL import Image
import pytest

from lumbarlabel.api import ApiState
from lumbarlabel.api.common import ApiError
from lumbarlabel.api.handlers_review import (
    _qc_report_response,
    _repeat_compare_payload,
)
from lumbarlabel.core.models import Measurement, MissingRecord
from lumbarlabel.core.session import Session


@pytest.fixture(autouse=True)
def _isolate_env(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)
    monkeypatch.delenv("LUMBARLABEL_DATA_ROOT", raising=False)
    monkeypatch.delenv("LUMBARLABEL_API_TOKEN", raising=False)


def _measurement(
    vertebra: str,
    angle: float,
    cx: float,
    *,
    review_state: str = "confirmed",
    source: str = "template",
) -> Measurement:
    return Measurement(
        vertebra=vertebra,
        contour=[[0.0, 0.0], [20.0, 0.0], [20.0, 10.0], [0.0, 10.0]],
        centroid=[cx, 60.0],
        angle_deg=angle,
        sign=1,
        area_px2=200.0,
        source=source,
        review_state=review_state,
        edge_score=0.9,
    )


def _build_subject(data_root: Path) -> Path:
    root = data_root / "0100"
    low = root / "low_dose"
    low.mkdir(parents=True)
    for name in ("f1.jpg", "f2.jpg", "f3.jpg"):
        Image.new("L", (160, 120), 128).save(low / name)

    session = Session(root)
    session.open_image(low / "f1.jpg", 160, 120)
    session.add_measurement(_measurement("L2", 0.0, 80.0))
    session.open_image(low / "f2.jpg", 160, 120)
    session.add_measurement(_measurement("L2", 80.0, 80.0))
    session.mark_missing(
        MissingRecord(
            vertebra="L4",
            reason="occluded",
            note="<script>alert(1)</script>",
            review_state="draft",
            source="llm",
        )
    )
    session.open_repeat(low / "f1.jpg", "R2", 160, 120)
    session.add_measurement(_measurement("L2", 3.0, 85.0))
    return root


def test_qc_report_contains_stats_qc_repeatability_and_escapes_html(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    data_root = tmp_path / "data"
    root = _build_subject(data_root)
    state = ApiState(data_root=data_root)
    monkeypatch.setenv("LUMBARLABEL_API_TOKEN", "TOP-SECRET-TOKEN")

    active_before = {
        path.relative_to(root).as_posix(): path.read_bytes()
        for path in (root / ".anno").rglob("*")
        if path.is_file()
    }
    data_bytes, filename = _qc_report_response(state, {"subject": ["0100"]})
    assert filename == "0100_qc_report.html"
    text = data_bytes.decode("utf-8")
    assert "LumbarLabel 质控报告 · 0100" in text
    assert "生成时间" in text
    assert str(data_root.resolve()) in text
    assert "帧统计" in text
    assert "总帧数" in text
    assert "含 AI 草稿帧" in text
    assert "测量" in text and "缺失记录" in text
    assert "QC 可疑记录" in text
    assert "angle_jump" in text
    assert "按椎体汇总" in text
    assert "盲标重复性" in text
    assert "仅统计主标注" in text
    assert "不包含盲标副本" in text
    assert "<script>alert(1)</script>" not in text
    assert "&lt;script&gt;alert(1)&lt;/script&gt;" in text
    assert "TOP-SECRET-TOKEN" not in text
    assert "LUMBARLABEL_API_TOKEN" not in text

    active_after = {
        path.relative_to(root).as_posix(): path.read_bytes()
        for path in (root / ".anno").rglob("*")
        if path.is_file()
    }
    assert active_after == active_before


def test_repeat_compare_allow_empty_and_invalid_ids(tmp_path: Path):
    data_root = tmp_path / "data"
    _build_subject(data_root)
    state = ApiState(data_root=data_root)
    base = {
        "subject": ["0100"],
        "series": ["low_dose"],
        "frame": ["f1.jpg"],
    }

    # Existing behavior: unknown repeat id is 404 unless allow_empty is set.
    with pytest.raises(ApiError) as exc:
        _repeat_compare_payload(state, {**base, "repeat": ["R99"]})
    assert exc.value.status == 404
    with pytest.raises(ApiError) as exc:
        _repeat_compare_payload(
            state, {**base, "repeat": ["R99"], "allow_empty": ["false"]}
        )
    assert exc.value.status == 404

    empty_compare = _repeat_compare_payload(
        state, {**base, "repeat": ["R99"], "allow_empty": ["1"]}
    )
    assert empty_compare["summary"]["missing_in_repeat"] >= 1
    row = next(item for item in empty_compare["rows"] if item["vertebra"] == "L2")
    assert row["status"] == "missing_in_repeat"

    # Invalid repeat ids still return 400 even with allow_empty.
    for bad_repeat in ("bad/id", "   ", "R99*"):
        with pytest.raises(ApiError) as exc:
            _repeat_compare_payload(
                state,
                {**base, "repeat": [bad_repeat], "allow_empty": ["1"]},
            )
        assert exc.value.status == 400

    existing = _repeat_compare_payload(state, {**base, "repeat": ["R2"]})
    assert existing["summary"]["n"] == 1
    row = next(item for item in existing["rows"] if item["vertebra"] == "L2")
    assert row["status"] == "both"

    # Legal repeat that has no file on the current frame keeps empty-copy logic.
    empty_frame = _repeat_compare_payload(
        state,
        {
            "subject": ["0100"],
            "series": ["low_dose"],
            "frame": ["f2.jpg"],
            "repeat": ["R2"],
        },
    )
    assert empty_frame["summary"]["missing_in_repeat"] >= 1
