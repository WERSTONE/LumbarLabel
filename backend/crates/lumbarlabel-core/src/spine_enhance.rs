//! Bone-enhanced / spine-masked image rendering.
//!
//! Rust port of the validated classical bone-enhancement prototype
//! (`enhance_lib.py`, scheme S4 `boneonly` / S3 `spineband` / S5 grid).
//!
//! Pipeline (default `BoneEnhanceOptions::default()` = S4):
//!   auto polarity detection + inversion
//!   -> burn-in annotation masking + 2%..98% percentile normalisation
//!   -> strong bilateral denoise
//!   -> auto spine band ROI (torso segmentation + row extents + lumbar prior)
//!   -> downsampled elliptical white top-hat (bone extraction)
//!   -> local contrast term + in-band percentile normalisation
//!   -> soft bone-response gating (suppress soft tissue inside the band)
//!   -> CLAHE + gamma + unsharp + light bilateral
//!   -> auto exposure inside the band
//!   -> outside band pure black (S4) or 6% silhouette (S3)
//!   -> optional coordinate grid/ruler (S5)
//!
//! All operations are deterministic classical filters; no model, no network,
//! no ground-truth dependency. Output keeps the input resolution (unless a
//! `max_size` is explicitly requested), so pixel coordinates map 1:1.

use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::time::Instant;

use image::{DynamicImage, GrayImage, ImageFormat};
use ndarray::Array2;
use serde_json::{json, Value};

use crate::imaging::{apply_clahe, load_gray};
use crate::paths::{ensure_within, resolve_subject};
use crate::series::{resolve_frame, resolve_series};

// ---------------------------------------------------------------------------
// Public options / API
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct BoneEnhanceOptions {
    /// true: S4 带外纯黑（推荐）；false: 保留轻微剪影（S3）
    pub spine_mask: bool,
    /// 叠加坐标网格/标尺（S5 风格，便于 VLM 读取坐标；默认 false）
    pub grid: bool,
    /// 可选：缩小输出最大边（None/0 = 原尺寸 1:1，推荐保持原尺寸保证坐标可复用）
    pub max_size: Option<u32>,
}

impl Default for BoneEnhanceOptions {
    fn default() -> Self {
        Self {
            spine_mask: true,
            grid: false,
            max_size: None,
        }
    }
}

const SPINE_CENTER_FRAC: f64 = 0.48;
const SPINE_HALF_WIDTH_FRAC: f64 = 0.15;
const SPINE_FEATHER_FRAC: f64 = 0.035;
const SPINE_Y_FADE_IN: (f64, f64) = (0.16, 0.23);
const SPINE_Y_FADE_OUT: (f64, f64) = (0.89, 0.935);

/// 读取 subject/series/frame 原图，生成骨增强/脊柱隔离 PNG 到 output_path。
///
/// 返回 JSON:
/// ```json
/// {
///   "ok": true, "subject": "...", "series": "...", "frame": "...",
///   "width": w, "height": h, "polarity": 1|-1,
///   "elapsed_ms": u64,
///   "spine_band": {"center_x":..., "half_width":..., "y_fade_in":[...], "y_fade_out":[...]},
///   "options": {"spine_mask":true,"grid":false,...}
/// }
/// ```
///
/// polarity: `1` = normal display (bone bright), `-1` = inverted low-dose
/// display (air bright, bone dark; auto-inverted before enhancement).
pub fn render_bone_enhanced(
    subject_name: &str,
    series_name: &str,
    frame_name: &str,
    data_root: Option<&Path>,
    output_path: &Path,
    options: &BoneEnhanceOptions,
) -> Result<Value, String> {
    let started = Instant::now();

    let root = resolve_subject(subject_name, data_root).map_err(|e| e.to_string())?;
    let series = resolve_series(&root, series_name)?;
    let image_path = resolve_frame(&series, frame_name)?;
    let image_path = ensure_within(&root, &image_path).map_err(|e| e.to_string())?;

    let gray = load_gray(&image_path)?;
    let (h, w) = gray.dim();
    if h == 0 || w == 0 {
        return Err("empty input image".to_string());
    }
    let orig: Vec<f32> = gray.iter().copied().collect();

    let prepared = prepare(&orig, w, h);
    let wn = &prepared.wn;

    let band_info = spine_band(wn, w, h);
    let band = &band_info.band;

    let out_gray: Vec<u8> = if options.spine_mask {
        scheme_boneonly(wn, band, w, h)
    } else {
        scheme_spineband(wn, band, w, h)
    };
    let out_gray = if options.grid {
        add_grid(&out_gray, w, h)
    } else {
        out_gray
    };

    let (out_w, out_h, final_gray) = maybe_resize(out_gray, w, h, options.max_size);

    // encode PNG
    let gray_img = GrayImage::from_raw(out_w as u32, out_h as u32, final_gray)
        .ok_or_else(|| "failed to build output image".to_string())?;
    let dynimg = DynamicImage::ImageLuma8(gray_img);
    let mut bytes = Vec::new();
    dynimg
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .map_err(|e| format!("failed to encode png: {e}"))?;

    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create output dir: {e}"))?;
        }
    }
    fs::write(output_path, &bytes)
        .map_err(|e| format!("failed to write {}: {e}", output_path.display()))?;

    let mid_y = h / 2;
    let center_x = band_info
        .xc
        .get(mid_y)
        .copied()
        .unwrap_or(w as f32 * 0.5);
    let half_width = (SPINE_HALF_WIDTH_FRAC * w as f64 * 100.0).round() / 100.0;
    let elapsed_ms = (started.elapsed().as_secs_f64() * 1000.0).round() as u64;

    Ok(json!({
        "ok": true,
        "subject": subject_name,
        "series": series_name,
        "frame": frame_name,
        "width": out_w,
        "height": out_h,
        "polarity": if prepared.inverted { -1 } else { 1 },
        "elapsed_ms": elapsed_ms,
        "spine_band": {
            "center_x": round2(center_x as f64),
            "half_width": half_width,
            "y_fade_in": [SPINE_Y_FADE_IN.0, SPINE_Y_FADE_IN.1],
            "y_fade_out": [SPINE_Y_FADE_OUT.0, SPINE_Y_FADE_OUT.1],
        },
        "options": {
            "spine_mask": options.spine_mask,
            "grid": options.grid,
            "max_size": options.max_size,
        },
    }))
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn maybe_resize(
    gray: Vec<u8>,
    w: usize,
    h: usize,
    max_size: Option<u32>,
) -> (usize, usize, Vec<u8>) {
    let Some(limit) = max_size.filter(|m| *m > 0) else {
        return (w, h, gray);
    };
    let max_dim = w.max(h);
    if max_dim <= limit as usize {
        return (w, h, gray);
    }
    let scale = limit as f64 / max_dim as f64;
    let nw = ((w as f64 * scale).round() as u32).max(1);
    let nh = ((h as f64 * scale).round() as u32).max(1);
    let img = match GrayImage::from_raw(w as u32, h as u32, gray) {
        Some(img) => img,
        None => return (w, h, Vec::new()),
    };
    let resized = image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Lanczos3);
    (nw as usize, nh as usize, resized.into_raw())
}

// ---------------------------------------------------------------------------
// Preparation: polarity + annotation masking + percentile normalisation
// ---------------------------------------------------------------------------

struct Prepared {
    wn: Vec<f32>,
    inverted: bool,
}

fn percentile_f32(values: &mut [f32], q: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    if values.len() == 1 {
        return values[0] as f64;
    }
    let pos = (values.len() - 1) as f64 * q / 100.0;
    let lo = pos.floor() as usize;
    let hi = (pos.ceil() as usize).min(values.len() - 1);
    let frac = pos - lo as f64;
    values.select_nth_unstable_by(lo, |a, b| a.total_cmp(b));
    let a = values[lo] as f64;
    if hi == lo {
        return a;
    }
    values.select_nth_unstable_by(hi, |a, b| a.total_cmp(b));
    let b = values[hi] as f64;
    a * (1.0 - frac) + b * frac
}

