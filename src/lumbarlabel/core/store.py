"""Subject scanning and on-disk persistence.

Layout created inside a subject folder:

    <subject>/.anno/templates.json
    <subject>/.anno/frames/<series>__<stem>.json
"""
from __future__ import annotations

import hashlib
import json
import os
from dataclasses import dataclass
from pathlib import Path
import re
import shutil
import tempfile
from typing import Any

from .models import FrameAnnotation, Template, frame_status as annotation_status
from .series import SeriesMeta

IMAGE_EXTS = {".jpg", ".jpeg", ".png", ".bmp", ".tif", ".tiff", ".webp"}


def natural_key(name: str):
    return [int(part) if part.isdigit() else part.lower() for part in re.split(r"(\d+)", name)]


def classify_series(name: str) -> str:
    low = name.lower()
    if any(k in low for k in ("high", "ref", "高", "参考")):
        return "high_dose"
    if any(k in low for k in ("low", "dyn", "低", "动态", "运动")):
        return "low_dose"
    if any(k in low for k in ("ct", "mri", "超声", "us_")):
        return "other"
    return "other"


@dataclass
class Series:
    name: str
    path: Path
    kind: str
    images: list[Path]

    @property
    def count(self) -> int:
        return len(self.images)

    @property
    def label(self) -> str:
        tag = {"high_dose": "高剂量", "low_dose": "低剂量", "other": "其他"}.get(self.kind, "其他")
        return f"{self.name}（{tag}，{self.count} 张）"


def scan_subject(root: Path) -> list[Series]:
    root = Path(root)
    if not root.is_dir():
        return []
    series: list[Series] = []
    for child in sorted(root.iterdir(), key=lambda p: natural_key(p.name)):
        if not child.is_dir() or child.name.startswith("."):
            continue
        images = sorted(
            (p for p in child.iterdir() if p.is_file() and p.suffix.lower() in IMAGE_EXTS),
            key=lambda p: natural_key(p.name),
        )
        if images:
            series.append(Series(name=child.name, path=child, kind=classify_series(child.name), images=images))
    root_images = sorted(
        (p for p in root.iterdir() if p.is_file() and p.suffix.lower() in IMAGE_EXTS),
        key=lambda p: natural_key(p.name),
    )
    if root_images:
        series.append(Series(name="images", path=root, kind="other", images=root_images))
    order = {"high_dose": 0, "low_dose": 1, "other": 2}
    series.sort(key=lambda s: (order.get(s.kind, 9), natural_key(s.name)))
    return series


