from __future__ import annotations

import csv
import io
import json
from pathlib import Path
import zipfile

import pytest

from lumbarlabel.api import ApiState
from lumbarlabel.api import handlers_review
from lumbarlabel.api.common import ApiError
from lumbarlabel.api.handlers_review import (
    _export_history_payload,
    _export_response,
    _export_summary_payload,
    _qc_report_response,
)
from lumbarlabel.core import export_history
from lumbarlabel.core.export import (
    export_all,
    export_branch_csv,
    export_csv,
    export_labelme,
)
from lumbarlabel.core.models import Measurement
from lumbarlabel.core.series import Branch
from lumbarlabel.core.session import Session


@pytest.fixture(autouse=True)
def _isolated_config(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)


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


def _annotate(session: Session, image: Path, vertebra: str, angle: float) -> None:
    session.open_image(image, 160, 120)
    session.add_measurement(_measurement(vertebra, angle))


def _build_subject(tmp_path: Path) -> tuple[Path, Path]:
    data_root = tmp_path / "data"
    root = data_root / "0001"
    high = root / "high_dose"
    low = root / "low_dose"
    high.mkdir(parents=True)
    low.mkdir(parents=True)
    for name in ("R01.jpg", "R02.jpg"):
        (high / name).write_bytes(b"x")
    for index in range(1, 6):
        (low / f"f{index:04d}.jpg").write_bytes(b"x")

    session = Session(root)
    _annotate(session, high / "R01.jpg", "L1", 10.0)
    for index in range(1, 6):
        image = low / f"f{index:04d}.jpg"
        _annotate(session, image, "L1", float(index * 10))
        _annotate(session, image, "S1", 0.0)

    meta = session.series_meta_for("low_dose")
    meta.branches.extend(
        [
            Branch("flexion", "outbound", "f0001", "f0005"),
            Branch("extension", "outbound", "f0002", "f0003"),
        ]
    )
    session.save_series_meta(meta)
    return data_root, root


def _read_csv(path: Path) -> list[dict[str, str]]:
    with path.open(encoding="utf-8-sig", newline="") as handle:
        return list(csv.DictReader(handle))


def test_export_csv_scope_filters_series_and_frame_range(tmp_path: Path):
    _, root = _build_subject(tmp_path)
    out = tmp_path / "out"

    default_path, default_count = export_csv(root, out / "default")
    assert default_count == 11
    assert len(_read_csv(default_path)) == 11

    series_path, series_count = export_csv(
        root, out / "series", series="low_dose"
    )
    rows = _read_csv(series_path)
    assert series_count == 10
    assert {row["series"] for row in rows} == {"low_dose"}

    range_path, range_count = export_csv(
        root,
        out / "range",
        series="low_dose",
        frame_start="f0002.jpg",
        frame_end="f0004",
    )
    range_rows = _read_csv(range_path)
    assert range_count == 6
    assert [row["image"] for row in range_rows] == [
        "f0002.jpg",
        "f0002.jpg",
        "f0003.jpg",
        "f0003.jpg",
        "f0004.jpg",
        "f0004.jpg",
    ]

    start_only_path, start_only_count = export_csv(
        root, out / "start", series="low_dose", frame_start="f0004"
    )
    assert start_only_count == 4
    assert {row["image"] for row in _read_csv(start_only_path)} == {
        "f0004.jpg",
        "f0005.jpg",
    }

    end_only_path, end_only_count = export_csv(
        root, out / "end", series="low_dose", frame_end="f0002.jpg"
    )
    assert end_only_count == 4
    assert {row["image"] for row in _read_csv(end_only_path)} == {
        "f0001.jpg",
        "f0002.jpg",
    }


