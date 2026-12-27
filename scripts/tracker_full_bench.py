"""Full-sequence benchmark for the local similarity tracker.

Starts from the confirmed L1-L5 placements on f0233 (low-dose series) and
chains ``lumbarlabel.core.tracking.track_similarity`` forward to f0300 and
backward to f0001.  It never writes to the subject's ``.anno`` directory; all
reports and overlay renders go to a temporary directory (by default
``%TEMP%/lumbar_tracker_bench``).

Usage:
    PYTHONPATH=src python scripts/tracker_full_bench.py
"""
from __future__ import annotations

import argparse
from collections import OrderedDict
import json
import math
from pathlib import Path
import statistics
import sys
import tempfile
import time
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

import numpy as np

from lumbarlabel.core import geometry
from lumbarlabel.core.guidance import edge_score
from lumbarlabel.core.imaging import (
    OVERLAY_CANDIDATE_COLORS,
    OverlayShape,
    load_gray,
    load_tracking_image,
    render_annotation_png,
)
from lumbarlabel.core.mcp_ops import _pick_template
from lumbarlabel.core.models import VERTEBRAE
from lumbarlabel.core.session import Session
from lumbarlabel.core.store import scan_subject
from lumbarlabel.core.tracking import track_similarity

LEVELS = [level for level in VERTEBRAE if level != "S1"]
DEFAULT_SUBJECT = Path(r"D:/lumber/data/raw/0001")
DEFAULT_SERIES = "低剂量X线序列"
DEFAULT_ANCHOR = "f0233"
DEFAULT_OUTDIR = Path(tempfile.gettempdir()) / "lumbar_tracker_bench"
KEY_FRAMES = [
    "f0001",
    "f0050",
    "f0100",
    "f0134",
    "f0140",
    "f0150",
    "f0200",
    "f0233",
    "f0250",
    "f0300",
]


def _percentile(values: list[float], q: float) -> float:
    if not values:
        return 0.0
    return float(np.percentile(np.asarray(values, dtype=float), q))


def _stats(values: list[float]) -> dict[str, float]:
    if not values:
        return {"count": 0, "mean": 0.0, "median": 0.0, "p5": 0.0, "p95": 0.0, "min": 0.0, "max": 0.0}
    arr = np.asarray(values, dtype=float)
    return {
        "count": int(arr.size),
        "mean": float(arr.mean()),
        "median": float(np.median(arr)),
        "p5": float(np.percentile(arr, 5)),
        "p95": float(np.percentile(arr, 95)),
        "min": float(arr.min()),
        "max": float(arr.max()),
    }


class FrameCache:
    """Small LRU cache so only the current/previous frames stay in memory."""

    def __init__(self, size: int = 2):
        self.size = max(1, int(size))
        self._items: OrderedDict[Path, np.ndarray] = OrderedDict()
        self.load_seconds = 0.0
        self.load_count = 0

    def get(self, path: Path) -> np.ndarray:
        if path in self._items:
            self._items.move_to_end(path)
            return self._items[path]
        started = time.perf_counter()
        image = load_tracking_image(path)
        self.load_seconds += time.perf_counter() - started
        self.load_count += 1
        self._items[path] = image
        while len(self._items) > self.size:
            self._items.popitem(last=False)
        return image


def _contour_for(template, transform: dict[str, float]) -> np.ndarray:
    return geometry.similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        (float(transform["cx"]), float(transform["cy"])),
        float(transform["lam"]),
        float(transform["phi_deg"]),
    )


def _bbox(contour: np.ndarray) -> list[float]:
    return [
        float(contour[:, 0].min()),
        float(contour[:, 1].min()),
        float(contour[:, 0].max()),
        float(contour[:, 1].max()),
    ]


