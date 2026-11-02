import csv
import json
from pathlib import Path

import pytest

from lumbarlabel.core.export import export_all, export_csv, export_labelme
from lumbarlabel.core.models import Measurement, MissingRecord
from lumbarlabel.core.session import Session


def test_frame_index_supports_new_and_old_names():
    from lumbarlabel.core.export import _frame_index

    assert _frame_index(Path("f0001.jpg")) == "0001"
    assert _frame_index(Path("D01_f0015.jpg")) == "0015"
    assert _frame_index(Path("R01.jpg")) == ""


@pytest.fixture()
def annotated_subject(tmp_path: Path) -> Path:
    root = tmp_path / "D01"
    (root / "high_dose").mkdir(parents=True)
    (root / "low_dose").mkdir(parents=True)
    (root / "high_dose" / "D01-R01.jpg").write_bytes(b"x")
    image = root / "low_dose" / "D01_f0015.jpg"
    image.write_bytes(b"x")
    session = Session(root)
    session.open_image(image, 946, 958)
    session.add_measurement(
        Measurement(
            vertebra="L3",
            contour=[[10, 10], [50, 10], [50, 40], [10, 40]],
            centroid=[30, 25],
            angle_deg=-12.5,
            sign=1,
            area_px2=1200.0,
            direction_status="missing",
            missing_reason="endplate_not_visible",
            missing_note="终板被遮挡",
        )
    )
    session.mark_missing(MissingRecord(vertebra="L4", reason="occluded", position="missing"))
    return root


def test_export_csv(annotated_subject, tmp_path):
    path, rows = export_csv(annotated_subject, tmp_path / "out")
    assert path.exists()
    assert rows == 2
    with path.open(encoding="utf-8-sig", newline="") as handle:
        data = list(csv.DictReader(handle))
    assert len(data) == 2
    l3 = next(row for row in data if row["vertebra"] == "L3")
    assert l3["record_type"] == "measurement"
    assert l3["angle_deg"] == ""
    assert l3["position_status"] == "measured"
    assert l3["direction_status"] == "missing"
    assert l3["missing_reason"] == "endplate_not_visible"
    assert l3["review_state"] == "confirmed"
    assert l3["frame_status"] == "partial"
    assert l3["linear_size_px"] != ""
    assert l3["direction_x"] == ""
    assert l3["area_ratio"] != ""
    l4 = next(row for row in data if row["vertebra"] == "L4")
    assert l4["record_type"] == "missing"
    assert l4["missing_reason"] == "occluded"
    assert l4["x_px"] == ""


def test_export_labelme(annotated_subject, tmp_path):
    folder, images = export_labelme(annotated_subject, tmp_path / "out")
    assert images == 1
    payload = json.loads((folder / "low_dose" / "D01_f0015.json").read_text(encoding="utf-8"))
    labels = [shape["label"] for shape in payload["shapes"]]
    assert "L3" in labels
    assert "L3_axis" not in labels  # direction missing -> no axis
    assert payload["flags"]["missing_L4"] is True
    assert payload["lumbarlabel"]["missing"]["L4"]["reason"] == "occluded"
    assert payload["imageWidth"] == 946


def test_export_all(annotated_subject, tmp_path):
    result = export_all(annotated_subject, tmp_path / "all")
    assert result["csv_rows"] == 2
    assert result["labelme_images"] == 1
    assert Path(result["csv"]).exists()
    assert Path(result["labelme_dir"]).exists()
