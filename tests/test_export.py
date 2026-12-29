import csv
import json
from pathlib import Path

import pytest

from lumbarlabel.core.export import export_all, export_branch_csv, export_csv, export_labelme
from lumbarlabel.core.models import Measurement, MissingRecord
from lumbarlabel.core.series import Branch, SeriesMeta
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
    assert payload["imagePath"] == "low_dose/D01_f0015.jpg"


def test_export_branch_u(tmp_path):
    root = tmp_path / "0001"
    (root / "low_dose").mkdir(parents=True)
    for index in range(1, 4):
        (root / "low_dose" / f"f{index:04d}.jpg").write_bytes(b"x")
    session = Session(root)
    for index, angle in ((1, 10.0), (2, 20.0), (3, 30.0)):
        image = root / "low_dose" / f"f{index:04d}.jpg"
        session.open_image(image, 100, 80)
        for vertebra, value in (("L1", angle), ("S1", 0.0)):
            session.add_measurement(
                Measurement(
                    vertebra=vertebra,
                    contour=[[0, 0], [10, 0], [10, 10], [0, 10]],
                    centroid=[5, 5],
                    angle_deg=value,
                    sign=1,
                    area_px2=100.0,
                )
            )
    meta = session.series_meta_for("low_dose")
    meta.branches.append(Branch("flexion", "outbound", "f0001", "f0003"))
    session.save_series_meta(meta)

    branch_path, u_path, count = export_branch_csv(root, tmp_path / "out")
    assert count == 1
    branch = list(csv.DictReader(branch_path.open(encoding="utf-8-sig")))[0]
    assert branch["alpha_start"] == "10.000000"
    assert branch["alpha_end"] == "30.000000"
    rows = list(csv.DictReader(u_path.open(encoding="utf-8-sig")))
    assert [row["u"] for row in rows] == ["0.000000", "0.500000", "1.000000"]


def test_export_all(annotated_subject, tmp_path):
    result = export_all(annotated_subject, tmp_path / "all")
    assert result["csv_rows"] == 2
    assert result["labelme_images"] == 1
    assert Path(result["csv"]).exists()
    assert Path(result["labelme_dir"]).exists()
    assert Path(result["branches"]).exists()
    assert Path(result["branch_u"]).exists()
    assert Path(result["summary"]).exists()
    summary = json.loads(Path(result["summary"]).read_text(encoding="utf-8"))
    assert summary["subject"] == "D01"
    assert summary["frames"]["total"] == 2
    assert summary["measurements"]["total"] == 1
    assert summary["missing"]["total"] == 1
    assert summary["branches"]["total"] == 0



def test_export_branch_marks_degenerate_alpha_span_unavailable(tmp_path):
    root = tmp_path / "0001"
    (root / "low_dose").mkdir(parents=True)
    for index in range(1, 4):
        (root / "low_dose" / f"f{index:04d}.jpg").write_bytes(b"x")
    session = Session(root)
    for index, angle in ((1, 10.0), (2, 10.0), (3, 10.0)):
        image = root / "low_dose" / f"f{index:04d}.jpg"
        session.open_image(image, 100, 80)
        for vertebra, value in (("L1", angle), ("S1", 0.0)):
            session.add_measurement(
                Measurement(
                    vertebra=vertebra,
                    contour=[[0, 0], [10, 0], [10, 10], [0, 10]],
                    centroid=[5, 5],
                    angle_deg=value,
                    sign=1,
                    area_px2=100.0,
                )
            )
    meta = session.series_meta_for("low_dose")
    meta.branches.append(Branch("flexion", "outbound", "f0001", "f0003"))
    session.save_series_meta(meta)

    branch_path, u_path, count = export_branch_csv(root, tmp_path / "out")
    assert count == 1
    branch = list(csv.DictReader(branch_path.open(encoding="utf-8-sig")))[0]
    assert branch["status"] != "ok"
    assert branch["status"] == "unavailable"
    rows = list(csv.DictReader(u_path.open(encoding="utf-8-sig")))
    assert len(rows) == 3
    assert all(row["u"] == "" for row in rows)
    assert all(row["status"] == "unavailable" for row in rows)


def test_export_frame_index_falls_back_to_enumeration_and_labelme_relative_path(tmp_path: Path):
    root = tmp_path / "D02"
    (root / "high_dose").mkdir(parents=True)
    (root / "low_dose").mkdir(parents=True)
    image = root / "high_dose" / "R01.jpg"
    image.write_bytes(b"x")
    (root / "high_dose" / "R02.jpg").write_bytes(b"x")
    session = Session(root)
    session.open_image(image, 100, 80)
    session.add_measurement(
        Measurement(
            vertebra="L2",
            contour=[[10, 10], [30, 10], [30, 30], [10, 30]],
            centroid=[20, 20],
            angle_deg=0.0,
            sign=1,
            area_px2=400.0,
        )
    )
    csv_path, _ = export_csv(root, tmp_path / "csv")
    rows = list(csv.DictReader(csv_path.open(encoding="utf-8-sig")))
    assert len(rows) == 1
    assert rows[0]["image"] == "R01.jpg"
    assert rows[0]["frame_index"] == "1"
    labelme_dir, count = export_labelme(root, tmp_path / "labelme")
    assert count == 1
    payload = json.loads(
        (labelme_dir / "high_dose" / "R01.json").read_text(encoding="utf-8")
    )
    assert payload["imagePath"] == "high_dose/R01.jpg"
