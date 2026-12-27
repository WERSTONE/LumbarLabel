from pathlib import Path

import numpy as np
from PIL import Image

from lumbarlabel.core import imaging
from lumbarlabel.core.imaging import OverlayShape


def _save_gray(path: Path, data: np.ndarray) -> Path:
    Image.fromarray(data.astype(np.uint8), mode="L").save(path)
    return path


def test_should_invert_detects_bright_fluoroscopy_polarity(tmp_path: Path):
    dark = np.full((80, 100), 20, dtype=np.uint8)
    bright = np.full((80, 100), 230, dtype=np.uint8)
    assert imaging.should_invert(dark) is False
    assert imaging.should_invert(bright) is True
    out, inverted = imaging.normalize_display(bright, invert=None, enhance=False)
    assert inverted is True
    assert out.mean() < 120


def test_render_annotation_png_draws_overlay_and_metadata(tmp_path: Path):
    image = _save_gray(tmp_path / "frame.png", np.full((120, 160), 25, dtype=np.uint8))
    overlay = OverlayShape(
        label="L3",
        contour=np.array([[30, 30], [80, 30], [80, 90], [30, 90]], dtype=float),
        centroid=(55.0, 60.0),
        angle_deg=5.0,
        sign=-1,
        color="#f43f5e",
        detail="lam=0.35",
    )
    out = tmp_path / "render.png"
    meta = imaging.render_annotation_png(
        image,
        [overlay],
        grid=True,
        crop_bbox=[0, 0, 160, 120],
        zoom=1.0,
        output_path=out,
    )
    assert out.exists()
    assert meta["render_size"] == [160, 120]
    assert meta["grid_step"] == 25.0
    assert meta["overlays"][0]["label"] == "L3"
    raw = np.asarray(Image.open(image).convert("RGB"), dtype=int)
    rendered = np.asarray(Image.open(out).convert("RGB"), dtype=int)
    assert rendered.shape == raw.shape
    assert np.abs(rendered - raw).sum() > 0


def test_render_template_png_creates_preview(tmp_path: Path):
    out = tmp_path / "tpl.png"
    meta = imaging.render_template_png(
        [[0, 0], [100, 0], [100, 60], [0, 60]],
        (50.0, 30.0),
        12.0,
        -1,
        label="L2",
        detail="v1",
        output_path=out,
    )
    assert out.exists()
    assert meta["render_size"][0] > 0 and meta["render_size"][1] > 0


def test_temporal_average_reduces_noise(tmp_path: Path):
    import numpy as np

    rng = np.random.default_rng(7)
    base = np.full((64, 64), 100.0)
    base[20:44, 20:44] = 180.0
    paths = []
    for index in range(5):
        noisy = np.clip(base + rng.normal(0, 25, size=base.shape), 0, 255).astype(np.uint8)
        path = tmp_path / f"f{index}.png"
        Image.fromarray(noisy, mode="L").save(path)
        paths.append(path)
    target = np.asarray(Image.open(paths[2]), dtype=float)
    averaged = imaging.temporal_average_gray(paths, 2, 2)
    assert averaged.shape == base.shape
    assert float(np.std(averaged - base)) < float(np.std(target - base))
    # Cached second call returns same result
    again = imaging.temporal_average_gray(paths, 2, 2)
    assert np.allclose(averaged, again)