@pytest.mark.parametrize(
    "kwargs",
    [
        {"frame_start": "f0001"},
        {"series": "low_dose", "frame_start": "f0004", "frame_end": "f0002"},
        {"series": "low_dose", "frame_start": "nope.jpg"},
        {"series": "low_dose", "frame_end": "nope"},
        {"series": "missing_series"},
    ],
)
def test_export_scope_invalid_arguments_raise_value_error(tmp_path: Path, kwargs):
    _, root = _build_subject(tmp_path)
    with pytest.raises(ValueError):
        export_csv(root, tmp_path / "out", **kwargs)


def test_export_labelme_scope_and_filename_collision(tmp_path: Path):
    _, root = _build_subject(tmp_path)
    folder, images = export_labelme(
        root,
        tmp_path / "labelme",
        series="low_dose",
        frame_start="f0002",
        frame_end="f0004",
    )
    assert images == 3
    low_dir = folder / "low_dose"
    assert (low_dir / "f0002.json").exists()
    assert (low_dir / "f0003.json").exists()
    assert (low_dir / "f0004.json").exists()
    assert not (low_dir / "f0001.json").exists()

    collision_root = tmp_path / "collision" / "0001"
    collision_series = collision_root / "low_dose"
    collision_series.mkdir(parents=True)
    for name in ("f0001.jpg", "f0001.png"):
        (collision_series / name).write_bytes(b"x")
    session = Session(collision_root)
    _annotate(session, collision_series / "f0001.jpg", "L1", 10.0)
    _annotate(session, collision_series / "f0001.png", "L1", 20.0)
    collision_dir, collision_count = export_labelme(
        collision_root, tmp_path / "collision_out"
    )
    assert collision_count == 2
    files = sorted(item.name for item in (collision_dir / "low_dose").iterdir())
    assert files == ["f0001.jpg.json", "f0001.png.json"]
    for name in files:
        json.loads((collision_dir / "low_dose" / name).read_text(encoding="utf-8"))


def test_export_branch_csv_scope_and_summary(tmp_path: Path):
    _, root = _build_subject(tmp_path)

    branch_path, u_path, count = export_branch_csv(root, tmp_path / "full")
    assert count == 2
    assert len(_read_csv(u_path)) == 7

    high_path, high_u_path, high_count = export_branch_csv(
        root, tmp_path / "high", series="high_dose"
    )
    assert high_count == 0
    assert _read_csv(high_path) == []
    assert _read_csv(high_u_path) == []

    scoped_path, scoped_u_path, scoped_count = export_branch_csv(
        root,
        tmp_path / "scoped",
        series="low_dose",
        frame_start="f0002",
        frame_end="f0003",
    )
    assert scoped_count == 1
    branches = _read_csv(scoped_path)
    assert branches[0]["action"] == "extension"
    assert branches[0]["frames"] == "2"
    assert branches[0]["status"] == "ok"
    u_rows = _read_csv(scoped_u_path)
    assert [row["frame"] for row in u_rows] == ["f0002", "f0003"]
    assert [row["u"] for row in u_rows] == ["0.000000", "1.000000"]

    result = export_all(
        root,
        tmp_path / "all_scoped",
        series="low_dose",
        frame_start="f0002",
        frame_end="f0004",
    )
    assert result["csv_rows"] == 6
    assert result["labelme_images"] == 3
    assert result["branch_rows"] == 1
    summary = json.loads(Path(result["summary"]).read_text(encoding="utf-8"))
    assert summary["frames"]["total"] == 3
    assert summary["measurements"]["total"] == 6
    assert summary["branches"]["total"] == 1
    assert summary["branches"]["u_rows"] == 2