fn detect_polarity(orig: &[f32], w: usize, h: usize) -> bool {
    if w == 0 || h == 0 {
        return false;
    }
    let rows_start = (h as f64 * 0.12) as usize;
    let rows_end = ((h as f64 * 0.88) as usize).min(h);
    let bw = ((w as f64 * 0.02) as usize).max(4).min(w);
    let mut strip: Vec<f32> = Vec::new();
    if rows_start < rows_end {
        for y in rows_start..rows_end {
            let row = y * w;
            for x in 0..bw {
                strip.push(orig[row + x]);
            }
            for x in w - bw..w {
                strip.push(orig[row + x]);
            }
        }
    }
    let cy0 = (h as f64 * 0.30) as usize;
    let cy1 = ((h as f64 * 0.70) as usize).min(h);
    let cx0 = (w as f64 * 0.30) as usize;
    let cx1 = ((w as f64 * 0.70) as usize).min(w);
    let mut center: Vec<f32> = Vec::new();
    if cy0 < cy1 && cx0 < cx1 {
        for y in cy0..cy1 {
            let row = y * w;
            center.extend_from_slice(&orig[row + cx0..row + cx1]);
        }
    }
    if strip.is_empty() || center.is_empty() {
        return false;
    }
    let strip_med = percentile_f32(&mut strip, 50.0);
    let center_med = percentile_f32(&mut center, 50.0);
    strip_med > center_med + 15.0
}

fn annotation_mask(orig: &[f32], w: usize, h: usize) -> Vec<bool> {
    let mut mask = vec![false; w * h];
    let top_left_y = (h as f64 * 0.19) as usize;
    let top_left_x = (w as f64 * 0.25) as usize;
    let top_right_y = (h as f64 * 0.14) as usize;
    let top_right_x = (w as f64 * 0.78) as usize;
    let bot_left_y = (h as f64 * 0.93) as usize;
    let bot_left_x = (w as f64 * 0.25) as usize;
    let bot_right_y = (h as f64 * 0.95) as usize;
    let bot_right_x = (w as f64 * 0.78) as usize;
    for y in 0..h {
        for x in 0..w {
            let mut hit = false;
            if y < top_left_y && x < top_left_x {
                hit = true;
            } else if y < top_right_y && x >= top_right_x {
                hit = true;
            } else if y >= bot_left_y && x < bot_left_x {
                hit = true;
            } else if y >= bot_right_y && x >= bot_right_x {
                hit = true;
            }
            if hit {
                mask[y * w + x] = true;
            }
        }
    }
    let dark_count = orig.iter().filter(|&&v| v <= 12.0).count();
    if dark_count as f64 / (w * h) as f64 > 0.03 {
        for (i, &v) in orig.iter().enumerate() {
            if v <= 12.0 {
                mask[i] = true;
            }
        }
    }
    mask
}

fn prepare(orig: &[f32], w: usize, h: usize) -> Prepared {
    let inverted = detect_polarity(orig, w, h);
    let mut work: Vec<f32> = if inverted {
        orig.iter().map(|&v| 255.0 - v).collect()
    } else {
        orig.to_vec()
    };
    let ov = annotation_mask(orig, w, h);
    for (i, &masked) in ov.iter().enumerate() {
        if masked {
            work[i] = 0.0;
        }
    }
    let mut vals: Vec<f32> = work.iter().copied().filter(|&v| v > 0.0).collect();
    let (lo, hi) = if !vals.is_empty() {
        let lo = percentile_f32(&mut vals, 2.0);
        let hi = percentile_f32(&mut vals, 98.0);
        (lo, hi)
    } else {
        (0.0, 255.0)
    };
    let lo = lo as f32;
    let inv_span = 1.0f32 / ((hi as f32 - lo) + 1e-6);
    let wn: Vec<f32> = work
        .iter()
        .map(|&v| ((v - lo) * inv_span).clamp(0.0, 1.0))
        .collect();
    Prepared { wn, inverted }
}

// ---------------------------------------------------------------------------
// Basic filters
// ---------------------------------------------------------------------------

fn to_u8(x: &[f32]) -> Vec<u8> {
    x.iter()
        .map(|&v| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8)
        .collect()
}

fn thread_count(pixels: usize) -> usize {
    if pixels < 120_000 {
        return 1;
    }
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8)
}

/// Compute `out_rows` rows of a small-radius bilateral filter on u8 values.
fn bilateral_rows(
    src: &[u8],
    w: usize,
    h: usize,
    offsets: &[(i32, i32, f32)],
    range_lut: &[f32; 256],
    radius: i32,
    y0: usize,
    out_rows: &mut [u8],
) {
    let rw = radius as usize;
    let rows = out_rows.len() / w.max(1);
    for ly in 0..rows {
        let y = y0 + ly;
        let interior_y = y >= rw && y + rw < h;
        let out_row = &mut out_rows[ly * w..(ly + 1) * w];
        for x in 0..w {
            let interior_x = x >= rw && x + rw < w;
            let c = src[y * w + x];
            let mut acc = 0.0f32;
            let mut wsum = 0.0f32;
            if interior_y && interior_x {
                for &(dx, dy, sw) in offsets {
                    let ny = (y as i32 + dy) as usize;
                    let nx = (x as i32 + dx) as usize;
                    let v = src[ny * w + nx];
                    let diff = (v as i32 - c as i32).unsigned_abs() as usize;
                    let weight = sw * range_lut[diff];
                    acc += v as f32 * weight;
                    wsum += weight;
                }
            } else {
                for &(dx, dy, sw) in offsets {
                    let ny = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                    let nx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                    let v = src[ny * w + nx];
                    let diff = (v as i32 - c as i32).unsigned_abs() as usize;
                    let weight = sw * range_lut[diff];
                    acc += v as f32 * weight;
                    wsum += weight;
                }
            }
            let value = if wsum > 0.0 { acc / wsum } else { c as f32 };
            out_row[x] = value.round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Small-radius bilateral filter on u8 values (OpenCV `bilateralFilter` port).
/// Rows are processed in parallel across available CPU cores for larger images;
/// the result is deterministic and identical to the serial loop.
fn bilateral_u8(
    src: &[u8],
    w: usize,
    h: usize,
    radius: i32,
    sigma_color: f32,
    sigma_space: f32,
) -> Vec<u8> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut offsets: Vec<(i32, i32, f32)> =
        Vec::with_capacity(((2 * radius + 1) * (2 * radius + 1)) as usize);
    let two_space = 2.0 * sigma_space * sigma_space;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let dist2 = (dx * dx + dy * dy) as f32;
            let sw = (-dist2 / two_space).exp();
            offsets.push((dx, dy, sw));
        }
    }
    let mut range_lut = [0.0f32; 256];
    let two_color = 2.0 * sigma_color * sigma_color;
    for (d, slot) in range_lut.iter_mut().enumerate() {
        let d = d as f32;
        *slot = (-(d * d) / two_color).exp();
    }
    let mut out = vec![0u8; w * h];
    let jobs = thread_count(w * h).min(h.max(1));
    if jobs <= 1 {
        bilateral_rows(src, w, h, &offsets, &range_lut, radius, 0, &mut out);
        return out;
    }
    let chunk_rows = (h + jobs - 1) / jobs;
    std::thread::scope(|scope| {
        let offsets_ref = &offsets;
        let lut_ref = &range_lut;
        for (index, chunk) in out.chunks_mut(chunk_rows * w).enumerate() {
            let y0 = index * chunk_rows;
            scope.spawn(move || {
                bilateral_rows(
                    src,
                    w,
                    h,
                    offsets_ref,
                    lut_ref,
                    radius,
                    y0,
                    chunk,
                );
            });
        }
    });
    out
}

fn denoise(wn: &[f32], w: usize, h: usize, strong: bool) -> Vec<f32> {
    let u8s = to_u8(wn);
    // 5x5 kernel (OpenCV d=5) for both passes keeps the prototype's visual
    // result (corr > 0.997) while cutting the strong bilateral sample count
    // from 49 to 25 per pixel.
    let filtered = if strong {
        bilateral_u8(&u8s, w, h, 2, 35.0, 7.0)
    } else {
        bilateral_u8(&u8s, w, h, 2, 28.0, 5.0)
    };
    filtered.iter().map(|&v| v as f32 / 255.0).collect()
}

