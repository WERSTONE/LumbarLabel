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
    _query_value,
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

def _templates_get_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    session = Session(root)
    return {
        "subject": root.name,
        "templates": _templates_payload(session),
    }


def _parse_template_levels(body: dict[str, Any]) -> list[str]:
    raw_vertebrae = body.get("vertebrae")
    if raw_vertebrae is None:
        return list(VERTEBRAE)
    if not isinstance(raw_vertebrae, list):
        raise ApiError(
            400,
            "field 'vertebrae' must be a list of vertebra names",
            f"got {type(raw_vertebrae).__name__}",
        )
    levels: list[str] = []
    for index, item in enumerate(raw_vertebrae):
        if not isinstance(item, str):
            raise ApiError(
                400,
                f"vertebrae[{index}] must be a string",
                f"got {item!r}",
            )
        if item not in VERTEBRAE:
            raise ApiError(
                400,
                f"unknown vertebra: {item!r}",
                f"available: {', '.join(VERTEBRAE)}",
            )
        if item not in levels:
            levels.append(item)
    return levels


def _import_variants_into_target(
    state: ApiState,
    target_root: Path,
    target_session: Session,
    levels: list[str],
    source_provider,
    *,
    overwrite_existing: bool,
    history_label: str,
) -> tuple[dict[str, list[dict[str, Any]]], list[dict[str, Any]]]:
    imported: dict[str, list[dict[str, Any]]] = {}
    skipped: list[dict[str, Any]] = []
    history_before = None
    wrote_any = False

    for level in levels:
        source_variants, source_active = source_provider(level)
        source_variants = list(source_variants)
        if not source_variants and source_active is not None:
            source_variants = [source_active]
        source_variants = sorted(
            source_variants, key=lambda item: int(item.version)
        )
        if not source_variants:
            skipped.append(
                {
                    "vertebra": level,
                    "source_image": "",
                    "reason": "no_source_template",
                }
            )
            continue

        target_variants_before = target_session.template_variants_for(level)
        if (
            not target_variants_before
            and target_session.template(level) is not None
        ):
            active = target_session.template(level)
            assert active is not None
            target_variants_before = [active]
        had_templates = bool(target_variants_before)
        original_active = target_session.template(level)
        existing_by_key = {
            mcp_ops._norm_source(item.source_image): item
            for item in target_variants_before
        }
        imported_entries: list[dict[str, Any]] = []
        saved_pairs: list[tuple[Template, Template]] = []
        saved_active: Template | None = None
        level_wrote = False
        source_active_key = (
            mcp_ops._norm_source(source_active.source_image)
            if source_active is not None
            else None
        )

        for src_template in source_variants:
            src_key = mcp_ops._norm_source(src_template.source_image)
            existing = existing_by_key.get(src_key)
            if existing is not None and not overwrite_existing:
                skipped.append(
                    {
                        "vertebra": level,
                        "source_image": src_template.source_image,
                        "reason": "source_exists",
                    }
                )
                continue
            new_template = Template.from_dict(
                level, src_template.to_dict()
            )
            if (
                existing is not None
                and existing.source_image != new_template.source_image
            ):
                # Let save_template replace the normalized match in place
                # instead of appending a duplicate variant.
                existing.source_image = new_template.source_image
            if history_before is None:
                history_before = _capture_history_files(
                    [target_session.store.templates_path]
                )
            saved = target_session.save_template(new_template)
            wrote_any = True
            level_wrote = True
            imported_entries.append(
                {
                    "version": int(saved.version),
                    "source_image": saved.source_image,
                }
            )
            saved_pairs.append((src_template, saved))
            if (
                source_active is not None
                and source_active_key == src_key
                and int(src_template.version) == int(source_active.version)
            ):
                saved_active = saved
            existing_by_key[src_key] = saved

        if imported_entries:
            imported[level] = imported_entries

        if level_wrote:
            active_changed = False
            if not had_templates and source_active is not None:
                chosen = saved_active
                if chosen is None:
                    for src_template, saved in saved_pairs:
                        if (
                            mcp_ops._norm_source(src_template.source_image)
                            == source_active_key
                        ):
                            chosen = saved
                            break
                if chosen is not None:
                    target_session.templates[level] = chosen
                    active_changed = True
            elif original_active is not None:
                active_key = mcp_ops._norm_source(
                    original_active.source_image
                )
                desired = None
                variants = target_session.template_variants_for(level)
                for item in variants:
                    if (
                        item.source_image == original_active.source_image
                        and mcp_ops._norm_source(item.source_image)
                        == active_key
                    ):
                        desired = item
                        break
                if desired is None:
                    for item in variants:
                        if (
                            mcp_ops._norm_source(item.source_image)
                            == active_key
                        ):
                            desired = item
                            break
                if (
                    desired is not None
                    and target_session.template(level) is not desired
                ):
                    target_session.templates[level] = desired
                    active_changed = True
            if active_changed:
                target_session._persist_templates()

    if wrote_any:
        assert history_before is not None
        _record_history(
            state,
            target_root,
            history_label,
            history_before,
        )
    return imported, skipped


