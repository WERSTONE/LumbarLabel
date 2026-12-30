"""Lightweight QC scan for suspicious adjacent-frame annotations (pure Python)."""
from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path

import numpy as np

from . import geometry
from .models import VERTEBRAE
from .store import SubjectStore, normalize_repeat_id, scan_subject


@dataclass
class QCIssue:
    series: str
    frame: str
    vertebra: str
    kind: str
    value: float
    reference: str
    message: str

    def to_dict(self) -> dict:
        return {
            "series": self.series,
            "frame": self.frame,
            "vertebra": self.vertebra,
            "kind": self.kind,
            "value": self.value,
            "reference": self.reference,
            "message": self.message,
        }


def _lam(measurement) -> float:
    if measurement.transform is None:
        return 1.0
    return float(measurement.transform.lam)


def scan_subject_qc(
    root: Path,
    angle_threshold: float = 25.0,
    shift_ratio: float = 0.35,
    lam_ratio: float = 0.15,
    edge_threshold: float = 0.25,
    *,
    series: str | None = None,
    repeat: str | None = None,
    store: SubjectStore | None = None,
) -> list[QCIssue]:
    root = Path(root)
    if store is None:
        store = SubjectStore(root)
    repeat_id = normalize_repeat_id(repeat, label="repeat")
    issues: list[QCIssue] = []
    for series_entry in scan_subject(root):
        if series is not None and series_entry.name != series:
            continue
        previous = {}
        for image in series_entry.images:
            if repeat_id is not None:
                frame = store.load_repeat(image, repeat_id, 0, 0)
            else:
                frame = store.load_frame(image, 0, 0)
            if not frame.vertebrae and not frame.missing:
                previous = {}
                continue
            for vertebra in VERTEBRAE:
                measurement = frame.vertebrae.get(vertebra)
                if measurement is None:
                    previous.pop(vertebra, None)
                    continue
                prior = previous.get(vertebra)
                if prior is not None:
                    if (
                        prior.direction_status == "measured"
                        and measurement.direction_status == "measured"
                    ):
                        angle_delta = abs(
                            geometry.wrap_deg(
                                float(measurement.angle_deg) - float(prior.angle_deg)
                            )
                        )
                        if angle_delta > angle_threshold:
                            issues.append(
                                QCIssue(
                                    series_entry.name,
                                    image.name,
                                    vertebra,
                                    "angle_jump",
                                    angle_delta,
                                    f"{prior.angle_deg:+.1f}°",
                                    f"角度跳变 {angle_delta:.1f}°",
                                )
                            )
                        if int(measurement.sign) != int(prior.sign):
                            issues.append(
                                QCIssue(
                                    series_entry.name,
                                    image.name,
                                    vertebra,
                                    "sign_flip",
                                    180.0,
                                    f"sign={prior.sign}",
                                    "方向 sign 与上一标注帧相反",
                                )
                            )
                    size = max(
                        float(measurement.linear_size_px),
                        float(prior.linear_size_px),
                        1.0,
                    )
                    shift = float(
                        np.linalg.norm(
                            np.asarray(measurement.centroid)
                            - np.asarray(prior.centroid)
                        )
                    )
                    if shift / size > shift_ratio:
                        issues.append(
                            QCIssue(
                                series_entry.name,
                                image.name,
                                vertebra,
                                "centroid_shift",
                                shift,
                                f"{shift / size:.2f} × size",
                                f"质心位移 {shift:.0f} px",
                            )
                        )
                    lam = _lam(measurement)
                    prior_lam = _lam(prior)
                    if prior_lam > 1e-6 and abs(lam / prior_lam - 1.0) > lam_ratio:
                        issues.append(
                            QCIssue(
                                series_entry.name,
                                image.name,
                                vertebra,
                                "lambda_jump",
                                lam,
                                f"λ={prior_lam:.3f}",
                                f"λ 跳变 {prior_lam:.3f}→{lam:.3f}",
                            )
                        )
                if (
                    measurement.edge_score is not None
                    and measurement.edge_score < edge_threshold
                ):
                    issues.append(
                        QCIssue(
                            series_entry.name,
                            image.name,
                            vertebra,
                            "low_edge_score",
                            float(measurement.edge_score),
                            "edge 0.25",
                            f"边缘贴合低 {measurement.edge_score:.2f}",
                        )
                    )
                previous[vertebra] = measurement
    return issues
