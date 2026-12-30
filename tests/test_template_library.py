"""Tests for the shared local template library and its API payload builders."""
from __future__ import annotations

from pathlib import Path
from types import SimpleNamespace

import pytest

from lumbarlabel.api import ApiState
from lumbarlabel.api.common import ApiError
from lumbarlabel.api.handlers_template_library import (
    _template_library_delete_payload,
    _template_library_get_payload,
    _template_library_import_payload,
    _template_library_save_payload,
)
from lumbarlabel.api.history import _history_step_payload
from lumbarlabel.core.models import Template, VERTEBRAE
from lumbarlabel.core.session import Session
from lumbarlabel.core.template_library import (
    LIBRARY_SCHEMA,
    TemplateLibraryConflictError,
    delete_entry,
    get_entry,
    list_entries,
    load_library,
    save_entry,
)


@pytest.fixture()
def env(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    config_dir = tmp_path / "config"
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(config_dir))
    monkeypatch.delenv("LUMBARLABEL_DATA_ROOT", raising=False)
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)
    data_root = tmp_path / "data"
    data_root.mkdir()
    state = ApiState(data_root=data_root)
    try:
        yield SimpleNamespace(
            state=state,
            data_root=data_root,
            config_dir=config_dir,
            tmp_path=tmp_path,
        )
    finally:
        state.agent_manager.shutdown()


def _subject(data_root: Path, name: str) -> Path:
    root = data_root / name
    root.mkdir(parents=True, exist_ok=True)
    return root


def _save_template(
    root: Path,
    vertebra: str,
    source: str,
    *,
    sign: int = 1,
) -> Template:
    session = Session(root)
    template = Template.build(
        vertebra,
        [[20, 20], [70, 20], [70, 80], [20, 80]],
        [0, 1],
        source,
        sign=sign,
    )
    return session.save_template(template)


def test_save_list_conflict_overwrite_and_active_flags(env):
    source = _subject(env.data_root, "源对象")
    _save_template(source, "L1", "R01.jpg", sign=1)
    _save_template(source, "L1", "R02.jpg", sign=-1)
    _save_template(source, "L2", "R03.jpg", sign=1)

    saved = _template_library_save_payload(
        env.state,
        {
            "subject": "源对象",
            "name": "  我的模板  ",
            "vertebrae": ["L1", "L2", "L3"],
        },
    )
    assert saved["ok"] is True
    entry = saved["entry"]
    assert entry["name"] == "我的模板"
    assert len(entry["id"]) == 10
    assert entry["source_subject"] == "源对象"
    assert entry["created_at"]
    assert entry["vertebrae"] == ["L1", "L2"]
    assert set(entry["templates"]) == {"L1", "L2"}
    l1 = entry["templates"]["L1"]
    assert [item["source_image"] for item in l1] == ["R01.jpg", "R02.jpg"]
    assert [item["active"] for item in l1] == [False, True]
    assert [item["sign"] for item in l1] == [1, -1]
    assert entry["templates"]["L2"][0]["active"] is True

    library_file = env.config_dir / "template_library.json"
    assert library_file.is_file()
    loaded = load_library()
    assert loaded["schema"] == LIBRARY_SCHEMA
    assert [item["id"] for item in loaded["entries"]] == [entry["id"]]

    listing = _template_library_get_payload(env.state, {})
    assert listing["entries"][0] == entry
    assert listing["entries"][0]["templates"]["L1"][1]["active"] is True

    with pytest.raises(ApiError) as conflict:
        _template_library_save_payload(
            env.state, {"subject": "源对象", "name": "我的模板"}
        )
    assert conflict.value.status == 409
    with pytest.raises(TemplateLibraryConflictError):
        save_entry(source, "我的模板", ["L1"], overwrite=False)

    _save_template(source, "L1", "R04.jpg", sign=1)
    overwritten = _template_library_save_payload(
        env.state,
        {
            "subject": "源对象",
            "name": "我的模板",
            "overwrite": True,
        },
    )
    assert overwritten["entry"]["id"] == entry["id"]
    assert [
        item["source_image"] for item in overwritten["entry"]["templates"]["L1"]
    ] == ["R01.jpg", "R02.jpg", "R04.jpg"]
    assert overwritten["entry"]["templates"]["L1"][-1]["active"] is True
    assert len(list_entries()) == 1


