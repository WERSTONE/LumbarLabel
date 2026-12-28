"""Session state: subject, templates and the currently open frame."""
from __future__ import annotations

from pathlib import Path

from .models import FrameAnnotation, Measurement, MissingRecord, Template
from .series import SeriesMeta
from .store import SubjectStore


class Session:
    def __init__(self, root: Path):
        self.root = Path(root).resolve()
        self.store = SubjectStore(self.root)
        self.templates: dict[str, Template] = self.store.load_templates()
        self.template_variants: dict[str, list[Template]] = self.store.load_template_variants()
        self.series_meta: dict[str, SeriesMeta] = self.store.load_series_meta()
        for vertebra, template in self.templates.items():
            variants = self.template_variants.setdefault(vertebra, [])
            if not any(item.source_image == template.source_image for item in variants):
                variants.append(template)
        self.image_path: Path | None = None
        self.frame = FrameAnnotation(image="", width=0, height=0)
        self.active_repeat: str | None = None
        self._frame_signature: tuple[int, int] | None = None

    # -- subject ------------------------------------------------------------
    @property
    def subject_name(self) -> str:
        return self.root.name

    @property
    def storage_dir(self) -> Path:
        return self.store.anno_dir

    def series_meta_for(self, series: str) -> SeriesMeta:
        if series not in self.series_meta:
            self.series_meta[series] = SeriesMeta(series=series)
        return self.series_meta[series]

    def save_series_meta(self, meta: SeriesMeta) -> None:
        had_previous = meta.series in self.series_meta
        previous = self.series_meta.get(meta.series)
        try:
            self.series_meta[meta.series] = meta
            self.store.save_series_meta(self.series_meta)
        except Exception:
            if had_previous:
                self.series_meta[meta.series] = previous
            else:
                self.series_meta.pop(meta.series, None)
            raise

    # -- frame --------------------------------------------------------------
    def open_image(self, path: Path, width: int, height: int) -> FrameAnnotation:
        self.image_path = Path(path)
        self.active_repeat = None
        self.frame = self.store.load_frame(self.image_path, width, height)
        self._frame_signature = self.store.file_signature(
            self.store.frame_path(self.image_path)
        )
        return self.frame

    def open_repeat(
        self, path: Path, repeat_id: str, width: int, height: int
    ) -> FrameAnnotation:
        self.image_path = Path(path)
        self.active_repeat = repeat_id
        self.frame = self.store.load_repeat(self.image_path, repeat_id, width, height)
        self._frame_signature = self.store.file_signature(
            self.store.repeat_path(self.image_path, repeat_id)
        )
        return self.frame

    def repeat_ids(self) -> list[str]:
        if self.image_path is None:
            return []
        return self.store.list_repeats(self.image_path)

    def _snapshot_frame(self) -> tuple[dict, dict, str, str]:
        return (
            dict(self.frame.vertebrae),
            dict(self.frame.missing),
            self.frame.updated_at,
            self.frame.image,
        )

    def _restore_frame(self, snapshot: tuple[dict, dict, str, str]) -> None:
        vertebrae, missing, updated_at, image = snapshot
        self.frame.vertebrae.clear()
        self.frame.vertebrae.update(vertebrae)
        self.frame.missing.clear()
        self.frame.missing.update(missing)
        self.frame.updated_at = updated_at
        self.frame.image = image

    def _current_frame_path(self) -> Path | None:
        if self.image_path is None:
            return None
        if self.active_repeat is not None:
            return self.store.repeat_path(self.image_path, self.active_repeat)
        return self.store.frame_path(self.image_path)

    def save_frame(self) -> None:
        if self.image_path is None:
            return
        snapshot = (self.frame.updated_at, self.frame.image)
        empty = not self.frame.vertebrae and not self.frame.missing
        path = self._current_frame_path()
        assert path is not None
        if self.store.file_signature(path) != self._frame_signature:
            raise OSError("标注文件已被外部修改；请重新载入当前帧（F5）后再保存")
        try:
            if self.active_repeat is not None:
                if empty:
                    self.store.delete_repeat(self.image_path, self.active_repeat)
                else:
                    self.store.save_repeat(self.image_path, self.active_repeat, self.frame)
            elif empty:
                self.store.delete_frame(self.image_path)
            else:
                self.store.save_frame(self.image_path, self.frame)
            self._frame_signature = self.store.file_signature(path)
        except Exception:
            self.frame.updated_at, self.frame.image = snapshot
            raise

    def add_measurement(self, measurement: Measurement) -> None:
        snapshot = self._snapshot_frame()
        try:
            self.frame.missing.pop(measurement.vertebra, None)
            self.frame.vertebrae[measurement.vertebra] = measurement
            self.save_frame()
        except Exception:
            self._restore_frame(snapshot)
            raise

    def remove_measurement(self, vertebra: str) -> None:
        if vertebra not in self.frame.vertebrae:
            return
        snapshot = self._snapshot_frame()
        try:
            del self.frame.vertebrae[vertebra]
            self.save_frame()
        except Exception:
            self._restore_frame(snapshot)
            raise

    def mark_missing(self, record: MissingRecord) -> None:
        snapshot = self._snapshot_frame()
        try:
            self.frame.vertebrae.pop(record.vertebra, None)
            self.frame.missing[record.vertebra] = record
            self.save_frame()
        except Exception:
            self._restore_frame(snapshot)
            raise

    def clear_missing(self, vertebra: str) -> None:
        if vertebra not in self.frame.missing:
            return
        snapshot = self._snapshot_frame()
        try:
            del self.frame.missing[vertebra]
            self.save_frame()
        except Exception:
            self._restore_frame(snapshot)
            raise

    def measurement(self, vertebra: str) -> Measurement | None:
        return self.frame.vertebrae.get(vertebra)

    def missing_record(self, vertebra: str) -> MissingRecord | None:
        return self.frame.missing.get(vertebra)

    # -- templates ----------------------------------------------------------
    def template(self, vertebra: str) -> Template | None:
        return self.templates.get(vertebra)

    def template_variants_for(self, vertebra: str) -> list[Template]:
        return list(self.template_variants.get(vertebra, []))

    def select_template(
        self, vertebra: str, source_image: str, version: int | None = None
    ) -> bool:
        for template in self.template_variants.get(vertebra, []):
            if template.source_image == source_image and (
                version is None or int(template.version) == int(version)
            ):
                had_previous = vertebra in self.templates
                previous = self.templates.get(vertebra)
                try:
                    self.templates[vertebra] = template
                    self._persist_templates()
                except Exception:
                    if had_previous:
                        self.templates[vertebra] = previous
                    else:
                        self.templates.pop(vertebra, None)
                    raise
                return True
        return False

    def save_template(self, template: Template) -> Template:
        vertebra = template.vertebra
        variants_existed = vertebra in self.template_variants
        variants_before = list(self.template_variants.get(vertebra, []))
        template_existed = vertebra in self.templates
        template_before = self.templates.get(vertebra)
        version_before = template.version
        try:
            variants = self.template_variants.setdefault(vertebra, [])
            existing_index = next(
                (
                    index
                    for index, item in enumerate(variants)
                    if item.source_image == template.source_image
                ),
                None,
            )
            template.version = max((item.version for item in variants), default=0) + 1
            if existing_index is not None:
                variants[existing_index] = template
            else:
                variants.append(template)
            self.templates[vertebra] = template
            self._persist_templates()
        except Exception:
            template.version = version_before
            if variants_existed:
                self.template_variants[vertebra] = variants_before
            else:
                self.template_variants.pop(vertebra, None)
            if template_existed:
                self.templates[vertebra] = template_before
            else:
                self.templates.pop(vertebra, None)
            raise
        return template

    def delete_template(self, vertebra: str, source_image: str | None = None) -> None:
        variants_existed = vertebra in self.template_variants
        variants_before = list(self.template_variants.get(vertebra, []))
        template_existed = vertebra in self.templates
        template_before = self.templates.get(vertebra)
        try:
            variants = self.template_variants.get(vertebra, [])
            active = self.templates.get(vertebra)
            target_source = source_image or (
                active.source_image if active is not None else None
            )
            remaining = (
                [item for item in variants if item.source_image != target_source]
                if target_source is not None
                else []
            )
            if remaining:
                self.template_variants[vertebra] = remaining
                self.templates[vertebra] = max(remaining, key=lambda item: item.version)
            else:
                self.template_variants.pop(vertebra, None)
                self.templates.pop(vertebra, None)
            self._persist_templates()
        except Exception:
            if variants_existed:
                self.template_variants[vertebra] = variants_before
            else:
                self.template_variants.pop(vertebra, None)
            if template_existed:
                self.templates[vertebra] = template_before
            else:
                self.templates.pop(vertebra, None)
            raise

    def _persist_templates(self) -> None:
        self.store.save_templates(self.templates, self.template_variants)
