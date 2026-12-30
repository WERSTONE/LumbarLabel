//! Headless image rendering for MCP / LLM visual annotation loops.
//!
//! Faithful Rust port of `lumbarlabel/core/imaging.py` using `image`,
//! `imageproc`, `ab_glyph` and `ndarray`. No Qt, no OpenCV required.

use std::f64::consts::PI;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use ab_glyph::{FontArc, FontVec, PxScale};
use image::{
    DynamicImage, GrayImage, ImageFormat, Luma, Rgb, RgbImage, Rgba, RgbaImage,
};
use imageproc::drawing::{draw_polygon_mut, draw_text_mut, text_size, Canvas};
use imageproc::point::Point as ImgPoint;
use ndarray::Array2;
use rustfft::num_complex::Complex64;
use rustfft::{Fft, FftPlanner};
use serde_json::{json, Value};

use crate::geometry;

pub const OVERLAY_EXISTING_COLOR: &str = "#22c55e";
pub const OVERLAY_CANDIDATE_COLORS: [&str; 7] = [
    "#f43f5e",
    "#38bdf8",
    "#f59e0b",
    "#a78bfa",
    "#14b8a6",
    "#e879f9",
    "#facc15",
];

// ---------------------------------------------------------------------------
// Public data types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct OverlayShape {
    pub label: String,
    pub contour: Vec<[f64; 2]>,
    pub centroid: [f64; 2],
    pub angle_deg: f64,
    pub sign: i32,
    pub color: String,
    pub detail: String,
    pub width: f64,
    pub dashed: bool,
    pub draw_arrow: bool,
    pub review_state: String,
    pub source: String,
    pub template_version: Option<i64>,
    pub endplate_points: Option<Vec<[f64; 2]>>,
}

impl Default for OverlayShape {
    fn default() -> Self {
        Self {
            label: String::new(),
            contour: Vec::new(),
            centroid: [0.0, 0.0],
            angle_deg: 0.0,
            sign: 1,
            color: "#f43f5e".to_string(),
            detail: String::new(),
            width: 2.0,
            dashed: false,
            draw_arrow: true,
            review_state: String::new(),
            source: String::new(),
            template_version: None,
            endplate_points: None,
        }
    }
}

