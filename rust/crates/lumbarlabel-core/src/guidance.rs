//! Image-edge guidance for template placement (pure ndarray, no OpenCV).
//!
//! Faithful Rust port of `lumbarlabel/core/guidance.py`.

use ndarray::Array2;

use crate::geometry;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GuidanceSuggestion {
    pub dx: i32,
    pub dy: i32,
    pub baseline_score: f64,
    pub best_score: f64,
    pub gain: f64,
}

/// Match NumPy's `np.rint` (round-half-to-even) used by the Python port.
fn py_rint(value: f64) -> f64 {
    value.round_ties_even()
}

fn closed_points(contour: &[[f64; 2]], step: f64) -> Vec<[f64; 2]> {
    let mut points = contour.to_vec();
    if points.len() < 2 {
        return points;
    }
    let first = points[0];
    let last = points[points.len() - 1];
    let same = (first[0] - last[0]).abs() <= 1e-8 && (first[1] - last[1]).abs() <= 1e-8;
    if !same {
        points.push(first);
    }
    geometry::resample_polyline(&points, step)
}

fn normals(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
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
            (points[1][0] - points[0][0], points[1][1] - points[0][1])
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
        let mut norm = (tx * tx + ty * ty).sqrt();
        if norm < 1e-9 {
            norm = 1.0;
        }
        let (tx, ty) = (tx / norm, ty / norm);
        out[i] = [-ty, tx];
    }
    out
}

fn gradient_axis(gray: &Array2<f32>, axis: usize) -> Array2<f32> {
    let (h, w) = gray.dim();
    let mut out = Array2::zeros((h, w));
    if axis == 0 {
        if h < 2 {
            return out;
        }
        for x in 0..w {
            out[[0, x]] = gray[[1, x]] - gray[[0, x]];
            for y in 1..h - 1 {
                out[[y, x]] = (gray[[y + 1, x]] - gray[[y - 1, x]]) * 0.5;
            }
            out[[h - 1, x]] = gray[[h - 1, x]] - gray[[h - 2, x]];
        }
    } else {
        if w < 2 {
            return out;
        }
        for y in 0..h {
            out[[y, 0]] = gray[[y, 1]] - gray[[y, 0]];
            for x in 1..w - 1 {
                out[[y, x]] = (gray[[y, x + 1]] - gray[[y, x - 1]]) * 0.5;
            }
            out[[y, w - 1]] = gray[[y, w - 1]] - gray[[y, w - 2]];
        }
    }
    out
}

fn gradients(gray: &Array2<f32>) -> (Array2<f32>, Array2<f32>, Array2<f32>) {
    let gx = gradient_axis(gray, 1);
    let gy = gradient_axis(gray, 0);
    let (h, w) = gray.dim();
    let magnitude = Array2::from_shape_fn((h, w), |(y, x)| {
        (gx[[y, x]] * gx[[y, x]] + gy[[y, x]] * gy[[y, x]]).sqrt()
    });
    (gx, gy, magnitude)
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
    let hi = pos.ceil() as usize;
    let frac = pos - lo as f64;
    let a = sorted[lo] as f64;
    let b = sorted[hi.min(sorted.len() - 1)] as f64;
    a * (1.0 - frac) + b * frac
}

fn percentile(values: &[f32], q: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    percentile_sorted(&sorted, q)
}

pub fn edge_score(gray: &Array2<f32>, contour: &[[f64; 2]]) -> f64 {
    let points = closed_points(contour, 3.0);
    let (height, width) = gray.dim();
    if points.len() < 3 || height == 0 || width == 0 {
        return 0.0;
    }
    let normals = normals(&points);
    let (gx, gy, magnitude) = gradients(gray);
    let flat: Vec<f32> = magnitude.iter().copied().collect();
    let mut scale = percentile(&flat, 99.0);
    if scale == 0.0 {
        scale = 1.0;
    }
    let mut sum = 0.0f64;
    for (i, p) in points.iter().enumerate() {
        let x = py_rint(p[0]).clamp(0.0, (width - 1) as f64) as usize;
        let y = py_rint(p[1]).clamp(0.0, (height - 1) as f64) as usize;
        let gx_s = gx[[y, x]] as f64;
        let gy_s = gy[[y, x]] as f64;
        let mag_s = magnitude[[y, x]] as f64;
        let normal = normals[i];
        let alignment = (gx_s * normal[0] + gy_s * normal[1]).abs();
        let alignment = alignment / mag_s.max(1e-6);
        let strength = (mag_s / scale).clamp(0.0, 1.0);
        sum += strength * alignment;
    }
    (sum / points.len() as f64) as f64
}

