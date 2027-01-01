//! Full-resolution Powell refinement over unary scores and chain pair costs.

use std::collections::BTreeMap;

use crate::models::VERTEBRAE;

use super::candidates::CoarseCand;
use super::chain::pairwise_cost_vals;
use super::geom::{LevelGeom, SampleGeom};
use super::params::Params;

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
pub(super) fn powell_minimize<F: FnMut(&[f64; 4]) -> f64>(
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
pub(super) struct RefinedPlacement {
    pub(super) cx: f64,
    pub(super) cy: f64,
    pub(super) lam: f64,
    pub(super) phi_deg: f64,
    pub(super) score: f64,
    /// Optional calibrated confidence override (used by the S1 tier model).
    pub(super) confidence: Option<f64>,
}

pub(super) fn refine_selected(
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
