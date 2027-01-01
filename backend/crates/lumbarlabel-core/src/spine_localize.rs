//! Deterministic global lumbar vertebra localization (port of prototype B).
//!
//! The algorithm only uses the target image pixels, the active template
//! geometry and the template source-image dimensions. It never reads frame
//! annotations or ground-truth coordinates.
//!
//! Pipeline:
//! 1. Grayscale preprocessing (Gaussian, CLAHE, Sobel, saturated gradient).
//! 2. Body mask + Euclidean distance transform gating + automatic polarity.
//! 3. Multi-scale / multi-angle global contour gradient matching (coarse).
//! 4. Spatial/orientation NMS + weak source-frame framing prior.
//! 5. Chain DP over L1..S1 allowing missing levels.
//! 6. Full-resolution bounded Powell refinement (independent + 2 joint passes).
//! 7. Optional overlay preview PNG.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Cursor;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::time::Instant;

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use ndarray::Array2;
use serde_json::{json, Map, Value};

use crate::geometry;
use crate::imaging::{apply_clahe, load_gray};
use crate::json_util::{json_f64, json_f64_opt, json_i64, round4, round6};
use crate::mcp_data::{resolve_frame, resolve_series, resolve_subject};
use crate::models::{Template, VERTEBRAE};
use crate::session::Session;

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Options for [`locate_vertebrae`].
#[derive(Debug, Clone)]
pub struct LocateOptions {
    /// Only return / need these vertebrae (the full chain is still used for
    /// detection). `None` returns every available template level.
    pub vertebrae: Option<Vec<String>>,
    /// Whether to include per-level alternative candidates.
    pub include_alternatives: bool,
    /// Maximum number of alternatives per level (default 5).
    pub max_alternatives: usize,
}

impl Default for LocateOptions {
    fn default() -> Self {
        Self {
            vertebrae: None,
            include_alternatives: false,
            max_alternatives: 5,
        }
    }
}

/// Deterministic global localization for one subject/series/frame.
pub fn locate_vertebrae(
    subject_name: &str,
    series_name: &str,
    frame_name: &str,
    data_root: Option<&Path>,
    options: &LocateOptions,
    output_path: Option<&Path>,
) -> Result<Value, String> {
    let started = Instant::now();
    if let Some(levels) = &options.vertebrae {
        for level in levels {
            if !VERTEBRAE.contains(&level.as_str()) {
                return Err(format!("unknown vertebra: {level}"));
            }
        }
    }
    let root = resolve_subject(subject_name, data_root).map_err(|err| err.to_string())?;
    let entry = resolve_series(&root, series_name)?;
    let image_path = resolve_frame(&entry, frame_name)?;

    let gray_array = load_gray(&image_path)?;
    let (h, w) = gray_array.dim();
    if h == 0 || w == 0 {
        return Err("image has zero size".to_string());
    }
    let gray: Vec<f32> = gray_array.iter().copied().collect();

    let session = Session::new(&root).map_err(|err| err.to_string())?;
    let mut warnings: Vec<String> = Vec::new();
    let mut templates: BTreeMap<String, Template> = BTreeMap::new();
    for level in VERTEBRAE {
        if let Some(template) = session.template(level) {
            templates.insert(level.to_string(), template.clone());
        }
    }
    if templates.is_empty() {
        return Err(format!(
            "对象 {} 没有可用模板",
            root.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        ));
    }

    // Source image dimensions for the scale hint lam0 = target_h / source_h.
    let first_source = VERTEBRAE
        .iter()
        .find_map(|level| templates.get(*level).map(|t| t.source_image.clone()))
        .unwrap_or_default();
    let source_size = resolve_source_dimensions(&root, &first_source);
    let source_h = match source_size {
        Some((_sw, sh)) if sh > 0 => sh as f64,
        _ => {
            warnings.push(format!(
                "模板源图 '{}' 尺寸不可用，假设源图高度 2874",
                first_source
            ));
            2874.0
        }
    };

    let geoms = build_level_geoms(&templates, source_h, &mut warnings);
    let outcome = run_core(
        &gray,
        w,
        h,
        &geoms,
        source_h,
        &mut warnings,
        options,
    )?;

    // Filter requested vertices.
    let wanted: Option<BTreeSet<String>> = options.vertebrae.as_ref().map(|items| {
        items
            .iter()
            .map(|item| item.to_string())
            .collect::<BTreeSet<_>>()
    });
    let is_wanted = |level: &str| match &wanted {
        Some(set) => set.contains(level),
        None => true,
    };

    // Add warnings for missing requested levels.
    if let Some(set) = &wanted {
        for level in VERTEBRAE {
            if set.contains(level) && !outcome.selected.contains_key(level) {
                let already = warnings
                    .iter()
                    .any(|w| w.starts_with(&format!("{level}:")));
                if !already {
                    warnings.push(format!(
                        "{level}: 未选出候选（缺少模板、位于视野外或证据不足）"
                    ));
                }
            }
        }
    }

    let mut candidates_json: Vec<Value> = Vec::new();
    for level in VERTEBRAE {
        if !is_wanted(level) {
            continue;
        }
        let Some(geom) = geoms.get(level) else {
            continue;
        };
        let Some(placement) = outcome.selected.get(level) else {
            continue;
        };
        candidates_json.push(placement_to_value(level, geom, placement));
    }

    let mut alternatives_json = Map::new();
    if options.include_alternatives {
        let max_alts = options.max_alternatives;
        for level in VERTEBRAE {
            if !is_wanted(level) {
                continue;
            }
            let Some(geom) = geoms.get(level) else {
                continue;
            };
            let mut rows: Vec<Value> = Vec::new();
            if max_alts > 0 {
                if let Some(pool) = outcome.pools.get(level) {
                    let selected_coarse = outcome.selected_coarse.get(level);
                    for cand in pool {
                        if rows.len() >= max_alts {
                            break;
                        }
                        if let Some(sel) = selected_coarse {
                            if cand.x == sel.x
                                && cand.y == sel.y
                                && cand.lam == sel.lam
                                && cand.phi == sel.phi
                            {
                                continue;
                            }
                        }
                        rows.push(coarse_to_value(level, geom, cand));
                    }
                }
            }
            alternatives_json.insert(level.to_string(), Value::Array(rows));
        }
    }

    // Optional preview overlay.
    if let Some(path) = output_path {
        let filtered: Vec<(&str, &LevelGeom, &RefinedPlacement)> = VERTEBRAE
            .iter()
            .filter(|level| is_wanted(level))
            .filter_map(|level| {
                let geom = geoms.get(*level)?;
                let placement = outcome.selected.get(*level)?;
                Some((*level, geom, placement))
            })
            .collect();
        render_preview(&gray, w, h, &filtered, path)?;
    }

    let template_version = geoms
        .values()
        .next()
        .map(|geom| geom.version)
        .unwrap_or(1);
    let template_source = geoms
        .values()
        .next()
        .map(|geom| geom.source_image.clone())
        .unwrap_or_default();

    let elapsed_ms = started.elapsed().as_millis() as u64;

    let mut root_map = Map::new();
    root_map.insert("ok".to_string(), Value::Bool(true));
    root_map.insert(
        "subject".to_string(),
        Value::String(
            root.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ),
    );
    root_map.insert("series".to_string(), Value::String(entry.name.clone()));
    root_map.insert(
        "frame".to_string(),
        Value::String(
            image_path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| frame_name.to_string()),
        ),
    );
    root_map.insert(
        "image_size".to_string(),
        Value::Array(vec![json_i64(w as i64), json_i64(h as i64)]),
    );
    root_map.insert(
        "polarity".to_string(),
        json_i64(outcome.polarity as i64),
    );
    root_map.insert("elapsed_ms".to_string(), json_i64(elapsed_ms as i64));
    root_map.insert(
        "template_version".to_string(),
        json_i64(template_version as i64),
    );
    root_map.insert(
        "template_source".to_string(),
        Value::String(template_source),
    );
    root_map.insert("candidates".to_string(), Value::Array(candidates_json));
    root_map.insert(
        "alternatives".to_string(),
        Value::Object(alternatives_json),
    );
    if let Some(anchor) = &outcome.level_anchor {
        root_map.insert("level_anchor".to_string(), anchor.clone());
    }
    if let Some(conf) = outcome.offset_confidence {
        root_map.insert("offset_confidence".to_string(), json_f64(round4(conf)));
    }
    if let Some(s1) = &outcome.s1_classification {
        root_map.insert("s1_classification".to_string(), s1.clone());
    }
    root_map.insert(
        "warnings".to_string(),
        Value::Array(
            warnings
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
    );
    Ok(Value::Object(root_map))
}

// ---------------------------------------------------------------------------
// Parameters
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Params {
    sigma0: f64,
    clahe_clip: f64,
    clahe_grid: usize,
    mref_pct: f64,
    mref_scale: f64,
    lam_factors: [f64; 4],
    phi_lo: i32,
    phi_hi: i32,
    phi_step: i32,
    dt_factor: f64,
    local_radius: usize,
    max_per_map: usize,
    topk: usize,
    nms_radius_rel: f64,
    max_per_cluster: usize,
    phi_sep: f64,
    lam_sep: f64,
    endplate_k: f64,
    frame_prior_w: f64,
    frame_prior_sigma: f64,
    // pair / DP
    w_pair: f64,
    w_pos: f64,
    sigma_pos_rel: f64,
    sigma_pos_min: f64,
    w_lam: f64,
    sigma_lam: f64,
    w_phi: f64,
    sigma_phi: f64,
    skip_cost: f64,
    // refine
    refine_pos_rad_coarse: f64,
    refine_phi_rad: f64,
    refine_lam_rel: f64,
    joint_passes: usize,
    refine_w_pair: f64,
    powell_xtol: f64,
    powell_ftol: f64,
    powell_maxiter: usize,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            sigma0: 3.0,
            clahe_clip: 2.0,
            clahe_grid: 8,
            mref_pct: 80.0,
            mref_scale: 0.5,
            lam_factors: [0.85, 0.95, 1.05, 1.15],
            phi_lo: -75,
            phi_hi: 75,
            phi_step: 15,
            dt_factor: 1.5,
            local_radius: 5,
            max_per_map: 25,
            topk: 400,
            nms_radius_rel: 36.0,
            max_per_cluster: 3,
            phi_sep: 20.0,
            lam_sep: 0.10,
            endplate_k: 1.0,
            frame_prior_w: 0.25,
            frame_prior_sigma: 0.10,
            w_pair: 0.25,
            w_pos: 1.0,
            sigma_pos_rel: 0.10,
            sigma_pos_min: 4.0,
            w_lam: 0.3,
            sigma_lam: 0.10,
            w_phi: 0.15,
            sigma_phi: 15.0,
            skip_cost: 0.40,
            refine_pos_rad_coarse: 3.0,
            refine_phi_rad: 18.0,
            refine_lam_rel: 0.12,
            joint_passes: 2,
            refine_w_pair: 0.20,
            powell_xtol: 0.02,
            powell_ftol: 1e-5,
            powell_maxiter: 160,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PairCfg {
    w_pair: f64,
    w_pos: f64,
    sigma_pos_rel: f64,
    sigma_pos_min: f64,
    w_lam: f64,
    sigma_lam: f64,
    w_phi: f64,
    sigma_phi: f64,
}

impl Params {
    fn pair_cfg(&self) -> PairCfg {
        PairCfg {
            w_pair: self.w_pair,
            w_pos: self.w_pos,
            sigma_pos_rel: self.sigma_pos_rel,
            sigma_pos_min: self.sigma_pos_min,
            w_lam: self.w_lam,
            sigma_lam: self.sigma_lam,
            w_phi: self.w_phi,
            sigma_phi: self.sigma_phi,
        }
    }

    fn refine_pair_cfg(&self) -> PairCfg {
        let mut cfg = self.pair_cfg();
        cfg.w_pair = self.refine_w_pair;
        cfg
    }
}

// ---------------------------------------------------------------------------
// Template geometry
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SampleGeom {
    rel: Vec<[f32; 2]>,
    norm: Vec<[f32; 2]>,
    w: Vec<f32>,
    rmax: f64,
}

#[derive(Debug, Clone)]
struct LevelGeom {
    level: String,
    raw_contour: Vec<[f64; 2]>,
    endplate_arc: Vec<[f64; 2]>,
    centroid: [f64; 2],
    angle_deg: f64,
    linear_size: f64,
    sign: i32,
    source_image: String,
    version: i32,
    coarse: SampleGeom,
    full: SampleGeom,
    src_y_norm: f64,
}

fn resample_contour(raw: &[[f64; 2]], n: usize) -> Vec<[f32; 2]> {
    if n == 0 || raw.is_empty() {
        return Vec::new();
    }
    if n == 1 {
        return vec![[raw[0][0] as f32, raw[0][1] as f32]];
    }
    let count = raw.len();
    let mut cumulative = Vec::with_capacity(count + 1);
    cumulative.push(0.0f64);
    let mut total = 0.0f64;
    for i in 0..count {
        let p = raw[i];
        let q = raw[(i + 1) % count];
        total += (q[0] - p[0]).hypot(q[1] - p[1]);
        cumulative.push(total);
    }
    if total <= 1e-9 {
        return vec![[raw[0][0] as f32, raw[0][1] as f32]; n];
    }
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        let s = total * (k as f64) / (n as f64);
        let idx = cumulative
            .partition_point(|&value| value < s)
            .saturating_sub(1)
            .min(count - 1);
        let start = cumulative[idx];
        let end = cumulative[idx + 1];
        let len = end - start;
        let t = if len > 1e-12 {
            ((s - start) / len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let p = raw[idx];
        let q = raw[(idx + 1) % count];
        out.push([
            (p[0] + (q[0] - p[0]) * t) as f32,
            (p[1] + (q[1] - p[1]) * t) as f32,
        ]);
    }
    out
}

fn build_sample_geom(
    raw_contour: &[[f64; 2]],
    centroid: [f64; 2],
    endplate_arc: &[[f64; 2]],
    linear_size: f64,
    n: usize,
    endplate_k: f64,
) -> SampleGeom {
    let contour = resample_contour(raw_contour, n);
    let len = contour.len();
    let mut rel = Vec::with_capacity(len);
    let mut norm = Vec::with_capacity(len);
    for i in 0..len {
        let p = contour[i];
        let prev = contour[(i + len - 1) % len];
        let next = contour[(i + 1) % len];
        rel.push([
            (p[0] as f64 - centroid[0]) as f32,
            (p[1] as f64 - centroid[1]) as f32,
        ]);
        let tang_x = next[0] - prev[0];
        let tang_y = next[1] - prev[1];
        let mut nx = tang_y;
        let mut ny = -tang_x;
        let norm_len = ((nx as f64) * (nx as f64) + (ny as f64) * (ny as f64)).sqrt() + 1e-9;
        nx = (nx as f64 / norm_len) as f32;
        ny = (ny as f64 / norm_len) as f32;
        norm.push([nx, ny]);
    }
    // Force outward normals.
    let mut mean_dot = 0.0f64;
    for i in 0..len {
        mean_dot += (norm[i][0] as f64) * (rel[i][0] as f64)
            + (norm[i][1] as f64) * (rel[i][1] as f64);
    }
    if len > 0 && mean_dot / (len as f64) < 0.0 {
        for item in norm.iter_mut() {
            item[0] = -item[0];
            item[1] = -item[1];
        }
    }
    let mut weights = vec![1.0f32; len];
    if endplate_k > 0.0 && endplate_arc.len() >= 2 && len > 0 {
        let lin = if linear_size > 0.0 { linear_size } else { 220.0 };
        let limit = 0.03 * lin;
        let limit2 = limit * limit;
        for i in 0..len {
            let p = contour[i];
            let mut best2 = f64::INFINITY;
            for a in endplate_arc {
                let dx = p[0] as f64 - a[0];
                let dy = p[1] as f64 - a[1];
                let d2 = dx * dx + dy * dy;
                if d2 < best2 {
                    best2 = d2;
                }
            }
            if best2 < limit2 {
                weights[i] += endplate_k as f32;
            }
        }
    }
    let sum: f32 = weights.iter().copied().sum();
    if sum > 0.0 {
        for item in weights.iter_mut() {
            *item /= sum;
        }
    }
    let rmax = rel
        .iter()
        .map(|p| ((p[0] as f64).powi(2) + (p[1] as f64).powi(2)).sqrt())
        .fold(0.0f64, f64::max);
    SampleGeom {
        rel,
        norm,
        w: weights,
        rmax,
    }
}

fn build_level_geoms(
    templates: &BTreeMap<String, Template>,
    source_h: f64,
    warnings: &mut Vec<String>,
) -> BTreeMap<String, LevelGeom> {
    let params = Params::default();
    let mut geoms = BTreeMap::new();
    for level in VERTEBRAE {
        let Some(template) = templates.get(level) else {
            warnings.push(format!(
                "{level}: 无可用模板，将不定位该层"
            ));
            continue;
        };
        if template.contour.len() < 3 {
            warnings.push(format!(
                "{level}: 模板轮廓点少于 3，已跳过"
            ));
            continue;
        }
        let raw_contour: Vec<[f64; 2]> = template.contour.clone();
        let centroid = template.centroid;
        let endplate_arc: Vec<[f64; 2]> = template.endplate.arc_points.clone();
        let linear_size = if template.linear_size_px > 0.0 {
            template.linear_size_px
        } else {
            let area = geometry::polygon_area(&template.contour).abs();
            area.max(1e-9).sqrt()
        };
        let coarse = build_sample_geom(
            &raw_contour,
            centroid,
            &endplate_arc,
            linear_size,
            32,
            params.endplate_k,
        );
        let full = build_sample_geom(
            &raw_contour,
            centroid,
            &endplate_arc,
            linear_size,
            64,
            params.endplate_k,
        );
        let src_y = if source_h > 0.0 {
            centroid[1] / source_h
        } else {
            0.5
        };
        geoms.insert(
            level.to_string(),
            LevelGeom {
                level: level.to_string(),
                raw_contour,
                endplate_arc,
                centroid,
                angle_deg: template.endplate.angle_deg,
                linear_size,
                sign: template.endplate.sign,
                source_image: template.source_image.clone(),
                version: template.version,
                coarse,
                full,
                src_y_norm: src_y,
            },
        );
    }
    geoms
}

fn resolve_source_dimensions(root: &Path, source_image: &str) -> Option<(u32, u32)> {
    if source_image.trim().is_empty() {
        return None;
    }
    let normalized = source_image.replace('\\', "/");
    let candidates = [
        root.join(source_image),
        root.join(&normalized),
    ];
    for path in candidates.iter() {
        if path.is_file() {
            if let Ok(dims) = image::image_dimensions(path) {
                if dims.0 > 0 && dims.1 > 0 {
                    return Some(dims);
                }
            }
        }
    }
    let source_name = Path::new(&normalized)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if source_name.is_empty() {
        return None;
    }
    for entry in crate::series::scan_subject(root) {
        for image_path in entry.images {
            let file_name = image_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if file_name == source_name {
                if let Ok(dims) = image::image_dimensions(&image_path) {
                    if dims.0 > 0 && dims.1 > 0 {
                        return Some(dims);
                    }
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Low-level numeric helpers
// ---------------------------------------------------------------------------

fn reflect101(index: i32, len: i32) -> usize {
    if len <= 1 {
        return 0;
    }
    let period = 2 * (len - 1);
    let mut value = index % period;
    if value < 0 {
        value += period;
    }
    if value >= len {
        value = period - value;
    }
    value as usize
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

fn gaussian_blur_u8(src: &[u8], w: usize, h: usize, sigma: f64) -> Vec<u8> {
    if w == 0 || h == 0 || sigma <= 1e-9 {
        return src.to_vec();
    }
    // Python cv2.GaussianBlur operates on the original uint8 image with
    // ksize=0: for CV_8U OpenCV uses ksize = cvRound(sigma*6 + 1) | 1.
    let ksize = ((sigma * 6.0 + 1.0).round_ties_even() as i32).max(1) | 1;
    let radius = ksize / 2;
    let mut kernel = Vec::with_capacity((2 * radius + 1) as usize);
    let mut sum = 0.0f64;
    for i in -radius..=radius {
        let value = (-(i as f64 * i as f64) / (2.0 * sigma * sigma)).exp();
        kernel.push(value as f64);
        sum += value;
    }
    for value in kernel.iter_mut() {
        *value /= sum;
    }
    let r = radius as usize;
    let mut horizontal = vec![0.0f64; w * h];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let dst = &mut horizontal[y * w..(y + 1) * w];
        for x in 0..w {
            let mut acc = 0.0f64;
            for (tap, &weight) in kernel.iter().enumerate() {
                let sx = reflect101(x as i32 + tap as i32 - r as i32, w as i32);
                acc += row[sx] as f64 * weight;
            }
            dst[x] = acc;
        }
    }
    let mut output = vec![0u8; w * h];
    for y in 0..h {
        let dst = &mut output[y * w..(y + 1) * w];
        for x in 0..w {
            let mut acc = 0.0f64;
            for (tap, &weight) in kernel.iter().enumerate() {
                let sy = reflect101(y as i32 + tap as i32 - r as i32, h as i32);
                acc += horizontal[sy * w + x] * weight;
            }
            dst[x] = acc.round_ties_even().clamp(0.0, 255.0) as u8;
        }
    }
    output
}

fn sobel_normalized_preprocess(
    gray: &[f32],
    w: usize,
    h: usize,
    sigma: f64,
    params: &Params,
) -> (Vec<f32>, Vec<f32>) {
    let gray_u8: Vec<u8> = gray
        .iter()
        .map(|value| value.round_ties_even().clamp(0.0, 255.0) as u8)
        .collect();
    let blurred = gaussian_blur_u8(&gray_u8, w, h, sigma);
    let arr = match Array2::from_shape_vec((h, w), blurred) {
        Ok(array) => array,
        Err(_) => return (vec![0.0f32; w * h], vec![0.0f32; w * h]),
    };
    let clahe = apply_clahe(&arr, params.clahe_clip, params.clahe_grid);
    let xf: Vec<f32> = clahe.iter().map(|&v| v as f32).collect();

    let mut xm1 = vec![0usize; w];
    let mut xp1 = vec![0usize; w];
    let mut ym1 = vec![0usize; h];
    let mut yp1 = vec![0usize; h];
    for x in 0..w {
        xm1[x] = reflect101(x as i32 - 1, w as i32);
        xp1[x] = reflect101(x as i32 + 1, w as i32);
    }
    for y in 0..h {
        ym1[y] = reflect101(y as i32 - 1, h as i32);
        yp1[y] = reflect101(y as i32 + 1, h as i32);
    }

    let mut gx = vec![0.0f32; w * h];
    let mut gy = vec![0.0f32; w * h];
    let mut mag = vec![0.0f32; w * h];
    for y in 0..h {
        let row = y * w;
        let r_top = ym1[y] * w;
        let r_bot = yp1[y] * w;
        for x in 0..w {
            let xl = xm1[x];
            let xr = xp1[x];
            // Matches cv2.Sobel(ksize=3) correlation convention.
            let gxx = xf[r_top + xr]
                + 2.0 * xf[row + xr]
                + xf[r_bot + xr]
                - xf[r_top + xl]
                - 2.0 * xf[row + xl]
                - xf[r_bot + xl];
            let gyy = xf[r_bot + xl]
                + 2.0 * xf[r_bot + x]
                + xf[r_bot + xr]
                - xf[r_top + xl]
                - 2.0 * xf[r_top + x]
                - xf[r_top + xr];
            let idx = row + x;
            gx[idx] = gxx;
            gy[idx] = gyy;
            mag[idx] = (gxx * gxx + gyy * gyy).sqrt();
        }
    }

    let mut sorted_mag = mag.clone();
    let mref = (percentile_f32(&mut sorted_mag, params.mref_pct) * params.mref_scale).max(1e-3)
        as f32;
    let mut out_x = vec![0.0f32; w * h];
    let mut out_y = vec![0.0f32; w * h];
    for i in 0..w * h {
        let m = mag[i];
        let wmag = m / (m + mref);
        let inv = 1.0 / (m + 1e-6);
        out_x[i] = gx[i] * inv * wmag;
        out_y[i] = gy[i] * inv * wmag;
    }
    (out_x, out_y)
}

// ---------------------------------------------------------------------------
// Body mask and distance transform
// ---------------------------------------------------------------------------

fn binary_open_square(mask: &[bool], w: usize, h: usize, radius: i32) -> Vec<bool> {
    if w == 0 || h == 0 || radius <= 0 {
        return mask.to_vec();
    }
    let r = radius;
    let mut horizontal = vec![false; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut all = true;
            for dx in -r..=r {
                let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                if !mask[row + sx] {
                    all = false;
                    break;
                }
            }
            horizontal[row + x] = all;
        }
    }
    let mut eroded = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut all = true;
            for dy in -r..=r {
                let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                if !horizontal[sy * w + x] {
                    all = false;
                    break;
                }
            }
            eroded[y * w + x] = all;
        }
    }
    let mut hdil = vec![false; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut any = false;
            for dx in -r..=r {
                let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                if eroded[row + sx] {
                    any = true;
                    break;
                }
            }
            hdil[row + x] = any;
        }
    }
    let mut out = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut any = false;
            for dy in -r..=r {
                let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                if hdil[sy * w + x] {
                    any = true;
                    break;
                }
            }
            out[y * w + x] = any;
        }
    }
    out
}

fn largest_component_8(mask: &[bool], w: usize, h: usize) -> Option<Vec<bool>> {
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
        None
    } else {
        Some(labels.iter().map(|&l| l == best_label).collect())
    }
}

