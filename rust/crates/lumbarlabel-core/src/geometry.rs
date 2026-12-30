//! Pure geometry for the lumbar annotation tool.
//!
//! All coordinates are image pixels: x to the right, y downwards. Angles are
//! in degrees in the image frame. This is a faithful Rust port of
//! `lumbarlabel/core/geometry.py` (no numpy dependency, pure f64 math).

pub type Point = [f64; 2];

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum GeometryError {
    #[error("expected an (N, 2) array: {0}")]
    InvalidShape(String),
    #[error("empty polygon")]
    EmptyPolygon,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("{0}")]
    Degenerate(String),
    #[error("{0}")]
    IndexOutOfRange(String),
}

// --------------------------------------------------------------------------
// polygon primitives
// --------------------------------------------------------------------------

fn mean_point(points: &[Point]) -> Point {
    let n = points.len() as f64;
    let mut sx = 0.0;
    let mut sy = 0.0;
    for p in points {
        sx += p[0];
        sy += p[1];
    }
    [sx / n, sy / n]
}

pub fn polygon_signed_area(points: &[Point]) -> f64 {
    let n = points.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..n {
        let j = (i + 1) % n;
        sum += points[i][0] * points[j][1] - points[i][1] * points[j][0];
    }
    0.5 * sum
}

pub fn polygon_area(points: &[Point]) -> f64 {
    polygon_signed_area(points).abs()
}

pub fn polygon_centroid(points: &[Point]) -> Result<Point, GeometryError> {
    let n = points.len();
    if n == 0 {
        return Err(GeometryError::EmptyPolygon);
    }
    if n < 3 {
        return Ok(mean_point(points));
    }
    let mut cross_sum = 0.0;
    let mut cx_sum = 0.0;
    let mut cy_sum = 0.0;
    for i in 0..n {
        let j = (i + 1) % n;
        let xi = points[i][0];
        let yi = points[i][1];
        let xj = points[j][0];
        let yj = points[j][1];
        let cross = xi * yj - xj * yi;
        cross_sum += cross;
        cx_sum += (xi + xj) * cross;
        cy_sum += (yi + yj) * cross;
    }
    let signed = 0.5 * cross_sum;
    if signed.abs() < 1e-12 {
        return Ok(mean_point(points));
    }
    Ok([cx_sum / (6.0 * signed), cy_sum / (6.0 * signed)])
}

/// True only for a proper crossing (shared endpoints do not count).
pub fn segments_cross(a: Point, b: Point, c: Point, d: Point, eps: f64) -> bool {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let cd = [d[0] - c[0], d[1] - c[1]];
    let denom = ab[0] * cd[1] - ab[1] * cd[0];
    if denom.abs() < eps {
        return false;
    }
    let ac = [c[0] - a[0], c[1] - a[1]];
    let t = (ac[0] * cd[1] - ac[1] * cd[0]) / denom;
    let u = (ac[0] * ab[1] - ac[1] * ab[0]) / denom;
    eps < t && t < 1.0 - eps && eps < u && u < 1.0 - eps
}

pub fn is_self_intersecting(points: &[Point]) -> bool {
    let n = points.len();
    if n < 4 {
        return false;
    }
    for i in 0..n {
        let a = points[i];
        let b = points[(i + 1) % n];
        for j in (i + 1)..n {
            if j == i || (j + 1) % n == i || (i + 1) % n == j {
                continue;
            }
            let c = points[j];
            let d = points[(j + 1) % n];
            if segments_cross(a, b, c, d, 1e-9) {
                return true;
            }
        }
    }
    false
}

/// Ray casting; boundary counts as inside (approximate, matching Python).
pub fn point_in_polygon(point: Point, points: &[Point]) -> bool {
    let x = point[0];
    let y = point[1];
    let n = points.len();
    let mut inside = false;
    for i in 0..n {
        let p1 = points[i];
        let p2 = points[(i + 1) % n];
        let (x1, y1) = (p1[0], p1[1]);
        let (x2, y2) = (p2[0], p2[1]);
        if (y1 > y) != (y2 > y) {
            let xin = x1 + (y - y1) * (x2 - x1) / (y2 - y1);
            if xin > x {
                inside = !inside;
            }
        }
    }
    inside
}

