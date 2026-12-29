"""Confirmed-only export behavior for CSV, LabelMe, branch CSVs, and the API."""
from __future__ import annotations

import csv
import http.client
import io
import json
from pathlib import Path
import threading
from urllib.parse import urlencode
import zipfile

import pytest

from lumbarlabel.api import ApiState, create_server
from lumbarlabel.core.export import (
    export_all,
    export_branch_csv,
    export_csv,
    export_labelme,
)
from lumbarlabel.core.models import Measurement, MissingRecord
from lumbarlabel.core.series import Branch
from lumbarlabel.core.session import Session


def _measurement(vertebra: str, angle_deg: float, review_state: str = "confirmed") -> Measurement:
    return Measurement(
        vertebra=vertebra,
        contour=[[0, 0], [20, 0], [20, 10], [0, 10]],
        centroid=[10, 5],
        angle_deg=angle_deg,
        sign=1,
        area_px2=200.0,
        review_state=review_state,
    )


def _missing(vertebra: str, reason: str, review_state: str = "confirmed") -> MissingRecord:
    return MissingRecord(vertebra=vertebra, reason=reason, review_state=review_state)


def _annotate(
    session: Session,
    image: Path,
    *,
    measurements: tuple[Measurement, ...] = (),
    missing: tuple[MissingRecord, ...] = (),
) -> None:
    session.open_image(image, 160, 120)
    for item in measurements:
        session.add_measurement(item)
    for record in missing:
        session.mark_missing(record)


def _build_subject(data_root: Path) -> Path:
    """Create a synthetic subject with no data outside tmp_path.

    low_dose frames:
      f0001: confirmed L1/S1 + missing L4, draft L3 + missing L5
      f0002: confirmed L1/S1
      f0003: draft L1 (default alpha endpoint), confirmed S1
      f0004: only draft records (L2 measurement + missing L5)
    """
    root = data_root / "0001"
    high = root / "high_dose"
    low = root / "low_dose"
    high.mkdir(parents=True)
    low.mkdir(parents=True)

    # Training/reference image without annotations.
    (high / "R01.jpg").write_bytes(b"synthetic-training-image")
    for index in range(1, 5):
        (low / f"f{index:04d}.jpg").write_bytes(b"synthetic-low-dose-image")

    session = Session(root)

    _annotate(
        session,
        low / "f0001.jpg",
        measurements=(
            _measurement("L1", 10.0, "confirmed"),
            _measurement("S1", 0.0, "confirmed"),
            _measurement("L3", 5.0, "draft"),
        ),
        missing=(
            _missing("L4", "occluded", "confirmed"),
            _missing("L5", "out_of_view", "draft"),
        ),
    )
    _annotate(
        session,
        low / "f0002.jpg",
        measurements=(
            _measurement("L1", 20.0, "confirmed"),
            _measurement("S1", 0.0, "confirmed"),
        ),
    )
    _annotate(
        session,
        low / "f0003.jpg",
        measurements=(
            _measurement("L1", 70.0, "draft"),
            _measurement("S1", 0.0, "confirmed"),
        ),
    )
    _annotate(
        session,
        low / "f0004.jpg",
        measurements=(_measurement("L2", 15.0, "draft"),),
        missing=(_missing("L5", "occluded", "draft"),),
    )

    meta = session.series_meta_for("low_dose")
    meta.branches.extend(
        [
            Branch("flexion", "outbound", "f0001", "f0003"),
            Branch("extension", "outbound", "f0001", "f0002"),
        ]
    )
    session.save_series_meta(meta)
    return root


def _read_csv(path: Path) -> list[dict[str, str]]:
    with path.open(encoding="utf-8-sig", newline="") as handle:
        return list(csv.DictReader(handle))


@pytest.fixture()
def synthetic_subject(tmp_path: Path) -> Path:
    return _build_subject(tmp_path / "data")