fn fill_holes(mask: &[bool], w: usize, h: usize) -> Vec<bool> {
    let n = w * h;
    if n == 0 {
        return Vec::new();
    }
    let mut visited = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    // cv2.floodFill default connectivity is 4.
    for x in 0..w {
        for y in [0usize, h - 1] {
            let idx = y * w + x;
            if !mask[idx] && !visited[idx] {
                visited[idx] = true;
                stack.push(idx);
            }
        }
    }
    for y in 0..h {
        for x in [0usize, w - 1] {
            let idx = y * w + x;
            if !mask[idx] && !visited[idx] {
                visited[idx] = true;
                stack.push(idx);
            }
        }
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

fn dt1d(f: &[f64], out: &mut [f64]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut v = vec![0usize; n];
    let mut z = vec![0.0f64; n + 1];
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    for q in 1..n {
        loop {
            let qf = q as f64;
            let vkf = v[k] as f64;
            let s = ((f[q] + qf * qf) - (f[v[k]] + vkf * vkf)) / (2.0 * (qf - vkf));
            if s <= z[k] && k > 0 {
                k -= 1;
            } else {
                if s <= z[k] && k == 0 {
                    // Should not normally happen; keep envelope valid.
                }
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f64::INFINITY;
                break;
            }
        }
    }
    k = 0;
    for q in 0..n {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let d = q as f64 - v[k] as f64;
        out[q] = d * d + f[v[k]];
    }
}

fn distance_transform_edt(mask: &[bool], w: usize, h: usize) -> Vec<f32> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let inf = 1e15f64;
    let mut rows = vec![0.0f64; w * h];
    let mut f = vec![0.0f64; w.max(h)];
    let mut out = vec![0.0f64; w.max(h)];
    for y in 0..h {
        for x in 0..w {
            f[x] = if mask[y * w + x] { inf } else { 0.0 };
        }
        dt1d(&f[..w], &mut out[..w]);
        rows[y * w..(y + 1) * w].copy_from_slice(&out[..w]);
    }
    let mut result = vec![0.0f32; w * h];
    for x in 0..w {
        for y in 0..h {
            f[y] = rows[y * w + x];
        }
        dt1d(&f[..h], &mut out[..h]);
        for y in 0..h {
            result[y * w + x] = out[y].max(0.0).sqrt() as f32;
        }
    }
    result
}

struct BodyResult {
    mask: Vec<bool>,
    dt: Vec<f32>,
    bg: usize,
}

fn body_region(gray: &[f32], w: usize, h: usize) -> BodyResult {
    let mut hist = [0.0f64; 256];
    for &v in gray {
        let bin = v.round_ties_even().clamp(0.0, 255.0) as usize;
        hist[bin] += 1.0;
    }
    let mut hs = [0.0f64; 256];
    for i in 0..256 {
        let mut acc = 0.0f64;
        for j in -3i32..=3 {
            let idx = i as i32 + j;
            if idx >= 0 && idx < 256 {
                acc += hist[idx as usize];
            }
        }
        hs[i] = acc / 7.0;
    }
    let mut bg = 0usize;
    let mut best = f64::NEG_INFINITY;
    for (i, &value) in hs.iter().enumerate() {
        if value > best {
            best = value;
            bg = i;
        }
    }
    let mut mask = vec![false; w * h];
    for (i, &v) in gray.iter().enumerate() {
        if (v - bg as f32).abs() > 18.0 {
            mask[i] = true;
        }
    }
    let b = 8usize.min(h / 8).min(w / 8);
    if b > 0 {
        for y in 0..b {
            for x in 0..w {
                mask[y * w + x] = false;
                mask[(h - 1 - y) * w + x] = false;
            }
        }
        for y in 0..h {
            for x in 0..b {
                mask[y * w + x] = false;
                mask[y * w + (w - 1 - x)] = false;
            }
        }
    }
    let opened = binary_open_square(&mask, w, h, 3);
    let Some(largest) = largest_component_8(&opened, w, h) else {
        let dt = distance_transform_edt(&opened, w, h);
        return BodyResult {
            mask: opened,
            dt,
            bg,
        };
    };
    let filled = fill_holes(&largest, w, h);
    let dt = distance_transform_edt(&filled, w, h);
    BodyResult {
        mask: filled,
        dt,
        bg,
    }
}

// ---------------------------------------------------------------------------
// Downsampling (area interpolation)
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Coarse candidate generation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct CoarseCand {
    score: f64,
    x: f64,
    y: f64,
    lam: f64,
    phi: f64,
}

fn max_filter_square(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let n = w * h;
    if n == 0 || radius == 0 {
        return src.to_vec();
    }
    let cval = -1e9f32;
    let win = 2 * radius + 1;
    let mut horizontal = vec![0.0f32; n];
    let mut padded = vec![cval; w + 2 * radius];
    let mut deque: Vec<usize> = Vec::with_capacity(w + 2 * radius);
    for y in 0..h {
        let src_row = &src[y * w..(y + 1) * w];
        padded[..radius].fill(cval);
        padded[radius..radius + w].copy_from_slice(src_row);
        padded[radius + w..].fill(cval);
        deque.clear();
        let mut head = 0usize;
        let stride = w + 2 * radius;
        for i in 0..stride {
            let v = padded[i];
            while deque.len() > head && padded[deque[deque.len() - 1]] <= v {
                deque.pop();
            }
            deque.push(i);
            if deque[head] + win <= i {
                head += 1;
            }
            if i + 1 >= win {
                horizontal[y * w + (i + 1 - win)] = padded[deque[head]];
            }
        }
    }
    let mut out = vec![0.0f32; n];
    let mut col = vec![cval; h + 2 * radius];
    let stride = h + 2 * radius;
    for x in 0..w {
        col[..radius].fill(cval);
        for y in 0..h {
            col[radius + y] = horizontal[y * w + x];
        }
        col[radius + h..].fill(cval);
        deque.clear();
        let mut head = 0usize;
        for i in 0..stride {
            let v = col[i];
            while deque.len() > head && col[deque[deque.len() - 1]] <= v {
                deque.pop();
            }
            deque.push(i);
            if deque[head] + win <= i {
                head += 1;
            }
            if i + 1 >= win {
                out[(i + 1 - win) * w + x] = col[deque[head]];
            }
        }
    }
    out
}

fn score_map_valid(
    gxd: &[f32],
    gyd: &[f32],
    dw: usize,
    dh: usize,
    tpl: &SampleGeom,
    lam: f64,
    phi_deg: f64,
    ds: usize,
    polarity: f32,
    dt_coarse: &[f32],
    min_dt: f64,
) -> Vec<f32> {
    let mut acc = vec![0.0f32; dw * dh];
    let rad = (phi_deg as f64).to_radians();
    let c = rad.cos() as f32;
    let s = rad.sin() as f32;
    let n = tpl.rel.len();
    let mut ox = Vec::with_capacity(n);
    let mut oy = Vec::with_capacity(n);
    let mut off_x = Vec::with_capacity(n);
    let mut off_y = Vec::with_capacity(n);
    let scale = (lam / ds as f64) as f32;
    let mut nn_x = Vec::with_capacity(n);
    let mut nn_y = Vec::with_capacity(n);
    for i in 0..n {
        let rx = tpl.rel[i][0];
        let ry = tpl.rel[i][1];
        let fx = (rx * c - ry * s) * scale;
        let fy = (rx * s + ry * c) * scale;
        off_x.push(fx);
        off_y.push(fy);
        ox.push(fx.round_ties_even() as i32);
        oy.push(fy.round_ties_even() as i32);
        let nx = tpl.norm[i][0];
        let ny = tpl.norm[i][1];
        nn_x.push(nx * c - ny * s);
        nn_y.push(nx * s + ny * c);
    }
    for i in 0..n {
        let sx = tpl.w[i] * polarity * nn_x[i];
        let sy = tpl.w[i] * polarity * nn_y[i];
        let shift_x = ox[i];
        let shift_y = oy[i];
        let x0 = 0i32.max(-shift_x);
        let x1 = (dw as i32).min(dw as i32 - shift_x);
        let y0 = 0i32.max(-shift_y);
        let y1 = (dh as i32).min(dh as i32 - shift_y);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let len = (x1 - x0) as usize;
        for y in y0..y1 {
            let sy_idx = (y + shift_y) as usize;
            let src_start = sy_idx * dw + (x0 + shift_x) as usize;
            let dst_start = y as usize * dw + x0 as usize;
            let gx_row = &gxd[src_start..src_start + len];
            let gy_row = &gyd[src_start..src_start + len];
            let acc_row = &mut acc[dst_start..dst_start + len];
            for j in 0..len {
                acc_row[j] += sx * gx_row[j] + sy * gy_row[j];
            }
        }
    }

    // Bounding box requiring the whole contour inside the coarse image.
    let mut min_ox = f32::INFINITY;
    let mut max_ox = f32::NEG_INFINITY;
    let mut min_oy = f32::INFINITY;
    let mut max_oy = f32::NEG_INFINITY;
    for i in 0..n {
        min_ox = min_ox.min(off_x[i]);
        max_ox = max_ox.max(off_x[i]);
        min_oy = min_oy.min(off_y[i]);
        max_oy = max_oy.max(off_y[i]);
    }
    let xmin = (-(min_ox as f64)).floor() as i32 + 1;
    let xmax = ((dw as f64 - 1.0) - max_ox as f64).ceil() as i32;
    let ymin = (-(min_oy as f64)).floor() as i32 + 1;
    let ymax = ((dh as f64 - 1.0) - max_oy as f64).ceil() as i32;
    let xs = 0i32.max(xmin);
    let xe = (dw as i32).min(xmax + 1);
    let ys = 0i32.max(ymin);
    let ye = (dh as i32).min(ymax + 1);
    if xs >= xe || ys >= ye {
        acc.fill(-1e9);
        return acc;
    }
    for y in 0..dh {
        let row = y * dw;
        if y < ys as usize || y >= ye as usize {
            acc[row..row + dw].fill(-1e9);
            continue;
        }
        for x in 0..dw {
            let idx = row + x;
            if x < xs as usize || x >= xe as usize || dt_coarse[idx] as f64 <= min_dt {
                acc[idx] = -1e9;
            }
        }
    }
    acc
}

#[allow(clippy::too_many_arguments)]
fn generate_level_candidates(
    geom: &LevelGeom,
    gxd: &[f32],
    gyd: &[f32],
    dt_coarse: &[f32],
    dw: usize,
    dh: usize,
    ds: usize,
    lam0: f64,
    polarity: f32,
    img_h: usize,
    params: &Params,
) -> (Vec<CoarseCand>, Vec<CoarseCand>) {
    let tpl = &geom.coarse;
    let mut pool: Vec<CoarseCand> = Vec::new();
    let mut phi = params.phi_lo;
    let phi_values: Vec<f64> = {
        let mut values = Vec::new();
        while phi <= params.phi_hi {
            values.push(phi as f64);
            phi += params.phi_step;
        }
        values
    };
    for &lf in params.lam_factors.iter() {
        let lam = lam0 * lf;
        let min_dt = tpl.rmax * lam * params.dt_factor;
        for &phi_value in &phi_values {
            let acc = score_map_valid(
                gxd,
                gyd,
                dw,
                dh,
                tpl,
                lam,
                phi_value,
                ds,
                polarity,
                dt_coarse,
                min_dt,
            );
            let maxf = max_filter_square(&acc, dw, dh, params.local_radius);
            let mut peaks: Vec<(f32, usize, usize)> = Vec::new();
            for y in 0..dh {
                let row = y * dw;
                for x in 0..dw {
                    let idx = row + x;
                    let value = acc[idx];
                    if value > -1e8 && value == maxf[idx] {
                        peaks.push((value, x, y));
                    }
                }
            }
            if peaks.is_empty() {
                continue;
            }
            peaks.sort_by(|a, b| b.0.total_cmp(&a.0));
            peaks.truncate(params.max_per_map);
            for (value, px, py) in peaks {
                let x = (px * ds) as f64;
                let y = (py * ds) as f64;
                // Raw candidate scores are kept free of the source-framing prior;
                // the prior is applied inside the multi-hypothesis DP instead.
                pool.push(CoarseCand {
                    score: value as f64,
                    x,
                    y,
                    lam,
                    phi: phi_value,
                });
            }
        }
    }
    let raw_pool = nms_candidates(pool.clone(), params, lam0);
    // Legacy pool: apply the source-framing prior before NMS, preserving the
    // previous single-chain behavior for oblique frames where raw NMS can drop
    // the true upper-lumbar candidates. It is added as one extra hypothesis.
    let mut legacy_pool = pool;
    if params.frame_prior_w > 0.0 && img_h > 0 {
        for cand in legacy_pool.iter_mut() {
            let dev = (cand.y / img_h as f64) - geom.src_y_norm;
            cand.score -= params.frame_prior_w
                * 0.5
                * (dev / params.frame_prior_sigma).powi(2);
        }
    }
    let legacy = nms_candidates(legacy_pool, params, lam0);
    (raw_pool, legacy)
}

fn nms_candidates(
    mut pool: Vec<CoarseCand>,
    params: &Params,
    lam0: f64,
) -> Vec<CoarseCand> {
    pool.sort_by(|a, b| b.score.total_cmp(&a.score));
    let nms_radius = params.nms_radius_rel * lam0;
    let r2 = nms_radius * nms_radius;
    let mut kept: Vec<CoarseCand> = Vec::new();
    let mut clusters: Vec<(f64, f64, usize)> = Vec::new();
    for cand in pool {
        let mut cl_idx: Option<usize> = None;
        for (idx, cluster) in clusters.iter().enumerate() {
            let dx = cand.x - cluster.0;
            let dy = cand.y - cluster.1;
            if dx * dx + dy * dy < r2 {
                cl_idx = Some(idx);
                break;
            }
        }
        if let Some(idx) = cl_idx {
            if clusters[idx].2 >= params.max_per_cluster {
                continue;
            }
            let mut ok = true;
            for k in &kept {
                let dx = cand.x - k.x;
                let dy = cand.y - k.y;
                if dx * dx + dy * dy >= r2 {
                    continue;
                }
                let dphi = (((cand.phi - k.phi + 180.0).rem_euclid(360.0)) - 180.0).abs();
                if dphi >= params.phi_sep {
                    continue;
                }
                let lam_ratio = (cand.lam.max(1e-9) / k.lam.max(1e-9)).ln().abs();
                if lam_ratio >= params.lam_sep {
                    continue;
                }
                ok = false;
                break;
            }
            if !ok {
                continue;
            }
            clusters[idx].2 += 1;
        } else {
            clusters.push((cand.x, cand.y, 1));
        }
        kept.push(cand);
        if kept.len() >= params.topk {
            break;
        }
    }
    kept
}

// ---------------------------------------------------------------------------
// Pairwise cost and DP
// ---------------------------------------------------------------------------

fn pairwise_cost_vals(
    ax: f64,
    ay: f64,
    alam: f64,
    aphi: f64,
    bx: f64,
    by: f64,
    blam: f64,
    bphi: f64,
    ci: [f64; 2],
    cj: [f64; 2],
    cfg: &PairCfg,
) -> f64 {
    let lam = 0.5 * (alam + blam);
    let ang = 0.5 * (aphi + bphi).to_radians();
    let (c, s) = (ang.cos(), ang.sin());
    let d = [cj[0] - ci[0], cj[1] - ci[1]];
    let ex = lam * (c * d[0] - s * d[1]);
    let ey = lam * (s * d[0] + c * d[1]);
    let rx = (bx - ax) - ex;
    let ry = (by - ay) - ey;
    let sig_p = (cfg.sigma_pos_rel * 300.0 * lam).max(cfg.sigma_pos_min);
    let cpos = 0.5 * (rx * rx + ry * ry) / (sig_p * sig_p);
    let cl = 0.5
        * ((blam.max(1e-6) / alam.max(1e-6)).ln() / cfg.sigma_lam).powi(2);
    let dphi = ((bphi - aphi + 180.0).rem_euclid(360.0)) - 180.0;
    let cang = 0.5 * (dphi / cfg.sigma_phi).powi(2);
    cfg.w_pair * (cfg.w_pos * cpos + cfg.w_lam * cl + cfg.w_phi * cang)
}

struct DpCostTable {
    /// `costs[k][kk]` is a row-major matrix `j * prev_len + i` of pairwise
    /// costs between a candidate `i` at level `kk` and candidate `j` at `k`.
    costs: Vec<Vec<Option<Vec<f64>>>>,
}

impl DpCostTable {
    fn build(
        geoms: &BTreeMap<String, LevelGeom>,
        pools: &BTreeMap<String, Vec<CoarseCand>>,
        params: &Params,
    ) -> Self {
        let cfg = params.pair_cfg();
        let l_count = VERTEBRAE.len();
        let mut costs: Vec<Vec<Option<Vec<f64>>>> = (0..l_count)
            .map(|_| (0..l_count).map(|_| None).collect())
            .collect();
        for k in 0..l_count {
            let Some(geom_k) = geoms.get(VERTEBRAE[k]) else {
                continue;
            };
            let Some(cur) = pools.get(VERTEBRAE[k]) else {
                continue;
            };
            if cur.is_empty() {
                continue;
            }
            for kk in 0..k {
                let Some(geom_kk) = geoms.get(VERTEBRAE[kk]) else {
                    continue;
                };
                let Some(prev) = pools.get(VERTEBRAE[kk]) else {
                    continue;
                };
                if prev.is_empty() {
                    continue;
                }
                let mut matrix = vec![0.0f64; prev.len() * cur.len()];
                for (j, cj) in cur.iter().enumerate() {
                    let base = j * prev.len();
                    for (i, ci) in prev.iter().enumerate() {
                        matrix[base + i] = pairwise_cost_vals(
                            ci.x,
                            ci.y,
                            ci.lam,
                            ci.phi,
                            cj.x,
                            cj.y,
                            cj.lam,
                            cj.phi,
                            geom_kk.centroid,
                            geom_k.centroid,
                            &cfg,
                        );
                    }
                }
                costs[k][kk] = Some(matrix);
            }
        }
        Self { costs }
    }
}

fn dp_select_core(
    geoms: &BTreeMap<String, LevelGeom>,
    pools: &BTreeMap<String, Vec<CoarseCand>>,
    params: &Params,
    table: Option<&DpCostTable>,
    prior: Option<(usize, f64, f64)>,
) -> (BTreeMap<String, CoarseCand>, f64) {
    let cfg = params.pair_cfg();
    let levels: Vec<&str> = VERTEBRAE.iter().copied().collect();
    let l_count = levels.len();
    let mut dp: Vec<Vec<f64>> = vec![Vec::new(); l_count];
    let mut back: Vec<Vec<Option<(usize, usize)>>> = vec![Vec::new(); l_count];

    for k in 0..l_count {
        let Some(geom_k) = geoms.get(levels[k]) else {
            continue;
        };
        let Some(cur) = pools.get(levels[k]) else {
            continue;
        };
        if cur.is_empty() {
            continue;
        }
        let unary: Vec<f64> = cur
            .iter()
            .map(|cand| {
                let mut value = cand.score;
                if let Some((img_h, spacing_norm, offset_levels)) = prior {
                    let src_y = geom_k.src_y_norm + offset_levels * spacing_norm;
                    let dev = cand.y / img_h as f64 - src_y;
                    value -= params.frame_prior_w
                        * 0.5
                        * (dev / params.frame_prior_sigma).powi(2);
                }
                value
            })
            .collect();
        let mut dp_k = vec![0.0f64; cur.len()];
        let mut back_k: Vec<Option<(usize, usize)>> = vec![None; cur.len()];
        for (j, cj) in cur.iter().enumerate() {
            let mut best_prev = 0.0f64;
            let mut bp: Option<(usize, usize)> = None;
            for kk in 0..k {
                let Some(geom_kk) = geoms.get(levels[kk]) else {
                    continue;
                };
                let Some(prev) = pools.get(levels[kk]) else {
                    continue;
                };
                if prev.is_empty() || dp[kk].len() != prev.len() {
                    continue;
                }
                let gap = k - kk - 1;
                let skip_pen = params.skip_cost * gap as f64;
                let mut best_v = f64::NEG_INFINITY;
                let mut best_i = 0usize;
                if let Some(tbl) = table {
                    if let Some(matrix) = tbl.costs[k][kk].as_ref() {
                        let base = j * prev.len();
                        for i in 0..prev.len() {
                            let value = dp[kk][i] - matrix[base + i] - skip_pen;
                            if value > best_v {
                                best_v = value;
                                best_i = i;
                            }
                        }
                    }
                } else {
                    for (i, ci) in prev.iter().enumerate() {
                        let cost = pairwise_cost_vals(
                            ci.x,
                            ci.y,
                            ci.lam,
                            ci.phi,
                            cj.x,
                            cj.y,
                            cj.lam,
                            cj.phi,
                            geom_kk.centroid,
                            geom_k.centroid,
                            &cfg,
                        );
                        let value = dp[kk][i] - cost - skip_pen;
                        if value > best_v {
                            best_v = value;
                            best_i = i;
                        }
                    }
                }
                if best_v > best_prev {
                    best_prev = best_v;
                    bp = Some((kk, best_i));
                }
            }
            dp_k[j] = best_prev + unary[j];
            back_k[j] = bp;
        }
        dp[k] = dp_k;
        back[k] = back_k;
    }

    let mut best_total = -1e18f64;
    let mut end: Option<(usize, usize)> = None;
    for k in 0..l_count {
        if dp[k].is_empty() {
            continue;
        }
        let mut best_j = 0usize;
        let mut best_val = dp[k][0];
        for (j, &value) in dp[k].iter().enumerate() {
            if value > best_val {
                best_val = value;
                best_j = j;
            }
        }
        if best_val > best_total {
            best_total = best_val;
            end = Some((k, best_j));
        }
    }

    let mut selected = BTreeMap::new();
    if let Some((mut k, mut j)) = end {
        loop {
            let level = levels[k];
            if let Some(pool) = pools.get(level) {
                if let Some(cand) = pool.get(j) {
                    selected.insert(level.to_string(), cand.clone());
                }
            }
            let Some((prev_k, prev_j)) = back[k][j] else {
                break;
            };
            k = prev_k;
            j = prev_j;
        }
    }
    (selected, best_total)
}

#[cfg(test)]
fn dp_select(
    geoms: &BTreeMap<String, LevelGeom>,
    pools: &BTreeMap<String, Vec<CoarseCand>>,
    params: &Params,
) -> BTreeMap<String, CoarseCand> {
    dp_select_core(geoms, pools, params, None, None).0
}

// ---------------------------------------------------------------------------
// Full-resolution unary score and refinement
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn unary_score_full(
    gx: &[f32],
    gy: &[f32],
    w: usize,
    h: usize,
    tpl: &SampleGeom,
    cx: f64,
    cy: f64,
    lam: f64,
    phi_deg: f64,
    polarity: f64,
) -> f64 {
    if w < 2 || h < 2 {
        return 0.0;
    }
    let rad = phi_deg.to_radians();
    let c = rad.cos();
    let s = rad.sin();
    let max_x = (w as f64 - 1.001).max(0.0);
    let max_y = (h as f64 - 1.001).max(0.0);
    let mut total = 0.0f64;
    for i in 0..tpl.rel.len() {
        let rx = tpl.rel[i][0] as f64;
        let ry = tpl.rel[i][1] as f64;
        let ox = (rx * c - ry * s) * lam;
        let oy = (rx * s + ry * c) * lam;
        let xs = (cx + ox).clamp(0.0, max_x);
        let ys = (cy + oy).clamp(0.0, max_y);
        let x0 = xs.floor() as usize;
        let y0 = ys.floor() as usize;
        let x1 = (x0 + 1).min(w - 1);
        let y1 = (y0 + 1).min(h - 1);
        let fx = xs - x0 as f64;
        let fy = ys - y0 as f64;
        let i00 = y0 * w + x0;
        let i01 = y0 * w + x1;
        let i10 = y1 * w + x0;
        let i11 = y1 * w + x1;
        let bilinear = |field: &[f32]| -> f64 {
            let a00 = field[i00] as f64;
            let a01 = field[i01] as f64;
            let a10 = field[i10] as f64;
            let a11 = field[i11] as f64;
            (a00 * (1.0 - fx) + a01 * fx) * (1.0 - fy)
                + (a10 * (1.0 - fx) + a11 * fx) * fy
        };
        let gxv = bilinear(gx);
        let gyv = bilinear(gy);
        let nx = tpl.norm[i][0] as f64;
        let ny = tpl.norm[i][1] as f64;
        let nnx = nx * c - ny * s;
        let nny = nx * s + ny * c;
        let proj = polarity * (gxv * nnx + gyv * nny);
        total += proj * tpl.w[i] as f64;
    }
    total
}

fn line_for_search(x0: &[f64; 4], alpha: &[f64; 4], lb: &[f64; 4], ub: &[f64; 4]) -> (f64, f64) {
    let mut lmin = f64::NEG_INFINITY;
    let mut lmax = f64::INFINITY;
    for j in 0..4 {
        let a = alpha[j];
        if a == 0.0 {
            continue;
        }
        let low = (lb[j] - x0[j]) / a;
        let high = (ub[j] - x0[j]) / a;
        let (jmin, jmax) = if a > 0.0 { (low, high) } else { (high, low) };
        lmin = lmin.max(jmin);
        lmax = lmax.min(jmax);
    }
    if lmax >= lmin {
        (lmin, lmax)
    } else {
        (0.0, 0.0)
    }
}

fn minimize_scalar_bounded<F: FnMut(f64) -> f64>(
    func: &mut F,
    x1: f64,
    x2: f64,
    xatol: f64,
    maxiter: usize,
) -> (f64, f64) {
    if x1 == x2 {
        return (func(x1), x1);
    }
    let (a_start, b_start) = if x1 <= x2 { (x1, x2) } else { (x2, x1) };
    let sqrt_eps = 2.2e-16f64.sqrt();
    let golden_mean = 0.5 * (3.0 - 5.0f64.sqrt());
    let mut a = a_start;
    let mut b = b_start;
    let mut fulc = a + golden_mean * (b - a);
    let mut nfc = fulc;
    let mut xf = fulc;
    let mut rat = 0.0f64;
    let mut e = 0.0f64;
    let mut x = xf;
    let mut fx = func(x);
    let mut num = 1usize;
    let mut ffulc = fx;
    let mut fnfc = fx;
    let mut fu;
    let mut xm = 0.5 * (a + b);
    let mut tol1 = sqrt_eps * xf.abs() + xatol / 3.0;
    let mut tol2 = 2.0 * tol1;
    while (xf - xm).abs() > (tol2 - 0.5 * (b - a)) {
        let mut golden = true;
        if e.abs() > tol1 {
            golden = false;
            let r = (xf - nfc) * (fx - ffulc);
            let q = (xf - fulc) * (fx - fnfc);
            let mut p = (xf - fulc) * q - (xf - nfc) * r;
            let mut q2 = 2.0 * (q - r);
            if q2 > 0.0 {
                p = -p;
            }
            q2 = q2.abs();
            let r2 = e;
            e = rat;
            if q2 > 0.0
                && p.abs() < (0.5 * q2 * r2).abs()
                && p > q2 * (a - xf)
                && p < q2 * (b - xf)
            {
                rat = p / q2;
                x = xf + rat;
                if (x - a) < tol2 || (b - x) < tol2 {
                    let sign = (xm - xf).signum()
                        + if xm - xf == 0.0 { 1.0 } else { 0.0 };
                    let sign = if sign == 0.0 { 1.0 } else { sign };
                    rat = tol1 * sign;
                }
            } else {
                golden = true;
            }
        }
        if golden {
            e = if xf >= xm { a - xf } else { b - xf };
            rat = golden_mean * e;
        }
        let si = if rat < 0.0 { -1.0 } else { 1.0 };
        x = xf + si * rat.abs().max(tol1);
        fu = func(x);
        num += 1;
        if fu <= fx {
            if x >= xf {
                a = xf;
            } else {
                b = xf;
            }
            fulc = nfc;
            ffulc = fnfc;
            nfc = xf;
            fnfc = fx;
            xf = x;
            fx = fu;
        } else {
            if x < xf {
                a = x;
            } else {
                b = x;
            }
            if fu <= fnfc || nfc == xf {
                fulc = nfc;
                ffulc = fnfc;
                nfc = x;
                fnfc = fu;
            } else if fu <= ffulc || fulc == xf || fulc == nfc {
                fulc = x;
                ffulc = fu;
            }
        }
        xm = 0.5 * (a + b);
        tol1 = sqrt_eps * xf.abs() + xatol / 3.0;
        tol2 = 2.0 * tol1;
        if num >= maxiter {
            break;
        }
    }
    (fx, xf)
}

#[allow(clippy::too_many_arguments)]
fn linesearch_powell<F: FnMut(&[f64; 4]) -> f64>(
    func: &mut F,
    p: &[f64; 4],
    xi: &[f64; 4],
    xtol: f64,
    lb: &[f64; 4],
    ub: &[f64; 4],
    fval: Option<f64>,
) -> (f64, [f64; 4], [f64; 4]) {
    if !xi.iter().any(|v| *v != 0.0) {
        let value = fval.unwrap_or_else(|| func(p));
        return (value, *p, *xi);
    }
    let (lmin, lmax) = line_for_search(p, xi, lb, ub);
    let mut scalar = |alpha: f64| -> f64 {
        let mut q = *p;
        for j in 0..4 {
            q[j] += alpha * xi[j];
        }
        func(&q)
    };
    let (fun, alpha) = minimize_scalar_bounded(&mut scalar, lmin, lmax, xtol, 500);
    let mut disp = [0.0f64; 4];
    let mut new_x = *p;
    for j in 0..4 {
        disp[j] = alpha * xi[j];
        new_x[j] = (p[j] + disp[j]).clamp(lb[j], ub[j]);
    }
    (fun, new_x, disp)
}

#[allow(clippy::too_many_arguments)]
fn powell_minimize<F: FnMut(&[f64; 4]) -> f64>(
    func: &mut F,
    x0: &mut [f64; 4],
    lb: &[f64; 4],
    ub: &[f64; 4],
    xtol: f64,
    ftol: f64,
    maxiter: usize,
) -> f64 {
    let mut x = *x0;
    for j in 0..4 {
        x[j] = x[j].clamp(lb[j], ub[j]);
    }
    let mut fval = func(&x);
    let mut direc = [[0.0f64; 4]; 4];
    for i in 0..4 {
        direc[i][i] = 1.0;
    }
    let mut x1 = x;
    let mut iter = 0usize;
    while iter < maxiter {
        let fx = fval;
        let mut bigind = 0usize;
        let mut delta = 0.0f64;
        for i in 0..4 {
            let d1 = direc[i];
            let fx2 = fval;
            let (new_f, new_x, new_dir) =
                linesearch_powell(func, &x, &d1, xtol, lb, ub, Some(fval));
            fval = new_f;
            x = new_x;
            direc[i] = new_dir;
            if fx2 - fval > delta {
                delta = fx2 - fval;
                bigind = i;
            }
        }
        iter += 1;
        let bnd = ftol * (fx.abs() + fval.abs()) + 1e-20;
        if 2.0 * (fx - fval) <= bnd {
            break;
        }
        let mut direc1 = [0.0f64; 4];
        for j in 0..4 {
            direc1[j] = x[j] - x1[j];
        }
        x1 = x;
        let (_, lmax) = line_for_search(&x, &direc1, lb, ub);
        let scale = lmax.clamp(0.0, 1.0);
        let mut x2 = x;
        for j in 0..4 {
            x2[j] += scale * direc1[j];
        }
        let fx2 = func(&x2);
        if fx > fx2 {
            let mut t = 2.0 * (fx + fx2 - 2.0 * fval);
            let temp = fx - fval - delta;
            t *= temp * temp;
            let temp2 = fx - fx2;
            t -= delta * temp2 * temp2;
            if t < 0.0 {
                let (new_f, new_x, new_dir) =
                    linesearch_powell(func, &x, &direc1, xtol, lb, ub, Some(fval));
                fval = new_f;
                x = new_x;
                if new_dir.iter().any(|v| *v != 0.0) {
                    direc[bigind] = direc[3];
                    direc[3] = new_dir;
                }
            }
        }
    }
    *x0 = x;
    fval
}

#[derive(Debug, Clone)]
struct RefinedPlacement {
    cx: f64,
    cy: f64,
    lam: f64,
    phi_deg: f64,
    score: f64,
    /// Optional calibrated confidence override (used by the S1 tier model).
    confidence: Option<f64>,
}

struct CoreOutcome {
    polarity: i32,
    #[allow(dead_code)]
    lam0: f64,
    #[allow(dead_code)]
    scale: f64,
    #[allow(dead_code)]
    ds: usize,
    selected: BTreeMap<String, RefinedPlacement>,
    selected_coarse: BTreeMap<String, CoarseCand>,
    pools: BTreeMap<String, Vec<CoarseCand>>,
    level_anchor: Option<Value>,
    offset_confidence: Option<f64>,
    s1_classification: Option<Value>,
}

fn refine_selected(
    gx: &[f32],
    gy: &[f32],
    w: usize,
    h: usize,
    geoms: &BTreeMap<String, LevelGeom>,
    selected: &BTreeMap<String, CoarseCand>,
    lam0: f64,
    ds: usize,
    polarity: f64,
    params: &Params,
) -> BTreeMap<String, RefinedPlacement> {
    let mut cur: BTreeMap<String, RefinedPlacement> = BTreeMap::new();
    let mut levels_sel: Vec<String> = Vec::new();
    for level in VERTEBRAE {
        if let Some(cand) = selected.get(level) {
            if geoms.contains_key(level) {
                levels_sel.push(level.to_string());
                cur.insert(
                    level.to_string(),
                    RefinedPlacement {
                        cx: cand.x,
                        cy: cand.y,
                        lam: cand.lam,
                        phi_deg: cand.phi,
                        score: cand.score,
                        confidence: None,
                    },
                );
            }
        }
    }
    if levels_sel.is_empty() {
        return cur;
    }
    let pos_radius = params.refine_pos_rad_coarse * ds as f64;
    let lam_rel = params.refine_lam_rel;
    let phi_rad = params.refine_phi_rad;
    let bounds_for = |init: &RefinedPlacement| -> ([f64; 4], [f64; 4]) {
        let lam_lo = (lam0 * 0.72).max(init.lam * (1.0 - lam_rel)) * 100.0;
        let lam_hi = (lam0 * 1.28).min(init.lam * (1.0 + lam_rel)) * 100.0;
        let lo = [
            init.cx - pos_radius,
            init.cy - pos_radius,
            lam_lo,
            init.phi_deg - phi_rad,
        ];
        let hi = [
            init.cx + pos_radius,
            init.cy + pos_radius,
            lam_hi,
            init.phi_deg + phi_rad,
        ];
        (lo, hi)
    };

    // Pass 0: independent refinement per selected level.
    for level in &levels_sel {
        let geom = &geoms[level];
        let tpl = &geom.full;
        let init = cur[level].clone();
        let (lb, ub) = bounds_for(&init);
        let mut u0 = [init.cx, init.cy, init.lam * 100.0, init.phi_deg];
        let mut objective = |u: &[f64; 4]| -> f64 {
            -unary_score_full(
                gx,
                gy,
                w,
                h,
                tpl,
                u[0],
                u[1],
                u[2] / 100.0,
                u[3],
                polarity,
            )
        };
        powell_minimize(
            &mut objective,
            &mut u0,
            &lb,
            &ub,
            params.powell_xtol,
            params.powell_ftol,
            params.powell_maxiter,
        );
        let updated = RefinedPlacement {
            cx: u0[0],
            cy: u0[1],
            lam: u0[2] / 100.0,
            phi_deg: u0[3],
            score: 0.0,
            confidence: None,
        };
        let score = unary_score_full(
            gx,
            gy,
            w,
            h,
            tpl,
            updated.cx,
            updated.cy,
            updated.lam,
            updated.phi_deg,
            polarity,
        );
        cur.insert(
            level.clone(),
            RefinedPlacement {
                score,
                ..updated
            },
        );
    }

    let refine_cfg = params.refine_pair_cfg();
    for _pass in 0..params.joint_passes {
        for idx in 0..levels_sel.len() {
            let level = levels_sel[idx].clone();
            let geom = &geoms[&level];
            let tpl = &geom.full;
            let init = cur[&level].clone();
            let (lb, ub) = bounds_for(&init);
            let prev = if idx > 0 {
                let nb_level = levels_sel[idx - 1].clone();
                let nb = cur[&nb_level].clone();
                let nb_centroid = geoms[&nb_level].centroid;
                Some((nb_level, nb, nb_centroid))
            } else {
                None
            };
            let next = if idx + 1 < levels_sel.len() {
                let nb_level = levels_sel[idx + 1].clone();
                let nb = cur[&nb_level].clone();
                let nb_centroid = geoms[&nb_level].centroid;
                Some((nb_level, nb, nb_centroid))
            } else {
                None
            };
            let cur_centroid = geom.centroid;
            let mut u0 = [init.cx, init.cy, init.lam * 100.0, init.phi_deg];
            let mut objective = |u: &[f64; 4]| -> f64 {
                let lam = u[2] / 100.0;
                let us = unary_score_full(gx, gy, w, h, tpl, u[0], u[1], lam, u[3], polarity);
                let mut pen = 0.0f64;
                if let Some((ref nb_level, ref nb, nb_centroid)) = prev {
                    let _ = nb_level;
                    let c = nb;
                    pen += pairwise_cost_vals(
                        c.cx,
                        c.cy,
                        c.lam,
                        c.phi_deg,
                        u[0],
                        u[1],
                        lam,
                        u[3],
                        nb_centroid,
                        cur_centroid,
                        &refine_cfg,
                    );
                }
                if let Some((ref nb_level, ref nb, nb_centroid)) = next {
                    let _ = nb_level;
                    let c = nb;
                    pen += pairwise_cost_vals(
                        u[0],
                        u[1],
                        lam,
                        u[3],
                        c.cx,
                        c.cy,
                        c.lam,
                        c.phi_deg,
                        cur_centroid,
                        nb_centroid,
                        &refine_cfg,
                    );
                }
                -(us - pen)
            };
            powell_minimize(
                &mut objective,
                &mut u0,
                &lb,
                &ub,
                params.powell_xtol,
                params.powell_ftol,
                120,
            );
            let updated = RefinedPlacement {
                cx: u0[0],
                cy: u0[1],
                lam: u0[2] / 100.0,
                phi_deg: u0[3],
                score: 0.0,
                confidence: None,
            };
            let score = unary_score_full(
                gx, gy, w, h, tpl, updated.cx, updated.cy, updated.lam, updated.phi_deg, polarity,
            );
            cur.insert(
                level,
                RefinedPlacement {
                    score,
                    ..updated
                },
            );
        }
    }
    cur
}

// ---------------------------------------------------------------------------
// Whole-chain level anchoring (multi-hypothesis DP + anatomy cues)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ChainFeatures {
    n_levels: usize,
    unary_mean: f64,
    rib_anchor: Option<f64>,
    missing_lumbar: usize,
    missing_lumbar_visible: usize,
    has_l1: bool,
    has_l2: bool,
    has_l5: bool,
}

