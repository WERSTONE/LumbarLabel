#!/usr/bin/env python3
"""Build the LumbarLabel NSIS installer theme image assets.

The spine/vertebra artwork is derived from the app icon
(`src-tauri/icons/icon.png`), which itself came from annotation masks.
Requires Python 3 with Pillow, numpy and scipy. Run from the repository root:

    python scripts/build_installer_skin.py
"""
from __future__ import annotations

from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter
from scipy import ndimage as ndi

ROOT = Path(__file__).resolve().parent.parent
ICON = ROOT / "src-tauri" / "icons" / "icon.png"
OUT = ROOT / "src-tauri" / "nsis" / "theme" / "lumbarlabel-dark" / "assets"

W, H = 960, 680
CARD_X, CARD_W = 336, 560
CONTENT_X, CONTENT_W = 368, 480
CONTENT_RIGHT = CONTENT_X + CONTENT_W

# Card vertical geometry for each page (centered, content-fit).
CARDS = {
    "config": (177, 326),
    "installing": (142, 396),
    "finish": (166, 348),
    "uninstall": (148, 384),
    "uninstalling": (155, 370),
    "uninstall_finish": (196, 288),
}

BG = (11, 14, 20)                  # #0B0E14
CARD = (21, 25, 34)                # #151922
BORDER = (255, 255, 255, 20)       # rgba(255,255,255,0.08)
TEXT = (245, 247, 250)             # #F5F7FA
MUTED = (154, 164, 178)            # #9AA4B2
ACCENT = (47, 128, 255)            # #2F80FF
SUCCESS = (48, 164, 108)           # #30A46C
DANGER = (229, 72, 77)             # #E5484D


def rgba(hex_color: str, alpha: int = 255) -> tuple[int, int, int, int]:
    v = hex_color.lstrip("#")
    return (int(v[0:2], 16), int(v[2:4], 16), int(v[4:6], 16), alpha)


def rgba_img(rgb: tuple[int, int, int], alpha: np.ndarray) -> Image.Image:
    arr = np.zeros((*alpha.shape, 4), np.uint8)
    arr[..., 0], arr[..., 1], arr[..., 2] = rgb
    arr[..., 3] = (np.clip(alpha, 0.0, 1.0) * 255).astype(np.uint8)
    return Image.fromarray(arr, "RGBA")


def transparent(w: int, h: int) -> Image.Image:
    return Image.new("RGBA", (w, h), (0, 0, 0, 0))


def save(img: Image.Image, name: str) -> None:
    img.save(OUT / name, "PNG", optimize=True)