def test_export_csv_confirmed_only(synthetic_subject: Path, tmp_path: Path):
    default_path, default_count = export_csv(
        synthetic_subject, tmp_path / "default_csv"
    )
    default_rows = _read_csv(default_path)
    assert default_count == 11
    assert len(default_rows) == 11
    assert any(row["review_state"] == "draft" for row in default_rows)
    assert any(
        row["image"] == "f0004.jpg"
        and row["vertebra"] == "L2"
        and row["review_state"] == "draft"
        for row in default_rows
    )

    confirmed_path, confirmed_count = export_csv(
        synthetic_subject, tmp_path / "confirmed_csv", confirmed_only=True
    )
    confirmed_rows = _read_csv(confirmed_path)
    assert confirmed_count == 6
    assert len(confirmed_rows) == 6
    assert all(row["review_state"] == "confirmed" for row in confirmed_rows)
    # Draft-only frame is skipped, and draft L3/L5 are excluded.
    assert all(row["image"] != "f0004.jpg" for row in confirmed_rows)
    assert not any(row["vertebra"] == "L3" for row in confirmed_rows)
    assert not any(row["vertebra"] == "L5" for row in confirmed_rows)
    # Confirmed missing record is still exported.
    assert any(
        row["image"] == "f0001.jpg"
        and row["vertebra"] == "L4"
        and row["record_type"] == "missing"
        for row in confirmed_rows
    )
    # Draft L1 on f0003 is dropped while confirmed L1 on f1/f2 remain.
    assert sorted(
        (row["image"], row["vertebra"])
        for row in confirmed_rows
        if row["vertebra"] == "L1"
    ) == [("f0001.jpg", "L1"), ("f0002.jpg", "L1")]


def test_export_labelme_confirmed_only(synthetic_subject: Path, tmp_path: Path):
    default_dir, default_images = export_labelme(
        synthetic_subject, tmp_path / "default_labelme"
    )
    assert default_images == 4
    assert (default_dir / "low_dose" / "f0004.json").exists()
    default_f1 = json.loads(
        (default_dir / "low_dose" / "f0001.json").read_text(encoding="utf-8")
    )
    default_labels = [shape["label"] for shape in default_f1["shapes"]]
    assert "L3" in default_labels
    assert default_f1["flags"]["missing_L5"] is True
    assert "L5" in default_f1["lumbarlabel"]["missing"]

    confirmed_dir, confirmed_images = export_labelme(
        synthetic_subject, tmp_path / "confirmed_labelme", confirmed_only=True
    )
    assert confirmed_images == 3
    # Frame containing only draft records must be skipped entirely.
    assert not (confirmed_dir / "low_dose" / "f0004.json").exists()

    f1 = json.loads(
        (confirmed_dir / "low_dose" / "f0001.json").read_text(encoding="utf-8")
    )
    labels = [shape["label"] for shape in f1["shapes"]]
    assert labels == ["L1", "L1_axis", "S1", "S1_axis"]
    assert "L3" not in labels
    assert f1["flags"] == {"missing_L4": True}
    assert set(f1["lumbarlabel"]["missing"]) == {"L4"}
    assert set(f1["lumbarlabel"]["measurements"]) == {"L1", "S1"}
    assert f1["lumbarlabel"]["missing"]["L4"]["reason"] == "occluded"

    f3 = json.loads(
        (confirmed_dir / "low_dose" / "f0003.json").read_text(encoding="utf-8")
    )
    assert [shape["label"] for shape in f3["shapes"]] == ["S1", "S1_axis"]


def test_export_branch_csv_confirmed_only(synthetic_subject: Path, tmp_path: Path):
    default_branch_path, default_u_path, default_count = export_branch_csv(
        synthetic_subject, tmp_path / "default_branches"
    )
    assert default_count == 2
    default_branches = {
        row["action"]: row for row in _read_csv(default_branch_path)
    }
    assert default_branches["flexion"]["alpha_start"] == "10.000000"
    assert default_branches["flexion"]["alpha_end"] == "70.000000"
    assert default_branches["flexion"]["status"] == "ok"
    assert default_branches["flexion"]["frames"] == "3"
    assert default_branches["extension"]["alpha_start"] == "10.000000"
    assert default_branches["extension"]["alpha_end"] == "20.000000"
    assert default_branches["extension"]["status"] == "ok"
    default_u = _read_csv(default_u_path)
    assert [
        row["u"] for row in default_u if row["branch_action"] == "flexion"
    ] == ["0.000000", "0.166667", "1.000000"]
    assert [
        row["u"] for row in default_u if row["branch_action"] == "extension"
    ] == ["0.000000", "1.000000"]

    branch_path, u_path, count = export_branch_csv(
        synthetic_subject, tmp_path / "confirmed_branches", confirmed_only=True
    )
    assert count == 2
    branches = {row["action"]: row for row in _read_csv(branch_path)}
    # Flexion's endpoint f0003 only has a draft L1, so confirmed alpha is missing.
    assert branches["flexion"]["alpha_start"] == "10.000000"
    assert branches["flexion"]["alpha_end"] == ""
    assert branches["flexion"]["status"] == "missing_L1_S1_direction"
    assert branches["flexion"]["frames"] == "3"
    # Extension endpoints are both confirmed, so u still computes.
    assert branches["extension"]["alpha_start"] == "10.000000"
    assert branches["extension"]["alpha_end"] == "20.000000"
    assert branches["extension"]["status"] == "ok"

    u_rows = _read_csv(u_path)
    flexion_rows = [
        row for row in u_rows if row["branch_action"] == "flexion"
    ]
    assert [row["alpha"] for row in flexion_rows] == [
        "10.000000",
        "20.000000",
        "",
    ]
    assert all(row["u"] == "" for row in flexion_rows)
    assert all(row["status"] == "unavailable" for row in flexion_rows)
    extension_rows = [
        row for row in u_rows if row["branch_action"] == "extension"
    ]
    assert [row["u"] for row in extension_rows] == ["0.000000", "1.000000"]
    assert all(row["status"] == "ok" for row in extension_rows)


