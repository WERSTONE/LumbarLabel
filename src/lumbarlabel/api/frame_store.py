"""Frame/session helpers shared by API payload builders."""
from __future__ import annotations

from pathlib import Path
from typing import Any

from PIL import Image

from ..core import mcp_ops
from ..core.models import FrameAnnotation, VERTEBRAE
from ..core.session import Session

def _template_summary_payload(template: Any, *, active: bool) -> dict[str, Any]:
    """Full template summary with contour/centroid/endplate for overlays."""
    payload = template.to_dict()
    payload["active"] = bool(active)
    contour = template.contour_array()
    if len(contour):
        payload["bbox"] = [
            round(float(contour[:, 0].min()), 3),
            round(float(contour[:, 1].min()), 3),
            round(float(contour[:, 0].max()), 3),
            round(float(contour[:, 1].max()), 3),
        ]
    else:
        payload["bbox"] = None
    payload["endplate_rms_px"] = round(float(template.endplate.rms_px), 3)
    payload["endplate_span_px"] = round(float(template.endplate.span_px), 3)
    return payload


def _templates_payload(session: Session) -> dict[str, list[dict[str, Any]]]:
    result: dict[str, list[dict[str, Any]]] = {}
    for level in VERTEBRAE:
        active = session.template(level)
        variants = session.template_variants_for(level)
        if not variants and active is not None:
            variants = [active]
        result[level] = [
            _template_summary_payload(
                item,
                active=(
                    active is not None
                    and item.source_image == active.source_image
                    and int(item.version) == int(active.version)
                ),
            )
            for item in variants
        ]
    return result


def _frame_detail(
    frame: FrameAnnotation, store: Any, image_path: Path
) -> dict[str, Any]:
    return {
        "width": int(frame.width),
        "height": int(frame.height),
        "image": frame.image or store.rel(image_path),
        "updated_at": frame.updated_at,
        "vertebrae": {
            str(level): {**measurement.to_dict(), "vertebra": str(level)}
            for level, measurement in frame.vertebrae.items()
        },
        "missing": {
            str(level): record.to_dict()
            for level, record in frame.missing.items()
        },
    }


def _load_frame_session(
    state: ApiState,
    subject: str,
    series: str,
    frame: str,
    repeat: str | None = None,
):
    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    image_path = mcp_ops._resolve_frame(entry, frame)
    session = Session(root)
    with Image.open(image_path) as image:
        width, height = image.size
    if repeat is not None:
        annotation = session.open_repeat(
            image_path, repeat, int(width), int(height)
        )
    else:
        annotation = session.open_image(image_path, int(width), int(height))
    return root, entry, image_path, session, annotation, (int(width), int(height))


def _repeat_payload_fields(session: Session) -> dict[str, Any]:
    return {
        "active_repeat": session.active_repeat,
        "repeat_ids": session.store.list_subject_repeats(),
    }


def _save_frame_transactionally(
    session: Session, annotation: FrameAnnotation, mutate
) -> None:
    snapshot = annotation.to_dict()
    try:
        mutate()
        session.save_frame()
    except BaseException:
        session.frame = FrameAnnotation.from_dict(snapshot)
        raise