def test_export_summary_payload_scope_and_errors(tmp_path: Path):
    data_root, _ = _build_subject(tmp_path)
    state = ApiState(data_root=data_root)
    full = _export_summary_payload(state, {"subject": ["0001"]})
    assert full["frames"]["total"] == 7
    assert "scope" not in full

    scoped = _export_summary_payload(
        state,
        {
            "subject": ["0001"],
            "series": ["low_dose"],
            "frame_start": ["f0002"],
            "frame_end": ["f0004"],
        },
    )
    assert scoped["frames"]["total"] == 3
    assert scoped["measurements"]["total"] == 6
    assert scoped["scope"] == {
        "series": "low_dose",
        "frame_start": "f0002",
        "frame_end": "f0004",
    }

    with pytest.raises(ApiError) as exc:
        _export_summary_payload(
            state,
            {
                "subject": ["0001"],
                "series": ["low_dose"],
                "frame_start": ["f0005"],
                "frame_end": ["f0002"],
            },
        )
    assert exc.value.status == 400


def test_export_history_append_filter_limit_and_recovery(tmp_path: Path):
    first = export_history.append_entry(
        "0001", "csv", "0001_measurements.csv.zip", series="low_dose"
    )
    second = export_history.append_entry(
        "0002", "labelme", "0002_confirmed_labelme.zip", confirmed_only=True
    )
    third = export_history.append_entry(
        "0001", "all", "0001_all.zip", frame_start="f0001"
    )
    assert first["id"] and first["created_at"]
    entries = export_history.list_entries()
    assert [entry["id"] for entry in entries] == [
        third["id"],
        second["id"],
        first["id"],
    ]
    filtered = export_history.list_entries(subject="0001")
    assert [entry["format"] for entry in filtered] == ["all", "csv"]
    assert export_history.list_entries(subject="0002", limit=1)[0]["confirmed_only"] is True
    path = export_history.history_path()
    assert path.exists()
    stored = json.loads(path.read_text(encoding="utf-8"))
    assert stored["schema"] == "lumbarlabel/export-history/1"

    for index in range(105):
        export_history.append_entry("0003", "csv", f"f{index}.zip")
    capped = export_history.list_entries(limit=200)
    assert len(capped) == 100
    assert capped[0]["filename"] == "f104.zip"

    path.write_text("{broken", encoding="utf-8")
    assert export_history.list_entries() == []
    recovered = export_history.append_entry("0004", "csv", "recovered.zip")
    assert export_history.list_entries()[0]["id"] == recovered["id"]
    assert path.exists()


def test_api_export_records_history_and_failures_do_not_record(tmp_path: Path):
    data_root, _ = _build_subject(tmp_path)
    state = ApiState(data_root=data_root)
    data, filename = _export_response(
        state,
        {
            "subject": ["0001"],
            "format": ["csv"],
            "series": ["low_dose"],
            "frame_start": ["f0002"],
            "frame_end": ["f0003"],
        },
    )
    assert filename == "0001_measurements.csv.zip"
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        rows = list(
            csv.DictReader(
                io.StringIO(archive.read("annotations.csv").decode("utf-8-sig"))
            )
        )
    assert len(rows) == 4
    assert {row["image"] for row in rows} == {"f0002.jpg", "f0003.jpg"}

    history = _export_history_payload(state, {"subject": ["0001"]})
    assert history["total"] == 1
    assert len(history["entries"]) == 1
    entry = history["entries"][0]
    assert entry["subject"] == "0001"
    assert entry["format"] == "csv"
    assert entry["filename"] == "0001_measurements.csv.zip"
    assert entry["confirmed_only"] is False
    assert entry["series"] == "low_dose"
    assert entry["frame_start"] == "f0002"
    assert entry["frame_end"] == "f0003"
    assert entry["id"]
    assert entry["created_at"]

    assert _export_history_payload(state, {"limit": ["1"]})["total"] == 1
    assert _export_history_payload(state, {"subject": ["9999"]}) == {
        "entries": [],
        "total": 0,
    }
    with pytest.raises(ApiError) as exc:
        _export_history_payload(state, {"limit": ["0"]})
    assert exc.value.status == 400
    with pytest.raises(ApiError) as exc:
        _export_history_payload(state, {"limit": ["101"]})
    assert exc.value.status == 400

    with pytest.raises(ApiError) as exc:
        _export_response(
            state,
            {
                "subject": ["0001"],
                "format": ["csv"],
                "series": ["low_dose"],
                "frame_start": ["f9999"],
            },
        )
    assert exc.value.status == 400
    assert _export_history_payload(state, {})["total"] == 1

    original_append = handlers_review.export_history.append_entry

    def _boom(*args, **kwargs):
        raise RuntimeError("history unavailable")

    handlers_review.export_history.append_entry = _boom
    try:
        recovered_data, recovered_name = _export_response(
            state, {"subject": ["0001"], "format": ["csv"]}
        )
    finally:
        handlers_review.export_history.append_entry = original_append
    assert recovered_name == "0001_measurements.csv.zip"
    assert zipfile.is_zipfile(io.BytesIO(recovered_data))
    assert _export_history_payload(state, {})["total"] == 1