pub fn suggest_translation(
    gray: &Array2<f32>,
    contour: &[[f64; 2]],
    search: i32,
) -> Option<GuidanceSuggestion> {
    let points = closed_points(contour, 3.0);
    let (height, width) = gray.dim();
    if points.len() < 3 || height == 0 || width == 0 {
        return None;
    }
    if search < 0 {
        return None;
    }
    let normals = normals(&points);
    let (gx, gy, magnitude) = gradients(gray);
    let flat: Vec<f32> = magnitude.iter().copied().collect();
    let mut scale = percentile(&flat, 99.0);
    if scale == 0.0 {
        scale = 1.0;
    }
    let base_x: Vec<i32> = points.iter().map(|p| py_rint(p[0]) as i32).collect();
    let base_y: Vec<i32> = points.iter().map(|p| py_rint(p[1]) as i32).collect();
    let sample_count = points.len() as f64;

    let score_at = |dx: i32, dy: i32| -> f64 {
        let mut total = 0.0f64;
        let mut any_inside = false;
        for i in 0..points.len() {
            let xs = base_x[i] + dx;
            let ys = base_y[i] + dy;
            if xs < 0 || xs >= width as i32 || ys < 0 || ys >= height as i32 {
                continue;
            }
            any_inside = true;
            let xi = xs as usize;
            let yi = ys as usize;
            let gx_s = gx[[yi, xi]] as f64;
            let gy_s = gy[[yi, xi]] as f64;
            let mag_s = magnitude[[yi, xi]] as f64;
            let normal = normals[i];
            let alignment = (gx_s * normal[0] + gy_s * normal[1]).abs();
            let alignment = alignment / mag_s.max(1e-6);
            let strength = (mag_s / scale).clamp(0.0, 1.0);
            total += strength * alignment;
        }
        if !any_inside {
            0.0
        } else {
            total / sample_count
        }
    };

    let mut best: Option<(i32, i32, f64)> = None;
    let mut baseline: Option<f64> = None;
    for dy in -search..=search {
        for dx in -search..=search {
            let score = score_at(dx, dy);
            if dx == 0 && dy == 0 {
                baseline = Some(score);
            }
            if best.is_none() || score > best.unwrap().2 {
                best = Some((dx, dy, score));
            }
        }
    }
    let (dx, dy, best_score) = best?;
    if best_score <= 1e-9 {
        return None;
    }
    let baseline_score = baseline.unwrap_or(0.0);
    Some(GuidanceSuggestion {
        dx,
        dy,
        baseline_score,
        best_score,
        gain: best_score - baseline_score,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ndarray::s;

    fn rectangle(x1: f64, y1: f64, x2: f64, y2: f64) -> Vec<[f64; 2]> {
        vec![[x1, y1], [x2, y1], [x2, y2], [x1, y2]]
    }

    #[test]
    fn edge_guidance_moves_contour_to_edges() {
        let mut gray = Array2::zeros((100, 100));
        gray.slice_mut(s![30..70, 30..70]).fill(220.0);
        let shifted = rectangle(34.0, 34.0, 74.0, 74.0);
        let aligned = rectangle(30.0, 30.0, 70.0, 70.0);
        assert!(edge_score(&gray, &aligned) > edge_score(&gray, &shifted));
        let suggestion = suggest_translation(&gray, &shifted, 8).unwrap();
        assert!(suggestion.dx <= -2 && suggestion.dy <= -2);
        assert!(suggestion.gain > 0.0);
    }

    #[test]
    fn empty_guidance_is_safe() {
        let gray = Array2::zeros((20, 20));
        assert!(suggest_translation(&gray, &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]], 2).is_none());
    }

    #[test]
    fn edge_score_uses_python_rint_ties_to_even() {
        assert_eq!(py_rint(0.5), 0.0);
        assert_eq!(py_rint(1.5), 2.0);
        assert_eq!(py_rint(2.5), 2.0);
        assert_eq!(py_rint(4.5), 4.0);
        assert_eq!(py_rint(-0.5), 0.0);

        let mut gray = Array2::zeros((8, 8));
        for y in 0..8 {
            for x in 0..8 {
                gray[[y, x]] = (x as f32) * 10.0 + (y as f32) * 3.0;
            }
        }
        let contour = vec![[1.5, 1.5], [4.5, 1.5], [4.5, 4.5], [1.5, 4.5]];
        // Matches Python guidance.edge_score on the same array/contour.
        let expected = 0.6147689742522908;
        assert!((edge_score(&gray, &contour) - expected).abs() < 1e-9);
    }

    #[test]
    fn suggest_translation_does_not_clip_outside_samples_to_border() {
        let mut gray = Array2::zeros((40, 40));
        gray.slice_mut(s![.., 39..40]).fill(255.0);
        let contour = rectangle(46.0, 10.0, 50.0, 30.0);
        assert!(suggest_translation(&gray, &contour, 4).is_none());
    }
}