def _import_templates_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    source_subject = _body_required_str(body, "source_subject")
    levels = _parse_template_levels(body)
    overwrite_existing = _body_bool(
        body, "overwrite_existing", default=False
    )

    with state.mutation_lock:
        target_root = mcp_ops.resolve_subject(subject, state.data_root)
        source_root = mcp_ops.resolve_subject(
            source_subject, state.data_root
        )
        if target_root.resolve() == source_root.resolve():
            raise ApiError(
                400,
                "source and target subject must differ",
                f"both resolve to {target_root}",
            )
        source_session = Session(source_root)
        target_session = Session(target_root)

        def source_provider(level: str):
            return (
                source_session.template_variants_for(level),
                source_session.template(level),
            )

        imported, skipped = _import_variants_into_target(
            state,
            target_root,
            target_session,
            levels,
            source_provider,
            overwrite_existing=overwrite_existing,
            history_label=f"导入模板（来自 {source_root.name}）",
        )
        return {
            "ok": True,
            "subject": target_root.name,
            "source_subject": source_root.name,
            "imported": imported,
            "skipped": skipped,
            "templates": _templates_payload(target_session),
        }

def _batch_preview_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    count = _body_required_int(body, "count")
    if count < 1 or count > 50:
        raise ApiError(
            400,
            "field 'count' must be between 1 and 50",
            f"got {count}",
        )
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    all_templates = _body_bool(body, "all_templates", default=False)
    overwrite_drafts = _body_bool(body, "overwrite_drafts", default=False)

    (
        root,
        entry,
        image_path,
        session,
        _annotation,
        (width, height),
    ) = _load_frame_session(
        state, subject, series, frame, repeat=repeat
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
    frames: list[dict[str, Any]] = []
    total_planned = 0
    total_overwritten = 0
    total_skipped = 0
    for image in target_images:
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
        planned: list[str] = []
        overwritten: list[str] = []
        skipped: list[dict[str, str]] = []
        for level in levels:
            measurement = target.vertebrae.get(level)
            if measurement is not None:
                if str(measurement.review_state) == "confirmed":
                    skipped.append({"vertebra": level, "reason": "confirmed"})
                    continue
                if overwrite_drafts:
                    overwritten.append(level)
                    continue
                skipped.append({"vertebra": level, "reason": "existing"})
                continue
            record = target.missing.get(level)
            if record is not None:
                reason = (
                    "confirmed"
                    if str(record.review_state) == "confirmed"
                    else "missing"
                )
                skipped.append({"vertebra": level, "reason": reason})
                continue
            planned.append(level)
        total_planned += len(planned)
        total_overwritten += len(overwritten)
        total_skipped += len(skipped)
        frames.append(
            {
                "frame": image.name,
                "index": entry.images.index(image) + 1,
                "planned": planned,
                "overwritten": overwritten,
                "skipped": skipped,
            }
        )
    return {
        "ok": True,
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "repeat": repeat,
        "count_requested": count,
        "count_actual": len(target_images),
        "all_templates": bool(all_templates),
        "overwrite_drafts": bool(overwrite_drafts),
        "vertebrae": levels,
        "frames": frames,
        "total_planned": total_planned,
        "total_overwritten": total_overwritten,
        "total_skipped": total_skipped,
    }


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
    overwrite_drafts = _body_bool(body, "overwrite_drafts", default=False)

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
            total_overwritten = 0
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
                overwritten = 0
                skipped = 0
                failed = 0
                anchor_names: list[str] = []
                pending: list[tuple[int, Path, FrameAnnotation, bool]] = []
                aborted = False
                seed_pos = -1

                def write_draft(
                    image: Path,
                    target: FrameAnnotation,
                    placement: Transform,
                    *,
                    overwrite: bool = False,
                ) -> bool:
                    nonlocal created, overwritten, failed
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
                    if overwrite:
                        overwritten += 1
                    else:
                        created += 1
                    return True

                for target_index, (image, target) in enumerate(target_frames):
                    if level in target.missing:
                        skipped += 1
                        continue
                    existing = target.vertebrae.get(level)
                    if existing is not None:
                        if existing.review_state != "confirmed":
                            if overwrite_drafts:
                                pending.append(
                                    (target_index, image, target, True)
                                )
                            else:
                                skipped += 1
                            continue
                        skipped += 1
                        if existing.transform is not None:
                            anchor_transform = Transform.from_dict(
                                existing.transform.to_dict()
                            )
                            span = float(target_index - seed_pos)
                            for pindex, pimage, pframe, poverwrite in pending:
                                step = float(pindex - seed_pos) / span
                                placement = seed.interpolate(
                                    anchor_transform, step
                                )
                                if not write_draft(
                                    pimage,
                                    pframe,
                                    placement,
                                    overwrite=poverwrite,
                                ):
                                    aborted = True
                                    break
                            pending = []
                            if aborted:
                                break
                            anchor_names.append(image.name)
                            seed = anchor_transform
                            seed_pos = target_index
                        continue
                    pending.append((target_index, image, target, False))

                if not aborted:
                    for _pindex, pimage, pframe, poverwrite in pending:
                        placement = Transform.from_dict(seed.to_dict())
                        if not write_draft(
                            pimage, pframe, placement, overwrite=poverwrite
                        ):
                            break

                by_vertebra[level] = {
                    "created": created,
                    "overwritten": overwritten,
                    "skipped": skipped,
                    "failed": failed,
                    "anchors": anchor_names,
                }
                total_created += created
                total_overwritten += overwritten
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
                series=entry.name,
                frame=image_path.name,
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
            "overwrite_drafts": bool(overwrite_drafts),
            "count": count,
            "targets": [image.name for image in target_images],
            "created": total_created,
            "overwritten": total_overwritten,
            "total_overwritten": total_overwritten,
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
            _record_history(
                state,
                root,
                "沿用上一帧",
                history_before,
                series=entry.name,
                frame=image_path.name,
            )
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