fn gaussian_blur(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if w == 0 || h == 0 || sigma <= 0.0 {
        return src.to_vec();
    }
    let radius = ((3.0 * sigma).ceil() as i32).max(1) as usize;
    let mut kernel = Vec::with_capacity(radius * 2 + 1);
    let mut sum = 0.0f64;
    for i in -(radius as i32)..=(radius as i32) {
        let value = (-(i * i) as f64 / (2.0 * sigma as f64 * sigma as f64)).exp();
        kernel.push(value as f32);
        sum += value;
    }
    for value in kernel.iter_mut() {
        *value = (*value as f64 / sum) as f32;
    }
    let jobs = thread_count(w * h).min(h.max(1));
    let chunk_rows = if jobs <= 1 { h } else { (h + jobs - 1) / jobs };

    let mut horizontal = vec![0.0f32; w * h];
    if jobs <= 1 {
        for y in 0..h {
            let row = &src[y * w..(y + 1) * w];
            let dst = &mut horizontal[y * w..(y + 1) * w];
            for x in 0..w {
                let mut acc = 0.0f32;
                for (tap, &weight) in kernel.iter().enumerate() {
                    let sx = (x as i32 + tap as i32 - radius as i32)
                        .clamp(0, w as i32 - 1) as usize;
                    acc += row[sx] * weight;
                }
                dst[x] = acc;
            }
        }
    } else {
        let kernel_ref = &kernel;
        std::thread::scope(|scope| {
            for (index, chunk) in horizontal.chunks_mut(chunk_rows * w).enumerate() {
                let y0 = index * chunk_rows;
                let rows = chunk.len() / w;
                scope.spawn(move || {
                    for ly in 0..rows {
                        let y = y0 + ly;
                        let row = &src[y * w..(y + 1) * w];
                        let dst = &mut chunk[ly * w..(ly + 1) * w];
                        for x in 0..w {
                            let mut acc = 0.0f32;
                            for (tap, &weight) in kernel_ref.iter().enumerate() {
                                let sx = (x as i32 + tap as i32 - radius as i32)
                                    .clamp(0, w as i32 - 1)
                                    as usize;
                                acc += row[sx] * weight;
                            }
                            dst[x] = acc;
                        }
                    }
                });
            }
        });
    }

    let mut output = vec![0.0f32; w * h];
    if jobs <= 1 {
        for (tap, &weight) in kernel.iter().enumerate() {
            let delta = tap as i32 - radius as i32;
            for y in 0..h {
                let sy = (y as i32 + delta).clamp(0, h as i32 - 1) as usize;
                let src_row = &horizontal[sy * w..(sy + 1) * w];
                let dst_row = &mut output[y * w..(y + 1) * w];
                for x in 0..w {
                    dst_row[x] += src_row[x] * weight;
                }
            }
        }
    } else {
        let kernel_ref = &kernel;
        let horizontal_ref = &horizontal;
        std::thread::scope(|scope| {
            for (index, chunk) in output.chunks_mut(chunk_rows * w).enumerate() {
                let y0 = index * chunk_rows;
                let rows = chunk.len() / w;
                scope.spawn(move || {
                    for ly in 0..rows {
                        let y = y0 + ly;
                        let dst_row = &mut chunk[ly * w..(ly + 1) * w];
                        for x in 0..w {
                            let mut acc = 0.0f32;
                            for (tap, &weight) in kernel_ref.iter().enumerate() {
                                let delta = tap as i32 - radius as i32;
                                let sy = (y as i32 + delta).clamp(0, h as i32 - 1) as usize;
                                acc += horizontal_ref[sy * w + x] * weight;
                            }
                            dst_row[x] = acc;
                        }
                    }
                });
            }
        });
    }
    output
}

/// Area-average downscale (OpenCV `INTER_AREA` port).
fn resize_area(src: &[f32], w: usize, h: usize, nw: usize, nh: usize) -> Vec<f32> {
    if w == 0 || h == 0 || nw == 0 || nh == 0 {
        return Vec::new();
    }
    if w == nw && h == nh {
        return src.to_vec();
    }
    let mut out = vec![0.0f32; nw * nh];
    let sx_scale = w as f64 / nw as f64;
    let sy_scale = h as f64 / nh as f64;
    for dy in 0..nh {
        let fy0 = dy as f64 * sy_scale;
        let fy1 = (dy + 1) as f64 * sy_scale;
        let y_start = fy0.floor() as usize;
        let y_end = (fy1.ceil() as usize).min(h);
        for dx in 0..nw {
            let fx0 = dx as f64 * sx_scale;
            let fx1 = (dx + 1) as f64 * sx_scale;
            let x_start = fx0.floor() as usize;
            let x_end = (fx1.ceil() as usize).min(w);
            let mut acc = 0.0f64;
            let mut wsum = 0.0f64;
            for sy in y_start..y_end {
                let oy = (fy1.min((sy + 1) as f64) - fy0.max(sy as f64)).max(0.0);
                if oy <= 0.0 {
                    continue;
                }
                let row = sy * w;
                for sx in x_start..x_end {
                    let ox = (fx1.min((sx + 1) as f64) - fx0.max(sx as f64)).max(0.0);
                    if ox <= 0.0 {
                        continue;
                    }
                    let weight = ox * oy;
                    acc += src[row + sx] as f64 * weight;
                    wsum += weight;
                }
            }
            out[dy * nw + dx] = if wsum > 0.0 {
                (acc / wsum) as f32
            } else {
                0.0
            };
        }
    }
    out
}

/// Bilinear upscale (OpenCV `INTER_LINEAR` pixel-centre convention port).
fn resize_bilinear(
    src: &[f32],
    sw: usize,
    sh: usize,
    nw: usize,
    nh: usize,
) -> Vec<f32> {
    if sw == 0 || sh == 0 || nw == 0 || nh == 0 {
        return Vec::new();
    }
    if sw == nw && sh == nh {
        return src.to_vec();
    }
    let mut out = vec![0.0f32; nw * nh];
    let mut x_map: Vec<(usize, usize, f32)> = Vec::with_capacity(nw);
    for x in 0..nw {
        let fx = (x as f32 + 0.5) * sw as f32 / nw as f32 - 0.5;
        let fx = fx.clamp(0.0, (sw - 1) as f32);
        let x0 = fx.floor() as usize;
        let x1 = (x0 + 1).min(sw - 1);
        x_map.push((x0, x1, fx - x0 as f32));
    }
    for y in 0..nh {
        let fy = (y as f32 + 0.5) * sh as f32 / nh as f32 - 0.5;
        let fy = fy.clamp(0.0, (sh - 1) as f32);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = fy - y0 as f32;
        let row0 = &src[y0 * sw..(y0 + 1) * sw];
        let row1 = &src[y1 * sw..(y1 + 1) * sw];
        for (x, &(x0, x1, wx)) in x_map.iter().enumerate() {
            let top = row0[x0] * (1.0 - wx) + row0[x1] * wx;
            let bottom = row1[x0] * (1.0 - wx) + row1[x1] * wx;
            out[y * nw + x] = top * (1.0 - wy) + bottom * wy;
        }
    }
    out
}

fn box_blur_h(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    let win = (2 * r + 1) as f32;
    let last = (w as i32 - 1).max(0);
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let mut sum = 0.0f32;
        for k in -(r as i32)..=(r as i32) {
            let sx = k.clamp(0, last) as usize;
            sum += row[sx];
        }
        let dst = &mut out[y * w..(y + 1) * w];
        for x in 0..w {
            dst[x] = sum / win;
            if x + 1 < w {
                let add = row[((x + 1) as i32 + r as i32).clamp(0, last) as usize];
                let sub = row[(x as i32 - r as i32).clamp(0, last) as usize];
                sum += add - sub;
            }
        }
    }
    out
}

fn box_blur_v(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    let win = (2 * r + 1) as f32;
    let last = (h as i32 - 1).max(0);
    for x in 0..w {
        let mut sum = 0.0f32;
        for k in -(r as i32)..=(r as i32) {
            let sy = k.clamp(0, last) as usize;
            sum += src[sy * w + x];
        }
        for y in 0..h {
            out[y * w + x] = sum / win;
            if y + 1 < h {
                let add = src[((y + 1) as i32 + r as i32).clamp(0, last) as usize * w + x];
                let sub = src[(y as i32 - r as i32).clamp(0, last) as usize * w + x];
                sum += add - sub;
            }
        }
    }
    out
}

