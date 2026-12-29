"""Persistent application settings (currently the selected data directory)."""
from __future__ import annotations

import json
import os
from pathlib import Path
import threading
import uuid

_SETTINGS_WRITE_LOCK = threading.Lock()


def config_dir() -> Path:
    raw = os.environ.get("LUMBARLABEL_CONFIG_DIR")
    if raw and raw.strip():
        return Path(raw).expanduser()
    return Path.home() / ".lumbarlabel"


def settings_path() -> Path:
    return config_dir() / "settings.json"


def read_data_root_setting() -> Path | None:
    path = settings_path()
    try:
        payload = json.loads(path.read_text(encoding="utf-8"))
    except (FileNotFoundError, OSError, json.JSONDecodeError, UnicodeDecodeError):
        return None
    if not isinstance(payload, dict):
        return None
    raw = payload.get("data_root")
    if not isinstance(raw, str) or not raw.strip():
        return None
    return Path(raw.strip()).expanduser()


def write_data_root_setting(root: str | Path) -> Path:
    target = Path(root).expanduser().resolve()
    path = settings_path()
    with _SETTINGS_WRITE_LOCK:
        payload: dict = {}
        try:
            existing = json.loads(path.read_text(encoding="utf-8"))
            if isinstance(existing, dict):
                payload = existing
        except (FileNotFoundError, OSError, json.JSONDecodeError, UnicodeDecodeError):
            payload = {}
        payload["data_root"] = str(target)
        path.parent.mkdir(parents=True, exist_ok=True)
        temp = path.with_name(
            f"{path.name}.{os.getpid()}.{uuid.uuid4().hex}.tmp"
        )
        try:
            temp.write_text(
                json.dumps(payload, ensure_ascii=False, indent=2),
                encoding="utf-8",
            )
            os.replace(temp, path)
        except BaseException:
            try:
                temp.unlink()
            except OSError:
                pass
            raise
    return target
