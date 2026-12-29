"""Read-only health checks plus subject annotation backup/restore helpers.

Backups only touch the subject's ``.anno`` directory: active annotation JSON
files are archived under ``.anno/backups`` and original images are never
modified.  ``subject_health`` deliberately uses plain ``json.loads`` instead
of :class:`SubjectStore`, so scanning can never quarantine/rename files.
"""
from __future__ import annotations

from datetime import datetime
import json
import os
from pathlib import Path, PurePosixPath
import re
from typing import Any
import uuid
import zipfile

MAX_HEALTH_ISSUES = 100
_BACKUP_NAME_RE = re.compile(r"^backup-(\d{8})-(\d{6})-([A-Za-z0-9]+)\.zip$")


def _anno_dir(root: Path) -> Path:
    return Path(root) / ".anno"


def _relative_to_anno(anno_dir: Path, path: Path) -> str:
    try:
        return path.relative_to(anno_dir).as_posix()
    except ValueError:
        return path.name


def _annotation_json_files(anno_dir: Path) -> list[Path]:
    files: list[Path] = []
    for name in ("templates.json", "series.json"):
        path = anno_dir / name
        try:
            if path.is_file():
                files.append(path)
        except OSError:
            continue
    for sub in ("frames", "repeats"):
        directory = anno_dir / sub
        try:
            if not directory.is_dir():
                continue
            children = sorted(directory.iterdir(), key=lambda item: item.name)
        except OSError:
            continue
        for path in children:
            try:
                if path.is_file() and path.suffix == ".json":
                    files.append(path)
            except OSError:
                continue
    return files


def _json_problem(path: Path) -> str | None:
    try:
        text = path.read_text(encoding="utf-8")
    except UnicodeDecodeError as exc:
        return f"文件不是有效的 UTF-8 文本：{exc}"
    except OSError as exc:
        return f"无法读取文件：{exc}"
    try:
        json.loads(text)
    except (json.JSONDecodeError, ValueError, RecursionError) as exc:
        return f"JSON 解析失败：{exc}"
    return None


def _quarantined_files(anno_dir: Path) -> list[Path]:
    results: list[Path] = []
    try:
        if not anno_dir.is_dir():
            return results
    except OSError:
        return results
    for dirpath, dirnames, filenames in os.walk(anno_dir, followlinks=False):
        dirnames[:] = sorted(name for name in dirnames if name != "backups")
        for filename in sorted(filenames):
            if ".corrupt-" not in filename:
                continue
            path = Path(dirpath) / filename
            try:
                if path.is_file():
                    results.append(path)
            except OSError:
                continue
    return results


def _backup_created_at(name: str, mtime: float) -> str:
    match = _BACKUP_NAME_RE.fullmatch(name)
    if match is not None:
        try:
            parsed = datetime.strptime(
                match.group(1) + match.group(2), "%Y%m%d%H%M%S"
            )
            return parsed.astimezone().isoformat(timespec="seconds")
        except ValueError:
            pass
    try:
        return datetime.fromtimestamp(mtime).astimezone().isoformat(
            timespec="seconds"
        )
    except (OSError, OverflowError, ValueError):
        return datetime.now().astimezone().isoformat(timespec="seconds")


def list_subject_backups(root: Path) -> list[dict[str, Any]]:
    """Return ``.anno/backups/*.zip`` metadata, newest first."""
    backups_dir = _anno_dir(root) / "backups"
    try:
        if not backups_dir.is_dir():
            return []
        children = list(backups_dir.iterdir())
    except OSError:
        return []
    rows: list[tuple[int, str, str, dict[str, Any]]] = []
    for path in children:
        try:
            if not path.is_file() or path.suffix.lower() != ".zip":
                continue
            stat = path.stat()
        except OSError:
            continue
        created_at = _backup_created_at(path.name, float(stat.st_mtime))
        info = {
            "name": path.name,
            "created_at": created_at,
            "size_bytes": int(stat.st_size),
        }
        rows.append((int(stat.st_mtime_ns), created_at, path.name, info))
    rows.sort(key=lambda item: (item[0], item[1], item[2]), reverse=True)
    return [item[3] for item in rows]


