from __future__ import annotations

import json
from pathlib import Path
import zipfile

import pytest

from lumbarlabel.api import ApiState
from lumbarlabel.api.common import ApiError
from lumbarlabel.api.handlers_backup import (
    _backup_create_payload,
    _backup_restore_payload,
    _backup_status_payload,
)
from lumbarlabel.api.history import _history_step_payload
from lumbarlabel.core.backup import (
    create_subject_backup,
    list_subject_backups,
    restore_subject_backup,
    subject_health,
)
from lumbarlabel.core.models import Measurement, Template
from lumbarlabel.core.series import SeriesMeta
from lumbarlabel.core.session import Session


@pytest.fixture(autouse=True)
def _isolate_env(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)
    monkeypatch.delenv("LUMBARLABEL_DATA_ROOT", raising=False)


def _measurement(vertebra: str = "L2", cx: float = 60.0) -> Measurement:
    return Measurement(
        vertebra=vertebra,
        contour=[[0.0, 0.0], [20.0, 0.0], [20.0, 10.0], [0.0, 10.0]],
        centroid=[cx, 50.0],
        angle_deg=3.0,
        sign=1,
        area_px2=200.0,
        source="template",
        review_state="confirmed",
        edge_score=0.9,
    )


def _build_subject(data_root: Path):
    root = data_root / "0100"
    high = root / "high_dose"
    high.mkdir(parents=True)
    image = high / "f1.jpg"
    image.write_bytes(b"synthetic-original-image-bytes")

    session = Session(root)
    template = Template.build(
        "L2",
        [[20, 20], [70, 20], [70, 80], [20, 80]],
        [0, 1],
        "high_dose/f1.jpg",
        sign=1,
    )
    session.save_template(template)
    session.save_series_meta(SeriesMeta(series="high_dose", position="AP"))
    session.open_image(image, 160, 120)
    session.add_measurement(_measurement("L2", 60.0))

    session.open_repeat(image, "R1", 160, 120)
    session.add_measurement(_measurement("L2", 65.0))
    return root, image


def test_health_detects_invalid_json_and_quarantine_without_renaming(tmp_path: Path):
    root, _image = _build_subject(tmp_path / "data")
    anno = root / ".anno"

    broken = anno / "frames" / "broken.json"
    broken.write_text("{not valid json", encoding="utf-8")
    quarantined = anno / "repeats" / "legacy.json.corrupt-20240101-000000-000000"
    quarantined.write_bytes(b"legacy corrupt content")

    health = subject_health(root)
    assert health["ok"] is False
    assert health["issue_count"] == 2
    assert health["truncated"] is False
    assert health["backups"] == []
    assert health["last_backup"] is None
    by_kind = {issue["kind"]: issue for issue in health["issues"]}
    assert set(by_kind) == {"invalid_json", "quarantined"}
    assert by_kind["invalid_json"]["path"] == "frames/broken.json"
    assert "JSON" in by_kind["invalid_json"]["detail"]
    assert "corrupt" in by_kind["quarantined"]["path"]
    # Scanning must never rename/quarantine or modify anything.
    assert broken.exists()
    assert broken.read_text(encoding="utf-8") == "{not valid json"
    assert quarantined.exists()
    assert not any(
        name.startswith("broken.json.corrupt-")
        for name in (path.name for path in (anno / "frames").iterdir())
    )


def test_backup_create_list_restore_and_safety_backup(tmp_path: Path):
    root, image = _build_subject(tmp_path / "data")
    anno = root / ".anno"
    (anno / "frames" / "keep.json.bak").write_text("bak", encoding="utf-8")
    (anno / "frames" / "old.json.corrupt-20200101-000000-000000").write_text(
        "corrupt", encoding="utf-8"
    )
    (anno / "frames" / "temp.json.tmp").write_text("tmp", encoding="utf-8")
    image_before = image.read_bytes()

    created = create_subject_backup(root)
    assert created["name"].startswith("backup-")
    assert created["name"].endswith(".zip")
    assert created["files_count"] == 4
    backup_path = anno / "backups" / created["name"]
    assert backup_path.is_file()
    assert created["size_bytes"] == backup_path.stat().st_size
    with zipfile.ZipFile(backup_path) as archive:
        names = set(archive.namelist())
        assert names == {
            "templates.json",
            "series.json",
            "frames/high_dose__f1.json",
            "repeats/high_dose__f1__R1.json",
        }
        assert archive.read("templates.json") == (
            anno / "templates.json"
        ).read_bytes()
    assert not any(
        ".bak" in name or ".corrupt-" in name or ".tmp" in name for name in names
    )

    backups = list_subject_backups(root)
    assert backups[0]["name"] == created["name"]
    assert backups[0]["size_bytes"] == created["size_bytes"]
    health = subject_health(root)
    assert health["last_backup"] == created["name"]
    assert health["backups"][0]["name"] == created["name"]
    assert health["issue_count"] == 1  # fake quarantined file recorded

    frame_file = anno / "frames" / "high_dose__f1.json"
    repeat_file = anno / "repeats" / "high_dose__f1__R1.json"
    original_frame = frame_file.read_text(encoding="utf-8")
    frame_file.write_text('{"changed": true}', encoding="utf-8")
    repeat_file.unlink()
    extra_file = anno / "frames" / "extra.json"
    extra_file.write_text('{"extra": true}', encoding="utf-8")

    restored = restore_subject_backup(root, created["name"])
    assert restored["restored_from"] == created["name"]
    assert restored["restored_files"] == 4
    assert restored["safety_backup"] is not None
    safety_path = anno / "backups" / restored["safety_backup"]
    assert safety_path.is_file()
    with zipfile.ZipFile(safety_path) as archive:
        safety_names = set(archive.namelist())
    assert "frames/high_dose__f1.json" in safety_names
    assert "frames/extra.json" in safety_names
    assert "repeats/high_dose__f1__R1.json" not in safety_names

    assert frame_file.read_text(encoding="utf-8") == original_frame
    assert repeat_file.exists()
    assert not extra_file.exists()
    assert image.read_bytes() == image_before
    assert (anno / "frames" / "keep.json.bak").exists()
    assert (anno / "frames" / "temp.json.tmp").exists()
    assert any(
        path.name.startswith("old.json.corrupt-")
        for path in (anno / "frames").iterdir()
    )
    names_on_disk = {item["name"] for item in list_subject_backups(root)}
    assert {created["name"], restored["safety_backup"]} <= names_on_disk


