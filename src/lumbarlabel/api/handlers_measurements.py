"""Guidance, candidate resolution and measurement/missing mutation endpoints."""
from __future__ import annotations

from typing import Any

from ..core import geometry, guidance, imaging, mcp_ops
from ..core.models import (
    Measurement,
    MissingRecord,
    Transform,
    VERTEBRAE,
    frame_status,
)
from ..core.session import Session
from .common import (
    ApiError,
    _body_alias_str,
    _body_anchor,
    _body_bool,
    _body_optional_int,
    _body_optional_str,
    _body_required_str,
    _parse_repeat,
    _require_vertebra,
)
from .frame_store import (
    _frame_detail,
    _load_frame_session,
    _repeat_payload_fields,
    _save_frame_transactionally,
    _templates_payload,
)
from .history import (
    _capture_history_files,
    _frame_history_paths,
    _record_history,
)

_MISSING_POSITIONS = {"measured", "missing", "not_attempted"}

def _guidance_payload(state: ApiState, body: dict[str, Any]) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    transform_obj = body.get("transform")
    if not isinstance(transform_obj, dict):
        raise ApiError(
            400,
            "field 'transform' must be an object",
            f"got {type(transform_obj).__name__}",
        )
    for key in ("cx", "cy", "lam", "phi_deg"):
        if key not in transform_obj or transform_obj.get(key) is None:
            raise ApiError(
                400,
                f"transform missing field {key!r}",
                "transform requires {cx, cy, lam, phi_deg}",
            )
    template_version = _body_optional_int(body, "template_version")
    template_source = _body_optional_str(body, "template_source")
    if template_source == "":
        template_source = None
    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    image_path = mcp_ops._resolve_frame(entry, frame)
    session = Session(root)
    template = mcp_ops._pick_template(
        session, vertebra, template_version, template_source
    )
    cx, cy, lam, phi = mcp_ops._normalize_transform(
        transform_obj.get("cx"),
        transform_obj.get("cy"),
        transform_obj.get("lam"),
        transform_obj.get("phi_deg"),
        context=vertebra,
    )
    contour = geometry.similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        (cx, cy),
        lam,
        phi,
    )
    gray = imaging.load_gray(image_path)
    suggestion = guidance.suggest_translation(gray, contour, search=8)
    current_transform = {
        "cx": round(float(cx), 4),
        "cy": round(float(cy), 4),
        "lam": round(float(lam), 6),
        "phi_deg": round(float(phi), 4),
    }
    if suggestion is None:
        return {
            "ok": True,
            "subject": root.name,
            "series": entry.name,
            "frame": image_path.name,
            "vertebra": vertebra,
            "applied": False,
            "read_only": True,
            "suggestion": None,
            "current_transform": current_transform,
        }
    dx, dy, score, gain = suggestion
    return {
        "ok": True,
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "vertebra": vertebra,
        "applied": False,
        "read_only": True,
        "suggestion": {
            "dx": int(dx),
            "dy": int(dy),
            "baseline_score": round(float(score - gain), 5),
            "best_score": round(float(score), 5),
            "gain": round(float(gain), 5),
        },
        "current_transform": current_transform,
        "suggested_transform": {
            **current_transform,
            "cx": round(float(cx + dx), 4),
            "cy": round(float(cy + dy), 4),
        },
    }


