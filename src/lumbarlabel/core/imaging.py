"""Headless image rendering for MCP / LLM visual annotation loops.

Pure Pillow + NumPy: no Qt and no OpenCV required, so the same code can be
used by the desktop app, tests, and an MCP server.
"""
from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime
from functools import lru_cache
import math
import tempfile
from pathlib import Path
from typing import Iterable, Sequence

import numpy as np
from PIL import Image, ImageDraw, ImageEnhance, ImageFilter, ImageFont

from . import geometry


OVERLAY_EXISTING_COLOR = "#22c55e"
OVERLAY_CANDIDATE_COLORS = [
    "#f43f5e",
    "#38bdf8",
    "#f59e0b",
    "#a78bfa",
    "#14b8a6",
    "#e879f9",
    "#facc15",
]


@dataclass
class OverlayShape:
    label: str
    contour: np.ndarray
    centroid: tuple[float, float]
    angle_deg: float
    sign: int
    color: str = "#f43f5e"
    detail: str = ""
    width: float = 2.0
    dashed: bool = False
    draw_arrow: bool = True
    review_state: str = ""
    source: str = ""
    template_version: int | None = None
    endplate_points: Sequence[Sequence[float]] | None = None


def preview_dir() -> Path:
    root = Path(tempfile.gettempdir()) / "lumbarlabel_mcp"
    root.mkdir(parents=True, exist_ok=True)
    try:
        files = sorted(
            root.glob("*.png"), key=lambda p: p.stat().st_mtime, reverse=True
        )
        for old in files[200:]:
            try:
                old.unlink()
            except OSError:
                pass
    except OSError:
        pass
    return root


def load_gray(path: Path | str) -> np.ndarray:
    with Image.open(path) as image:
        return np.asarray(image.convert("L"), dtype=np.float32)


def _integer_shift(image: np.ndarray, dx: int, dy: int) -> np.ndarray:
    """Shift image by integer pixels with edge replication (pure NumPy)."""
    h, w = image.shape
    out = np.empty_like(image)
    if abs(dy) >= h or abs(dx) >= w:
        return image.copy()
    ys_src = np.clip(np.arange(h) - dy, 0, h - 1)
    xs_src = np.clip(np.arange(w) - dx, 0, w - 1)
    out = image[ys_src][:, xs_src]
    return out


def _phase_shift(ref: np.ndarray, moving: np.ndarray) -> tuple[int, int]:
    """Estimate integer translation moving->ref via FFT phase correlation."""
    a = np.asarray(ref, dtype=np.float32)
    b = np.asarray(moving, dtype=np.float32)
    if a.shape != b.shape:
        return 0, 0
    a = a - a.mean()
    b = b - b.mean()
    window = np.outer(np.hanning(a.shape[0]), np.hanning(a.shape[1])).astype(np.float32)
    fa = np.fft.rfft2(a * window)
    fb = np.fft.rfft2(b * window)
    denom = np.abs(fa * np.conj(fb))
    denom[denom < 1e-6] = 1.0
    corr = np.fft.irfft2(fa * np.conj(fb) / denom, s=a.shape)
    y, x = np.unravel_index(int(np.argmax(corr)), corr.shape)
    h, w = a.shape
    if y > h // 2:
        y -= h
    if x > w // 2:
        x -= w
    if abs(x) > w // 4 or abs(y) > h // 4:
        return 0, 0
    return int(-x), int(-y)


@lru_cache(maxsize=8)
def _temporal_average_cached(
    items: tuple[tuple[str, int], ...], target_index: int, window: int
) -> np.ndarray:
    paths = [Path(item[0]) for item in items]
    raw_target = load_gray(paths[target_index])
    try:
        import cv2

        def prep(arr):
            inv = 255.0 - arr if should_invert(arr) else arr
            norm = cv2.normalize(inv, None, 0, 255, cv2.NORM_MINMAX)
            return cv2.GaussianBlur(norm, (5, 5), 1.5).astype(np.uint8)
    except Exception:
        cv2 = None

        def prep(arr):
            inv = 255.0 - arr if should_invert(arr) else arr
            lo, hi = np.percentile(inv, [1.0, 99.0])
            scaled = (inv - lo) * (255.0 / max(hi - lo, 1.0))
            img = Image.fromarray(np.clip(scaled, 0, 255).astype(np.uint8))
            return np.asarray(img.filter(ImageFilter.GaussianBlur(1.5)), dtype=np.uint8)

    ref_prep = prep(raw_target)
    accumulated = raw_target.astype(np.float32)
    count = 1
    start = max(0, target_index - window)
    end = min(len(paths), target_index + window + 1)
    for index in range(start, end):
        if index == target_index:
            continue
        try:
            raw_moving = load_gray(paths[index])
        except OSError:
            continue
        if raw_moving.shape != raw_target.shape:
            continue
        aligned = None
        if cv2 is not None:
            try:
                moving_prep = prep(raw_moving)
                warp = np.eye(2, 3, dtype=np.float32)
                criteria = (cv2.TERM_CRITERIA_EPS | cv2.TERM_CRITERIA_COUNT, 60, 1e-4)
                _, warp = cv2.findTransformECC(
                    ref_prep,
                    moving_prep,
                    warp,
                    cv2.MOTION_EUCLIDEAN,
                    criteria,
                    None,
                    5,
                )
                aligned = cv2.warpAffine(
                    raw_moving,
                    warp,
                    (raw_target.shape[1], raw_target.shape[0]),
                    flags=cv2.INTER_LINEAR + cv2.WARP_INVERSE_MAP,
                    borderMode=cv2.BORDER_REPLICATE,
                )
            except Exception:
                aligned = None
        if aligned is None:
            dx, dy = _phase_shift(ref_prep, prep(raw_moving))
            aligned = _integer_shift(raw_moving, dx, dy)
        accumulated += aligned.astype(np.float32)
        count += 1
    return accumulated / float(max(count, 1))