def test_qc_report_records_full_subject_history(tmp_path: Path):
    data_root, _ = _build_subject(tmp_path)
    state = ApiState(data_root=data_root)
    data, filename = _qc_report_response(
        state,
        {
            "subject": ["0001"],
            "series": ["low_dose"],
            "frame_start": ["f0002"],
        },
    )
    assert filename == "0001_qc_report.html"
    assert "LumbarLabel 质控报告" in data.decode("utf-8")
    history = _export_history_payload(state, {})
    assert history["total"] == 1
    entry = history["entries"][0]
    assert entry["format"] == "qc_report"
    assert entry["filename"] == "0001_qc_report.html"
    assert entry["confirmed_only"] is False
    assert entry["series"] is None
    assert entry["frame_start"] is None
    assert entry["frame_end"] is None


def test_export_filename_rules_match_frontend_safe_subject():
    safe = export_history.safe_subject_name
    assert safe("0001") == "0001"
    assert safe('a\\b/c:d*e?f"g<h>i|j\x00\x1fk') == "a_b_c_d_e_f_g_h_i_j_k"
    assert safe("  ..name..  ") == "name"
    assert safe("...") == "export"
    assert safe("") == "export"

    name = export_history.export_filename
    assert name("0001", "csv") == "0001_measurements.csv.zip"
    assert name("0001", "csv", True) == "0001_confirmed_measurements.csv.zip"
    assert name("0001", "labelme") == "0001_labelme.zip"
    assert name("0001", "labelme", True) == "0001_confirmed_labelme.zip"
    assert name("0001", "branches") == "0001_branches.csv.zip"
    assert name("0001", "branches", True) == "0001_confirmed_branches.csv.zip"
    assert name("0001", "all") == "0001_all.zip"
    assert name("0001", "all", True) == "0001_confirmed_all.zip"
    assert name("0001", "qc_report") == "0001_qc_report.html"
    assert name("0001", "qc_report", True) == "0001_qc_report.html"
    assert name("..a:b..", "csv") == "a_b_measurements.csv.zip"


def test_export_response_and_history_share_confirmed_filenames(tmp_path: Path):
    data_root, _ = _build_subject(tmp_path)
    state = ApiState(data_root=data_root)
    expected = {
        "csv": "0001_confirmed_measurements.csv.zip",
        "labelme": "0001_confirmed_labelme.zip",
        "branches": "0001_confirmed_branches.csv.zip",
        "all": "0001_confirmed_all.zip",
    }
    for format_name, filename in expected.items():
        data, response_name = _export_response(
            state,
            {
                "subject": ["0001"],
                "format": [format_name],
                "confirmed_only": ["1"],
            },
        )
        assert response_name == filename
        assert export_history.export_filename("0001", format_name, True) == filename
        assert zipfile.is_zipfile(io.BytesIO(data))
        history = _export_history_payload(
            state, {"subject": ["0001"], "limit": ["1"]}
        )
        entry = history["entries"][0]
        assert entry["format"] == format_name
        assert entry["filename"] == filename
        assert entry["confirmed_only"] is True