def _resolve_payload(state: ApiState, body: dict[str, Any]) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    candidate_raw = body.get("candidate")
    if not isinstance(candidate_raw, dict):
        raise ApiError(
            400,
            "field 'candidate' must be an object",
            f"got {type(candidate_raw).__name__}",
        )
    candidate = dict(candidate_raw)
    candidate_vertebra = candidate.get("vertebra")
    if candidate_vertebra is not None and str(candidate_vertebra) != vertebra:
        raise ApiError(
            400,
            f"candidate vertebra {candidate_vertebra!r} does not match {vertebra!r}",
            "remove candidate.vertebra or make it match the request vertebra",
        )
    candidate["vertebra"] = vertebra

    template_version = body.get("template_version")
    if template_version is None:
        template_version = candidate.get("template_version")
    template_source = body.get("template_source")
    if template_source is None:
        template_source = candidate.get("template_source")
    template_version = _body_optional_int(
        {"template_version": template_version}, "template_version"
    )
    template_source = _body_optional_str(
        {"template_source": template_source}, "template_source"
    )
    if template_version is not None:
        candidate["template_version"] = template_version
    if template_source is not None:
        candidate["template_source"] = template_source

    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    mcp_ops._resolve_frame(entry, frame)
    session = Session(root)
    template = mcp_ops._pick_template(
        session, vertebra, template_version, template_source
    )
    resolved = mcp_ops._resolve_candidate(
        candidate, template, context=f"{vertebra} candidate"
    )

    cx = float(resolved["cx"])
    cy = float(resolved["cy"])
    lam = float(resolved["lam"])
    phi = float(resolved["phi_deg"])
    sign = int(resolved["sign"])
    contour = geometry.similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        (cx, cy),
        lam,
        phi,
    )
    angle = geometry.wrap_deg(float(template.endplate.angle_deg) + phi)
    area = float(template.area_px2) * lam * lam
    if len(contour):
        low = contour.min(axis=0)
        high = contour.max(axis=0)
        contour_bbox = [
            round(float(low[0]), 4),
            round(float(low[1]), 4),
            round(float(high[0]), 4),
            round(float(high[1]), 4),
        ]
    else:
        contour_bbox = None
    resolved_bbox = resolved.get("bbox")
    if resolved_bbox is not None:
        bbox = [round(float(value), 4) for value in resolved_bbox]
    else:
        bbox = contour_bbox
    endplate_points = None
    arc = template.endplate.arc_points
    if arc:
        transformed = geometry.similarity_apply(
            arc, template.centroid_array(), (cx, cy), lam, phi
        )
        endplate_points = [
            [float(point[0]), float(point[1])] for point in transformed
        ]
    return {
        "candidate": {
            "vertebra": template.vertebra,
            "cx": round(cx, 4),
            "cy": round(cy, 4),
            "lam": round(lam, 6),
            "phi_deg": round(phi, 4),
            "angle_deg": round(float(angle), 4),
            "sign": sign,
            "area_px2": round(float(area), 4),
            "contour": [
                [float(point[0]), float(point[1])] for point in contour
            ],
            "centroid": [round(cx, 4), round(cy, 4)],
            "bbox": bbox,
            "contour_bbox": contour_bbox,
            "endplate_points": endplate_points,
            "endplate_angle_deg": round(float(angle), 4),
            "input_mode": resolved["input_mode"],
            "lam_clamped": bool(resolved["lam_clamped"]),
            "lam_raw": round(float(resolved.get("lam_raw", lam)), 6),
            "template_version": int(template.version),
            "template_source": template.source_image,
        }
    }


def _save_measurement_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    transform_obj = body.get("transform")
    if not isinstance(transform_obj, dict):
        raise ApiError(
            400,
            "field 'transform' must be an object",
            f"got {type(transform_obj).__name__}",
        )
    for key in ("cx", "cy", "lam", "phi_deg"):
        if key not in transform_obj or transform_obj.get(key) is None:
            raise ApiError(
                400,
                f"transform missing field {key!r}",
                "transform requires {cx, cy, lam, phi_deg}",
            )
    review_state = body.get("review_state")
    if review_state is None:
        review_state = "draft"
    if not isinstance(review_state, str) or review_state not in {
        "draft",
        "confirmed",
    }:
        raise ApiError(
            400,
            f"invalid review_state: {review_state!r}",
            "available: draft, confirmed",
        )
    source = _body_optional_str(body, "source", "web")
    if source is None:
        source = "web"
    template_version = _body_optional_int(body, "template_version")
    template_source = _body_optional_str(body, "template_source", None)
    if template_source is not None and template_source == "":
        template_source = None
    overwrite_confirmed = _body_bool(
        body, "overwrite_confirmed", default=False
    )
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    sign_raw = body.get("sign")

    with state.mutation_lock:
        root, entry, image_path, session, annotation, _dims = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        history_before = _capture_history_files(
            _frame_history_paths(session, image_path, repeat)
        )
        if not overwrite_confirmed:
            conflict = mcp_ops._conflict_for(annotation, vertebra)
            if conflict:
                raise ApiError(
                    409,
                    f"refusing to overwrite confirmed annotation: {conflict}",
                    "pass overwrite_confirmed=true to override explicitly",
                )
        template = mcp_ops._pick_template(
            session, vertebra, template_version, template_source
        )
        cx, cy, lam, phi = mcp_ops._normalize_transform(
            transform_obj.get("cx"),
            transform_obj.get("cy"),
            transform_obj.get("lam"),
            transform_obj.get("phi_deg"),
            context=vertebra,
        )
        sign = mcp_ops._normalize_sign(
            sign_raw, template.endplate.sign, context=vertebra
        )
        measurement = Measurement.from_template(
            template,
            Transform(cx=cx, cy=cy, lam=lam, phi_deg=phi),
        )
        measurement.sign = int(sign)
        measurement.review_state = str(review_state)
        measurement.source = str(source)
        gray = imaging.load_gray(image_path)
        measurement.edge_score = float(
            guidance.edge_score(gray, measurement.contour)
        )
        session.add_measurement(measurement)
        _record_history(
            state,
            root,
            f"保存 {vertebra}",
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
            "measurement": {**measurement.to_dict(), "vertebra": vertebra},
            "frame": detail,
            "frame_status": frame_status(session.frame),
            **_repeat_payload_fields(session),
        }