def _load_anchor(
    session: Session, root: Path, anchor_path: Path
) -> tuple[dict[str, dict[str, Any]], dict[str, Any]]:
    frame = session.store.load_frame(anchor_path, 0, 0)
    states: dict[str, dict[str, Any]] = {}
    raw_measurements: dict[str, Any] = {}
    for level in LEVELS:
        measurement = frame.vertebrae.get(level)
        if measurement is None or measurement.transform is None:
            raise RuntimeError(f"anchor frame {anchor_path.name} has no transform for {level}")
        version = int(measurement.template_version)
        template = _pick_template(session, level, template_version=version)
        if int(template.version) != version:
            raise RuntimeError(
                f"{level}: picked template version {template.version}, expected {version}"
            )
        transform = {
            "cx": float(measurement.transform.cx),
            "cy": float(measurement.transform.cy),
            "lam": float(measurement.transform.lam),
            "phi_deg": float(measurement.transform.phi_deg),
        }
        states[level] = {
            "transform": transform,
            "template": template,
            "sign": int(measurement.sign),
            "template_version": version,
            "template_source": template.source_image,
        }
        raw_measurements[level] = {
            "transform": transform,
            "sign": int(measurement.sign),
            "template_version": version,
            "template_source": template.source_image,
            "template_centroid": [float(v) for v in template.centroid],
            "measurement_centroid": [float(v) for v in measurement.centroid],
        }
    return states, raw_measurements


def _record_from_states(
    states: dict[str, dict[str, Any]],
    *,
    ncc: dict[str, float] | None,
    image_size: tuple[int, int],
    deltas: dict[str, dict[str, float]] | None = None,
) -> dict[str, Any]:
    height, width = image_size
    vertebrae: dict[str, Any] = {}
    contours: dict[str, np.ndarray] = {}
    for level in LEVELS:
        state = states[level]
        transform = state["transform"]
        contour = _contour_for(state["template"], transform)
        contours[level] = contour
        bbox = _bbox(contour)
        centroid_inside = (
            0.0 <= transform["cx"] <= float(width - 1)
            and 0.0 <= transform["cy"] <= float(height - 1)
        )
        bbox_out = (
            bbox[0] < 0.0
            or bbox[1] < 0.0
            or bbox[2] > float(width - 1)
            or bbox[3] > float(height - 1)
        )
        vertebrae[level] = {
            "cx": transform["cx"],
            "cy": transform["cy"],
            "lam": transform["lam"],
            "phi_deg": transform["phi_deg"],
            "ncc": None if ncc is None else float(ncc[level]),
            "template_version": state["template_version"],
            "sign": state["sign"],
            "bbox": bbox,
            "centroid_inside": bool(centroid_inside),
            "bbox_out": bool(bbox_out),
            "delta": None if deltas is None else deltas[level],
        }

    # Ordering (L1 -> L5 should move down the image, i.e. increasing cy).
    order_violations = []
    for upper, lower in zip(LEVELS, LEVELS[1:]):
        cy_upper = vertebrae[upper]["cy"]
        cy_lower = vertebrae[lower]["cy"]
        if cy_upper >= cy_lower:
            order_violations.append(
                {"upper": upper, "lower": lower, "cy_upper": cy_upper, "cy_lower": cy_lower}
            )

    adjacent: dict[str, Any] = {}
    min_scaled_size = None
    severe_overlap_pairs = []
    min_centroid_distance = None
    max_bbox_overlap_ratio = 0.0
    for upper, lower in zip(LEVELS, LEVELS[1:]):
        a = vertebrae[upper]
        b = vertebrae[lower]
        dx = a["cx"] - b["cx"]
        dy = a["cy"] - b["cy"]
        distance = math.hypot(dx, dy)
        min_centroid_distance = distance if min_centroid_distance is None else min(min_centroid_distance, distance)
        size_a = float(states[upper]["template"].linear_size_px) * float(a["lam"])
        size_b = float(states[lower]["template"].linear_size_px) * float(b["lam"])
        pair_min_size = min(size_a, size_b)
        min_scaled_size = pair_min_size if min_scaled_size is None else min(min_scaled_size, pair_min_size)

        ax0, ay0, ax1, ay1 = a["bbox"]
        bx0, by0, bx1, by1 = b["bbox"]
        ix = max(0.0, min(ax1, bx1) - max(ax0, bx0))
        iy = max(0.0, min(ay1, by1) - max(ay0, by0))
        inter_area = ix * iy
        area_a = max(0.0, (ax1 - ax0) * (ay1 - ay0))
        area_b = max(0.0, (bx1 - bx0) * (by1 - by0))
        min_area = min(area_a, area_b)
        overlap_ratio = inter_area / min_area if min_area > 1e-9 else 0.0
        max_bbox_overlap_ratio = max(max_bbox_overlap_ratio, overlap_ratio)
        close = distance < 0.5 * pair_min_size
        severe = overlap_ratio > 0.35 or close
        if severe:
            severe_overlap_pairs.append(
                {
                    "upper": upper,
                    "lower": lower,
                    "centroid_distance": distance,
                    "min_scaled_size": pair_min_size,
                    "bbox_overlap_ratio": overlap_ratio,
                    "close": bool(close),
                }
            )
        adjacent[f"{upper}-{lower}"] = {
            "centroid_distance": distance,
            "bbox_overlap_ratio": overlap_ratio,
            "upper_scaled_size": size_a,
            "lower_scaled_size": size_b,
        }

    return {
        "image_size": [int(width), int(height)],
        "vertebrae": vertebrae,
        "order_ok": not order_violations,
        "order_violations": order_violations,
        "adjacent": adjacent,
        "min_centroid_distance": min_centroid_distance,
        "min_scaled_size": min_scaled_size,
        "max_bbox_overlap_ratio": max_bbox_overlap_ratio,
        "severe_overlap_pairs": severe_overlap_pairs,
    }