#[derive(Debug, Clone)]
struct ChainHypothesis {
    selected: BTreeMap<String, CoarseCand>,
    #[allow(dead_code)]
    dp_total: f64,
    dp_offsets: Vec<f64>,
    dp_shift_center: f64,
    features: ChainFeatures,
    anatomy_score: f64,
    chain_conf: f64,
    rank: usize,
    shift_vs_top_levels: i32,
    order_idx: usize,
    source_prior: bool,
}

fn template_mean_spacing_norm(
    geoms: &BTreeMap<String, LevelGeom>,
    lam0: f64,
    img_h: usize,
) -> f64 {
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for pair in ["L1", "L2", "L3", "L4", "L5"].windows(2) {
        if let (Some(a), Some(b)) = (geoms.get(pair[0]), geoms.get(pair[1])) {
            sum += b.centroid[1] - a.centroid[1];
            count += 1;
        }
    }
    if count == 0 || img_h == 0 {
        return 0.0;
    }
    let spacing_px = (sum / count as f64) * lam0;
    spacing_px / img_h as f64
}

fn chain_key(selected: &BTreeMap<String, CoarseCand>) -> Vec<(String, i64, i64)> {
    let mut key: Vec<(String, i64, i64)> = selected
        .iter()
        .map(|(level, cand)| {
            (
                level.clone(),
                (cand.x / 4.0).round() as i64,
                (cand.y / 4.0).round() as i64,
            )
        })
        .collect();
    key.sort();
    key
}