def _confirm_payload(state: ApiState, body: dict[str, Any]) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    vertebrae_raw = body.get("vertebrae")
    targets: list[str] | None = None
    if vertebrae_raw is not None:
        if not isinstance(vertebrae_raw, list) or any(
            not isinstance(item, str) for item in vertebrae_raw
        ):
            raise ApiError(
                400,
                "field 'vertebrae' must be a list of strings",
                f"got {vertebrae_raw!r}",
            )
        for item in vertebrae_raw:
            if item not in VERTEBRAE:
                raise ApiError(
                    400,
                    f"unknown vertebra: {item!r}",
                    f"available: {', '.join(VERTEBRAE)}",
                )
        targets = list(dict.fromkeys(vertebrae_raw))

    with state.mutation_lock:
        root, entry, image_path, session, annotation, _dims = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        history_before = _capture_history_files(
            _frame_history_paths(session, image_path, repeat)
        )
        if targets is None:
            confirmed_targets = list(annotation.vertebrae.keys()) + [
                level
                for level in annotation.missing.keys()
                if level not in annotation.vertebrae
            ]
        else:
            confirmed_targets = [
                level
                for level in targets
                if level in annotation.vertebrae or level in annotation.missing
            ]
        if confirmed_targets:
            gray = imaging.load_gray(image_path)
            def mutate() -> None:
                for level in confirmed_targets:
                    measurement = annotation.vertebrae.get(level)
                    if measurement is not None:
                        measurement.review_state = "confirmed"
                        if measurement.edge_score is None:
                            measurement.edge_score = float(
                                guidance.edge_score(gray, measurement.contour)
                            )
                    record = annotation.missing.get(level)
                    if record is not None:
                        record.review_state = "confirmed"

            _save_frame_transactionally(session, annotation, mutate)
            _record_history(
                state,
                root,
                "确认标注",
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
            "confirmed": confirmed_targets,
            "frame": detail,
            "frame_status": frame_status(session.frame),
            **_repeat_payload_fields(session),
        }


def _delete_payload(state: ApiState, body: dict[str, Any]) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    overwrite_confirmed = _body_bool(
        body, "overwrite_confirmed", default=False
    )
    with state.mutation_lock:
        root, entry, image_path, session, annotation, _dims = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        measurement = annotation.vertebrae.get(vertebra)
        record = annotation.missing.get(vertebra)
        confirmed_kinds = [
            kind
            for kind, item in (("measurement", measurement), ("missing", record))
            if item is not None and item.review_state == "confirmed"
        ]
        if confirmed_kinds and not overwrite_confirmed:
            raise ApiError(
                409,
                f"refusing to delete confirmed annotation: {vertebra} {confirmed_kinds[0]}",
                "pass overwrite_confirmed=true to delete explicitly",
            )
        history_before = _capture_history_files(
            _frame_history_paths(session, image_path, repeat)
        )
        existed = vertebra in annotation.vertebrae or vertebra in annotation.missing
        if existed:
            def mutate() -> None:
                annotation.vertebrae.pop(vertebra, None)
                annotation.missing.pop(vertebra, None)

            _save_frame_transactionally(session, annotation, mutate)
            _record_history(
                state,
                root,
                f"删除 {vertebra}",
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
            "vertebra": vertebra,
            "deleted": bool(existed),
            "frame": detail,
            "frame_status": frame_status(session.frame),
            **_repeat_payload_fields(session),
        }


