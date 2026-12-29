import json
from pathlib import Path

from lumbarlabel.core import mcp_ops
from lumbarlabel.core.app_settings import read_data_root_setting, write_data_root_setting


def test_default_data_root_uses_persisted_setting(tmp_path, monkeypatch):
    monkeypatch.delenv("LUMBARLABEL_DATA_ROOT", raising=False)
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    target = tmp_path / "selected-root"
    target.mkdir()
    write_data_root_setting(target)
    assert read_data_root_setting() == target.resolve()
    assert mcp_ops.default_data_root() == target.resolve()


def test_data_root_env_overrides_persisted_setting(tmp_path, monkeypatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    persisted = tmp_path / "persisted"
    persisted.mkdir()
    write_data_root_setting(persisted)
    override = tmp_path / "override"
    override.mkdir()
    monkeypatch.setenv("LUMBARLABEL_DATA_ROOT", str(override))
    assert mcp_ops.default_data_root() == override


def test_write_data_root_preserves_other_settings(tmp_path, monkeypatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    settings_file = tmp_path / "config" / "settings.json"
    settings_file.parent.mkdir(parents=True)
    settings_file.write_text(json.dumps({"theme": "dark"}), encoding="utf-8")
    target = tmp_path / "new-root"
    write_data_root_setting(target)
    saved = json.loads(settings_file.read_text(encoding="utf-8"))
    assert saved["theme"] == "dark"
    assert saved["data_root"] == str(target.resolve())
