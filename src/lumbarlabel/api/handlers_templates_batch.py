"""Template editing plus batch-apply and carry-forward endpoints."""
from __future__ import annotations

from contextlib import ExitStack
from pathlib import Path
from typing import Any

from ..core import geometry, mcp_ops
from ..core.models import (
    FrameAnnotation,
    Measurement,
    Template,
    Transform,
    VERTEBRAE,
    frame_status,
)
from ..core.session import Session
from ..core.store import file_lock
from .common import (
    ApiError,
    _body_bool,
    _body_required_int,
    _body_required_str,
    _parse_arc_indices,
    _parse_contour,
    _parse_repeat,
    _require_vertebra,
)
from .frame_store import (
    _frame_detail,
    _load_frame_session,
    _repeat_payload_fields,
    _save_frame_transactionally,
    _template_summary_payload,
    _templates_payload,
)
from .history import (
    _capture_history_files,
    _frame_history_paths,
    _record_history,
)

def _save_template_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    points = _parse_contour(body.get("contour"))
    indices = _parse_arc_indices(body.get("arc_indices"), len(points))
    long_arc = _body_bool(body, "long_arc", default=False)
    sign_raw = body.get("sign")

    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        entry = mcp_ops._resolve_series(root, series)
        image_path = mcp_ops._resolve_frame(entry, frame)
        session = Session(root)
        existing = session.template(vertebra)
        default_sign = (
            int(existing.endplate.sign) if existing is not None else 1
        )
        sign = mcp_ops._normalize_sign(
            sign_raw, default_sign, context="template"
        )
        try:
            ordered = geometry.arc_indices(
                points, indices[0], indices[1], long=long_arc
            )
        except ValueError as exc:
            raise ApiError(
                400, f"invalid endplate arc: {exc}", str(exc)
            ) from exc
        if len(ordered) < 2:
            raise ApiError(
                400,
                "endplate arc is too short",
                f"resolved arc indices: {ordered}",
            )
        source_image = session.store.rel(image_path)
        try:
            template = Template.build(
                vertebra,
                points,
                ordered,
                source_image=source_image,
                sign=sign,
            )
        except (ValueError, TypeError) as exc:
            raise ApiError(
                400, f"failed to build template: {exc}", str(exc)
            ) from exc
        history_before = _capture_history_files([session.store.templates_path])
        saved = session.save_template(template)
        _record_history(state, root, f"保存 {vertebra} 模板", history_before)
        summary = _template_summary_payload(saved, active=True)
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "vertebra": vertebra,
            "template": summary,
            "templates": _templates_payload(session),
        }


def _delete_template_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    vertebra = _require_vertebra(body)
    source_image = _body_required_str(body, "source_image")

    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        session = Session(root)
        variants = session.template_variants_for(vertebra)
        if not variants and session.template(vertebra) is not None:
            variants = [session.template(vertebra)]
        match = next(
            (item for item in variants if item.source_image == source_image),
            None,
        )
        if match is None:
            key = mcp_ops._norm_source(source_image)
            candidates = [
                item
                for item in variants
                if mcp_ops._norm_source(item.source_image) == key
            ]
            if not candidates:
                candidates = [
                    item
                    for item in variants
                    if mcp_ops._template_matches_source(item, key)
                ]
            if len(candidates) == 1:
                match = candidates[0]
            elif len(candidates) > 1:
                raise ApiError(
                    400,
                    f"{vertebra}: ambiguous template source",
                    f"matches: {[item.source_image for item in candidates]}",
                )
        if match is None:
            available = [
                {
                    "version": int(item.version),
                    "source_image": item.source_image,
                }
                for item in variants
            ]
            raise ApiError(
                404,
                f"{vertebra}: template variant not found",
                f"source_image={source_image!r}; available={available}",
            )
        history_before = _capture_history_files([session.store.templates_path])
        session.delete_template(vertebra, match.source_image)
        _record_history(
            state, root, f"删除 {vertebra} 模板", history_before
        )
        return {
            "ok": True,
            "subject": root.name,
            "vertebra": vertebra,
            "deleted": match.source_image,
            "templates": _templates_payload(session),
        }