def subject_health(root: Path) -> dict[str, Any]:
    """Scan active annotation JSON files and quarantined leftovers read-only.

    The returned payload includes the health fields plus ``backups`` and
    ``last_backup`` so API handlers can build their status response directly.
    """
    anno_dir = _anno_dir(root)
    all_issues: list[dict[str, str]] = []
    for path in _annotation_json_files(anno_dir):
        problem = _json_problem(path)
        if problem is not None:
            all_issues.append(
                {
                    "kind": "invalid_json",
                    "path": _relative_to_anno(anno_dir, path),
                    "detail": problem,
                }
            )
    for path in _quarantined_files(anno_dir):
        all_issues.append(
            {
                "kind": "quarantined",
                "path": _relative_to_anno(anno_dir, path),
                "detail": "检测到损坏标注隔离文件（.corrupt-*）",
            }
        )
    issue_count = len(all_issues)
    issues = all_issues[:MAX_HEALTH_ISSUES]
    backups = list_subject_backups(root)
    return {
        "ok": issue_count == 0,
        "issue_count": issue_count,
        "issues": issues,
        "truncated": issue_count > len(issues),
        "backups": backups,
        "last_backup": backups[0]["name"] if backups else None,
    }


def _active_annotation_files(anno_dir: Path) -> list[tuple[str, Path]]:
    entries: list[tuple[str, Path]] = []
    for name in ("templates.json", "series.json"):
        path = anno_dir / name
        try:
            if path.is_file():
                entries.append((name, path))
        except OSError:
            continue
    for sub in ("frames", "repeats"):
        directory = anno_dir / sub
        try:
            if not directory.is_dir():
                continue
            children = sorted(directory.iterdir(), key=lambda item: item.name)
        except OSError:
            continue
        for path in children:
            try:
                if path.is_file() and path.suffix == ".json":
                    entries.append((f"{sub}/{path.name}", path))
            except OSError:
                continue
    return entries


def active_annotation_paths(root: Path) -> list[Path]:
    """Paths of active annotation files currently present for a subject."""
    return [
        path for _name, path in _active_annotation_files(_anno_dir(root))
    ]


def create_subject_backup(root: Path) -> dict[str, Any]:
    """Archive active annotation files into ``.anno/backups``."""
    root = Path(root)
    if not root.is_dir():
        raise ValueError(f"对象目录不存在：{root}")
    anno_dir = _anno_dir(root)
    backups_dir = anno_dir / "backups"
    backups_dir.mkdir(parents=True, exist_ok=True)
    now = datetime.now().astimezone()
    stamp = now.strftime("%Y%m%d-%H%M%S")
    while True:
        name = f"backup-{stamp}-{uuid.uuid4().hex[:6]}.zip"
        target = backups_dir / name
        if not target.exists():
            break
    files = _active_annotation_files(anno_dir)
    temp = backups_dir / f".{name}.{os.getpid()}.{uuid.uuid4().hex}.tmp"
    try:
        with zipfile.ZipFile(temp, "w", zipfile.ZIP_DEFLATED) as archive:
            for arcname, path in files:
                try:
                    data = path.read_bytes()
                except OSError as exc:
                    raise OSError(f"无法读取标注文件 {path}: {exc}") from exc
                archive.writestr(arcname, data)
        os.replace(temp, target)
    except BaseException:
        try:
            temp.unlink()
        except OSError:
            pass
        raise
    stat = target.stat()
    return {
        "name": name,
        "created_at": now.isoformat(timespec="seconds"),
        "size_bytes": int(stat.st_size),
        "files_count": len(files),
    }


def _validate_backup_name(name: Any) -> str:
    if not isinstance(name, str):
        raise ValueError("备份文件名必须是字符串")
    if (
        not name
        or name != name.strip()
        or "/" in name
        or "\\" in name
        or "\x00" in name
        or ":" in name
        or name in {".", ".."}
        or Path(name).name != name
        or any(ord(ch) < 32 for ch in name)
        or not name.lower().endswith(".zip")
    ):
        raise ValueError("无效的备份文件名")
    return name


def _resolve_backup_path(root: Path, name: Any) -> Path:
    clean_name = _validate_backup_name(name)
    backups_dir = _anno_dir(root) / "backups"
    target = backups_dir / clean_name
    try:
        resolved_dir = backups_dir.resolve()
        resolved_target = target.resolve()
    except OSError as exc:
        raise ValueError(f"无法解析备份路径：{exc}") from exc
    if resolved_target.parent != resolved_dir:
        raise ValueError("备份文件必须位于 .anno/backups 目录内")
    if not target.is_file():
        raise FileNotFoundError(f"备份不存在：{clean_name}")
    return target