def temporal_average_gray(
    paths: Sequence[Path | str], target_index: int, window: int
) -> np.ndarray:
    """Average nearby frames aligned to the target frame (image-only denoise)."""
    if window <= 0 or target_index < 0 or target_index >= len(paths):
        return load_gray(paths[target_index])
    start = max(0, target_index - int(window))
    end = min(len(paths), target_index + int(window) + 1)
    items = []
    for index in range(start, end):
        path = Path(paths[index])
        try:
            mtime = path.stat().st_mtime_ns
        except OSError:
            mtime = 0
        items.append((str(path), int(mtime)))
    local_target = target_index - start
    return _temporal_average_cached(tuple(items), local_target, int(window))


def _source_gray(
    image_path: Path | str,
    *,
    temporal_paths: Sequence[Path | str] | None = None,
    temporal_index: int = -1,
    temporal_window: int = 0,
) -> np.ndarray:
    if (
        temporal_paths is not None
        and temporal_window > 0
        and 0 <= temporal_index < len(temporal_paths)
    ):
        try:
            return temporal_average_gray(
                temporal_paths, temporal_index, temporal_window
            )
        except Exception:
            pass
    return load_gray(image_path)


def should_invert(gray: np.ndarray) -> bool:
    """Heuristic polarity detection.

    Low-dose fluoroscopy images in this dataset are stored with bright air and
    dark bone (mostly bright frame), while high-dose images use standard
    X-ray polarity (mostly dark frame).  If the global median is bright we
    invert so bone/soft tissue contrast is consistent across modalities.
    """
    arr = np.asarray(gray, dtype=np.float32)
    if arr.size == 0:
        return False
    # Ignore a thin black border that some sequences contain.
    h, w = arr.shape
    k = max(2, int(min(h, w) * 0.01))
    inner = arr[k:h - k if h > 2 * k else h, k:w - k if w > 2 * k else w]
    if inner.size == 0:
        inner = arr
    return bool(float(np.median(inner)) > 127.0)


def normalize_display(
    gray: np.ndarray,
    invert: bool | None = None,
    enhance: bool = True,
    denoise: bool = False,
) -> tuple[np.ndarray, bool]:
    arr = np.asarray(gray, dtype=np.float32)
    inv = should_invert(arr) if invert is None else bool(invert)
    if inv:
        arr = 255.0 - arr
    if not enhance:
        return np.clip(arr, 0, 255).astype(np.uint8), inv
    lo, hi = np.percentile(arr, [1.0, 99.0])
    if hi - lo > 1.0:
        arr = (arr - lo) * (255.0 / (hi - lo))
    arr = np.clip(arr, 0, 255).astype(np.uint8)
    try:  # CLAHE greatly improves low-dose fluoroscopy when OpenCV is present
        import cv2

        clahe = cv2.createCLAHE(clipLimit=3.2, tileGridSize=(8, 8))
        arr = clahe.apply(arr)
    except Exception:
        pass
    img = Image.fromarray(arr, mode="L")
    if denoise:
        img = img.filter(ImageFilter.GaussianBlur(radius=1.1))
    img = ImageEnhance.Contrast(img).enhance(1.25)
    img = img.filter(
        ImageFilter.UnsharpMask(
            radius=2, percent=24 if denoise else 40, threshold=4
        )
    )
    return np.asarray(img, dtype=np.uint8), inv


