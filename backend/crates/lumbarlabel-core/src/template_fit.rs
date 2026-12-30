//! Pure-Rust template auto-fitting against image edge gradients.
//!
//! The fitter samples a template's contour (and endplate arc when present),
//! scores a similarity transform by aligning template normals with image
//! gradients, searches a coarse grid around the initial candidate and refines
//! the best distinct local hypotheses. No OpenCV or other native dependency is
//! used; everything is deterministic.

use std::path::Path;

use ndarray::Array2;
use serde_json::{Map, Value};

use crate::geometry;
use crate::imaging::{load_gray, normalize_display, temporal_average_gray};
use crate::json_util::{
    get_field, json_f64, json_i64, json_usize, py_i32, py_str, round4, round6,
};
use crate::mcp_candidates::{normalize_sign, normalize_transform, resolve_candidate};
use crate::mcp_data::{
    pick_template, resolve_frame, resolve_series, resolve_subject, resolve_temporal_window,
};
use crate::models::{Template, VERTEBRAE};
use crate::session::Session;

const CONTOUR_SAMPLES: usize = 80;
const ENDPLATE_SAMPLES: usize = 20;
const CONTOUR_WEIGHT: f64 = 1.0;
const ENDPLATE_WEIGHT: f64 = 1.5;
const SEARCH_LEVELS: usize = 5;
const REFINE_ROUNDS: usize = 5;
const REFINE_SHRINK: f64 = 0.45;
const COARSE_REFINE_ROUNDS: usize = 3;
/// Small prior penalty (normalized squared distance from the initial
/// candidate) used only to choose among edge-alignment optima. This prevents
/// low-dose noise from snapping a rough but plausible candidate onto a distant
/// stronger edge with an implausible scale/position jump, while real visible
/// improvements still win.
const PRIOR_WEIGHT: f64 = 0.008;

#[derive(Debug, Clone)]
pub struct FitOptions {
    pub search_radius: f64,
    pub scale_range: f64,
    pub angle_range_deg: f64,
    pub max_candidates: usize,
    pub temporal_window: i64,
    pub denoise: bool,
    pub invert: Option<bool>,
}