/// Approximate Gaussian blur with three box-blur passes (O(N), used for large sigma).
fn fast_box_gaussian(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if sigma <= 0.0 {
        return src.to_vec();
    }
    let n = (4.0 * sigma * sigma + 1.0).sqrt();
    let r = (((n - 1.0) / 2.0).round() as i64).max(1) as usize;
    let mut buf = src.to_vec();
    for _ in 0..3 {
        let hbuf = box_blur_h(&buf, w, h, r);
        buf = box_blur_v(&hbuf, w, h, r);
    }
    buf
}

fn fast_gaussian(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if sigma <= 8.0 {
        return gaussian_blur(src, w, h, sigma);
    }
    let f = 4usize;
    let sw = (w / f).max(4);
    let sh = (h / f).max(4);
    let small = resize_area(src, w, h, sw, sh);
    let small = fast_box_gaussian(&small, sw, sh, sigma / f as f32);
    resize_bilinear(&small, sw, sh, w, h)
}

/// Horizontal min (is_max=false) / max (is_max=true) with sliding window radius rx
/// using the van Herk / Gil-Werman prefix-suffix algorithm (O(w)).
fn sliding_extreme_row(
    row: &[f32],
    w: usize,
    rx: usize,
    is_max: bool,
    ext: &mut Vec<f32>,
    prefix: &mut Vec<f32>,
    suffix: &mut Vec<f32>,
    out: &mut [f32],
) {
    let len = w + 2 * rx;
    ext.resize(len, 0.0);
    prefix.resize(len, 0.0);
    suffix.resize(len, 0.0);
    // replicate edge values around the row
    ext[rx..rx + w].copy_from_slice(row);
    if rx > 0 {
        let left = row[0];
        for slot in ext[..rx].iter_mut() {
            *slot = left;
        }
        let right = row[w - 1];
        for slot in ext[rx + w..len].iter_mut() {
            *slot = right;
        }
    }
    let win = 2 * rx + 1;
    // prefix extrema per block of length win
    let mut block_start = 0usize;
    while block_start < len {
        let block_end = (block_start + win).min(len);
        prefix[block_start] = ext[block_start];
        for i in (block_start + 1)..block_end {
            let a = prefix[i - 1];
            let b = ext[i];
            prefix[i] = if is_max {
                if a > b { a } else { b }
            } else if a < b {
                a
            } else {
                b
            };
        }
        block_start = block_end;
    }
    // suffix extrema per block of length win
    let mut block_end = len;
    while block_end > 0 {
        let start = block_end.saturating_sub(win);
        suffix[block_end - 1] = ext[block_end - 1];
        for i in (start..block_end - 1).rev() {
            let a = suffix[i + 1];
            let b = ext[i];
            suffix[i] = if is_max {
                if a > b { a } else { b }
            } else if a < b {
                a
            } else {
                b
            };
        }
        block_end = start;
    }
    let offset = win - 1;
    for x in 0..w {
        let a = suffix[x];
        let b = prefix[x + offset];
        out[x] = if is_max {
            if a > b { a } else { b }
        } else if a < b {
            a
        } else {
            b
        };
    }
}

/// Elliptical grayscale erosion / dilation with radius r.
/// Rows are processed independently (parallelised for larger images).
fn ellipse_morph(src: &[f32], w: usize, h: usize, r: usize, is_max: bool) -> Vec<f32> {
    if r == 0 {
        return src.to_vec();
    }
    let mut offsets: Vec<(i32, usize)> = Vec::new();
    let r2 = (r * r) as i64;
    for dy in -(r as i32)..=(r as i32) {
        let inside = r2 - (dy as i64) * (dy as i64);
        if inside < 0 {
            continue;
        }
        let rx = (inside as f64).sqrt().floor() as usize;
        offsets.push((dy, rx));
    }
    if offsets.is_empty() {
        return src.to_vec();
    }
    let rows_range = |y0: usize, y1: usize, out: &mut [f32]| {
        let mut ext = Vec::with_capacity(2 * w + 1);
        let mut prefix = Vec::with_capacity(2 * w + 1);
        let mut suffix = Vec::with_capacity(2 * w + 1);
        let mut row_buf = vec![0.0f32; w];
        let mut acc = vec![0.0f32; w];
        for y in y0..y1 {
            let mut first = true;
            for &(dy, rx) in &offsets {
                let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                let row = &src[sy * w..(sy + 1) * w];
                sliding_extreme_row(
                    row,
                    w,
                    rx,
                    is_max,
                    &mut ext,
                    &mut prefix,
                    &mut suffix,
                    &mut row_buf,
                );
                if first {
                    acc.copy_from_slice(&row_buf);
                    first = false;
                } else {
                    for x in 0..w {
                        if is_max {
                            if row_buf[x] > acc[x] {
                                acc[x] = row_buf[x];
                            }
                        } else if row_buf[x] < acc[x] {
                            acc[x] = row_buf[x];
                        }
                    }
                }
            }
            let dst = &mut out[(y - y0) * w..(y - y0 + 1) * w];
            dst.copy_from_slice(&acc);
        }
    };
    let mut out = vec![0.0f32; w * h];
    let jobs = thread_count(w * h).min(h.max(1));
    if jobs <= 1 {
        rows_range(0, h, &mut out);
        return out;
    }
    let chunk_rows = (h + jobs - 1) / jobs;
    std::thread::scope(|scope| {
        for (index, chunk) in out.chunks_mut(chunk_rows * w).enumerate() {
            let y0 = index * chunk_rows;
            let rows = chunk.len() / w;
            let rows_range_ref = &rows_range;
            scope.spawn(move || {
                rows_range_ref(y0, y0 + rows, chunk);
            });
        }
    });
    out
}

fn top_hat(wn: &[f32], w: usize, h: usize, kfrac: f32) -> Vec<f32> {
    let sc = if w < 1200 { 4usize } else { 8usize };
    let sw = (w / sc).max(4);
    let sh = (h / sc).max(4);
    let small = resize_area(wn, w, h, sw, sh);
    let k = (max_usize(
        5,
        (((w as f64 * kfrac as f64) / sc as f64) as i64 | 1) as usize,
    ))
    .min(sw.min(sh).max(5) | 1);
    let r = k / 2;
    let eroded = ellipse_morph(&small, sw, sh, r, false);
    let opened = ellipse_morph(&eroded, sw, sh, r, true);
    let mut diff = vec![0.0f32; sw * sh];
    for i in 0..diff.len() {
        let d = small[i] - opened[i];
        diff[i] = if d > 0.0 { d } else { 0.0 };
    }
    let up = resize_bilinear(&diff, sw, sh, w, h);
    up.into_iter()
        .map(|v| if v > 0.0 { v } else { 0.0 })
        .collect()
}

fn max_usize(a: usize, b: usize) -> usize {
    if a > b {
        a
    } else {
        b
    }
}

fn normalize_percentile(x: &[f32], mask: Option<&[bool]>, p: f64) -> Vec<f32> {
    let mut v: Vec<f32> = Vec::new();
    match mask {
        Some(m) if m.iter().any(|&b| b) => {
            v.reserve(m.iter().filter(|&&b| b).count());
            for (i, &keep) in m.iter().enumerate() {
                if keep {
                    v.push(x[i]);
                }
            }
        }
        _ => v.extend_from_slice(x),
    }
    if v.iter().any(|&a| a > 0.0) {
        v.retain(|&a| a > 0.0);
    }
    let hi = if !v.is_empty() {
        percentile_f32(&mut v, p)
    } else {
        1.0
    };
    let denom = hi as f32 + 1e-6;
    x.iter().map(|&a| (a / denom).clamp(0.0, 1.0)).collect()
}

fn clahe_vec(input: &[u8], w: usize, h: usize, clip: f64, grid: usize) -> Vec<u8> {
    let arr = match Array2::from_shape_vec((h, w), input.to_vec()) {
        Ok(a) => a,
        Err(_) => return input.to_vec(),
    };
    let out = apply_clahe(&arr, clip, grid);
    out.iter().copied().collect()
}