def _select_template_payload(state: ApiState, body: dict[str, Any]) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    vertebra = _require_vertebra(body)
    template_source = _body_required_str(body, "template_source")
    template_version = _body_optional_int(body, "template_version")
    root = mcp_ops.resolve_subject(subject, state.data_root)
    # Optional series/frame validation keeps the endpoint contract strict for
    # the frontend while template activation itself is subject-scoped.
    series = _body_optional_str(body, "series")
    frame = _body_optional_str(body, "frame")
    history_series: str | None = None
    history_frame: str | None = None
    if series:
        entry = mcp_ops._resolve_series(root, series)
        history_series = entry.name
        if frame:
            resolved_frame = mcp_ops._resolve_frame(entry, frame)
            history_frame = resolved_frame.name
    session = Session(root)
    variants = session.template_variants_for(vertebra)
    match = next(
        (
            variant
            for variant in variants
            if variant.source_image == template_source
            and (
                template_version is None
                or int(variant.version) == int(template_version)
            )
        ),
        None,
    )
    if match is None:
        available = [
            {
                "version": int(variant.version),
                "source_image": variant.source_image,
            }
            for variant in variants
        ]
        raise ApiError(
            404,
            f"{vertebra}: template variant not found",
            f"source={template_source!r} version={template_version!r}; "
            f"available={available}",
        )
    history_before = _capture_history_files([session.store.templates_path])
    if not session.select_template(vertebra, template_source, int(match.version)):
        raise ApiError(500, "failed to select template variant")
    _record_history(
        state,
        root,
        f"切换 {vertebra} 模板",
        history_before,
        series=history_series,
        frame=history_frame,
    )
    return {
        "ok": True,
        "subject": root.name,
        "vertebra": vertebra,
        "selected": {
            "version": int(match.version),
            "source_image": match.source_image,
            "angle_deg": round(float(match.endplate.angle_deg), 4),
            "sign": int(match.endplate.sign),
        },
        "templates": _templates_payload(session),
    }


def _mark_missing_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    reason = _body_optional_str(body, "reason", "occluded")
    if reason in (None, ""):
        reason = "occluded"
    if reason not in mcp_ops._MISSING_REASONS:
        raise ApiError(
            400,
            f"unknown reason: {reason!r}",
            f"available: {', '.join(sorted(mcp_ops._MISSING_REASONS))}",
        )
    note = _body_optional_str(body, "note", "")
    if note is None:
        note = ""
    review_state_raw = body.get("review_state")
    review_state_provided = review_state_raw is not None
    review_state = "confirmed" if review_state_raw is None else review_state_raw
    if not isinstance(review_state, str) or review_state not in {
        "draft",
        "confirmed",
    }:
        raise ApiError(
            400,
            f"invalid review_state: {review_state!r}",
            "available: draft, confirmed",
        )
    source = _body_optional_str(body, "source", "human")
    if source in (None, ""):
        source = "human"
    anchor = _body_anchor(body)
    overwrite_confirmed = _body_bool(
        body, "overwrite_confirmed", default=False
    )
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    position_raw = _body_alias_str(body, ("position", "position_status"))
    direction_raw = _body_alias_str(body, ("direction", "direction_status"))

    with state.mutation_lock:
        root, entry, image_path, session, annotation, _dims = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        history_before = _capture_history_files(
            _frame_history_paths(session, image_path, repeat)
        )
        existing_measurement = annotation.vertebrae.get(vertebra)
        if position_raw is None or position_raw == "":
            if (
                direction_raw in {"missing", "not_attempted"}
                and existing_measurement is not None
            ):
                position = "measured"
            else:
                position = "missing"
        else:
            position = position_raw
        if position not in _MISSING_POSITIONS:
            raise ApiError(
                400,
                f"invalid position: {position!r}",
                f"available: {', '.join(sorted(_MISSING_POSITIONS))}",
            )
        if direction_raw is None or direction_raw == "":
            direction = (
                "not_attempted" if position == "not_attempted" else "missing"
            )
        else:
            direction = direction_raw
        if direction not in _MISSING_POSITIONS:
            raise ApiError(
                400,
                f"invalid direction: {direction!r}",
                f"available: {', '.join(sorted(_MISSING_POSITIONS))}",
            )
        if not overwrite_confirmed:
            conflict = mcp_ops._conflict_for(annotation, vertebra)
            if conflict:
                raise ApiError(
                    409,
                    f"refusing to overwrite confirmed annotation: {conflict}",
                    "pass overwrite_confirmed=true to override explicitly",
                )

        if position == "measured":
            measurement = existing_measurement
            if measurement is None:
                raise ApiError(
                    400,
                    f"{vertebra} has no measurement on this frame",
                    "apply a template measurement before setting direction-only missing",
                )

            def mutate_visibility() -> None:
                measurement.position_status = "measured"
                measurement.direction_status = direction
                if direction == "measured":
                    measurement.missing_reason = None
                    measurement.missing_note = ""
                else:
                    measurement.missing_reason = reason
                    measurement.missing_note = str(note)
                if review_state_provided:
                    measurement.review_state = str(review_state)
                annotation.missing.pop(vertebra, None)
                annotation.vertebrae[vertebra] = measurement

            _save_frame_transactionally(
                session, annotation, mutate_visibility
            )
            _record_history(
                state,
                root,
                f"设置 {vertebra} 可见性",
                history_before,
                series=entry.name,
                frame=image_path.name,
            )
            synthetic = {
                **MissingRecord(
                    vertebra=vertebra,
                    reason=reason,
                    position="measured",
                    direction=direction,
                    note=str(note),
                    anchor=anchor,
                    review_state=measurement.review_state,
                    source=str(source),
                ).to_dict(),
                "vertebra": vertebra,
            }
            detail = _frame_detail(session.frame, session.store, image_path)
            return {
                "ok": True,
                "subject": root.name,
                "series": entry.name,
                "frame": image_path.name,
                "vertebra": vertebra,
                "kind": "direction_only",
                "measurement": {
                    **measurement.to_dict(),
                    "vertebra": vertebra,
                },
                "missing": synthetic,
                "frame": detail,
                "frame_status": frame_status(session.frame),
                **_repeat_payload_fields(session),
            }

        record = MissingRecord(
            vertebra=vertebra,
            reason=reason,
            position=position,
            direction=direction,
            note=str(note),
            anchor=anchor,
            review_state=str(review_state),
            source=str(source),
        )
        session.mark_missing(record)
        _record_history(
            state,
            root,
            f"标记 {vertebra} 缺失",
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
            "vertebra": vertebra,
            "kind": "missing",
            "missing": {**record.to_dict(), "vertebra": vertebra},
            "frame": detail,
            "frame_status": frame_status(session.frame),
            **_repeat_payload_fields(session),
        }