def _run_direction(
    *,
    direction: int,
    anchor_index: int,
    images: list[Path],
    anchor_states: dict[str, dict[str, Any]],
    cache: FrameCache,
    image_size: tuple[int, int],
) -> tuple[list[dict[str, Any]], dict[str, Any]]:
    """Track away from the anchor in one direction (direction=+1 or -1)."""
    states = {
        level: {
            "transform": dict(state["transform"]),
            "template": state["template"],
            "sign": state["sign"],
            "template_version": state["template_version"],
            "template_source": state["template_source"],
        }
        for level, state in anchor_states.items()
    }
    frames: list[dict[str, Any]] = []
    anchor_record = _record_from_states(states, ncc=None, image_size=image_size)
    anchor_record["frame"] = images[anchor_index].stem
    anchor_record["index"] = anchor_index
    anchor_record["direction"] = "anchor"
    frames.append(anchor_record)

    previous_image = cache.get(images[anchor_index])
    track_seconds = 0.0
    track_calls = 0
    indices = range(anchor_index + direction, len(images) if direction > 0 else -1, direction)
    for index in indices:
        next_image = cache.get(images[index])
        next_states: dict[str, dict[str, Any]] = {}
        ncc: dict[str, float] = {}
        deltas: dict[str, dict[str, float]] = {}
        for level in LEVELS:
            state = states[level]
            prev_t = state["transform"]
            template = state["template"]
            started = time.perf_counter()
            result, score = track_similarity(
                previous_image,
                next_image,
                template.contour_array(),
                template.centroid_array(),
                [prev_t["cx"], prev_t["cy"], prev_t["lam"], prev_t["phi_deg"]],
            )
            track_seconds += time.perf_counter() - started
            track_calls += 1
            next_transform = {
                "cx": float(result["cx"]),
                "cy": float(result["cy"]),
                "lam": float(result["lam"]),
                "phi_deg": float(result["phi_deg"]),
            }
            dx = next_transform["cx"] - prev_t["cx"]
            dy = next_transform["cy"] - prev_t["cy"]
            dphi = geometry.wrap_deg(next_transform["phi_deg"] - prev_t["phi_deg"])
            scale_rel = next_transform["lam"] / prev_t["lam"] - 1.0 if prev_t["lam"] else 0.0
            deltas[level] = {
                "dx": dx,
                "dy": dy,
                "displacement_px": math.hypot(dx, dy),
                "scale_rel": scale_rel,
                "scale_rel_pct": scale_rel * 100.0,
                "rot_abs_deg": abs(dphi),
            }
            ncc[level] = float(score)
            next_states[level] = {
                "transform": next_transform,
                "template": template,
                "sign": state["sign"],
                "template_version": state["template_version"],
                "template_source": state["template_source"],
            }
        states = next_states
        record = _record_from_states(states, ncc=ncc, image_size=image_size, deltas=deltas)
        record["frame"] = images[index].stem
        record["index"] = index
        record["direction"] = "forward" if direction > 0 else "backward"
        frames.append(record)
        previous_image = next_image
    return frames, {
        "direction": direction,
        "track_calls": track_calls,
        "track_seconds": track_seconds,
    }