impl Default for FitOptions {
    fn default() -> Self {
        Self {
            search_radius: 24.0,
            scale_range: 0.12,
            angle_range_deg: 10.0,
            max_candidates: 3,
            temporal_window: 0,
            denoise: true,
            invert: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Transform {
    cx: f64,
    cy: f64,
    lam: f64,
    phi_deg: f64,
}

impl PartialEq for Transform {
    fn eq(&self, other: &Self) -> bool {
        self.cx == other.cx
            && self.cy == other.cy
            && self.lam == other.lam
            && self.phi_deg == other.phi_deg
    }
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    /// Template point relative to the template centroid.
    rx: f64,
    ry: f64,
    /// Unit normal in template coordinates.
    nx: f64,
    ny: f64,
    weight: f64,
}

#[derive(Debug, Clone, Copy)]
struct SearchParams {
    search_radius: f64,
    scale_range: f64,
    angle_range_deg: f64,
    max_candidates: usize,
}

impl SearchParams {
    fn from_options(options: &FitOptions) -> Self {
        let search_radius = sanitize_f64(options.search_radius, 24.0, 0.0, 200.0);
        let scale_range = sanitize_f64(options.scale_range, 0.12, 0.0, 0.5);
        let angle_range_deg = sanitize_f64(options.angle_range_deg, 10.0, 0.0, 45.0);
        let max_candidates = options.max_candidates.clamp(1, 5);
        Self {
            search_radius,
            scale_range,
            angle_range_deg,
            max_candidates,
        }
    }
}

fn sanitize_f64(value: f64, default: f64, min: f64, max: f64) -> f64 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default
    }
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn object_with(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}

fn opt_i32_field(value: &Value, key: &str) -> Result<Option<i32>, String> {
    match get_field(value, key) {
        None | Some(Value::Null) => Ok(None),
        Some(field) => py_i32(field).map(Some),
    }
}

// ---------------------------------------------------------------------------
// Template sampling
// ---------------------------------------------------------------------------

fn resample_closed_polygon(points: &[[f64; 2]], count: usize) -> Vec<[f64; 2]> {
    if count == 0 || points.is_empty() {
        return Vec::new();
    }
    if points.len() < 2 {
        return vec![points[0]; count];
    }
    let n = points.len();
    let mut cumulative = Vec::with_capacity(n + 1);
    cumulative.push(0.0);
    let mut total = 0.0;
    for i in 0..n {
        let p = points[i];
        let q = points[(i + 1) % n];
        total += (q[0] - p[0]).hypot(q[1] - p[1]);
        cumulative.push(total);
    }
    if total <= 1e-9 {
        return vec![points[0]; count];
    }
    let mut out = Vec::with_capacity(count);
    for k in 0..count {
        let s = total * (k as f64) / (count as f64);
        let idx = cumulative
            .partition_point(|&value| value < s)
            .saturating_sub(1)
            .min(n - 1);
        let start = cumulative[idx];
        let end = cumulative[idx + 1];
        let len = end - start;
        let t = if len > 1e-12 {
            ((s - start) / len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let p = points[idx];
        let q = points[(idx + 1) % n];
        out.push([p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]);
    }
    out
}

fn resample_open_polyline(points: &[[f64; 2]], count: usize) -> Vec<[f64; 2]> {
    if count == 0 || points.is_empty() {
        return Vec::new();
    }
    if points.len() < 2 {
        return vec![points[0]; count];
    }
    let n = points.len();
    let mut cumulative = Vec::with_capacity(n);
    cumulative.push(0.0);
    let mut total = 0.0;
    for i in 0..n - 1 {
        let p = points[i];
        let q = points[i + 1];
        total += (q[0] - p[0]).hypot(q[1] - p[1]);
        cumulative.push(total);
    }
    if total <= 1e-9 {
        return vec![points[0]; count];
    }
    let mut out = Vec::with_capacity(count);
    for k in 0..count {
        let s = if count <= 1 {
            0.0
        } else {
            total * (k as f64) / ((count - 1) as f64)
        };
        let idx = cumulative
            .partition_point(|&value| value < s)
            .saturating_sub(1)
            .min(n - 2);
        let start = cumulative[idx];
        let end = cumulative[idx + 1];
        let len = end - start;
        let t = if len > 1e-12 {
            ((s - start) / len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let p = points[idx];
        let q = points[idx + 1];
        out.push([p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]);
    }
    out
}

fn closed_normals(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let n = points.len();
    let mut out = vec![[0.0, 0.0]; n];
    if n == 0 {
        return out;
    }
    if n == 1 {
        out[0] = [0.0, 1.0];
        return out;
    }
    for i in 0..n {
        let prev = points[(i + n - 1) % n];
        let next = points[(i + 1) % n];
        let tx = next[0] - prev[0];
        let ty = next[1] - prev[1];
        let norm = tx.hypot(ty);
        if norm < 1e-9 {
            out[i] = [0.0, 1.0];
        } else {
            out[i] = [-ty / norm, tx / norm];
        }
    }
    out
}

fn open_normals(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let n = points.len();
    let mut out = vec![[0.0, 0.0]; n];
    if n == 0 {
        return out;
    }
    if n == 1 {
        out[0] = [0.0, 1.0];
        return out;
    }
    for i in 0..n {
        let (tx, ty) = if i == 0 {
            (
                points[1][0] - points[0][0],
                points[1][1] - points[0][1],
            )
        } else if i == n - 1 {
            (
                points[n - 1][0] - points[n - 2][0],
                points[n - 1][1] - points[n - 2][1],
            )
        } else {
            (
                (points[i + 1][0] - points[i - 1][0]) * 0.5,
                (points[i + 1][1] - points[i - 1][1]) * 0.5,
            )
        };
        let norm = tx.hypot(ty);
        if norm < 1e-9 {
            out[i] = [0.0, 1.0];
        } else {
            out[i] = [-ty / norm, tx / norm];
        }
    }
    out
}

fn build_samples(template: &Template) -> (Vec<Sample>, usize, usize) {
    let centroid = template.centroid;
    let mut samples = Vec::with_capacity(CONTOUR_SAMPLES + ENDPLATE_SAMPLES);

    let contour_points = resample_closed_polygon(&template.contour, CONTOUR_SAMPLES);
    let contour_normals = closed_normals(&contour_points);
    for (point, normal) in contour_points.iter().zip(contour_normals.iter()) {
        samples.push(Sample {
            rx: point[0] - centroid[0],
            ry: point[1] - centroid[1],
            nx: normal[0],
            ny: normal[1],
            weight: CONTOUR_WEIGHT,
        });
    }
    let contour_samples = contour_points.len();

    let mut endplate_samples = 0usize;
    if template.endplate.arc_points.len() >= 2 {
        let arc_points = resample_open_polyline(&template.endplate.arc_points, ENDPLATE_SAMPLES);
        let arc_normals = open_normals(&arc_points);
        for (point, normal) in arc_points.iter().zip(arc_normals.iter()) {
            samples.push(Sample {
                rx: point[0] - centroid[0],
                ry: point[1] - centroid[1],
                nx: normal[0],
                ny: normal[1],
                weight: ENDPLATE_WEIGHT,
            });
        }
        endplate_samples = arc_points.len();
    }
    (samples, contour_samples, endplate_samples)
}

// ---------------------------------------------------------------------------
// Gradient image and scoring
// ---------------------------------------------------------------------------

struct GradImage {
    width: usize,
    height: usize,
    gx: Vec<f32>,
    gy: Vec<f32>,
    mag: Vec<f32>,
    scale: f64,
}

fn percentile_sorted(sorted: &[f32], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0] as f64;
    }
    let pos = (sorted.len() - 1) as f64 * q / 100.0;
    let lo = pos.floor() as usize;
    let hi = (pos.ceil() as usize).min(sorted.len() - 1);
    let frac = pos - lo as f64;
    sorted[lo] as f64 * (1.0 - frac) + sorted[hi] as f64 * frac
}

impl GradImage {
    fn from_plane(src: &[f32], width: usize, height: usize) -> Self {
        let len = width * height;
        let mut gx = vec![0.0f32; len];
        let mut gy = vec![0.0f32; len];
        let mut mag = vec![0.0f32; len];
        if len == 0 {
            return Self {
                width,
                height,
                gx,
                gy,
                mag,
                scale: 1.0,
            };
        }
        for y in 0..height {
            let row = y * width;
            for x in 0..width {
                let idx = row + x;
                let gx_val = if width < 2 {
                    0.0
                } else if x == 0 {
                    src[row + 1] - src[row]
                } else if x == width - 1 {
                    src[row + width - 1] - src[row + width - 2]
                } else {
                    (src[row + x + 1] - src[row + x - 1]) * 0.5
                };
                let gy_val = if height < 2 {
                    0.0
                } else if y == 0 {
                    src[width + x] - src[x]
                } else if y == height - 1 {
                    src[(height - 1) * width + x] - src[(height - 2) * width + x]
                } else {
                    (src[(y + 1) * width + x] - src[(y - 1) * width + x]) * 0.5
                };
                gx[idx] = gx_val;
                gy[idx] = gy_val;
                mag[idx] = gx_val.hypot(gy_val);
            }
        }
        // Deterministic subsample of magnitude values for the 99th percentile
        // scale (step 4 keeps large frames cheap).
        let step = if width.max(height) >= 32 { 4 } else { 1 };
        let mut sampled = Vec::new();
        let mut y = 0;
        while y < height {
            let mut x = 0;
            while x < width {
                sampled.push(mag[y * width + x]);
                x += step;
            }
            y += step;
        }
        if sampled.is_empty() {
            sampled = mag.clone();
        }
        sampled.sort_by(|a, b| a.total_cmp(b));
        let mut scale = percentile_sorted(&sampled, 99.0);
        if !scale.is_finite() || scale <= 0.0 {
            scale = 1.0;
        }
        Self {
            width,
            height,
            gx,
            gy,
            mag,
            scale,
        }
    }

    fn from_gray(gray: &Array2<f32>) -> Self {
        let (height, width) = gray.dim();
        let owned: Vec<f32>;
        let src: &[f32] = match gray.as_slice() {
            Some(slice) => slice,
            None => {
                owned = gray.iter().copied().collect();
                &owned
            }
        };
        Self::from_plane(src, width, height)
    }

    /// Coarse-scale gradients from a Gaussian-smoothed copy of the gray image.
    fn from_gray_smoothed(gray: &Array2<f32>, sigma: f64) -> Self {
        let (height, width) = gray.dim();
        let owned: Vec<f32>;
        let src: &[f32] = match gray.as_slice() {
            Some(slice) => slice,
            None => {
                owned = gray.iter().copied().collect();
                &owned
            }
        };
        let blurred = gaussian_blur_plane(src, width, height, sigma);
        Self::from_plane(&blurred, width, height)
    }
}

fn box_blur_horizontal(src: &[f32], width: usize, height: usize, radius: usize) -> Vec<f32> {
    let window = (radius * 2 + 1) as f32;
    let mut out = vec![0.0f32; width * height];
    if width == 0 || height == 0 {
        return out;
    }
    for y in 0..height {
        let row = y * width;
        let mut sum = 0.0f32;
        for offset in -(radius as isize)..=(radius as isize) {
            let x = offset.clamp(0, width as isize - 1) as usize;
            sum += src[row + x];
        }
        for x in 0..width {
            out[row + x] = sum / window;
            let leave = (x as isize - radius as isize).clamp(0, width as isize - 1) as usize;
            let enter =
                (x as isize + 1 + radius as isize).clamp(0, width as isize - 1) as usize;
            sum += src[row + enter] - src[row + leave];
        }
    }
    out
}

fn box_blur_vertical(src: &[f32], width: usize, height: usize, radius: usize) -> Vec<f32> {
    let window = (radius * 2 + 1) as f32;
    let mut out = vec![0.0f32; width * height];
    if width == 0 || height == 0 {
        return out;
    }
    for x in 0..width {
        let mut sum = 0.0f32;
        for offset in -(radius as isize)..=(radius as isize) {
            let y = offset.clamp(0, height as isize - 1) as usize;
            sum += src[y * width + x];
        }
        for y in 0..height {
            out[y * width + x] = sum / window;
            let leave = (y as isize - radius as isize).clamp(0, height as isize - 1) as usize;
            let enter =
                (y as isize + 1 + radius as isize).clamp(0, height as isize - 1) as usize;
            sum += src[enter * width + x] - src[leave * width + x];
        }
    }
    out
}

/// Fast separable approximation of a Gaussian blur (three box passes) used to
/// widen the capture basin for the coarse search stage.
fn gaussian_blur_plane(src: &[f32], width: usize, height: usize, sigma: f64) -> Vec<f32> {
    if width == 0 || height == 0 || !sigma.is_finite() || sigma <= 0.0 {
        return src.to_vec();
    }
    let radius_f = ((1.0 + 4.0 * sigma * sigma).sqrt() - 1.0) / 2.0;
    let radius = radius_f.round().max(1.0) as usize;
    let mut current = src.to_vec();
    for _ in 0..3 {
        let horizontal = box_blur_horizontal(&current, width, height, radius);
        current = box_blur_vertical(&horizontal, width, height, radius);
    }
    current
}
fn score_transform(
    grad: &GradImage,
    samples: &[Sample],
    total_weight: f64,
    transform: &Transform,
) -> f64 {
    if total_weight <= 0.0 || grad.width < 2 || grad.height < 2 {
        return 0.0;
    }
    let phi = transform.phi_deg.to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();
    let lam = transform.lam;
    let width = grad.width;
    let height = grad.height;
    let max_x = (width - 1) as f64;
    let max_y = (height - 1) as f64;
    let last_x = width - 2;
    let last_y = height - 2;
    let mut total = 0.0f64;
    for sample in samples {
        let tx = transform.cx + lam * (sample.rx * cos_phi - sample.ry * sin_phi);
        let ty = transform.cy + lam * (sample.rx * sin_phi + sample.ry * cos_phi);
        if !(tx >= 0.0 && ty >= 0.0 && tx <= max_x && ty <= max_y) {
            // Out-of-bounds samples contribute zero to the numerator while
            // still counting in the fixed denominator total_weight.
            continue;
        }
        let mut x0 = tx.floor() as isize;
        let mut y0 = ty.floor() as isize;
        if x0 < 0 {
            x0 = 0;
        } else if x0 > last_x as isize {
            x0 = last_x as isize;
        }
        if y0 < 0 {
            y0 = 0;
        } else if y0 > last_y as isize {
            y0 = last_y as isize;
        }
        let x0 = x0 as usize;
        let y0 = y0 as usize;
        let fx = tx - x0 as f64;
        let fy = ty - y0 as f64;
        let w00 = (1.0 - fx) * (1.0 - fy);
        let w10 = fx * (1.0 - fy);
        let w01 = (1.0 - fx) * fy;
        let w11 = fx * fy;
        let i00 = y0 * width + x0;
        let i10 = i00 + 1;
        let i01 = i00 + width;
        let i11 = i01 + 1;
        let gx_s = grad.gx[i00] as f64 * w00
            + grad.gx[i10] as f64 * w10
            + grad.gx[i01] as f64 * w01
            + grad.gx[i11] as f64 * w11;
        let gy_s = grad.gy[i00] as f64 * w00
            + grad.gy[i10] as f64 * w10
            + grad.gy[i01] as f64 * w01
            + grad.gy[i11] as f64 * w11;
        let mag_s = grad.mag[i00] as f64 * w00
            + grad.mag[i10] as f64 * w10
            + grad.mag[i01] as f64 * w01
            + grad.mag[i11] as f64 * w11;
        let nx = sample.nx * cos_phi - sample.ny * sin_phi;
        let ny = sample.nx * sin_phi + sample.ny * cos_phi;
        let alignment = ((gx_s * nx + gy_s * ny).abs() / (mag_s + 1e-3)).min(1.0);
        let strength = (mag_s / grad.scale).clamp(0.0, 1.0);
        total += sample.weight * strength * alignment;
    }
    total / total_weight
}

// ---------------------------------------------------------------------------
// Search / refinement
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct CoarseEval {
    transform: Transform,
    score: f64,
    dist2: f64,
    order: usize,
}

#[derive(Debug, Clone, Copy)]
struct RefinedCandidate {
    transform: Transform,
    score: f64,
    adjusted: f64,
    order: usize,
}

struct FitInternal {
    initial_score: f64,
    candidates: Vec<RefinedCandidate>,
    contour_samples: usize,
    endplate_samples: usize,
    coarse_evaluations: usize,
    warnings: Vec<String>,
}

fn clamp_transform(transform: Transform, width: usize, height: usize) -> Transform {
    let max_x = width.saturating_sub(1) as f64;
    let max_y = height.saturating_sub(1) as f64;
    Transform {
        cx: transform.cx.clamp(0.0, max_x.max(0.0)),
        cy: transform.cy.clamp(0.0, max_y.max(0.0)),
        lam: transform.lam.clamp(0.15, 8.0),
        phi_deg: transform.phi_deg,
    }
}

fn finalize_transform(transform: Transform, width: usize, height: usize) -> Transform {
    let mut out = clamp_transform(transform, width, height);
    out.phi_deg = geometry::wrap_deg(out.phi_deg);
    out
}

fn transform_distance_sq(a: &Transform, b: &Transform) -> f64 {
    let dx = a.cx - b.cx;
    let dy = a.cy - b.cy;
    let ref_lam = b.lam.abs().max(1e-9);
    let dl = (a.lam - b.lam) / ref_lam;
    let da = a.phi_deg - b.phi_deg;
    dx * dx + dy * dy + (dl * 100.0) * (dl * 100.0) + (da * 4.0) * (da * 4.0)
}

fn distinct_transforms(a: &Transform, b: &Transform, params: &SearchParams, coarse: bool) -> bool {
    let factor = if coarse { 0.15 } else { 0.08 };
    let pos_min = (params.search_radius * factor).max(if coarse { 0.75 } else { 0.5 });
    let lam_min = (params.scale_range * factor).max(if coarse { 0.01 } else { 0.005 });
    let angle_min = (params.angle_range_deg * factor).max(if coarse { 0.25 } else { 0.25 });
    let pos_dist = (a.cx - b.cx).hypot(a.cy - b.cy);
    let lam_denom = a.lam.abs().max(b.lam.abs()).max(1e-9);
    let lam_diff = (a.lam - b.lam).abs() / lam_denom;
    let angle_diff = (a.phi_deg - b.phi_deg).abs();
    pos_dist >= pos_min || lam_diff >= lam_min || angle_diff >= angle_min
}

fn refine_candidate(
    grad: &GradImage,
    coarse_grad: &GradImage,
    samples: &[Sample],
    total_weight: f64,
    start: Transform,
    params: &SearchParams,
) -> (Transform, f64) {
    let width = grad.width;
    let height = grad.height;
    let mut current = clamp_transform(start, width, height);
    let use_multiscale = params.search_radius > 2.0
        || params.scale_range > 0.03
        || params.angle_range_deg > 2.0;
    let mut scored_with_coarse: Option<bool> = None;
    let mut current_score = 0.0;
    let mut pos_step = if params.search_radius > 0.0 {
        (params.search_radius / 4.0).max(0.5)
    } else {
        0.0
    };
    let mut scale_step = if params.scale_range > 0.0 {
        (params.scale_range / 4.0).max(0.005)
    } else {
        0.0
    };
    let mut angle_step = if params.angle_range_deg > 0.0 {
        (params.angle_range_deg / 4.0).max(0.25)
    } else {
        0.0
    };
    for round in 0..REFINE_ROUNDS {
        let use_coarse = use_multiscale && round < COARSE_REFINE_ROUNDS;
        let active_grad = if use_coarse { coarse_grad } else { grad };
        if scored_with_coarse != Some(use_coarse) {
            current_score = score_transform(active_grad, samples, total_weight, &current);
            scored_with_coarse = Some(use_coarse);
        }
        let pos_offsets: Vec<f64> = if pos_step > 0.0 {
            vec![0.0, -pos_step, pos_step]
        } else {
            vec![0.0]
        };
        let scale_offsets: Vec<f64> = if scale_step > 0.0 {
            vec![0.0, -scale_step, scale_step]
        } else {
            vec![0.0]
        };
        let angle_offsets: Vec<f64> = if angle_step > 0.0 {
            vec![0.0, -angle_step, angle_step]
        } else {
            vec![0.0]
        };
        let mut best = current;
        let mut best_score = current_score;
        for &dx in &pos_offsets {
            for &dy in &pos_offsets {
                for &ds in &scale_offsets {
                    for &da in &angle_offsets {
                        if dx == 0.0 && dy == 0.0 && ds == 0.0 && da == 0.0 {
                            continue;
                        }
                        let candidate = clamp_transform(
                            Transform {
                                cx: current.cx + dx,
                                cy: current.cy + dy,
                                lam: current.lam * (1.0 + ds),
                                phi_deg: current.phi_deg + da,
                            },
                            width,
                            height,
                        );
                        let score =
                            score_transform(active_grad, samples, total_weight, &candidate);
                        if score > best_score + 1e-12 {
                            best_score = score;
                            best = candidate;
                        }
                    }
                }
            }
        }
        current = best;
        current_score = best_score;
        pos_step *= REFINE_SHRINK;
        scale_step *= REFINE_SHRINK;
        angle_step *= REFINE_SHRINK;
    }
    let final_score = score_transform(grad, samples, total_weight, &current);
    (current, final_score)
}
fn prior_penalty(
    candidate: &Transform,
    initial: &Transform,
    params: &SearchParams,
) -> f64 {
    let pos_scale = params.search_radius.max(1.0);
    let lam_scale = (initial.lam.abs().max(1e-6)) * params.scale_range.max(0.01);
    let angle_scale = params.angle_range_deg.max(1.0);
    let dx = (candidate.cx - initial.cx) / pos_scale;
    let dy = (candidate.cy - initial.cy) / pos_scale;
    let dl = (candidate.lam - initial.lam) / lam_scale;
    let mut da = candidate.phi_deg - initial.phi_deg;
    da = ((da + 180.0).rem_euclid(360.0)) - 180.0;
    let da = da / angle_scale;
    PRIOR_WEIGHT * (dx * dx + dy * dy + dl * dl + da * da)
}

fn fit_gray(
    gray: &Array2<f32>,
    template: &Template,
    initial: Transform,
    options: &FitOptions,
) -> FitInternal {
    let params = SearchParams::from_options(options);
    let (samples, contour_samples, endplate_samples) = build_samples(template);
    let total_weight: f64 = samples.iter().map(|sample| sample.weight).sum();
    let grad = GradImage::from_gray(gray);
    let width = grad.width;
    let height = grad.height;
    let coarse_grad_owned = if params.search_radius > 0.0
        || params.scale_range > 0.0
        || params.angle_range_deg > 0.0
    {
        let sigma = if params.search_radius > 0.0 {
            (params.search_radius / 4.0).clamp(2.0, 8.0)
        } else {
            2.0
        };
        Some(GradImage::from_gray_smoothed(gray, sigma))
    } else {
        None
    };
    let coarse_grad = coarse_grad_owned.as_ref().unwrap_or(&grad);

    let initial_score = score_transform(&grad, &samples, total_weight, &initial);
    let initial_final = finalize_transform(initial, width, height);
    let initial_final_score = if initial_final == initial {
        initial_score
    } else {
        score_transform(&grad, &samples, total_weight, &initial_final)
    };

    // Coarse 5x5x5x5 grid over (dx, dy, lam factor, dphi).
    let mut coarse = Vec::with_capacity(SEARCH_LEVELS * SEARCH_LEVELS * SEARCH_LEVELS * SEARCH_LEVELS);
    let mut order = 0usize;
    for ix in 0..SEARCH_LEVELS {
        let fx = -1.0 + 2.0 * (ix as f64) / ((SEARCH_LEVELS - 1) as f64);
        let dx = params.search_radius * fx;
        for iy in 0..SEARCH_LEVELS {
            let fy = -1.0 + 2.0 * (iy as f64) / ((SEARCH_LEVELS - 1) as f64);
            let dy = params.search_radius * fy;
            for il in 0..SEARCH_LEVELS {
                let fl = -1.0 + 2.0 * (il as f64) / ((SEARCH_LEVELS - 1) as f64);
                let lam_factor = 1.0 + params.scale_range * fl;
                for ia in 0..SEARCH_LEVELS {
                    let fa = -1.0 + 2.0 * (ia as f64) / ((SEARCH_LEVELS - 1) as f64);
                    let transform = clamp_transform(
                        Transform {
                            cx: initial.cx + dx,
                            cy: initial.cy + dy,
                            lam: initial.lam * lam_factor,
                            phi_deg: initial.phi_deg + params.angle_range_deg * fa,
                        },
                        width,
                        height,
                    );
                    let score =
                        score_transform(coarse_grad, &samples, total_weight, &transform);
                    coarse.push(CoarseEval {
                        transform,
                        score,
                        dist2: transform_distance_sq(&transform, &initial),
                        order,
                    });
                    order += 1;
                }
            }
        }
    }
    let coarse_evaluations = coarse.len();

    coarse.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.dist2.total_cmp(&b.dist2))
            .then_with(|| a.order.cmp(&b.order))
    });

    // Select distinct coarse seeds (a few extra so post-refinement dedupe can
    // still fill max_candidates with genuinely distinct local optima).
    let max_candidates = params.max_candidates;
    let seed_limit = if max_candidates <= 1 {
        1
    } else {
        (max_candidates * 3).clamp(max_candidates, 15)
    };
    let mut seeds: Vec<CoarseEval> = Vec::new();
    for item in &coarse {
        if seeds.len() >= seed_limit {
            break;
        }
        if seeds
            .iter()
            .all(|seed| distinct_transforms(&item.transform, &seed.transform, &params, true))
        {
            seeds.push(*item);
        }
    }
    if seeds.is_empty() {
        if let Some(first) = coarse.first() {
            seeds.push(*first);
        }
    }

    let mut refined: Vec<RefinedCandidate> = Vec::new();
    for seed in seeds {
        let (transform, _raw_score) = refine_candidate(
            &grad,
            coarse_grad,
            &samples,
            total_weight,
            seed.transform,
            &params,
        );
        let finalized = finalize_transform(transform, width, height);
        let score = score_transform(&grad, &samples, total_weight, &finalized);
        let adjusted = score - prior_penalty(&finalized, &initial_final, &params);
        refined.push(RefinedCandidate {
            transform: finalized,
            score,
            adjusted,
            order: seed.order,
        });
    }
    refined.sort_by(|a, b| {
        b.adjusted
            .total_cmp(&a.adjusted)
            .then_with(|| b.score.total_cmp(&a.score))
            .then_with(|| {
                transform_distance_sq(&a.transform, &initial_final)
                    .total_cmp(&transform_distance_sq(&b.transform, &initial_final))
            })
            .then_with(|| a.order.cmp(&b.order))
    });

    let best_refined_adjusted = refined
        .first()
        .map(|item| item.adjusted)
        .unwrap_or(f64::NEG_INFINITY);
    let has_improvement = best_refined_adjusted > initial_final_score + 1e-9;
    let mut selected: Vec<RefinedCandidate> = Vec::new();
    if has_improvement {
        for item in refined {
            if selected.len() >= max_candidates {
                break;
            }
            if selected
                .iter()
                .all(|chosen| distinct_transforms(&item.transform, &chosen.transform, &params, false))
            {
                selected.push(item);
            }
        }
    } else {
        selected.push(RefinedCandidate {
            transform: initial_final,
            score: initial_final_score,
            adjusted: initial_final_score,
            order: usize::MAX,
        });
        for item in refined {
            if selected.len() >= max_candidates {
                break;
            }
            if selected
                .iter()
                .all(|chosen| distinct_transforms(&item.transform, &chosen.transform, &params, false))
            {
                selected.push(item);
            }
        }
    }
    if selected.is_empty() {
        selected.push(RefinedCandidate {
            transform: initial_final,
            score: initial_final_score,
            adjusted: initial_final_score,
            order: usize::MAX,
        });
    }

    let mut warnings = Vec::new();
    if !has_improvement {
        warnings.push(
            "no edge-alignment improvement over the initial candidate; verify visually or adjust search ranges"
                .to_string(),
        );
    }
    FitInternal {
        initial_score,
        candidates: selected,
        contour_samples,
        endplate_samples,
        coarse_evaluations,
        warnings,
    }
}

// ---------------------------------------------------------------------------
// JSON serialization helpers
// ---------------------------------------------------------------------------

fn candidate_value(
    vertebra: &str,
    transform: &Transform,
    sign: i32,
    template: &Template,
) -> Value {
    let angle = geometry::wrap_deg(template.endplate.angle_deg + transform.phi_deg);
    object_with(vec![
        ("vertebra", Value::String(vertebra.to_string())),
        ("cx", json_f64(round4(transform.cx))),
        ("cy", json_f64(round4(transform.cy))),
        ("lam", json_f64(round6(transform.lam))),
        ("phi_deg", json_f64(round4(transform.phi_deg))),
        ("angle_deg", json_f64(round4(angle))),
        ("sign", json_i64(sign as i64)),
        ("template_version", json_i64(template.version as i64)),
        (
            "template_source",
            Value::String(template.source_image.clone()),
        ),
        ("input_mode", Value::String("fit".to_string())),
    ])
}

fn scored_candidate_value(
    vertebra: &str,
    transform: &Transform,
    score: f64,
    sign: i32,
    template: &Template,
) -> Value {
    object_with(vec![
        (
            "candidate",
            candidate_value(vertebra, transform, sign, template),
        ),
        ("score", json_f64(round4(score))),
    ])
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn fit_template(
    subject: &str,
    series: &str,
    frame: &str,
    vertebra: &str,
    candidate: Option<&Value>,
    cx: Option<f64>,
    cy: Option<f64>,
    lam: Option<f64>,
    phi_deg: Option<f64>,
    sign: Option<i32>,
    template_version: Option<i32>,
    template_source: Option<&str>,
    options: &FitOptions,
    data_root: Option<&Path>,
) -> Result<Value, String> {
    if !VERTEBRAE.contains(&vertebra) {
        return Err(format!("unknown vertebra: {vertebra}"));
    }
    if let Some(value) = candidate {
        if !value.is_object() {
            return Err("candidate must be an object".to_string());
        }
    }
    if candidate.is_none() {
        for (name, present) in [
            ("cx", cx.is_some()),
            ("cy", cy.is_some()),
            ("lam", lam.is_some()),
            ("phi_deg", phi_deg.is_some()),
        ] {
            if !present {
                return Err(format!(
                    "provide candidate or explicit cx/cy/lam/phi_deg (missing {name})"
                ));
            }
        }
    }

    let root = resolve_subject(subject, data_root).map_err(|err| err.to_string())?;
    let entry = resolve_series(&root, series)?;
    let image_path = resolve_frame(&entry, frame)?;
    let session = Session::new(&root).map_err(|err| err.to_string())?;

    let mut effective_version = template_version;
    let mut effective_source: Option<String> = template_source.map(str::to_string);
    if let Some(candidate_value) = candidate {
        if effective_version.is_none() {
            effective_version = opt_i32_field(candidate_value, "template_version")?;
        }
        if effective_source.is_none() {
            if let Some(value) = get_field(candidate_value, "template_source") {
                if !value.is_null() {
                    effective_source = Some(py_str(value));
                }
            }
        }
    }
    let template = pick_template(
        &session,
        vertebra,
        effective_version,
        effective_source.as_deref(),
    )?;

    let (initial, initial_sign) = if let Some(candidate_value) = candidate {
        let context = format!("candidate ({vertebra})");
        let resolved = resolve_candidate(candidate_value, &template, &context)?;
        let cx = resolved
            .get("cx")
            .and_then(Value::as_f64)
            .ok_or_else(|| format!("{context}: missing resolved cx"))?;
        let cy = resolved
            .get("cy")
            .and_then(Value::as_f64)
            .ok_or_else(|| format!("{context}: missing resolved cy"))?;
        let lam = resolved
            .get("lam")
            .and_then(Value::as_f64)
            .ok_or_else(|| format!("{context}: missing resolved lam"))?;
        let phi = resolved
            .get("phi_deg")
            .and_then(Value::as_f64)
            .ok_or_else(|| format!("{context}: missing resolved phi_deg"))?;
        let resolved_sign = resolved
            .get("sign")
            .and_then(Value::as_i64)
            .unwrap_or(template.endplate.sign as i64) as i32;
        (
            Transform {
                cx,
                cy,
                lam,
                phi_deg: phi,
            },
            resolved_sign,
        )
    } else {
        let context = format!("candidate ({vertebra})");
        let (cx_f, cy_f, lam_f, phi_f) = normalize_transform(
            cx.unwrap_or(0.0),
            cy.unwrap_or(0.0),
            lam.unwrap_or(1.0),
            phi_deg.unwrap_or(0.0),
            &context,
        )?;
        let sign_f = normalize_sign(sign, template.endplate.sign, &context)?;
        (
            Transform {
                cx: cx_f,
                cy: cy_f,
                lam: lam_f,
                phi_deg: phi_f,
            },
            sign_f,
        )
    };

    let temporal_window = resolve_temporal_window(&entry, Some(options.temporal_window));
    let raw = if temporal_window > 0 {
        let index = entry
            .images
            .iter()
            .position(|path| path == &image_path)
            .or_else(|| {
                let target_name = image_path.file_name();
                entry.images.iter().position(|path| path.file_name() == target_name)
            });
        match index {
            Some(idx) => match temporal_average_gray(
                &entry.images,
                idx,
                temporal_window as usize,
            ) {
                Ok(avg) => avg,
                Err(_) => load_gray(&image_path)?,
            },
            None => load_gray(&image_path)?,
        }
    } else {
        load_gray(&image_path)?
    };
    let (display, _inverted) = normalize_display(&raw, options.invert, true, options.denoise);
    let gray: Array2<f32> = display.mapv(|value| value as f32);
    let (height, width) = gray.dim();
    if width == 0 || height == 0 {
        return Err(format!(
            "image has no pixels: {}",
            image_path.display()
        ));
    }

    let internal = fit_gray(&gray, &template, initial, options);
    let params = SearchParams::from_options(options);

    let primary_transform = internal.candidates[0].transform;
    let primary_score = internal.candidates[0].score;
    let primary_candidate = candidate_value(vertebra, &primary_transform, initial_sign, &template);

    let mut candidates_json = Vec::with_capacity(internal.candidates.len());
    for item in &internal.candidates {
        candidates_json.push(scored_candidate_value(
            vertebra,
            &item.transform,
            item.score,
            initial_sign,
            &template,
        ));
    }

    let mut alternatives_json = Vec::new();
    for item in internal.candidates.iter().skip(1) {
        let dx = item.transform.cx - primary_transform.cx;
        let dy = item.transform.cy - primary_transform.cy;
        let lam_ratio = if primary_transform.lam.abs() > 1e-12 {
            item.transform.lam / primary_transform.lam
        } else {
            1.0
        };
        let dphi = item.transform.phi_deg - primary_transform.phi_deg;
        alternatives_json.push(object_with(vec![
            (
                "candidate",
                candidate_value(vertebra, &item.transform, initial_sign, &template),
            ),
            ("score", json_f64(round4(item.score))),
            (
                "delta",
                object_with(vec![
                    ("dx", json_f64(round4(dx))),
                    ("dy", json_f64(round4(dy))),
                    ("lam_ratio", json_f64(round6(lam_ratio))),
                    ("dphi_deg", json_f64(round4(dphi))),
                ]),
            ),
        ]));
    }

    let improvement = {
        let raw = primary_score - internal.initial_score;
        if raw.abs() < 5e-10 {
            0.0
        } else {
            raw
        }
    };
    let warnings_json = Value::Array(
        internal
            .warnings
            .iter()
            .map(|warning| Value::String(warning.clone()))
            .collect(),
    );
    let subject_name = {
        let name = file_name_of(&root);
        if name.is_empty() {
            subject.to_string()
        } else {
            name
        }
    };

    Ok(object_with(vec![
        ("ok", Value::Bool(true)),
        ("vertebra", Value::String(vertebra.to_string())),
        ("subject", Value::String(subject_name)),
        ("series", Value::String(entry.name.clone())),
        ("frame", Value::String(file_name_of(&image_path))),
        (
            "image_size",
            Value::Array(vec![json_usize(width), json_usize(height)]),
        ),
        (
            "template",
            object_with(vec![
                ("version", json_i64(template.version as i64)),
                (
                    "source_image",
                    Value::String(template.source_image.clone()),
                ),
                (
                    "endplate_angle_deg",
                    json_f64(round6(template.endplate.angle_deg)),
                ),
                ("sign", json_i64(template.endplate.sign as i64)),
            ]),
        ),
        (
            "initial",
            object_with(vec![
                ("cx", json_f64(round4(initial.cx))),
                ("cy", json_f64(round4(initial.cy))),
                ("lam", json_f64(round6(initial.lam))),
                ("phi_deg", json_f64(round4(initial.phi_deg))),
            ]),
        ),
        ("candidate", primary_candidate),
        ("score", json_f64(round4(primary_score))),
        ("initial_score", json_f64(round4(internal.initial_score))),
        ("improvement", json_f64(round4(improvement))),
        ("candidates", Value::Array(candidates_json)),
        ("alternatives", Value::Array(alternatives_json)),
        (
            "diagnostics",
            object_with(vec![
                ("search_radius", json_f64(round4(params.search_radius))),
                ("scale_range", json_f64(round4(params.scale_range))),
                (
                    "angle_range_deg",
                    json_f64(round4(params.angle_range_deg)),
                ),
                ("contour_samples", json_usize(internal.contour_samples)),
                ("endplate_samples", json_usize(internal.endplate_samples)),
                (
                    "coarse_evaluations",
                    json_usize(internal.coarse_evaluations),
                ),
                ("prior_weight", json_f64(PRIOR_WEIGHT)),
            ]),
        ),
        ("warnings", warnings_json),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rectangle_contour() -> Vec<[f64; 2]> {
        vec![
            [100.0, 100.0],
            [200.0, 100.0],
            [200.0, 160.0],
            [100.0, 160.0],
        ]
    }

    fn rectangle_template() -> Template {
        Template::build(
            "L3",
            &rectangle_contour(),
            &[0, 1],
            "高剂量X线/R01.jpg",
            1,
            2.0,
        )
        .unwrap()
    }

    fn synthetic_image(center: [f64; 2], lam: f64, phi_deg: f64) -> Array2<f32> {
        let width = 240usize;
        let height = 200usize;
        let mut image = Array2::<f32>::zeros((height, width));
        let phi = phi_deg.to_radians();
        let (sin_phi, cos_phi) = phi.sin_cos();
        // Template half extents around centroid (150,130) for the 100x60 rect.
        let half_w = 50.0;
        let half_h = 30.0;
        for y in 0..height {
            for x in 0..width {
                let dx = x as f64 - center[0];
                let dy = y as f64 - center[1];
                // Inverse of dst + lam * R(phi) * (p - src).
                let ex = dx * cos_phi + dy * sin_phi;
                let ey = -dx * sin_phi + dy * cos_phi;
                let lx = ex / lam;
                let ly = ey / lam;
                let inside_dx = half_w - lx.abs();
                let inside_dy = half_h - ly.abs();
                let dist_px = inside_dx.min(inside_dy) * lam;
                let t = ((dist_px / 2.0) + 0.5).clamp(0.0, 1.0);
                let smooth = t * t * (3.0 - 2.0 * t);
                image[[y, x]] = (smooth * 230.0) as f32;
            }
        }
        image
    }

    #[test]
    fn internal_fit_recovers_known_rectangle_transform() {
        let template = rectangle_template();
        let true_transform = Transform {
            cx: 120.0,
            cy: 112.0,
            lam: 1.15,
            phi_deg: 12.0,
        };
        let image = synthetic_image(
            [true_transform.cx, true_transform.cy],
            true_transform.lam,
            true_transform.phi_deg,
        );
        let initial = Transform {
            cx: 112.0,
            cy: 104.0,
            lam: 1.05,
            phi_deg: 8.0,
        };
        let options = FitOptions::default();
        let result = fit_gray(&image, &template, initial, &options);
        let best = result.candidates[0].transform;
        let best_score = result.candidates[0].score;
        assert!(
            (best.cx - true_transform.cx).abs() <= 2.0,
            "cx {} != {}",
            best.cx,
            true_transform.cx
        );
        assert!(
            (best.cy - true_transform.cy).abs() <= 2.0,
            "cy {} != {}",
            best.cy,
            true_transform.cy
        );
        let lam_rel = (best.lam - true_transform.lam).abs() / true_transform.lam;
        assert!(lam_rel <= 0.04, "lam rel err {lam_rel}");
        assert!(
            (best.phi_deg - true_transform.phi_deg).abs() <= 2.0,
            "phi {} != {}",
            best.phi_deg,
            true_transform.phi_deg
        );
        assert!(best_score > result.initial_score + 0.05);
        assert_eq!(result.contour_samples, 80);
        assert_eq!(result.endplate_samples, 20);
        assert_eq!(result.coarse_evaluations, 625);
        assert!(result.candidates.len() <= 3);
    }

    fn hard_edge_image(center: [f64; 2], lam: f64, phi_deg: f64) -> Array2<f32> {
        let width = 240usize;
        let height = 200usize;
        let mut image = Array2::<f32>::zeros((height, width));
        let phi = phi_deg.to_radians();
        let (sin_phi, cos_phi) = phi.sin_cos();
        for y in 0..height {
            for x in 0..width {
                let dx = x as f64 - center[0];
                let dy = y as f64 - center[1];
                let ex = dx * cos_phi + dy * sin_phi;
                let ey = -dx * sin_phi + dy * cos_phi;
                let lx = ex / lam;
                let ly = ey / lam;
                if lx.abs() <= 50.0 && ly.abs() <= 30.0 {
                    image[[y, x]] = 255.0;
                }
            }
        }
        image
    }

    #[test]
    fn internal_fit_handles_hard_edges_and_negative_rotation() {
        let template = rectangle_template();
        let true_transform = Transform {
            cx: 118.3,
            cy: 110.7,
            lam: 0.92,
            phi_deg: -9.5,
        };
        let image = hard_edge_image(
            [true_transform.cx, true_transform.cy],
            true_transform.lam,
            true_transform.phi_deg,
        );
        let initial = Transform {
            cx: 124.0,
            cy: 104.0,
            lam: 0.98,
            phi_deg: -4.0,
        };
        let result = fit_gray(&image, &template, initial, &FitOptions::default());
        let best = result.candidates[0].transform;
        assert!((best.cx - true_transform.cx).abs() <= 2.0, "cx {}", best.cx);
        assert!((best.cy - true_transform.cy).abs() <= 2.0, "cy {}", best.cy);
        let lam_rel = (best.lam - true_transform.lam).abs() / true_transform.lam;
        assert!(lam_rel <= 0.04, "lam rel {lam_rel}");
        assert!(
            (best.phi_deg - true_transform.phi_deg).abs() <= 2.0,
            "phi {}",
            best.phi_deg
        );
        assert!(result.candidates[0].score > result.initial_score + 0.05);
    }

    fn write_png(path: &Path, image: &Array2<f32>) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let (height, width) = image.dim();
        let mut img = image::GrayImage::new(width as u32, height as u32);
        for y in 0..height {
            for x in 0..width {
                let value = image[[y, x]].clamp(0.0, 255.0).round() as u8;
                img.put_pixel(x as u32, y as u32, image::Luma([value]));
            }
        }
        img.save(path).unwrap();
    }

    fn make_fixture() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        let root = data_root.join("S01");
        let image = synthetic_image([120.0, 112.0], 1.15, 12.0);
        write_png(&root.join("低剂量X线序列").join("f0001.png"), &image);
        let mut session = Session::new(&root).unwrap();
        let mut template = rectangle_template();
        session.save_template(&mut template).unwrap();
        (dir, data_root)
    }

    #[test]
    fn public_fit_output_shape_and_candidate_resolves() {
        let (_dir, data_root) = make_fixture();
        let options = FitOptions {
            max_candidates: 3,
            invert: Some(false),
            ..Default::default()
        };
        let result = fit_template(
            "S01",
            "低剂量X线序列",
            "f0001.png",
            "L3",
            None,
            Some(112.0),
            Some(104.0),
            Some(1.05),
            Some(8.0),
            Some(1),
            Some(1),
            Some("高剂量X线/R01.jpg"),
            &options,
            Some(&data_root),
        )
        .unwrap();
        assert_eq!(result["ok"], json!(true));
        assert_eq!(result["vertebra"], json!("L3"));
        assert_eq!(result["subject"], json!("S01"));
        assert_eq!(result["series"], json!("低剂量X线序列"));
        assert_eq!(result["frame"], json!("f0001.png"));
        assert_eq!(result["image_size"], json!([240, 200]));
        assert_eq!(result["template"]["version"], json!(1));
        assert_eq!(result["template"]["source_image"], json!("高剂量X线/R01.jpg"));
        assert_eq!(result["initial"]["cx"], json!(112.0));
        assert_eq!(result["diagnostics"]["contour_samples"], json!(80));
        assert_eq!(result["diagnostics"]["endplate_samples"], json!(20));
        assert_eq!(result["diagnostics"]["coarse_evaluations"], json!(625));

        let candidate = result["candidate"].as_object().unwrap();
        let mut keys: Vec<&str> = candidate.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "angle_deg",
                "cx",
                "cy",
                "input_mode",
                "lam",
                "phi_deg",
                "sign",
                "template_source",
                "template_version",
                "vertebra",
            ]
        );
        assert_eq!(result["candidate"]["input_mode"], json!("fit"));
        assert_eq!(result["candidates"][0]["candidate"], result["candidate"]);
        let alternatives = result["alternatives"].as_array().unwrap();
        let candidates = result["candidates"].as_array().unwrap();
        assert_eq!(alternatives.len() + 1, candidates.len());
        assert!(candidates.len() <= 3);
        for alternative in alternatives {
            assert!(alternative["delta"].get("dx").is_some());
            assert!(alternative["delta"].get("dy").is_some());
            assert!(alternative["delta"].get("lam_ratio").is_some());
            assert!(alternative["delta"].get("dphi_deg").is_some());
        }
        assert!(result["score"].as_f64().unwrap() > result["initial_score"].as_f64().unwrap());

        // Candidate must be directly consumable by resolve_candidate.
        let session = Session::new(data_root.join("S01")).unwrap();
        let template = session.template("L3").unwrap();
        let resolved = resolve_candidate(&result["candidate"], template, "test").unwrap();
        assert_eq!(resolved["vertebra"], json!("L3"));
        assert_eq!(resolved["template_version"], json!(1));
    }

    #[test]
    fn validation_errors_are_reported_before_io() {
        let options = FitOptions::default();
        let err = fit_template(
            "S01",
            "low",
            "f0001.png",
            "L9",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            &options,
            None,
        )
        .unwrap_err();
        assert_eq!(err, "unknown vertebra: L9");

        let candidate = json!("not-an-object");
        let err = fit_template(
            "S01",
            "low",
            "f0001.png",
            "L3",
            Some(&candidate),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            &options,
            None,
        )
        .unwrap_err();
        assert_eq!(err, "candidate must be an object");

        let err = fit_template(
            "S01",
            "low",
            "f0001.png",
            "L3",
            None,
            Some(1.0),
            Some(2.0),
            Some(1.0),
            None,
            None,
            None,
            None,
            &options,
            None,
        )
        .unwrap_err();
        assert_eq!(
            err,
            "provide candidate or explicit cx/cy/lam/phi_deg (missing phi_deg)"
        );
    }

    #[test]
    fn candidate_override_and_max_candidates_and_determinism() {
        let (_dir, data_root) = make_fixture();
        let candidate = json!({
            "vertebra": "L3",
            "cx": 112,
            "cy": 104,
            "lam": 1.05,
            "phi_deg": 8.0,
            "sign": 1,
            "template_version": 1,
            "template_source": "高剂量X线/R01.jpg"
        });
        let options = FitOptions {
            max_candidates: 2,
            invert: Some(false),
            ..Default::default()
        };
        let first = fit_template(
            "S01",
            "低剂量X线序列",
            "f0001.png",
            "L3",
            Some(&candidate),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            &options,
            Some(&data_root),
        )
        .unwrap();
        let second = fit_template(
            "S01",
            "低剂量X线序列",
            "f0001.png",
            "L3",
            Some(&candidate),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            &options,
            Some(&data_root),
        )
        .unwrap();
        assert_eq!(first, second);
        assert!(first["candidates"].as_array().unwrap().len() <= 2);
        assert!(first["alternatives"].as_array().unwrap().len() <= 1);

        // Clamp max_candidates to the supported 1..=5 range.
        let clamped = fit_template(
            "S01",
            "低剂量X线序列",
            "f0001.png",
            "L3",
            Some(&candidate),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            &FitOptions {
                max_candidates: 99,
                invert: Some(false),
                ..Default::default()
            },
            Some(&data_root),
        )
        .unwrap();
        assert!(clamped["candidates"].as_array().unwrap().len() <= 5);
        assert!(clamped["alternatives"].as_array().unwrap().len() <= 4);
    }
}
