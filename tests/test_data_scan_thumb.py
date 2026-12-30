from __future__ import annotations

import io
from pathlib import Path

import numpy as np
from PIL import Image
import pytest

from lumbarlabel.api import ApiState
from lumbarlabel.api.common import ApiError
from lumbarlabel.api.handlers_workspace import (
    _data_root_scan_payload,
    _image_response,
)


@pytest.fixture(autouse=True)
def _isolate_env(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)
    monkeypatch.delenv("LUMBARLABEL_DATA_ROOT", raising=False)


def _make_image(path: Path, width: int = 160, height: int = 120) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    yy, xx = np.mgrid[0:height, 0:width]
    array = (100 + 60 * np.sin(xx / 9.0) * np.cos(yy / 7.0)).astype(np.uint8)
    Image.fromarray(array, mode="L").save(path)


def test_data_root_scan_is_read_only_and_counts_subjects(tmp_path: Path):
    data_root = tmp_path / "data"
    subject = data_root / "0001"
    high = subject / "high_dose"
    low = subject / "low_dose"
    _make_image(high / "h1.jpg")
    _make_image(low / "f1.jpg")
    _make_image(low / "f2.png")

    hidden = data_root / ".hidden"
    _make_image(hidden / "secret" / "s1.jpg")
    ignored = data_root / "ignored"
    ignored.mkdir(parents=True)

    state = ApiState(data_root=data_root)
    before = sorted(
        (str(path.relative_to(data_root)), path.is_dir())
        for path in data_root.rglob("*")
    )
    payload = _data_root_scan_payload(state, {})
    assert payload["path"] == str(data_root.resolve())
    assert payload["exists"] is True
    assert payload["is_dir"] is True
    assert payload["readable"] is True
    assert payload["writable"] is True
    assert payload["error"] is None
    assert payload["subject_count"] == 1
    assert payload["series_count"] == 2
    assert payload["total_images"] == 3
    assert len(payload["subjects"]) == 1
    only = payload["subjects"][0]
    assert only["name"] == "0001"
    assert only["series_count"] == 2
    assert only["image_count"] == 3
    assert {item["name"] for item in only["series"]} == {"high_dose", "low_dose"}
    assert sum(item["count"] for item in only["series"]) == 3
    assert not (subject / ".anno").exists()
    after = sorted(
        (str(path.relative_to(data_root)), path.is_dir())
        for path in data_root.rglob("*")
    )
    assert after == before


def test_data_root_scan_caps_subjects_but_keeps_full_counts(tmp_path: Path):
    data_root = tmp_path / "many"
    data_root.mkdir()
    for index in range(55):
        folder = data_root / f"s{index:03d}"
        folder.mkdir()
        (folder / "f1.jpg").write_bytes(b"x")
    state = ApiState(data_root=data_root)
    payload = _data_root_scan_payload(state, {})
    assert payload["subject_count"] == 55
    assert payload["series_count"] == 55
    assert payload["total_images"] == 55
    assert len(payload["subjects"]) == 50


def test_data_root_scan_invalid_paths_return_readable_errors(tmp_path: Path):
    data_root = tmp_path / "data"
    data_root.mkdir()
    state = ApiState(data_root=data_root)

    missing = tmp_path / "does-not-exist"
    payload = _data_root_scan_payload(state, {"path": [str(missing)]})
    assert payload["exists"] is False
    assert payload["is_dir"] is False
    assert payload["readable"] is False
    assert payload["writable"] is False
    assert payload["subject_count"] == 0
    assert payload["subjects"] == []
    assert payload["error"] and "不存在" in payload["error"]
    assert not missing.exists()

    not_dir = tmp_path / "not-a-dir.txt"
    not_dir.write_text("x", encoding="utf-8")
    payload = _data_root_scan_payload(state, {"path": [str(not_dir)]})
    assert payload["exists"] is True
    assert payload["is_dir"] is False
    assert payload["readable"] is False
    assert payload["subject_count"] == 0
    assert payload["error"] and "不是目录" in payload["error"]