fn extrapolate_level(
    geoms: &BTreeMap<String, LevelGeom>,
    selected: &BTreeMap<String, CoarseCand>,
    target: &str,
) -> Option<(f64, f64, f64, f64)> {
    if let Some(c) = selected.get(target) {
        return Some((c.x, c.y, c.lam, c.phi));
    }
    if selected.is_empty() {
        return None;
    }
    let target_idx = VERTEBRAE.iter().position(|lv| *lv == target)?;
    let mut ref_lv: Option<&String> = None;
    let mut best_dist = usize::MAX;
    for lv in selected.keys() {
        let Some(idx) = VERTEBRAE.iter().position(|x| *x == lv.as_str()) else {
            continue;
        };
        let dist = idx.abs_diff(target_idx);
        let take = match ref_lv {
            None => true,
            Some(cur) => dist < best_dist || (dist == best_dist && lv.as_str() < cur.as_str()),
        };
        if take {
            best_dist = dist;
            ref_lv = Some(lv);
        }
    }
    let ref_lv = ref_lv?;
    let ref_geom = geoms.get(ref_lv.as_str())?;
    let target_geom = geoms.get(target)?;
    let ref_cand = selected.get(ref_lv)?;
    let rx = ref_cand.x;
    let ry = ref_cand.y;
    let rlam = ref_cand.lam;
    let rphi = ref_cand.phi;
    let d = [
        target_geom.centroid[0] - ref_geom.centroid[0],
        target_geom.centroid[1] - ref_geom.centroid[1],
    ];
    let th = rphi.to_radians();
    let (sn, cs) = (th.sin(), th.cos());
    let ex = rlam * (cs * d[0] - sn * d[1]);
    let ey = rlam * (sn * d[0] + cs * d[1]);
    Some((rx + ex, ry + ey, rlam, rphi))
}

fn bilinear_at(field: &[f32], w: usize, h: usize, x: f64, y: f64) -> f64 {
    if w < 2 || h < 2 || field.is_empty() {
        return 0.0;
    }
    let max_x = (w as f64 - 1.001).max(0.0);
    let max_y = (h as f64 - 1.001).max(0.0);
    let xs = x.clamp(0.0, max_x);
    let ys = y.clamp(0.0, max_y);
    let x0 = xs.floor() as usize;
    let y0 = ys.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = xs - x0 as f64;
    let fy = ys - y0 as f64;
    let i00 = y0 * w + x0;
    let i01 = y0 * w + x1;
    let i10 = y1 * w + x0;
    let i11 = y1 * w + x1;
    let a00 = field[i00] as f64;
    let a01 = field[i01] as f64;
    let a10 = field[i10] as f64;
    let a11 = field[i11] as f64;
    (a00 * (1.0 - fx) + a01 * fx) * (1.0 - fy)
        + (a10 * (1.0 - fx) + a11 * fx) * fy
}

fn lateral_energy_at(
    wmag: &[f32],
    w: usize,
    h: usize,
    body_mask: &[bool],
    geom: &LevelGeom,
    x: f64,
    y: f64,
    lam: f64,
    phi: f64,
) -> Option<f64> {
    if w < 2 || h < 2 {
        return None;
    }
    let l_size = geom.linear_size * lam;
    if l_size <= 1e-6 {
        return None;
    }
    let a = (geom.angle_deg + phi).to_radians();
    let (ux, uy) = (a.cos(), a.sin());
    let (vx, vy) = (-uy, ux);
    let max_x = w as f64 - 1.0;
    let max_y = h as f64 - 1.0;
    let mut ok_count = 0usize;
    let mut body_count = 0usize;
    let mut sum = 0.0f64;
    for pi in 0..25usize {
        let p = (-2.1 + 4.2 * pi as f64 / 24.0) * l_size;
        let ap = p.abs();
        if ap <= 0.55 * l_size || ap >= 2.1 * l_size {
            continue;
        }
        for qi in 0..9usize {
            let q = (-0.45 + 0.9 * qi as f64 / 8.0) * l_size;
            let xs = x + p * ux + q * vx;
            let ys = y + p * uy + q * vy;
            if xs < 0.0 || ys < 0.0 || xs >= max_x || ys >= max_y {
                continue;
            }
            ok_count += 1;
            let ix = xs as usize;
            let iy = ys as usize;
            if ix >= w || iy >= h || !body_mask[iy * w + ix] {
                continue;
            }
            body_count += 1;
            sum += bilinear_at(wmag, w, h, xs, ys);
        }
    }
    if ok_count < 10 || body_count < 5 {
        return None;
    }
    Some(sum / body_count as f64)
}

fn compute_chain_features(
    geoms: &BTreeMap<String, LevelGeom>,
    selected: &BTreeMap<String, CoarseCand>,
    wmag: &[f32],
    w: usize,
    h: usize,
    body_mask: &[bool],
    body_dt: &[f32],
) -> ChainFeatures {
    let n_levels = selected.len();
    let unary_mean = if n_levels > 0 {
        selected.values().map(|c| c.score).sum::<f64>() / n_levels as f64
    } else {
        0.0
    };
    let mut rib_anchor = None;
    // A rib/T12 anchor is only meaningful when the chain actually contains L1
    // (and at least three levels). If L1 is missing, extrapolating it upward
    // from lower lumbar levels lands in the thoracic/rib region and creates a
    // spurious high rib contrast that wrongly promotes truncated chains.
    if n_levels >= 3 && selected.contains_key("L1") {
        if let Some((x0, y0, lam0, phi0)) = extrapolate_level(geoms, selected, "L1") {
        if let (Some(l1_geom), Some(l2_geom)) = (geoms.get("L1"), geoms.get("L2")) {
            let le_l1 = lateral_energy_at(wmag, w, h, body_mask, l1_geom, x0, y0, lam0, phi0);
            let d = [
                l2_geom.centroid[0] - l1_geom.centroid[0],
                l2_geom.centroid[1] - l1_geom.centroid[1],
            ];
            let th = phi0.to_radians();
            let (sn, cs) = (th.sin(), th.cos());
            let ex = lam0 * (cs * d[0] - sn * d[1]);
            let ey = lam0 * (sn * d[0] + cs * d[1]);
            let mut above: Vec<Option<f64>> = Vec::new();
            for k in 1..=2 {
                let xt = x0 - k as f64 * ex;
                let yt = y0 - k as f64 * ey;
                if xt >= 0.0 && xt < w as f64 && yt >= 0.0 && yt < h as f64 {
                    above.push(lateral_energy_at(
                        wmag, w, h, body_mask, l1_geom, xt, yt, lam0, phi0,
                    ));
                } else {
                    above.push(None);
                }
            }
            let vals: Vec<f64> = above.into_iter().flatten().collect();
            if let Some(le1) = le_l1 {
                if !vals.is_empty() {
                    let mean_above = vals.iter().sum::<f64>() / vals.len() as f64;
                    rib_anchor = Some(mean_above - le1);
                }
            }
        }
        }
    }
    let mut missing_lumbar = 0usize;
    let mut missing_lumbar_visible = 0usize;
    for lv in ["L1", "L2", "L3", "L4", "L5"] {
        if selected.contains_key(lv) {
            continue;
        }
        missing_lumbar += 1;
        let Some((x, y, lam, _phi)) = extrapolate_level(geoms, selected, lv) else {
            continue;
        };
        let ix = x.round() as i64;
        let iy = y.round() as i64;
        if ix < 0 || iy < 0 || ix >= w as i64 || iy >= h as i64 {
            continue;
        }
        let idx = iy as usize * w + ix as usize;
        if !body_mask[idx] {
            continue;
        }
        if let Some(geom) = geoms.get(lv) {
            if body_dt[idx] as f64 > geom.coarse.rmax * lam * 0.9 {
                missing_lumbar_visible += 1;
            }
        }
    }
    ChainFeatures {
        n_levels,
        unary_mean,
        rib_anchor,
        missing_lumbar,
        missing_lumbar_visible,
        has_l1: selected.contains_key("L1"),
        has_l2: selected.contains_key("L2"),
        has_l5: selected.contains_key("L5"),
    }
}

fn anatomy_chain_score(f: &ChainFeatures) -> f64 {
    let rb = f.rib_anchor.unwrap_or(0.0);
    rb + 0.5 * f.unary_mean
        // Penalize dropping any visible lumbar level (truncated/fragmented
        // chains), while levels genuinely outside the field stay unpenalized.
        - 0.02 * f.missing_lumbar_visible as f64
        + 0.05 * (f.n_levels as f64 / 6.0)
}

// ---------------------------------------------------------------------------
// S1 specialized scoring / prior / tiered classification (prototype B)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct S1Template {
    rel: Vec<[f32; 2]>,
    norm: Vec<[f32; 2]>,
    w_full: Vec<f32>,
    w_ep: Vec<f32>,
    w_ant: Vec<f32>,
    ep_mask: Vec<bool>,
    rmax: f64,
    linear_size: f64,
}

fn point_to_polyline_dist(p: [f64; 2], poly: &[[f64; 2]]) -> f64 {
    if poly.is_empty() {
        return f64::INFINITY;
    }
    if poly.len() == 1 {
        return (p[0] - poly[0][0]).hypot(p[1] - poly[0][1]);
    }
    let mut best = f64::INFINITY;
    for seg in poly.windows(2) {
        let a = seg[0];
        let b = seg[1];
        let abx = b[0] - a[0];
        let aby = b[1] - a[1];
        let l2 = abx * abx + aby * aby + 1e-9;
        let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / l2).clamp(0.0, 1.0);
        let qx = a[0] + t * abx;
        let qy = a[1] + t * aby;
        let d = (p[0] - qx).hypot(p[1] - qy);
        if d < best {
            best = d;
        }
    }
    best
}

fn local_frame_points(points: &[[f64; 2]], centroid: [f64; 2], angle_deg: f64) -> Vec<[f64; 2]> {
    let a = angle_deg.to_radians();
    let (sn, cs) = (a.sin(), a.cos());
    points
        .iter()
        .map(|p| {
            let rx = p[0] - centroid[0];
            let ry = p[1] - centroid[1];
            [rx * cs + ry * sn, -rx * sn + ry * cs]
        })
        .collect()
}