pub fn nearest_vertex(
    points: &[Point],
    point: Point,
) -> Result<(usize, f64), GeometryError> {
    if points.is_empty() {
        return Err(GeometryError::InvalidInput(
            "nearest_vertex needs at least one point".to_string(),
        ));
    }
    let mut best_index = 0usize;
    let mut best_dist = f64::INFINITY;
    for (index, p) in points.iter().enumerate() {
        let dx = p[0] - point[0];
        let dy = p[1] - point[1];
        let dist = (dx * dx + dy * dy).sqrt();
        if dist < best_dist {
            best_dist = dist;
            best_index = index;
        }
    }
    Ok((best_index, best_dist))
}

// --------------------------------------------------------------------------
// arcs and lines
// --------------------------------------------------------------------------

pub fn resample_polyline(points: &[Point], step: f64) -> Vec<Point> {
    if points.len() < 2 {
        return points.to_vec();
    }
    // Drop consecutive duplicate vertices (segment length <= 1e-9).
    let mut filtered: Vec<Point> = Vec::with_capacity(points.len());
    filtered.push(points[0]);
    for i in 1..points.len() {
        let dx = points[i][0] - points[i - 1][0];
        let dy = points[i][1] - points[i - 1][1];
        let dist = (dx * dx + dy * dy).sqrt();
        if dist > 1e-9 {
            filtered.push(points[i]);
        }
    }
    if filtered.len() < 2 {
        return filtered;
    }
    let mut cum: Vec<f64> = Vec::with_capacity(filtered.len());
    cum.push(0.0);
    let mut total = 0.0;
    for i in 1..filtered.len() {
        let dx = filtered[i][0] - filtered[i - 1][0];
        let dy = filtered[i][1] - filtered[i - 1][1];
        total += (dx * dx + dy * dy).sqrt();
        cum.push(total);
    }
    if total <= 0.0 {
        return vec![filtered[0]];
    }
    let effective_step = step.max(0.1);
    let count = (((total / effective_step).ceil() as i64) + 1).max(2) as usize;
    let last_index = filtered.len() - 1;

    let interp = |t: f64, axis: usize| -> f64 {
        if t <= cum[0] {
            return filtered[0][axis];
        }
        if t >= total {
            return filtered[last_index][axis];
        }
        // Find the segment containing t.
        let mut lo = 0usize;
        let mut hi = last_index;
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if cum[mid] <= t {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let c0 = cum[lo];
        let c1 = cum[lo + 1];
        if c1 <= c0 {
            return filtered[lo][axis];
        }
        let frac = (t - c0) / (c1 - c0);
        filtered[lo][axis] + (filtered[lo + 1][axis] - filtered[lo][axis]) * frac
    };

    let mut out = Vec::with_capacity(count);
    let denom = (count - 1) as f64;
    for j in 0..count {
        let t = if j == count - 1 {
            total
        } else {
            total * (j as f64) / denom
        };
        out.push([interp(t, 0), interp(t, 1)]);
    }
    out
}

fn mod_index(value: i64, count: usize) -> usize {
    let c = count as i64;
    value.rem_euclid(c) as usize
}

fn build_arc(a: usize, b: usize, count: usize, forward: bool) -> Vec<usize> {
    let a_i = a as i64;
    let b_i = b as i64;
    let distance = if forward {
        (b_i - a_i).rem_euclid(count as i64)
    } else {
        (a_i - b_i).rem_euclid(count as i64)
    };
    let mut out = Vec::with_capacity(distance as usize + 1);
    for k in 0..=(distance as i64) {
        let idx = if forward {
            mod_index(a_i + k, count)
        } else {
            mod_index(a_i - k, count)
        };
        out.push(idx);
    }
    out
}

fn arc_path_length(points: &[Point], indices: &[usize]) -> f64 {
    if indices.len() < 2 {
        return 0.0;
    }
    let mut length = 0.0;
    for pair in indices.windows(2) {
        let p = points[pair[0]];
        let q = points[pair[1]];
        let dx = q[0] - p[0];
        let dy = q[1] - p[1];
        length += (dx * dx + dy * dy).sqrt();
    }
    length
}

fn arc_indices_impl(
    count: usize,
    points: Option<&[Point]>,
    a: i64,
    b: i64,
    long: bool,
) -> Result<Vec<usize>, GeometryError> {
    if count < 2 {
        return Err(GeometryError::InvalidInput(
            "polygon needs at least two vertices".to_string(),
        ));
    }
    let aa = mod_index(a, count);
    let bb = mod_index(b, count);
    let forward = build_arc(aa, bb, count, true);
    let backward = build_arc(aa, bb, count, false);
    let use_forward = match points {
        None => forward.len() <= backward.len(),
        Some(pts) => {
            arc_path_length(pts, &forward) <= arc_path_length(pts, &backward)
        }
    };
    let (shorter, longer) = if use_forward {
        (forward, backward)
    } else {
        (backward, forward)
    };
    Ok(if long { longer } else { shorter })
}

/// Ordered vertex indices from a to b along the polygon boundary using the
/// legacy vertex-count rule (integer source).
pub fn arc_indices(
    count: usize,
    a: i64,
    b: i64,
    long: bool,
) -> Result<Vec<usize>, GeometryError> {
    arc_indices_impl(count, None, a, b, long)
}

/// Ordered vertex indices from a to b along the polygon boundary choosing the
/// shorter arc by actual polyline length.
pub fn arc_indices_points(
    points: &[Point],
    a: i64,
    b: i64,
    long: bool,
) -> Result<Vec<usize>, GeometryError> {
    arc_indices_impl(points.len(), Some(points), a, b, long)
}

pub fn arc_points(
    points: &[Point],
    indices: &[usize],
) -> Result<Vec<Point>, GeometryError> {
    let mut out = Vec::with_capacity(indices.len());
    for &index in indices {
        if index >= points.len() {
            return Err(GeometryError::IndexOutOfRange(format!(
                "index {index} out of range for {} points",
                points.len()
            )));
        }
        out.push(points[index]);
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
pub struct LineFit {
    pub center: Point,
    pub direction: Point,
    pub normal: Point,
    pub angle_rad: f64,
    pub span: f64,
    pub rms: f64,
}

/// Total-least-squares (PCA) line fit.
pub fn fit_line(points: &[Point]) -> Result<LineFit, GeometryError> {
    if points.len() < 2 {
        return Err(GeometryError::Degenerate(
            "line fit needs at least two distinct points".to_string(),
        ));
    }
    // At least two distinct points (exact comparison like np.unique).
    let first = points[0];
    let has_distinct = points[1..]
        .iter()
        .any(|p| p[0] != first[0] || p[1] != first[1]);
    if !has_distinct {
        return Err(GeometryError::Degenerate(
            "line fit needs at least two distinct points".to_string(),
        ));
    }
    let center = mean_point(points);
    let mut a = 0.0;
    let mut b = 0.0;
    let mut d = 0.0;
    let centered: Vec<Point> = points
        .iter()
        .map(|p| [p[0] - center[0], p[1] - center[1]])
        .collect();
    for p in &centered {
        a += p[0] * p[0];
        b += p[0] * p[1];
        d += p[1] * p[1];
    }
    // Dominant eigenvector of the 2x2 covariance matrix.
    let theta = 0.5 * (2.0 * b).atan2(a - d);
    let mut direction = [theta.cos(), theta.sin()];
    let norm = (direction[0] * direction[0] + direction[1] * direction[1]).sqrt();
    if norm < 1e-12 {
        return Err(GeometryError::Degenerate("degenerate line fit".to_string()));
    }
    direction = [direction[0] / norm, direction[1] / norm];
    // Canonical sign: match numpy's usual positive-x / upward-vertical
    // direction for the ordinary increasing-coordinate inputs.
    if direction[0] < 0.0 || (direction[0].abs() <= 1e-12 && direction[1] < 0.0) {
        direction = [-direction[0], -direction[1]];
    }
    let normal = [-direction[1], direction[0]];
    let mut min_proj = f64::INFINITY;
    let mut max_proj = f64::NEG_INFINITY;
    let mut resid_sq_sum = 0.0;
    for p in &centered {
        let proj = p[0] * direction[0] + p[1] * direction[1];
        if proj < min_proj {
            min_proj = proj;
        }
        if proj > max_proj {
            max_proj = proj;
        }
        let resid = p[0] * normal[0] + p[1] * normal[1];
        resid_sq_sum += resid * resid;
    }
    let span = max_proj - min_proj;
    let rms = (resid_sq_sum / centered.len() as f64).sqrt();
    let angle_rad = direction[1].atan2(direction[0]);
    Ok(LineFit {
        center,
        direction,
        normal,
        angle_rad,
        span,
        rms,
    })
}

/// Wrap an undirected line angle into [-90, 90] degrees.
pub fn wrap_deg(angle_deg: f64) -> f64 {
    let a = angle_deg.to_radians();
    (0.5 * (2.0 * a).sin().atan2((2.0 * a).cos())).to_degrees()
}

/// Fit the endplate arc and return (wrapped angle, rms, span).
pub fn arc_angle_deg(
    points: &[Point],
    step: f64,
) -> Result<(f64, f64, f64), GeometryError> {
    let pts = resample_polyline(points, step);
    let line = fit_line(&pts)?;
    Ok((wrap_deg(line.angle_rad.to_degrees()), line.rms, line.span))
}

/// Turn the undirected line angle into the arrow direction.
pub fn directed_angle_deg(angle_deg: f64, sign: i32) -> f64 {
    angle_deg + if sign < 0 { 180.0 } else { 0.0 }
}

pub fn unit_vector(angle_deg: f64) -> Point {
    let a = angle_deg.to_radians();
    [a.cos(), a.sin()]
}

// --------------------------------------------------------------------------
// similarity transforms
// --------------------------------------------------------------------------

/// `p' = dst + lam * R(phi) * (p - src)`.
pub fn similarity_apply(
    points: &[Point],
    src_center: Point,
    dst_center: Point,
    lam: f64,
    phi_deg: f64,
) -> Vec<Point> {
    let phi = phi_deg.to_radians();
    let c = phi.cos();
    let s = phi.sin();
    points
        .iter()
        .map(|p| {
            let dx = p[0] - src_center[0];
            let dy = p[1] - src_center[1];
            [
                dst_center[0] + lam * (dx * c - dy * s),
                dst_center[1] + lam * (dx * s + dy * c),
            ]
        })
        .collect()
}

pub fn radius_from_centroid(points: &[Point], centroid: Point) -> f64 {
    if points.is_empty() {
        return 1.0;
    }
    let mut max_radius = 0.0f64;
    for p in points {
        let dx = p[0] - centroid[0];
        let dy = p[1] - centroid[1];
        let radius = (dx * dx + dy * dy).sqrt();
        if radius > max_radius {
            max_radius = radius;
        }
    }
    max_radius
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: [Point; 4] = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];

    #[test]
    fn area_and_centroid_of_square() {
        assert!((polygon_area(&SQUARE) - 100.0).abs() < 1e-9);
        let c = polygon_centroid(&SQUARE).unwrap();
        assert!((c[0] - 5.0).abs() < 1e-9);
        assert!((c[1] - 5.0).abs() < 1e-9);
    }

    #[test]
    fn area_is_orientation_independent() {
        let mut rev = SQUARE;
        rev.reverse();
        assert!((polygon_area(&rev) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn centroid_matches_triangle_mean() {
        let tri = [[0.0, 0.0], [6.0, 0.0], [0.0, 6.0]];
        let c = polygon_centroid(&tri).unwrap();
        assert!((c[0] - 2.0).abs() < 1e-9);
        assert!((c[1] - 2.0).abs() < 1e-9);
    }

    #[test]
    fn self_intersection_detects_bowtie() {
        let bowtie = [[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]];
        assert!(is_self_intersecting(&bowtie));
        assert!(!is_self_intersecting(&SQUARE));
    }

    #[test]
    fn nearest_vertex_works() {
        let (idx, dist) = nearest_vertex(&SQUARE, [9.0, 1.0]).unwrap();
        assert_eq!(idx, 1);
        assert!((dist - std::f64::consts::SQRT_2).abs() < 1e-9);
    }

    #[test]
    fn arc_indices_short_and_long() {
        assert_eq!(arc_indices(10, 2, 5, false).unwrap(), vec![2, 3, 4, 5]);
        assert_eq!(
            arc_indices(10, 2, 5, true).unwrap(),
            vec![2, 1, 0, 9, 8, 7, 6, 5]
        );
        assert_eq!(arc_indices(10, 8, 1, false).unwrap(), vec![8, 9, 0, 1]);
    }

    #[test]
    fn arc_points_follow_contour_order() {
        let contour: Vec<Point> = (0..6).map(|i| [i as f64, (i * 2) as f64]).collect();
        let pts = arc_points(&contour, &[1, 2, 3]).unwrap();
        assert_eq!(pts, vec![[1.0, 2.0], [2.0, 4.0], [3.0, 6.0]]);
    }

    #[test]
    fn wrap_deg_cases() {
        assert!((wrap_deg(10.0) - 10.0).abs() < 1e-9);
        assert!((wrap_deg(100.0) + 80.0).abs() < 1e-9);
        assert!((wrap_deg(-100.0) - 80.0).abs() < 1e-9);
        assert!((wrap_deg(90.0).abs() - 90.0).abs() < 1e-9);
    }

    #[test]
    fn fit_line_angle_and_rms() {
        let pts: Vec<Point> = (0..20)
            .map(|i| {
                let x = i as f64;
                [x, x * 30.0f64.to_radians().tan()]
            })
            .collect();
        let line = fit_line(&pts).unwrap();
        assert!((line.angle_rad.to_degrees() - 30.0).abs() < 1e-6);
        assert!(line.rms < 1e-9);
        let expected_span = 19.0f64.hypot(19.0 * 30.0f64.to_radians().tan());
        assert!((line.span - expected_span).abs() < 1e-6);
    }

    #[test]
    fn arc_angle_uses_resampling() {
        let pts = [[0.0, 0.0], [10.0, 0.0], [20.0, 0.0]];
        let (angle, rms, span) = arc_angle_deg(&pts, 2.0).unwrap();
        assert!(angle.abs() < 1e-9);
        assert!((span - 20.0).abs() < 1e-9);
        assert!(rms.abs() < 1e-9);
    }

    #[test]
    fn similarity_apply_works() {
        let out = similarity_apply(&[[1.0, 0.0]], [0.0, 0.0], [10.0, 0.0], 2.0, 90.0);
        assert!((out[0][0] - 10.0).abs() < 1e-9);
        assert!((out[0][1] - 2.0).abs() < 1e-9);
    }

    #[test]
    fn curved_endplate_fit_angle() {
        let t: Vec<f64> = (0..=40).map(|i| -10.0 + i as f64 * 0.5).collect();
        let angle_deg = 20.0f64.to_radians();
        let (c, s) = (angle_deg.cos(), angle_deg.sin());
        let pts: Vec<Point> = t
            .iter()
            .map(|&x| {
                let y = 0.02 * x * x;
                [x * c - y * s, x * s + y * c]
            })
            .collect();
        let (fitted, rms, span) = arc_angle_deg(&pts, 1.0).unwrap();
        assert!((fitted - 20.0).abs() < 1.0);
        assert!(span > 15.0);
        assert!(rms >= 0.0);
    }

    #[test]
    fn directed_angle_and_unit_vector() {
        assert!((directed_angle_deg(10.0, 1) - 10.0).abs() < 1e-9);
        assert!((directed_angle_deg(10.0, -1) - 190.0).abs() < 1e-9);
        let u = unit_vector(90.0);
        assert!(u[0].abs() < 1e-9);
        assert!((u[1] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn resample_polyline_step() {
        let pts = resample_polyline(&[[0.0, 0.0], [10.0, 0.0]], 1.0);
        assert_eq!(pts.len(), 11);
        assert_eq!(pts[0], [0.0, 0.0]);
        assert_eq!(pts[pts.len() - 1], [10.0, 0.0]);
    }

    #[test]
    fn point_in_polygon_works() {
        assert!(point_in_polygon([5.0, 5.0], &SQUARE));
        assert!(!point_in_polygon([15.0, 5.0], &SQUARE));
    }

    #[test]
    fn radius_from_centroid_works() {
        let r = radius_from_centroid(&SQUARE, [5.0, 5.0]);
        assert!((r - 50.0f64.sqrt()).abs() < 1e-9);
    }

    #[test]
    fn arc_indices_uses_polyline_length_with_uneven_vertices() {
        let points = [
            [0.0, 0.0],
            [20.0, -100.0],
            [40.0, -100.0],
            [60.0, -100.0],
            [80.0, -100.0],
            [100.0, 0.0],
            [80.0, 0.0],
            [60.0, 0.0],
            [40.0, 0.0],
            [20.0, 0.0],
        ];
        assert_eq!(
            arc_indices_points(&points, 0, 5, false).unwrap(),
            vec![0, 9, 8, 7, 6, 5]
        );
        assert_eq!(
            arc_indices_points(&points, 0, 5, true).unwrap(),
            vec![0, 1, 2, 3, 4, 5]
        );
        assert_eq!(
            arc_indices(points.len(), 0, 5, false).unwrap(),
            vec![0, 1, 2, 3, 4, 5]
        );
    }

    #[test]
    fn validation_errors() {
        assert_eq!(
            polygon_centroid(&[]).unwrap_err(),
            GeometryError::EmptyPolygon
        );
        assert!(fit_line(&[[0.0, 0.0], [0.0, 0.0]]).is_err());
        assert!(arc_indices(1, 0, 0, false).is_err());
        assert!(arc_points(&SQUARE, &[9]).is_err());
        assert!(nearest_vertex(&[], [0.0, 0.0]).is_err());
    }
}
