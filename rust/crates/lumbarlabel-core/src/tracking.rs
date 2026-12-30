//! Fast local similarity tracking between adjacent frames.
//!
//! Faithful Rust port of `lumbarlabel/core/tracking.py` (local patch /
//! normalized cross-correlation optimizer, no OpenCV/SciPy).

use ndarray::Array2;

use crate::geometry;
use crate::models::Transform;

fn rotation(phi_deg: f64) -> [[f64; 2]; 2] {
    let phi = phi_deg.to_radians();
    let (c, s) = (phi.cos(), phi.sin());
    [[c, -s], [s, c]]
}

fn bilinear(image: &Array2<f32>, xs: f64, ys: f64) -> f32 {
    let (h_f, w_f) = image.dim();
    if xs < 0.0 || xs > (w_f as f64 - 1.0) || ys < 0.0 || ys > (h_f as f64 - 1.0) {
        return 0.0;
    }
    let x = xs as f32;
    let y = ys as f32;
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let x1 = (x0 + 1).min(w_f as i32 - 1);
    let y1 = (y0 + 1).min(h_f as i32 - 1);
    let wx = x - x0 as f32;
    let wy = y - y0 as f32;
    let v00 = image[[y0 as usize, x0 as usize]];
    let v10 = image[[y0 as usize, x1 as usize]];
    let v01 = image[[y1 as usize, x0 as usize]];
    let v11 = image[[y1 as usize, x1 as usize]];
    let top = v00 * (1.0 - wx) + v10 * wx;
    let bottom = v01 * (1.0 - wx) + v11 * wx;
    top * (1.0 - wy) + bottom * wy
}