def _safe_archive_json_name(name: str) -> bool:
    if not name.endswith(".json") or len(name) <= len(".json"):
        return False
    stem = name[: -len(".json")]
    if (
        not stem
        or stem in {".", ".."}
        or stem.startswith(".")
        or stem.endswith(".")
        or stem.endswith(" ")
        or ".." in name
    ):
        return False
    if any(
        ch in '<>:"|?*' or ord(ch) < 32
        for ch in name
    ):
        return False
    return True


def _validate_archive_entry(filename: str) -> list[str]:
    if (
        not isinstance(filename, str)
        or not filename
        or "\x00" in filename
        or "\\" in filename
        or filename.startswith("/")
        or ":" in filename
    ):
        raise ValueError(f"备份包含非法条目路径：{filename!r}")
    try:
        normalized = PurePosixPath(filename).as_posix()
    except ValueError as exc:
        raise ValueError(f"备份包含非法条目路径：{filename!r}") from exc
    if normalized != filename:
        raise ValueError(f"备份包含未规范化条目路径：{filename!r}")
    parts = filename.split("/")
    if any(part in {"", ".", ".."} for part in parts):
        raise ValueError(f"备份包含路径穿越条目：{filename!r}")
    if len(parts) == 1 and parts[0] in {"templates.json", "series.json"}:
        return parts
    if (
        len(parts) == 2
        and parts[0] in {"frames", "repeats"}
        and _safe_archive_json_name(parts[1])
    ):
        return parts
    raise ValueError(f"备份包含不支持的条目：{filename!r}")


def _read_backup_entries(backup_path: Path) -> dict[str, bytes]:
    entries: dict[str, bytes] = {}
    try:
        with zipfile.ZipFile(backup_path, "r") as archive:
            for info in archive.infolist():
                raw_name = info.filename
                if info.is_dir() or raw_name.endswith("/"):
                    raise ValueError(f"备份包含目录条目：{raw_name!r}")
                _validate_archive_entry(raw_name)
                if raw_name in entries:
                    raise ValueError(f"备份包含重复条目：{raw_name!r}")
                entries[raw_name] = archive.read(info)
    except ValueError:
        raise
    except Exception as exc:  # BadZipFile, zlib.error, encrypted entries, ...
        raise ValueError(f"备份压缩包已损坏或无法读取：{exc}") from exc
    return entries


def _load_backup_archive(root: Path, name: Any) -> tuple[Path, dict[str, bytes]]:
    backup_path = _resolve_backup_path(root, name)
    entries = _read_backup_entries(backup_path)
    return backup_path, entries


def backup_restore_paths(root: Path, name: Any) -> list[Path]:
    """Validated target paths a backup restore would write/delete."""
    _backup_path, entries = _load_backup_archive(root, name)
    anno_dir = _anno_dir(root)
    return [
        anno_dir.joinpath(*arcname.split("/"))
        for arcname in sorted(entries)
    ]


def _atomic_write_bytes(target: Path, data: bytes) -> None:
    target.parent.mkdir(parents=True, exist_ok=True)
    temp = target.parent / f".{target.name}.{os.getpid()}.{uuid.uuid4().hex}.tmp"
    try:
        temp.write_bytes(data)
        os.replace(temp, target)
    finally:
        try:
            temp.unlink()
        except FileNotFoundError:
            pass


def restore_subject_backup(
    root: Path, name: str, *, auto_backup: bool = True
) -> dict[str, Any]:
    """Restore a backup after validating every archive member strictly."""
    root = Path(root)
    if not root.is_dir():
        raise ValueError(f"对象目录不存在：{root}")
    _backup_path, entries = _load_backup_archive(root, name)
    safety_backup: str | None = None
    if auto_backup:
        safety_backup = create_subject_backup(root)["name"]
    anno_dir = _anno_dir(root)
    for _arcname, path in _active_annotation_files(anno_dir):
        try:
            path.unlink()
        except FileNotFoundError:
            pass
    restored_files = sorted(entries)
    for arcname in restored_files:
        target = anno_dir.joinpath(*arcname.split("/"))
        _atomic_write_bytes(target, entries[arcname])
    return {
        "restored_from": name,
        "restored_files": len(restored_files),
        "safety_backup": safety_backup,
        "files": restored_files,
    }