def vertical_rounded(
    w: int,
    h: int,
    radius: int,
    top: tuple[int, int, int, int],
    bottom: tuple[int, int, int, int],
    border: tuple[int, int, int, int] | None = None,
    border_width: int = 1,
) -> Image.Image:
    aa = 4
    Wp, Hp = w * aa, h * aa
    mask = Image.new("L", (Wp, Hp), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, Wp - 1, Hp - 1], radius=radius * aa, fill=255)
    grad = Image.new("RGBA", (Wp, Hp))
    px = grad.load()
    for y in range(Hp):
        t = y / max(1, Hp - 1)
        c = tuple(int(round(top[i] + (bottom[i] - top[i]) * t)) for i in range(4))
        for x in range(Wp):
            px[x, y] = c
    out = Image.new("RGBA", (Wp, Hp), (0, 0, 0, 0))
    out.paste(grad, (0, 0), mask)
    if border is not None:
        d = ImageDraw.Draw(out)
        bw = border_width * aa
        d.rounded_rectangle([bw // 2, bw // 2, Wp - 1 - bw // 2, Hp - 1 - bw // 2],
                            radius=max(1, radius * aa - bw // 2), outline=border, width=bw)
    return out.resize((w, h), Image.LANCZOS)


def shield_icon(size: int, color: tuple[int, int, int, int]) -> Image.Image:
    aa = 4
    S = size * aa
    im = transparent(S, S)
    d = ImageDraw.Draw(im)
    pts = [
        (S * 0.50, S * 0.08), (S * 0.86, S * 0.22), (S * 0.86, S * 0.50),
        (S * 0.81, S * 0.70), (S * 0.65, S * 0.87), (S * 0.50, S * 0.95),
        (S * 0.35, S * 0.87), (S * 0.19, S * 0.70), (S * 0.14, S * 0.50),
        (S * 0.14, S * 0.22),
    ]
    d.line(pts + [pts[0]], fill=color, width=round(1.35 * aa), joint="curve")
    d.line([(S * 0.31, S * 0.52), (S * 0.45, S * 0.66), (S * 0.71, S * 0.35)],
           fill=color, width=round(1.5 * aa), joint="curve")
    return im.resize((size, size), Image.LANCZOS)


def extract_icon_masks():
    im = Image.open(ICON).convert("RGBA")
    arr = np.array(im).astype(np.float32)
    rgb, alpha = arr[..., :3], arr[..., 3] / 255.0
    lum = 0.2126 * rgb[..., 0] + 0.7152 * rgb[..., 1] + 0.0722 * rgb[..., 2]
    comp = (lum > 100) & (arr[..., 3] > 128)
    lab, n = ndi.label(comp)
    support = ndi.binary_dilation(np.isin(lab, range(1, n + 1)), iterations=2)
    mask = np.clip((lum - 62) / (165 - 62), 0, 1) * support * alpha
    boxes = []
    for idx in range(1, n + 1):
        ys, xs = np.where(lab == idx)
        if len(ys) >= 50:
            boxes.append((ys.min(), xs.min(), xs.max() + 1, ys.max() + 1, idx))
    boxes.sort()
    return im, mask, lab, boxes


def make_hero(mask: np.ndarray) -> Image.Image:
    # Bright white-blue glowing spine, derived from the icon annotation masks.
    crop = mask[48:466, 168:348]
    base = Image.fromarray((crop * 255).astype(np.uint8)).resize((432, 1003), Image.LANCZOS)
    a = np.array(base).astype(np.float32) / 255.0
    h, w = a.shape
    ys = np.linspace(0, 1, h)
    top = np.array([238, 248, 255], np.float32)
    mid = np.array([196, 227, 255], np.float32)
    bot = np.array([150, 205, 255], np.float32)
    col = np.where((ys < 0.55)[:, None],
                   top[None, :] + (mid - top)[None, :] * (ys[:, None] / 0.55),
                   mid[None, :] + (bot - mid)[None, :] * ((ys[:, None] - 0.55) / 0.45))
    out = np.zeros((h, w, 4), np.uint8)
    out[..., :3] = col[:, None, :].astype(np.uint8)
    out[..., 3] = (a * 255).astype(np.uint8)
    core = Image.fromarray(out, "RGBA")
    pad = 90
    canvas = transparent(w + pad * 2, h + pad * 2)
    af = Image.new("L", canvas.size, 0)
    af.paste(core.getchannel("A"), (pad, pad))
    for blur, strength in [(42, 0.85), (15, 0.55)]:
        g = np.array(af.filter(ImageFilter.GaussianBlur(blur))).astype(np.float32) / 255.0 * strength
        canvas.alpha_composite(rgba_img((25, 140, 255), g))
    canvas.alpha_composite(core, (pad, pad))
    cw, ch = canvas.size
    left, top_y = (cw - 480) // 2, (ch - 840) // 2
    return canvas.crop((left, top_y, left + 480, top_y + 840))

def make_background(hero: Image.Image, card_top: int, card_height: int) -> Image.Image:
    yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
    # Full-window base #0B0E14, with a bright blue-lit left brand column.
    base = np.zeros((H, W, 3), np.float32)
    base[:] = BG
    blue_top = np.array([14, 34, 66], np.float32)
    blue_bottom = np.array([7, 14, 27], np.float32)
    t = (yy / H)[..., None]
    blue = blue_top * (1 - t) + blue_bottom * t
    fade = np.clip(1.0 - (xx - 218) / 78.0, 0, 1)[..., None]
    base = base * (1 - fade) + blue * fade
    d = np.sqrt(((xx - 140) / 230.0) ** 2 + ((yy - 336) / 400.0) ** 2)
    glow = np.clip(1 - d, 0, 1) ** 2 * 0.34
    base = base * (1 - glow[..., None]) + np.array([12, 132, 255], np.float32) * glow[..., None]
    bg = Image.fromarray(np.clip(base, 0, 255).astype(np.uint8), "RGB").convert("RGBA")

    # Bright glowing spine silhouette (original concept-A style, full left column).
    hero = hero.resize((380, 665), Image.LANCZOS)
    bg.alpha_composite(hero, (-50, 8))
    arr = np.array(bg).astype(np.float32)
    # Dark scrim over the top-left title bar so the window title and icon stay
    # readable even where the glowing spine passes underneath. Covers roughly
    # y 0..58 and fades out horizontally by x 380, leaving the spine body intact.
    tx = np.clip((380.0 - xx) / 240.0, 0.0, 1.0)
    ty = np.clip((60.0 - yy) / 26.0, 0.0, 1.0)
    tx = tx * tx * (3.0 - 2.0 * tx)
    ty = ty * ty * (3.0 - 2.0 * ty)
    scrim = np.clip(tx * ty * 0.92, 0.0, 0.92)
    arr[..., :3] = arr[..., :3] * (1.0 - scrim[..., None]) + np.array(BG, np.float32) * scrim[..., None]
    bg = Image.fromarray(np.clip(arr, 0, 255).astype(np.uint8), "RGBA")

    # Card shadow + card surface.
    x0, y0 = CARD_X, card_top
    x1, y1 = CARD_X + CARD_W, card_top + card_height
    sh = transparent(W, H)
    mask = Image.new("L", (W, H), 0)
    ImageDraw.Draw(mask).rounded_rectangle([x0, y0, x1, y1], radius=18, fill=255)
    sh.paste(Image.new("RGBA", (W, H), (0, 0, 0, 150)), (0, 14), mask)
    sh = sh.filter(ImageFilter.GaussianBlur(22))
    bg.alpha_composite(sh)
    card = vertical_rounded(CARD_W, card_height, 20, CARD + (255,), CARD + (255,), BORDER, 1)
    bg.alpha_composite(card, (x0, y0))
    return bg.convert("RGB")


def make_buttons() -> None:
    specs = [
        ("btn_primary_start", 84, 34,
         ((74, 144, 255, 255), (47, 128, 255, 255), None),
         ((96, 160, 255, 255), (64, 140, 255, 255), None),
         ((38, 112, 235, 255), (30, 99, 214, 255), None),
         ((44, 58, 78, 180), (32, 44, 62, 180), None)),
        ("btn_primary_finish", 56, 34,
         ((74, 144, 255, 255), (47, 128, 255, 255), None),
         ((96, 160, 255, 255), (64, 140, 255, 255), None),
         ((38, 112, 235, 255), (30, 99, 214, 255), None),
         ((44, 58, 78, 180), (32, 44, 62, 180), None)),
        ("btn_danger_uninstall", 56, 34,
         ((239, 96, 100, 255), (229, 72, 77, 255), None),
         ((244, 114, 117, 255), (235, 84, 88, 255), None),
         ((205, 58, 64, 255), (186, 46, 52, 255), None),
         ((78, 48, 52, 180), (58, 36, 40, 180), None)),
        ("btn_ghost", 56, 34,
         ((255, 255, 255, 14), (255, 255, 255, 14), (255, 255, 255, 24)),
         ((255, 255, 255, 28), (255, 255, 255, 28), (255, 255, 255, 36)),
         ((255, 255, 255, 8), (255, 255, 255, 8), (255, 255, 255, 20)),
         ((255, 255, 255, 7), (255, 255, 255, 7), (255, 255, 255, 16))),
        ("btn_browse", 88, 34,
         ((255, 255, 255, 16), (255, 255, 255, 16), (255, 255, 255, 24)),
         ((255, 255, 255, 28), (255, 255, 255, 28), (255, 255, 255, 36)),
         ((255, 255, 255, 9), (255, 255, 255, 9), (255, 255, 255, 20)),
         ((255, 255, 255, 7), (255, 255, 255, 7), (255, 255, 255, 16))),
    ]
    for prefix, w, h, normal, hot, pushed, disabled in specs:
        for suffix, spec in [("normal", normal), ("hot", hot), ("pushed", pushed), ("disabled", disabled)]:
            save(vertical_rounded(w, h, 10, spec[0], spec[1], spec[2], border_width=1), f"{prefix}_{suffix}.png")


def make_titlebar_buttons() -> None:
    for kind, w, hot_bg, pushed_bg in [
        ("min", 62, (255, 255, 255, 20), (255, 255, 255, 10)),
        ("close", 64, DANGER + (255,), (186, 46, 52, 255)),
    ]:
        aa = 4
        Wp, Hp = w * aa, 50 * aa
        for suffix, bg in [("normal", (0, 0, 0, 0)), ("hot", hot_bg), ("pushed", pushed_bg)]:
            img = Image.new("RGBA", (Wp, Hp), bg)
            d = ImageDraw.Draw(img)
            col = (245, 247, 250, 255) if suffix != "normal" else (209, 218, 230, 235)
            if kind == "min":
                half = 6.2 * aa
                d.line([(Wp / 2 - half, Hp / 2), (Wp / 2 + half, Hp / 2)], fill=col, width=round(1.4 * aa))
            else:
                cx, cy = Wp / 2, Hp / 2
                r = 6.4 * aa
                d.line([(cx - r, cy - r), (cx + r, cy + r)], fill=col, width=round(1.4 * aa))
                d.line([(cx + r, cy - r), (cx - r, cy + r)], fill=col, width=round(1.4 * aa))
            save(img.resize((w, 50), Image.LANCZOS), f"tbtn_{kind}_{suffix}.png")


def make_checkbox_and_rows() -> None:
    cb = 18
    states = [
        ((0, 0, 0, 70), (255, 255, 255, 58), None),
        ((14, 20, 30, 130), (255, 255, 255, 102), None),
        (ACCENT + (255,), ACCENT + (255,), (255, 255, 255, 255)),
        ((72, 143, 255, 255), (72, 143, 255, 255), (255, 255, 255, 255)),
    ]
    sprite = transparent(cb, cb * 4)
    for idx, (bg, border, check_color) in enumerate(states):
        aa = 4
        S = cb * aa
        im = transparent(S, S)
        d = ImageDraw.Draw(im)
        m = 1.5 * aa
        d.rounded_rectangle([m, m, S - m, S - m], radius=5 * aa, fill=bg, outline=border, width=round(1.4 * aa))
        if check_color:
            d.line([(4.5 * aa, 9.3 * aa), (7.6 * aa, 12.4 * aa), (13.5 * aa, 5.6 * aa)],
                   fill=check_color, width=round(2.0 * aa), joint="curve")
        sprite.alpha_composite(im.resize((cb, cb), Image.LANCZOS), (0, idx * cb))
    save(sprite, "checkbox.png")

    save(vertical_rounded(480, 40, 10, (255, 255, 255, 8), (255, 255, 255, 8), (255, 255, 255, 14), 1), "chkrow.png")
    save(vertical_rounded(480, 52, 10, (255, 255, 255, 8), (255, 255, 255, 8), (255, 255, 255, 14), 1), "chkrow_tall.png")
    save(vertical_rounded(480, 64, 12, SUCCESS + (22,), SUCCESS + (22,), SUCCESS + (58,), 1), "keep_bg.png")
    save(vertical_rounded(480, 6, 3, (255, 255, 255, 22), (255, 255, 255, 22)), "progress_bg.png")
    save(vertical_rounded(480, 6, 3, ACCENT + (255,), (90, 169, 255, 255)), "progress_fill.png")


def make_status_dots() -> None:
    # Blue step dot.
    aa = 4
    S = 10 * aa
    img = transparent(S, S)
    d = ImageDraw.Draw(img)
    d.ellipse([2.5 * aa, 2.5 * aa, 7.5 * aa, 7.5 * aa], fill=ACCENT + (255,))
    save(img.resize((10, 10), Image.LANCZOS), "pulse.png")

    # Small green success dot (replaces the oversized success ring).
    img = transparent(S, S)
    d = ImageDraw.Draw(img)
    d.ellipse([1 * aa, 1 * aa, S - 1 * aa, S - 1 * aa], fill=SUCCESS + (255,))
    d.line([(2.8 * aa, 5.2 * aa), (4.5 * aa, 6.9 * aa), (7.3 * aa, 3.4 * aa)],
           fill=(255, 255, 255, 255), width=round(1.35 * aa), joint="curve")
    save(img.resize((10, 10), Image.LANCZOS), "success_dot.png")


def make_step_icons() -> None:
    for name, ring, fill, inner in [
        ("step_done", SUCCESS + (150,), SUCCESS + (32,), "check"),
        ("step_active", ACCENT + (255,), ACCENT + (48,), "dot"),
        ("step_pending", (255, 255, 255, 42), (0, 0, 0, 0), None),
    ]:
        aa = 4
        S = 16 * aa
        im = transparent(S, S)
        d = ImageDraw.Draw(im)
        d.ellipse([1.5 * aa, 1.5 * aa, S - 1.5 * aa, S - 1.5 * aa],
                  outline=ring, width=round(1.1 * aa), fill=fill)
        if inner == "check":
            d.line([(4.8 * aa, 8.1 * aa), (7.1 * aa, 10.4 * aa), (11.3 * aa, 5.4 * aa)],
                   fill=SUCCESS + (255,), width=round(1.7 * aa), joint="curve")
        elif inner == "dot":
            d.ellipse([6.4 * aa, 6.4 * aa, 9.6 * aa, 9.6 * aa], fill=(90, 169, 255, 255))
        save(im.resize((16, 16), Image.LANCZOS), f"{name}.png")


def make_markers(mask: np.ndarray, lab: np.ndarray, boxes) -> None:
    y0, x0, x1, y1, idx = boxes[1]
    sub = np.where(lab == idx, mask, 0.0)
    sub = ndi.binary_dilation(lab == idx, iterations=2) * sub
    crop = sub[max(0, y0 - 10):min(512, y1 + 10), max(0, x0 - 10):min(512, x1 + 10)]
    size = 18
    alpha = np.array(Image.fromarray((crop * 255).astype(np.uint8)).resize((size, size), Image.LANCZOS)).astype(np.float32) / 255.0
    on = np.zeros((size, size, 4), np.uint8)
    on[..., 0], on[..., 1], on[..., 2] = 210, 232, 255
    on[..., 3] = (alpha * 245).astype(np.uint8)
    save(Image.fromarray(on, "RGBA"), "marker_on.png")
    off = np.zeros((size, size, 4), np.uint8)
    off[..., 0], off[..., 1], off[..., 2] = 120, 132, 150
    off[..., 3] = (alpha * 46).astype(np.uint8)
    save(Image.fromarray(off, "RGBA"), "marker_off.png")


def make_shadow() -> None:
    aa = 4
    S = 70 * aa
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle([10 * aa, 10 * aa, S - 10 * aa, S - 10 * aa], radius=11 * aa, fill=255)
    sh = mask.filter(ImageFilter.GaussianBlur(7 * aa))
    img = rgba_img((0, 0, 0), np.array(sh).astype(np.float32) / 255.0 * 0.72)
    save(img.resize((70, 70), Image.LANCZOS), "shadow.png")


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for old in OUT.glob("*.png"):
        old.unlink()
    icon_im, mask, lab, boxes = extract_icon_masks()
    hero = make_hero(mask)
    for name, (top, height) in CARDS.items():
        save(make_background(hero, top, height), f"bg_{name}.png")
    icon_im.resize((24, 24), Image.LANCZOS).save(OUT / "tb_icon.png", optimize=True)
    save(shield_icon(16, (120, 168, 235, 235)), "shield_blue.png")
    save(shield_icon(16, SUCCESS + (235,)), "shield_green.png")
    make_buttons()
    make_titlebar_buttons()
    make_checkbox_and_rows()
    make_status_dots()
    make_step_icons()
    make_markers(mask, lab, boxes)
    make_shadow()
    print(f"Installer theme assets generated in {OUT} ({len(list(OUT.glob('*.png')))} PNG files)")


if __name__ == "__main__":
    main()
