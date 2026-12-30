"""Read-only analytics endpoints (QC curve time series)."""
from __future__ import annotations

from typing import Any

from ..core import mcp_ops, qc_settings
from ..core.models import VERTEBRAE, frame_status
from ..core.qc import scan_subject_qc
from ..core.store import SubjectStore
from .common import _parse_repeat, _query_value


def _measurement_point(measurement) -> dict[str, Any]:
    lam = (
        float(measurement.transform.lam)
        if measurement.transform is not None
        else 1.0
    )
    directed = (
        float(measurement.directed_angle_deg)
        if measurement.direction_status == "measured"
        else None
    )
    return {
        "angle_deg": float(measurement.angle_deg),
        "directed_angle_deg": directed,
        "lam": lam,
        "centroid": [
            float(measurement.centroid[0]),
            float(measurement.centroid[1]),
        ],
        "area_px2": float(measurement.area_px2),
        "review_state": str(measurement.review_state),
        "source": str(measurement.source),
    }


def _analytics_curves_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    series = _query_value(query, "series", required=True)
    repeat = _parse_repeat(
        _query_value(query, "repeat", required=False, default=None),
        "query parameter 'repeat'",
    )
    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    settings = qc_settings.get_settings(root)
    thresholds = dict(settings["thresholds"])
    store = SubjectStore(root)

    frames: list[dict[str, Any]] = []
    for index, image in enumerate(entry.images, start=1):
        if repeat is not None:
            frame = store.load_repeat(image, repeat, 0, 0)
        else:
            frame = store.load_frame(image, 0, 0)
        measurements = {
            vertebra: _measurement_point(frame.vertebrae[vertebra])
            for vertebra in VERTEBRAE
            if vertebra in frame.vertebrae
        }
        recorded = len(set(frame.vertebrae) | set(frame.missing))
        missing = [v for v in VERTEBRAE if v not in frame.vertebrae]
        frames.append(
            {
                "index": index,
                "frame": image.name,
                "stem": image.stem,
                "status": frame_status(frame),
                "recorded": recorded,
                "missing": missing,
                "measurements": measurements,
            }
        )

    all_issues = scan_subject_qc(
        root,
        series=entry.name,
        repeat=repeat,
        store=store,
        **qc_settings.threshold_kwargs(thresholds),
    )
    issues = qc_settings.filter_issues(all_issues, settings["ignored"])
    return {
        "subject": root.name,
        "series": entry.name,
        "repeat": repeat,
        "vertebrae": list(VERTEBRAE),
        "thresholds": thresholds,
        "frames": frames,
        "issues": [issue.to_dict() for issue in issues],
    }
