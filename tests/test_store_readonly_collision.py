"""Read-only store paths/lazy directories and same-stem collision naming."""
from __future__ import annotations

from pathlib import Path

import pytest

from lumbarlabel.core.backup import subject_health
from lumbarlabel.core.models import FrameAnnotation, Template
from lumbarlabel.core.series import SeriesMeta
from lumbarlabel.core.session import Session
from lumbarlabel.core.store import SubjectStore, scan_subject


def _touch_image(path: Path, data: bytes = b"fake") -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    return path


def _make_subject(tmp_path: Path, name: str = "S1") -> Path:
    root = tmp_path / name
    _touch_image(root / "high_dose" / "f1.jpg")
    return root


def _template(vertebra: str = "L3", source: str = "high_dose/f1.jpg") -> Template:
    return Template.build(
        vertebra,
        [[0, 0], [40, 0], [40, 30], [0, 30]],
        [0, 1],
        source,
        sign=1,
    )


def test_read_paths_do_not_create_anno_directory(tmp_path: Path):
    root = _make_subject(tmp_path)
    image = root / "high_dose" / "f1.jpg"

    store = SubjectStore(root)
    assert store.fallback is False
    assert store.anno_dir == store.root / ".anno"
    assert store.frames_dir == store.anno_dir / "frames"
    assert store.repeats_dir == store.anno_dir / "repeats"
    assert not (root / ".anno").exists()

    assert store.load_templates() == {}
    assert store.load_template_variants() == {}
    assert store.load_series_meta() == {}
    assert store.load_frame(image).vertebrae == {}
    assert store.load_repeat(image, "R1").vertebrae == {}
    assert store.is_annotated(image) is False
    assert store.frame_status(image) == "none"
    assert store.list_repeats(image) == []
    assert store.list_subject_repeats() == []
    assert [series.name for series in scan_subject(root)] == ["high_dose"]

    session = Session(root)
    assert session.template("L1") is None
    assert session.template_variants_for("L1") == []
    assert session.series_meta == {}
    assert not (root / ".anno").exists()

    health = subject_health(root)
    assert health["ok"] is True
    assert health["issue_count"] == 0
    assert not (root / ".anno").exists()


def test_lazy_writes_create_required_directories(tmp_path: Path):
    root = _make_subject(tmp_path, "S2")
    image = root / "high_dose" / "f1.jpg"
    assert not (root / ".anno").exists()

    session = Session(root)
    session.save_template(_template())
    assert session.store.templates_path.is_file()
    assert not (root / ".anno" / "frames").exists()

    fresh = SubjectStore(root)
    fresh.save_series_meta({"high_dose": SeriesMeta(series="high_dose", position="AP")})
    assert fresh.series_meta_path.is_file()
    frame = FrameAnnotation(image=fresh.rel(image), width=12, height=13)
    fresh.save_frame(image, frame)
    assert fresh.frame_path(image).is_file()
    fresh.save_repeat(image, "R1", FrameAnnotation(image=fresh.rel(image), width=21, height=22))
    assert fresh.repeat_path(image, "R1").is_file()


def test_corrupt_json_read_keeps_file_and_health_scans_readonly(tmp_path: Path):
    root = _make_subject(tmp_path, "S3")
    anno = root / ".anno"
    templates = anno / "templates.json"
    frame = anno / "frames" / "high_dose__f1.json"
    templates.parent.mkdir(parents=True)
    frame.parent.mkdir(parents=True)
    templates.write_text("{not json", encoding="utf-8")
    frame.write_text("[broken", encoding="utf-8")

    store = SubjectStore(root)
    assert store.load_templates() == {}
    assert store.load_frame(root / "high_dose" / "f1.jpg").vertebrae == {}
    assert len(store.load_errors) >= 2
    assert templates.read_text(encoding="utf-8") == "{not json"
    assert frame.read_text(encoding="utf-8") == "[broken"
    assert not list(anno.rglob("*.corrupt-*"))

    health = subject_health(root)
    assert health["ok"] is False
    assert health["issue_count"] == 2
    assert {issue["kind"] for issue in health["issues"]} == {"invalid_json"}
    assert templates.read_text(encoding="utf-8") == "{not json"
    assert frame.read_text(encoding="utf-8") == "[broken"
    assert not list(anno.rglob("*.corrupt-*"))