def test_save_validation_rejects_empty_selection_and_bad_input(env):
    source = _subject(env.data_root, "源对象")
    _save_template(source, "L1", "R01.jpg")
    empty = _subject(env.data_root, "空对象")

    with pytest.raises(ApiError) as no_templates:
        _template_library_save_payload(
            env.state, {"subject": "空对象", "name": "空模板"}
        )
    assert no_templates.value.status == 400

    with pytest.raises(ApiError) as blank_name:
        _template_library_save_payload(
            env.state, {"subject": "源对象", "name": "   "}
        )
    assert blank_name.value.status == 400

    with pytest.raises(ApiError) as long_name:
        _template_library_save_payload(
            env.state, {"subject": "源对象", "name": "x" * 81}
        )
    assert long_name.value.status == 400

    with pytest.raises(ApiError) as bad_vertebra:
        _template_library_save_payload(
            env.state,
            {
                "subject": "源对象",
                "name": "坏椎体",
                "vertebrae": ["L9"],
            },
        )
    assert bad_vertebra.value.status == 400

    with pytest.raises(ApiError) as missing_name:
        _template_library_save_payload(
            env.state, {"subject": "源对象"}
        )
    assert missing_name.value.status == 400
    assert list_entries() == []


def test_import_into_empty_target_sets_versions_active_and_undo(env):
    source = _subject(env.data_root, "源对象")
    target = _subject(env.data_root, "目标对象")
    _save_template(source, "L1", "高剂量X线/R01.jpg", sign=1)
    _save_template(source, "L1", "高剂量X线/R02.jpg", sign=-1)
    _save_template(source, "L2", "高剂量X线/R03.jpg", sign=1)
    entry = _template_library_save_payload(
        env.state, {"subject": "源对象", "name": "导入模板库"}
    )["entry"]

    result = _template_library_import_payload(
        env.state,
        {"subject": "目标对象", "entry_id": entry["id"]},
    )
    assert result["ok"] is True
    assert result["subject"] == "目标对象"
    assert result["source_subject"] == "导入模板库"
    assert result["entry_id"] == entry["id"]
    assert result["entry_name"] == "导入模板库"
    assert result["imported"]["L1"] == [
        {"version": 1, "source_image": "高剂量X线/R01.jpg"},
        {"version": 2, "source_image": "高剂量X线/R02.jpg"},
    ]
    assert result["imported"]["L2"] == [
        {"version": 1, "source_image": "高剂量X线/R03.jpg"}
    ]
    no_source = [
        item
        for item in result["skipped"]
        if item["reason"] == "no_source_template"
    ]
    assert {item["vertebra"] for item in no_source} == set(VERTEBRAE) - {"L1", "L2"}
    assert all(item["source_image"] == "" for item in no_source)

    target_session = Session(target)
    l1_variants = target_session.template_variants_for("L1")
    assert [item.version for item in l1_variants] == [1, 2]
    active_l1 = target_session.template("L1")
    assert active_l1 is not None
    assert active_l1.source_image == "高剂量X线/R02.jpg"
    assert active_l1.version == 2
    active_l2 = target_session.template("L2")
    assert active_l2 is not None
    assert active_l2.source_image == "高剂量X线/R03.jpg"
    assert result["templates"]["L1"][0]["active"] is False
    assert result["templates"]["L1"][1]["active"] is True
    assert result["templates"]["L2"][0]["active"] is True
    assert result["templates"]["L3"] == []

    history = env.state.history_for(target)
    assert len(history.undo) == 1
    assert history.undo[-1].label == "导入模板（来自模板库 导入模板库）"
    undo = _history_step_payload(env.state, {"subject": "目标对象"}, "undo")
    assert undo["ok"] is True
    assert undo["action"] == "导入模板（来自模板库 导入模板库）"
    restored = Session(target)
    assert restored.template("L1") is None
    assert restored.template_variants_for("L1") == []
    assert restored.template("L2") is None
    assert not restored.store.templates_path.exists()
    redo = _history_step_payload(env.state, {"subject": "目标对象"}, "redo")
    assert redo["ok"] is True
    assert Session(target).template("L1") is not None


def test_import_skips_existing_and_overwrite_existing_replaces(env):
    source = _subject(env.data_root, "源对象")
    target = _subject(env.data_root, "目标对象")
    _save_template(source, "L1", "高剂量X线/R01.jpg", sign=1)
    _save_template(target, "L1", "高剂量X线/R01.jpg", sign=-1)
    entry = _template_library_save_payload(
        env.state,
        {
            "subject": "源对象",
            "name": "单椎体",
            "vertebrae": ["L1"],
        },
    )["entry"]
    history_before = len(env.state.history_for(target).undo)

    skipped = _template_library_import_payload(
        env.state,
        {
            "subject": "目标对象",
            "entry_id": entry["id"],
            "vertebrae": ["L1"],
        },
    )
    assert skipped["imported"] == {}
    assert skipped["skipped"] == [
        {
            "vertebra": "L1",
            "source_image": "高剂量X线/R01.jpg",
            "reason": "source_exists",
        }
    ]
    before = Session(target)
    assert before.template("L1").endplate.sign == -1
    assert before.template("L1").version == 1
    templates_before = before.store.templates_path.read_bytes()
    assert len(env.state.history_for(target).undo) == history_before

    overwritten = _template_library_import_payload(
        env.state,
        {
            "subject": "目标对象",
            "entry_id": entry["id"],
            "vertebrae": ["L1"],
            "overwrite_existing": True,
        },
    )
    assert overwritten["imported"]["L1"] == [
        {"version": 2, "source_image": "高剂量X线/R01.jpg"}
    ]
    assert overwritten["skipped"] == []
    after = Session(target)
    variants = after.template_variants_for("L1")
    assert len(variants) == 1
    assert variants[0].version == 2
    assert variants[0].endplate.sign == 1
    assert after.template("L1").version == 2
    assert after.template("L1").endplate.sign == 1
    assert after.store.templates_path.read_bytes() != templates_before
    assert len(env.state.history_for(target).undo) == history_before + 1