def _aggregate_trajectory(frames_by_direction: dict[str, list[dict[str, Any]]]) -> dict[str, Any]:
    ncc_all: list[float] = []
    ncc_by_level: dict[str, list[float]] = {level: [] for level in LEVELS}
    displacement_all: list[float] = []
    scale_change_all: list[float] = []
    rotation_all: list[float] = []
    per_level: dict[str, dict[str, list[float]]] = {
        level: {"ncc": [], "displacement": [], "scale": [], "rotation": []} for level in LEVELS
    }
    anomalies: list[dict[str, Any]] = []
    low_counts = {
        "below_0.30": {"count": 0, "frames": []},
        "below_0.25": {"count": 0, "frames": []},
        "below_0.20": {"count": 0, "frames": []},
    }

    for direction_frames in frames_by_direction.values():
        for record in direction_frames:
            if record["direction"] == "anchor":
                continue
            frame_name = record["frame"]
            for level in LEVELS:
                v = record["vertebrae"][level]
                ncc = float(v["ncc"])
                ncc_all.append(ncc)
                ncc_by_level[level].append(ncc)
                per_level[level]["ncc"].append(ncc)
                for key, threshold in (("below_0.30", 0.30), ("below_0.25", 0.25), ("below_0.20", 0.20)):
                    if ncc < threshold:
                        low_counts[key]["count"] += 1
                        low_counts[key]["frames"].append(
                            {"frame": frame_name, "vertebra": level, "ncc": ncc}
                        )
                delta = v["delta"]
                if not delta:
                    continue
                disp = float(delta["displacement_px"])
                scale_abs = abs(float(delta["scale_rel"]))
                rot_abs = float(delta["rot_abs_deg"])
                displacement_all.append(disp)
                scale_change_all.append(scale_abs)
                rotation_all.append(rot_abs)
                per_level[level]["displacement"].append(disp)
                per_level[level]["scale"].append(scale_abs)
                per_level[level]["rotation"].append(rot_abs)
                if disp > 15.0:
                    anomalies.append(
                        {
                            "type": "displacement_gt_15px",
                            "frame": frame_name,
                            "vertebra": level,
                            "value": disp,
                            "threshold": 15.0,
                        }
                    )
                if rot_abs > 10.0:
                    anomalies.append(
                        {
                            "type": "rotation_gt_10deg",
                            "frame": frame_name,
                            "vertebra": level,
                            "value": rot_abs,
                            "threshold": 10.0,
                        }
                    )
                if scale_abs > 0.15:
                    anomalies.append(
                        {
                            "type": "scale_change_gt_15pct",
                            "frame": frame_name,
                            "vertebra": level,
                            "value": scale_abs * 100.0,
                            "threshold": 15.0,
                        }
                    )

    return {
        "ncc": {
            "overall": _stats(ncc_all),
            "by_level": {level: _stats(values) for level, values in ncc_by_level.items()},
            "low_conf_frame_vertebra_counts": {
                key: {
                    "count": int(value["count"]),
                    "examples": value["frames"][:20],
                }
                for key, value in low_counts.items()
            },
        },
        "step_motion": {
            "displacement_px": {
                "overall": _stats(displacement_all),
                "by_level": {level: _stats(per_level[level]["displacement"]) for level in LEVELS},
            },
            "scale_relative_change": {
                "overall": _stats(scale_change_all),
                "by_level": {level: _stats(per_level[level]["scale"]) for level in LEVELS},
            },
            "rotation_abs_deg": {
                "overall": _stats(rotation_all),
                "by_level": {level: _stats(per_level[level]["rotation"]) for level in LEVELS},
            },
            "anomaly_counts": {
                "displacement_gt_15px": sum(1 for a in anomalies if a["type"] == "displacement_gt_15px"),
                "rotation_gt_10deg": sum(1 for a in anomalies if a["type"] == "rotation_gt_10deg"),
                "scale_change_gt_15pct": sum(1 for a in anomalies if a["type"] == "scale_change_gt_15pct"),
            },
            "anomalies": anomalies,
        },
    }


