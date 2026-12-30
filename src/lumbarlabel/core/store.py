"""Subject scanning and on-disk persistence.

Layout created inside a subject folder:

    <subject>/.anno/templates.json
    <subject>/.anno/frames/<series>__<stem>.json
"""
from __future__ import annotations

from contextlib import contextmanager
import json
import os
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path
import re
import shutil
import time
from typing import Any
import uuid

from .models import FrameAnnotation, Template, frame_status as annotation_status
from .series import SeriesMeta

IMAGE_EXTS = {".jpg", ".jpeg", ".png", ".bmp", ".tif", ".tiff", ".webp"}

REPEAT_ID_PATTERN = re.compile(r"[A-Za-z0-9._-]{1,64}")


def normalize_repeat_id(value: Any, *, label: str = "repeat") -> str | None:
    """Validate and normalize a blind-repeat identifier.

    IDs are used as literal file-name suffixes, so only a compact ASCII-safe
    alphabet is accepted.  Rejecting path/glob metacharacters avoids filename
    cleaning collisions and glob-injection surprises in repeat listing.
    """
    if value is None:
        return None
    if not isinstance(value, str):
        raise ValueError(f"{label} must be a string")
    text = value.strip()
    if not text:
        return None
    if not REPEAT_ID_PATTERN.fullmatch(text):
        raise ValueError(
            f"invalid {label}: {text!r}; allowed characters are [A-Za-z0-9._-] "
            "with length 1..64"
        )
    return text


@contextmanager
def file_lock(path: Path, timeout: float = 5.0):
    """Cross-process advisory lock on ``<path>.lock``."""
    lock_path = Path(path).with_name(Path(path).name + ".lock")
    lock_path.parent.mkdir(parents=True, exist_ok=True)
    handle = open(lock_path, "a+b")
    acquired = False
    try:
        if os.name == "nt":
            import msvcrt

            handle.seek(0, os.SEEK_END)
            if handle.tell() == 0:
                handle.write(b"0")
                handle.flush()
            start = time.monotonic()
            while True:
                try:
                    handle.seek(0)
                    msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
                    acquired = True
                    break
                except OSError:
                    if time.monotonic() - start > timeout:
                        raise OSError(
                            f"timeout waiting for annotation lock: {lock_path}"
                        )
                    time.sleep(0.01)
        else:
            import fcntl

            start = time.monotonic()
            while True:
                try:
                    fcntl.flock(
                        handle.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB
                    )
                    acquired = True
                    break
                except OSError:
                    if time.monotonic() - start > timeout:
                        raise OSError(
                            f"timeout waiting for annotation lock: {lock_path}"
                        )
                    time.sleep(0.01)
        yield
    finally:
        if acquired:
            try:
                if os.name == "nt":
                    import msvcrt

                    handle.seek(0)
                    msvcrt.locking(handle.fileno(), msvcrt.LK_UNLCK, 1)
                else:
                    import fcntl

                    fcntl.flock(handle.fileno(), fcntl.LOCK_UN)
            except OSError:
                pass
        handle.close()


def natural_key(name: str):
    return [int(part) if part.isdigit() else part.lower() for part in re.split(r"(\d+)", name)]


def _ascii_keyword_match(tokens: list[str], keywords: tuple[str, ...]) -> bool:
    """Match ASCII keywords on token boundaries (short tokens must be exact).

    Longer keywords also match a token prefix (e.g. ``lowref``/``reference``);
    two-letter codes such as ``hd``/``ld``/``ct`` only match a standalone token
    (or one followed by digits, e.g. ``hd2``) so ordinary words do not trip
    classification accidentally.
    """
    for keyword in keywords:
        if len(keyword) <= 2:
            for token in tokens:
                if token == keyword or (
                    token.startswith(keyword) and token[len(keyword):].isdigit()
                ):
                    return True
        else:
            for token in tokens:
                if token == keyword or token.startswith(keyword):
                    return True
    return False


def classify_series(name: str) -> str:
    """Classify a series folder name into high_dose / low_dose / other.

    Low-dose markers are checked first intentionally: explicit low-dose names
    often contain reference markers (e.g. ``low_ref``), and the stable priority
    keeps them from being promoted to high_dose by the ``ref`` keyword.
    """
    low = name.lower()
    tokens = re.findall(r"[a-z0-9]+", low)
    if any(k in low for k in ("低", "动态", "运动")) or _ascii_keyword_match(
        tokens, ("low", "dyn", "ld")
    ):
        return "low_dose"
    if any(k in low for k in ("高", "参考")) or _ascii_keyword_match(
        tokens, ("high", "ref", "hd")
    ):
        return "high_dose"
    if any(k in low for k in ("超声",)) or _ascii_keyword_match(
        tokens, ("ct", "mri", "us")
    ):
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