impl OverlayShape {
    pub fn new(
        label: impl Into<String>,
        contour: Vec<[f64; 2]>,
        centroid: [f64; 2],
        angle_deg: f64,
        sign: i32,
    ) -> Self {
        Self {
            label: label.into(),
            contour,
            centroid,
            angle_deg,
            sign,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct Marker {
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub color: String,
}

impl Marker {
    pub fn new(label: impl Into<String>, x: f64, y: f64) -> Self {
        Self {
            label: label.into(),
            x,
            y,
            color: "#facc15".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AnnotationRenderOptions {
    pub grid: bool,
    pub grid_step: Option<f64>,
    pub crop_bbox: Option<[f64; 4]>,
    pub zoom: Option<f64>,
    pub max_size: u32,
    pub enhance: bool,
    pub denoise: bool,
    pub invert: Option<bool>,
    pub output_path: Option<PathBuf>,
    pub title: String,
    pub notes: Vec<String>,
    pub markers: Vec<Marker>,
    pub temporal_paths: Option<Vec<PathBuf>>,
    pub temporal_index: i32,
    pub temporal_window: usize,
}

impl Default for AnnotationRenderOptions {
    fn default() -> Self {
        Self {
            grid: true,
            grid_step: None,
            crop_bbox: None,
            zoom: None,
            max_size: 1200,
            enhance: true,
            denoise: true,
            invert: None,
            output_path: None,
            title: String::new(),
            notes: Vec::new(),
            markers: Vec::new(),
            temporal_paths: None,
            temporal_index: -1,
            temporal_window: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorkspaceOptions {
    pub template_contour: Vec<[f64; 2]>,
    pub template_centroid: [f64; 2],
    pub template_angle_deg: f64,
    pub template_sign: i32,
    pub template_label: String,
    pub template_detail: String,
    pub crop_bbox: Option<[f64; 4]>,
    pub zoom: Option<f64>,
    pub grid: bool,
    pub grid_step: Option<f64>,
    pub max_size: u32,
    pub enhance: bool,
    pub denoise: bool,
    pub invert: Option<bool>,
    pub output_path: Option<PathBuf>,
    pub header_lines: Vec<String>,
    pub temporal_paths: Option<Vec<PathBuf>>,
    pub temporal_index: i32,
    pub temporal_window: usize,
}

impl Default for WorkspaceOptions {
    fn default() -> Self {
        Self {
            template_contour: Vec::new(),
            template_centroid: [0.0, 0.0],
            template_angle_deg: 0.0,
            template_sign: 1,
            template_label: String::new(),
            template_detail: String::new(),
            crop_bbox: None,
            zoom: None,
            grid: true,
            grid_step: Some(25.0),
            max_size: 1200,
            enhance: true,
            denoise: true,
            invert: None,
            output_path: None,
            header_lines: Vec::new(),
            temporal_paths: None,
            temporal_index: -1,
            temporal_window: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GridRenderOptions {
    pub bbox: Option<[f64; 4]>,
    pub rows: u32,
    pub cols: u32,
    pub max_size: u32,
    pub enhance: bool,
    pub denoise: bool,
    pub invert: Option<bool>,
    pub output_path: Option<PathBuf>,
    pub title: String,
    pub temporal_paths: Option<Vec<PathBuf>>,
    pub temporal_index: i32,
    pub temporal_window: usize,
}

impl Default for GridRenderOptions {
    fn default() -> Self {
        Self {
            bbox: None,
            rows: 4,
            cols: 4,
            max_size: 900,
            enhance: true,
            denoise: true,
            invert: None,
            output_path: None,
            title: String::new(),
            temporal_paths: None,
            temporal_index: -1,
            temporal_window: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ContactSheetOptions {
    pub columns: u32,
    pub tile_size: u32,
    pub max_size: u32,
    pub output_path: Option<PathBuf>,
    pub title: String,
}

impl Default for ContactSheetOptions {
    fn default() -> Self {
        Self {
            columns: 3,
            tile_size: 360,
            max_size: 1100,
            output_path: None,
            title: String::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Preview directory / IO
// ---------------------------------------------------------------------------

pub fn preview_dir() -> Result<PathBuf, String> {
    let root = std::env::temp_dir().join("lumbarlabel_mcp");
    fs::create_dir_all(&root).map_err(|e| format!("failed to create preview dir: {e}"))?;
    if let Ok(entries) = fs::read_dir(&root) {
        let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let is_png = path
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("png"))
                .unwrap_or(false);
            if !is_png {
                continue;
            }
            let modified = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            files.push((modified, path));
        }
        files.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, old) in files.into_iter().skip(200) {
            let _ = fs::remove_file(old);
        }
    }
    Ok(root)
}

pub fn load_gray<P: AsRef<Path>>(path: P) -> Result<Array2<f32>, String> {
    let path = path.as_ref();
    let img = image::open(path)
        .map_err(|e| format!("failed to open image {}: {e}", path.display()))?;
    let gray = img.to_luma8();
    let (w, h) = gray.dimensions();
    let data: Vec<f32> = gray.pixels().map(|p| p[0] as f32).collect();
    Array2::from_shape_vec((h as usize, w as usize), data)
        .map_err(|e| format!("invalid image dimensions: {e}"))
}

fn source_gray(
    image_path: &Path,
    temporal_paths: Option<&[PathBuf]>,
    temporal_index: i32,
    temporal_window: usize,
) -> Result<Array2<f32>, String> {
    if let Some(paths) = temporal_paths {
        if temporal_window > 0 && temporal_index >= 0 && (temporal_index as usize) < paths.len() {
            if let Ok(avg) = temporal_average_gray(paths, temporal_index as usize, temporal_window) {
                return Ok(avg);
            }
        }
    }
    load_gray(image_path)
}

// ---------------------------------------------------------------------------
// Temporal averaging with FFT phase correlation
// ---------------------------------------------------------------------------

fn integer_shift(image: &Array2<f32>, dx: i32, dy: i32) -> Array2<f32> {
    let (h, w) = image.dim();
    if h == 0 || w == 0 {
        return image.clone();
    }
    if dy.abs() >= h as i32 || dx.abs() >= w as i32 {
        return image.clone();
    }
    let mut out = Array2::zeros((h, w));
    for y in 0..h {
        let sy = (y as i32 - dy).clamp(0, h as i32 - 1) as usize;
        for x in 0..w {
            let sx = (x as i32 - dx).clamp(0, w as i32 - 1) as usize;
            out[[y, x]] = image[[sy, sx]];
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TemporalCacheKey {
    files: Vec<(PathBuf, u128, u64)>,
    target: usize,
    window: usize,
}

struct TemporalCache {
    entries: Vec<(TemporalCacheKey, Array2<f32>)>,
    total_bytes: usize,
}

static TEMPORAL_CACHE: OnceLock<Mutex<TemporalCache>> = OnceLock::new();
const TEMPORAL_CACHE_LIMIT: usize = 8;
const TEMPORAL_CACHE_MAX_BYTES: usize = 128 * 1024 * 1024;

fn temporal_array_bytes(value: &Array2<f32>) -> usize {
    value.len().saturating_mul(std::mem::size_of::<f32>())
}

fn temporal_cache() -> &'static Mutex<TemporalCache> {
    TEMPORAL_CACHE.get_or_init(|| {
        Mutex::new(TemporalCache {
            entries: Vec::new(),
            total_bytes: 0,
        })
    })
}

fn temporal_cache_get(key: &TemporalCacheKey) -> Option<Array2<f32>> {
    let mut cache = temporal_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let position = cache
        .entries
        .iter()
        .position(|(entry_key, _)| entry_key == key)?;
    let entry = cache.entries.remove(position);
    let value = entry.1.clone();
    cache.entries.push(entry);
    Some(value)
}

fn temporal_cache_put(key: TemporalCacheKey, value: Array2<f32>) {
    let mut cache = temporal_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let value_bytes = temporal_array_bytes(&value);
    if value_bytes > TEMPORAL_CACHE_MAX_BYTES {
        return;
    }
    if let Some(position) = cache
        .entries
        .iter()
        .position(|(entry_key, _)| entry_key == &key)
    {
        let removed = cache.entries.remove(position);
        cache.total_bytes = cache.total_bytes.saturating_sub(temporal_array_bytes(&removed.1));
    }
    cache.entries.push((key, value));
    cache.total_bytes = cache.total_bytes.saturating_add(value_bytes);
    while cache.entries.len() > TEMPORAL_CACHE_LIMIT
        || cache.total_bytes > TEMPORAL_CACHE_MAX_BYTES
    {
        if cache.entries.is_empty() {
            break;
        }
        let removed = cache.entries.remove(0);
        cache.total_bytes = cache.total_bytes.saturating_sub(temporal_array_bytes(&removed.1));
    }
}

#[cfg(test)]
fn clear_temporal_cache() {
    if let Some(cache) = TEMPORAL_CACHE.get() {
        if let Ok(mut cache) = cache.lock() {
            cache.entries.clear();
            cache.total_bytes = 0;
        }
    }
}

/// 2D complex FFT plans for one image size using rustfft. Reused across all
/// frames in a temporal-average call; arbitrary sizes are supported natively
/// (no power-of-two padding).
struct Fft2Plans {
    h: usize,
    w: usize,
    row_fwd: Arc<dyn Fft<f64>>,
    row_inv: Arc<dyn Fft<f64>>,
    col_fwd: Arc<dyn Fft<f64>>,
    col_inv: Arc<dyn Fft<f64>>,
    row_scratch: Vec<Complex64>,
    col_scratch: Vec<Complex64>,
    column: Vec<Complex64>,
}

impl Fft2Plans {
    fn new(h: usize, w: usize) -> Self {
        let mut planner = FftPlanner::<f64>::new();
        let row_fwd = planner.plan_fft_forward(w);
        let row_inv = planner.plan_fft_inverse(w);
        let col_fwd = planner.plan_fft_forward(h);
        let col_inv = planner.plan_fft_inverse(h);
        let row_scratch_len = row_fwd
            .get_inplace_scratch_len()
            .max(row_inv.get_inplace_scratch_len());
        let col_scratch_len = col_fwd
            .get_inplace_scratch_len()
            .max(col_inv.get_inplace_scratch_len());
        Self {
            h,
            w,
            row_fwd,
            row_inv,
            col_fwd,
            col_inv,
            row_scratch: vec![Complex64::new(0.0, 0.0); row_scratch_len],
            col_scratch: vec![Complex64::new(0.0, 0.0); col_scratch_len],
            column: vec![Complex64::new(0.0, 0.0); h],
        }
    }

    fn transform(&mut self, data: &mut [Complex64], inverse: bool) {
        debug_assert_eq!(data.len(), self.h * self.w);
        let row_plan = if inverse {
            Arc::clone(&self.row_inv)
        } else {
            Arc::clone(&self.row_fwd)
        };
        for y in 0..self.h {
            let row = &mut data[y * self.w..(y + 1) * self.w];
            row_plan.process_with_scratch(row, &mut self.row_scratch);
        }
        let col_plan = if inverse {
            Arc::clone(&self.col_inv)
        } else {
            Arc::clone(&self.col_fwd)
        };
        for x in 0..self.w {
            for y in 0..self.h {
                self.column[y] = data[y * self.w + x];
            }
            col_plan.process_with_scratch(&mut self.column, &mut self.col_scratch);
            for y in 0..self.h {
                data[y * self.w + x] = self.column[y];
            }
        }
    }

    fn forward_spectrum(
        &mut self,
        image: &Array2<f32>,
        han_y: &[f64],
        han_x: &[f64],
        out: &mut Vec<Complex64>,
    ) {
        let n = (self.h * self.w) as f64;
        let mean: f64 = image.iter().map(|&v| v as f64).sum::<f64>() / n;
        out.clear();
        out.resize(self.h * self.w, Complex64::new(0.0, 0.0));
        for y in 0..self.h {
            let wy = han_y[y];
            for x in 0..self.w {
                let win = wy * han_x[x];
                let value = (image[[y, x]] as f64 - mean) * win;
                out[y * self.w + x] = Complex64::new(value, 0.0);
            }
        }
        self.transform(out, false);
    }
}

fn phase_shift_from_spectrum(
    ref_spec: &[Complex64],
    moving_spec: &[Complex64],
    corr: &mut Vec<Complex64>,
    plans: &mut Fft2Plans,
) -> (i32, i32) {
    let h = plans.h;
    let w = plans.w;
    corr.resize(h * w, Complex64::new(0.0, 0.0));
    for index in 0..(h * w) {
        let c = ref_spec[index] * moving_spec[index].conj();
        let denom = c.norm();
        // Python sets denom = 1.0 for tiny values, leaving the numerator untouched.
        corr[index] = if denom < 1e-6 { c } else { c / denom };
    }
    plans.transform(corr, true);
    let mut best_val = f64::NEG_INFINITY;
    let mut best_idx = 0usize;
    for (index, value) in corr.iter().enumerate() {
        if value.re > best_val {
            best_val = value.re;
            best_idx = index;
        }
    }
    // Phase-only correlation has an unnormalized peak of ~N at the true
    // translation. Reject weak peaks from flat/noisy frames where a random
    // shift would only blur the temporal average.
    let pixel_count = (h * w).max(1) as f64;
    let normalized_peak = best_val / pixel_count;
    let noise_floor = (2.0 * (2.0 * pixel_count.ln() / pixel_count).sqrt()).max(0.025);
    if !normalized_peak.is_finite() || normalized_peak < noise_floor {
        return (0, 0);
    }
    let mut y = (best_idx / w) as i32;
    let mut x = (best_idx % w) as i32;
    if y > (h / 2) as i32 {
        y -= h as i32;
    }
    if x > (w / 2) as i32 {
        x -= w as i32;
    }
    if x.abs() > (w / 4) as i32 || y.abs() > (h / 4) as i32 {
        return (0, 0);
    }
    // `moving` was shifted relative to `ref`: the correlation peak at (x, y)
    // already carries the inverse translation needed by `integer_shift`.
    (x, y)
}

fn hanning(n: usize) -> Vec<f64> {
    if n <= 1 {
        return vec![1.0; n];
    }
    (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / (n - 1) as f64).cos())
        .collect()
}

fn percentile_inplace(values: &mut [f32], q: f64) -> f64 {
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


pub fn should_invert(gray: &Array2<f32>) -> bool {
    let (h, w) = gray.dim();
    if h == 0 || w == 0 {
        return false;
    }
    let k = ((h.min(w) as f64) * 0.01).floor() as usize;
    let k = k.max(2);
    let y_start = k.min(h);
    let y_end = if h > 2 * k { h - k } else { h };
    let x_start = k.min(w);
    let x_end = if w > 2 * k { w - k } else { w };
    let mut inner: Vec<f32> = Vec::new();
    if y_start < y_end && x_start < x_end {
        for y in y_start..y_end {
            for x in x_start..x_end {
                inner.push(gray[[y, x]]);
            }
        }
    }
    if inner.is_empty() {
        inner = gray.iter().copied().collect();
    }
    if inner.is_empty() {
        return false;
    }
    let med = percentile_inplace(&mut inner, 50.0);
    med > 127.0
}

fn gaussian_blur_f32(src: &Array2<f32>, sigma: f64) -> Array2<f32> {
    let (h, w) = src.dim();
    if h == 0 || w == 0 || sigma <= 0.0 {
        return src.clone();
    }
    let radius = ((3.0 * sigma).ceil() as i32).max(1) as usize;
    let mut kernel = Vec::with_capacity(radius * 2 + 1);
    let mut sum = 0.0f64;
    for i in -(radius as i32)..=(radius as i32) {
        let value = (-(i * i) as f64 / (2.0 * sigma * sigma)).exp();
        kernel.push(value as f32);
        sum += value;
    }
    for value in kernel.iter_mut() {
        *value = (*value as f64 / sum) as f32;
    }
    let owned: Vec<f32>;
    let input: &[f32] = match src.as_slice() {
        Some(slice) => slice,
        None => {
            owned = src.iter().copied().collect();
            &owned
        }
    };
    let mut horizontal = vec![0.0f32; h * w];
    for y in 0..h {
        let row = &input[y * w..(y + 1) * w];
        let dst = &mut horizontal[y * w..(y + 1) * w];
        for (x, slot) in dst.iter_mut().enumerate() {
            let mut acc = 0.0f32;
            for (tap, weight) in kernel.iter().enumerate() {
                let source = (x as i32 + tap as i32 - radius as i32)
                    .clamp(0, w as i32 - 1) as usize;
                acc += row[source] * *weight;
            }
            *slot = acc;
        }
    }
    let mut output = vec![0.0f32; h * w];
    for (tap, weight) in kernel.iter().enumerate() {
        for y in 0..h {
            let source_y = (y as i32 + tap as i32 - radius as i32)
                .clamp(0, h as i32 - 1) as usize;
            let src_row = &horizontal[source_y * w..(source_y + 1) * w];
            let dst_row = &mut output[y * w..(y + 1) * w];
            for x in 0..w {
                dst_row[x] += src_row[x] * *weight;
            }
        }
    }
    Array2::from_shape_vec((h, w), output).unwrap_or_else(|_| src.clone())
}

pub fn apply_clahe(gray: &Array2<u8>, clip_limit: f64, grid: usize) -> Array2<u8> {
    let (h, w) = gray.dim();
    if h == 0 || w == 0 || grid == 0 || clip_limit <= 0.0 {
        return gray.clone();
    }
    let tiles_x = grid;
    let tiles_y = grid;
    let bottom = (tiles_y - (h % tiles_y)) % tiles_y;
    let right = (tiles_x - (w % tiles_x)) % tiles_x;
    let padded_h = h + bottom;
    let padded_w = w + right;
    let tile_w = padded_w / tiles_x;
    let tile_h = padded_h / tiles_y;
    let area = (tile_w * tile_h) as u64;

    fn reflect101(index: usize, len: usize) -> usize {
        if len <= 1 {
            return 0;
        }
        let period = 2 * (len - 1);
        let mut value = index % period;
        if value >= len {
            value = period - value;
        }
        value
    }

    let mut extended = vec![0u8; padded_h * padded_w];
    for y in 0..padded_h {
        let source_y = reflect101(y, h);
        for x in 0..padded_w {
            let source_x = reflect101(x, w);
            extended[y * padded_w + x] = gray[[source_y, source_x]];
        }
    }

    let clip = ((clip_limit * area as f64 / 256.0) as i64).max(1) as u64;
    let lut_scale = 255.0f32 / area as f32;
    let mut luts = vec![[0u8; 256]; tiles_x * tiles_y];
    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            let mut hist = [0u64; 256];
            let y0 = ty * tile_h;
            let x0 = tx * tile_w;
            for y in y0..(y0 + tile_h) {
                let row = &extended[y * padded_w + x0..y * padded_w + x0 + tile_w];
                for &value in row {
                    hist[value as usize] += 1;
                }
            }
            let mut clipped = 0u64;
            for bin in hist.iter_mut() {
                if *bin > clip {
                    clipped += *bin - clip;
                    *bin = clip;
                }
            }
            let batch = clipped / 256;
            let mut residual = clipped % 256;
            if batch > 0 {
                for bin in hist.iter_mut() {
                    *bin += batch;
                }
            }
            if residual > 0 {
                let step = (256u64 / residual).max(1) as usize;
                let mut index = 0usize;
                while index < 256 && residual > 0 {
                    hist[index] += 1;
                    residual -= 1;
                    index += step;
                }
            }
            let lut = &mut luts[ty * tiles_x + tx];
            let mut sum = 0u64;
            for index in 0..256 {
                sum += hist[index];
                lut[index] = (sum as f32 * lut_scale)
                    .round_ties_even()
                    .clamp(0.0, 255.0) as u8;
            }
        }
    }

    struct AxisMap {
        low: Vec<usize>,
        high: Vec<usize>,
        weight: Vec<f32>,
        inverse: Vec<f32>,
    }
    fn axis_map(len: usize, tiles: usize, tile_size: usize) -> AxisMap {
        let inverse_step = 1.0f32 / tile_size as f32;
        let mut low = Vec::with_capacity(len);
        let mut high = Vec::with_capacity(len);
        let mut weight = Vec::with_capacity(len);
        let mut inverse = Vec::with_capacity(len);
        for index in 0..len {
            let continuous = index as f32 * inverse_step - 0.5f32;
            let first = continuous.floor() as i32;
            let second = first + 1;
            let fraction = continuous - first as f32;
            low.push(first.max(0) as usize);
            high.push(second.min(tiles as i32 - 1).max(0) as usize);
            weight.push(fraction);
            inverse.push(1.0f32 - fraction);
        }
        AxisMap {
            low,
            high,
            weight,
            inverse,
        }
    }
    let x_map = axis_map(w, tiles_x, tile_w);
    let y_map = axis_map(h, tiles_y, tile_h);

    let mut out = Array2::zeros((h, w));
    for y in 0..h {
        let ty1 = y_map.low[y];
        let ty2 = y_map.high[y];
        let ya = y_map.weight[y];
        let ya1 = y_map.inverse[y];
        let plane1 = ty1 * tiles_x;
        let plane2 = ty2 * tiles_x;
        for x in 0..w {
            let value = gray[[y, x]] as usize;
            let tx1 = x_map.low[x];
            let tx2 = x_map.high[x];
            let xa = x_map.weight[x];
            let xa1 = x_map.inverse[x];
            let top = luts[plane1 + tx1][value] as f32 * xa1
                + luts[plane1 + tx2][value] as f32 * xa;
            let bottom = luts[plane2 + tx1][value] as f32 * xa1
                + luts[plane2 + tx2][value] as f32 * xa;
            let mapped = (top * ya1 + bottom * ya)
                .round_ties_even()
                .clamp(0.0, 255.0) as u8;
            out[[y, x]] = mapped;
        }
    }
    out
}

pub fn normalize_display(
    gray: &Array2<f32>,
    invert: Option<bool>,
    enhance: bool,
    denoise: bool,
) -> (Array2<u8>, bool) {
    let (h, w) = gray.dim();
    let mut arr = gray.clone();
    let inv = invert.unwrap_or_else(|| should_invert(gray));
    if inv {
        for v in arr.iter_mut() {
            *v = 255.0 - *v;
        }
    }
    if !enhance {
        let out = Array2::from_shape_fn((h, w), |(y, x)| {
            arr[[y, x]].clamp(0.0, 255.0) as u8
        });
        return (out, inv);
    }
    let mut vals: Vec<f32> = arr.iter().copied().collect();
    let lo = percentile_inplace(&mut vals, 1.0);
    let hi = percentile_inplace(&mut vals, 99.0);
    if hi - lo > 1.0 {
        let factor = 255.0 / (hi - lo);
        for v in arr.iter_mut() {
            *v = (*v - lo as f32) * factor as f32;
        }
    }
    // Quantize after min-max (matches numpy clip -> uint8), then apply CLAHE
    // before denoise/contrast/sharpening (same order as the Python OpenCV path).
    let quantized: Array2<u8> = Array2::from_shape_fn((h, w), |(y, x)| {
        arr[[y, x]].clamp(0.0, 255.0) as u8
    });
    // Auto-inverted frames are low-dose fluoroscopy with bright air/dark
    // bone; use a stronger local contrast clip there so faint endplates and
    // vertebral cortices remain visible to the visual annotation loop.
    let clahe_clip = if inv { 5.5 } else { 3.2 };
    let equalized = apply_clahe(&quantized, clahe_clip, 8);
    let mut img: Array2<f32> = equalized.mapv(|v| v as f32);
    if denoise {
        let blurred = gaussian_blur_f32(&img, 1.1);
        img = blurred.mapv(|v| v.round_ties_even().clamp(0.0, 255.0));
    }
    // Contrast 1.25 (PIL ImageEnhance.Contrast equivalent).
    let mean: f32 = img.iter().sum::<f32>() / (h * w).max(1) as f32;
    img.mapv_inplace(|v| (mean + 1.25 * (v - mean)).clamp(0.0, 255.0));
    // UnsharpMask(radius=2, percent=24 if denoise else 40, threshold=4).
    let blurred = gaussian_blur_f32(&img, 2.0);
    let percent = if denoise { 24.0f32 } else { 40.0f32 };
    let out = Array2::from_shape_fn((h, w), |(y, x)| {
        let src = img[[y, x]];
        let diff = src - blurred[[y, x]];
        let v = if diff.abs() > 4.0 {
            src + percent / 100.0 * diff
        } else {
            src
        };
        v.round_ties_even().clamp(0.0, 255.0) as u8
    });
    (out, inv)
}

fn temporal_file_signature(path: &Path) -> (u128, u64) {
    match fs::metadata(path) {
        Ok(meta) => {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            (mtime, meta.len())
        }
        Err(_) => (0, 0),
    }
}

pub fn temporal_average_gray(
    paths: &[PathBuf],
    target_index: usize,
    window: usize,
) -> Result<Array2<f32>, String> {
    if target_index >= paths.len() {
        return Err(format!(
            "target_index {target_index} out of range for {} paths",
            paths.len()
        ));
    }
    if window == 0 {
        return load_gray(&paths[target_index]);
    }
    let start = target_index.saturating_sub(window);
    let end = (target_index + window + 1).min(paths.len());
    let key = TemporalCacheKey {
        files: (start..end)
            .map(|index| {
                let path = paths[index].clone();
                let (mtime, size) = temporal_file_signature(&path);
                (path, mtime, size)
            })
            .collect(),
        target: target_index - start,
        window,
    };
    if let Some(cached) = temporal_cache_get(&key) {
        return Ok(cached);
    }

    let raw_target = load_gray(&paths[target_index])?;
    let (h, w) = raw_target.dim();
    if h == 0 || w == 0 {
        return Ok(raw_target);
    }
    let prep = |arr: &Array2<f32>| -> Array2<f32> {
        let (ph, pw) = arr.dim();
        let inv_flag = should_invert(arr);
        let vals: Vec<f32> = arr
            .iter()
            .map(|&v| if inv_flag { 255.0 - v } else { v })
            .collect();
        let mut sample = vals.clone();
        let lo = percentile_inplace(&mut sample, 1.0) as f32;
        let hi = percentile_inplace(&mut sample, 99.0) as f32;
        let scale = 255.0 / (hi - lo).max(1.0);
        let mut scaled = Array2::from_shape_fn((ph, pw), |(y, x)| {
            (vals[y * pw + x] - lo) * scale
        });
        scaled = gaussian_blur_f32(&scaled, 1.5);
        // Python's prep returns a uint8 array before `_phase_shift` casts it
        // back to float32; quantize here to match that intermediate step.
        Array2::from_shape_fn((ph, pw), |(y, x)| {
            scaled[[y, x]]
                .round_ties_even()
                .clamp(0.0, 255.0) as u8 as f32
        })
    };

    let target_prep = prep(&raw_target);
    let han_y = hanning(h);
    let han_x = hanning(w);
    let mut plans = Fft2Plans::new(h, w);
    let mut ref_spec = Vec::new();
    plans.forward_spectrum(&target_prep, &han_y, &han_x, &mut ref_spec);
    let mut moving_spec = Vec::new();
    let mut corr = Vec::new();
    let mut accumulated = raw_target.clone();
    let mut count = 1u32;
    for index in start..end {
        if index == target_index {
            continue;
        }
        let raw_moving = match load_gray(&paths[index]) {
            Ok(value) => value,
            Err(_) => continue,
        };
        if raw_moving.dim() != raw_target.dim() {
            continue;
        }
        let moving_prep = prep(&raw_moving);
        plans.forward_spectrum(&moving_prep, &han_y, &han_x, &mut moving_spec);
        let (dx, dy) = phase_shift_from_spectrum(
            &ref_spec,
            &moving_spec,
            &mut corr,
            &mut plans,
        );
        let aligned = integer_shift(&raw_moving, dx, dy);
        for (dst, value) in accumulated.iter_mut().zip(aligned.iter()) {
            *dst += *value;
        }
        count += 1;
    }
    let count_f = count.max(1) as f32;
    let result = accumulated.mapv(|value| value / count_f);
    temporal_cache_put(key, result.clone());
    Ok(result)
}

pub fn load_tracking_image(path: &Path, enhance: bool) -> Result<Array2<f32>, String> {
    let gray = load_gray(path)?;
    let (display, _) = normalize_display(&gray, None, enhance, false);
    Ok(display.mapv(|v| v as f32))
}

fn pillow_thumbnail_size(width: u32, height: u32, max_size: u32) -> (u32, u32) {
    let w = width as f64;
    let h = height as f64;
    let x = max_size as f64;
    let y = max_size as f64;
    if x >= w && y >= h {
        return (width, height);
    }
    let aspect = w / h;
    let mut out_w = max_size;
    let mut out_h = max_size;
    if x / y >= aspect {
        let number = y * aspect;
        let floor = number.floor();
        let ceil = number.ceil();
        let floor_err = (aspect - floor / y).abs();
        let ceil_err = (aspect - ceil / y).abs();
        let chosen = if floor_err <= ceil_err { floor } else { ceil };
        out_w = chosen.max(1.0) as u32;
    } else {
        let number = x / aspect;
        let floor = number.floor();
        let ceil = number.ceil();
        let floor_key = if floor == 0.0 { 0.0 } else { (aspect - x / floor).abs() };
        let ceil_key = if ceil == 0.0 { 0.0 } else { (aspect - x / ceil).abs() };
        let chosen = if floor_key <= ceil_key { floor } else { ceil };
        out_h = chosen.max(1.0) as u32;
    }
    (out_w, out_h)
}

pub fn render_display_png(
    path: &Path,
    temporal_paths: Option<&[PathBuf]>,
    temporal_index: i32,
    temporal_window: usize,
    invert: Option<bool>,
    enhance: bool,
    denoise: bool,
    max_size: Option<u32>,
) -> Result<Vec<u8>, String> {
    let gray = source_gray(path, temporal_paths, temporal_index, temporal_window)?;
    let (display, _) = normalize_display(&gray, invert, enhance, denoise);
    let (h, w) = display.dim();
    let raw: Vec<u8> = display.iter().copied().collect();
    let mut gray_img = GrayImage::from_raw(w as u32, h as u32, raw)
        .ok_or_else(|| "failed to build display image".to_string())?;
    if let Some(m) = max_size {
        let max_dim = gray_img.width().max(gray_img.height());
        if m > 0 && max_dim > m {
            let (nw, nh) = pillow_thumbnail_size(gray_img.width(), gray_img.height(), m);
            gray_img = image::imageops::resize(
                &gray_img,
                nw,
                nh,
                image::imageops::FilterType::Lanczos3,
            );
        }
    }
    let dynimg = DynamicImage::ImageLuma8(gray_img);
    let mut bytes = Vec::new();
    dynimg
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .map_err(|e| format!("failed to encode png: {e}"))?;
    Ok(bytes)
}

// ---------------------------------------------------------------------------
// Drawing helpers
// ---------------------------------------------------------------------------

fn hex_rgb(s: &str) -> [u8; 3] {
    let trimmed = s.trim().trim_start_matches('#');
    let parse = |part: &str| u8::from_str_radix(part, 16).unwrap_or(0);
    if trimmed.len() == 6 {
        [
            parse(&trimmed[0..2]),
            parse(&trimmed[2..4]),
            parse(&trimmed[4..6]),
        ]
    } else if trimmed.len() == 3 {
        let r = parse(&trimmed[0..1]);
        let g = parse(&trimmed[1..2]);
        let b = parse(&trimmed[2..3]);
        [r * 17, g * 17, b * 17]
    } else if trimmed.len() == 8 {
        [
            parse(&trimmed[0..2]),
            parse(&trimmed[2..4]),
            parse(&trimmed[4..6]),
        ]
    } else {
        [244, 63, 94]
    }
}

fn rgba_of(s: &str, alpha: u8) -> Rgba<u8> {
    let rgb = hex_rgb(s);
    Rgba([rgb[0], rgb[1], rgb[2], alpha])
}

struct DrawCanvas {
    img: RgbaImage,
}

impl DrawCanvas {
    fn new(width: u32, height: u32, bg: Rgba<u8>) -> Self {
        Self {
            img: RgbaImage::from_pixel(width.max(1), height.max(1), bg),
        }
    }

    fn from_rgb(rgb: RgbImage) -> Self {
        let (w, h) = rgb.dimensions();
        let mut img = RgbaImage::new(w, h);
        for (x, y, p) in rgb.enumerate_pixels() {
            img.put_pixel(x, y, Rgba([p[0], p[1], p[2], 255]));
        }
        Self { img }
    }

    fn width(&self) -> u32 {
        self.img.width()
    }

    fn height(&self) -> u32 {
        self.img.height()
    }

    fn blend_pixel(&mut self, x: u32, y: u32, color: Rgba<u8>) {
        let (w, h) = (self.width(), self.height());
        if x >= w || y >= h {
            return;
        }
        let a = color[3] as f32 / 255.0;
        let dst = self.img.get_pixel_mut(x, y);
        if color[3] == 255 {
            *dst = color;
            return;
        }
        let inv = 1.0 - a;
        dst[0] = (color[0] as f32 * a + dst[0] as f32 * inv).round_ties_even() as u8;
        dst[1] = (color[1] as f32 * a + dst[1] as f32 * inv).round_ties_even() as u8;
        dst[2] = (color[2] as f32 * a + dst[2] as f32 * inv).round_ties_even() as u8;
        dst[3] = 255;
    }

    fn into_rgb(self) -> RgbImage {
        let (w, h) = self.img.dimensions();
        let mut out = RgbImage::new(w, h);
        for (x, y, p) in self.img.enumerate_pixels() {
            out.put_pixel(x, y, Rgb([p[0], p[1], p[2]]));
        }
        out
    }
}

impl Canvas for DrawCanvas {
    type Pixel = Rgba<u8>;

    fn dimensions(&self) -> (u32, u32) {
        self.img.dimensions()
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        *self.img.get_pixel(x, y)
    }

    fn draw_pixel(&mut self, x: u32, y: u32, color: Self::Pixel) {
        let (w, h) = self.dimensions();
        if x < w && y < h {
            self.blend_pixel(x, y, color);
        }
    }
}

fn draw_line_f(
    canvas: &mut DrawCanvas,
    a: [f64; 2],
    b: [f64; 2],
    color: Rgba<u8>,
    width: f64,
) {
    if !a[0].is_finite()
        || !a[1].is_finite()
        || !b[0].is_finite()
        || !b[1].is_finite()
    {
        return;
    }
    let (w, h) = (canvas.width() as f64, canvas.height() as f64);
    let r = width.max(1.0) * 0.5;
    let minx = (a[0].min(b[0]) - r - 1.0).floor().max(0.0) as i32;
    let maxx = (a[0].max(b[0]) + r + 1.0)
        .ceil()
        .min(w - 1.0)
        .max(-1.0) as i32;
    let miny = (a[1].min(b[1]) - r - 1.0).floor().max(0.0) as i32;
    let maxy = (a[1].max(b[1]) + r + 1.0)
        .ceil()
        .min(h - 1.0)
        .max(-1.0) as i32;
    if maxx < minx || maxy < miny {
        return;
    }
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len2 = abx * abx + aby * aby;
    for y in miny..=maxy {
        for x in minx..=maxx {
            let px = x as f64;
            let py = y as f64;
            let t = if len2 <= 1e-12 {
                0.0
            } else {
                (((px - a[0]) * abx + (py - a[1]) * aby) / len2).clamp(0.0, 1.0)
            };
            let qx = a[0] + t * abx;
            let qy = a[1] + t * aby;
            let dist = ((px - qx).powi(2) + (py - qy).powi(2)).sqrt();
            let coverage = (r + 0.5 - dist).clamp(0.0, 1.0);
            if coverage > 0.0 {
                let alpha = ((color[3] as f64) * coverage).round_ties_even().clamp(0.0, 255.0) as u8;
                if alpha > 0 {
                    canvas.blend_pixel(
                        x as u32,
                        y as u32,
                        Rgba([color[0], color[1], color[2], alpha]),
                    );
                }
            }
        }
    }
}

fn draw_polyline(
    canvas: &mut DrawCanvas,
    pts: &[[f64; 2]],
    closed: bool,
    color: Rgba<u8>,
    width: f64,
) {
    if pts.len() < 2 {
        return;
    }
    for i in 0..pts.len() - 1 {
        draw_line_f(canvas, pts[i], pts[i + 1], color, width);
    }
    if closed && pts.len() >= 2 {
        draw_line_f(canvas, pts[pts.len() - 1], pts[0], color, width);
    }
}

fn draw_dashed_line(
    canvas: &mut DrawCanvas,
    a: [f64; 2],
    b: [f64; 2],
    color: Rgba<u8>,
    width: f64,
    dash: f64,
) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let length = (dx * dx + dy * dy).sqrt();
    if length <= 0.0 {
        return;
    }
    let ux = dx / length;
    let uy = dy / length;
    let mut pos = 0.0;
    while pos < length {
        let end = (pos + dash).min(length);
        let p0 = [a[0] + ux * pos, a[1] + uy * pos];
        let p1 = [a[0] + ux * end, a[1] + uy * end];
        draw_line_f(canvas, p0, p1, color, width);
        pos += dash * 2.0;
    }
}

fn fill_rect_f(
    canvas: &mut DrawCanvas,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    color: Rgba<u8>,
) {
    let (w, h) = (canvas.width() as i32, canvas.height() as i32);
    let minx = x0.floor() as i32;
    let maxx = x1.floor() as i32;
    let miny = y0.floor() as i32;
    let maxy = y1.floor() as i32;
    let xs = minx.min(maxx).max(0);
    let xe = minx.max(maxx).min(w - 1);
    let ys = miny.min(maxy).max(0);
    let ye = miny.max(maxy).min(h - 1);
    if xs > xe || ys > ye {
        return;
    }
    for y in ys..=ye {
        for x in xs..=xe {
            canvas.blend_pixel(x as u32, y as u32, color);
        }
    }
}

fn draw_hollow_rect_f(
    canvas: &mut DrawCanvas,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    color: Rgba<u8>,
    width: f64,
) {
    draw_line_f(canvas, [x0, y0], [x1, y0], color, width);
    draw_line_f(canvas, [x1, y0], [x1, y1], color, width);
    draw_line_f(canvas, [x1, y1], [x0, y1], color, width);
    draw_line_f(canvas, [x0, y1], [x0, y0], color, width);
}

fn draw_circle_filled(
    canvas: &mut DrawCanvas,
    center: [f64; 2],
    radius: f64,
    color: Rgba<u8>,
) {
    if !center[0].is_finite() || !center[1].is_finite() || radius <= 0.0 {
        return;
    }
    let (w, h) = (canvas.width() as f64, canvas.height() as f64);
    let minx = (center[0] - radius - 1.0).floor().max(0.0) as i32;
    let maxx = (center[0] + radius + 1.0).ceil().min(w - 1.0).max(-1.0) as i32;
    let miny = (center[1] - radius - 1.0).floor().max(0.0) as i32;
    let maxy = (center[1] + radius + 1.0).ceil().min(h - 1.0).max(-1.0) as i32;
    for y in miny..=maxy {
        for x in minx..=maxx {
            let dx = x as f64 - center[0];
            let dy = y as f64 - center[1];
            let dist = (dx * dx + dy * dy).sqrt();
            let coverage = (radius + 0.5 - dist).clamp(0.0, 1.0);
            if coverage > 0.0 {
                let alpha = ((color[3] as f64) * coverage).round_ties_even().clamp(0.0, 255.0) as u8;
                if alpha > 0 {
                    canvas.blend_pixel(
                        x as u32,
                        y as u32,
                        Rgba([color[0], color[1], color[2], alpha]),
                    );
                }
            }
        }
    }
}

fn draw_circle_outline(
    canvas: &mut DrawCanvas,
    center: [f64; 2],
    radius: f64,
    color: Rgba<u8>,
    width: f64,
) {
    if !center[0].is_finite() || !center[1].is_finite() || radius < 0.0 {
        return;
    }
    let (w, h) = (canvas.width() as f64, canvas.height() as f64);
    let outer = radius + width * 0.5;
    let minx = (center[0] - outer - 1.0).floor().max(0.0) as i32;
    let maxx = (center[0] + outer + 1.0).ceil().min(w - 1.0).max(-1.0) as i32;
    let miny = (center[1] - outer - 1.0).floor().max(0.0) as i32;
    let maxy = (center[1] + outer + 1.0).ceil().min(h - 1.0).max(-1.0) as i32;
    let half = width.max(1.0) * 0.5;
    for y in miny..=maxy {
        for x in minx..=maxx {
            let dx = x as f64 - center[0];
            let dy = y as f64 - center[1];
            let dist = (dx * dx + dy * dy).sqrt();
            let coverage = (half + 0.5 - (dist - radius).abs()).clamp(0.0, 1.0);
            if coverage > 0.0 {
                let alpha = ((color[3] as f64) * coverage).round_ties_even().clamp(0.0, 255.0) as u8;
                if alpha > 0 {
                    canvas.blend_pixel(
                        x as u32,
                        y as u32,
                        Rgba([color[0], color[1], color[2], alpha]),
                    );
                }
            }
        }
    }
}

fn fill_polygon(
    canvas: &mut DrawCanvas,
    pts: &[[f64; 2]],
    color: Rgba<u8>,
) {
    if pts.len() < 3 {
        return;
    }
    let mut poly: Vec<ImgPoint<i32>> = pts
        .iter()
        .map(|p| ImgPoint::new(p[0].round_ties_even() as i32, p[1].round_ties_even() as i32))
        .collect();
    // imageproc panics if first == last.
    while poly.len() > 1 && poly[0] == poly[poly.len() - 1] {
        poly.pop();
    }
    if poly.len() < 3 {
        return;
    }
    draw_polygon_mut(canvas, &poly, color);
}

fn fill_triangle(
    canvas: &mut DrawCanvas,
    a: [f64; 2],
    b: [f64; 2],
    c: [f64; 2],
    color: Rgba<u8>,
) {
    fill_polygon(canvas, &[a, b, c], color);
}

fn draw_arrow(
    canvas: &mut DrawCanvas,
    start: [f64; 2],
    angle_deg: f64,
    length: f64,
    color: Rgba<u8>,
    width: f64,
) {
    let theta = angle_deg.to_radians();
    let (ux, uy) = (theta.cos(), theta.sin());
    let tip = [start[0] + ux * length, start[1] + uy * length];
    let head = (length * 0.28).max(8.0).min(18.0);
    let side = [-uy, ux];
    let base = [tip[0] - ux * head, tip[1] - uy * head];
    let left = [
        base[0] + side[0] * head * 0.45,
        base[1] + side[1] * head * 0.45,
    ];
    let right = [
        base[0] - side[0] * head * 0.45,
        base[1] - side[1] * head * 0.45,
    ];
    draw_line_f(canvas, start, base, color, width);
    fill_triangle(canvas, tip, left, right, color);
}

fn paste_rgb(canvas: &mut DrawCanvas, src: &RgbImage, dx: i32, dy: i32) {
    let (cw, ch) = (canvas.width() as i32, canvas.height() as i32);
    for (sx, sy, p) in src.enumerate_pixels() {
        let x = dx + sx as i32;
        let y = dy + sy as i32;
        if x >= 0 && y >= 0 && x < cw && y < ch {
            canvas.blend_pixel(
                x as u32,
                y as u32,
                Rgba([p[0], p[1], p[2], 255]),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Fonts (system TrueType fallback to built-in 5x7 bitmap font)
// ---------------------------------------------------------------------------

struct FontLibrary {
    face: Option<FontArc>,
}

impl FontLibrary {
    fn load() -> Self {
        let candidates = [
            "C:/Windows/Fonts/msyh.ttc",
            "C:/Windows/Fonts/msyhbd.ttc",
            "C:/Windows/Fonts/arial.ttf",
            "C:/Windows/Fonts/segoeui.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        ];
        for candidate in candidates {
            let data = match fs::read(candidate) {
                Ok(d) => d,
                Err(_) => continue,
            };
            let parsed = FontVec::try_from_vec_and_index(data.clone(), 0)
                .or_else(|_| FontVec::try_from_vec(data));
            if let Ok(font) = parsed {
                return Self {
                    face: Some(FontArc::new(font)),
                };
            }
        }
        Self { face: None }
    }

    fn font(&self, size: f64) -> Font {
        let size = size.max(6.0) as f32;
        match &self.face {
            Some(face) => Font {
                face: FontFace::TrueType(face.clone()),
                size,
            },
            None => Font {
                face: FontFace::Bitmap,
                size,
            },
        }
    }
}

#[derive(Clone)]
enum FontFace {
    TrueType(FontArc),
    Bitmap,
}

struct Font {
    face: FontFace,
    size: f32,
}

impl Font {
    fn measure(&self, text: &str) -> (f32, f32) {
        match &self.face {
            FontFace::TrueType(f) => {
                let (w, h) = text_size(
                    PxScale::from(self.size),
                    f,
                    text,
                );
                (w as f32, ((self.size * 0.95).max(h as f32)).max(1.0))
            }
            FontFace::Bitmap => {
                let scale = (self.size * 0.75 / 7.0).max(1.0);
                (
                    text.chars().count() as f32 * 6.0 * scale,
                    7.0 * scale,
                )
            }
        }
    }

    fn width(&self, text: &str) -> f32 {
        self.measure(text).0
    }

    fn draw(
        &self,
        canvas: &mut DrawCanvas,
        x: f32,
        y: f32,
        text: &str,
        color: Rgba<u8>,
    ) {
        if text.is_empty() {
            return;
        }
        match &self.face {
            FontFace::TrueType(f) => {
                draw_text_mut(
                    canvas,
                    color,
                    x.round_ties_even() as i32,
                    y.round_ties_even() as i32,
                    PxScale::from(self.size),
                    f,
                    text,
                );
            }
            FontFace::Bitmap => {
                let scale = (self.size * 0.75 / 7.0).max(1.0);
                let mut cursor = x;
                for ch in text.chars() {
                    let glyph = glyph_5x7(ch);
                    for row in 0..7 {
                        for col in 0..5 {
                            if glyph[row] & (1 << (4 - col)) != 0 {
                                let gx0 = cursor + col as f32 * scale;
                                let gy0 = y + row as f32 * scale;
                                fill_rect_f(
                                    canvas,
                                    gx0 as f64,
                                    gy0 as f64,
                                    (gx0 + scale).ceil() as f64 - 1.0,
                                    (gy0 + scale).ceil() as f64 - 1.0,
                                    color,
                                );
                            }
                        }
                    }
                    cursor += 6.0 * scale;
                }
            }
        }
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    let c = ch.to_ascii_uppercase();
    match c {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'D' => [
            0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        ' ' => [0, 0, 0, 0, 0, 0, 0],
        '.' => [0, 0, 0, 0, 0, 0b00100, 0b00100],
        ',' => [0, 0, 0, 0, 0b00100, 0b00100, 0b01000],
        ':' => [0, 0b00100, 0b00100, 0, 0b00100, 0b00100, 0],
        ';' => [0, 0b00100, 0b00100, 0, 0b00100, 0b00100, 0b01000],
        '=' => [0, 0, 0b11111, 0, 0b11111, 0, 0],
        '+' => [0, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0],
        '-' => [0, 0, 0, 0b11111, 0, 0, 0],
        '_' => [0, 0, 0, 0, 0, 0, 0b11111],
        '/' => [
            0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000,
        ],
        '\\' => [
            0b10000, 0b01000, 0b01000, 0b00100, 0b00010, 0b00010, 0b00001,
        ],
        '(' => [
            0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010,
        ],
        ')' => [
            0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000,
        ],
        '[' => [
            0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110,
        ],
        ']' => [
            0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110,
        ],
        '#' => [
            0b01010, 0b11111, 0b01010, 0b01010, 0b11111, 0b01010, 0b01010,
        ],
        '%' => [
            0b11001, 0b11010, 0b00100, 0b01000, 0b10110, 0b00110, 0b00000,
        ],
        '?' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b00000, 0b00100,
        ],
        '!' => [
            0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100,
        ],
        '|' => [
            0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        '<' => [
            0b00010, 0b00100, 0b01000, 0b10000, 0b01000, 0b00100, 0b00010,
        ],
        '>' => [
            0b01000, 0b00100, 0b00010, 0b00001, 0b00010, 0b00100, 0b01000,
        ],
        '*' => [
            0b00000, 0b10101, 0b01110, 0b11111, 0b01110, 0b10101, 0b00000,
        ],
        _ => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b00000, 0b00100,
        ],
    }
}

// ---------------------------------------------------------------------------
// Shared render helpers
// ---------------------------------------------------------------------------

fn round3(v: f64) -> f64 {
    crate::json_util::round_n(v, 3)
}

fn auto_grid_step(width: f64, height: f64) -> f64 {
    let span = width.max(height);
    if span <= 220.0 {
        25.0
    } else if span <= 520.0 {
        50.0
    } else if span <= 1300.0 {
        100.0
    } else {
        200.0
    }
}

fn default_output_path(
    output: Option<&Path>,
    prefix: &str,
    stem: &str,
) -> Result<PathBuf, String> {
    let path = match output {
        Some(p) => p.to_path_buf(),
        None => {
            let stamp = chrono::Local::now()
                .format("%Y%m%d-%H%M%S-%6f")
                .to_string();
            let name = if stem.is_empty() {
                format!("{prefix}_{stamp}.png")
            } else {
                format!("{prefix}_{stem}_{stamp}.png")
            };
            preview_dir()?.join(name)
        }
    };
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create output dir: {e}"))?;
        }
    }
    Ok(path)
}

fn save_rgb_png(img: &RgbImage, path: &Path) -> Result<(), String> {
    let dynimg = DynamicImage::ImageRgb8(img.clone());
    let mut bytes = Vec::new();
    dynimg
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .map_err(|e| format!("failed to encode png: {e}"))?;
    fs::write(path, bytes).map_err(|e| format!("failed to write {}: {e}", path.display()))
}

fn load_rgb(path: &Path) -> Result<RgbImage, String> {
    let img = image::open(path)
        .map_err(|e| format!("failed to open image {}: {e}", path.display()))?;
    Ok(img.to_rgb8())
}

fn crop_resize_gray_to_rgb(
    display: &Array2<u8>,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    out_w: u32,
    out_h: u32,
) -> RgbImage {
    let cw = x1.saturating_sub(x0).max(1);
    let ch = y1.saturating_sub(y0).max(1);
    let mut crop = GrayImage::new(cw, ch);
    let (dh, dw) = display.dim();
    for y in 0..ch {
        let sy = (y0 + y) as usize;
        for x in 0..cw {
            let sx = (x0 + x) as usize;
            let v = if sy < dh && sx < dw { display[[sy, sx]] } else { 0 };
            crop.put_pixel(x, y, Luma([v]));
        }
    }
    let resized = if cw != out_w || ch != out_h {
        image::imageops::resize(&crop, out_w, out_h, image::imageops::FilterType::Lanczos3)
    } else {
        crop
    };
    let mut rgb = RgbImage::new(out_w, out_h);
    for (x, y, p) in resized.enumerate_pixels() {
        rgb.put_pixel(x, y, Rgb([p[0], p[0], p[0]]));
    }
    rgb
}

fn validate_and_clamp_bbox(
    bbox: [f64; 4],
    width: u32,
    height: u32,
    name: &str,
) -> Result<[f64; 4], String> {
    if !bbox.iter().all(|v| v.is_finite()) {
        return Err(format!(
            "{name} must contain four finite numbers [x0,y0,x1,y1]"
        ));
    }
    let fw = width as f64;
    let fh = height as f64;
    let x0 = bbox[0].clamp(0.0, fw).round_ties_even();
    let x1 = bbox[2].clamp(0.0, fw).round_ties_even();
    let y0 = bbox[1].clamp(0.0, fh).round_ties_even();
    let y1 = bbox[3].clamp(0.0, fh).round_ties_even();
    if x1 <= x0 || y1 <= y0 {
        return Err(format!(
            "{name} is empty after clamping to image bounds"
        ));
    }
    Ok([x0, y0, x1, y1])
}

// ---------------------------------------------------------------------------
// render_annotation_png
// ---------------------------------------------------------------------------

/// Convenience wrapper matching the Python positional signature (defaults for
/// title/notes/markers/temporal/denoise/...).
pub fn render_annotation_png(
    image_path: &Path,
    overlays: &[OverlayShape],
    grid: bool,
    crop_bbox: Option<[f64; 4]>,
    zoom: Option<f64>,
    output_path: Option<&Path>,
) -> Result<Value, String> {
    let opts = AnnotationRenderOptions {
        grid,
        crop_bbox,
        zoom,
        output_path: output_path.map(|p| p.to_path_buf()),
        ..Default::default()
    };
    render_annotation_png_with_options(image_path, overlays, &opts)
}

pub fn render_annotation_png_with_options(
    image_path: &Path,
    overlays: &[OverlayShape],
    options: &AnnotationRenderOptions,
) -> Result<Value, String> {
    let gray = source_gray(
        image_path,
        options.temporal_paths.as_deref(),
        options.temporal_index,
        options.temporal_window,
    )?;
    let (height, width) = gray.dim();
    let (display, was_inverted) = normalize_display(
        &gray,
        options.invert,
        options.enhance,
        options.denoise,
    );

    let max_size = options.max_size.clamp(32, 4096);
    let (x0, y0, x1, y1) = if let Some(cb) = options.crop_bbox {
        let b = validate_and_clamp_bbox(cb, width as u32, height as u32, "crop_bbox")?;
        (b[0], b[1], b[2], b[3])
    } else {
        (0.0, 0.0, width as f64, height as f64)
    };
    let view_w = x1 - x0;
    let view_h = y1 - y0;

    let scale = if let Some(z) = options.zoom {
        if !z.is_finite() {
            return Err("zoom must be finite".to_string());
        }
        z.max(0.05)
    } else {
        let raw: f64 = if options.crop_bbox.is_none() { 1.0 } else { 3.0 };
        raw.min(max_size as f64 / view_w.max(view_h).max(1.0))
    };
    let scale_cap = max_size as f64 / view_w.max(view_h).max(1.0);
    let scale = scale.min(scale_cap).max(0.01);

    let out_w = ((view_w * scale).round_ties_even() as i64)
        .clamp(1, max_size as i64) as u32;
    let out_h = ((view_h * scale).round_ties_even() as i64)
        .clamp(1, max_size as i64) as u32;

    let rgb = crop_resize_gray_to_rgb(
        &display,
        x0 as u32,
        y0 as u32,
        x1 as u32,
        y1 as u32,
        out_w,
        out_h,
    );
    let mut canvas = DrawCanvas::from_rgb(rgb);

    let lib = FontLibrary::load();
    let font_tick = lib.font(11.0);
    let font_label = lib.font(13.0);

    let mut step: Option<f64> = None;
    if options.grid {
        let step_val = match options.grid_step {
            Some(s) if s != 0.0 && s.is_finite() => s,
            _ => auto_grid_step(view_w, view_h),
        };
        step = Some(step_val);
        let grid_color = Rgba([56, 189, 248, 80]);
        let grid_font = &font_tick;
        let label_every = ((36.0 / (step_val * scale).max(1e-6)).ceil() as i64).max(1);
        let mut gx = (x0 / step_val).ceil() * step_val;
        let mut tick_index: i64 = 0;
        while gx <= x1 + 1e-6 {
            let cx = (gx - x0) * scale;
            draw_line_f(
                &mut canvas,
                [cx, 0.0],
                [cx, out_h as f64],
                grid_color,
                1.0,
            );
            if tick_index % label_every == 0 {
                let label = format!("{gx:.0}");
                let (tw, th) = grid_font.measure(&label);
                let (tw, th) = (tw as f64, th as f64);
                if cx >= 0.0 && cx <= out_w as f64 - tw - 4.0 {
                    fill_rect_f(
                        &mut canvas,
                        cx + 1.0,
                        1.0,
                        cx + tw + 5.0,
                        th + 5.0,
                        Rgba([8, 12, 18, 180]),
                    );
                    grid_font.draw(
                        &mut canvas,
                        (cx + 3.0) as f32,
                        2.0,
                        &label,
                        Rgba([186, 230, 253, 255]),
                    );
                }
            }
            gx += step_val;
            tick_index += 1;
        }
        let mut gy = (y0 / step_val).ceil() * step_val;
        tick_index = 0;
        while gy <= y1 + 1e-6 {
            let cy = (gy - y0) * scale;
            draw_line_f(
                &mut canvas,
                [0.0, cy],
                [out_w as f64, cy],
                grid_color,
                1.0,
            );
            if tick_index % label_every == 0 {
                let label = format!("{gy:.0}");
                let (tw, th) = grid_font.measure(&label);
                let (tw, th) = (tw as f64, th as f64);
                if cy >= 0.0 && cy <= out_h as f64 - th - 4.0 {
                    fill_rect_f(
                        &mut canvas,
                        1.0,
                        cy + 1.0,
                        tw + 5.0,
                        cy + th + 5.0,
                        Rgba([8, 12, 18, 180]),
                    );
                    grid_font.draw(
                        &mut canvas,
                        3.0,
                        (cy + 2.0) as f32,
                        &label,
                        Rgba([186, 230, 253, 255]),
                    );
                }
            }
            gy += step_val;
            tick_index += 1;
        }
    }

    let to_canvas = |p: &[f64; 2]| -> [f64; 2] {
        [
            (p[0] - x0) * scale,
            (p[1] - y0) * scale,
        ]
    };

    let mut overlay_summaries: Vec<Value> = Vec::new();
    for item in overlays {
        if item.contour.len() < 2 {
            continue;
        }
        let color = rgba_of(&item.color, 255);
        let pts: Vec<[f64; 2]> = item.contour.iter().map(&to_canvas).collect();
        let line_width = (item.width.round_ties_even() as i64).max(1) as f64;
        if item.dashed {
            for index in 0..pts.len() {
                draw_dashed_line(
                    &mut canvas,
                    pts[index],
                    pts[(index + 1) % pts.len()],
                    color,
                    line_width,
                    6.0,
                );
            }
        } else {
            draw_polyline(&mut canvas, &pts, true, color, line_width);
        }
        let c = to_canvas(&item.centroid);
        let r = 7.0;
        draw_line_f(
            &mut canvas,
            [c[0] - r, c[1]],
            [c[0] + r, c[1]],
            color,
            2.0,
        );
        draw_line_f(
            &mut canvas,
            [c[0], c[1] - r],
            [c[0], c[1] + r],
            color,
            2.0,
        );
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for p in &item.contour {
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
        let span = (max_x - min_x).max(max_y - min_y);
        let arrow_len = 18.0f64.max(span * 0.35) * scale;
        if item.draw_arrow {
            let directed = geometry::directed_angle_deg(item.angle_deg, item.sign);
            draw_arrow(
                &mut canvas,
                c,
                directed,
                arrow_len,
                color,
                2.0,
            );
        }
        if let Some(ep_src) = item.endplate_points.as_ref() {
            if !ep_src.is_empty() {
                let ep: Vec<[f64; 2]> = ep_src.iter().map(&to_canvas).collect();
                if ep.len() >= 2 {
                    draw_polyline(
                        &mut canvas,
                        &ep,
                        false,
                        Rgba([251, 146, 60, 255]),
                        (line_width + 1.0).max(3.0),
                    );
                    for (tag, point) in [("A", ep[0]), ("B", ep[ep.len() - 1])] {
                        draw_circle_filled(
                            &mut canvas,
                            point,
                            5.0,
                            Rgba([251, 146, 60, 255]),
                        );
                        draw_circle_outline(
                            &mut canvas,
                            point,
                            5.0,
                            Rgba([11, 15, 20, 255]),
                            1.0,
                        );
                        font_tick.draw(
                            &mut canvas,
                            (point[0] + 6.0) as f32,
                            (point[1] - 14.0) as f32,
                            tag,
                            Rgba([253, 186, 116, 255]),
                        );
                    }
                }
            }
        }

        let mut label = item.label.clone();
        if !item.detail.is_empty() {
            label = format!("{}  {}", label, item.detail);
        }
        if !label.is_empty() {
            let tx = pts[0][0].clamp(2.0, (out_w as f64 - 4.0).max(2.0));
            let ty = (min_y_canvas(&pts) - 20.0)
                .clamp(2.0, (out_h as f64 - 18.0).max(2.0));
            let (tw, th) = font_label.measure(&label);
            fill_rect_f(
                &mut canvas,
                tx - 3.0,
                ty - 2.0,
                tx + tw as f64 + 3.0,
                ty + th as f64 + 2.0,
                Rgba([8, 12, 18, 190]),
            );
            font_label.draw(
                &mut canvas,
                tx as f32,
                ty as f32,
                &label,
                color,
            );
        }
        let endplate_json = item
            .endplate_points
            .as_ref()
            .filter(|v| !v.is_empty())
            .map(|v| {
                v.iter()
                    .map(|p| json!([p[0], p[1]]))
                    .collect::<Vec<Value>>()
            });
        overlay_summaries.push(json!({
            "label": item.label,
            "detail": item.detail,
            "color": item.color,
            "centroid": [item.centroid[0], item.centroid[1]],
            "angle_deg": item.angle_deg,
            "sign": item.sign,
            "review_state": item.review_state,
            "source": item.source,
            "template_version": item.template_version,
            "endplate_points": match endplate_json { Some(v) => Value::Array(v), None => Value::Null },
        }));
    }

    let mut marker_summaries: Vec<Value> = Vec::new();
    for (index, marker) in options.markers.iter().enumerate() {
        let mx = marker.x;
        let my = marker.y;
        if !mx.is_finite() || !my.is_finite() {
            continue;
        }
        let label = if marker.label.is_empty() {
            format!("P{}", index + 1)
        } else {
            marker.label.clone()
        };
        let color_str = if marker.color.is_empty() {
            "#facc15"
        } else {
            marker.color.as_str()
        };
        let color = rgba_of(color_str, 255);
        let pp = to_canvas(&[mx, my]);
        let mr = 7.0f64.max(9.0 * scale.max(0.5));
        draw_circle_outline(&mut canvas, pp, mr, color, 2.0);
        draw_line_f(
            &mut canvas,
            [pp[0] - mr * 1.4, pp[1]],
            [pp[0] + mr * 1.4, pp[1]],
            color,
            2.0,
        );
        draw_line_f(
            &mut canvas,
            [pp[0], pp[1] - mr * 1.4],
            [pp[0], pp[1] + mr * 1.4],
            color,
            2.0,
        );
        let tx = pp[0] + mr + 2.0;
        let ty = pp[1] - mr - 14.0;
        let (tw, th) = font_label.measure(&label);
        fill_rect_f(
            &mut canvas,
            tx - 3.0,
            ty - 2.0,
            tx + tw as f64 + 3.0,
            ty + th as f64 + 2.0,
            Rgba([8, 12, 18, 205]),
        );
        font_label.draw(&mut canvas, tx as f32, ty as f32, &label, color);
        marker_summaries.push(json!({
            "label": label,
            "x": mx,
            "y": my,
        }));
    }

    let note_lines: Vec<String> = options
        .notes
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect();
    let mut y_cursor = 6.0f64;
    if !options.title.is_empty() {
        let (tw, th) = font_label.measure(&options.title);
        fill_rect_f(
            &mut canvas,
            8.0 - 4.0,
            y_cursor - 2.0,
            8.0 + tw as f64 + 4.0,
            y_cursor + th as f64 + 2.0,
            Rgba([8, 12, 18, 190]),
        );
        font_label.draw(
            &mut canvas,
            8.0,
            y_cursor as f32,
            &options.title,
            Rgba([248, 250, 252, 255]),
        );
        y_cursor += th as f64 + 8.0;
    }
    for line in &note_lines {
        let (tw, th) = font_tick.measure(line);
        fill_rect_f(
            &mut canvas,
            8.0 - 3.0,
            y_cursor - 1.0,
            8.0 + tw as f64 + 3.0,
            y_cursor + th as f64 + 1.0,
            Rgba([8, 12, 18, 180]),
        );
        font_tick.draw(
            &mut canvas,
            8.0,
            y_cursor as f32,
            line,
            Rgba([253, 224, 71, 255]),
        );
        y_cursor += th as f64 + 6.0;
    }

    let stem = image_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("image");
    let path = default_output_path(options.output_path.as_deref(), "frame", stem)?;
    let rgb_out = canvas.into_rgb();
    save_rgb_png(&rgb_out, &path)?;

    Ok(json!({
        "path": path.to_string_lossy(),
        "image_size": [width, height],
        "view_bbox": [x0, y0, x1, y1],
        "render_size": [out_w, out_h],
        "scale": scale,
        "grid_step": step,
        "inverted": was_inverted,
        "overlays": overlay_summaries,
        "notes": note_lines,
        "markers": marker_summaries,
    }))
}

fn min_y_canvas(pts: &[[f64; 2]]) -> f64 {
    pts.iter()
        .map(|p| p[1])
        .fold(f64::INFINITY, f64::min)
}

// ---------------------------------------------------------------------------
// render_template_png
// ---------------------------------------------------------------------------

pub fn render_template_png(
    contour: &[[f64; 2]],
    centroid: [f64; 2],
    angle_deg: f64,
    sign: i32,
    output_path: Option<&Path>,
    label: &str,
    detail: &str,
    size: u32,
) -> Result<Value, String> {
    if contour.len() < 3 {
        return Err("template contour needs at least 3 points".to_string());
    }
    let mut low = [f64::INFINITY, f64::INFINITY];
    let mut high = [f64::NEG_INFINITY, f64::NEG_INFINITY];
    for p in contour {
        low[0] = low[0].min(p[0]);
        low[1] = low[1].min(p[1]);
        high[0] = high[0].max(p[0]);
        high[1] = high[1].max(p[1]);
    }
    let span = [
        (high[0] - low[0]).max(1.0),
        (high[1] - low[1]).max(1.0),
    ];
    let margin = span[0].max(span[1]) * 0.18 + 12.0;
    let world_w = span[0] + 2.0 * margin;
    let world_h = span[1] + 2.0 * margin;
    let usable = (size as f64 - 20.0).max(1.0);
    let scale = (usable / world_w).min(usable / world_h);
    let out_w = ((world_w * scale).round_ties_even() as i64).max(1) as u32;
    let out_h = ((world_h * scale).round_ties_even() as i64).max(1) as u32;
    let mut canvas = DrawCanvas::new(out_w, out_h, Rgba([11, 17, 24, 255]));

    let to_canvas = |p: &[f64; 2]| -> [f64; 2] {
        [
            (p[0] - low[0] + margin) * scale,
            (p[1] - low[1] + margin) * scale,
        ]
    };
    let mapped: Vec<[f64; 2]> = contour.iter().map(&to_canvas).collect();
    fill_polygon(
        &mut canvas,
        &mapped,
        Rgba([56, 189, 248, 36]),
    );
    draw_polyline(
        &mut canvas,
        &mapped,
        true,
        Rgba([56, 189, 248, 255]),
        2.0,
    );
    let c = to_canvas(&centroid);
    draw_line_f(
        &mut canvas,
        [c[0] - 8.0, c[1]],
        [c[0] + 8.0, c[1]],
        Rgba([248, 250, 252, 255]),
        2.0,
    );
    draw_line_f(
        &mut canvas,
        [c[0], c[1] - 8.0],
        [c[0], c[1] + 8.0],
        Rgba([248, 250, 252, 255]),
        2.0,
    );
    let directed = geometry::directed_angle_deg(angle_deg, sign);
    let arrow_len = out_w.max(out_h) as f64 * 0.28;
    draw_arrow(
        &mut canvas,
        c,
        directed,
        arrow_len,
        Rgba([251, 191, 36, 255]),
        2.0,
    );
    let lib = FontLibrary::load();
    let font = lib.font(13.0);
    let mut text = if label.is_empty() {
        "template".to_string()
    } else {
        label.to_string()
    };
    if !detail.is_empty() {
        text = format!("{text}  {detail}");
    }
    let (tw, th) = font.measure(&text);
    fill_rect_f(
        &mut canvas,
        10.0 - 4.0,
        8.0 - 2.0,
        10.0 + tw as f64 + 4.0,
        8.0 + th as f64 + 2.0,
        Rgba([8, 12, 18, 190]),
    );
    font.draw(
        &mut canvas,
        10.0,
        8.0,
        &text,
        Rgba([226, 232, 240, 255]),
    );
    let path = default_output_path(output_path, "template", "")?;
    let rgb = canvas.into_rgb();
    save_rgb_png(&rgb, &path)?;
    Ok(json!({
        "path": path.to_string_lossy(),
        "render_size": [out_w, out_h],
        "scale": scale,
        "centroid": [centroid[0], centroid[1]],
        "angle_deg": angle_deg,
        "sign": sign,
    }))
}

// ---------------------------------------------------------------------------
// render_vertebra_workspace
// ---------------------------------------------------------------------------

fn wrap_text_lines(font: &Font, lines: &[String], max_width: f64) -> Vec<String> {
    let mut wrapped = Vec::new();
    for raw in lines {
        if raw.is_empty() {
            continue;
        }
        if font.width(raw) as f64 <= max_width {
            wrapped.push(raw.clone());
            continue;
        }
        let mut current = String::new();
        for ch in raw.chars() {
            let mut trial = current.clone();
            trial.push(ch);
            if !current.is_empty() && font.width(&trial) as f64 > max_width {
                wrapped.push(current);
                current = ch.to_string();
            } else {
                current = trial;
            }
        }
        if !current.is_empty() {
            wrapped.push(current);
        }
    }
    wrapped
}

pub fn render_vertebra_workspace(
    image_path: &Path,
    overlays: &[OverlayShape],
    options: &WorkspaceOptions,
) -> Result<Value, String> {
    let max_size = options.max_size.clamp(64, 4096);
    if let Some(step) = options.grid_step {
        if !step.is_finite() || step <= 0.0 {
            return Err("grid_step must be a positive finite number".to_string());
        }
    }
    if let Some(z) = options.zoom {
        if !z.is_finite() || z <= 0.0 {
            return Err("zoom must be a positive finite number".to_string());
        }
    }
    let pad: u32 = 12;
    let gap: u32 = 12;
    let sidebar_w = ((max_size as f64 * 0.27) as u32).clamp(170, 330);
    let main_budget = 80u32.max(
        max_size
            .saturating_sub(sidebar_w + 2 * pad + gap),
    );
    let tpl_size = (sidebar_w.saturating_sub(2 * pad)).clamp(64, 300);

    let temp = tempfile::Builder::new()
        .prefix("lumbarlabel_ws_")
        .tempdir()
        .map_err(|e| format!("failed to create temp dir: {e}"))?;
    let temp_path = temp.path();
    let main_output = temp_path.join("main.png");
    let tpl_output = temp_path.join("template.png");

    let ann_opts = AnnotationRenderOptions {
        grid: options.grid,
        grid_step: options.grid_step,
        crop_bbox: options.crop_bbox,
        zoom: options.zoom,
        max_size: main_budget,
        enhance: options.enhance,
        denoise: options.denoise,
        invert: options.invert,
        output_path: Some(main_output.clone()),
        title: String::new(),
        notes: Vec::new(),
        markers: Vec::new(),
        temporal_paths: options.temporal_paths.clone(),
        temporal_index: options.temporal_index,
        temporal_window: options.temporal_window,
    };
    let main_meta = render_annotation_png_with_options(image_path, overlays, &ann_opts)?;
    render_template_png(
        &options.template_contour,
        options.template_centroid,
        options.template_angle_deg,
        options.template_sign,
        Some(&tpl_output),
        &options.template_label,
        &options.template_detail,
        tpl_size,
    )?;
    let main_img = load_rgb(&main_output)?;
    let tpl_img = load_rgb(&tpl_output)?;
    drop(temp);

    let lib = FontLibrary::load();
    let header_font = lib.font(14.0);
    let max_header_w = ((max_size as i64 - 2 * pad as i64).max(120)) as f64;
    let wrapped = wrap_text_lines(&header_font, &options.header_lines, max_header_w);
    let line_h = 19u32;
    let header_h = if wrapped.is_empty() {
        0
    } else {
        wrapped.len() as u32 * line_h + 8
    };
    let body_h = main_img.height().max(tpl_img.height());
    let canvas_w = pad * 2 + sidebar_w + gap + main_img.width();
    let canvas_h = pad * 2 + header_h + body_h;
    let mut canvas = DrawCanvas::new(
        canvas_w.max(1),
        canvas_h.max(1),
        Rgba([11, 17, 24, 255]),
    );

    let mut y_cursor = pad as f64;
    for (index, line) in wrapped.iter().enumerate() {
        let color = if index == 0 {
            Rgba([248, 250, 252, 255])
        } else {
            Rgba([203, 213, 225, 255])
        };
        header_font.draw(
            &mut canvas,
            pad as f32,
            y_cursor as f32,
            line,
            color,
        );
        y_cursor += line_h as f64;
    }
    let body_top = pad + header_h;
    let tpl_x = pad
        + if sidebar_w > tpl_img.width() {
            (sidebar_w - tpl_img.width()) / 2
        } else {
            0
        };
    let tpl_y = body_top
        + if body_h > tpl_img.height() {
            (body_h - tpl_img.height()) / 2
        } else {
            0
        };
    let main_x = pad + sidebar_w + gap;
    let main_y = body_top
        + if body_h > main_img.height() {
            (body_h - main_img.height()) / 2
        } else {
            0
        };
    let border = Rgba([51, 65, 85, 255]);
    draw_hollow_rect_f(
        &mut canvas,
        pad as f64,
        body_top as f64,
        (pad + sidebar_w) as f64,
        (body_top + body_h) as f64,
        border,
        1.0,
    );
    draw_hollow_rect_f(
        &mut canvas,
        (main_x as i64 - 1) as f64,
        body_top as f64,
        (main_x + main_img.width()) as f64,
        (body_top + main_img.height() + 1) as f64,
        border,
        1.0,
    );
    paste_rgb(&mut canvas, &tpl_img, tpl_x as i32, tpl_y as i32);
    paste_rgb(&mut canvas, &main_img, main_x as i32, main_y as i32);

    let mut rgb = canvas.into_rgb();
    if rgb.width().max(rgb.height()) > max_size {
        let scale = max_size as f64 / rgb.width().max(rgb.height()) as f64;
        let nw = ((rgb.width() as f64 * scale).round_ties_even() as u32).max(1);
        let nh = ((rgb.height() as f64 * scale).round_ties_even() as u32).max(1);
        rgb = image::imageops::resize(
            &rgb,
            nw,
            nh,
            image::imageops::FilterType::Lanczos3,
        );
    }
    let stem = image_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("image");
    let path = default_output_path(
        options.output_path.as_deref(),
        "vertebra",
        stem,
    )?;
    save_rgb_png(&rgb, &path)?;
    Ok(json!({
        "path": path.to_string_lossy(),
        "render_size": [rgb.width(), rgb.height()],
        "main_render_size": [main_img.width(), main_img.height()],
        "template_render_size": [tpl_img.width(), tpl_img.height()],
        "view_bbox": main_meta["view_bbox"].clone(),
        "scale": main_meta["scale"].clone(),
        "grid_step": main_meta["grid_step"].clone(),
        "inverted": main_meta["inverted"].clone(),
        "overlays": main_meta["overlays"].clone(),
        "header_lines": wrapped,
    }))
}

// ---------------------------------------------------------------------------
// render_grid_png
// ---------------------------------------------------------------------------

pub fn render_grid_png(
    image_path: &Path,
    options: &GridRenderOptions,
) -> Result<Value, String> {
    if options.rows < 1 || options.rows > 12 || options.cols < 1 || options.cols > 12 {
        return Err("rows and cols must be between 1 and 12".to_string());
    }
    let rows_i = options.rows;
    let cols_i = options.cols;
    let gray = source_gray(
        image_path,
        options.temporal_paths.as_deref(),
        options.temporal_index,
        options.temporal_window,
    )?;
    let (height, width) = gray.dim();
    let (x0, y0, x1, y1) = if let Some(bb) = options.bbox {
        let b = validate_and_clamp_bbox(bb, width as u32, height as u32, "bbox")?;
        (b[0], b[1], b[2], b[3])
    } else {
        (0.0, 0.0, width as f64, height as f64)
    };
    let view_w = x1 - x0;
    let view_h = y1 - y0;
    let max_size = options.max_size.clamp(64, 2048);
    let mut scale = 6.0f64.min(max_size as f64 / view_w.max(view_h).max(1.0));
    scale = scale
        .min(max_size as f64 / view_w.max(view_h).max(1.0))
        .max(0.01);
    let out_w = ((view_w * scale).round_ties_even() as i64)
        .clamp(1, max_size as i64) as u32;
    let out_h = ((view_h * scale).round_ties_even() as i64)
        .clamp(1, max_size as i64) as u32;
    let (display, was_inverted) = normalize_display(
        &gray,
        options.invert,
        options.enhance,
        options.denoise,
    );
    let rgb = crop_resize_gray_to_rgb(
        &display,
        x0 as u32,
        y0 as u32,
        x1 as u32,
        y1 as u32,
        out_w,
        out_h,
    );
    let mut canvas = DrawCanvas::from_rgb(rgb);

    let line_color = Rgba([56, 189, 248, 120]);
    for col in 0..=cols_i {
        let x = x0 + view_w * col as f64 / cols_i as f64;
        let px = (x - x0) * scale;
        let width_px = if col == 0 || col == cols_i { 2.0 } else { 1.0 };
        draw_line_f(
            &mut canvas,
            [px.max(0.0), 0.0],
            [px.min(out_w as f64), out_h as f64],
            line_color,
            width_px,
        );
    }
    for row in 0..=rows_i {
        let y = y0 + view_h * row as f64 / rows_i as f64;
        let py = (y - y0) * scale;
        let width_px = if row == 0 || row == rows_i { 2.0 } else { 1.0 };
        draw_line_f(
            &mut canvas,
            [0.0, py.max(0.0)],
            [out_w as f64, py.min(out_h as f64)],
            line_color,
            width_px,
        );
    }

    let lib = FontLibrary::load();
    let cell_font_size =
        (16.0 * scale.max(1.0)).round_ties_even().clamp(14.0, 24.0);
    let font_cell = lib.font(cell_font_size);
    let font_tick = lib.font(11.0);

    let mut cells: Vec<Value> = Vec::new();
    for row in 0..rows_i {
        for col in 0..cols_i {
            let cell_id = format!("{}{}", (b'A' + row as u8) as char, col + 1);
            let cell_bbox = [
                round3(x0 + view_w * col as f64 / cols_i as f64),
                round3(y0 + view_h * row as f64 / rows_i as f64),
                round3(x0 + view_w * (col + 1) as f64 / cols_i as f64),
                round3(y0 + view_h * (row + 1) as f64 / rows_i as f64),
            ];
            let cx = (cell_bbox[0] + cell_bbox[2]) / 2.0 - x0;
            let cy = (cell_bbox[1] + cell_bbox[3]) / 2.0 - y0;
            let px = cx * scale;
            let py = cy * scale;
            let (tw, th) = font_cell.measure(&cell_id);
            fill_rect_f(
                &mut canvas,
                px - tw as f64 / 2.0 - 4.0,
                py - th as f64 / 2.0 - 3.0,
                px + tw as f64 / 2.0 + 4.0,
                py + th as f64 / 2.0 + 3.0,
                Rgba([8, 12, 18, 190]),
            );
            draw_hollow_rect_f(
                &mut canvas,
                px - tw as f64 / 2.0 - 4.0,
                py - th as f64 / 2.0 - 3.0,
                px + tw as f64 / 2.0 + 4.0,
                py + th as f64 / 2.0 + 3.0,
                Rgba([56, 189, 248, 180]),
                1.0,
            );
            font_cell.draw(
                &mut canvas,
                (px - tw as f64 / 2.0) as f32,
                (py - th as f64 / 2.0 - 1.0) as f32,
                &cell_id,
                Rgba([248, 250, 252, 255]),
            );
            cells.push(json!({
                "id": cell_id,
                "row": row,
                "col": col,
                "bbox": cell_bbox,
                "center": [
                    round3((cell_bbox[0] + cell_bbox[2]) / 2.0),
                    round3((cell_bbox[1] + cell_bbox[3]) / 2.0),
                ],
            }));
        }
    }
    for col in 0..=cols_i {
        let x = x0 + view_w * col as f64 / cols_i as f64;
        let label = format!("{x:.0}");
        let (tw, th) = font_tick.measure(&label);
        let px = (x - x0) * scale;
        if px >= 0.0 && px <= out_w as f64 - tw as f64 - 3.0 {
            fill_rect_f(
                &mut canvas,
                px + 1.0,
                out_h as f64 - th as f64 - 5.0,
                px + tw as f64 + 4.0,
                out_h as f64 - 1.0,
                Rgba([8, 12, 18, 170]),
            );
            font_tick.draw(
                &mut canvas,
                (px + 2.0) as f32,
                (out_h as f64 - th as f64 - 4.0) as f32,
                &label,
                Rgba([186, 230, 253, 255]),
            );
        }
    }
    for row in 0..=rows_i {
        let y = y0 + view_h * row as f64 / rows_i as f64;
        let label = format!("{y:.0}");
        let (tw, th) = font_tick.measure(&label);
        let py = (y - y0) * scale;
        if py >= 0.0 && py <= out_h as f64 - th as f64 - 3.0 {
            fill_rect_f(
                &mut canvas,
                1.0,
                py + 1.0,
                tw as f64 + 5.0,
                py + th as f64 + 4.0,
                Rgba([8, 12, 18, 170]),
            );
            font_tick.draw(
                &mut canvas,
                3.0,
                (py + 2.0) as f32,
                &label,
                Rgba([186, 230, 253, 255]),
            );
        }
    }
    if !options.title.is_empty() {
        let (tw, th) = font_tick.measure(&options.title);
        fill_rect_f(
            &mut canvas,
            8.0 - 3.0,
            6.0 - 2.0,
            8.0 + tw as f64 + 3.0,
            6.0 + th as f64 + 2.0,
            Rgba([8, 12, 18, 190]),
        );
        font_tick.draw(
            &mut canvas,
            8.0,
            6.0,
            &options.title,
            Rgba([248, 250, 252, 255]),
        );
    }
    let stem = image_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("image");
    let path = default_output_path(options.output_path.as_deref(), "grid", stem)?;
    let rgb_out = canvas.into_rgb();
    save_rgb_png(&rgb_out, &path)?;
    Ok(json!({
        "path": path.to_string_lossy(),
        "image_size": [width, height],
        "view_bbox": [x0, y0, x1, y1],
        "render_size": [out_w, out_h],
        "scale": scale,
        "rows": rows_i,
        "cols": cols_i,
        "cells": cells,
        "inverted": was_inverted,
    }))
}

// ---------------------------------------------------------------------------
// render_contact_sheet
// ---------------------------------------------------------------------------

pub fn render_contact_sheet(
    cards: &[(PathBuf, String)],
    options: &ContactSheetOptions,
) -> Result<Value, String> {
    if cards.is_empty() {
        return Err("cards must not be empty".to_string());
    }
    let cols = (options.columns as usize).max(1).min(cards.len());
    let rows = (cards.len() + cols - 1) / cols;
    let tile_size = options.tile_size;
    let mut tiles: Vec<(RgbImage, String)> = Vec::new();
    for (path, label) in cards {
        let image = load_rgb(path)?;
        let scale = (tile_size as f64 / image.width().max(1) as f64)
            .min(tile_size as f64 / image.height().max(1) as f64);
        let nw = ((image.width() as f64 * scale).round_ties_even() as u32).max(1);
        let nh = ((image.height() as f64 * scale).round_ties_even() as u32).max(1);
        let resized = if nw != image.width() || nh != image.height() {
            image::imageops::resize(
                &image,
                nw,
                nh,
                image::imageops::FilterType::Lanczos3,
            )
        } else {
            image
        };
        tiles.push((resized, label.clone()));
    }
    let cell_w = tile_size + 12;
    let label_h = 20u32;
    let cell_h = tile_size + label_h + 16;
    let header_h = if options.title.is_empty() { 0 } else { 26 };
    let canvas_w = cols as u32 * cell_w + 8;
    let canvas_h = rows as u32 * cell_h + 8 + header_h;
    let mut canvas = DrawCanvas::new(
        canvas_w.max(1),
        canvas_h.max(1),
        Rgba([11, 17, 24, 255]),
    );
    let lib = FontLibrary::load();
    let font = lib.font(13.0);
    if !options.title.is_empty() {
        font.draw(
            &mut canvas,
            10.0,
            6.0,
            &options.title,
            Rgba([248, 250, 252, 255]),
        );
    }
    for (index, (image, label)) in tiles.iter().enumerate() {
        let row = index / cols;
        let col = index % cols;
        let x0 = 8 + col as u32 * cell_w;
        let y0 = 8 + header_h + row as u32 * cell_h;
        paste_rgb(&mut canvas, image, x0 as i32, y0 as i32);
        draw_hollow_rect_f(
            &mut canvas,
            x0 as f64 - 1.0,
            y0 as f64 - 1.0,
            (x0 + image.width()) as f64,
            (y0 + image.height()) as f64,
            Rgba([51, 65, 85, 255]),
            1.0,
        );
        font.draw(
            &mut canvas,
            (x0 + 2) as f32,
            (y0 + image.height() + 3) as f32,
            label,
            Rgba([226, 232, 240, 255]),
        );
    }
    let mut rgb = canvas.into_rgb();
    if rgb.width().max(rgb.height()) > options.max_size {
        let factor = options.max_size as f64 / rgb.width().max(rgb.height()) as f64;
        let nw = ((rgb.width() as f64 * factor).round_ties_even() as u32).max(1);
        let nh = ((rgb.height() as f64 * factor).round_ties_even() as u32).max(1);
        rgb = image::imageops::resize(
            &rgb,
            nw,
            nh,
            image::imageops::FilterType::Lanczos3,
        );
    }
    let path = default_output_path(options.output_path.as_deref(), "atlas", "")?;
    save_rgb_png(&rgb, &path)?;
    Ok(json!({
        "path": path.to_string_lossy(),
        "render_size": [rgb.width(), rgb.height()],
        "tiles": tiles.len(),
    }))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use ndarray::s;

    fn save_gray_png(path: &Path, data: &Array2<u8>) {
        let (h, w) = data.dim();
        let raw: Vec<u8> = data.iter().copied().collect();
        let img = GrayImage::from_raw(w as u32, h as u32, raw).unwrap();
        DynamicImage::ImageLuma8(img)
            .save_with_format(path, ImageFormat::Png)
            .unwrap();
    }

    #[test]
    fn should_invert_and_normalize_display_behaviour() {
        let dark = Array2::from_elem((80, 100), 20.0f32);
        let bright = Array2::from_elem((80, 100), 230.0f32);
        assert!(!should_invert(&dark));
        assert!(should_invert(&bright));
        let (out, inverted) = normalize_display(&bright, None, false, false);
        assert!(inverted);
        let mean: f64 = out.iter().map(|&v| v as f64).sum::<f64>() / out.len() as f64;
        assert!(mean < 120.0);
        let (out2, inv2) = normalize_display(&bright, Some(true), true, true);
        assert!(inv2);
        assert_eq!(out2.dim(), (80, 100));
    }

    #[test]
    fn render_annotation_draws_overlay_and_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let image_path = dir.path().join("frame.png");
        let frame = Array2::from_elem((120, 160), 25u8);
        save_gray_png(&image_path, &frame);
        let overlay = OverlayShape {
            label: "L3".to_string(),
            contour: vec![[30.0, 30.0], [80.0, 30.0], [80.0, 90.0], [30.0, 90.0]],
            centroid: [55.0, 60.0],
            angle_deg: 5.0,
            sign: -1,
            color: "#f43f5e".to_string(),
            detail: "lam=0.35".to_string(),
            ..Default::default()
        };
        let out = dir.path().join("render.png");
        let meta = render_annotation_png(
            &image_path,
            &[overlay],
            true,
            Some([0.0, 0.0, 160.0, 120.0]),
            Some(1.0),
            Some(&out),
        )
        .unwrap();
        assert!(out.exists());
        assert_eq!(meta["render_size"], json!([160, 120]));
        assert_eq!(meta["grid_step"], json!(25.0));
        assert_eq!(meta["overlays"][0]["label"], "L3");
        let raw = image::open(&image_path).unwrap().to_rgb8();
        let rendered = image::open(&out).unwrap().to_rgb8();
        assert_eq!(rendered.dimensions(), raw.dimensions());
        let diff: u64 = raw
            .pixels()
            .zip(rendered.pixels())
            .map(|(a, b)| {
                (a[0] as i64 - b[0] as i64).abs()
                    + (a[1] as i64 - b[1] as i64).abs()
                    + (a[2] as i64 - b[2] as i64).abs()
            })
            .sum::<i64>() as u64;
        assert!(diff > 0);
    }

    #[test]
    fn render_template_creates_preview() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("tpl.png");
        let meta = render_template_png(
            &[[0.0, 0.0], [100.0, 0.0], [100.0, 60.0], [0.0, 60.0]],
            [50.0, 30.0],
            12.0,
            -1,
            Some(&out),
            "L2",
            "v1",
            420,
        )
        .unwrap();
        assert!(out.exists());
        assert!(meta["render_size"][0].as_u64().unwrap() > 0);
        assert!(meta["render_size"][1].as_u64().unwrap() > 0);
        let img = image::open(&out).unwrap();
        assert!(img.width() > 0 && img.height() > 0);
    }

    #[test]
    fn temporal_average_reduces_noise_and_is_deterministic() {
        let dir = tempfile::tempdir().unwrap();
        let mut base = Array2::from_elem((64, 64), 100.0f32);
        base.slice_mut(s![20..44, 20..44]).fill(180.0);
        let mut seed: u64 = 7;
        let mut next_noise = || -> f32 {
            let mut acc = 0.0f32;
            for _ in 0..4 {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let u = ((seed >> 33) as f32) / (u32::MAX as f32);
                acc += (u - 0.5) * 50.0;
            }
            acc
        };
        let mut paths = Vec::new();
        for index in 0..5 {
            let noisy = Array2::from_shape_fn((64, 64), |(y, x)| {
                (base[[y, x]] + next_noise()).clamp(0.0, 255.0) as u8
            });
            let path = dir.path().join(format!("f{index}.png"));
            save_gray_png(&path, &noisy);
            paths.push(path);
        }
        let target_gray = load_gray(&paths[2]).unwrap();
        let target_std = {
            let mut sum = 0.0f64;
            for ((y, x), v) in target_gray.indexed_iter() {
                let d = *v as f64 - base[[y, x]] as f64;
                sum += d * d;
            }
            (sum / (64.0 * 64.0)).sqrt()
        };
        let averaged = temporal_average_gray(&paths, 2, 2).unwrap();
        assert_eq!(averaged.dim(), (64, 64));
        let avg_std = {
            let mut sum = 0.0f64;
            for ((y, x), v) in averaged.indexed_iter() {
                let d = *v as f64 - base[[y, x]] as f64;
                sum += d * d;
            }
            (sum / (64.0 * 64.0)).sqrt()
        };
        assert!(
            avg_std < target_std,
            "expected averaging to reduce noise: avg={avg_std} target={target_std}"
        );
        let again = temporal_average_gray(&paths, 2, 2).unwrap();
        let max_diff = averaged
            .iter()
            .zip(again.iter())
            .map(|(a, b)| (*a - *b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_diff < 1e-5);
    }

    #[test]
    fn render_display_png_and_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let image_path = dir.path().join("f.png");
        let frame = Array2::from_elem((120, 160), 200u8);
        save_gray_png(&image_path, &frame);
        let full = render_display_png(
            &image_path,
            None,
            -1,
            0,
            Some(false),
            true,
            false,
            None,
        )
        .unwrap();
        let bytes = image::load_from_memory(&full).unwrap();
        assert_eq!((bytes.width(), bytes.height()), (160, 120));
        let thumb = render_display_png(
            &image_path,
            None,
            -1,
            0,
            Some(false),
            true,
            false,
            Some(64),
        )
        .unwrap();
        let timg = image::load_from_memory(&thumb).unwrap();
        assert_eq!((timg.width(), timg.height()), (64, 48));
    }

    #[test]
    fn render_grid_and_contact_sheet() {
        let dir = tempfile::tempdir().unwrap();
        let image_path = dir.path().join("f.png");
        let frame = Array2::from_elem((120, 160), 60u8);
        save_gray_png(&image_path, &frame);
        let out = dir.path().join("grid.png");
        let grid = render_grid_png(
            &image_path,
            &GridRenderOptions {
                rows: 2,
                cols: 2,
                output_path: Some(out.clone()),
                title: "grid".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(out.exists());
        assert_eq!(grid["cells"].as_array().unwrap().len(), 4);
        let tile = dir.path().join("tile.png");
        render_annotation_png(
            &image_path,
            &[],
            false,
            None,
            Some(0.5),
            Some(&tile),
        )
        .unwrap();
        let sheet_path = dir.path().join("sheet.png");
        let sheet = render_contact_sheet(
            &[(tile.clone(), "T1".to_string()), (tile, "T2".to_string())],
            &ContactSheetOptions {
                columns: 2,
                tile_size: 100,
                max_size: 500,
                output_path: Some(sheet_path.clone()),
                title: "sheet".to_string(),
            },
        )
        .unwrap();
        assert!(sheet_path.exists());
        assert_eq!(sheet["tiles"], json!(2));
    }
    #[test]
    fn temporal_average_aligns_shifted_frames_and_uses_cache() {
        clear_temporal_cache();
        let dir = tempfile::tempdir().unwrap();
        let mut base = Array2::from_elem((96, 96), 40.0f32);
        for y in 0..96 {
            for x in 0..96 {
                let mut value = 40.0f32;
                if (20..58).contains(&x) && (24..68).contains(&y) {
                    value = 180.0;
                }
                if (66..82).contains(&x) && (52..80).contains(&y) {
                    value = 112.0;
                }
                if y > 82 {
                    value += x as f32 * 0.55;
                }
                base[[y, x]] = value.clamp(0.0, 255.0);
            }
        }
        let shifted = integer_shift(&base, 5, -3);
        let quantize = |image: &Array2<f32>| -> Array2<u8> {
            Array2::from_shape_fn(image.dim(), |(y, x)| {
                image[[y, x]].round_ties_even().clamp(0.0, 255.0) as u8
            })
        };
        let base_q = quantize(&base);
        let shifted_q = quantize(&shifted);
        let base_path = dir.path().join("base.png");
        let shifted_path = dir.path().join("shifted.png");
        save_gray_png(&base_path, &base_q);
        save_gray_png(&shifted_path, &shifted_q);
        let paths = vec![base_path, shifted_path];
        let averaged = temporal_average_gray(&paths, 0, 1).unwrap();
        let base_f = Array2::from_shape_fn(base_q.dim(), |(y, x)| base_q[[y, x]] as f32);
        let shifted_f =
            Array2::from_shape_fn(shifted_q.dim(), |(y, x)| shifted_q[[y, x]] as f32);
        let mean_abs = |a: &Array2<f32>, b: &Array2<f32>| -> f32 {
            a.iter().zip(b.iter()).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32
        };
        let aligned_error = mean_abs(&averaged, &base_f);
        let unaligned = (&base_f + &shifted_f) / 2.0;
        let unaligned_error = mean_abs(&unaligned, &base_f);
        assert!(
            aligned_error < unaligned_error * 0.55,
            "expected phase-correlation alignment: aligned={aligned_error} unaligned={unaligned_error}"
        );
        // Second call hits the temporal cache and returns the same array.
        let again = temporal_average_gray(&paths, 0, 1).unwrap();
        let max_diff = averaged
            .iter()
            .zip(again.iter())
            .map(|(a, b)| (*a - *b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_diff < 1e-6);
        clear_temporal_cache();
    }

    #[test]
    fn clahe_enhances_low_contrast_and_preserves_shape() {
        let mut gray = Array2::zeros((96, 96));
        for y in 0..96 {
            for x in 0..96 {
                let value = 95.0 + x as f32 * 0.45 + y as f32 * 0.12;
                gray[[y, x]] = value.round() as u8;
            }
        }
        let input_min = *gray.iter().min().unwrap() as f64;
        let input_max = *gray.iter().max().unwrap() as f64;
        let input_mean = gray.iter().map(|&v| v as f64).sum::<f64>() / gray.len() as f64;
        let input_std = (gray
            .iter()
            .map(|&v| {
                let d = v as f64 - input_mean;
                d * d
            })
            .sum::<f64>()
            / gray.len() as f64)
            .sqrt();
        let enhanced = apply_clahe(&gray, 3.2, 8);
        assert_eq!(enhanced.dim(), gray.dim());
        let output_min = *enhanced.iter().min().unwrap() as f64;
        let output_max = *enhanced.iter().max().unwrap() as f64;
        let output_mean = enhanced.iter().map(|&v| v as f64).sum::<f64>() / enhanced.len() as f64;
        let output_std = (enhanced
            .iter()
            .map(|&v| {
                let d = v as f64 - output_mean;
                d * d
            })
            .sum::<f64>()
            / enhanced.len() as f64)
            .sqrt();
        assert!(
            output_std > input_std * 1.15,
            "CLAHE should expand local contrast: input_std={input_std} output_std={output_std}"
        );
        assert!(
            output_max - output_min > input_max - input_min,
            "CLAHE should use a wider range: input=({input_min},{input_max}) output=({output_min},{output_max})"
        );
        let deterministic = apply_clahe(&gray, 3.2, 8);
        assert_eq!(enhanced, deterministic);
    }

    #[test]
    fn bbox_rounding_matches_python_round_half_even() {
        let bbox = validate_and_clamp_bbox([0.5, 2.5, 10.5, 12.5], 100, 100, "bbox").unwrap();
        assert_eq!(bbox, [0.0, 2.0, 10.0, 12.0]);
    }

    #[test]
    fn clahe_matches_opencv_golden_outputs() {
        fn fnv1a(data: &[u8]) -> u32 {
            let mut hash: u32 = 2166136261;
            for &byte in data {
                hash ^= byte as u32;
                hash = hash.wrapping_mul(16777619);
            }
            hash
        }
        for (h, w, expected) in [
            (64usize, 64usize, 0x11b542a9u32),
            (100, 100, 0xf1025835),
            (120, 160, 0x85a135aa),
            (17, 15, 0x199f6967),
            (333, 517, 0x4cab9994),
        ] {
            let mut gray = Array2::zeros((h, w));
            for y in 0..h {
                for x in 0..w {
                    let value = ((x * 13 + y * 29 + ((x * y) % 17) * 7) % 256) as u8;
                    gray[[y, x]] = value;
                }
            }
            let enhanced = apply_clahe(&gray, 3.2, 8);
            let bytes: Vec<u8> = enhanced.iter().copied().collect();
            assert_eq!(
                fnv1a(&bytes),
                expected,
                "CLAHE golden mismatch for {h}x{w}"
            );
        }
        for (h, w, expected) in [
            (64usize, 64usize, 135u8),
            (120, 160, 131),
            (100, 100, 198),
            (16, 16, 191),
            (1, 7, 255),
        ] {
            let gray = Array2::from_elem((h, w), 128u8);
            let enhanced = apply_clahe(&gray, 3.2, 8);
            assert!(
                enhanced.iter().all(|&value| value == expected),
                "constant CLAHE mismatch for {h}x{w}: expected {expected}, got {:?}",
                enhanced.iter().copied().collect::<std::collections::BTreeSet<_>>()
            );
        }
    }

    #[test]
    fn thumbnail_size_matches_pillow_ratio_choice() {
        assert_eq!(pillow_thumbnail_size(800, 600, 38), (38, 29));
        assert_eq!(pillow_thumbnail_size(100, 50, 33), (33, 17));
        assert_eq!(pillow_thumbnail_size(200, 100, 500), (200, 100));
        let dir = tempfile::tempdir().unwrap();
        let image_path = dir.path().join("thumb.png");
        let frame = Array2::from_elem((600, 800), 180u8);
        save_gray_png(&image_path, &frame);
        let bytes = render_display_png(&image_path, None, -1, 0, None, false, false, Some(38))
            .unwrap();
        let decoded = image::load_from_memory(&bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (38, 29));
    }

    #[test]
    fn phase_confidence_rejects_pure_noise_frames() {
        clear_temporal_cache();
        let dir = tempfile::tempdir().unwrap();
        let mut seed = 123456789u64;
        let mut next = || -> u8 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as u8
        };
        let mut paths = Vec::new();
        let mut frames = Vec::new();
        for index in 0..2 {
            let frame = Array2::from_shape_fn((160, 160), |_| next());
            let path = dir.path().join(format!("noise{index}.png"));
            save_gray_png(&path, &frame);
            frames.push(Array2::from_shape_fn((160, 160), |(y, x)| frame[[y, x]] as f32));
            paths.push(path);
        }
        let averaged = temporal_average_gray(&paths, 0, 1).unwrap();
        let max_diff = averaged
            .iter()
            .zip(frames[0].iter().zip(frames[1].iter()))
            .map(|(avg, (a, b))| (avg - (a + b) / 2.0).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_diff < 1e-4,
            "pure-noise frames should keep zero shift; max_diff={max_diff}"
        );
        clear_temporal_cache();
    }

}