def test_export_all_confirmed_only(synthetic_subject: Path, tmp_path: Path):
    result = export_all(synthetic_subject, tmp_path / "all", confirmed_only=True)
    assert result["csv_rows"] == 6
    assert result["labelme_images"] == 3
    assert result["branch_rows"] == 2
    assert Path(result["csv"]).exists()
    assert Path(result["labelme_dir"]).is_dir()
    assert Path(result["branches"]).exists()
    assert Path(result["branch_u"]).exists()
    csv_rows = _read_csv(Path(result["csv"]))
    assert len(csv_rows) == 6
    assert all(row["review_state"] == "confirmed" for row in csv_rows)
    assert not (Path(result["labelme_dir"]) / "low_dose" / "f0004.json").exists()


class _Client:
    def __init__(self, host: str, port: int) -> None:
        self.host = host
        self.port = int(port)

    def get(self, path: str, query: dict[str, str]) -> tuple[int, dict[str, str], bytes]:
        full_path = f"{path}?{urlencode(query)}"
        conn = http.client.HTTPConnection(self.host, self.port, timeout=20)
        try:
            conn.request("GET", full_path)
            response = conn.getresponse()
            body = response.read()
            headers = {
                key.lower(): value for key, value in response.getheaders()
            }
            return response.status, headers, body
        finally:
            conn.close()


def test_api_export_confirmed_only(
    synthetic_subject: Path, monkeypatch: pytest.MonkeyPatch
):
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)
    state = ApiState(data_root=synthetic_subject.parent)
    server = create_server(state, host="127.0.0.1", port=0)
    host, port = server.server_address[:2]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    client = _Client(host, port)
    try:
        status, headers, body = client.get(
            "/api/export",
            {"subject": "0001", "format": "csv", "confirmed_only": "1"},
        )
        assert status == 200
        assert headers["content-type"] == "application/zip"
        with zipfile.ZipFile(io.BytesIO(body)) as archive:
            assert "annotations.csv" in archive.namelist()
            text = archive.read("annotations.csv").decode("utf-8-sig")
        rows = list(csv.DictReader(io.StringIO(text)))
        assert len(rows) == 6
        assert all(row["review_state"] == "confirmed" for row in rows)
        assert not any(row["vertebra"] == "L3" for row in rows)
        assert not any(row["image"] == "f0004.jpg" for row in rows)

        status, _, body = client.get(
            "/api/export", {"subject": "0001", "format": "csv"}
        )
        assert status == 200
        with zipfile.ZipFile(io.BytesIO(body)) as archive:
            text = archive.read("annotations.csv").decode("utf-8-sig")
        default_rows = list(csv.DictReader(io.StringIO(text)))
        assert len(default_rows) == 11
        assert any(
            row["vertebra"] == "L3" and row["review_state"] == "draft"
            for row in default_rows
        )

        status, _, body = client.get(
            "/api/export",
            {"subject": "0001", "format": "csv", "confirmed_only": "maybe"},
        )
        assert status == 400
        payload = json.loads(body.decode("utf-8"))
        assert "confirmed_only" in json.dumps(payload)
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