def remove_annotation_file(path: Path) -> None:
    """Delete an annotation JSON together with its .bak/.lock sidecars.

    Sidecar cleanup is best-effort so a concurrently held lock or stale
    backup never prevents removing the primary annotation file.  Only the
    exact companion paths are touched; similarly prefixed files are kept.
    """
    path = Path(path)
    try:
        path.unlink()
    except FileNotFoundError:
        pass
    for sidecar in (
        path.with_name(path.name + ".bak"),
        path.with_name(path.name + ".lock"),
    ):
        try:
            sidecar.unlink()
        except OSError:
            pass


class SubjectStore:
    """All annotation IO for one subject folder."""

    def __init__(self, root: Path):
        self.root = Path(root).resolve()
        self.fallback = False
        self.load_errors: list[str] = []
        self._corrupt_paths: set[Path] = set()
        # Paths are computed lazily: constructing a store must never create
        # directories or probe-write inside the subject folder.
        self.anno_dir = self.root / ".anno"
        if self.anno_dir.exists() and not self.anno_dir.is_dir():
            # Keep the explicit failure for a broken annotation location, but
            # do not create or modify anything here.
            raise OSError(
                f"无法在对象目录创建标注目录 {self.anno_dir}: "
                "存在同名文件而不是目录"
            )
        self.frames_dir = self.anno_dir / "frames"
        self.repeats_dir = self.anno_dir / "repeats"
        self._collision_cache: dict[Path, set[str]] = {}

    # -- storage location ---------------------------------------------------
    def rel(self, path: Path) -> str:
        try:
            return path.resolve().relative_to(self.root).as_posix()
        except ValueError:
            return path.name

    @staticmethod
    def _safe_component(value: str) -> str:
        return re.sub(r'[<>:"/\\|?*]', "_", value)

    def _series_name(self, image: Path) -> str:
        return image.parent.name if image.parent != self.root else "images"

    def _colliding_stems(self, directory: Path) -> set[str]:
        cached = self._collision_cache.get(directory)
        if cached is not None:
            return cached
        counts: dict[str, int] = {}
        try:
            if not directory.is_dir():
                return set()
            for child in directory.iterdir():
                try:
                    if not child.is_file():
                        continue
                except OSError:
                    continue
                if child.suffix.lower() not in IMAGE_EXTS:
                    continue
                stem_key = child.stem.casefold()
                counts[stem_key] = counts.get(stem_key, 0) + 1
        except OSError:
            return set()
        colliding = {stem for stem, count in counts.items() if count > 1}
        self._collision_cache[directory] = colliding
        return colliding

    def _has_stem_collision(self, image: Path) -> bool:
        return image.stem.casefold() in self._colliding_stems(image.parent)

    def _annotation_base(self, image: Path) -> str:
        safe_series = self._safe_component(self._series_name(image))
        if self._has_stem_collision(image):
            safe_file = self._safe_component(image.name)
            return f"{safe_series}__{safe_file}"
        return f"{safe_series}__{image.stem}"

    def frame_path(self, image: Path) -> Path:
        return self.frames_dir / f"{self._annotation_base(image)}.json"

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

    def _note_load_error(self, path: Path, message: str) -> None:
        self.load_errors.append(f"{path}: {message}")

    def _mark_corrupt(self, path: Path, reason: str) -> None:
        """Record an unreadable/corrupt file without modifying it on read."""
        self._note_load_error(path, reason)
        self._corrupt_paths.add(path)

    def _load_json_file(self, path: Path) -> tuple[bool, Any]:
        if not path.exists():
            return False, None
        try:
            text = path.read_text(encoding="utf-8")
        except UnicodeDecodeError as exc:
            self._mark_corrupt(path, f"invalid text encoding: {exc}")
            return False, None
        except OSError as exc:
            self._mark_corrupt(path, f"cannot read JSON: {exc}")
            return False, None
        try:
            return True, json.loads(text)
        except json.JSONDecodeError as exc:
            self._mark_corrupt(path, f"invalid JSON: {exc}")
            return False, None

    def load_templates(self) -> dict[str, Template]:
        path = self.templates_path
        ok, data = self._load_json_file(path)
        if not ok:
            return {}
        if not isinstance(data, dict):
            self._mark_corrupt(path, "invalid structure: root is not an object")
            return {}
        raw = data.get("templates", {})
        if not isinstance(raw, dict):
            self._mark_corrupt(path, "invalid structure: templates is not an object")
            return {}
        templates = {}
        for vertebra, payload in raw.items():
            try:
                templates[str(vertebra)] = Template.from_dict(str(vertebra), payload)
            except (KeyError, TypeError, ValueError, AttributeError, IndexError) as exc:
                self._note_load_error(path, f"invalid template {vertebra!r}: {exc}")
                continue
        return templates

    def load_template_variants(self) -> dict[str, list[Template]]:
        path = self.templates_path
        ok, data = self._load_json_file(path)
        if not ok:
            return {}
        if not isinstance(data, dict):
            self._mark_corrupt(path, "invalid structure: root is not an object")
            return {}
        raw = data.get("template_variants", {})
        if not isinstance(raw, dict):
            self._mark_corrupt(path, "invalid structure: template_variants is not an object")
            return {}
        variants: dict[str, list[Template]] = {}
        for vertebra, items in raw.items():
            if not isinstance(items, list):
                self._note_load_error(
                    path, f"invalid template_variants entry {vertebra!r}: expected list"
                )
                continue
            parsed = []
            for payload in items:
                try:
                    parsed.append(Template.from_dict(str(vertebra), payload))
                except (KeyError, TypeError, ValueError, AttributeError, IndexError) as exc:
                    self._note_load_error(
                        path, f"invalid template variant {vertebra!r}: {exc}"
                    )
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
        ok, data = self._load_json_file(path)
        if not ok:
            return {}
        if not isinstance(data, dict):
            self._mark_corrupt(path, "invalid structure: root is not an object")
            return {}
        raw = data.get("series", {})
        if not isinstance(raw, dict):
            self._mark_corrupt(path, "invalid structure: series is not an object")
            return {}
        result: dict[str, SeriesMeta] = {}
        for series, payload in raw.items():
            try:
                result[str(series)] = SeriesMeta.from_dict(str(series), payload)
            except (KeyError, TypeError, ValueError, AttributeError, IndexError) as exc:
                self._note_load_error(path, f"invalid series meta {series!r}: {exc}")
                continue
        return result

    def save_series_meta(self, metas: dict[str, SeriesMeta]) -> None:
        payload = {
            "schema": "lumbarlabel/series/1",
            "series": {name: meta.to_dict() for name, meta in sorted(metas.items())},
        }
        self._write_json(self.series_meta_path, payload)

    # -- frames -------------------------------------------------------------
    def _load_frame_file(
        self, path: Path, image: Path, width: int, height: int
    ) -> FrameAnnotation:
        if not path.exists():
            return FrameAnnotation(image=self.rel(image), width=int(width), height=int(height))
        ok, data = self._load_json_file(path)
        if not ok:
            return FrameAnnotation(image=self.rel(image), width=int(width), height=int(height))
        if not isinstance(data, dict):
            self._mark_corrupt(path, "invalid structure: root is not an object")
            return FrameAnnotation(image=self.rel(image), width=int(width), height=int(height))
        try:
            frame = FrameAnnotation.from_dict(data)
        except (KeyError, TypeError, ValueError, AttributeError, IndexError) as exc:
            self._mark_corrupt(path, f"invalid frame structure: {exc}")
            return FrameAnnotation(image=self.rel(image), width=int(width), height=int(height))
        if frame.width <= 0:
            frame.width = int(width)
        if frame.height <= 0:
            frame.height = int(height)
        return frame

    def load_frame(self, image: Path, width: int = 0, height: int = 0) -> FrameAnnotation:
        return self._load_frame_file(self.frame_path(image), image, width, height)

    def save_frame(
        self, image: Path, frame: FrameAnnotation, *, locked: bool = False
    ) -> None:
        frame.touch()
        if not frame.image:
            frame.image = self.rel(image)
        self._write_json(
            self.frame_path(image), frame.to_dict(), locked=locked
        )

    def delete_frame(self, image: Path) -> None:
        path = self.frame_path(image)
        try:
            path.unlink()
        except FileNotFoundError:
            pass

    # -- blind repeats ------------------------------------------------------
    def _repeat_prefix(self, image: Path) -> str:
        return f"{self._annotation_base(image)}__"

    def repeat_path(self, image: Path, repeat_id: str) -> Path:
        normalized = normalize_repeat_id(repeat_id)
        if normalized is None:
            raise ValueError("repeat id must not be empty")
        return self.repeats_dir / f"{self._repeat_prefix(image)}{normalized}.json"

    def list_repeats(self, image: Path) -> list[str]:
        prefix = self._repeat_prefix(image)
        if not self.repeats_dir.exists():
            return []
        ids = []
        for path in self.repeats_dir.iterdir():
            if not path.is_file() or path.suffix != ".json":
                continue
            name = path.name
            if len(name) > len(prefix) + len(".json") and name.startswith(prefix):
                repeat_id = name[len(prefix):-len(".json")]
                if REPEAT_ID_PATTERN.fullmatch(repeat_id):
                    ids.append(repeat_id)
        return sorted(ids, key=natural_key)

    def list_subject_repeats(self) -> list[str]:
        """All blind-repeat ids present on any frame of this subject."""
        if not self.repeats_dir.exists():
            return []
        prefixes = [
            self._repeat_prefix(image)
            for series in scan_subject(self.root)
            for image in series.images
        ]
        if not prefixes:
            return []
        names = [
            path.name
            for path in self.repeats_dir.iterdir()
            if path.is_file() and path.suffix == ".json"
        ]
        ids: set[str] = set()
        for name in names:
            for prefix in prefixes:
                if (
                    len(name) > len(prefix) + len(".json")
                    and name.startswith(prefix)
                    and name.endswith(".json")
                ):
                    repeat_id = name[len(prefix) : -len(".json")]
                    if REPEAT_ID_PATTERN.fullmatch(repeat_id):
                        ids.add(repeat_id)
                    break
        return sorted(ids, key=natural_key)

    def load_repeat(
        self, image: Path, repeat_id: str, width: int = 0, height: int = 0
    ) -> FrameAnnotation:
        return self._load_frame_file(
            self.repeat_path(image, repeat_id), image, width, height
        )

    def save_repeat(
        self,
        image: Path,
        repeat_id: str,
        frame: FrameAnnotation,
        *,
        locked: bool = False,
    ) -> None:
        frame.touch()
        if not frame.image:
            frame.image = self.rel(image)
        self._write_json(
            self.repeat_path(image, repeat_id), frame.to_dict(), locked=locked
        )

    def delete_repeat(self, image: Path, repeat_id: str) -> None:
        remove_annotation_file(self.repeat_path(image, repeat_id))

    # -- json ---------------------------------------------------------------
    @staticmethod
    def file_signature(path: Path) -> tuple[int, int] | None:
        try:
            stat = path.stat()
        except OSError:
            return None
        return int(stat.st_mtime_ns), int(stat.st_size)

    @contextmanager
    def _file_lock(self, path: Path, timeout: float = 5.0):
        with file_lock(path, timeout=timeout):
            yield

    def _write_json(
        self, path: Path, data: dict[str, Any], *, locked: bool = False
    ) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        if locked:
            self._write_json_locked(path, data)
            return
        with self._file_lock(path):
            self._write_json_locked(path, data)

    def _preserve_corrupt_copy(self, path: Path) -> None:
        stamp = datetime.now().strftime("%Y%m%d-%H%M%S-%f")
        target = path.with_name(f"{path.name}.corrupt-{stamp}")
        counter = 1
        while target.exists():
            target = path.with_name(f"{path.name}.corrupt-{stamp}-{counter}")
            counter += 1
        try:
            shutil.copyfile(path, target)
        except OSError:
            pass

    def _write_json_locked(self, path: Path, data: dict[str, Any]) -> None:
        tmp = path.with_name(f"{path.name}.{os.getpid()}.{uuid.uuid4().hex}.tmp")
        try:
            with open(tmp, "w", encoding="utf-8") as handle:
                json.dump(data, handle, ensure_ascii=False, indent=2)
                handle.flush()
                os.fsync(handle.fileno())
        except BaseException:
            try:
                tmp.unlink()
            except OSError:
                pass
            raise
        if path.exists():
            if path in self._corrupt_paths:
                # Preserve unreadable content next to the file, but do not
                # rotate it into the normal .bak slot.
                self._preserve_corrupt_copy(path)
            else:
                try:
                    shutil.copyfile(path, path.with_name(path.name + ".bak"))
                except OSError:
                    pass
        os.replace(tmp, path)
        self._corrupt_paths.discard(path)