def _font(size: int) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    candidates = [
        "C:/Windows/Fonts/msyh.ttc",
        "C:/Windows/Fonts/msyhbd.ttc",
        "C:/Windows/Fonts/arial.ttf",
        "C:/Windows/Fonts/segoeui.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ]
    for candidate in candidates:
        try:
            return ImageFont.truetype(candidate, size)
        except OSError:
            continue
    return ImageFont.load_default()


def _auto_grid_step(width: float, height: float) -> float:
    span = max(width, height)
    if span <= 220:
        return 25.0
    if span <= 520:
        return 50.0
    if span <= 1300:
        return 100.0
    return 200.0


def _draw_dashed_line(
    draw: ImageDraw.ImageDraw,
    a: tuple[float, float],
    b: tuple[float, float],
    fill,
    width: int = 1,
    dash: float = 6.0,
) -> None:
    dx, dy = b[0] - a[0], b[1] - a[1]
    length = math.hypot(dx, dy)
    if length <= 0:
        return
    ux, uy = dx / length, dy / length
    pos = 0.0
    while pos < length:
        end = min(length, pos + dash)
        draw.line(
            [(a[0] + ux * pos, a[1] + uy * pos), (a[0] + ux * end, a[1] + uy * end)],
            fill=fill,
            width=width,
        )
        pos += dash * 2.0


def _draw_arrow(
    draw: ImageDraw.ImageDraw,
    start: tuple[float, float],
    angle_deg: float,
    length: float,
    color,
    width: int = 2,
) -> None:
    theta = math.radians(float(angle_deg))
    ux, uy = math.cos(theta), math.sin(theta)
    tip = (start[0] + ux * length, start[1] + uy * length)
    head = min(max(8.0, length * 0.28), 18.0)
    side = (-uy, ux)
    base = (tip[0] - ux * head, tip[1] - uy * head)
    left = (base[0] + side[0] * head * 0.45, base[1] + side[1] * head * 0.45)
    right = (base[0] - side[0] * head * 0.45, base[1] - side[1] * head * 0.45)
    draw.line([start, base], fill=color, width=width)
    draw.polygon([tip, left, right], fill=color)


def render_annotation_png(
    image_path: Path | str,
    overlays: Iterable[OverlayShape],
    *,
    grid: bool = True,
    grid_step: float | None = None,
    crop_bbox: Sequence[float] | None = None,
    zoom: float | None = None,
    max_size: int = 1200,
    enhance: bool = True,
    denoise: bool = True,
    invert: bool | None = None,
    output_path: Path | str | None = None,
    title: str = "",
    notes: Sequence[str] | None = None,
    markers: Sequence[dict] | None = None,
    temporal_paths: Sequence[Path | str] | None = None,
    temporal_index: int = -1,
    temporal_window: int = 0,
) -> dict:
    """Render an enhanced frame with optional grid, contour overlays and notes."""
    image_path = Path(image_path)
    gray = _source_gray(
        image_path,
        temporal_paths=temporal_paths,
        temporal_index=temporal_index,
        temporal_window=temporal_window,
    )
    height, width = gray.shape
    display, was_inverted = normalize_display(
        gray, invert=invert, enhance=enhance, denoise=denoise
    )

    max_size = max(32, min(4096, int(max_size)))
    if crop_bbox is not None:
        values = [float(v) for v in crop_bbox]
        if len(values) != 4 or not all(math.isfinite(v) for v in values):
            raise ValueError("crop_bbox must contain four finite numbers [x0,y0,x1,y1]")
        x0, y0, x1, y1 = values
        x0 = max(0.0, min(float(width), x0))
        x1 = max(0.0, min(float(width), x1))
        y0 = max(0.0, min(float(height), y0))
        y1 = max(0.0, min(float(height), y1))
        x0, y0, x1, y1 = (
            float(int(round(x0))),
            float(int(round(y0))),
            float(int(round(x1))),
            float(int(round(y1))),
        )
        if x1 <= x0 or y1 <= y0:
            raise ValueError("crop_bbox is empty after clamping to image bounds")
    else:
        x0, y0, x1, y1 = 0.0, 0.0, float(width), float(height)
    view_w, view_h = x1 - x0, y1 - y0

    if zoom is not None:
        if not math.isfinite(float(zoom)):
            raise ValueError("zoom must be finite")
        scale = max(0.05, float(zoom))
    elif crop_bbox is None:
        scale = min(1.0, float(max_size) / max(view_w, view_h, 1.0))
    else:
        scale = min(3.0, float(max_size) / max(view_w, view_h, 1.0))
    # Hard output size cap: never exceed max_size in either dimension,
    # regardless of crop_bbox/zoom inputs.
    scale_cap = float(max_size) / max(view_w, view_h, 1.0)
    scale = max(0.01, min(scale, scale_cap))

    out_w = max(1, min(max_size, int(round(view_w * scale))))
    out_h = max(1, min(max_size, int(round(view_h * scale))))
    crop_img = Image.fromarray(display, mode="L").crop(
        (int(x0), int(y0), int(x1), int(y1))
    )
    crop_img = crop_img.resize((out_w, out_h), Image.Resampling.LANCZOS)
    canvas = crop_img.convert("RGB")
    draw = ImageDraw.Draw(canvas, "RGBA")

    def to_canvas(point: Sequence[float]) -> tuple[float, float]:
        return ((float(point[0]) - x0) * scale, (float(point[1]) - y0) * scale)

    font_small = _font(max(10, min(16, int(round(12 * max(scale, 1.0))))))
    font_tick = _font(11)
    font_label = _font(13)

    step = None
    if grid:
        step = float(grid_step) if grid_step else _auto_grid_step(view_w, view_h)
        grid_color = (56, 189, 248, 80)
        grid_font = font_tick
        label_every = max(1, int(math.ceil(36.0 / max(step * scale, 1e-6))))
        # Vertical lines
        gx = math.ceil(x0 / step) * step
        tick_index = 0
        while gx <= x1 + 1e-6:
            cx = (gx - x0) * scale
            draw.line([(cx, 0), (cx, out_h)], fill=grid_color, width=1)
            if tick_index % label_every == 0:
                label = f"{gx:.0f}"
                bbox = draw.textbbox((0, 0), label, font=grid_font)
                tw, th = bbox[2] - bbox[0], bbox[3] - bbox[1]
                if 0 <= cx <= out_w - tw - 4:
                    draw.rectangle([cx + 1, 1, cx + tw + 5, th + 5], fill=(8, 12, 18, 180))
                    draw.text((cx + 3, 2), label, fill=(186, 230, 253), font=grid_font)
            gx += step
            tick_index += 1
        gy = math.ceil(y0 / step) * step
        tick_index = 0
        while gy <= y1 + 1e-6:
            cy = (gy - y0) * scale
            draw.line([(0, cy), (out_w, cy)], fill=grid_color, width=1)
            if tick_index % label_every == 0:
                label = f"{gy:.0f}"
                bbox = draw.textbbox((0, 0), label, font=grid_font)
                tw, th = bbox[2] - bbox[0], bbox[3] - bbox[1]
                if 0 <= cy <= out_h - th - 4:
                    draw.rectangle([1, cy + 1, tw + 5, cy + th + 5], fill=(8, 12, 18, 180))
                    draw.text((3, cy + 2), label, fill=(186, 230, 253), font=grid_font)
            gy += step
            tick_index += 1

    overlay_summaries = []
    for item in overlays:
        contour = np.asarray(item.contour, dtype=float)
        if len(contour) < 2:
            continue
        pts = [to_canvas(p) for p in contour]
        line_width = max(1, int(round(item.width)))
        if item.dashed:
            for index in range(len(pts)):
                _draw_dashed_line(
                    draw, pts[index], pts[(index + 1) % len(pts)], item.color, line_width
                )
        else:
            draw.line(pts + [pts[0]], fill=item.color, width=line_width, joint="curve")
        cx, cy = to_canvas(item.centroid)
        r = 7.0
        draw.line([(cx - r, cy), (cx + r, cy)], fill=item.color, width=2)
        draw.line([(cx, cy - r), (cx, cy + r)], fill=item.color, width=2)
        bbox = contour.min(axis=0), contour.max(axis=0)
        span = max(float(bbox[1][0] - bbox[0][0]), float(bbox[1][1] - bbox[0][1]))
        arrow_len = max(18.0, span * 0.35) * scale
        if item.draw_arrow:
            directed = geometry.directed_angle_deg(item.angle_deg, item.sign)
            _draw_arrow(draw, (cx, cy), directed, arrow_len, item.color, width=2)
        if item.endplate_points:
            ep = [to_canvas(p) for p in item.endplate_points]
            if len(ep) >= 2:
                draw.line(ep, fill="#fb923c", width=max(3, line_width + 1), joint="curve")
                for tag, point in (("A", ep[0]), ("B", ep[-1])):
                    r_ep = 5.0
                    draw.ellipse(
                        [point[0] - r_ep, point[1] - r_ep, point[0] + r_ep, point[1] + r_ep],
                        fill="#fb923c",
                        outline="#0b0f14",
                    )
                    draw.text(
                        (point[0] + 6.0, point[1] - 14.0),
                        tag,
                        fill="#fdba74",
                        font=font_tick,
                    )

        label = item.label
        if item.detail:
            label = f"{label}  {item.detail}"
        if label:
            tx = max(2.0, min(out_w - 4.0, float(pts[0][0])))
            ty = max(2.0, min(out_h - 18.0, float(min(p[1] for p in pts)) - 20.0))
            box = draw.textbbox((tx, ty), label, font=font_label)
            draw.rectangle(
                [box[0] - 3, box[1] - 2, box[2] + 3, box[3] + 2],
                fill=(8, 12, 18, 190),
            )
            draw.text((tx, ty), label, fill=item.color, font=font_label)
        overlay_summaries.append(
            {
                "label": item.label,
                "detail": item.detail,
                "color": item.color,
                "centroid": [float(item.centroid[0]), float(item.centroid[1])],
                "angle_deg": float(item.angle_deg),
                "sign": int(item.sign),
                "review_state": item.review_state,
                "source": item.source,
                "template_version": item.template_version,
                "endplate_points": (
                    [[float(p[0]), float(p[1])] for p in item.endplate_points]
                    if item.endplate_points
                    else None
                ),
            }
        )

    marker_summaries = []
    for index, marker in enumerate(markers or []):
        try:
            mx = float(marker["x"])
            my = float(marker["y"])
            label = str(marker.get("label", f"P{index + 1}"))
        except (KeyError, TypeError, ValueError):
            continue
        color = str(marker.get("color", "#facc15"))
        px, py = to_canvas((mx, my))
        mr = max(7.0, 9.0 * max(scale, 0.5))
        draw.ellipse([px - mr, py - mr, px + mr, py + mr], outline=color, width=2)
        draw.line([(px - mr * 1.4, py), (px + mr * 1.4, py)], fill=color, width=2)
        draw.line([(px, py - mr * 1.4), (px, py + mr * 1.4)], fill=color, width=2)
        tag_box = draw.textbbox((px + mr + 2, py - mr - 14), label, font=font_label)
        draw.rectangle(
            [tag_box[0] - 3, tag_box[1] - 2, tag_box[2] + 3, tag_box[3] + 2],
            fill=(8, 12, 18, 205),
        )
        draw.text(
            (px + mr + 2, py - mr - 14), label, fill=color, font=font_label
        )
        marker_summaries.append({"label": label, "x": mx, "y": my})

    note_lines = [str(line) for line in (notes or []) if str(line)]
    y_cursor = 6.0
    if title:
        box = draw.textbbox((8, y_cursor), title, font=font_label)
        draw.rectangle([box[0] - 4, box[1] - 2, box[2] + 4, box[3] + 2], fill=(8, 12, 18, 190))
        draw.text((8, y_cursor), title, fill=(248, 250, 252), font=font_label)
        y_cursor = box[3] + 8.0
    for line in note_lines:
        box = draw.textbbox((8, y_cursor), line, font=font_tick)
        draw.rectangle([box[0] - 3, box[1] - 1, box[2] + 3, box[3] + 1], fill=(8, 12, 18, 180))
        draw.text((8, y_cursor), line, fill=(253, 224, 71), font=font_tick)
        y_cursor = box[3] + 6.0

    if output_path is None:
        stamp = datetime.now().strftime("%Y%m%d-%H%M%S-%f")
        output_path = preview_dir() / f"frame_{image_path.stem}_{stamp}.png"
    else:
        output_path = Path(output_path)
        output_path.parent.mkdir(parents=True, exist_ok=True)
    canvas.save(output_path)
    return {
        "path": str(output_path),
        "image_size": [int(width), int(height)],
        "view_bbox": [x0, y0, x1, y1],
        "render_size": [out_w, out_h],
        "scale": float(scale),
        "grid_step": step,
        "inverted": bool(was_inverted),
        "overlays": overlay_summaries,
        "notes": note_lines,
        "markers": marker_summaries,
    }


def render_template_png(
    contour,
    centroid,
    angle_deg: float,
    sign: int,
    *,
    label: str = "",
    detail: str = "",
    output_path: Path | str | None = None,
    size: int = 420,
) -> dict:
    """Render a single template contour for visual inspection by a model."""
    pts = np.asarray(contour, dtype=float)
    if pts.ndim != 2 or len(pts) < 3:
        raise ValueError("template contour needs at least 3 points")
    low = pts.min(axis=0)
    high = pts.max(axis=0)
    span = np.maximum(high - low, 1.0)
    margin = max(span) * 0.18 + 12.0
    world_w = float(span[0] + 2 * margin)
    world_h = float(span[1] + 2 * margin)
    scale = min((size - 20) / world_w, (size - 20) / world_h)
    out_w = max(1, int(round(world_w * scale)))
    out_h = max(1, int(round(world_h * scale)))
    canvas = Image.new("RGB", (out_w, out_h), (11, 17, 24))
    draw = ImageDraw.Draw(canvas, "RGBA")

    def to_canvas(point: Sequence[float]) -> tuple[float, float]:
        return (
            (float(point[0]) - float(low[0]) + margin) * scale,
            (float(point[1]) - float(low[1]) + margin) * scale,
        )

    mapped = [to_canvas(p) for p in pts]
    draw.line(mapped + [mapped[0]], fill="#38bdf8", width=2, joint="curve")
    filled = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    fill_draw = ImageDraw.Draw(filled)
    fill_draw.polygon(mapped, fill=(56, 189, 248, 36))
    canvas.paste(filled, (0, 0), filled)
    cx, cy = to_canvas(centroid)
    draw.line([(cx - 8, cy), (cx + 8, cy)], fill="#f8fafc", width=2)
    draw.line([(cx, cy - 8), (cx, cy + 8)], fill="#f8fafc", width=2)
    directed = geometry.directed_angle_deg(angle_deg, sign)
    arrow_len = max(out_w, out_h) * 0.28
    _draw_arrow(draw, (cx, cy), directed, arrow_len, "#fbbf24", width=2)
    font = _font(13)
    text = label or "template"
    if detail:
        text += f"  {detail}"
    box = draw.textbbox((10, 8), text, font=font)
    draw.rectangle([box[0] - 4, box[1] - 2, box[2] + 4, box[3] + 2], fill=(8, 12, 18, 190))
    draw.text((10, 8), text, fill="#e2e8f0", font=font)
    if output_path is None:
        stamp = datetime.now().strftime("%Y%m%d-%H%M%S-%f")
        output_path = preview_dir() / f"template_{stamp}.png"
    else:
        output_path = Path(output_path)
        output_path.parent.mkdir(parents=True, exist_ok=True)
    canvas.save(output_path)
    return {
        "path": str(output_path),
        "render_size": [out_w, out_h],
        "scale": float(scale),
        "centroid": [float(centroid[0]), float(centroid[1])],
        "angle_deg": float(angle_deg),
        "sign": int(sign),
    }

def _wrap_text_lines(
    draw: ImageDraw.ImageDraw,
    lines: Sequence[str],
    font: ImageFont.ImageFont,
    max_width: float,
) -> list[str]:
    wrapped: list[str] = []
    for raw in lines:
        text = str(raw)
        if not text:
            continue
        if draw.textlength(text, font=font) <= max_width:
            wrapped.append(text)
            continue
        current = ""
        for char in text:
            trial = current + char
            if current and draw.textlength(trial, font=font) > max_width:
                wrapped.append(current)
                current = char
            else:
                current = trial
        if current:
            wrapped.append(current)
    return wrapped


def render_vertebra_workspace(
    image_path: Path | str,
    overlays: Iterable[OverlayShape],
    *,
    template_contour,
    template_centroid,
    template_angle_deg: float,
    template_sign: int,
    template_label: str = "",
    template_detail: str = "",
    crop_bbox: Sequence[float] | None = None,
    zoom: float | None = None,
    grid: bool = True,
    grid_step: float | None = 25.0,
    max_size: int = 1200,
    enhance: bool = True,
    denoise: bool = True,
    invert: bool | None = None,
    output_path: Path | str | None = None,
    header_lines: Sequence[str] = (),
    temporal_paths: Sequence[Path | str] | None = None,
    temporal_index: int = -1,
    temporal_window: int = 0,
) -> dict:
    """Compose a single-vertebra visual workspace image.

    The left sidebar shows the template contour preview; the right panel is
    the zoomed local crop with overlays and original-pixel grid.  Header text
    carries resolved parameters and existing-annotation status.  The final
    composite is downscaled if needed so neither dimension exceeds
    ``max_size``.
    """
    image_path = Path(image_path)
    max_size = max(64, min(4096, int(max_size)))
    if grid_step is not None:
        step = float(grid_step)
        if not math.isfinite(step) or step <= 0:
            raise ValueError("grid_step must be a positive finite number")
        grid_step = step
    if zoom is not None:
        zoom_f = float(zoom)
        if not math.isfinite(zoom_f) or zoom_f <= 0:
            raise ValueError("zoom must be a positive finite number")
        zoom = zoom_f

    pad = 12
    gap = 12
    sidebar_w = min(330, max(170, int(max_size * 0.27)))
    main_budget = max(80, max_size - sidebar_w - 2 * pad - gap)
    tpl_size = max(64, min(sidebar_w - 2 * pad, 300))
    header_font = _font(14)

    with tempfile.TemporaryDirectory(prefix="lumbarlabel_ws_") as temp_dir:
        temp_path = Path(temp_dir)
        main_meta = render_annotation_png(
            image_path,
            overlays,
            grid=grid,
            grid_step=grid_step,
            crop_bbox=crop_bbox,
            zoom=zoom,
            max_size=main_budget,
            enhance=enhance,
            denoise=denoise,
            invert=invert,
            output_path=temp_path / "main.png",
            title="",
            temporal_paths=temporal_paths,
            temporal_index=temporal_index,
            temporal_window=temporal_window,
        )
        render_template_png(
            template_contour,
            template_centroid,
            float(template_angle_deg),
            int(template_sign),
            label=template_label,
            detail=template_detail,
            output_path=temp_path / "template.png",
            size=tpl_size,
        )
        with Image.open(temp_path / "main.png") as im:
            main_img = im.convert("RGB")
        with Image.open(temp_path / "template.png") as im:
            tpl_img = im.convert("RGB")

    measure_draw = ImageDraw.Draw(Image.new("RGB", (1, 1)))
    wrapped = _wrap_text_lines(
        measure_draw, header_lines, header_font, max(120, max_size - 2 * pad)
    )
    line_h = 19
    header_h = (len(wrapped) * line_h + 8) if wrapped else 0
    body_h = max(main_img.height, tpl_img.height)
    canvas_w = pad * 2 + sidebar_w + gap + main_img.width
    canvas_h = pad * 2 + header_h + body_h
    canvas = Image.new("RGB", (max(1, canvas_w), max(1, canvas_h)), (11, 17, 24))
    draw = ImageDraw.Draw(canvas)

    y_cursor = float(pad)
    for index, line in enumerate(wrapped):
        color = (248, 250, 252) if index == 0 else (203, 213, 225)
        draw.text((pad, y_cursor), line, fill=color, font=header_font)
        y_cursor += line_h

    body_top = pad + header_h
    tpl_x = pad + max(0, (sidebar_w - tpl_img.width) // 2)
    tpl_y = body_top + max(0, (body_h - tpl_img.height) // 2)
    main_x = pad + sidebar_w + gap
    main_y = body_top + max(0, (body_h - main_img.height) // 2)
    draw.rectangle(
        [pad, body_top, pad + sidebar_w, body_top + body_h],
        outline=(51, 65, 85),
        width=1,
    )
    draw.rectangle(
        [main_x - 1, body_top, main_x + main_img.width, body_top + main_img.height + 1],
        outline=(51, 65, 85),
        width=1,
    )
    canvas.paste(tpl_img, (tpl_x, tpl_y))
    canvas.paste(main_img, (main_x, main_y))

    if max(canvas.size) > max_size:
        scale = max_size / float(max(canvas.size))
        canvas = canvas.resize(
            (
                max(1, int(round(canvas.width * scale))),
                max(1, int(round(canvas.height * scale))),
            ),
            Image.Resampling.LANCZOS,
        )

    if output_path is None:
        stamp = datetime.now().strftime("%Y%m%d-%H%M%S-%f")
        output_path = preview_dir() / f"vertebra_{image_path.stem}_{stamp}.png"
    else:
        output_path = Path(output_path)
        output_path.parent.mkdir(parents=True, exist_ok=True)
    canvas.save(output_path)
    return {
        "path": str(output_path),
        "render_size": [int(canvas.width), int(canvas.height)],
        "main_render_size": [int(main_img.width), int(main_img.height)],
        "template_render_size": [int(tpl_img.width), int(tpl_img.height)],
        "view_bbox": main_meta["view_bbox"],
        "scale": float(main_meta["scale"]),
        "grid_step": main_meta["grid_step"],
        "inverted": bool(main_meta["inverted"]),
        "overlays": main_meta["overlays"],
        "header_lines": wrapped,
    }


def render_grid_png(
    image_path: Path | str,
    *,
    bbox: Sequence[float] | None = None,
    rows: int = 4,
    cols: int = 4,
    max_size: int = 900,
    enhance: bool = True,
    denoise: bool = True,
    invert: bool | None = None,
    output_path: Path | str | None = None,
    title: str = "",
    temporal_paths: Sequence[Path | str] | None = None,
    temporal_index: int = -1,
    temporal_window: int = 0,
) -> dict:
    """Render a cropped region with a labeled coarse-to-fine grid.

    Cell ids are ``A1, A2, ...`` (row letter starting at A, column number
    starting at 1).  The returned metadata includes each cell's original-image
    bbox, so a model can pick a cell and call render_grid again with that bbox
    to zoom in recursively.
    """
    if isinstance(rows, bool) or isinstance(cols, bool):
        raise ValueError("rows and cols must be integers")
    rows_i = int(rows)
    cols_i = int(cols)
    if rows_i < 1 or rows_i > 12 or cols_i < 1 or cols_i > 12:
        raise ValueError("rows and cols must be between 1 and 12")
    image_path = Path(image_path)
    gray = _source_gray(
        image_path,
        temporal_paths=temporal_paths,
        temporal_index=temporal_index,
        temporal_window=temporal_window,
    )
    height, width = gray.shape
    if bbox is None:
        x0, y0, x1, y1 = 0.0, 0.0, float(width), float(height)
    else:
        values = [float(v) for v in bbox]
        if len(values) != 4 or not all(math.isfinite(v) for v in values):
            raise ValueError("bbox must contain four finite numbers [x0,y0,x1,y1]")
        x0, y0, x1, y1 = values
        x0 = max(0.0, min(float(width), x0))
        x1 = max(0.0, min(float(width), x1))
        y0 = max(0.0, min(float(height), y0))
        y1 = max(0.0, min(float(height), y1))
        x0, y0, x1, y1 = (
            float(int(round(x0))),
            float(int(round(y0))),
            float(int(round(x1))),
            float(int(round(y1))),
        )
        if x1 <= x0 or y1 <= y0:
            raise ValueError("bbox is empty after clamping to image bounds")
    view_w, view_h = x1 - x0, y1 - y0
    max_size = max(64, min(2048, int(max_size)))
    scale = min(6.0, float(max_size) / max(view_w, view_h, 1.0))
    scale = max(0.01, min(scale, float(max_size) / max(view_w, view_h, 1.0)))
    out_w = max(1, min(max_size, int(round(view_w * scale))))
    out_h = max(1, min(max_size, int(round(view_h * scale))))
    display, was_inverted = normalize_display(
        gray, invert=invert, enhance=enhance, denoise=denoise
    )
    crop = Image.fromarray(display, mode="L").crop((int(x0), int(y0), int(x1), int(y1)))
    crop = crop.resize((out_w, out_h), Image.Resampling.LANCZOS)
    canvas = crop.convert("RGB")
    draw = ImageDraw.Draw(canvas, "RGBA")

    def to_canvas_x(x: float) -> float:
        return (x - x0) * scale

    def to_canvas_y(y: float) -> float:
        return (y - y0) * scale

    line_color = (56, 189, 248, 120)
    for col in range(cols_i + 1):
        x = x0 + view_w * col / cols_i
        px = to_canvas_x(x)
        draw.line([(max(0, px), 0), (min(out_w, px), out_h)], fill=line_color, width=2 if col in (0, cols_i) else 1)
    for row in range(rows_i + 1):
        y = y0 + view_h * row / rows_i
        py = to_canvas_y(y)
        draw.line([(0, max(0, py)), (out_w, min(out_h, py))], fill=line_color, width=2 if row in (0, rows_i) else 1)

    font_cell = _font(max(14, min(24, int(round(16 * max(scale, 1.0))))))
    font_tick = _font(11)
    cells = []
    for row in range(rows_i):
        for col in range(cols_i):
            cell_id = f"{chr(ord('A') + row)}{col + 1}"
            cell_bbox = [
                round(x0 + view_w * col / cols_i, 3),
                round(y0 + view_h * row / rows_i, 3),
                round(x0 + view_w * (col + 1) / cols_i, 3),
                round(y0 + view_h * (row + 1) / rows_i, 3),
            ]
            cx = (cell_bbox[0] + cell_bbox[2]) / 2.0 - x0
            cy = (cell_bbox[1] + cell_bbox[3]) / 2.0 - y0
            px, py = cx * scale, cy * scale
            text_box = draw.textbbox((0, 0), cell_id, font=font_cell)
            tw, th = text_box[2] - text_box[0], text_box[3] - text_box[1]
            draw.rectangle(
                [px - tw / 2 - 4, py - th / 2 - 3, px + tw / 2 + 4, py + th / 2 + 3],
                fill=(8, 12, 18, 190),
                outline=(56, 189, 248, 180),
                width=1,
            )
            draw.text(
                (px - tw / 2, py - th / 2 - 1),
                cell_id,
                fill=(248, 250, 252),
                font=font_cell,
            )
            cells.append(
                {
                    "id": cell_id,
                    "row": row,
                    "col": col,
                    "bbox": cell_bbox,
                    "center": [
                        round((cell_bbox[0] + cell_bbox[2]) / 2.0, 3),
                        round((cell_bbox[1] + cell_bbox[3]) / 2.0, 3),
                    ],
                }
            )
    # Axis coordinate labels at top-left (cell boundary values)
    for col in range(cols_i + 1):
        x = x0 + view_w * col / cols_i
        label = f"{x:.0f}"
        box = draw.textbbox((0, 0), label, font=font_tick)
        tw, th = box[2] - box[0], box[3] - box[1]
        px = to_canvas_x(x)
        if 0 <= px <= out_w - tw - 3:
            draw.rectangle([px + 1, out_h - th - 5, px + tw + 4, out_h - 1], fill=(8, 12, 18, 170))
            draw.text((px + 2, out_h - th - 4), label, fill=(186, 230, 253), font=font_tick)
    for row in range(rows_i + 1):
        y = y0 + view_h * row / rows_i
        label = f"{y:.0f}"
        box = draw.textbbox((0, 0), label, font=font_tick)
        tw, th = box[2] - box[0], box[3] - box[1]
        py = to_canvas_y(y)
        if 0 <= py <= out_h - th - 3:
            draw.rectangle([1, py + 1, tw + 5, py + th + 4], fill=(8, 12, 18, 170))
            draw.text((3, py + 2), label, fill=(186, 230, 253), font=font_tick)
    if title:
        box = draw.textbbox((8, 6), title, font=font_tick)
        draw.rectangle([box[0] - 3, box[1] - 2, box[2] + 3, box[3] + 2], fill=(8, 12, 18, 190))
        draw.text((8, 6), title, fill=(248, 250, 252), font=font_tick)
    if output_path is None:
        stamp = datetime.now().strftime("%Y%m%d-%H%M%S-%f")
        output_path = preview_dir() / f"grid_{image_path.stem}_{stamp}.png"
    else:
        output_path = Path(output_path)
        output_path.parent.mkdir(parents=True, exist_ok=True)
    canvas.save(output_path)
    return {
        "path": str(output_path),
        "image_size": [int(width), int(height)],
        "view_bbox": [x0, y0, x1, y1],
        "render_size": [out_w, out_h],
        "scale": float(scale),
        "rows": rows_i,
        "cols": cols_i,
        "cells": cells,
        "inverted": bool(was_inverted),
    }


def render_contact_sheet(
    cards: Sequence[tuple[Path | str, str]],
    *,
    columns: int = 3,
    tile_size: int = 360,
    max_size: int = 1100,
    output_path: Path | str | None = None,
    title: str = "",
) -> dict:
    """Compose pre-rendered preview cards into a labeled contact sheet."""
    if not cards:
        raise ValueError("cards must not be empty")
    cols = max(1, min(int(columns), len(cards)))
    rows = (len(cards) + cols - 1) // cols
    tiles = []
    for path, label in cards:
        with Image.open(path) as im:
            image = im.convert("RGB")
        scale = min(tile_size / max(image.width, 1), tile_size / max(image.height, 1))
        image = image.resize(
            (max(1, int(round(image.width * scale))), max(1, int(round(image.height * scale)))),
            Image.Resampling.LANCZOS,
        )
        tiles.append((image, str(label)))
    cell_w = tile_size + 12
    label_h = 20
    cell_h = tile_size + label_h + 16
    header_h = 26 if title else 0
    canvas = Image.new("RGB", (cols * cell_w + 8, rows * cell_h + 8 + header_h), (11, 17, 24))
    draw = ImageDraw.Draw(canvas)
    font = _font(13)
    if title:
        draw.text((10, 6), title, fill=(248, 250, 252), font=font)
    for index, (image, label) in enumerate(tiles):
        row, col = divmod(index, cols)
        x0 = 8 + col * cell_w
        y0 = 8 + header_h + row * cell_h
        canvas.paste(image, (x0, y0))
        draw.rectangle([x0 - 1, y0 - 1, x0 + image.width, y0 + image.height], outline=(51, 65, 85))
        draw.text((x0 + 2, y0 + image.height + 3), label, fill=(226, 232, 240), font=font)
    if max(canvas.size) > max_size:
        factor = max_size / float(max(canvas.size))
        canvas = canvas.resize(
            (max(1, int(round(canvas.width * factor))), max(1, int(round(canvas.height * factor)))),
            Image.Resampling.LANCZOS,
        )
    if output_path is None:
        stamp = datetime.now().strftime("%Y%m%d-%H%M%S-%f")
        output_path = preview_dir() / f"atlas_{stamp}.png"
    else:
        output_path = Path(output_path)
        output_path.parent.mkdir(parents=True, exist_ok=True)
    canvas.save(output_path)
    return {
        "path": str(output_path),
        "render_size": [canvas.width, canvas.height],
        "tiles": len(tiles),
    }


def load_tracking_image(path: Path | str, *, enhance: bool = True) -> np.ndarray:
    """Load a normalized grayscale frame for tracking (uint8, 0..255)."""
    gray = load_gray(path)
    display, _ = normalize_display(gray, invert=None, enhance=enhance)
    return np.asarray(display, dtype=np.uint8)