pub fn track_similarity(
    first: &Array2<f32>,
    second: &Array2<f32>,
    contour: &[[f64; 2]],
    previous_centroid: [f64; 2],
    seed: Transform,
) -> Result<(Transform, f64), String> {
    if contour.is_empty() {
        return Ok((seed, 0.0));
    }
    if !contour.iter().all(|p| p[0].is_finite() && p[1].is_finite())
        || !previous_centroid
            .iter()
            .all(|v| v.is_finite())
        || !seed.cx.is_finite()
        || !seed.cy.is_finite()
        || !seed.lam.is_finite()
        || !seed.phi_deg.is_finite()
    {
        return Err("non-finite tracking input".to_string());
    }
    let c_src = previous_centroid;
    let pcx = seed.cx;
    let pcy = seed.cy;
    let plam = seed.lam;
    let pphi = seed.phi_deg;
    let r_prev = rotation(pphi);
    let p_prev: Vec<[f64; 2]> = contour
        .iter()
        .map(|p| {
            let dx = p[0] - c_src[0];
            let dy = p[1] - c_src[1];
            [
                pcx + (r_prev[0][0] * dx + r_prev[0][1] * dy) * plam,
                pcy + (r_prev[1][0] * dx + r_prev[1][1] * dy) * plam,
            ]
        })
        .collect();
    let (height, width) = second.dim();
    let (first_h, first_w) = first.dim();
    if height == 0 || width == 0 || first_h == 0 || first_w == 0 {
        return Ok((seed, 0.0));
    }
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in &p_prev {
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    let span = (max_x - min_x).max(max_y - min_y);
    let margin = 10.0f64.max(span * 0.18);
    let x0 = ((min_x - margin).floor() as i64).max(0) as i32;
    let y0 = ((min_y - margin).floor() as i64).max(0) as i32;
    let x1 = (((max_x + margin).ceil() as i64) + 1).min(width as i64) as i32;
    let y1 = (((max_y + margin).ceil() as i64) + 1).min(height as i64) as i32;
    if x1 - x0 < 4 || y1 - y0 < 4 {
        return Ok((seed, 0.0));
    }

    // Contour mask over the cropped patch (row-major sample order).
    let mut mask_indices_flat: Vec<usize> = Vec::new();
    let (cw, ch) = ((x1 - x0) as usize, (y1 - y0) as usize);
    for ly in 0..ch {
        let yg = y0 + ly as i32;
        for lx in 0..cw {
            let xg = x0 + lx as i32;
            if geometry::point_in_polygon([xg as f64, yg as f64], &p_prev) {
                mask_indices_flat.push(ly * cw + lx);
            }
        }
    }
    if mask_indices_flat.len() < 8 {
        return Ok((seed, 0.0));
    }
    let max_samples = 420usize;
    let mut mask_indices = mask_indices_flat;
    if mask_indices.len() > max_samples {
        let stride = (mask_indices.len() + max_samples - 1) / max_samples;
        mask_indices = mask_indices
            .into_iter()
            .step_by(stride)
            .collect();
    }
    let mut dst_pts: Vec<[f64; 2]> = Vec::with_capacity(mask_indices.len());
    let mut next_vals: Vec<f32> = Vec::with_capacity(mask_indices.len());
    for &flat in &mask_indices {
        let ly = flat / cw;
        let lx = flat % cw;
        let xg = x0 + lx as i32;
        let yg = y0 + ly as i32;
        dst_pts.push([xg as f64, yg as f64]);
        next_vals.push(second[[yg as usize, xg as usize]]);
    }
    let next_mean = next_vals.iter().map(|&v| v as f64).sum::<f64>() / next_vals.len() as f64;
    let next_zero: Vec<f64> = next_vals.iter().map(|&v| v as f64 - next_mean).collect();
    let next_norm = next_zero.iter().map(|v| v * v).sum::<f64>().sqrt() + 1e-6;

    let score = |transform: &[f64]| -> f64 {
        let cx = transform[0];
        let cy = transform[1];
        let lam = transform[2];
        let phi = transform[3];
        if lam <= 0.05 || lam >= 2.5 {
            return -1.0;
        }
        let r = rotation(phi);
        let mut vals: Vec<f64> = Vec::with_capacity(dst_pts.len());
        for dst in &dst_pts {
            let dx = dst[0] - cx;
            let dy = dst[1] - cy;
            // row vector @ R = [dx*c + dy*s, -dx*s + dy*c]
            let tpl_x = (r[0][0] * dx + r[1][0] * dy) / lam + c_src[0];
            let tpl_y = (r[0][1] * dx + r[1][1] * dy) / lam + c_src[1];
            let ux = tpl_x - c_src[0];
            let uy = tpl_y - c_src[1];
            let prev_x = (r_prev[0][0] * ux + r_prev[0][1] * uy) * plam + pcx;
            let prev_y = (r_prev[1][0] * ux + r_prev[1][1] * uy) * plam + pcy;
            vals.push(bilinear(first, prev_x, prev_y) as f64);
        }
        let mean = vals.iter().sum::<f64>() / vals.len().max(1) as f64;
        let mut dot = 0.0;
        let mut sq = 0.0;
        for (i, v) in vals.iter().enumerate() {
            let z = *v - mean;
            dot += z * next_zero[i];
            sq += z * z;
        }
        let denom = sq.sqrt() * next_norm + 1e-6;
        dot / denom
    };

    let mut best = vec![pcx, pcy, plam, pphi];
    let mut best_score = score(&best);
    let mut steps = [4.0f64, 4.0, 0.02, 1.5];
    for _round in 0..5 {
        let mut improved = true;
        let mut guard = 0;
        while improved && guard < 12 {
            improved = false;
            guard += 1;
            for index in 0..4 {
                let step = steps[index];
                for sign in [1.0f64, -1.0] {
                    let mut candidate = best.clone();
                    candidate[index] += sign * step;
                    if index == 2 {
                        candidate[index] = candidate[index].clamp(0.05, 2.5);
                    }
                    let val = score(&candidate);
                    if val > best_score + 1e-4 {
                        best = candidate;
                        best_score = val;
                        improved = true;
                        break;
                    }
                }
                if improved {
                    break;
                }
            }
        }
        for s in steps.iter_mut() {
            *s *= 0.5;
        }
    }

    Ok((
        Transform::new(best[0], best[1], best[2], best[3]),
        best_score,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_frame(cx: f64, cy: f64, lam: f64, phi: f64) -> Array2<f32> {
        let size = 200usize;
        let mut out = Array2::zeros((size, size));
        let rad = phi.to_radians();
        let (c, s) = (rad.cos(), rad.sin());
        for y in 0..size {
            for x in 0..size {
                let dx = x as f64 - cx;
                let dy = y as f64 - cy;
                let fx = (dx * c + dy * s) / lam;
                let fy = (-dx * s + dy * c) / lam;
                let mask = fx.abs() < 22.0 && fy.abs() < 14.0;
                let stripe = (fx - 7.0).abs() < 3.0 && fy.abs() < 12.0;
                let background =
                    40.0 + 20.0 * (fx * 0.3).sin() * (fy * 0.4).cos();
                let value = if mask {
                    180.0 + 40.0 * (fx * 0.2).cos()
                } else {
                    background
                };
                let value = if stripe { 90.0 } else { value };
                out[[y, x]] = value as f32;
            }
        }
        out
    }

    #[test]
    fn tracking_recovers_similarity_motion() {
        let first = make_frame(100.0, 100.0, 1.0, 0.0);
        let second = make_frame(104.0, 96.0, 1.08, 4.0);
        let contour = [
            [-22.0, -14.0],
            [22.0, -14.0],
            [22.0, 14.0],
            [-22.0, 14.0],
        ];
        let (result, score) = track_similarity(
            &first,
            &second,
            &contour,
            [0.0, 0.0],
            Transform::new(100.0, 100.0, 1.0, 0.0),
        )
        .unwrap();
        assert!(score > 0.85, "score={score}");
        assert!((result.cx - 104.0).abs() < 1.5, "cx={}", result.cx);
        assert!((result.cy - 96.0).abs() < 1.5, "cy={}", result.cy);
        assert!((result.lam - 1.08).abs() < 0.05, "lam={}", result.lam);
        assert!((result.phi_deg - 4.0).abs() < 0.6, "phi={}", result.phi_deg);
    }
}