def _contiguous_ranges(items: list[dict[str, Any]], prefixes: dict[int, str]) -> list[dict[str, Any]]:
    """Group frame records (with numeric index) into contiguous ranges."""
    indices = sorted({int(item["index"]) for item in items})
    if not indices:
        return []
    ranges: list[dict[str, Any]] = []
    start = prev = indices[0]
    for value in indices[1:]:
        if value == prev + 1:
            prev = value
            continue
        ranges.append(
            {
                "start": prefixes[start],
                "end": prefixes[prev],
                "count": prev - start + 1,
            }
        )
        start = prev = value
    ranges.append(
        {"start": prefixes[start], "end": prefixes[prev], "count": prev - start + 1}
    )
    return ranges


def _spatial_checks(
    frames_ordered: list[dict[str, Any]], prefixes: dict[int, str]
) -> dict[str, Any]:
    out_of_image = []
    order_violations = []
    severe_overlaps = []
    min_distance = None
    max_overlap = 0.0
    min_distance_frame = None
    max_overlap_frame = None
    for record in frames_ordered:
        frame_name = record["frame"]
        if not record["order_ok"]:
            order_violations.append(
                {
                    "frame": frame_name,
                    "index": record["index"],
                    "violations": record["order_violations"],
                }
            )
        if record["severe_overlap_pairs"]:
            severe_overlaps.append(
                {
                    "frame": frame_name,
                    "index": record["index"],
                    "pairs": record["severe_overlap_pairs"],
                }
            )
        if min_distance is None or record["min_centroid_distance"] < min_distance:
            min_distance = record["min_centroid_distance"]
            min_distance_frame = frame_name
        if record["max_bbox_overlap_ratio"] > max_overlap:
            max_overlap = record["max_bbox_overlap_ratio"]
            max_overlap_frame = frame_name
        for level in LEVELS:
            v = record["vertebrae"][level]
            if v["bbox_out"] or not v["centroid_inside"]:
                out_of_image.append(
                    {
                        "frame": frame_name,
                        "index": record["index"],
                        "vertebra": level,
                        "bbox": v["bbox"],
                        "bbox_out": v["bbox_out"],
                        "centroid_inside": v["centroid_inside"],
                    }
                )
    return {
        "out_of_image": {
            "count_frame_vertebra": len(out_of_image),
            "affected_frames": sorted({item["frame"] for item in out_of_image}),
            "index_ranges": _contiguous_ranges(out_of_image, prefixes),
            "items": out_of_image[:50],
        },
        "order_violations": {
            "count_frames": len(order_violations),
            "frame_names": [item["frame"] for item in order_violations],
            "index_ranges": _contiguous_ranges(order_violations, prefixes),
            "frames": order_violations[:50],
        },
        "severe_overlap": {
            "count_frames": len(severe_overlaps),
            "frame_names": [item["frame"] for item in severe_overlaps],
            "index_ranges": _contiguous_ranges(severe_overlaps, prefixes),
            "frames": severe_overlaps[:50],
        },
        "min_adjacent_centroid_distance_px": min_distance,
        "min_adjacent_centroid_distance_frame": min_distance_frame,
        "max_adjacent_bbox_overlap_ratio": max_overlap,
        "max_adjacent_bbox_overlap_frame": max_overlap_frame,
    }


def _compute_edge_scores(
    *,
    frames_by_name: dict[str, dict[str, Any]],
    images_by_name: dict[str, Path],
    states_by_level: dict[str, dict[str, Any]],
    sample_names: list[str],
) -> dict[str, Any]:
    samples = []
    for name in sample_names:
        record = frames_by_name.get(name)
        if record is None:
            continue
        gray = load_gray(images_by_name[name])
        by_level: dict[str, float] = {}
        for level in LEVELS:
            v = record["vertebrae"][level]
            contour = _contour_for(
                states_by_level[level]["template"],
                {"cx": v["cx"], "cy": v["cy"], "lam": v["lam"], "phi_deg": v["phi_deg"]},
            )
            by_level[level] = float(edge_score(gray, contour))
        values = list(by_level.values())
        samples.append(
            {
                "frame": name,
                "by_level": by_level,
                "mean": float(sum(values) / len(values)),
                "min": float(min(values)),
            }
        )
    overall_values = [
        value for sample in samples for value in sample["by_level"].values()
    ]
    return {
        "sample_frames": [sample["frame"] for sample in samples],
        "overall": _stats(overall_values),
        "samples": samples,
    }


