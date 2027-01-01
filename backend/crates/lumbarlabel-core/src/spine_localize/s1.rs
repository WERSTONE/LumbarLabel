//! S1 specialized template scoring, prior, visibility and tiered classification.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::geometry;
use crate::json_util::{round4, round6};

use super::geom::{resample_contour, LevelGeom};
use super::preprocess::{bilinear_at, gaussian_blur_f32, max_filter_square, resize_area};
use super::refine::{powell_minimize, RefinedPlacement};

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

pub(super) fn classify_s1_tier(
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

pub(super) fn s1_tier_confidence(tier: &str, comb: f64) -> f64 {
    match tier {
        "high" => 0.65 + 0.20 * ((comb - 0.50) / 0.15).clamp(0.0, 1.0),
        "medium" => 0.30 + 0.20 * ((comb - 0.35) / 0.15).clamp(0.0, 1.0),
        "low" => 0.15 + 0.10 * ((comb - 0.30) / 0.15).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

pub(super) struct S1Outcome {
    pub(super) placement: Option<RefinedPlacement>,
    pub(super) classification: Value,
    pub(super) tier: String,
    pub(super) action: String,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_s1_specialized(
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