fn gamma_u8(input: &[u8], gamma: f64) -> Vec<u8> {
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let v = (i as f64 / 255.0).powf(gamma) * 255.0;
        *slot = v.clamp(0.0, 255.0) as u8;
    }
    input.iter().map(|&v| lut[v as usize]).collect()
}

fn unsharp_u8(input: &[u8], w: usize, h: usize, amount: f32, sigma: f32) -> Vec<u8> {
    let f: Vec<f32> = input.iter().map(|&v| v as f32).collect();
    let blur = gaussian_blur(&f, w, h, sigma);
    f.iter()
        .zip(blur.iter())
        .map(|(&a, &b)| (a + amount * (a - b)).clamp(0.0, 255.0) as u8)
        .collect()
}

fn smoothstep_scalar(x: f32, lo: f32, hi: f32) -> f32 {
    let t = ((x - lo) / (hi - lo + 1e-9)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn auto_level_band(
    out: &[u8],
    band: &[f32],
    target: f32,
    gain_min: f32,
    gain_max: f32,
) -> Vec<u8> {
    let mut v: Vec<f32> = band
        .iter()
        .zip(out.iter())
        .filter(|(&b, _)| b > 0.5)
        .map(|(_, &o)| o as f32)
        .collect();
    if v.is_empty() {
        return out.to_vec();
    }
    let top = percentile_f32(&mut v, 99.5) as f32;
    let gain = (target / top.max(1.0)).clamp(gain_min, gain_max);
    out.iter()
        .map(|&o| (o as f32 * gain).clamp(0.0, 255.0) as u8)
        .collect()
}

// ---------------------------------------------------------------------------
// Spine band ROI (torso segmentation + row extents + lumbar prior)
// ---------------------------------------------------------------------------

struct SpineBand {
    band: Vec<f32>,
    xc: Vec<f32>,
}

fn binary_filter_square5(src: &[bool], w: usize, h: usize, erode: bool) -> Vec<bool> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let iw = w + 1;
    let mut integral = vec![0u32; (h + 1) * (w + 1)];
    for y in 0..h {
        let mut row_sum = 0u32;
        let row = y * w;
        for x in 0..w {
            row_sum += src[row + x] as u32;
            integral[(y + 1) * iw + (x + 1)] = integral[y * iw + (x + 1)] + row_sum;
        }
    }
    let mut out = vec![false; w * h];
    for y in 0..h {
        let y0 = y.saturating_sub(2);
        let y1 = (y + 2).min(h - 1);
        for x in 0..w {
            let x0 = x.saturating_sub(2);
            let x1 = (x + 2).min(w - 1);
            let sum = integral[(y1 + 1) * iw + (x1 + 1)] as i64
                - integral[y0 * iw + (x1 + 1)] as i64
                - integral[(y1 + 1) * iw + x0] as i64
                + integral[y0 * iw + x0] as i64;
            let area = ((y1 - y0 + 1) * (x1 - x0 + 1)) as i64;
            out[y * w + x] = if erode { sum == area } else { sum > 0 };
        }
    }
    out
}

fn binary_open_square5(src: &[bool], w: usize, h: usize) -> Vec<bool> {
    let eroded = binary_filter_square5(src, w, h, true);
    binary_filter_square5(&eroded, w, h, false)
}

fn largest_component_8(mask: &[bool], w: usize, h: usize) -> Vec<bool> {
    let n = w * h;
    let mut labels = vec![0u32; n];
    let mut next_label = 1u32;
    let mut best_label = 0u32;
    let mut best_area = 0usize;
    let mut stack: Vec<usize> = Vec::new();
    for start in 0..n {
        if !mask[start] || labels[start] != 0 {
            continue;
        }
        let label = next_label;
        next_label += 1;
        let mut area = 0usize;
        labels[start] = label;
        stack.push(start);
        while let Some(idx) = stack.pop() {
            area += 1;
            let x = idx % w;
            let y = idx / w;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let nidx = ny as usize * w + nx as usize;
                    if mask[nidx] && labels[nidx] == 0 {
                        labels[nidx] = label;
                        stack.push(nidx);
                    }
                }
            }
        }
        if area > best_area {
            best_area = area;
            best_label = label;
        }
    }
    if best_label == 0 {
        return vec![false; n];
    }
    labels.iter().map(|&l| l == best_label).collect()
}