def _batch_apply_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    count = _body_required_int(body, "count")
    if count <= 0:
        raise ApiError(
            400, "field 'count' must be > 0", f"got {count}"
        )
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    all_templates = _body_bool(body, "all_templates", default=False)

    with state.mutation_lock:
        root, entry, image_path, session, annotation, (width, height) = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        if all_templates:
            levels = [
                level
                for level in VERTEBRAE
                if session.template(level) is not None
            ]
            if not levels:
                raise ApiError(
                    400,
                    "no active templates available",
                    "create at least one template before batch applying",
                )
        else:
            if session.template(vertebra) is None:
                raise ApiError(
                    400,
                    f"{vertebra} has no active template",
                    "create or select a template first",
                )
            levels = [vertebra]
        current_index = entry.images.index(image_path)
        target_images = entry.images[
            current_index + 1 : current_index + 1 + count
        ]
        history_paths: list[Path] = []
        for image in target_images:
            history_paths.extend(
                _frame_history_paths(session, image, repeat)
            )
        target_paths = [
            (
                session.store.repeat_path(image, repeat)
                if repeat is not None
                else session.store.frame_path(image)
            )
            for image in target_images
        ]
        with ExitStack() as locks:
            for path in target_paths:
                locks.enter_context(file_lock(path))
            history_before = _capture_history_files(history_paths)
            def load_target_frame(
                image: Path,
            ) -> FrameAnnotation:
                if repeat is not None:
                    target = session.store.load_repeat(
                        image, repeat, width, height
                    )
                else:
                    target = session.store.load_frame(image, width, height)
                if target.width <= 0:
                    target.width = width
                if target.height <= 0:
                    target.height = height
                return target

            total_created = 0
            total_skipped = 0
            total_failed = 0
            all_anchors: list[str] = []
            by_vertebra: dict[str, dict[str, Any]] = {}

            for level in levels:
                template = session.template(level)
                assert template is not None
                seed: Transform | None = None
                current_measurement = annotation.vertebrae.get(level)
                if (
                    current_measurement is not None
                    and current_measurement.transform is not None
                ):
                    seed = Transform.from_dict(
                        current_measurement.transform.to_dict()
                    )
                elif current_index > 0:
                    previous_image = entry.images[current_index - 1]
                    previous_frame = load_target_frame(previous_image)
                    previous_measurement = previous_frame.vertebrae.get(level)
                    if (
                        previous_measurement is not None
                        and previous_measurement.transform is not None
                    ):
                        seed = Transform.from_dict(
                            previous_measurement.transform.to_dict()
                        )
                if seed is None:
                    seed = Transform(
                        cx=float(width) * 0.5,
                        cy=float(height) * 0.5,
                        lam=1.0,
                        phi_deg=0.0,
                    )

                target_frames: list[tuple[Path, FrameAnnotation]] = []
                for image in target_images:
                    target_frames.append((image, load_target_frame(image)))

                created = 0
                skipped = 0
                failed = 0
                anchor_names: list[str] = []
                pending: list[tuple[int, Path, FrameAnnotation]] = []
                aborted = False
                seed_pos = -1

                def write_draft(
                    image: Path, target: FrameAnnotation, placement: Transform
                ) -> bool:
                    nonlocal created, failed
                    measurement = Measurement.from_template(template, placement)
                    measurement.review_state = "draft"
                    target.vertebrae[level] = measurement
                    try:
                        if repeat is not None:
                            session.store.save_repeat(image, repeat, target, locked=True)
                        else:
                            session.store.save_frame(image, target, locked=True)
                    except OSError:
                        failed += 1
                        return False
                    created += 1
                    return True

                for target_index, (image, target) in enumerate(target_frames):
                    existing = target.vertebrae.get(level)
                    if existing is not None or level in target.missing:
                        skipped += 1
                        if (
                            existing is not None
                            and existing.review_state == "confirmed"
                            and existing.transform is not None
                        ):
                            anchor_transform = Transform.from_dict(
                                existing.transform.to_dict()
                            )
                            span = float(target_index - seed_pos)
                            for pindex, pimage, pframe in pending:
                                step = float(pindex - seed_pos) / span
                                placement = seed.interpolate(
                                    anchor_transform, step
                                )
                                if not write_draft(pimage, pframe, placement):
                                    aborted = True
                                    break
                            pending = []
                            if aborted:
                                break
                            anchor_names.append(image.name)
                            seed = anchor_transform
                            seed_pos = target_index
                        continue
                    pending.append((target_index, image, target))

                if not aborted:
                    for _pindex, pimage, pframe in pending:
                        placement = Transform.from_dict(seed.to_dict())
                        if not write_draft(pimage, pframe, placement):
                            break

                by_vertebra[level] = {
                    "created": created,
                    "skipped": skipped,
                    "failed": failed,
                    "anchors": anchor_names,
                }
                total_created += created
                total_skipped += skipped
                total_failed += failed
                for anchor in anchor_names:
                    if anchor not in all_anchors:
                        all_anchors.append(anchor)
            _record_history(
                state,
                root,
                "批量应用全部模板" if all_templates else f"批量应用 {vertebra}",
                history_before,
            )
        detail = _frame_detail(annotation, session.store, image_path)
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "vertebra": vertebra,
            "vertebrae": levels,
            "all_templates": bool(all_templates),
            "count": count,
            "targets": [image.name for image in target_images],
            "created": total_created,
            "skipped": total_skipped,
            "failed": total_failed,
            "anchors": all_anchors,
            "by_vertebra": by_vertebra,
            "frame": detail,
            "frame_status": frame_status(annotation),
            **_repeat_payload_fields(session),
        }

def _carry_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")

    with state.mutation_lock:
        root, entry, image_path, session, annotation, (width, height) = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        history_before = _capture_history_files(
            _frame_history_paths(session, image_path, repeat)
        )
        current_index = entry.images.index(image_path)
        copies: dict[str, Measurement] = {}
        skipped = 0
        previous_name: str | None = None
        if current_index > 0:
            previous_image = entry.images[current_index - 1]
            previous_name = previous_image.name
            if repeat is not None:
                previous_frame = session.store.load_repeat(
                    previous_image, repeat, width, height
                )
            else:
                previous_frame = session.store.load_frame(
                    previous_image, width, height
                )
            for vertebra in VERTEBRAE:
                source = previous_frame.vertebrae.get(vertebra)
                if source is None:
                    continue
                if (
                    vertebra in annotation.vertebrae
                    or vertebra in annotation.missing
                ):
                    skipped += 1
                    continue
                copied = Measurement.from_dict(
                    vertebra, source.to_dict()
                )
                copied.review_state = "draft"
                copied.source = "carry"
                copies[vertebra] = copied
        if copies:
            def mutate_carry() -> None:
                annotation.vertebrae.update(copies)

            _save_frame_transactionally(session, annotation, mutate_carry)
            _record_history(state, root, "沿用上一帧", history_before)
        detail = _frame_detail(session.frame, session.store, image_path)
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "previous_frame": previous_name,
            "copied": list(copies.keys()),
            "created": len(copies),
            "skipped": skipped,
            "frame": detail,
            "frame_status": frame_status(session.frame),
            **_repeat_payload_fields(session),
        }