def _render_key_frames(
    *,
    outdir: Path,
    images_by_name: dict[str, Path],
    frames_by_name: dict[str, dict[str, Any]],
    states_by_level: dict[str, dict[str, Any]],
) -> list[dict[str, Any]]:
    rendered = []
    for name in KEY_FRAMES:
        image_path = images_by_name.get(name)
        record = frames_by_name.get(name)
        if image_path is None or record is None:
            continue
        overlays = []
        ncc_values = []
        for index, level in enumerate(LEVELS):
            v = record["vertebrae"][level]
            template = states_by_level[level]["template"]
            contour = _contour_for(
                template,
                {"cx": v["cx"], "cy": v["cy"], "lam": v["lam"], "phi_deg": v["phi_deg"]},
            )
            angle = geometry.wrap_deg(float(template.endplate.angle_deg) + float(v["phi_deg"]))
            if v["ncc"] is not None:
                ncc_values.append(float(v["ncc"]))
                detail = f"ncc={v['ncc']:.3f}"
            else:
                detail = "anchor"
            overlays.append(
                OverlayShape(
                    label=level,
                    contour=contour,
                    centroid=(float(v["cx"]), float(v["cy"])),
                    angle_deg=angle,
                    sign=int(template.endplate.sign),
                    color=OVERLAY_CANDIDATE_COLORS[index % len(OVERLAY_CANDIDATE_COLORS)],
                    detail=detail,
                    width=2.0,
                )
            )
        mean_ncc = sum(ncc_values) / len(ncc_values) if ncc_values else 1.0
        output_path = outdir / f"overlay_{name}.png"
        result = render_annotation_png(
            image_path,
            overlays,
            grid=True,
            output_path=output_path,
            title=f"{name}  mean_ncc={mean_ncc:.3f}",
            max_size=1200,
        )
        rendered.append(
            {
                "frame": name,
                "path": result["path"],
                "render_size": result["render_size"],
                "mean_ncc": mean_ncc,
            }
        )
    return rendered


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--subject", type=Path, default=DEFAULT_SUBJECT)
    parser.add_argument("--series", default=DEFAULT_SERIES)
    parser.add_argument("--anchor", default=DEFAULT_ANCHOR)
    parser.add_argument("--outdir", type=Path, default=DEFAULT_OUTDIR)
    parser.add_argument("--no-render", action="store_true")
    parser.add_argument("--no-edge", action="store_true")
    args = parser.parse_args()

    subject = args.subject.resolve()
    outdir = args.outdir.resolve()
    outdir.mkdir(parents=True, exist_ok=True)

    series_entries = [s for s in scan_subject(subject) if s.name == args.series]
    if len(series_entries) != 1:
        available = ", ".join(s.name for s in scan_subject(subject))
        raise RuntimeError(f"series {args.series!r} not found; available: {available}")
    series = series_entries[0]
    images = list(series.images)
    images_by_name = {path.stem: path for path in images}
    if args.anchor not in images_by_name:
        raise RuntimeError(f"anchor frame {args.anchor!r} not in series")
    anchor_index = [path.stem for path in images].index(args.anchor)

    session = Session(subject)
    anchor_states, anchor_measurements = _load_anchor(
        session, subject, images_by_name[args.anchor]
    )

    cache = FrameCache(size=2)
    started = time.perf_counter()
    anchor_image = cache.get(images[anchor_index])
    image_size = (int(anchor_image.shape[0]), int(anchor_image.shape[1]))
    forward_frames, forward_meta = _run_direction(
        direction=+1,
        anchor_index=anchor_index,
        images=images,
        anchor_states=anchor_states,
        cache=cache,
        image_size=image_size,
    )
    backward_frames, backward_meta = _run_direction(
        direction=-1,
        anchor_index=anchor_index,
        images=images,
        anchor_states=anchor_states,
        cache=cache,
        image_size=image_size,
    )
    wall_seconds = time.perf_counter() - started

    # Merge frame records by frame name; f0233 is the shared anchor.
    frames_by_name: dict[str, dict[str, Any]] = {}
    for record in backward_frames + forward_frames:
        frames_by_name[record["frame"]] = record
    frames_ordered = [frames_by_name[path.stem] for path in images if path.stem in frames_by_name]

    frames_by_direction = {
        "forward": forward_frames,
        "backward": backward_frames,
    }

    aggregate = _aggregate_trajectory(frames_by_direction)
    per_direction_metrics = {
        key: _aggregate_trajectory({key: frames})
        for key, frames in frames_by_direction.items()
    }
    prefixes = {index: path.stem for index, path in enumerate(images)}
    spatial = _spatial_checks(frames_ordered, prefixes)

    edge_scores = None
    if not args.no_edge:
        sample_names = sorted(
            {
                images[0].stem,
                args.anchor,
                *[images[i].stem for i in range(24, len(images), 25)],
                *[name for name in KEY_FRAMES if name in images_by_name],
            },
            key=lambda name: [path.stem for path in images].index(name),
        )
        edge_scores = _compute_edge_scores(
            frames_by_name=frames_by_name,
            images_by_name=images_by_name,
            states_by_level=anchor_states,
            sample_names=sample_names,
        )

    rendered = []
    if not args.no_render:
        rendered = _render_key_frames(
            outdir=outdir,
            images_by_name=images_by_name,
            frames_by_name=frames_by_name,
            states_by_level=anchor_states,
        )

    track_seconds = forward_meta["track_seconds"] + backward_meta["track_seconds"]
    track_calls = forward_meta["track_calls"] + backward_meta["track_calls"]
    tracked_frames = len(frames_ordered) - 1
    report = {
        "subject": str(subject),
        "series": series.name,
        "anchor": args.anchor,
        "anchor_index": anchor_index,
        "frame_count": len(images),
        "levels": LEVELS,
        "anchor_measurements": anchor_measurements,
        "timing": {
            "wall_seconds_total": wall_seconds,
            "track_seconds_total": track_seconds,
            "forward_track_seconds": forward_meta["track_seconds"],
            "backward_track_seconds": backward_meta["track_seconds"],
            "image_load_seconds_total": cache.load_seconds,
            "image_load_count": cache.load_count,
            "track_calls": track_calls,
            "tracked_frames": tracked_frames,
            "mean_wall_seconds_per_frame": wall_seconds / max(tracked_frames, 1),
            "mean_track_seconds_per_frame": track_seconds / max(tracked_frames, 1),
            "mean_track_seconds_per_call": track_seconds / max(track_calls, 1),
        },
        "metrics": aggregate,
        "metrics_by_direction": per_direction_metrics,
        "spatial_checks": spatial,
        "edge_score_samples": edge_scores,
        "rendered_overlays": rendered,
        "frames": frames_ordered,
    }
    report_path = outdir / "report.json"
    report_path.write_text(
        json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8"
    )

    # Human-readable summary.
    ncc_stats = aggregate["ncc"]["overall"]
    low = aggregate["ncc"]["low_conf_frame_vertebra_counts"]
    disp = aggregate["step_motion"]["displacement_px"]["overall"]
    scale = aggregate["step_motion"]["scale_relative_change"]["overall"]
    rot = aggregate["step_motion"]["rotation_abs_deg"]["overall"]
    print("=" * 72)
    print(f"Full-sequence tracker benchmark: {subject.name} / {series.name}")
    print(f"Frames: {len(images)}  anchor: {args.anchor} (index {anchor_index})")
    print(
        f"Wall: {wall_seconds:.2f}s  track-only: {track_seconds:.2f}s "
        f"({track_seconds / max(tracked_frames, 1):.3f}s/frame, "
        f"{track_seconds / max(track_calls, 1):.4f}s/call)  "
        f"image-load: {cache.load_seconds:.2f}s ({cache.load_count} loads)"
    )
    print("-" * 72)
    print(
        "NCC: mean={mean:.3f} median={median:.3f} p5={p5:.3f} p95={p95:.3f} "
        "min={min:.3f} max={max:.3f}".format(**ncc_stats)
    )
    print(
        "Low NCC frame-vertebra counts: <0.30={0}  <0.25={1}  <0.20={2}".format(
            low["below_0.30"]["count"], low["below_0.25"]["count"], low["below_0.20"]["count"]
        )
    )
    print(
        "Adjacent displacement px: max={max:.2f} p95={p95:.2f} mean={mean:.2f}".format(**disp)
    )
    print(
        "Scale rel change: max={:.2%} p95={:.2%} | Rotation abs deg: max={:.2f} p95={:.2f}".format(
            scale["max"], scale["p95"], rot["max"], rot["p95"]
        )
    )
    print(
        "Anomalies: disp>15px={0} rot>10deg={1} scale>15%={2}".format(
            aggregate["step_motion"]["anomaly_counts"]["displacement_gt_15px"],
            aggregate["step_motion"]["anomaly_counts"]["rotation_gt_10deg"],
            aggregate["step_motion"]["anomaly_counts"]["scale_change_gt_15pct"],
        )
    )
    print(
        f"Out-of-image frame-vertebra: {spatial['out_of_image']['count_frame_vertebra']}; "
        f"order-violation frames: {spatial['order_violations']['count_frames']}; "
        f"severe-overlap frames: {spatial['severe_overlap']['count_frames']}"
    )
    for key in ("forward", "backward"):
        direction_metrics = per_direction_metrics[key]
        dn = direction_metrics["ncc"]["overall"]
        dl = direction_metrics["ncc"]["low_conf_frame_vertebra_counts"]
        dd = direction_metrics["step_motion"]["displacement_px"]["overall"]
        ds = direction_metrics["step_motion"]["scale_relative_change"]["overall"]
        dr = direction_metrics["step_motion"]["rotation_abs_deg"]["overall"]
        da = direction_metrics["step_motion"]["anomaly_counts"]
        print(
            f"  {key}: ncc mean={dn['mean']:.3f} median={dn['median']:.3f} p5={dn['p5']:.3f} "
            f"| low<0.30/0.25/0.20={dl['below_0.30']['count']}/{dl['below_0.25']['count']}/"
            f"{dl['below_0.20']['count']} | disp max={dd['max']:.1f}px p95={dd['p95']:.1f} "
            f"| scale max={ds['max']:.1%} | rot max={dr['max']:.1f}deg "
            f"| anomalies={da['displacement_gt_15px']}/{da['rotation_gt_10deg']}/{da['scale_change_gt_15pct']}"
        )
    print(
        "Severe-overlap ranges: "
        + ", ".join(
            f"{item['start']}..{item['end']} ({item['count']})"
            if item["count"] > 1
            else item["start"]
            for item in spatial["severe_overlap"]["index_ranges"]
        )
    )
    print(
        f"Min adjacent centroid distance: {spatial['min_adjacent_centroid_distance_px']:.1f}px "
        f"({spatial['min_adjacent_centroid_distance_frame']}); "
        f"max bbox overlap ratio: {spatial['max_adjacent_bbox_overlap_ratio']:.3f} "
        f"({spatial['max_adjacent_bbox_overlap_frame']})"
    )
    if edge_scores:
        print(
            "Edge score samples ({n} frames): mean={mean:.4f} median={median:.4f} "
            "min={min:.4f} max={max:.4f}".format(
                n=len(edge_scores["sample_frames"]), **edge_scores["overall"]
            )
        )
        for sample in edge_scores["samples"]:
            print(
                f"  {sample['frame']}: mean={sample['mean']:.4f} "
                + " ".join(f"{lv}={sample['by_level'][lv]:.3f}" for lv in LEVELS)
            )
    if rendered:
        print("Rendered overlays:")
        for item in rendered:
            print(f"  {item['frame']}: {item['path']} (mean_ncc={item['mean_ncc']:.3f})")
    print(f"Report: {report_path}")
    print("=" * 72)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