/// Fill holes of a binary mask (external contour fill).
fn fill_holes(mask: &[bool], w: usize, h: usize) -> Vec<bool> {
    let n = w * h;
    let mut visited = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let push_if = |idx: usize, visited: &mut Vec<bool>, stack: &mut Vec<usize>| {
        if !mask[idx] && !visited[idx] {
            visited[idx] = true;
            stack.push(idx);
        }
    };
    for x in 0..w {
        push_if(x, &mut visited, &mut stack);
        push_if((h - 1) * w + x, &mut visited, &mut stack);
    }
    for y in 0..h {
        push_if(y * w, &mut visited, &mut stack);
        push_if(y * w + w - 1, &mut visited, &mut stack);
    }
    while let Some(idx) = stack.pop() {
        let x = idx % w;
        let y = idx / w;
        if x > 0 {
            let nidx = idx - 1;
            if !mask[nidx] && !visited[nidx] {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
        if x + 1 < w {
            let nidx = idx + 1;
            if !mask[nidx] && !visited[nidx] {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
        if y > 0 {
            let nidx = idx - w;
            if !mask[nidx] && !visited[nidx] {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
        if y + 1 < h {
            let nidx = idx + w;
            if !mask[nidx] && !visited[nidx] {
                visited[nidx] = true;
                stack.push(nidx);
            }
        }
    }
    visited.iter().map(|&v| !v).collect()
}

fn torso_mask(wn: &[f32], w: usize, h: usize) -> Vec<bool> {
    let raw: Vec<bool> = wn.iter().map(|&v| v > 0.12).collect();
    let opened = binary_open_square5(&raw, w, h);
    let largest = largest_component_8(&opened, w, h);
    if !largest.iter().any(|&b| b) {
        return largest;
    }
    fill_holes(&largest, w, h)
}

fn interpolate_row_bounds(
    xl: &mut [f32],
    xr: &mut [f32],
    w: usize,
) {
    let h = xl.len();
    let mut valid: Vec<usize> = Vec::new();
    for y in 0..h {
        if xl[y].is_finite() && xr[y].is_finite() {
            valid.push(y);
        }
    }
    if valid.is_empty() {
        for y in 0..h {
            xl[y] = 0.10 * w as f32;
            xr[y] = 0.90 * w as f32;
        }
        return;
    }
    for y in 0..h {
        if xl[y].is_finite() {
            continue;
        }
        // find insertion point of y among valid rows
        let pos = valid.partition_point(|&v| v < y);
        if pos == 0 {
            xl[y] = xl[valid[0]];
            xr[y] = xr[valid[0]];
        } else if pos >= valid.len() {
            let last = valid[valid.len() - 1];
            xl[y] = xl[last];
            xr[y] = xr[last];
        } else {
            let y0 = valid[pos - 1];
            let y1 = valid[pos];
            let t = (y - y0) as f32 / (y1 - y0) as f32;
            xl[y] = xl[y0] + (xl[y1] - xl[y0]) * t;
            xr[y] = xr[y0] + (xr[y1] - xr[y0]) * t;
        }
    }
}

fn box_smooth_edge(values: &[f32], k: usize) -> Vec<f32> {
    let h = values.len();
    let half = (k / 2) as i32;
    let mut out = vec![0.0f32; h];
    let inv_k = 1.0f32 / k as f32;
    for y in 0..h {
        let mut acc = 0.0f32;
        for t in -half..=half {
            let idx = (y as i32 + t).clamp(0, h as i32 - 1) as usize;
            acc += values[idx];
        }
        out[y] = acc * inv_k;
    }
    out
}

fn spine_band(wn: &[f32], w: usize, h: usize) -> SpineBand {
    // Torso segmentation runs on a 4x downscaled copy for large frames (the
    // row extents are heavily box-smoothed afterwards anyway); keeps the ROI
    // within ~1-2 px of the full-resolution mask at a fraction of the cost.
    let scaled = w >= 400 && h >= 400;
    let (sw, sh) = if scaled {
        ((w / 4).max(4), (h / 4).max(4))
    } else {
        (w, h)
    };
    let small_storage;
    let (work, ww, hh): (&[f32], usize, usize) = if scaled {
        small_storage = resize_area(wn, w, h, sw, sh);
        (&small_storage, sw, sh)
    } else {
        (wn, w, h)
    };
    let tm = torso_mask(work, ww, hh);
    let mut xl_s = vec![f32::NAN; hh];
    let mut xr_s = vec![f32::NAN; hh];
    for y in 0..hh {
        let row = y * ww;
        let mut first = None;
        let mut last = None;
        for x in 0..ww {
            if tm[row + x] {
                if first.is_none() {
                    first = Some(x);
                }
                last = Some(x);
            }
        }
        if let (Some(f), Some(l)) = (first, last) {
            xl_s[y] = f as f32;
            xr_s[y] = l as f32;
        }
    }
    interpolate_row_bounds(&mut xl_s, &mut xr_s, ww);

    let (xl, xr) = if scaled {
        let scale_x = w as f32 / ww as f32;
        let mut xl = vec![0.0f32; h];
        let mut xr = vec![0.0f32; h];
        let y_den = (h - 1).max(1) as f32;
        for y in 0..h {
            let pos = y as f32 / y_den * (hh - 1) as f32;
            let i0 = pos.floor() as usize;
            let i1 = (i0 + 1).min(hh - 1);
            let frac = pos - i0 as f32;
            xl[y] = (xl_s[i0] * (1.0 - frac) + xl_s[i1] * frac) * scale_x;
            xr[y] = (xr_s[i0] * (1.0 - frac) + xr_s[i1] * frac) * scale_x;
        }
        (xl, xr)
    } else {
        (xl_s, xr_s)
    };

    let k = max_usize(5, ((h as f64 * 0.05) as usize) | 1);
    let xl_s = box_smooth_edge(&xl, k);
    let xr_s = box_smooth_edge(&xr, k);

    let mut xc = vec![0.0f32; h];
    for y in 0..h {
        xc[y] = xl_s[y] + SPINE_CENTER_FRAC as f32 * (xr_s[y] - xl_s[y]);
    }

    let halfwidth = SPINE_HALF_WIDTH_FRAC * w as f64;
    let feather = SPINE_FEATHER_FRAC * w as f64;
    let lo = (halfwidth - feather) as f32;
    let hi = (halfwidth + feather) as f32;
    let mut band = vec![0.0f32; w * h];
    let y_den = (h.saturating_sub(1)).max(1) as f32;
    for y in 0..h {
        let yv = y as f32 / y_den;
        let vt = smoothstep_scalar(yv, SPINE_Y_FADE_IN.0 as f32, SPINE_Y_FADE_IN.1 as f32)
            * (1.0
                - smoothstep_scalar(yv, SPINE_Y_FADE_OUT.0 as f32, SPINE_Y_FADE_OUT.1 as f32));
        if vt <= 0.0 {
            continue;
        }
        let center = xc[y];
        let row = y * w;
        for x in 0..w {
            let d = (x as f32 - center).abs();
            let horizontal = 1.0 - smoothstep_scalar(d, lo, hi);
            band[row + x] = horizontal * vt;
        }
    }
    SpineBand { band, xc }
}

// ---------------------------------------------------------------------------
// Schemes
// ---------------------------------------------------------------------------

/// S4: bone-only render. Outside band pure black; inside band normalized
/// locally, denoised, soft tissue gated by top-hat bone response, CLAHE.
fn scheme_boneonly(wn: &[f32], band: &[f32], w: usize, h: usize) -> Vec<u8> {
    let den = denoise(wn, w, h, true);
    let th = top_hat(&den, w, h, 0.16);
    let th = gaussian_blur(&th, w, h, 0.8);
    let roi: Vec<bool> = band.iter().map(|&b| b > 0.8).collect();
    let thn = normalize_percentile(&th, Some(&roi), 99.5);

    let loc_bg = fast_gaussian(&den, w, h, 0.11 * w as f32);
    let loc: Vec<f32> = den
        .iter()
        .zip(loc_bg.iter())
        .map(|(&d, &b)| (d - b).max(0.0))
        .collect();
    let locn = normalize_percentile(&loc, Some(&roi), 99.5);

    let mut base = vec![0.0f32; w * h];
    for i in 0..base.len() {
        let value = (0.90 * thn[i] + 0.10 * locn[i]).clamp(0.0, 1.0);
        let gate = smoothstep_scalar(thn[i], 0.02, 0.18);
        base[i] = value * (0.40 + 0.60 * gate);
    }
    let base_u8 = to_u8(&base);
    let cl = clahe_vec(&base_u8, w, h, 2.0, 10);
    let cl = gamma_u8(&cl, 0.95);
    let cl = unsharp_u8(&cl, w, h, 0.35, 1.0);
    // light grain clean-up, keeps endplates (3x3; prototype used d=5 with
    // visually indistinguishable output at 1/2.8 the sample count)
    let cl = bilateral_u8(&cl, w, h, 1, 22.0, 5.0);
    let cl = auto_level_band(&cl, band, 205.0, 0.9, 1.9);
    let mut out = vec![0u8; w * h];
    for i in 0..out.len() {
        let v = cl[i] as f32 * band[i];
        out[i] = v.clamp(0.0, 255.0) as u8;
    }
    out
}

/// S2 full-frame bone filter (used as the inside-band base of S3).
fn scheme_bonefilter(wn: &[f32], w: usize, h: usize, band_for_level: Option<&[f32]>, level_target: f32, level_gain_max: f32) -> Vec<u8> {
    let den = denoise(wn, w, h, false);
    let th = top_hat(&den, w, h, 0.16);
    let thn = normalize_percentile(&th, None, 99.5);
    let loc_bg = fast_gaussian(&den, w, h, 0.11 * w as f32);
    let loc: Vec<f32> = den
        .iter()
        .zip(loc_bg.iter())
        .map(|(&d, &b)| (d - b).max(0.0))
        .collect();
    let locn = normalize_percentile(&loc, None, 99.5);
    let mut base = vec![0.0f32; w * h];
    for i in 0..base.len() {
        base[i] = (0.85 * thn[i] + 0.15 * locn[i]).clamp(0.0, 1.0);
    }
    let base_u8 = to_u8(&base);
    let cl = clahe_vec(&base_u8, w, h, 2.2, 8);
    let cl = gamma_u8(&cl, 0.92);
    let cl = unsharp_u8(&cl, w, h, 0.45, 1.3);
    if let Some(band) = band_for_level {
        auto_level_band(&cl, band, level_target, 0.9, level_gain_max)
    } else {
        cl
    }
}

/// S1 baseline: bilateral + CLAHE + mild unsharp (full frame).
fn scheme_flat_clahe(wn: &[f32], w: usize, h: usize) -> Vec<u8> {
    let den = denoise(wn, w, h, false);
    let u8s = to_u8(&den);
    let cl = clahe_vec(&u8s, w, h, 2.0, 8);
    unsharp_u8(&cl, w, h, 0.30, 1.2)
}

/// S3: S2 inside auto spine band; outside kept at 6% dim silhouette.
fn scheme_spineband(wn: &[f32], band: &[f32], w: usize, h: usize) -> Vec<u8> {
    let out2 = scheme_bonefilter(wn, w, h, Some(band), 225.0, 2.4);
    let s1 = scheme_flat_clahe(wn, w, h);
    let mut out = vec![0u8; w * h];
    for i in 0..out.len() {
        let v = out2[i] as f32 * band[i] + s1[i] as f32 * 0.06 * (1.0 - band[i]);
        out[i] = v.clamp(0.0, 255.0) as u8;
    }
    out
}

// ---------------------------------------------------------------------------
// Grid / ruler overlay (S5)
// ---------------------------------------------------------------------------

fn draw_line_v(buf: &mut [u8], w: usize, h: usize, x: usize, y0: usize, y1: usize, color: u8) {
    if x >= w {
        return;
    }
    for y in y0..=y1.min(h.saturating_sub(1)) {
        buf[y * w + x] = color;
    }
}

fn draw_line_h(buf: &mut [u8], w: usize, h: usize, y: usize, x0: usize, x1: usize, color: u8) {
    if y >= h {
        return;
    }
    let row = y * w;
    for x in x0..=x1.min(w.saturating_sub(1)) {
        buf[row + x] = color;
    }
}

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
        _ => [0; 7],
    }
}

fn draw_text_5x7(buf: &mut [u8], w: usize, h: usize, text: &str, x0: i32, y0: i32, color: u8) {
    let mut cx = x0;
    for ch in text.chars() {
        let glyph = glyph_5x7(ch);
        for (row, bits) in glyph.iter().enumerate() {
            let py = y0 + row as i32;
            if py < 0 || py >= h as i32 {
                continue;
            }
            for col in 0..5i32 {
                if bits & (1 << (4 - col)) != 0 {
                    let px = cx + col;
                    if px >= 0 && px < w as i32 {
                        buf[py as usize * w + px as usize] = color;
                    }
                }
            }
        }
        cx += 6;
    }
}

fn add_grid(gray: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = gray.to_vec();
    if w == 0 || h == 0 {
        return out;
    }
    let max_dim = w.max(h) as f64;
    let step = ((max_dim / 10.0 / 10.0).round() * 10.0) as usize;
    let step = step.max(10);
    // grid lines (dim gray 72)
    for x in (step..w).step_by(step) {
        draw_line_v(&mut out, w, h, x, 0, h.saturating_sub(1), 72);
    }
    for y in (step..h).step_by(step) {
        draw_line_h(&mut out, w, h, y, 0, w.saturating_sub(1), 72);
    }
    // coordinate labels (light gray 200)
    for x in (step..w).step_by(step) {
        draw_text_5x7(&mut out, w, h, &x.to_string(), (x + 2) as i32, 11, 200);
    }
    for y in (step..h).step_by(step) {
        draw_text_5x7(&mut out, w, h, &y.to_string(), 3, y as i32 - 9, 200);
    }
    // ruler ticks along top/left (gray 150)
    let tick_step = (step / 5).max(1);
    for x in (0..w).step_by(tick_step) {
        draw_line_v(&mut out, w, h, x, 0, 5, 150);
    }
    for y in (0..h).step_by(tick_step) {
        draw_line_h(&mut out, w, h, y, 0, 5, 150);
    }
    out
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn save_gray_jpg(img: &GrayImage, path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut bytes = Vec::new();
        DynamicImage::ImageLuma8(img.clone())
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Jpeg)
            .unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// Synthetic lateral-lumbar-like radiograph.
    /// inverted=true: air bright, soft tissue mid, vertebrae slightly darker
    /// (i.e. lower value) => after auto-inversion bone becomes brighter.
    fn synthetic_frame(inverted: bool, w: u32, h: u32) -> GrayImage {
        let (air, soft, bone) = if inverted {
            (240u8, 120u8, 96u8)
        } else {
            (12u8, 120u8, 200u8)
        };
        let mut img = GrayImage::from_pixel(w, h, image::Luma([air]));
        // torso rectangle
        let x0 = (w as f32 * 0.18) as u32;
        let x1 = (w as f32 * 0.82) as u32;
        let y0 = (h as f32 * 0.06) as u32;
        let y1 = (h as f32 * 0.94) as u32;
        for y in y0..y1 {
            for x in x0..x1 {
                img.put_pixel(x, y, image::Luma([soft]));
            }
        }
        // spine column at ~48% torso width, vertically spanning lumbar region
        let cx = (x0 as f32 + (x1 - x0) as f32 * 0.48) as i32;
        let bw = (w as f32 * 0.09) as i32;
        let by0 = (h as f32 * 0.27) as i32;
        let by1 = (h as f32 * 0.88) as i32;
        for y in by0..by1 {
            for x in (cx - bw)..(cx + bw) {
                if x >= 0 && x < w as i32 && y >= 0 && y < h as i32 {
                    // alternating vertebral bodies / darker disc gaps
                    let phase = ((y - by0) / 8) % 2;
                    let v = if phase == 0 { bone } else { soft };
                    img.put_pixel(x as u32, y as u32, image::Luma([v]));
                }
            }
        }
        img
    }

    #[test]
    fn polarity_detection_handles_inverted_and_normal() {
        let w = 200;
        let h = 240;
        let inv = synthetic_frame(true, w as u32, h as u32);
        let inv_vec: Vec<f32> = inv.pixels().map(|p| p[0] as f32).collect();
        assert!(detect_polarity(&inv_vec, w, h));

        let norm = synthetic_frame(false, w as u32, h as u32);
        let norm_vec: Vec<f32> = norm.pixels().map(|p| p[0] as f32).collect();
        assert!(!detect_polarity(&norm_vec, w, h));

        let prep_inv = prepare(&inv_vec, w, h);
        assert!(prep_inv.inverted);
        let prep_norm = prepare(&norm_vec, w, h);
        assert!(!prep_norm.inverted);
    }

    #[test]
    fn spine_band_centers_on_torso_midline_and_fades_edges() {
        let w = 200;
        let h = 240;
        let inv = synthetic_frame(true, w as u32, h as u32);
        let orig: Vec<f32> = inv.pixels().map(|p| p[0] as f32).collect();
        let prep = prepare(&orig, w, h);
        let info = spine_band(&prep.wn, w, h);
        let mid = h / 2;
        // expected center ~ 0.18w + 0.48*0.64w = 0.4872w
        let expected = (0.18 + 0.48 * 0.64) * w as f32;
        assert!(
            (info.xc[mid] - expected).abs() < 8.0,
            "xc={} expected~{expected}",
            info.xc[mid]
        );
        // inside band
        let cx = info.xc[mid] as usize;
        assert!(info.band[mid * w + cx] > 0.9);
        // far outside torso / band
        assert!(info.band[mid * w + 2] < 0.05);
        // vertical fade at very top
        let top = (h as f32 * 0.05) as usize;
        assert!(info.band[top * w + cx] < 0.05);
        // vertical fade below sacrum
        let bottom = (h as f32 * 0.99) as usize;
        assert!(info.band[bottom * w + cx] < 0.05);
    }

    #[test]
    fn top_hat_extracts_bright_bones_on_dark_soft_background() {
        let w = 128;
        let h = 128;
        let mut wn = vec![0.15f32; w * h];
        // a 24x24 bright block much smaller than struct element? ellipse r ~10
        // for w=128: k = max(5, int(128*.16/4)|1)=int(5.12)|1=5 => radius 2
        // on downscaled 32x32 image, block 24px -> 6px at downscale
        for y in 4..24 {
            for x in 4..24 {
                wn[y * w + x] = 0.9;
            }
        }
        let th = top_hat(&wn, w, h, 0.16);
        let peak = th.iter().cloned().fold(0.0f32, f32::max);
        assert!(peak > 0.3, "top-hat peak too low: {peak}");
        assert!(th[100 * w + 100] < 0.05);
    }

    fn make_subject(root: &Path, low_img: &GrayImage, high_img: &GrayImage) -> &'static str {
        let s = root.join("S01");
        save_gray_jpg(low_img, &s.join("低剂量X线序列").join("f0001.jpg"));
        save_gray_jpg(high_img, &s.join("高剂量X线").join("R01.jpg"));
        "S01"
    }

    fn decode_png(path: &Path) -> GrayImage {
        let img = image::open(path).unwrap().to_luma8();
        img
    }

    #[test]
    fn render_bone_enhanced_s4_default_black_outside_band() {
        let dir = tempfile::tempdir().unwrap();
        let img = synthetic_frame(true, 200, 240);
        let high = synthetic_frame(false, 200, 240);
        let subject = make_subject(dir.path(), &img, &high);
        let out = dir.path().join("nested").join("out.png");
        let opts = BoneEnhanceOptions::default();
        let value = render_bone_enhanced(
            subject,
            "低剂量X线序列",
            "f0001.jpg",
            Some(dir.path()),
            &out,
            &opts,
        )
        .unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["width"], 200);
        assert_eq!(value["height"], 240);
        assert_eq!(value["polarity"], -1);
        assert_eq!(value["options"]["spine_mask"], true);
        assert_eq!(value["options"]["grid"], false);
        assert!(value["elapsed_ms"].is_u64());
        assert!(out.exists());
        let bytes = fs::read(&out).unwrap();
        assert!(bytes.len() > 100 && bytes.starts_with(&[0x89, b'P', b'N', b'G']));
        let rendered = decode_png(&out);
        assert_eq!(rendered.dimensions(), (200, 240));
        // outside band corners are pure black in S4
        assert_eq!(rendered.get_pixel(0, 0)[0], 0);
        assert_eq!(rendered.get_pixel(199, 0)[0], 0);
        assert_eq!(rendered.get_pixel(0, 239)[0], 0);
        // band interior (spine region mid-height) has signal
        let max_mid = (0..200)
            .map(|x| rendered.get_pixel(x, 120)[0])
            .max()
            .unwrap();
        assert!(max_mid > 20, "band interior too dark: max={max_mid}");
        // normal-polarity high-dose renders with polarity 1
        let out2 = dir.path().join("normal.png");
        let v2 = render_bone_enhanced(
            subject,
            "高剂量X线",
            "R01.jpg",
            Some(dir.path()),
            &out2,
            &opts,
        )
        .unwrap();
        assert_eq!(v2["polarity"], 1);
        let rendered2 = decode_png(&out2);
        assert_eq!(rendered2.dimensions(), (200, 240));
    }

    #[test]
    fn render_bone_enhanced_s3_and_grid_and_max_size() {
        let dir = tempfile::tempdir().unwrap();
        let img = synthetic_frame(true, 200, 240);
        let high = synthetic_frame(false, 200, 240);
        let subject = make_subject(dir.path(), &img, &high);

        // S3 keeps faint silhouette outside band
        let out_s3 = dir.path().join("s3.png");
        let opts_s3 = BoneEnhanceOptions {
            spine_mask: false,
            ..Default::default()
        };
        let v3 = render_bone_enhanced(
            subject,
            "低剂量X线序列",
            "f0001.jpg",
            Some(dir.path()),
            &out_s3,
            &opts_s3,
        )
        .unwrap();
        assert_eq!(v3["options"]["spine_mask"], false);
        let rendered_s3 = decode_png(&out_s3);
        // sample torso area outside spine band but inside image (not covered
        // by the burn-in annotation corner masks)
        let outside_sum: u32 = rendered_s3
            .enumerate_pixels()
            .filter(|(x, y, _)| *x >= 140 && *x < 164 && *y >= 100 && *y < 140)
            .map(|(_, _, p)| p[0] as u32)
            .sum();
        assert!(
            outside_sum > 0,
            "S3 should keep a faint 6% silhouette outside the band"
        );

        // grid mode draws dim lines and labels, same dimensions
        let out_grid = dir.path().join("grid.png");
        let opts_grid = BoneEnhanceOptions {
            grid: true,
            ..Default::default()
        };
        let vg = render_bone_enhanced(
            subject,
            "低剂量X线序列",
            "f0001.jpg",
            Some(dir.path()),
            &out_grid,
            &opts_grid,
        )
        .unwrap();
        assert_eq!(vg["options"]["grid"], true);
        let rendered_grid = decode_png(&out_grid);
        assert_eq!(rendered_grid.dimensions(), (200, 240));
        // step = round(max(200,240)/10/10)*10 = 20; vertical line at x=20
        let line_value = rendered_grid.get_pixel(20, 120)[0];
        assert_eq!(line_value, 72, "grid line pixel should be gray 72");
        // ticks near the top border are gray 150 unless overwritten by label
        let tick_value = rendered_grid.get_pixel(0, 40)[0];
        assert_eq!(tick_value, 150, "ruler tick pixel should be gray 150");

        // max_size scales down preserving aspect ratio
        let out_small = dir.path().join("small.png");
        let opts_small = BoneEnhanceOptions {
            max_size: Some(100),
            ..Default::default()
        };
        let vs = render_bone_enhanced(
            subject,
            "低剂量X线序列",
            "f0001.jpg",
            Some(dir.path()),
            &out_small,
            &opts_small,
        )
        .unwrap();
        let rendered_small = decode_png(&out_small);
        let (sw, sh) = rendered_small.dimensions();
        assert_eq!(sw.max(sh), 100);
        assert!(sw < 100 && sh == 100);
        assert_eq!(vs["width"], sw as u64);
        assert_eq!(vs["height"], sh as u64);
        assert_eq!(vs["options"]["max_size"], 100);

        // max_size 0 behaves as original size
        let out_zero = dir.path().join("zero.png");
        let opts_zero = BoneEnhanceOptions {
            max_size: Some(0),
            ..Default::default()
        };
        let vz = render_bone_enhanced(
            subject,
            "低剂量X线序列",
            "f0001.jpg",
            Some(dir.path()),
            &out_zero,
            &opts_zero,
        )
        .unwrap();
        assert_eq!(vz["width"], 200);
        assert_eq!(vz["height"], 240);
    }

    #[test]
    fn render_bone_enhanced_reports_missing_series() {
        let dir = tempfile::tempdir().unwrap();
        let img = synthetic_frame(true, 64, 64);
        let high = synthetic_frame(false, 64, 64);
        let subject = make_subject(dir.path(), &img, &high);
        let out = dir.path().join("out.png");
        let err = render_bone_enhanced(
            subject,
            "no-such-series",
            "f0001.jpg",
            Some(dir.path()),
            &out,
            &BoneEnhanceOptions::default(),
        )
        .unwrap_err();
        assert!(!err.is_empty());
        assert!(!out.exists());
    }

    /// Real-frame smoke test (run explicitly with `--ignored`). Writes outputs
    /// to `LL_BONE_ENHANCE_OUT` (defaults to the temp rust-enhance folder).
    #[test]
    #[ignore]
    fn render_real_samples_smoke() {
        let data_root = std::env::var("LL_DATA_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("D:/lumber/data/raw"));
        let out_dir = std::env::var("LL_BONE_ENHANCE_OUT")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                PathBuf::from("C:/Users/35297/AppData/Local/Temp/ll-accuracy/rust-enhance")
            });
        fs::create_dir_all(&out_dir).unwrap();
        let sample_root = data_root.join("0001");
        if !sample_root.is_dir() {
            eprintln!("skipping: {} not found", sample_root.display());
            return;
        }
        let cases = [
            ("低剂量X线序列", "f0233.jpg", "f0233"),
            ("低剂量X线序列", "f0003.jpg", "f0003"),
            ("高剂量X线", "R01.jpg", "R01"),
        ];
        for (series, frame, tag) in cases {
            let out = out_dir.join(format!("{tag}__S4.png"));
            let info = render_bone_enhanced(
                "0001",
                series,
                frame,
                Some(&data_root),
                &out,
                &BoneEnhanceOptions::default(),
            )
            .unwrap();
            eprintln!("{tag} S4: {info}");
            let out_grid = out_dir.join(format!("{tag}__S5_grid.png"));
            let info_grid = render_bone_enhanced(
                "0001",
                series,
                frame,
                Some(&data_root),
                &out_grid,
                &BoneEnhanceOptions {
                    grid: true,
                    ..Default::default()
                },
            )
            .unwrap();
            eprintln!("{tag} S5: {info_grid}");
            let out_s3 = out_dir.join(format!("{tag}__S3.png"));
            let info_s3 = render_bone_enhanced(
                "0001",
                series,
                frame,
                Some(&data_root),
                &out_s3,
                &BoneEnhanceOptions {
                    spine_mask: false,
                    ..Default::default()
                },
            )
            .unwrap();
            eprintln!("{tag} S3: {info_s3}");
            let out_small = out_dir.join(format!("{tag}__S4_max640.png"));
            render_bone_enhanced(
                "0001",
                series,
                frame,
                Some(&data_root),
                &out_small,
                &BoneEnhanceOptions {
                    max_size: Some(640),
                    ..Default::default()
                },
            )
            .unwrap();
        }
    }
}
