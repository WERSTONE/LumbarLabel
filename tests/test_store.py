import json
import math
from pathlib import Path

import numpy as np
import pytest

from lumbarlabel.core import geometry
from lumbarlabel.core.models import FrameAnnotation, Measurement, MissingRecord, Template, Transform
from lumbarlabel.core.series import SeriesMeta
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
    store = SubjectStore(subject)
    assert store.frame_path(subject / "high_dose" / "D01-R01.jpg") != store.frame_path(
        subject / "low_dose" / "D01-R01.jpg"
    )


def test_classify_series():
    assert classify_series("高剂量") == "high_dose"
    assert classify_series("low_dose") == "low_dose"
    assert classify_series("ct") == "other"
    assert classify_series("something") == "other"
    assert classify_series("D01_HD") == "high_dose"
    assert classify_series("D01_hd_series") == "high_dose"
    assert classify_series("D01_ld") == "low_dose"
    assert classify_series("D01_ld_dyn") == "low_dose"
    assert classify_series("low_ref") == "low_dose"
    assert classify_series("ref_high") == "high_dose"
    assert classify_series("method") == "other"
    assert classify_series("ct_scan") == "other"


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


def test_corrupt_json_is_quarantined_and_preserved(subject):
    # Corrupt JSON is reported on read without renaming/moving the file;
    # a later write preserves the corrupt copy aside instead of rotating .bak.
    store = SubjectStore(subject)
    store.templates_path.parent.mkdir(parents=True, exist_ok=True)
    store.templates_path.write_text("{not json", encoding="utf-8")
    templates_bak = store.templates_path.with_name("templates.json.bak")
    templates_bak.write_text('{"previous": "backup"}', encoding="utf-8")

    assert store.load_templates() == {}
    assert len(store.load_errors) >= 1
    assert store.templates_path.exists()
    assert store.templates_path.read_text(encoding="utf-8") == "{not json"
    assert not list(
        store.templates_path.parent.glob("templates.json.corrupt-*")
    )

    contour = [[0, 0], [40, 0], [40, 30], [0, 30]]
    template = Template.build("L3", contour, [0, 1], "high_dose/D01-R01.jpg")
    store.save_templates({"L3": template})
    assert store.load_templates()["L3"].area_px2 == pytest.approx(1200.0)
    assert templates_bak.read_text(encoding="utf-8") == '{"previous": "backup"}'
    corrupt_templates = list(
        store.templates_path.parent.glob("templates.json.corrupt-*")
    )
    assert len(corrupt_templates) == 1
    assert corrupt_templates[0].read_text(encoding="utf-8") == "{not json"

    image = subject / "low_dose" / "D01_f0015.jpg"
    frame_path = store.frame_path(image)
    frame_path.parent.mkdir(parents=True, exist_ok=True)
    frame_path.write_text("{broken", encoding="utf-8")
    frame_bak = frame_path.with_name(frame_path.name + ".bak")
    frame_bak.write_text('{"previous": "frame backup"}', encoding="utf-8")
    errors_before = len(store.load_errors)
    assert store.load_frame(image).vertebrae == {}
    assert len(store.load_errors) > errors_before
    assert frame_path.exists()
    assert frame_path.read_text(encoding="utf-8") == "{broken"
    assert not list(frame_path.parent.glob(frame_path.name + ".corrupt-*"))

    store.save_frame(
        image,
        FrameAnnotation(image=store.rel(image), width=10, height=10),
    )
    assert frame_path.exists()
    assert frame_bak.read_text(encoding="utf-8") == '{"previous": "frame backup"}'
    corrupt_frames = list(
        frame_path.parent.glob(frame_path.name + ".corrupt-*")
    )
    assert len(corrupt_frames) == 1
    assert corrupt_frames[0].read_text(encoding="utf-8") == "{broken"

    # Structurally invalid JSON is reported on read and left in place.
    store.templates_path.write_text('{"templates": []}', encoding="utf-8")
    errors_before = len(store.load_errors)
    assert store.load_templates() == {}
    assert len(store.load_errors) > errors_before
    assert store.templates_path.exists()
    assert store.templates_path.read_text(encoding="utf-8") == '{"templates": []}'

    frame_path.write_text("[1, 2, 3]", encoding="utf-8")
    errors_before = len(store.load_errors)
    assert store.load_frame(image).vertebrae == {}
    assert len(store.load_errors) > errors_before
    assert frame_path.exists()
    assert frame_path.read_text(encoding="utf-8") == "[1, 2, 3]"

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


def _measurement(vertebra="L3", centroid=(5.0, 5.0), angle=0.0, sign=1):
    return Measurement(
        vertebra=vertebra,
        contour=[[0, 0], [10, 0], [10, 10], [0, 10]],
        centroid=list(centroid),
        angle_deg=angle,
        sign=sign,
        area_px2=100.0,
    )


def test_frame_mutations_roll_back_on_write_error(subject, monkeypatch):
    session = Session(subject)
    image = subject / "low_dose" / "D01_f0015.jpg"
    session.open_image(image, 100, 80)
    session.add_measurement(_measurement(centroid=(5, 5)))
    session.add_measurement(_measurement(vertebra="L2", centroid=(15, 15)))
    before = session.frame.to_dict()

    def fail(*args, **kwargs):
        raise OSError("disk full")

    monkeypatch.setattr(session.store, "save_frame", fail)
    with pytest.raises(OSError):
        session.add_measurement(_measurement(centroid=(8, 9)))
    assert session.frame.to_dict() == before
    with pytest.raises(OSError):
        session.remove_measurement("L3")
    assert session.frame.to_dict() == before
    with pytest.raises(OSError):
        session.mark_missing(MissingRecord(vertebra="L3", reason="occluded"))
    assert session.frame.to_dict() == before
    with pytest.raises(OSError):
        session.save_frame()
    assert session.frame.to_dict() == before


