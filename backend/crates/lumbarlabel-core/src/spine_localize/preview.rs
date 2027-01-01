//! Overlay preview rendering for localized vertebrae.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use ndarray::Array2;

use crate::imaging::apply_clahe;

use super::geom::LevelGeom;
use super::refine::RefinedPlacement;

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00110, 0b00110],
        '-' => [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
        '=' => [0b00000, 0b00000, 0b11111, 0b00000, 0b11111, 0b00000, 0b00000],
        _ => [0; 7],
    }
}

fn draw_line(
    canvas: &mut RgbImage,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    color: Rgb<u8>,
    thick: i32,
) {
    let (w, h) = (canvas.width() as i32, canvas.height() as i32);
    let mut ix0 = x0.round() as i32;
    let mut iy0 = y0.round() as i32;
    let ix1 = x1.round() as i32;
    let iy1 = y1.round() as i32;
    let dx = (ix1 - ix0).abs();
    let sx = if ix0 < ix1 { 1 } else { -1 };
    let dy = -(iy1 - iy0).abs();
    let sy = if iy0 < iy1 { 1 } else { -1 };
    let mut err = dx + dy;
    loop {
        for oy in -thick..=thick {
            for ox in -thick..=thick {
                let px = ix0 + ox;
                let py = iy0 + oy;
                if px >= 0 && py >= 0 && px < w && py < h {
                    canvas.put_pixel(px as u32, py as u32, color);
                }
            }
        }
        if ix0 == ix1 && iy0 == iy1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            ix0 += sx;
        }
        if e2 <= dx {
            err += dx;
            iy0 += sy;
        }
    }
}

fn draw_text(
    canvas: &mut RgbImage,
    text: &str,
    x0: i32,
    y0: i32,
    color: Rgb<u8>,
    scale: i32,
) {
    let (w, h) = (canvas.width() as i32, canvas.height() as i32);
    let draw_layer = |canvas: &mut RgbImage, color: Rgb<u8>, dx: i32, dy: i32| {
        let mut cx = x0 + dx;
        for ch in text.chars() {
            let glyph = glyph_5x7(ch);
            for (row, bits) in glyph.iter().enumerate() {
                for col in 0..5i32 {
                    if bits & (1 << (4 - col)) == 0 {
                        continue;
                    }
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = cx + col * scale + sx;
                            let py = y0 + dy + row as i32 * scale + sy;
                            if px >= 0 && py >= 0 && px < w && py < h {
                                canvas.put_pixel(px as u32, py as u32, color);
                            }
                        }
                    }
                }
            }
            cx += 6 * scale;
        }
    };
    let shadow = Rgb([0u8, 0, 0]);
    draw_layer(canvas, shadow, 1, 1);
    draw_layer(canvas, color, 0, 0);
}

fn level_color(level: &str) -> Rgb<u8> {
    match level {
        "L1" => Rgb([239, 68, 68]),
        "L2" => Rgb([249, 115, 22]),
        "L3" => Rgb([234, 179, 8]),
        "L4" => Rgb([34, 197, 94]),
        "L5" => Rgb([6, 182, 212]),
        "S1" => Rgb([168, 85, 247]),
        _ => Rgb([255, 255, 255]),
    }
}

pub(super) fn render_preview(
    gray: &[f32],
    w: usize,
    h: usize,
    placements: &[(&str, &LevelGeom, &RefinedPlacement)],
    output_path: &Path,
) -> Result<(), String> {
    let max_dim = 1400.0f64;
    let max_side = w.max(h) as f64;
    let scale = if max_side > max_dim {
        max_dim / max_side
    } else {
        1.0
    };
    let cw = ((w as f64 * scale).round() as u32).max(1);
    let ch = ((h as f64 * scale).round() as u32).max(1);

    // Display-enhanced background (CLAHE on the original grayscale image).
    let mut u8_vals = vec![0u8; w * h];
    for (i, &v) in gray.iter().enumerate() {
        u8_vals[i] = v.clamp(0.0, 255.0) as u8;
    }
    let enhanced: Vec<u8> = match Array2::from_shape_vec((h, w), u8_vals) {
        Ok(arr) => {
            let cl = apply_clahe(&arr, 2.0, 8);
            cl.iter().copied().collect()
        }
        Err(_) => gray.iter().map(|v| v.clamp(0.0, 255.0) as u8).collect(),
    };

    let mut canvas = RgbImage::new(cw, ch);
    for cy in 0..ch {
        let sy = ((cy as f64 + 0.5) / scale - 0.5).clamp(0.0, (h - 1) as f64);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(h - 1);
        let fy = sy - y0 as f64;
        for cx in 0..cw {
            let sx = ((cx as f64 + 0.5) / scale - 0.5).clamp(0.0, (w - 1) as f64);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(w - 1);
            let fx = sx - x0 as f64;
            let top = enhanced[y0 * w + x0] as f64 * (1.0 - fx)
                + enhanced[y0 * w + x1] as f64 * fx;
            let bottom = enhanced[y1 * w + x0] as f64 * (1.0 - fx)
                + enhanced[y1 * w + x1] as f64 * fx;
            let value = (top * (1.0 - fy) + bottom * fy).clamp(0.0, 255.0) as u8;
            canvas.put_pixel(cx, cy, Rgb([value, value, value]));
        }
    }

    let thick = if scale >= 0.75 { 1 } else { 0 };
    let font_scale = if cw >= 1200 { 2 } else { 1 };
    for (level, geom, placement) in placements {
        let color = level_color(level);
        let rad = placement.phi_deg.to_radians();
        let (c, s) = (rad.cos(), rad.sin());
        let mut pts: Vec<(f64, f64)> = Vec::with_capacity(geom.raw_contour.len());
        for p in &geom.raw_contour {
            let rx = p[0] - geom.centroid[0];
            let ry = p[1] - geom.centroid[1];
            let x = (rx * c - ry * s) * placement.lam + placement.cx;
            let y = (rx * s + ry * c) * placement.lam + placement.cy;
            pts.push((x * scale, y * scale));
        }
        if pts.len() >= 2 {
            for i in 0..pts.len() {
                let a = pts[i];
                let b = pts[(i + 1) % pts.len()];
                draw_line(&mut canvas, a.0, a.1, b.0, b.1, color, thick);
            }
        }
        let cx = placement.cx * scale;
        let cy = placement.cy * scale;
        // Center cross.
        draw_line(&mut canvas, cx - 7.0, cy, cx + 7.0, cy, color, thick);
        draw_line(&mut canvas, cx, cy - 7.0, cx, cy + 7.0, color, thick);
        let label = format!("{} {:.2}", level, placement.score);
        let tx = (cx + 8.0).max(2.0) as i32;
        let ty = (cy - 18.0).max(2.0) as i32;
        draw_text(&mut canvas, &label, tx, ty, color, font_scale);
    }

    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create preview dir: {e}"))?;
        }
    }
    let dyn_img = DynamicImage::ImageRgb8(canvas);
    let mut bytes = Vec::new();
    dyn_img
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .map_err(|e| format!("failed to encode preview png: {e}"))?;
    fs::write(output_path, &bytes)
        .map_err(|e| format!("failed to write preview {}: {e}", output_path.display()))?;
    Ok(())
}