def test_backup_handlers_enforce_confirmation_and_record_undo_history(tmp_path: Path):
    data_root = tmp_path / "data"
    root, _image = _build_subject(data_root)
    state = ApiState(data_root=data_root)

    status = _backup_status_payload(state, {"subject": ["0100"]})
    assert status["subject"] == "0100"
    assert status["health"]["ok"] is True
    assert status["backups"] == []
    assert status["last_backup"] is None

    created = _backup_create_payload(state, {"subject": "0100"})
    assert created["ok"] is True
    assert created["subject"] == "0100"
    backup_name = created["backup"]["name"]
    assert state.history_for(root).undo == []

    frame_file = root / ".anno" / "frames" / "high_dose__f1.json"
    original_frame = frame_file.read_text(encoding="utf-8")
    changed_payload = json.dumps({"schema": "changed"}, ensure_ascii=False)
    frame_file.write_text(changed_payload, encoding="utf-8")

    with pytest.raises(ApiError) as exc:
        _backup_restore_payload(
            state, {"subject": "0100", "name": backup_name}
        )
    assert exc.value.status in {400, 409}
    assert "已确认" in (exc.value.message + exc.value.detail)
    with pytest.raises(ApiError) as exc:
        _backup_restore_payload(
            state,
            {
                "subject": "0100",
                "name": backup_name,
                "overwrite_confirmed": "true",
            },
        )
    assert exc.value.status in {400, 409}

    restored = _backup_restore_payload(
        state,
        {
            "subject": "0100",
            "name": backup_name,
            "overwrite_confirmed": True,
        },
    )
    assert restored["ok"] is True
    assert restored["restored_from"] == backup_name
    assert restored["restored_files"] == 4
    assert restored["safety_backup"]
    assert restored["history"]["can_undo"] is True
    assert restored["history"]["undo_label"] == f"恢复备份：{backup_name}"
    assert frame_file.read_text(encoding="utf-8") == original_frame

    undo = _history_step_payload(state, {"subject": "0100"}, "undo")
    assert undo["ok"] is True
    assert frame_file.read_text(encoding="utf-8") == changed_payload


def test_restore_rejects_path_traversal_corrupt_and_unsupported_entries(
    tmp_path: Path,
):
    root, _image = _build_subject(tmp_path / "data")
    anno = root / ".anno"
    backups = anno / "backups"
    backups.mkdir(parents=True)
    frame_file = anno / "frames" / "high_dose__f1.json"
    frame_before = frame_file.read_bytes()

    for bad_name in (
        "../evil.zip",
        "sub/backup.zip",
        "..\\evil.zip",
        str(tmp_path / "abs.zip"),
        "bad.txt",
    ):
        with pytest.raises(ValueError):
            restore_subject_backup(root, bad_name)

    with pytest.raises(FileNotFoundError):
        restore_subject_backup(root, "backup-missing.zip")

    corrupt = backups / "corrupt.zip"
    corrupt.write_bytes(b"this is not a zip archive")
    with pytest.raises(ValueError):
        restore_subject_backup(root, "corrupt.zip")

    evil = backups / "evil.zip"
    with zipfile.ZipFile(evil, "w") as archive:
        archive.writestr("../outside.json", "{}")
    with pytest.raises(ValueError):
        restore_subject_backup(root, "evil.zip")
    assert not (root.parent / "outside.json").exists()

    evil_abs = backups / "evil_abs.zip"
    with zipfile.ZipFile(evil_abs, "w") as archive:
        archive.writestr("/tmp/outside.json", "{}")
    with pytest.raises(ValueError):
        restore_subject_backup(root, "evil_abs.zip")

    evil_ext = backups / "evil_ext.zip"
    with zipfile.ZipFile(evil_ext, "w") as archive:
        archive.writestr("frames/evil.txt", "x")
    with pytest.raises(ValueError):
        restore_subject_backup(root, "evil_ext.zip")

    # Invalid archives are rejected before any safety backup or annotation change.
    assert not any(path.name.startswith("backup-") for path in backups.iterdir())
    assert frame_file.read_bytes() == frame_before