def test_remove_and_clear_roll_back_when_delete_fails(subject, monkeypatch):
    session = Session(subject)
    image = subject / "low_dose" / "D01_f0015.jpg"
    session.open_image(image, 100, 80)
    session.add_measurement(_measurement())
    before_remove = session.frame.to_dict()
    path = session.store.frame_path(image)
    assert path.exists()

    def fail_delete(*args, **kwargs):
        raise OSError("cannot delete")

    monkeypatch.setattr(session.store, "delete_frame", fail_delete)
    with pytest.raises(OSError):
        session.remove_measurement("L3")
    assert session.frame.to_dict() == before_remove
    assert path.exists()
    monkeypatch.undo()

    image2 = subject / "low_dose" / "D01_f0040.jpg"
    session = Session(subject)
    session.open_image(image2, 100, 80)
    session.mark_missing(MissingRecord(vertebra="L4", reason="occluded"))
    before_clear = session.frame.to_dict()
    monkeypatch.setattr(session.store, "delete_frame", fail_delete)
    with pytest.raises(OSError):
        session.clear_missing("L4")
    assert session.frame.to_dict() == before_clear
    assert "L4" in session.frame.missing


def test_save_series_meta_rolls_back_on_write_error(subject, monkeypatch):
    session = Session(subject)
    original = session.series_meta_for("low_dose")
    original.position = "standing"
    session.save_series_meta(original)

    def fail(*args, **kwargs):
        raise OSError("disk full")

    monkeypatch.setattr(session.store, "save_series_meta", fail)
    replacement = SeriesMeta(series="low_dose", position="supine")
    with pytest.raises(OSError):
        session.save_series_meta(replacement)
    assert session.series_meta["low_dose"] is original
    assert session.series_meta["low_dose"].position == "standing"

    fresh = SeriesMeta(series="high_dose", position="standing")
    with pytest.raises(OSError):
        session.save_series_meta(fresh)
    assert "high_dose" not in session.series_meta


def test_template_mutations_roll_back_on_write_error(subject, monkeypatch):
    session = Session(subject)
    contour = [[0, 0], [10, 0], [10, 10], [0, 10]]
    t1 = Template.build("L3", contour, [0, 1], "high_dose/D01-R01.jpg")
    t2 = Template.build("L3", contour, [0, 1], "high_dose/D01-R02.jpg")
    session.save_template(t1)
    session.save_template(t2)
    variants_before = session.template_variants_for("L3")

    def fail(*args, **kwargs):
        raise OSError("disk full")

    monkeypatch.setattr(session.store, "save_templates", fail)

    with pytest.raises(OSError):
        session.select_template("L3", "high_dose/D01-R01.jpg")
    assert session.templates["L3"] is t2

    new_vertebra = Template.build("L4", contour, [0, 1], "high_dose/D01-R01.jpg")
    with pytest.raises(OSError):
        session.save_template(new_vertebra)
    assert "L4" not in session.templates
    assert "L4" not in session.template_variants
    assert new_vertebra.version == 1

    replacement = Template.build("L3", contour, [0, 1], "high_dose/D01-R02.jpg")
    with pytest.raises(OSError):
        session.save_template(replacement)
    assert replacement.version == 1
    assert session.templates["L3"] is t2
    assert [item.source_image for item in session.template_variants_for("L3")] == [
        "high_dose/D01-R01.jpg",
        "high_dose/D01-R02.jpg",
    ]
    assert session.template_variants_for("L3")[1] is t2
    assert [item.version for item in session.template_variants_for("L3")] == [
        item.version for item in variants_before
    ]

    appended = Template.build("L3", contour, [0, 1], "high_dose/D01-R03.jpg")
    with pytest.raises(OSError):
        session.save_template(appended)
    assert appended.version == 1
    assert len(session.template_variants_for("L3")) == 2

    with pytest.raises(OSError):
        session.delete_template("L3", "high_dose/D01-R02.jpg")
    assert session.templates["L3"] is t2
    assert len(session.template_variants_for("L3")) == 2

def test_delete_repeat_removes_only_target_json_bak_lock(subject):
    store = SubjectStore(subject)
    image = subject / "low_dose" / "D01_f0015.jpg"
    frame = FrameAnnotation(image=store.rel(image), width=100, height=80)
    store.save_repeat(image, "R2", frame)
    store.save_repeat(image, "R2", frame)
    store.save_repeat(image, "R2_A", frame)
    store.save_repeat(image, "R2_A", frame)

    target = store.repeat_path(image, "R2")
    peer = store.repeat_path(image, "R2_A")
    for path in (target, peer):
        assert path.exists()
        assert path.with_name(path.name + ".bak").exists()
        assert path.with_name(path.name + ".lock").exists()

    store.delete_repeat(image, "R2")
    for path in (
        target,
        target.with_name(target.name + ".bak"),
        target.with_name(target.name + ".lock"),
    ):
        assert not path.exists()
    assert peer.exists()
    assert peer.with_name(peer.name + ".bak").exists()
    assert peer.with_name(peer.name + ".lock").exists()
    assert store.list_repeats(image) == ["R2_A"]