def test_image_thumbnail_max_size_cache_isolation_and_raw(tmp_path: Path):
    data_root = tmp_path / "data"
    series = data_root / "0100" / "high_dose"
    image_path = series / "f1.jpg"
    _make_image(image_path, 160, 120)
    state = ApiState(data_root=data_root)

    base = {
        "subject": ["0100"],
        "series": ["high_dose"],
        "frame": ["f1.jpg"],
        "mode": ["display"],
        "invert": ["0"],
        "enhance": ["1"],
        "denoise": ["0"],
    }
    full_data, full_type = _image_response(state, base)
    assert full_type == "image/png"
    with Image.open(io.BytesIO(full_data)) as image:
        assert image.size == (160, 120)
    assert len(state._image_cache) == 1
    assert len(state._thumbnail_cache) == 0

    thumb64, thumb_type = _image_response(state, {**base, "max_size": ["64"]})
    assert thumb_type == "image/png"
    with Image.open(io.BytesIO(thumb64)) as image:
        assert max(image.size) <= 64
        assert image.size == (64, 48)
    # Thumbnails live in a separate cache and do not replace full display data.
    assert len(state._thumbnail_cache) == 1
    assert len(state._image_cache) == 1
    assert full_data in state._image_cache.values()

    thumb32, _ = _image_response(state, {**base, "max_size": ["32"]})
    with Image.open(io.BytesIO(thumb32)) as image:
        assert max(image.size) <= 32
    assert len(state._thumbnail_cache) == 2
    assert thumb32 != thumb64
    keys = list(state._thumbnail_cache.keys())
    assert any(64 in key for key in keys)
    assert any(32 in key for key in keys)

    full_again, _ = _image_response(state, base)
    assert full_again == full_data
    assert len(state._image_cache) == 1

    raw_data, raw_type = _image_response(
        state,
        {
            "subject": ["0100"],
            "series": ["high_dose"],
            "frame": ["f1.jpg"],
            "mode": ["raw"],
            "max_size": ["64"],
        },
    )
    assert raw_type == "image/jpeg"
    assert raw_data == image_path.read_bytes()

    for bad in ("31", "513", "0", "abc"):
        with pytest.raises(ApiError) as exc:
            _image_response(state, {**base, "max_size": [bad]})
        assert exc.value.status == 400
    with pytest.raises(ApiError) as exc:
        _image_response(
            state,
            {
                "subject": ["0100"],
                "series": ["high_dose"],
                "frame": ["f1.jpg"],
                "mode": ["raw"],
                "max_size": ["10"],
            },
        )
    assert exc.value.status == 400

    other_root = tmp_path / "other-root"
    state.set_data_root(other_root)
    assert len(state._image_cache) == 0
    assert len(state._thumbnail_cache) == 0


def test_data_root_file_and_uncreatable_paths_are_localized(tmp_path: Path):
    from lumbarlabel.api.handlers_workspace import _data_root_payload

    not_dir = tmp_path / "not-a-dir.txt"
    not_dir.write_text("x", encoding="utf-8")
    child = not_dir / "child"

    state = ApiState(data_root=not_dir)
    assert state.data_root_error is not None
    assert "路径不是目录" in state.data_root_error
    assert "[WinError" not in state.data_root_error
    assert "[Errno" not in state.data_root_error

    child_state = ApiState(data_root=child)
    assert child_state.data_root_error is not None
    assert "无法创建数据目录" in child_state.data_root_error
    assert "[WinError" not in child_state.data_root_error
    assert "[Errno" not in child_state.data_root_error

    good = tmp_path / "good-root"
    good.mkdir()
    good_state = ApiState(data_root=good)
    for bad in (not_dir, child):
        with pytest.raises(ValueError) as exc:
            good_state.set_data_root(bad)
        text = str(exc.value)
        assert "路径不是目录" in text or "无法创建数据目录" in text
        assert "[WinError" not in text
        assert "[Errno" not in text

        with pytest.raises(ApiError) as api_exc:
            _data_root_payload(good_state, {"data_root": str(bad)})
        assert api_exc.value.status == 400
        assert api_exc.value.message == "无法使用该数据目录"
        combined = api_exc.value.message + " " + api_exc.value.detail
        assert any(
            marker in api_exc.value.detail
            for marker in ("路径不是目录", "无法创建数据目录", "无法保存数据目录")
        )
        assert "[WinError" not in combined
        assert "[Errno" not in combined


def test_data_root_scan_read_permission_error_is_localized(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    import os

    from lumbarlabel.api.handlers_workspace import _data_root_scan_payload

    root = tmp_path / "data"
    root.mkdir()
    state = ApiState(data_root=root)

    def deny(path):
        raise PermissionError(13, "Permission denied [WinError 5]")

    monkeypatch.setattr(os, "scandir", deny)
    payload = _data_root_scan_payload(state, {"path": [str(root)]})
    assert payload["readable"] is False
    assert "无法读取目录" in payload["error"]
    assert "[WinError" not in payload["error"]
    assert "[Errno" not in payload["error"]


def test_thumbnail_cache_capacity_is_320_and_evicts_oldest(tmp_path: Path):
    from lumbarlabel.api.state import THUMBNAIL_CACHE_SIZE

    assert THUMBNAIL_CACHE_SIZE == 320
    state = ApiState(data_root=tmp_path / "data")
    for index in range(THUMBNAIL_CACHE_SIZE + 5):
        state.cache_put(("thumb", index), b"x", kind="thumbnail")
    assert len(state._thumbnail_cache) == THUMBNAIL_CACHE_SIZE
    assert ("thumb", 0) not in state._thumbnail_cache
    assert ("thumb", THUMBNAIL_CACHE_SIZE + 4) in state._thumbnail_cache
