import json
import math
from pathlib import Path

import numpy as np
import pytest

from lumbarlabel.core import geometry
from lumbarlabel.core.models import FrameAnnotation, Measurement, MissingRecord, Template, Transform
from lumbarlabel.core.session import Session
from lumbarlabel.core.store import SubjectStore, classify_series, scan_subject


@pytest.fixture()
def subject(tmp_path: Path) -> Path:
    root = tmp_path / "D01"
    (root / "high_dose").mkdir(parents=True)
    (root / "low_dose").mkdir(parents=True)
    for name in ["D01-R02.jpg", "D01-R01.jpg", "D01-R10.jpg"]:
        (root / "high_dose" / name).write_bytes(b"fake")
    for idx in [90, 15, 40]:
        (root / "low_dose" / f"D01_f{idx:04d}.jpg").write_bytes(b"fake")
    return root


def test_scan_subject_classifies_and_sorts(subject):
    series = scan_subject(subject)
    assert [s.name for s in series] == ["high_dose", "low_dose"]
    assert [s.kind for s in series] == ["high_dose", "low_dose"]
    names = [p.name for p in series[0].images]
    assert names == ["D01-R01.jpg", "D01-R02.jpg", "D01-R10.jpg"]
    low_names = [p.name for p in series[1].images]
    assert low_names == ["D01_f0015.jpg", "D01_f0040.jpg", "D01_f0090.jpg"]


def test_classify_series():
    assert classify_series("高剂量") == "high_dose"
    assert classify_series("low_dose") == "low_dose"
    assert classify_series("ct") == "other"
    assert classify_series("something") == "other"


def test_store_roundtrip_template_and_frame(subject):
    store = SubjectStore(subject)
    contour = [[0, 0], [40, 0], [40, 30], [0, 30]]
    template = Template.build(
        "L3", contour, [0, 1], "high_dose/D01-R01.jpg", sign=1
    )
    store.save_templates({"L3": template})
    loaded = store.load_templates()
    assert set(loaded) == {"L3"}
    assert loaded["L3"].area_px2 == pytest.approx(1200.0)
    assert loaded["L3"].endplate.angle_deg == pytest.approx(0.0)
    assert loaded["L3"].linear_size_px == pytest.approx(np.sqrt(1200.0))

    image = subject / "low_dose" / "D01_f0015.jpg"
    frame = FrameAnnotation(image=store.rel(image), width=100, height=80)
    measurement = Measurement.from_template(template, Transform(cx=10, cy=20, lam=2.0, phi_deg=90))
    frame.vertebrae["L3"] = measurement
    store.save_frame(image, frame)

    again = store.load_frame(image)
    assert again.vertebrae["L3"].centroid == [10.0, 20.0]
    assert again.vertebrae["L3"].area_px2 == pytest.approx(1200.0 * 4)
    assert again.vertebrae["L3"].angle_deg == pytest.approx(90.0)


def test_frame_paths_are_unique_per_series(subject):
    store = SubjectStore(subject)
    a = store.frame_path(subject / "high_dose" / "D01-R01.jpg")
    b = store.frame_path(subject / "low_dose" / "D01-R01.jpg")
    assert a != b


def test_session_version_bump_and_delete(subject):
    session = Session(subject)
    contour = [[0, 0], [10, 0], [10, 10], [0, 10]]
    t1 = Template.build("L4", contour, [0, 1], "high_dose/D01-R01.jpg")
    session.save_template(t1)
    t2 = Template.build("L4", contour, [0, 1], "high_dose/D01-R02.jpg")
    saved = session.save_template(t2)
    assert saved.version == 2
    assert session.template("L4").source_image.endswith("R02.jpg")
    assert len(session.template_variants_for("L4")) == 2
    session.delete_template("L4", saved.source_image)
    assert session.template("L4").source_image.endswith("R01.jpg")
    session.delete_template("L4", "high_dose/D01-R01.jpg")
    assert session.template("L4") is None
    assert session.template_variants_for("L4") == []


def test_multiple_templates_per_vertebra_and_switch(subject):
    session = Session(subject)
    contour = [[0, 0], [10, 0], [10, 10], [0, 10]]
    for index, source in enumerate(("R01", "R02", "R03"), start=1):
        template = Template.build(
            "L3", contour, [0, 1], f"high_dose/D01-{source}.jpg"
        )
        session.save_template(template)
        assert template.version == index
    variants = session.template_variants_for("L3")
    assert len(variants) == 3
    assert [item.source_image for item in variants] == [
        "high_dose/D01-R01.jpg",
        "high_dose/D01-R02.jpg",
        "high_dose/D01-R03.jpg",
    ]
    assert session.select_template("L3", "high_dose/D01-R01.jpg")
    assert session.template("L3").source_image == "high_dose/D01-R01.jpg"
    assert session.template("L3").version == 1
    reloaded = Session(subject)
    assert len(reloaded.template_variants_for("L3")) == 3
    assert reloaded.template("L3").source_image == "high_dose/D01-R01.jpg"


def test_corrupt_json_is_ignored(subject):
    store = SubjectStore(subject)
    store.templates_path.write_text("{not json", encoding="utf-8")
    assert store.load_templates() == {}
    image = subject / "low_dose" / "D01_f0015.jpg"
    store.frame_path(image).write_text("{broken", encoding="utf-8")
    assert store.load_frame(image).vertebrae == {}


def test_empty_frame_removes_json(subject):
    session = Session(subject)
    image = subject / "low_dose" / "D01_f0015.jpg"
    session.open_image(image, 100, 80)
    session.add_measurement(
        Measurement(
            vertebra="L3",
            contour=[[0, 0], [10, 0], [10, 10], [0, 10]],
            centroid=[5, 5],
            angle_deg=0.0,
            sign=1,
            area_px2=100.0,
        )
    )
    path = session.store.frame_path(image)
    assert path.exists()
    session.remove_measurement("L3")
    assert not path.exists()