def _clear_missing_payload(
    state: ApiState, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    series = _body_required_str(body, "series")
    frame = _body_required_str(body, "frame")
    vertebra = _require_vertebra(body)
    repeat = _parse_repeat(body.get("repeat"), "field 'repeat'")
    overwrite_confirmed = _body_bool(
        body, "overwrite_confirmed", default=False
    )
    with state.mutation_lock:
        root, entry, image_path, session, annotation, _dims = (
            _load_frame_session(state, subject, series, frame, repeat=repeat)
        )
        history_before = _capture_history_files(
            _frame_history_paths(session, image_path, repeat)
        )
        measurement = annotation.vertebrae.get(vertebra)
        record = annotation.missing.get(vertebra)
        needs_measurement_clear = measurement is not None and (
            measurement.position_status != "measured"
            or measurement.direction_status != "measured"
            or measurement.missing_reason is not None
            or bool(measurement.missing_note)
        )
        cleared = record is not None or needs_measurement_clear
        if cleared and not overwrite_confirmed:
            confirmed_kinds = []
            if record is not None and record.review_state == "confirmed":
                confirmed_kinds.append("missing")
            if (
                needs_measurement_clear
                and measurement is not None
                and measurement.review_state == "confirmed"
            ):
                confirmed_kinds.append("measurement")
            if confirmed_kinds:
                raise ApiError(
                    409,
                    f"refusing to clear confirmed annotation: {vertebra} {confirmed_kinds[0]}",
                    "pass overwrite_confirmed=true to clear explicitly",
                )

        if cleared:
            def mutate_clear() -> None:
                annotation.missing.pop(vertebra, None)
                if measurement is not None:
                    measurement.position_status = "measured"
                    measurement.direction_status = "measured"
                    measurement.missing_reason = None
                    measurement.missing_note = ""
                    annotation.vertebrae[vertebra] = measurement

            _save_frame_transactionally(session, annotation, mutate_clear)
            _record_history(
                state,
                root,
                f"清除 {vertebra} 缺失",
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
            "vertebra": vertebra,
            "cleared": bool(cleared),
            "frame": detail,
            "frame_status": frame_status(session.frame),
            **_repeat_payload_fields(session),
        }