def test_solo_image_keeps_legacy_annotation_and_repeat_paths(tmp_path: Path):
    root = _make_subject(tmp_path, "S4")
    image = root / "high_dose" / "f1.jpg"
    store = SubjectStore(root)
    assert store.frame_path(image) == (
        store.frames_dir / "high_dose__f1.json"
    )
    assert store.repeat_path(image, "R1") == (
        store.repeats_dir / "high_dose__f1__R1.json"
    )
    store.save_repeat(
        image,
        "R1",
        FrameAnnotation(image=store.rel(image), width=21, height=22),
    )
    assert store.list_repeats(image) == ["R1"]
    assert store.list_subject_repeats() == ["R1"]


def test_same_stem_different_extensions_have_distinct_paths(tmp_path: Path):
    root = tmp_path / "S5"
    jpg = _touch_image(root / "high_dose" / "f1.jpg")
    png = _touch_image(root / "high_dose" / "f1.png")
    store = SubjectStore(root)

    jpg_frame = store.frame_path(jpg)
    png_frame = store.frame_path(png)
    assert jpg_frame.name == "high_dose__f1.jpg.json"
    assert png_frame.name == "high_dose__f1.png.json"
    assert jpg_frame != png_frame
    assert store._repeat_prefix(jpg) == "high_dose__f1.jpg__"
    assert store._repeat_prefix(png) == "high_dose__f1.png__"
    assert store.repeat_path(jpg, "R1") != store.repeat_path(png, "R1")

    # Legacy shared files for the colliding stem are intentionally ignored.
    legacy_frame = store.frames_dir / "high_dose__f1.json"
    legacy_repeat = store.repeats_dir / "high_dose__f1__OLD.json"
    legacy_frame.parent.mkdir(parents=True, exist_ok=True)
    legacy_repeat.parent.mkdir(parents=True, exist_ok=True)
    import json

    legacy_frame.write_text(
        json.dumps(
            FrameAnnotation(
                image="high_dose/f1.jpg", width=77, height=77
            ).to_dict()
        ),
        encoding="utf-8",
    )
    legacy_repeat.write_text(
        json.dumps(
            FrameAnnotation(
                image="high_dose/f1.jpg", width=88, height=88
            ).to_dict()
        ),
        encoding="utf-8",
    )
    assert store.load_frame(jpg, 5, 6).width == 5
    assert store.load_frame(png, 5, 6).width == 5
    assert store.load_repeat(jpg, "OLD", 5, 6).width == 5
    assert store.list_repeats(jpg) == []
    assert store.list_repeats(png) == []
    assert store.list_subject_repeats() == []

    # Saving each image writes only its own extension-qualified files.
    store.save_frame(
        jpg, FrameAnnotation(image=store.rel(jpg), width=11, height=12)
    )
    store.save_frame(
        png, FrameAnnotation(image=store.rel(png), width=13, height=14)
    )
    store.save_repeat(
        jpg,
        "R1",
        FrameAnnotation(image=store.rel(jpg), width=21, height=22),
    )
    store.save_repeat(
        png,
        "R1",
        FrameAnnotation(image=store.rel(png), width=23, height=24),
    )
    assert store.load_frame(jpg).width == 11
    assert store.load_frame(png).width == 13
    assert store.load_repeat(jpg, "R1").width == 21
    assert store.load_repeat(png, "R1").width == 23
    assert jpg_frame.is_file() and png_frame.is_file()
    assert store.list_repeats(jpg) == ["R1"]
    assert store.list_repeats(png) == ["R1"]
    assert store.list_subject_repeats() == ["R1"]
    assert legacy_frame.read_text(encoding="utf-8") != ""


def test_collision_detection_is_case_insensitive_for_extensions(tmp_path: Path):
    root = tmp_path / "S6"
    upper = _touch_image(root / "low" / "f2.JPG")
    lower = _touch_image(root / "low" / "f2.png")
    store = SubjectStore(root)
    assert store.frame_path(upper) != store.frame_path(lower)
    assert store.frame_path(upper).name == "low__f2.JPG.json"
    assert store.frame_path(lower).name == "low__f2.png.json"