class SubjectStore:
    """All annotation IO for one subject folder."""

    def __init__(self, root: Path):
        self.root = Path(root).resolve()
        self.fallback = False
        self.anno_dir = self._resolve_anno_dir()
        self.frames_dir = self.anno_dir / "frames"
        self.frames_dir.mkdir(parents=True, exist_ok=True)
        self.repeats_dir = self.anno_dir / "repeats"

    # -- storage location ---------------------------------------------------
    def _resolve_anno_dir(self) -> Path:
        candidate = self.root / ".anno"
        try:
            (candidate / "frames").mkdir(parents=True, exist_ok=True)
            probe = candidate / ".write_test"
            probe.write_text("ok", encoding="utf-8")
            probe.unlink()
            return candidate
        except OSError:
            self.fallback = True
            base = Path(os.environ.get("LOCALAPPDATA", tempfile.gettempdir())) / "lumbarlabel"
            digest = hashlib.sha1(str(self.root).encode("utf-8")).hexdigest()[:8]
            target = base / f"{self.root.name}-{digest}"
            (target / "frames").mkdir(parents=True, exist_ok=True)
            return target

    # -- helpers ------------------------------------------------------------
    def rel(self, path: Path) -> str:
        try:
            return path.resolve().relative_to(self.root).as_posix()
        except ValueError:
            return path.name

    def frame_path(self, image: Path) -> Path:
        series = image.parent.name if image.parent != self.root else "images"
        safe = re.sub(r'[<>:"/\\|?*]', "_", series)
        return self.frames_dir / f"{safe}__{image.stem}.json"

    def is_annotated(self, image: Path) -> bool:
        return self.frame_path(image).exists()

    def frame_status(self, image: Path) -> str:
        """none | partial | draft | confirmed."""
        if not self.frame_path(image).exists():
            return "none"
        frame = self.load_frame(image)
        return annotation_status(frame)

    # -- templates ----------------------------------------------------------
    @property
    def templates_path(self) -> Path:
        return self.anno_dir / "templates.json"

    def load_templates(self) -> dict[str, Template]:
        path = self.templates_path
        if not path.exists():
            return {}
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            return {}
        templates = {}
        for vertebra, payload in data.get("templates", {}).items():
            try:
                templates[str(vertebra)] = Template.from_dict(str(vertebra), payload)
            except (KeyError, TypeError, ValueError):
                continue
        return templates

    def load_template_variants(self) -> dict[str, list[Template]]:
        path = self.templates_path
        if not path.exists():
            return {}
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            return {}
        raw = data.get("template_variants", {})
        variants: dict[str, list[Template]] = {}
        for vertebra, items in raw.items():
            parsed = []
            for payload in items if isinstance(items, list) else []:
                try:
                    parsed.append(Template.from_dict(str(vertebra), payload))
                except (KeyError, TypeError, ValueError):
                    continue
            if parsed:
                variants[str(vertebra)] = parsed
        return variants

    def save_templates(
        self,
        templates: dict[str, Template],
        variants: dict[str, list[Template]] | None = None,
    ) -> None:
        if variants is None:
            variants = {key: [value] for key, value in templates.items()}
        payload = {
            "schema": "lumbarlabel/templates/2",
            "spec_version": "measure-v3",
            "subject": self.root.name,
            "anterior_sign": 1,
            "templates": {k: v.to_dict() for k, v in sorted(templates.items())},
            "template_variants": {
                k: [v.to_dict() for v in items]
                for k, items in sorted(variants.items())
                if items
            },
        }
        self._write_json(self.templates_path, payload)

    # -- series metadata / action branches ---------------------------------
    @property
    def series_meta_path(self) -> Path:
        return self.anno_dir / "series.json"

    def load_series_meta(self) -> dict[str, SeriesMeta]:
        path = self.series_meta_path
        if not path.exists():
            return {}
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            return {}
        result: dict[str, SeriesMeta] = {}
        for series, payload in data.get("series", {}).items():
            try:
                result[str(series)] = SeriesMeta.from_dict(str(series), payload)
            except (KeyError, TypeError, ValueError):
                continue
        return result

    def save_series_meta(self, metas: dict[str, SeriesMeta]) -> None:
        payload = {
            "schema": "lumbarlabel/series/1",
            "series": {name: meta.to_dict() for name, meta in sorted(metas.items())},
        }
        self._write_json(self.series_meta_path, payload)

    # -- frames -------------------------------------------------------------
    def load_frame(self, image: Path, width: int = 0, height: int = 0) -> FrameAnnotation:
        path = self.frame_path(image)
        if not path.exists():
            return FrameAnnotation(image=self.rel(image), width=int(width), height=int(height))
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
            frame = FrameAnnotation.from_dict(data)
        except (OSError, json.JSONDecodeError, KeyError, TypeError, ValueError):
            return FrameAnnotation(image=self.rel(image), width=int(width), height=int(height))
        if frame.width <= 0:
            frame.width = int(width)
        if frame.height <= 0:
            frame.height = int(height)
        return frame

    def save_frame(self, image: Path, frame: FrameAnnotation) -> None:
        frame.touch()
        if not frame.image:
            frame.image = self.rel(image)
        self._write_json(self.frame_path(image), frame.to_dict())

    def delete_frame(self, image: Path) -> None:
        path = self.frame_path(image)
        try:
            path.unlink()
        except FileNotFoundError:
            pass

    # -- blind repeats ------------------------------------------------------
    def _repeat_prefix(self, image: Path) -> str:
        series = image.parent.name if image.parent != self.root else "images"
        safe = re.sub(r'[<>:"/\\|?*]', "_", series)
        return f"{safe}__{image.stem}__"

    def repeat_path(self, image: Path, repeat_id: str) -> Path:
        safe_id = re.sub(r'[<>:"/\\|?*]', "_", str(repeat_id)).strip() or "R2"
        return self.repeats_dir / f"{self._repeat_prefix(image)}{safe_id}.json"

    def list_repeats(self, image: Path) -> list[str]:
        prefix = self._repeat_prefix(image)
        if not self.repeats_dir.exists():
            return []
        ids = []
        for path in self.repeats_dir.glob(f"{prefix}*.json"):
            ids.append(path.stem[len(prefix):])
        return sorted(ids, key=natural_key)

    def load_repeat(
        self, image: Path, repeat_id: str, width: int = 0, height: int = 0
    ) -> FrameAnnotation:
        path = self.repeat_path(image, repeat_id)
        if not path.exists():
            return FrameAnnotation(image=self.rel(image), width=int(width), height=int(height))
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
            frame = FrameAnnotation.from_dict(data)
        except (OSError, json.JSONDecodeError, KeyError, TypeError, ValueError):
            return FrameAnnotation(image=self.rel(image), width=int(width), height=int(height))
        if frame.width <= 0:
            frame.width = int(width)
        if frame.height <= 0:
            frame.height = int(height)
        return frame

    def save_repeat(self, image: Path, repeat_id: str, frame: FrameAnnotation) -> None:
        frame.touch()
        if not frame.image:
            frame.image = self.rel(image)
        self._write_json(self.repeat_path(image, repeat_id), frame.to_dict())

    def delete_repeat(self, image: Path, repeat_id: str) -> None:
        try:
            self.repeat_path(image, repeat_id).unlink()
        except FileNotFoundError:
            pass

    # -- json ---------------------------------------------------------------
    def _write_json(self, path: Path, data: dict[str, Any]) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        tmp = path.with_name(path.name + ".tmp")
        with open(tmp, "w", encoding="utf-8") as handle:
            json.dump(data, handle, ensure_ascii=False, indent=2)
            handle.flush()
            os.fsync(handle.fileno())
        if path.exists():
            try:
                shutil.copyfile(path, path.with_name(path.name + ".bak"))
            except OSError:
                pass
        os.replace(tmp, path)