def test_missing_record_roundtrip_and_clear(subject):
    session = Session(subject)
    image = subject / "low_dose" / "D01_f0015.jpg"
    session.open_image(image, 100, 80)
    session.mark_missing(
        MissingRecord(
            vertebra="L4",
            reason="occluded",
            position="missing",
            direction="not_attempted",
            note="与 L3 重叠",
        )
    )
    path = session.store.frame_path(image)
    assert path.exists()
    frame = session.store.load_frame(image)
    assert frame.missing["L4"].reason == "occluded"
    assert frame.missing["L4"].position == "missing"
    assert frame.missing["L4"].direction == "not_attempted"
    assert frame.vertebrae == {}

    session.clear_missing("L4")
    assert not path.exists()


def test_measurement_replaces_missing(subject):
    session = Session(subject)
    image = subject / "low_dose" / "D01_f0015.jpg"
    session.open_image(image, 100, 80)
    session.mark_missing(MissingRecord(vertebra="L4", reason="blurred"))
    session.add_measurement(
        Measurement(
            vertebra="L4",
            contour=[[0, 0], [10, 0], [10, 10], [0, 10]],
            centroid=[5, 5],
            angle_deg=0.0,
            sign=1,
            area_px2=100.0,
        )
    )
    assert "L4" not in session.frame.missing
    assert "L4" in session.frame.vertebrae


def test_measurement_visibility_roundtrip():
    measurement = Measurement(
        vertebra="L3",
        contour=[[0, 0], [10, 0], [10, 10], [0, 10]],
        centroid=[5, 5],
        angle_deg=0.0,
        sign=1,
        area_px2=100.0,
        direction_status="missing",
        missing_reason="endplate_not_visible",
        missing_note="终板被遮挡",
        review_state="draft",
    )
    again = Measurement.from_dict("L3", measurement.to_dict())
    assert again.position_status == "measured"
    assert again.direction_status == "missing"
    assert again.missing_reason == "endplate_not_visible"
    assert again.missing_note == "终板被遮挡"
    assert again.review_state == "draft"


def test_frame_completion_requires_all_six_vertebrae(subject):
    session = Session(subject)
    image = subject / "low_dose" / "D01_f0015.jpg"
    session.open_image(image, 100, 80)
    session.add_measurement(
        Measurement(
            vertebra="L3",
            contour=[[0, 0], [10, 0], [10, 10], [0, 10]],
            centroid=[5, 5],
            angle_deg=0.0,
            sign=1,
            area_px2=100.0,
        )
    )
    assert session.store.frame_status(image) == "partial"
    payload = session.frame.to_dict()
    assert payload["frame_status"] == "partial"
    assert payload["summary"]["recorded"] == 1
    assert payload["summary"]["total"] == 6
    assert "L1" in payload["summary"]["unrecorded"]
    for vertebra in ("L1", "L2", "L4", "L5", "S1"):
        session.mark_missing(MissingRecord(vertebra=vertebra, reason="out_of_view"))
    assert session.store.frame_status(image) == "confirmed"
    assert session.frame.to_dict()["summary"]["recorded"] == 6


def test_measurement_saves_derived_metrics():
    measurement = Measurement(
        vertebra="L3",
        contour=[[0, 0], [20, 0], [20, 20], [0, 20]],
        centroid=[10, 10],
        angle_deg=10.0,
        sign=1,
        area_px2=400.0,
        transform=Transform(cx=10, cy=10, lam=1.2, phi_deg=0),
        template_area_px2=100.0,
        template_linear_size_px=10.0,
        edge_score=0.42,
    )
    payload = measurement.to_dict()
    assert payload["edge_score"] == pytest.approx(0.42)
    assert payload["linear_size_px"] == pytest.approx(20.0)
    assert payload["scale_percent"] == pytest.approx(120.0)
    assert payload["area_ratio"] == pytest.approx(4.0)
    assert payload["template_area_px2"] == pytest.approx(100.0)
    assert payload["template_linear_size_px"] == pytest.approx(10.0)
    assert payload["directed_angle_deg"] == pytest.approx(10.0)
    assert payload["direction_unit"][0] == pytest.approx(math.cos(math.radians(10.0)))
    again = Measurement.from_dict("L3", payload)
    assert again.template_area_px2 == pytest.approx(100.0)
    assert again.area_ratio == pytest.approx(4.0)


def test_transform_interpolation():
    start = Transform(0, 0, 1.0, 170)
    end = Transform(10, 20, 2.0, -170)
    middle = start.interpolate(end, 0.5)
    assert middle.cx == pytest.approx(5)
    assert middle.cy == pytest.approx(10)
    assert middle.lam == pytest.approx(1.5)
    assert abs(middle.phi_deg) <= 180


def test_measurement_geometry_matches_similarity():
    contour = [[-10, -5], [10, -5], [10, 5], [-10, 5]]
    template = Template.build("L2", contour, [0, 1], "x.jpg")
    transform = Transform(cx=100, cy=200, lam=1.5, phi_deg=30)
    m = Measurement.from_template(template, transform)
    expected = geometry.similarity_apply(
        np.asarray(contour, float),
        np.asarray(template.centroid, float),
        (100, 200),
        1.5,
        30,
    )
    assert np.allclose(np.asarray(m.contour), expected)
    assert m.area_px2 == pytest.approx(200.0 * 1.5 ** 2)
    assert m.angle_deg == pytest.approx(30.0)