def test_import_missing_entry_and_delete(env):
    source = _subject(env.data_root, "源对象")
    _save_template(source, "L1", "R01.jpg")
    entry = _template_library_save_payload(
        env.state, {"subject": "源对象", "name": "待删除"}
    )["entry"]

    with pytest.raises(ApiError) as missing:
        _template_library_import_payload(
            env.state,
            {"subject": "源对象", "entry_id": "doesnotexist"},
        )
    assert missing.value.status == 404

    deleted = _template_library_delete_payload(env.state, {"id": entry["id"]})
    assert deleted == {"ok": True, "entries": []}
    assert load_library()["entries"] == []
    assert get_entry(entry["id"]) is None
    with pytest.raises(ApiError) as missing_delete:
        _template_library_delete_payload(env.state, {"id": entry["id"]})
    assert missing_delete.value.status == 404
    with pytest.raises(ApiError) as bad_delete:
        _template_library_delete_payload(env.state, {})
    assert bad_delete.value.status == 400
    assert delete_entry("none") is False


def test_library_is_shared_across_data_roots_and_tolerates_corrupt_file(env):
    source = _subject(env.data_root, "源对象")
    _save_template(source, "S1", "低剂量/R01.jpg", sign=-1)
    entry = _template_library_save_payload(
        env.state, {"subject": "源对象", "name": "跨根共享"}
    )["entry"]

    other_root = env.tmp_path / "data2"
    other_root.mkdir()
    target = other_root / "另一个对象"
    target.mkdir()
    state2 = ApiState(data_root=other_root)
    try:
        imported = _template_library_import_payload(
            state2, {"subject": "另一个对象", "entry_id": entry["id"]}
        )
    finally:
        state2.agent_manager.shutdown()
    assert imported["imported"]["S1"] == [
        {"version": 1, "source_image": "低剂量/R01.jpg"}
    ]
    assert Session(target).template("S1").endplate.sign == -1

    library_file = env.config_dir / "template_library.json"
    library_file.write_text("{corrupt", encoding="utf-8")
    assert load_library() == {"schema": LIBRARY_SCHEMA, "entries": []}
    assert list_entries() == []
    assert get_entry(entry["id"]) is None
    assert delete_entry(entry["id"]) is False
    assert library_file.read_text(encoding="utf-8") == "{corrupt"

    # Saving afterwards recovers by atomically writing a fresh valid library.
    source2 = _subject(env.data_root, "源对象2")
    _save_template(source2, "L1", "R02.jpg")
    fresh = _template_library_save_payload(
        env.state, {"subject": "源对象2", "name": "恢复后"}
    )
    assert fresh["ok"] is True
    assert [item["name"] for item in load_library()["entries"]] == ["恢复后"]


def test_import_respects_non_latest_active_variant_from_library(env):
    source = _subject(env.data_root, "源对象")
    target = _subject(env.data_root, "目标对象")
    _save_template(source, "L1", "R01.jpg", sign=1)
    _save_template(source, "L1", "R02.jpg", sign=-1)
    assert Session(source).select_template("L1", "R01.jpg")
    entry = _template_library_save_payload(
        env.state,
        {
            "subject": "源对象",
            "name": "激活非最新",
            "vertebrae": ["L1"],
        },
    )["entry"]
    flags = [item["active"] for item in entry["templates"]["L1"]]
    assert flags == [True, False]

    _template_library_import_payload(
        env.state,
        {
            "subject": "目标对象",
            "entry_id": entry["id"],
            "vertebrae": ["L1"],
        },
    )
    reloaded = Session(target)
    active = reloaded.template("L1")
    assert active is not None
    assert active.source_image == "R01.jpg"
    assert active.version == 1
    assert [item.version for item in reloaded.template_variants_for("L1")] == [1, 2]