fn build_s1_template(geom: &LevelGeom) -> Option<S1Template> {
    let n = 64usize;
    if geom.raw_contour.len() < 3 {
        return None;
    }
    let contour = resample_contour(&geom.raw_contour, n);
    let len = contour.len();
    let centroid = geom.centroid;
    let mut rel = Vec::with_capacity(len);
    let mut norm = Vec::with_capacity(len);
    for i in 0..len {
        let p = contour[i];
        let prev = contour[(i + len - 1) % len];
        let next = contour[(i + 1) % len];
        rel.push([
            (p[0] as f64 - centroid[0]) as f32,
            (p[1] as f64 - centroid[1]) as f32,
        ]);
        let tang_x = next[0] - prev[0];
        let tang_y = next[1] - prev[1];
        let mut nx = tang_y as f64;
        let mut ny = -(tang_x as f64);
        let nl = (nx * nx + ny * ny).sqrt() + 1e-9;
        nx /= nl;
        ny /= nl;
        norm.push([nx as f32, ny as f32]);
    }
    let mut mean_dot = 0.0f64;
    for i in 0..len {
        mean_dot += norm[i][0] as f64 * rel[i][0] as f64
            + norm[i][1] as f64 * rel[i][1] as f64;
    }
    if len > 0 && (mean_dot / len as f64) < 0.0 {
        for item in norm.iter_mut() {
            item[0] = -item[0];
            item[1] = -item[1];
        }
    }
    let l_size = if geom.linear_size > 0.0 {
        geom.linear_size
    } else {
        220.0
    };
    let arc = &geom.endplate_arc;
    let mut ep_mask = vec![false; len];
    if arc.len() >= 2 && len > 0 {
        let tol = (0.035 * l_size).max(2.5 * (2.0 * std::f64::consts::PI * l_size * 0.3 / n as f64));
        for (i, p) in contour.iter().enumerate() {
            let pf = [p[0] as f64, p[1] as f64];
            let d = point_to_polyline_dist(pf, arc);
            ep_mask[i] = d <= tol;
        }
    }
    let raw_local = local_frame_points(&geom.raw_contour, centroid, geom.angle_deg);
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in &raw_local {
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    let w_loc = (max_x - min_x).max(1e-6);
    let h_loc = (max_y - min_y).max(1e-6);
    let xc = 0.5 * (max_x + min_x);
    let yc = 0.5 * (max_y + min_y);
    let xmin = xc - 0.5 * w_loc;
    let ymin = yc - 0.5 * h_loc;
    let res_local: Vec<[f64; 2]> = rel
        .iter()
        .map(|p| {
            let rx = p[0] as f64;
            let ry = p[1] as f64;
            let a = geom.angle_deg.to_radians();
            let (sn, cs) = (a.sin(), a.cos());
            [rx * cs + ry * sn, -rx * sn + ry * cs]
        })
        .collect();
    let mut ant_mask = vec![false; len];
    for i in 0..len {
        let xl = res_local[i][0];
        let yl = res_local[i][1];
        ant_mask[i] = xl < xmin + 0.30 * w_loc && !ep_mask[i] && yl < ymin + 0.85 * h_loc;
    }
    let mut w_full = vec![1.0f32; len];
    for i in 0..len {
        if ep_mask[i] {
            w_full[i] += 1.0;
        }
    }
    let norm_sum = |weights: &mut [f32]| {
        let sum: f32 = weights.iter().copied().sum();
        if sum > 0.0 {
            for v in weights.iter_mut() {
                *v /= sum;
            }
        }
    };
    norm_sum(&mut w_full);
    let mut w_ep = vec![0.0f32; len];
    for i in 0..len {
        if ep_mask[i] {
            w_ep[i] = 1.0;
        }
    }
    norm_sum(&mut w_ep);
    let mut w_ant = vec![0.0f32; len];
    for i in 0..len {
        if ant_mask[i] {
            w_ant[i] = 1.0;
        }
    }
    norm_sum(&mut w_ant);
    let rmax = rel
        .iter()
        .map(|p| ((p[0] as f64).powi(2) + (p[1] as f64).powi(2)).sqrt())
        .fold(0.0f64, f64::max);
    Some(S1Template {
        rel,
        norm,
        w_full,
        w_ep,
        w_ant,
        ep_mask,
        rmax,
        linear_size: l_size,
    })
}

#[allow(clippy::too_many_arguments)]
fn s1_pose_scores(
    gx: &[f32],
    gy: &[f32],
    w: usize,
    h: usize,
    tpl: &S1Template,
    cx: f64,
    cy: f64,
    lam: f64,
    phi_deg: f64,
    polarity: f64,
) -> (f64, f64, f64) {
    if w < 2 || h < 2 {
        return (0.0, 0.0, 0.0);
    }
    let rad = phi_deg.to_radians();
    let (sn, cs) = (rad.sin(), rad.cos());
    let mut full = 0.0f64;
    let mut ep = 0.0f64;
    let mut ant = 0.0f64;
    for i in 0..tpl.rel.len() {
        let rx = tpl.rel[i][0] as f64;
        let ry = tpl.rel[i][1] as f64;
        let ox = (rx * cs - ry * sn) * lam;
        let oy = (rx * sn + ry * cs) * lam;
        let xs = cx + ox;
        let ys = cy + oy;
        let gxv = bilinear_at(gx, w, h, xs, ys);
        let gyv = bilinear_at(gy, w, h, xs, ys);
        let nx = tpl.norm[i][0] as f64;
        let ny = tpl.norm[i][1] as f64;
        let nnx = nx * cs - ny * sn;
        let nny = nx * sn + ny * cs;
        let proj = polarity * (gxv * nnx + gyv * nny);
        full += proj * tpl.w_full[i] as f64;
        ep += proj * tpl.w_ep[i] as f64;
        ant += proj * tpl.w_ant[i] as f64;
    }
    (full, ep, ant)
}

#[derive(Debug, Clone, Copy, Default)]
struct S1PriorTerms {
    pos: f64,
    lam: f64,
    angle: f64,
    ratio: f64,
    total: f64,
}

fn s1_geometry_prior(
    geoms: &BTreeMap<String, LevelGeom>,
    refined: &BTreeMap<String, RefinedPlacement>,
    cx: f64,
    cy: f64,
    lam: f64,
    phi: f64,
) -> Option<S1PriorTerms> {
    let l5 = refined.get("L5")?;
    let s1_geom = geoms.get("S1")?;
    let l5_geom = geoms.get("L5")?;
    let l4 = refined.get("L4");
    let l4_geom = geoms.get("L4");
    let d = [
        s1_geom.centroid[0] - l5_geom.centroid[0],
        s1_geom.centroid[1] - l5_geom.centroid[1],
    ];
    let base_s1 = s1_geom.angle_deg;
    let base_l5 = l5_geom.angle_deg;
    let ang_s1 = base_s1 + phi;
    let ang_l5 = base_l5 + l5.phi_deg;
    let dang = geometry::wrap_deg(ang_s1 - ang_l5);
    let target_dang = base_s1 - base_l5;
    let ph = phi.to_radians();
    let (sn, cs) = (ph.sin(), ph.cos());
    let exp_dx = lam * (cs * d[0] - sn * d[1]);
    let exp_dy = lam * (sn * d[0] + cs * d[1]);
    let obs_dx = cx - l5.cx;
    let obs_dy = cy - l5.cy;
    let dist_obs = obs_dx.hypot(obs_dy);
    let (ratio_tpl, ratio_obs, sig_ratio) = match (l4, l4_geom) {
        (Some(l4p), Some(l4g)) => {
            let d45 = (l5.cx - l4p.cx).hypot(l5.cy - l4p.cy);
            let tpl_d45 = (l5_geom.centroid[0] - l4g.centroid[0])
                .hypot(l5_geom.centroid[1] - l4g.centroid[1]);
            // Template geometric ratio |cS1-cL5| / |cL5-cL4| (= 0.949).
            let tpl_ratio = d[0].hypot(d[1]) / tpl_d45.max(1e-6);
            let ratio_obs = dist_obs / d45.max(1e-6);
            (tpl_ratio, ratio_obs, 0.15)
        }
        _ => (1.0, 1.0, 0.15),
    };
    let sig_vec = 0.10 * 300.0 * lam.max(0.1);
    let res2 = ((obs_dx - exp_dx).powi(2) + (obs_dy - exp_dy).powi(2))
        / (sig_vec * sig_vec);
    let lam_ref = match l4 {
        Some(l4p) => 0.5 * (l4p.lam + l5.lam),
        None => l5.lam,
    };
    let lam_pen = ((lam.max(1e-6) / lam_ref.max(1e-6)).ln() / 0.10).powi(2);
    let ang_pen = ((dang - target_dang) / 15.0).powi(2);
    let ratio_pen = ((ratio_obs - ratio_tpl) / sig_ratio).powi(2);
    let w = 0.30;
    let terms = S1PriorTerms {
        pos: 0.5 * w * res2,
        lam: 0.5 * w * lam_pen,
        angle: 0.5 * w * ang_pen,
        ratio: 0.5 * w * ratio_pen,
        total: 0.0,
    };
    let total = terms.pos + terms.lam + terms.angle + terms.ratio;
    Some(S1PriorTerms { total, ..terms })
}

#[derive(Debug, Clone)]
struct S1SearchCandidate {
    cx: f64,
    cy: f64,
    lam: f64,
    phi: f64,
    prior_pen: f64,
    objective: f64,
}

#[derive(Debug, Clone, Copy)]
struct S1Peak {
    score: f64,
    cx: f64,
    cy: f64,
    lam: f64,
    phi: f64,
}

#[allow(clippy::too_many_arguments)]
fn s1_score_map_roi(
    gx_roi: &[f32],
    gy_roi: &[f32],
    nw: usize,
    nh: usize,
    tpl: &S1Template,
    lam: f64,
    phi: f64,
    ds: usize,
    polarity: f64,
    rcx: f64,
    rcy: f64,
    rrad: f64,
    x0: usize,
    y0: usize,
    all_peaks: &mut Vec<S1Peak>,
    max_peaks_per_map: usize,
) {
    if nw == 0 || nh == 0 {
        return;
    }
    let rad = phi.to_radians();
    let (sn, cs) = (rad.sin(), rad.cos());
    let n = tpl.rel.len();
    let mut acc = vec![0.0f32; nw * nh];
    let scale = lam / ds as f64;
    let mut min_ox = f64::INFINITY;
    let mut max_ox = f64::NEG_INFINITY;
    let mut min_oy = f64::INFINITY;
    let mut max_oy = f64::NEG_INFINITY;
    for i in 0..n {
        let rx = tpl.rel[i][0] as f64;
        let ry = tpl.rel[i][1] as f64;
        let fx = (rx * cs - ry * sn) * scale;
        let fy = (rx * sn + ry * cs) * scale;
        min_ox = min_ox.min(fx);
        max_ox = max_ox.max(fx);
        min_oy = min_oy.min(fy);
        max_oy = max_oy.max(fy);
        let ox = fx.round_ties_even() as i32;
        let oy = fy.round_ties_even() as i32;
        let nx = tpl.norm[i][0] as f64;
        let ny = tpl.norm[i][1] as f64;
        let nnx = nx * cs - ny * sn;
        let nny = nx * sn + ny * cs;
        let wi = tpl.w_full[i] as f64 * polarity;
        let wx = (wi * nnx) as f32;
        let wy = (wi * nny) as f32;
        let xs0 = 0i32.max(-ox);
        let xs1 = (nw as i32).min(nw as i32 - ox);
        let ys0 = 0i32.max(-oy);
        let ys1 = (nh as i32).min(nh as i32 - oy);
        if xs1 <= xs0 || ys1 <= ys0 {
            continue;
        }
        let len = (xs1 - xs0) as usize;
        for y in ys0..ys1 {
            let src_y = (y + oy) as usize;
            let dst_row = y as usize * nw + xs0 as usize;
            let src_row = src_y * nw + (xs0 + ox) as usize;
            for j in 0..len {
                let idx_src = src_row + j;
                acc[dst_row + j] += wx * gx_roi[idx_src] + wy * gy_roi[idx_src];
            }
        }
    }
    let xmin = (-min_ox).floor() as i32 + 1;
    let xmax = ((nw as f64 - 1.0) - max_ox).ceil() as i32;
    let ymin = (-min_oy).floor() as i32 + 1;
    let ymax = ((nh as f64 - 1.0) - max_oy).ceil() as i32;
    let xs = 0i32.max(xmin);
    let xe = (nw as i32).min(xmax + 1);
    let ys = 0i32.max(ymin);
    let ye = (nh as i32).min(ymax + 1);
    if xs >= xe || ys >= ye {
        return;
    }
    let r2 = (rrad + 1.0) * (rrad + 1.0);
    for y in 0..nh {
        let row = y * nw;
        for x in 0..nw {
            let idx = row + x;
            let dx = x as f64 - rcx;
            let dy = y as f64 - rcy;
            if x < xs as usize
                || x >= xe as usize
                || y < ys as usize
                || y >= ye as usize
                || dx * dx + dy * dy > r2
            {
                acc[idx] = -1e9;
            }
        }
    }
    let maxf = max_filter_square(&acc, nw, nh, 2);
    let mut peaks: Vec<(f32, usize, usize)> = Vec::new();
    for y in 0..nh {
        let row = y * nw;
        for x in 0..nw {
            let idx = row + x;
            let value = acc[idx];
            if value > -1e8 && value == maxf[idx] {
                peaks.push((value, x, y));
            }
        }
    }
    if peaks.is_empty() {
        return;
    }
    peaks.sort_by(|a, b| b.0.total_cmp(&a.0));
    peaks.truncate(max_peaks_per_map);
    for (value, px, py) in peaks {
        all_peaks.push(S1Peak {
            score: value as f64,
            cx: x0 as f64 + (px * ds) as f64,
            cy: y0 as f64 + (py * ds) as f64,
            lam,
            phi,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn search_s1_candidates(
    gx: &[f32],
    gy: &[f32],
    w: usize,
    h: usize,
    geoms: &BTreeMap<String, LevelGeom>,
    refined: &BTreeMap<String, RefinedPlacement>,
    tpl: &S1Template,
    polarity: f64,
    lam0: f64,
    extra_start: Option<(f64, f64, f64, f64)>,
) -> Vec<S1SearchCandidate> {
    let Some(l5) = refined.get("L5") else {
        return Vec::new();
    };
    let (Some(s1_geom), Some(l5_geom)) = (geoms.get("S1"), geoms.get("L5")) else {
        return Vec::new();
    };
    let is_low = lam0 < 0.6;
    let d = [
        s1_geom.centroid[0] - l5_geom.centroid[0],
        s1_geom.centroid[1] - l5_geom.centroid[1],
    ];
    let th = l5.phi_deg.to_radians();
    let (sn, cs) = (th.sin(), th.cos());
    let ex = l5.lam * (cs * d[0] - sn * d[1]);
    let ey = l5.lam * (sn * d[0] + cs * d[1]);
    let prior_cx = l5.cx + ex;
    let prior_cy = l5.cy + ey;
    let prior_lam = l5.lam;
    let prior_phi = l5.phi_deg;

    let rad = if is_low { 45.0f64 } else { 65.0f64 };
    let refine_rad = if is_low { 25.0f64 } else { 38.0f64 };
    let search_ds = if is_low { 2usize } else { 4usize };
    let phi_half = 25.0f64;
    let phi_step = 8.0f64;
    let n_lam = 4usize;
    let search_lam_rel = 0.12f64;
    let (lam_abs_lo, lam_abs_hi): (f64, f64) = if is_low { (0.25, 0.38) } else { (0.85, 1.15) };
    let lam_lo = lam_abs_lo.max(prior_lam * (1.0 - search_lam_rel));
    let lam_hi = lam_abs_hi.min(prior_lam * (1.0 + search_lam_rel));
    let (lam_lo, lam_hi) = if lam_hi <= lam_lo {
        (lam_abs_lo, lam_abs_hi)
    } else {
        (lam_lo, lam_hi)
    };
    let lams: Vec<f64> = (0..n_lam)
        .map(|i| lam_lo + (lam_hi - lam_lo) * i as f64 / (n_lam - 1) as f64)
        .collect();
    let mut phis: Vec<f64> = Vec::new();
    let mut phi_v = prior_phi - phi_half;
    while phi_v <= prior_phi + phi_half + 1e-6 {
        phis.push(phi_v);
        phi_v += phi_step;
    }
    let margin = (rad
        + tpl.rmax * lam_lo.abs().max(lam_hi.abs())
        + 8.0 * search_ds as f64) as i64;
    let x0 = ((prior_cx as i64) - margin).max(0) as usize;
    let x1 = (((prior_cx as i64) + margin).min(w as i64)).max(0) as usize;
    let y0 = ((prior_cy as i64) - margin).max(0) as usize;
    let y1 = (((prior_cy as i64) + margin).min(h as i64)).max(0) as usize;
    if x1 <= x0 || y1 <= y0 {
        return Vec::new();
    }
    let roi_w = x1 - x0;
    let roi_h = y1 - y0;
    let nw = roi_w / search_ds;
    let nh = roi_h / search_ds;
    if nw < 2 || nh < 2 {
        return Vec::new();
    }
    let mut roi_gx = vec![0.0f32; roi_w * roi_h];
    let mut roi_gy = vec![0.0f32; roi_w * roi_h];
    for yy in 0..roi_h {
        let src = (y0 + yy) * w + x0;
        let dst = yy * roi_w;
        roi_gx[dst..dst + roi_w].copy_from_slice(&gx[src..src + roi_w]);
        roi_gy[dst..dst + roi_w].copy_from_slice(&gy[src..src + roi_w]);
    }
    let gx_roi = resize_area(&roi_gx, roi_w, roi_h, nw, nh);
    let gy_roi = resize_area(&roi_gy, roi_w, roi_h, nw, nh);
    let rcx = (prior_cx - x0 as f64) / search_ds as f64;
    let rcy = (prior_cy - y0 as f64) / search_ds as f64;
    let rrad = rad / search_ds as f64;
    let mut all_peaks: Vec<S1Peak> = Vec::new();
    for &lam in &lams {
        for &phi in &phis {
            s1_score_map_roi(
                &gx_roi,
                &gy_roi,
                nw,
                nh,
                tpl,
                lam,
                phi,
                search_ds,
                polarity,
                rcx,
                rcy,
                rrad,
                x0,
                y0,
                &mut all_peaks,
                6,
            );
        }
    }
    all_peaks.sort_by(|a, b| b.score.total_cmp(&a.score));
    let scale = lam0 / (958.0 / 2874.0);
    let nms_units = (scale / 0.33).round_ties_even().max(1.0);
    let nms_radius = 12.0 * nms_units;
    let r2 = nms_radius * nms_radius;
    let mut peaks: Vec<S1Peak> = Vec::new();
    for p in all_peaks {
        let mut ok = true;
        for q in &peaks {
            let dx = p.cx - q.cx;
            let dy = p.cy - q.cy;
            if dx * dx + dy * dy < r2 {
                ok = false;
                break;
            }
        }
        if ok {
            peaks.push(p);
        }
        if peaks.len() >= 6 {
            break;
        }
    }
    if peaks.is_empty() && extra_start.is_none() {
        return Vec::new();
    }
    let mut starts = peaks;
    if let Some((cx, cy, lam, phi)) = extra_start {
        starts.push(S1Peak {
            score: 0.0,
            cx,
            cy,
            lam,
            phi,
        });
    }
    let phi_ref = 15.0f64;
    let lam_ref_rel = 0.10f64;
    let mut refined_cands: Vec<S1SearchCandidate> = Vec::new();
    for p in &starts {
        let lo = [
            p.cx - refine_rad,
            p.cy - refine_rad,
            lam_abs_lo.max(p.lam * (1.0 - lam_ref_rel)) * 100.0,
            p.phi - phi_ref,
        ];
        let mut hi = [
            p.cx + refine_rad,
            p.cy + refine_rad,
            lam_abs_hi.min(p.lam * (1.0 + lam_ref_rel)) * 100.0,
            p.phi + phi_ref,
        ];
        if hi[2] <= lo[2] {
            hi[2] = lo[2] + 1.0;
        }
        let mut u0 = [p.cx, p.cy, p.lam * 100.0, p.phi];
        let mut objective = |u: &[f64; 4]| -> f64 {
            let lam = u[2] / 100.0;
            let (full, ep, ant) =
                s1_pose_scores(gx, gy, w, h, tpl, u[0], u[1], lam, u[3], polarity);
            let comb = 0.35 * full + 0.50 * ep + 0.15 * ant;
            let prior = s1_geometry_prior(geoms, refined, u[0], u[1], lam, u[3])
                .map(|p| p.total)
                .unwrap_or(0.0);
            -(comb - prior)
        };
        powell_minimize(
            &mut objective,
            &mut u0,
            &lo,
            &hi,
            0.03,
            1e-4,
            90,
        );
        let lam = u0[2] / 100.0;
        let (full, ep, ant) = s1_pose_scores(
            gx, gy, w, h, tpl, u0[0], u0[1], lam, u0[3], polarity,
        );
        let comb = 0.35 * full + 0.50 * ep + 0.15 * ant;
        let prior = s1_geometry_prior(geoms, refined, u0[0], u0[1], lam, u0[3])
            .map(|p| p.total)
            .unwrap_or(0.0);
        refined_cands.push(S1SearchCandidate {
            cx: u0[0],
            cy: u0[1],
            lam,
            phi: u0[3],
            prior_pen: prior,
            objective: comb - prior,
        });
    }
    refined_cands.sort_by(|a, b| b.objective.total_cmp(&a.objective));
    let dedup_rad = if is_low { 8.0 } else { 20.0 };
    let dedup_r2 = dedup_rad * dedup_rad;
    let mut dedup: Vec<S1SearchCandidate> = Vec::new();
    for c in refined_cands {
        let mut ok = true;
        for q in &dedup {
            let d2 = (c.cx - q.cx).powi(2) + (c.cy - q.cy).powi(2);
            let dphi = (((c.phi - q.phi + 180.0).rem_euclid(360.0)) - 180.0).abs();
            if d2 < dedup_r2 && dphi < 8.0 {
                ok = false;
                break;
            }
        }
        if ok {
            dedup.push(c);
        }
    }
    dedup
}

fn median_f64(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let n = values.len();
    if n % 2 == 1 {
        values[n / 2]
    } else {
        0.5 * (values[n / 2 - 1] + values[n / 2])
    }
}

fn mean_std_f64(values: &[f64]) -> (f64, f64) {
    if values.is_empty() {
        return (0.0, 0.0);
    }
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let var = values
        .iter()
        .map(|v| (v - mean).powi(2))
        .sum::<f64>()
        / n;
    (mean, var.sqrt())
}

fn gaussian_blur_f32(src: &[f32], w: usize, h: usize, sigma: f64) -> Vec<f32> {
    if w == 0 || h == 0 || sigma <= 1e-9 {
        return src.to_vec();
    }
    let ksize = ((sigma * 8.0 + 1.0).round_ties_even() as i32).max(1) | 1;
    let radius = ksize / 2;
    let mut kernel = Vec::with_capacity((2 * radius + 1) as usize);
    let mut sum = 0.0f64;
    for i in -radius..=radius {
        let v = (-(i as f64 * i as f64) / (2.0 * sigma * sigma)).exp();
        kernel.push(v);
        sum += v;
    }
    for v in kernel.iter_mut() {
        *v /= sum;
    }
    let r = radius as i32;
    let mut horizontal = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0f64;
            for (tap, &weight) in kernel.iter().enumerate() {
                let sx = reflect101(x as i32 + tap as i32 - r, w as i32);
                acc += src[y * w + sx] as f64 * weight;
            }
            horizontal[y * w + x] = acc as f32;
        }
    }
    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0f64;
            for (tap, &weight) in kernel.iter().enumerate() {
                let sy = reflect101(y as i32 + tap as i32 - r, h as i32);
                acc += horizontal[sy * w + x] as f64 * weight;
            }
            out[y * w + x] = acc as f32;
        }
    }
    out
}

struct S1Visibility {
    full: f64,
    ep: f64,
    ant: f64,
    comb: f64,
    ep_pos_frac: f64,
    z_ep: f64,
    raw_line_contrast: f64,
    raw_line_snr: f64,
    border_margin: f64,
    body_frac: f64,
    fov_ok: bool,
}

const S1_DECOY_RNG: [f64; 120] = [
    0.22733602246716966, 0.31675833970975287, 0.7973654573327341, 0.6762546707509746,
    0.391109550601909, 0.33281392786638453, 0.5983087535871898, 0.18673418560371335,
    0.6727560440146213, 0.9418028652699372, 0.248245714629571, 0.9488811518333182,
    0.6672374531003724, 0.09589793559411208, 0.4418396661678128, 0.8864799193275177,
    0.6974534998820221, 0.3264728640701121, 0.7339281633300665, 0.22013495554548623,
    0.08159456954220812, 0.15989560107504752, 0.3401001849547053, 0.46519315370205094,
    0.26642102829077097, 0.815776403424807, 0.1932943892894945, 0.12946907617720027,
    0.09166475154493592, 0.5985680136649132, 0.8547419043740013, 0.6016212416937131,
    0.9319883611359835, 0.7247813610920201, 0.8605513173932924, 0.9293378015753163,
    0.546186009082353, 0.9376729587677569, 0.4949879400788243, 0.2737731824899875,
    0.4517787074747607, 0.6650389233995303, 0.33089093046705464, 0.9034540068082391,
    0.2570741752765343, 0.33982833761031983, 0.25885339864292733, 0.355446479944286,
    0.005022333717131788, 0.6286045440996787, 0.2823827074251183, 0.06808768948794575,
    0.6168289772563805, 0.17632632028120343, 0.3043883872195896, 0.44088681087611803,
    0.1502023410627008, 0.21792886308543502, 0.4743331153335445, 0.47636885508119187,
    0.25523235381950027, 0.29756526814804807, 0.27906711981376664, 0.26057921249129756,
    0.48276159279931574, 0.2119790363515106, 0.49563059667304066, 0.24626132583073757,
    0.8384826524669448, 0.18013059009503507, 0.8621562915092364, 0.17829944484518745,
    0.7505313319372441, 0.6111204038305652, 0.20915503492860732, 0.7598724211239952,
    0.2492605695349125, 0.08557173198655799, 0.618056722318091, 0.5369683310323355,
    0.6345267112152757, 0.17437410869138825, 0.24816448985645245, 0.6848229846393992,
    0.08087164625090748, 0.8750736007561262, 0.42869438153999184, 0.6183941953973778,
    0.31310550418511984, 0.1789628552928676, 0.009712127795452608, 0.210042958448453,
    0.8700006787716521, 0.9728298023975587, 0.4417923431911024, 0.37874949480925335,
    0.27594708126815015, 0.9661041092344418, 0.058202605265843976, 0.40873389886185485,
    0.16862884452848603, 0.24014405840168784, 0.7800078563342119, 0.20376759615561235,
    0.5520509547616217, 0.36699414205166747, 0.5072817213923568, 0.3334377966962858,
    0.2827216741078784, 0.28183030130520703, 0.08538129212128776, 0.48181365578068525,
    0.8833428945145543, 0.9472277660100212, 0.027383721927118798, 0.9177522445025565,
    0.1215245294854096, 0.7478477597858088, 0.8965207420496949, 0.1679297999371563,
];

#[allow(clippy::too_many_arguments)]
fn s1_visibility_metrics(
    gray: &[f32],
    gx: &[f32],
    gy: &[f32],
    w: usize,
    h: usize,
    tpl: &S1Template,
    cx: f64,
    cy: f64,
    lam: f64,
    phi_deg: f64,
    polarity: f64,
    body_mask: &[bool],
) -> S1Visibility {
    let rad = phi_deg.to_radians();
    let (sn, cs) = (rad.sin(), rad.cos());
    let n = tpl.rel.len();
    let mut offx = Vec::with_capacity(n);
    let mut offy = Vec::with_capacity(n);
    let mut nnx_v = Vec::with_capacity(n);
    let mut nny_v = Vec::with_capacity(n);
    let mut xs_v = Vec::with_capacity(n);
    let mut ys_v = Vec::with_capacity(n);
    let mut proj_v = Vec::with_capacity(n);
    let mut full = 0.0f64;
    let mut ep = 0.0f64;
    let mut ant = 0.0f64;
    let mut ep_total = 0usize;
    let mut ep_pos = 0usize;
    for i in 0..n {
        let rx = tpl.rel[i][0] as f64;
        let ry = tpl.rel[i][1] as f64;
        let ox = (rx * cs - ry * sn) * lam;
        let oy = (rx * sn + ry * cs) * lam;
        let nx = tpl.norm[i][0] as f64;
        let ny = tpl.norm[i][1] as f64;
        let nnx = nx * cs - ny * sn;
        let nny = nx * sn + ny * cs;
        let xs = cx + ox;
        let ys = cy + oy;
        let gxv = bilinear_at(gx, w, h, xs, ys);
        let gyv = bilinear_at(gy, w, h, xs, ys);
        let proj = polarity * (gxv * nnx + gyv * nny);
        full += proj * tpl.w_full[i] as f64;
        ep += proj * tpl.w_ep[i] as f64;
        ant += proj * tpl.w_ant[i] as f64;
        if tpl.ep_mask[i] {
            ep_total += 1;
            if proj > 0.04 {
                ep_pos += 1;
            }
        }
        offx.push(ox);
        offy.push(oy);
        nnx_v.push(nnx);
        nny_v.push(nny);
        xs_v.push(xs);
        ys_v.push(ys);
        proj_v.push(proj);
    }
    let ep_pos_frac = if ep_total > 0 {
        ep_pos as f64 / ep_total as f64
    } else {
        0.0
    };
    let comb = 0.35 * full + 0.50 * ep + 0.15 * ant;

    // Decoy-based z-score for the endplate score. The fixed sequence matches
    // NumPy default_rng(12345).random(120), so z_ep is reproducible and
    // comparable to the calibrated prototype thresholds.
    let mut decoys: Vec<f64> = Vec::new();
    let ep_has = tpl.w_ep.iter().any(|&v| v > 0.0);
    for decoy_idx in 0..40usize {
        let ux = S1_DECOY_RNG[decoy_idx * 3];
        let uy = S1_DECOY_RNG[decoy_idx * 3 + 1];
        let up = S1_DECOY_RNG[decoy_idx * 3 + 2];
        let dx = (ux * 5.0 - 2.5) * lam * 220.0;
        let dy = (uy * 5.0 - 2.5) * lam * 220.0;
        let dphi = up * 50.0 - 25.0;
        let ph2 = (phi_deg + dphi).to_radians();
        let (sn2, cs2) = (ph2.sin(), ph2.cos());
        let mut valid = true;
        let mut x_min = f64::INFINITY;
        let mut x_max = f64::NEG_INFINITY;
        let mut y_min = f64::INFINITY;
        let mut y_max = f64::NEG_INFINITY;
        let mut o2x = Vec::with_capacity(n);
        let mut o2y = Vec::with_capacity(n);
        let mut n2x = Vec::with_capacity(n);
        let mut n2y = Vec::with_capacity(n);
        for i in 0..n {
            let rx = tpl.rel[i][0] as f64;
            let ry = tpl.rel[i][1] as f64;
            let ox = (rx * cs2 - ry * sn2) * lam;
            let oy = (rx * sn2 + ry * cs2) * lam;
            let nx = tpl.norm[i][0] as f64;
            let ny = tpl.norm[i][1] as f64;
            let x2 = cx + dx + ox;
            let y2 = cy + dy + oy;
            x_min = x_min.min(x2);
            x_max = x_max.max(x2);
            y_min = y_min.min(y2);
            y_max = y_max.max(y2);
            o2x.push(ox);
            o2y.push(oy);
            n2x.push(nx * cs2 - ny * sn2);
            n2y.push(nx * sn2 + ny * cs2);
        }
        if x_min < 1.0 || y_min < 1.0 || x_max >= w as f64 - 1.0 || y_max >= h as f64 - 1.0 {
            valid = false;
        }
        if !valid {
            continue;
        }
        let mut score = 0.0;
        for i in 0..n {
            let x2 = cx + dx + o2x[i];
            let y2 = cy + dy + o2y[i];
            let gxv = bilinear_at(gx, w, h, x2, y2);
            let gyv = bilinear_at(gy, w, h, x2, y2);
            let p2 = polarity * (gxv * n2x[i] + gyv * n2y[i]);
            if ep_has {
                score += p2 * tpl.w_ep[i] as f64;
            } else {
                score += p2 * tpl.w_full[i] as f64;
            }
        }
        decoys.push(score);
    }
    let (dec_mean, dec_std_raw) = mean_std_f64(&decoys);
    let dec_std = if decoys.len() > 1 { dec_std_raw } else { 0.05 };
    let z_ep = (ep - dec_mean) / dec_std.max(1e-4);

    // Raw-image line SNR across the endplate arc.
    let mut raw_line_contrast = 0.0;
    let mut raw_noise = 1.0;
    if ep_total >= 3 {
        let dline = (0.035 * tpl.linear_size * lam).max(2.0);
        let mut steps = Vec::new();
        for i in 0..n {
            if !tpl.ep_mask[i] {
                continue;
            }
            let xp = cx + offx[i] + nnx_v[i] * dline;
            let yp = cy + offy[i] + nny_v[i] * dline;
            let xm = cx + offx[i] - nnx_v[i] * dline;
            let ym = cy + offy[i] - nny_v[i] * dline;
            let ip = bilinear_at(gray, w, h, xp, yp);
            let im = bilinear_at(gray, w, h, xm, ym);
            steps.push((ip - im).abs());
        }
        if !steps.is_empty() {
            raw_line_contrast = median_f64(&mut steps);
        }
        let rr = (tpl.rmax * lam * 1.8).max(20.0);
        let rr_i = rr as i64;
        let bx0 = (cx as i64 - rr_i).max(0) as usize;
        let bx1 = ((cx as i64 + rr_i + 1).min(w as i64)).max(0) as usize;
        let by0 = (cy as i64 - rr_i).max(0) as usize;
        let by1 = ((cy as i64 + rr_i + 1).min(h as i64)).max(0) as usize;
        if bx1 > bx0 && by1 > by0 {
            let pw = bx1 - bx0;
            let ph_p = by1 - by0;
            if pw * ph_p > 10 {
                let mut patch = vec![0.0f32; pw * ph_p];
                for yy in 0..ph_p {
                    let src = (by0 + yy) * w + bx0;
                    let dst = yy * pw;
                    patch[dst..dst + pw].copy_from_slice(&gray[src..src + pw]);
                }
                let blurred = gaussian_blur_f32(&patch, pw, ph_p, 1.5);
                let mut hp = Vec::with_capacity(patch.len());
                for i in 0..patch.len() {
                    hp.push(patch[i] as f64 - blurred[i] as f64);
                }
                let (_m, noise) = mean_std_f64(&hp);
                raw_noise = noise;
            }
        }
    }
    let raw_line_snr = raw_line_contrast / raw_noise.max(1e-3);

    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    let mut body_count = 0usize;
    for i in 0..n {
        x_min = x_min.min(xs_v[i]);
        x_max = x_max.max(xs_v[i]);
        y_min = y_min.min(ys_v[i]);
        y_max = y_max.max(ys_v[i]);
        let xi = xs_v[i].round() as i64;
        let yi = ys_v[i].round() as i64;
        if xi >= 0 && yi >= 0 && xi < w as i64 && yi < h as i64 {
            if body_mask[yi as usize * w + xi as usize] {
                body_count += 1;
            }
        }
    }
    let border_margin = x_min
        .min(y_min)
        .min(w as f64 - 1.0 - x_max)
        .min(h as f64 - 1.0 - y_max);
    let body_frac = if n > 0 {
        body_count as f64 / n as f64
    } else {
        0.0
    };
    let fov_ok = border_margin > 0.01 * h as f64 && body_frac >= 0.8;
    S1Visibility {
        full,
        ep,
        ant,
        comb,
        ep_pos_frac,
        z_ep,
        raw_line_contrast,
        raw_line_snr,
        border_margin,
        body_frac,
        fov_ok,
    }
}

fn classify_s1_tier(
    is_low: bool,
    comb: f64,
    ep: f64,
    ep_pos_frac: f64,
    z_ep: f64,
    raw_line_snr: f64,
    prior_pen: f64,
    fov_ok: bool,
) -> (&'static str, &'static str) {
    if !fov_ok {
        return ("out_of_fov", "do_not_fill_or_missing_but_review_fov");
    }
    if !is_low {
        if comb >= 0.50
            && ep >= 0.55
            && z_ep >= 3.0
            && raw_line_snr >= 2.5
            && prior_pen <= 0.10
        {
            ("high", "auto_fill")
        } else if comb >= 0.35
            && ep >= 0.45
            && raw_line_snr >= 2.0
            && prior_pen <= 0.20
        {
            ("medium", "fill_with_review")
        } else {
            ("low", "do_not_fill_review")
        }
    } else if comb >= 0.45
        && ep >= 0.45
        && ep_pos_frac >= 0.90
        && z_ep >= 2.3
        && raw_line_snr >= 0.5
        && prior_pen <= 0.15
    {
        ("medium", "candidate_visible_low_contrast_review")
    } else if comb >= 0.30
        && ep >= 0.30
        && z_ep >= 1.5
        && raw_line_snr >= 0.4
        && prior_pen <= 0.10
    {
        ("low", "default_missing_review")
    } else {
        ("very_low", "do_not_fill_missing")
    }
}

fn s1_tier_confidence(tier: &str, comb: f64) -> f64 {
    match tier {
        "high" => 0.65 + 0.20 * ((comb - 0.50) / 0.15).clamp(0.0, 1.0),
        "medium" => 0.30 + 0.20 * ((comb - 0.35) / 0.15).clamp(0.0, 1.0),
        "low" => 0.15 + 0.10 * ((comb - 0.30) / 0.15).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

struct S1Outcome {
    placement: Option<RefinedPlacement>,
    classification: Value,
    tier: String,
    action: String,
}

#[allow(clippy::too_many_arguments)]
fn run_s1_specialized(
    gray: &[f32],
    gx: &[f32],
    gy: &[f32],
    w: usize,
    h: usize,
    geoms: &BTreeMap<String, LevelGeom>,
    refined: &BTreeMap<String, RefinedPlacement>,
    body_mask: &[bool],
    polarity: f64,
    lam0: f64,
) -> Option<S1Outcome> {
    let s1_geom = geoms.get("S1")?;
    if !refined.contains_key("L5") {
        return None;
    }
    let tpl = build_s1_template(s1_geom)?;
    let extra_start = refined.get("S1").map(|p| (p.cx, p.cy, p.lam, p.phi_deg));
    let mut candidates = search_s1_candidates(
        gx, gy, w, h, geoms, refined, &tpl, polarity, lam0, extra_start,
    );
    if candidates.is_empty() {
        let classification = json!({
            "tier": "out_of_fov",
            "action": "do_not_fill_or_missing_but_review_fov",
            "included": false,
            "dose": if lam0 < 0.6 { "low" } else { "high" },
        });
        return Some(S1Outcome {
            placement: None,
            classification,
            tier: "out_of_fov".to_string(),
            action: "do_not_fill_or_missing_but_review_fov".to_string(),
        });
    }
    let top = candidates.remove(0);
    let vis = s1_visibility_metrics(
        gray, gx, gy, w, h, &tpl, top.cx, top.cy, top.lam, top.phi, polarity, body_mask,
    );
    let is_low = lam0 < 0.6;
    let (tier, action) = classify_s1_tier(
        is_low,
        vis.comb,
        vis.ep,
        vis.ep_pos_frac,
        vis.z_ep,
        vis.raw_line_snr,
        top.prior_pen,
        vis.fov_ok,
    );
    let accepted = tier == "high" || tier == "medium";
    let confidence = s1_tier_confidence(tier, vis.comb);
    let placement = if accepted {
        Some(RefinedPlacement {
            cx: top.cx,
            cy: top.cy,
            lam: top.lam,
            phi_deg: top.phi,
            score: vis.comb,
            confidence: Some(confidence),
        })
    } else {
        None
    };
    let classification = json!({
        "tier": tier,
        "action": action,
        "included": accepted,
        "dose": if is_low { "low" } else { "high" },
        "cx": round4(top.cx),
        "cy": round4(top.cy),
        "lam": round6(top.lam),
        "phi_deg": round4(top.phi),
        "score": round6(vis.comb),
        "confidence": round4(confidence),
        "components": {
            "full": round6(vis.full),
            "endplate": round6(vis.ep),
            "anterior": round6(vis.ant),
        },
        "ep_pos_frac": round4(vis.ep_pos_frac),
        "prior_penalty": round6(top.prior_pen),
        "z_ep": round4(vis.z_ep),
        "raw_line_contrast": round4(vis.raw_line_contrast),
        "raw_line_snr": round4(vis.raw_line_snr),
        "border_margin": round4(vis.border_margin),
        "body_frac": round4(vis.body_frac),
        "fov_ok": vis.fov_ok,
    });
    Some(S1Outcome {
        placement,
        classification,
        tier: tier.to_string(),
        action: action.to_string(),
    })
}

// ---------------------------------------------------------------------------
// Core pipeline
// ---------------------------------------------------------------------------

fn run_core(
    gray: &[f32],
    w: usize,
    h: usize,
    geoms: &BTreeMap<String, LevelGeom>,
    source_h: f64,
    warnings: &mut Vec<String>,
    _options: &LocateOptions,
) -> Result<CoreOutcome, String> {
    let params = Params::default();
    if geoms.is_empty() {
        return Err("no usable templates".to_string());
    }
    if source_h <= 0.0 || !source_h.is_finite() {
        return Err("invalid template source image height".to_string());
    }
    let lam0 = h as f64 / source_h;
    let scale = lam0 / (958.0 / 2874.0);
    let ds_calc = (lam0 * 320.0 / 32.0).round_ties_even() as i64;
    let ds = ds_calc.max(1) as usize;
    if w < ds + 2 || h < ds + 2 {
        return Err(format!(
            "image {}x{} is too small for downsampling factor {}",
            w, h, ds
        ));
    }

    let sigma = params.sigma0 * scale;
    let (gx, gy) = sobel_normalized_preprocess(gray, w, h, sigma, &params);
    let body = body_region(gray, w, h);

    // Polarity from body mean versus background mode.
    let mut body_sum = 0.0f64;
    let mut body_count = 0usize;
    for (i, &v) in gray.iter().enumerate() {
        if body.mask[i] {
            body_sum += v as f64;
            body_count += 1;
        }
    }
    let body_mean = if body_count > 0 {
        body_sum / body_count as f64
    } else {
        gray.iter().map(|&v| v as f64).sum::<f64>() / (w * h) as f64
    };
    let polarity = if body_mean < body.bg as f64 { 1 } else { -1 };
    let pol_f = polarity as f32;
    let pol_f64 = polarity as f64;

    let dw = w / ds;
    let dh = h / ds;
    let gxd = resize_area(&gx, w, h, dw, dh);
    let gyd = resize_area(&gy, w, h, dw, dh);
    let dtc = resize_area(&body.dt, w, h, dw, dh);

    // Generate coarse candidates per level. Levels are independent, so run
    // them in parallel while preserving deterministic result order.
    let geom_list: Vec<&LevelGeom> = VERTEBRAE
        .iter()
        .filter_map(|level| geoms.get(*level))
        .collect();
    let generated: Vec<(String, Vec<CoarseCand>, Vec<CoarseCand>)> =
        std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for geom in geom_list.iter() {
            let gxd_ref = &gxd;
            let gyd_ref = &gyd;
            let dtc_ref = &dtc;
            let params_ref = &params;
            handles.push(scope.spawn(move || {
                let (cands, legacy) = generate_level_candidates(
                    geom,
                    gxd_ref,
                    gyd_ref,
                    dtc_ref,
                    dw,
                    dh,
                    ds,
                    lam0,
                    pol_f,
                    h,
                    params_ref,
                );
                (geom.level.clone(), cands, legacy)
            }));
        }
        handles
            .into_iter()
            .map(|handle| handle.join().expect("candidate generation thread panicked"))
            .collect()
    });
    let mut pools: BTreeMap<String, Vec<CoarseCand>> = BTreeMap::new();
    let mut legacy_pools: BTreeMap<String, Vec<CoarseCand>> = BTreeMap::new();
    for (level, cands, legacy) in generated {
        pools.insert(level.clone(), cands);
        legacy_pools.insert(level, legacy);
    }

    // Diagnostics on candidate pools.
    for level in VERTEBRAE {
        if geoms.contains_key(level) {
            let count = pools.get(level).map(|p| p.len()).unwrap_or(0);
            if count == 0 {
                warnings.push(format!(
                    "{level}: 没有候选通过轮廓/体部掩模筛选"
                ));
            }
        }
    }

    let spacing_norm = template_mean_spacing_norm(geoms, lam0, h);
    let spacing_px = spacing_norm * h as f64;
    let wmag: Vec<f32> = (0..w * h)
        .map(|i| ((gx[i] as f64).powi(2) + (gy[i] as f64).powi(2)).sqrt() as f32)
        .collect();
    let cost_table = DpCostTable::build(geoms, &pools, &params);
    let offsets: Vec<f64> = (0..11).map(|i| -2.5 + 0.5 * i as f64).collect();
    let mut chains: Vec<ChainHypothesis> = Vec::new();
    let mut key_map: BTreeMap<Vec<(String, i64, i64)>, usize> = BTreeMap::new();
    for off in offsets {
        let (sel, total) = dp_select_core(
            geoms,
            &pools,
            &params,
            Some(&cost_table),
            Some((h, spacing_norm, off)),
        );
        if sel.is_empty() {
            continue;
        }
        let key = chain_key(&sel);
        if let Some(&idx) = key_map.get(&key) {
            chains[idx].dp_offsets.push(off);
        } else {
            let idx = chains.len();
            key_map.insert(key, idx);
            let features =
                compute_chain_features(geoms, &sel, &wmag, w, h, &body.mask, &body.dt);
            let anatomy_score = anatomy_chain_score(&features);
            chains.push(ChainHypothesis {
                selected: sel,
                dp_total: total,
                dp_offsets: vec![off],
                dp_shift_center: off,
                features,
                anatomy_score,
                chain_conf: 0.0,
                rank: 0,
                shift_vs_top_levels: 0,
                order_idx: idx,
                source_prior: false,
            });
        }
    }
    // Legacy single-chain hypothesis (source prior applied before NMS). Keeps
    // oblique/flexed frames where raw NMS can drop the true upper levels.
    let legacy_table = DpCostTable::build(geoms, &legacy_pools, &params);
    let (legacy_sel, legacy_total) = dp_select_core(
        geoms,
        &legacy_pools,
        &params,
        Some(&legacy_table),
        None,
    );
    if !legacy_sel.is_empty() {
        let key = chain_key(&legacy_sel);
        if let Some(&idx) = key_map.get(&key) {
            chains[idx].source_prior = true;
        } else {
            let features =
                compute_chain_features(geoms, &legacy_sel, &wmag, w, h, &body.mask, &body.dt);
            let anatomy_score = anatomy_chain_score(&features);
            let idx = chains.len();
            key_map.insert(key, idx);
            chains.push(ChainHypothesis {
                selected: legacy_sel,
                dp_total: legacy_total,
                dp_offsets: vec![0.0],
                dp_shift_center: 0.0,
                features,
                anatomy_score,
                chain_conf: 0.0,
                rank: 0,
                shift_vs_top_levels: 0,
                order_idx: idx,
                source_prior: true,
            });
        }
    }
    for ch in chains.iter_mut() {
        ch.dp_shift_center =
            ch.dp_offsets.iter().sum::<f64>() / ch.dp_offsets.len().max(1) as f64;
    }
    let mut ranked = chains;
    ranked.sort_by(|a, b| {
        b.anatomy_score
            .total_cmp(&a.anatomy_score)
            .then(a.order_idx.cmp(&b.order_idx))
    });
    // Conservative gate for strongly oblique/flexed frames: rib-anchor lateral
    // contrast is unreliable when the lumbar chain is rotated >45 degrees.
    // Keep the source-prior full chain unless anatomy evidence beats it by a
    // clear margin; the resulting low confidence flags human/LLM review.
    const OBLIQUE_PRIOR_MARGIN: f64 = 0.16;
    if let Some(legacy_idx) = ranked.iter().position(|c| {
        c.source_prior
            && c.selected.contains_key("L1")
            && c.selected.contains_key("L2")
            && c.selected.contains_key("L5")
            && c.features.n_levels >= 5
            && c.selected
                .get("L1")
                .map(|cand| cand.phi.abs() > 50.0)
                .unwrap_or(false)
    }) {
        if legacy_idx > 0 {
            let top_score = ranked[0].anatomy_score;
            let legacy_score = ranked[legacy_idx].anatomy_score;
            if top_score > legacy_score && top_score - legacy_score < OBLIQUE_PRIOR_MARGIN {
                let legacy = ranked.remove(legacy_idx);
                ranked.insert(0, legacy);
            }
        }
    }
    let level_anchor;
    let offset_confidence;
    let mut top_selected: BTreeMap<String, CoarseCand> = BTreeMap::new();
    if !ranked.is_empty() {
        let top_s = ranked[0].anatomy_score;
        let exps: Vec<f64> = ranked
            .iter()
            .map(|c| ((c.anatomy_score - top_s) / 0.04).clamp(-50.0, 0.0).exp())
            .collect();
        let z_sum: f64 = exps.iter().sum();
        let top_y = extrapolate_level(geoms, &ranked[0].selected, "L1").map(|p| p.1);
        let mean_y = |sel: &BTreeMap<String, CoarseCand>| -> f64 {
            if sel.is_empty() {
                0.0
            } else {
                sel.values().map(|c| c.y).sum::<f64>() / sel.len() as f64
            }
        };
        let top_my = mean_y(&ranked[0].selected);
        for (i, ch) in ranked.iter_mut().enumerate() {
            ch.rank = i + 1;
            let conf = exps[i] / z_sum;
            let lead_missing = !ch.features.has_l1 || !ch.features.has_l2;
            let mut factor = 1.0;
            if lead_missing {
                factor *= 0.45;
            }
            if ch.features.missing_lumbar >= 2 {
                factor *= 0.70;
            }
            ch.chain_conf = conf * factor;
            let y = extrapolate_level(geoms, &ch.selected, "L1").map(|p| p.1);
            ch.shift_vs_top_levels = if spacing_px > 1e-9 {
                match (y, top_y) {
                    (Some(yy), Some(ty)) => ((yy - ty) / spacing_px).round() as i32,
                    _ => ((mean_y(&ch.selected) - top_my) / spacing_px).round() as i32,
                }
            } else {
                0
            };
        }
        top_selected = ranked[0].selected.clone();
        let top = &ranked[0];
        for level in VERTEBRAE {
            if geoms.contains_key(level)
                && !top.selected.contains_key(level)
                && pools.get(level).map(|p| !p.is_empty()).unwrap_or(false)
            {
                warnings.push(format!(
                    "{level}: 存在候选但链式约束未选中该层（可能视野外或证据不足）"
                ));
            }
        }
        if !top.features.has_l1 {
            warnings.push("missing_L1".to_string());
        }
        if !top.features.has_l2 {
            warnings.push("missing_L2".to_string());
        }
        if !top.features.has_l5 {
            warnings.push("missing_L5".to_string());
        }
        if top.features.rib_anchor.is_none() {
            warnings.push("rib_cue_unavailable".to_string());
        }
        if top.chain_conf < 0.5 {
            warnings.push("low_confidence".to_string());
        }
        let mut alt_values: Vec<Value> = Vec::new();
        for ch in ranked.iter().skip(1).take(4) {
            let levels: Vec<Value> = ch
                .selected
                .keys()
                .map(|lv| Value::String(lv.clone()))
                .collect();
            alt_values.push(json!({
                "rank": ch.rank,
                "shift_vs_top_levels": ch.shift_vs_top_levels,
                "score": round6(ch.anatomy_score),
                "confidence": round4(ch.chain_conf),
                "dp_shift_center": round4(ch.dp_shift_center),
                "levels": levels,
                "rib_anchor": json_f64_opt(ch.features.rib_anchor),
                "unary_mean": round6(ch.features.unary_mean),
                "missing_lumbar_visible": ch.features.missing_lumbar_visible,
                "source_prior": ch.source_prior,
            }));
        }
        let top_levels: Vec<Value> = top
            .selected
            .keys()
            .map(|lv| Value::String(lv.clone()))
            .collect();
        level_anchor = Some(json!({
            "score": round6(top.anatomy_score),
            "confidence": round4(top.chain_conf),
            "rib_anchor": json_f64_opt(top.features.rib_anchor),
            "unary_mean": round6(top.features.unary_mean),
            "missing_lumbar": top.features.missing_lumbar,
            "missing_lumbar_visible": top.features.missing_lumbar_visible,
            "n_levels": top.features.n_levels,
            "levels": top_levels,
            "dp_shift_center": round4(top.dp_shift_center),
            "source_prior": top.source_prior,
            "alternatives": alt_values,
        }));
        offset_confidence = Some(top.chain_conf);
    } else {
        level_anchor = None;
        offset_confidence = None;
    }

    let mut refined = if ranked.is_empty() {
        BTreeMap::new()
    } else {
        refine_selected(&gx, &gy, w, h, geoms, &top_selected, lam0, ds, pol_f64, &params)
    };

    let mut s1_classification = None;
    if geoms.contains_key("S1") {
        if refined.contains_key("L5") {
            if let Some(s1_out) = run_s1_specialized(
                gray,
                &gx,
                &gy,
                w,
                h,
                geoms,
                &refined,
                &body.mask,
                pol_f64,
                lam0,
            ) {
                s1_classification = Some(s1_out.classification);
                if let Some(p) = s1_out.placement {
                    refined.insert("S1".to_string(), p);
                    warnings.retain(|w| !w.starts_with("S1: 存在候选但链式约束未选中"));
                } else {
                    refined.remove("S1");
                    warnings.retain(|w| !w.starts_with("S1: 存在候选但链式约束未选中"));
                    warnings.push(format!(
                        "S1: 未补出（tier={}, action={}）",
                        s1_out.tier, s1_out.action
                    ));
                }
            }
        } else if !refined.contains_key("S1") {
            warnings.push("S1: 缺少 L5 先验，未执行专项搜索".to_string());
        }
    }

    for level in VERTEBRAE {
        if let Some(p) = refined.get(level) {
            let conf = p
                .confidence
                .unwrap_or_else(|| confidence_from_score(p.score));
            if conf < 0.25 {
                warnings.push(format!(
                    "{level}: 置信度偏低（{:.2}, 分数 {:.3}），请人工复核",
                    conf, p.score
                ));
            }
        }
    }
    if refined.is_empty() {
        warnings.push("未定位到任何椎体；图像可能缺乏可用的脊柱对比度".to_string());
    }

    Ok(CoreOutcome {
        polarity,
        lam0,
        scale,
        ds,
        selected: refined,
        selected_coarse: if ranked.is_empty() {
            BTreeMap::new()
        } else {
            ranked[0].selected.clone()
        },
        pools,
        level_anchor,
        offset_confidence,
        s1_classification,
    })
}

// ---------------------------------------------------------------------------
// JSON helpers / confidence / preview
// ---------------------------------------------------------------------------

fn confidence_from_score(score: f64) -> f64 {
    if !score.is_finite() {
        return 0.0;
    }
    ((score - 0.15) / 0.50).clamp(0.0, 1.0)
}

fn placement_to_value(level: &str, geom: &LevelGeom, p: &RefinedPlacement) -> Value {
    let angle = geometry::wrap_deg(geom.angle_deg + p.phi_deg);
    json!({
        "vertebra": level,
        "cx": round4(p.cx),
        "cy": round4(p.cy),
        "lam": round6(p.lam),
        "phi_deg": round4(p.phi_deg),
        "angle_deg": round6(angle),
        "sign": json_i64(geom.sign as i64),
        "template_version": json_i64(geom.version as i64),
        "template_source": geom.source_image,
        "score": round6(p.score),
        "confidence": round4(
            p.confidence
                .unwrap_or_else(|| confidence_from_score(p.score))
        ),
        "source": "global_localizer",
    })
}

fn coarse_to_value(level: &str, geom: &LevelGeom, c: &CoarseCand) -> Value {
    let angle = geometry::wrap_deg(geom.angle_deg + c.phi);
    json!({
        "vertebra": level,
        "cx": round4(c.x),
        "cy": round4(c.y),
        "lam": round6(c.lam),
        "phi_deg": round4(c.phi),
        "angle_deg": round6(angle),
        "sign": json_i64(geom.sign as i64),
        "template_version": json_i64(geom.version as i64),
        "template_source": geom.source_image,
        "score": round6(c.score),
        "confidence": round4(confidence_from_score(c.score)),
        "source": "global_localizer",
    })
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

fn render_preview(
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

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_subject_image() -> (Vec<f32>, usize, usize) {
        // Mirrors low-dose geometry: 400x600 target, source 1200x1800
        // (lam0 = 1/3). Bright-ish body ellipse on dark background and three
        // darker-inverted / brighter bones.
        let w = 400usize;
        let h = 600usize;
        let mut img = vec![0.0f32; w * h];
        // Full-height body strip so T12-level lateral samples stay in-body;
        // background remains the dominant histogram mode.
        for y in 0..h {
            for x in 110..290usize {
                img[y * w + x] = 100.0;
            }
        }
        // Synthetic rib-like lateral texture above L1 (T12 level) so the
        // anatomy anchor has a realistic positive rib cue instead of an
        // artificial advantage for upward-shifted chains.
        for y in 0..24usize {
            for x in 115..285usize {
                let stripe = ((x / 7) % 2) == 0;
                img[y * w + x] = if stripe { 230.0 } else { 40.0 };
            }
        }
        // Three bright bone octagons at target positions (200, 150/300/450).
        for &cy in &[150.0f64, 300.0, 450.0] {
            let hw = 28.0f64;
            let hh = 18.0f64;
            let poly = octagon(200.0, cy, hw, hh);
            fill_polygon(&mut img, w, h, &poly, 230.0);
        }
        (img, w, h)
    }

    fn octagon(cx: f64, cy: f64, hw: f64, hh: f64) -> Vec<[f64; 2]> {
        let chamfer = 0.35;
        vec![
            [cx - hw * (1.0 - chamfer), cy - hh],
            [cx + hw * (1.0 - chamfer), cy - hh],
            [cx + hw, cy - hh * (1.0 - chamfer)],
            [cx + hw, cy + hh * (1.0 - chamfer)],
            [cx + hw * (1.0 - chamfer), cy + hh],
            [cx - hw * (1.0 - chamfer), cy + hh],
            [cx - hw, cy + hh * (1.0 - chamfer)],
            [cx - hw, cy - hh * (1.0 - chamfer)],
        ]
    }

    fn fill_polygon(img: &mut [f32], w: usize, h: usize, points: &[[f64; 2]], value: f32) {
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        for p in points {
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
        }
        let y0 = (min_y.floor() as i32).max(0) as usize;
        let y1 = (max_y.ceil() as i32).min(h as i32 - 1) as usize;
        let x0 = (min_x.floor() as i32).max(0) as usize;
        let x1 = (max_x.ceil() as i32).min(w as i32 - 1) as usize;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let px = x as f64 + 0.5;
                let py = y as f64 + 0.5;
                if point_in_poly(px, py, points) {
                    img[y * w + x] = value;
                }
            }
        }
    }

    fn point_in_poly(x: f64, y: f64, points: &[[f64; 2]]) -> bool {
        let mut inside = false;
        let n = points.len();
        let mut j = n - 1;
        for i in 0..n {
            let pi = points[i];
            let pj = points[j];
            let intersect = ((pi[1] > y) != (pj[1] > y))
                && (x < (pj[0] - pi[0]) * (y - pi[1]) / (pj[1] - pi[1]) + pi[0]);
            if intersect {
                inside = !inside;
            }
            j = i;
        }
        inside
    }

    fn synthetic_templates() -> BTreeMap<String, Template> {
        let mut map = BTreeMap::new();
        // Source coordinates are 3x the target (1200x1800, lam0=1/3).
        for (level, cy_src) in [("L1", 450.0), ("L2", 900.0), ("L3", 1350.0)] {
            let cen = [600.0f64, cy_src];
            let hw = 84.0f64;
            let hh = 54.0f64;
            let chamfer = 0.35;
            let contour = vec![
                [cen[0] - hw * (1.0 - chamfer), cen[1] - hh],
                [cen[0] + hw * (1.0 - chamfer), cen[1] - hh],
                [cen[0] + hw, cen[1] - hh * (1.0 - chamfer)],
                [cen[0] + hw, cen[1] + hh * (1.0 - chamfer)],
                [cen[0] + hw * (1.0 - chamfer), cen[1] + hh],
                [cen[0] - hw * (1.0 - chamfer), cen[1] + hh],
                [cen[0] - hw, cen[1] + hh * (1.0 - chamfer)],
                [cen[0] - hw, cen[1] - hh * (1.0 - chamfer)],
            ];
            let template = Template::build(
                level,
                &contour,
                &[0, 1],
                "高剂量X线/R01.png",
                -1,
                2.0,
            )
            .unwrap();
            map.insert(level.to_string(), template);
        }
        map
    }

    fn synthetic_geoms(warnings: &mut Vec<String>) -> BTreeMap<String, LevelGeom> {
        build_level_geoms(&synthetic_templates(), 1800.0, warnings)
    }

    #[test]
    fn polarity_body_mask_and_dt_are_reasonable() {
        let (img, w, h) = synthetic_subject_image();
        let body = body_region(&img, w, h);
        assert_eq!(body.bg, 0);
        let mut sum = 0.0f64;
        let mut count = 0usize;
        for (i, &v) in img.iter().enumerate() {
            if body.mask[i] {
                sum += v as f64;
                count += 1;
            }
        }
        let body_mean = sum / count as f64;
        assert!(body_mean > body.bg as f64);
        // Polarity rule: body brighter than background -> -1 (standard X-ray).
        let polarity = if body_mean < body.bg as f64 { 1 } else { -1 };
        assert_eq!(polarity, -1);
        // Distance transform at bone center should be deep inside the body.
        let idx = 150 * w + 200;
        assert!(body.dt[idx] > 40.0, "dt={}", body.dt[idx]);

        // Inverted intensity (dark body on bright background) flips polarity.
        let inv: Vec<f32> = img.iter().map(|&v| 255.0 - v).collect();
        let body_inv = body_region(&inv, w, h);
        let mut sum = 0.0f64;
        let mut count = 0usize;
        for (i, &v) in inv.iter().enumerate() {
            if body_inv.mask[i] {
                sum += v as f64;
                count += 1;
            }
        }
        let mean_inv = sum / count as f64;
        assert!(mean_inv < body_inv.bg as f64);
        let polarity_inv = if mean_inv < body_inv.bg as f64 { 1 } else { -1 };
        assert_eq!(polarity_inv, 1);
    }

    #[test]
    fn coarse_localization_and_dp_recover_three_levels() {
        let (img, w, h) = synthetic_subject_image();
        // Inverted image variant should also produce a positive-polarity chain.
        for inverted in [false, true] {
            let img_use: Vec<f32> = if inverted {
                img.iter().map(|&v| 255.0 - v).collect()
            } else {
                img.clone()
            };
            let mut warnings = Vec::new();
            let geoms = synthetic_geoms(&mut warnings);
            assert!(warnings.iter().any(|w| w.starts_with("L4:")));
            let opts = LocateOptions::default();
            let mut warns = Vec::new();
            let out = run_core(
                &img_use, w, h, &geoms, 1800.0, &mut warns, &opts,
            )
            .unwrap();
            assert_eq!(out.polarity, if inverted { 1 } else { -1 });
            assert_eq!(out.selected.len(), 3, "warnings: {:?}", warns);
            for (level, expected_y) in [("L1", 150.0), ("L2", 300.0), ("L3", 450.0)] {
                let p = out.selected.get(level).expect("level selected");
                let err = ((p.cx - 200.0).powi(2) + (p.cy - expected_y).powi(2)).sqrt();
                assert!(err < 6.0, "{level} center error too large: {err}, {:?}", p);
                assert!((p.lam - 1.0 / 3.0).abs() < 0.025, "{level} lam={}", p.lam);
                assert!(p.phi_deg.abs() < 6.0, "{level} phi={}", p.phi_deg);
                assert!(p.score > 0.2, "{level} score={}", p.score);
            }
        }
    }

    #[test]
    fn dp_allows_missing_middle_level() {
        let mut warnings = Vec::new();
        let geoms = synthetic_geoms(&mut warnings);
        let mut pools: BTreeMap<String, Vec<CoarseCand>> = BTreeMap::new();
        let mk = |x: f64, y: f64, lam: f64, phi: f64| CoarseCand {
            score: 0.5,
            x,
            y,
            lam,
            phi,
        };
        pools.insert("L1".to_string(), vec![mk(200.0, 150.0, 1.0 / 3.0, 0.0)]);
        pools.insert("L3".to_string(), vec![mk(200.0, 450.0, 1.0 / 3.0, 0.0)]);
        let params = Params::default();
        let selected = dp_select(&geoms, &pools, &params);
        assert!(selected.contains_key("L1"));
        assert!(selected.contains_key("L3"));
        assert!(!selected.contains_key("L2"));
    }

    #[test]
    fn candidate_fields_are_parseable_and_preview_written() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let subject = root.join("S01");
        let low_dir = subject.join("低剂量X线序列");
        let high_dir = subject.join("高剂量X线");
        fs::create_dir_all(&low_dir).unwrap();
        fs::create_dir_all(&high_dir).unwrap();
        let (img, w, h) = synthetic_subject_image();

        let low_img = DynamicImage::ImageLuma8(
            image::GrayImage::from_fn(w as u32, h as u32, |x, y| {
                image::Luma([img[y as usize * w + x as usize].clamp(0.0, 255.0) as u8])
            }),
        )
        .to_luma8();
        // write PNG via DynamicImage
        {
            let source = DynamicImage::ImageLuma8(
                image::GrayImage::from_fn(1200, 1800, |_x, _y| image::Luma([10u8])),
            );
            source.save(high_dir.join("R01.png")).unwrap();
        }
        low_img.save(low_dir.join("f0001.png")).unwrap();

        let templates = synthetic_templates();
        let store = crate::store::SubjectStore::new(&subject).unwrap();
        fs::create_dir_all(subject.join(".anno")).unwrap();
        store.save_templates(&templates, None).unwrap();

        let out_path = root.join("preview.png");
        let options = LocateOptions {
            vertebrae: None,
            include_alternatives: true,
            max_alternatives: 2,
        };
        let result = locate_vertebrae(
            "S01",
            "低剂量X线序列",
            "f0001.png",
            Some(root),
            &options,
            Some(&out_path),
        )
        .unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["subject"], "S01");
        assert_eq!(result["series"], "低剂量X线序列");
        assert_eq!(result["image_size"][0], w as i64);
        assert_eq!(result["image_size"][1], h as i64);
        assert_eq!(result["polarity"], -1);
        assert_eq!(result["template_version"], 1);
        assert!(result["template_source"]
            .as_str()
            .unwrap()
            .contains("R01.png"));
        assert!(result["elapsed_ms"].is_u64());
        let candidates = result["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 3);
        let mut seen = BTreeSet::new();
        for cand in candidates {
            let level = cand["vertebra"].as_str().unwrap().to_string();
            seen.insert(level.clone());
            for key in [
                "vertebra",
                "cx",
                "cy",
                "lam",
                "phi_deg",
                "angle_deg",
                "sign",
                "template_version",
                "template_source",
                "score",
                "confidence",
                "source",
            ] {
                assert!(cand.get(key).is_some(), "missing {key} in candidate");
            }
            assert_eq!(cand["sign"], -1);
            assert_eq!(cand["source"], "global_localizer");
            assert!(cand["confidence"].as_f64().unwrap() >= 0.0);
            let phi = cand["phi_deg"].as_f64().unwrap();
            let angle = cand["angle_deg"].as_f64().unwrap();
            let base = templates[&level].endplate.angle_deg;
            let expected = geometry::wrap_deg(base + phi);
            let diff = ((angle - expected + 180.0).rem_euclid(360.0)) - 180.0;
            assert!(diff.abs() < 1e-4, "angle mismatch: {angle} vs {expected}");
        }
        assert!(seen.contains("L1") && seen.contains("L2") && seen.contains("L3"));
        let alts = result["alternatives"].as_object().unwrap();
        assert!(alts.contains_key("L1"));
        assert!(out_path.is_file());
        let bytes = fs::read(&out_path).unwrap();
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));

        // Vertex filter + no output path: only L1 returned and nothing written.
        let filter_opts = LocateOptions {
            vertebrae: Some(vec!["L1".to_string()]),
            include_alternatives: false,
            max_alternatives: 5,
        };
        let out2 = root.join("should_not_be_written.png");
        let filtered = locate_vertebrae(
            "S01",
            "低剂量X线序列",
            "f0001.png",
            Some(root),
            &filter_opts,
            None,
        )
        .unwrap();
        assert_eq!(filtered["candidates"].as_array().unwrap().len(), 1);
        assert_eq!(filtered["candidates"][0]["vertebra"], "L1");
        assert!(!out2.exists());
    }

    fn save_real_predictions(
        result: &Value,
        out_dir: &Path,
        tag: &str,
    ) -> Result<(), String> {
        fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
        let path = out_dir.join(format!("{tag}.json"));
        let text = serde_json::to_string_pretty(result).map_err(|e| e.to_string())?;
        fs::write(path, text).map_err(|e| e.to_string())
    }

    /// Real-frame smoke test. Must be explicitly enabled with environment
    /// variables; returns immediately (no work, no files) when unset.
    ///
    /// Environment:
    /// - `LL_LOCALIZE_DATA_ROOT`: data root (e.g. raw dir or temp subject copy)
    /// - `LL_LOCALIZE_SUBJECT`: subject folder name (default `0001`)
    /// - `LL_LOCALIZE_CASES`: `series|frame|tag;series|frame|tag` (optional)
    /// - `LL_LOCALIZE_OUT`: output directory (default temp dir)
    #[test]
    #[ignore]
    fn real_frames_smoke() {
        let Ok(data_root) = std::env::var("LL_LOCALIZE_DATA_ROOT") else {
            return;
        };
        let data_root = PathBuf::from(data_root);
        let subject =
            std::env::var("LL_LOCALIZE_SUBJECT").unwrap_or_else(|_| "0001".to_string());
        let out_dir = std::env::var("LL_LOCALIZE_OUT")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir().join("rust-localize"));
        let cases_raw = std::env::var("LL_LOCALIZE_CASES").unwrap_or_else(|_| {
            "低剂量X线序列|f0233.jpg|f0233;低剂量X线序列|f0003.jpg|f0003;高剂量X线|R01.jpg|R01"
                .to_string()
        });
        for case in cases_raw.split(';').filter(|s| !s.trim().is_empty()) {
            let parts: Vec<&str> = case.split('|').collect();
            if parts.len() < 3 {
                continue;
            }
            let (series, frame, tag) = (parts[0], parts[1], parts[2]);
            let preview = out_dir.join(format!("{tag}_preview.png"));
            let options = LocateOptions {
                vertebrae: None,
                include_alternatives: std::env::var("LL_LOCALIZE_ALT").is_ok(),
                max_alternatives: std::env::var("LL_LOCALIZE_ALT")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(5),
            };
            match locate_vertebrae(
                &subject,
                series,
                frame,
                Some(&data_root),
                &options,
                Some(&preview),
            ) {
                Ok(value) => {
                    eprintln!(
                        "{tag}: elapsed_ms={} polarity={} candidates={} warnings={}",
                        value["elapsed_ms"],
                        value["polarity"],
                        value["candidates"].as_array().map(|a| a.len()).unwrap_or(0),
                        value["warnings"]
                    );
                    save_real_predictions(&value, &out_dir, tag).unwrap();
                }
                Err(err) => {
                    panic!("{tag} failed: {err}");
                }
            }
        }
    }

    #[test]
    fn s1_specialized_search_recovers_visible_s1_and_rejects_weak_evidence() {
        let w = 400usize;
        let h = 600usize;
        let mut img = vec![0.0f32; w * h];
        let (ex, ey, rx, ry) = (200.0f64, 300.0f64, 150.0, 280.0);
        for y in 0..h {
            for x in 0..w {
                let dx = (x as f64 + 0.5 - ex) / rx;
                let dy = (y as f64 + 0.5 - ey) / ry;
                if dx * dx + dy * dy <= 1.0 {
                    img[y * w + x] = 100.0;
                }
            }
        }
        // Only a visible S1 body exists (no other bones to create false edges).
        let s1_poly = octagon(256.0, 495.0, 28.0, 18.0);
        fill_polygon(&mut img, w, h, &s1_poly, 230.0);

        let mut templates = BTreeMap::new();
        for (level, cx, cy) in [("L5", 600.0, 1350.0), ("S1", 768.0, 1575.0)] {
            let contour = octagon(cx, cy, 84.0, 54.0);
            let template = Template::build(
                level,
                &contour,
                &[0, 1],
                "高剂量X线/R01.png",
                -1,
                2.0,
            )
            .unwrap();
            templates.insert(level.to_string(), template);
        }
        let mut warnings = Vec::new();
        let geoms = build_level_geoms(&templates, 1800.0, &mut warnings);
        let params = Params::default();
        let lam0 = h as f64 / 1800.0;
        let scale = lam0 / (958.0 / 2874.0);
        let sigma = params.sigma0 * scale;
        let (gx, gy) = sobel_normalized_preprocess(&img, w, h, sigma, &params);
        let body = body_region(&img, w, h);
        let mut refined = BTreeMap::new();
        refined.insert(
            "L5".to_string(),
            RefinedPlacement {
                cx: 200.0,
                cy: 420.0,
                lam: 1.0 / 3.0,
                phi_deg: 0.0,
                score: 0.5,
                confidence: None,
            },
        );
        let found = run_s1_specialized(
            &img,
            &gx,
            &gy,
            w,
            h,
            &geoms,
            &refined,
            &body.mask,
            -1.0,
            lam0,
        )
        .expect("S1 search should return an outcome");
        let placement = found
            .placement
            .expect("visible S1 should be accepted at medium/high tier");
        assert!((placement.cx - 256.0).abs() < 12.0, "cx={}", placement.cx);
        assert!((placement.cy - 495.0).abs() < 12.0, "cy={}", placement.cy);
        assert!(placement.score > 0.30, "comb score={}", placement.score);
        assert!(matches!(found.tier.as_str(), "high" | "medium"));
        let conf = placement.confidence.unwrap_or(0.0);
        assert!(conf > 0.3 && conf < 0.95, "confidence={conf}");

        // No gradient evidence -> tier stays very_low and S1 is not filled.
        let zeros = vec![0.0f32; w * h];
        let body_zero = body_region(&zeros, w, h);
        let outcome = run_s1_specialized(
            &zeros,
            &zeros,
            &zeros,
            w,
            h,
            &geoms,
            &refined,
            &body_zero.mask,
            -1.0,
            lam0,
        )
        .expect("S1 search should still classify weak evidence");
        assert!(outcome.placement.is_none());
        assert!(
            matches!(outcome.tier.as_str(), "very_low" | "low" | "out_of_fov"),
            "tier={}",
            outcome.tier
        );
    }

    #[test]
    fn s1_tier_thresholds_match_prototype_calibration() {
        // Low-dose cases (from prototype B's 9-frame calibration table).
        let low_cases = [
            // (comb, ep, ep_pos_frac, z_ep, raw_line_snr, prior_pen, expected tier/action)
            (0.463, 0.499, 1.00, 2.77, 0.64, 0.030, "medium", "candidate_visible_low_contrast_review"),
            (0.431, 0.529, 1.00, 2.58, 0.71, 0.038, "low", "default_missing_review"),
            (0.238, 0.288, 0.89, 1.49, 0.75, 0.054, "very_low", "do_not_fill_missing"),
            (0.226, 0.305, 0.79, 1.11, 0.41, 0.067, "very_low", "do_not_fill_missing"),
            (0.253, 0.332, 0.84, 1.42, 0.82, 0.054, "very_low", "do_not_fill_missing"),
            (0.262, 0.286, 0.84, 1.38, 0.71, 0.056, "very_low", "do_not_fill_missing"),
        ];
        for (comb, ep, frac, z, snr, pen, tier, action) in low_cases {
            let got = classify_s1_tier(true, comb, ep, frac, z, snr, pen, true);
            assert_eq!(got, (tier, action), "low case comb={comb}");
        }
        // High-dose cases.
        let high_cases = [
            (0.613, 0.656, 1.00, 3.43, 4.66, 0.023, "high", "auto_fill"),
            (0.507, 0.706, 1.00, 3.20, 7.71, 0.065, "high", "auto_fill"),
            (0.395, 0.500, 0.89, 2.52, 4.25, 0.182, "medium", "fill_with_review"),
        ];
        for (comb, ep, frac, z, snr, pen, tier, action) in high_cases {
            let got = classify_s1_tier(false, comb, ep, frac, z, snr, pen, true);
            assert_eq!(got, (tier, action), "high case comb={comb}");
        }
        // Out-of-FOV always overrides.
        assert_eq!(
            classify_s1_tier(false, 0.61, 0.66, 1.0, 3.4, 4.6, 0.02, false),
            ("out_of_fov", "do_not_fill_or_missing_but_review_fov")
        );
        // Confidence calibration stays ordered and not inflated.
        let c_high = s1_tier_confidence("high", 0.613);
        let c_med = s1_tier_confidence("medium", 0.463);
        let c_low = s1_tier_confidence("low", 0.431);
        assert!(c_high > c_med && c_med > c_low && c_high <= 0.90);
        assert!(c_med <= 0.55);
    }
}
