//! Coarse contour-gradient candidate generation and NMS.

use super::geom::{LevelGeom, SampleGeom};
use super::params::Params;
use super::preprocess::max_filter_square;

// ---------------------------------------------------------------------------
// Coarse candidate generation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(super) struct CoarseCand {
    pub(super) score: f64,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) lam: f64,
    pub(super) phi: f64,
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
pub(super) fn generate_level_candidates(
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
