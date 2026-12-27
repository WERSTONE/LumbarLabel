"""Headless image rendering for MCP / LLM visual annotation loops.

Pure Pillow + NumPy: no Qt and no OpenCV required, so the same code can be
used by the desktop app, tests, and an MCP server.
"""
from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime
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

        clahe = cv2.createCLAHE(clipLimit=2.2, tileGridSize=(8, 8))
        arr = clahe.apply(arr)
    except Exception:
        pass
    img = Image.fromarray(arr, mode="L")
    img = ImageEnhance.Contrast(img).enhance(1.25)
    img = img.filter(ImageFilter.UnsharpMask(radius=2, percent=40, threshold=4))
    return np.asarray(img, dtype=np.uint8), inv


def _font(size: int) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    candidates = [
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
    invert: bool | None = None,
    output_path: Path | str | None = None,
    title: str = "",
    notes: Sequence[str] | None = None,
) -> dict:
    """Render an enhanced frame with optional grid, contour overlays and notes."""
    image_path = Path(image_path)
    gray = load_gray(image_path)
    height, width = gray.shape
    display, was_inverted = normalize_display(gray, invert=invert, enhance=enhance)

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
        # Vertical lines
        gx = math.ceil(x0 / step) * step
        while gx <= x1 + 1e-6:
            cx = (gx - x0) * scale
            draw.line([(cx, 0), (cx, out_h)], fill=grid_color, width=1)
            label = f"{gx:.0f}"
            bbox = draw.textbbox((0, 0), label, font=grid_font)
            tw, th = bbox[2] - bbox[0], bbox[3] - bbox[1]
            if 0 <= cx <= out_w - tw - 4:
                draw.rectangle([cx + 1, 1, cx + tw + 5, th + 5], fill=(8, 12, 18, 180))
                draw.text((cx + 3, 2), label, fill=(186, 230, 253), font=grid_font)
            gx += step
        gy = math.ceil(y0 / step) * step
        while gy <= y1 + 1e-6:
            cy = (gy - y0) * scale
            draw.line([(0, cy), (out_w, cy)], fill=grid_color, width=1)
            label = f"{gy:.0f}"
            bbox = draw.textbbox((0, 0), label, font=grid_font)
            tw, th = bbox[2] - bbox[0], bbox[3] - bbox[1]
            if 0 <= cy <= out_h - th - 4:
                draw.rectangle([1, cy + 1, tw + 5, cy + th + 5], fill=(8, 12, 18, 180))
                draw.text((3, cy + 2), label, fill=(186, 230, 253), font=grid_font)
            gy += step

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
            }
        )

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

def load_tracking_image(path: Path | str, *, enhance: bool = True) -> np.ndarray:
    """Load a normalized grayscale frame for tracking (uint8, 0..255)."""
    gray = load_gray(path)
    display, _ = normalize_display(gray, invert=None, enhance=enhance)
    return np.asarray(display, dtype=np.uint8)
