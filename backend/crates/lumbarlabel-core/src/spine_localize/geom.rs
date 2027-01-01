//! Template-derived level geometry and contour sampling.

use std::collections::BTreeMap;
use std::path::Path;

use crate::geometry;
use crate::models::{Template, VERTEBRAE};

use super::params::Params;

// ---------------------------------------------------------------------------
// Template geometry
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(super) struct SampleGeom {
    pub(super) rel: Vec<[f32; 2]>,
    pub(super) norm: Vec<[f32; 2]>,
    pub(super) w: Vec<f32>,
    pub(super) rmax: f64,
}

#[derive(Debug, Clone)]
pub(super) struct LevelGeom {
    pub(super) level: String,
    pub(super) raw_contour: Vec<[f64; 2]>,
    pub(super) endplate_arc: Vec<[f64; 2]>,
    pub(super) centroid: [f64; 2],
    pub(super) angle_deg: f64,
    pub(super) linear_size: f64,
    pub(super) sign: i32,
    pub(super) source_image: String,
    pub(super) version: i32,
    pub(super) coarse: SampleGeom,
    pub(super) full: SampleGeom,
    pub(super) src_y_norm: f64,
}

pub(super) fn resample_contour(raw: &[[f64; 2]], n: usize) -> Vec<[f32; 2]> {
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

pub(super) fn build_level_geoms(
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

pub(super) fn resolve_source_dimensions(root: &Path, source_image: &str) -> Option<(u32, u32)> {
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
