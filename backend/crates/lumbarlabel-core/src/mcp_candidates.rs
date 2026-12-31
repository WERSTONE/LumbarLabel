//! Candidate transforms, geometry parsing and adjustment helpers (read-only).
//!
//! Mirrors ``lumbarlabel/core/mcp_candidates.py``.  All public functions return
//! `serde_json::Value` with Python-compatible key names, numeric semantics and
//! error messages.

use serde_json::{Map, Value};

use crate::geometry;
use crate::json_util::{
    get_field, json_f64, json_i64, py_float, py_int, round4, round6,
};
use crate::models::{Template, VERTEBRAE};

// ---------------------------------------------------------------------------
// numeric / sign normalization helpers
// ---------------------------------------------------------------------------

/// Anything that can be interpreted as a Python `float(value)` for candidate
/// validation.  This lets callers pass either JSON values or plain numbers.
pub trait NumberLike {
    fn to_candidate_number(&self, name: &str, context: &str) -> Result<f64, String>;
}

fn numeric_error(name: &str, context: &str) -> String {
    let prefix = if context.is_empty() {
        String::new()
    } else {
        format!("{context}: ")
    };
    format!("{prefix}{name} must be numeric")
}

fn finite_error(name: &str, context: &str) -> String {
    let prefix = if context.is_empty() {
        String::new()
    } else {
        format!("{context}: ")
    };
    format!("{prefix}{name} must be finite")
}

fn check_finite(number: f64, name: &str, context: &str) -> Result<f64, String> {
    if number.is_finite() {
        Ok(number)
    } else {
        Err(finite_error(name, context))
    }
}

impl NumberLike for Value {
    fn to_candidate_number(&self, name: &str, context: &str) -> Result<f64, String> {
        let number = py_float(self).map_err(|_| numeric_error(name, context))?;
        check_finite(number, name, context)
    }
}

impl NumberLike for f64 {
    fn to_candidate_number(&self, name: &str, context: &str) -> Result<f64, String> {
        check_finite(*self, name, context)
    }
}

impl NumberLike for f32 {
    fn to_candidate_number(&self, name: &str, context: &str) -> Result<f64, String> {
        check_finite(*self as f64, name, context)
    }
}

macro_rules! impl_number_like_int {
    ($($ty:ty),* $(,)?) => {
        $(
            impl NumberLike for $ty {
                fn to_candidate_number(&self, name: &str, context: &str) -> Result<f64, String> {
                    check_finite(*self as f64, name, context)
                }
            }
        )*
    };
}

impl_number_like_int!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

impl NumberLike for str {
    fn to_candidate_number(&self, name: &str, context: &str) -> Result<f64, String> {
        let value = Value::String(self.to_string());
        let number = py_float(&value).map_err(|_| numeric_error(name, context))?;
        check_finite(number, name, context)
    }
}

impl NumberLike for String {
    fn to_candidate_number(&self, name: &str, context: &str) -> Result<f64, String> {
        self.as_str().to_candidate_number(name, context)
    }
}

impl<T: NumberLike + ?Sized> NumberLike for &T {
    fn to_candidate_number(&self, name: &str, context: &str) -> Result<f64, String> {
        <T as NumberLike>::to_candidate_number(*self, name, context)
    }
}

/// Python ``float(value)`` with finite validation and Python-compatible error
/// text: `{context: }{name} must be numeric|finite`.
pub fn finite_number<T: NumberLike>(value: T, name: &str, context: &str) -> Result<f64, String> {
    value.to_candidate_number(name, context)
}

/// Python-name alias retained for direct port call sites.
pub fn _finite_number<T: NumberLike>(
    value: T,
    name: &str,
    context: &str,
) -> Result<f64, String> {
    finite_number(value, name, context)
}

/// Normalize transform parameters: finite values and `lam` clipped to
/// `[0.15, 8.0]` after rejecting `lam <= 0`.
pub fn normalize_transform<A: NumberLike, B: NumberLike, C: NumberLike, D: NumberLike>(
    cx: A,
    cy: B,
    lam: C,
    phi_deg: D,
    context: &str,
) -> Result<(f64, f64, f64, f64), String> {
    let cx_f = finite_number(cx, "cx", context)?;
    let cy_f = finite_number(cy, "cy", context)?;
    let lam_f = finite_number(lam, "lam", context)?;
    let phi_f = finite_number(phi_deg, "phi_deg", context)?;
    if lam_f <= 0.0 {
        let prefix = if context.is_empty() {
            String::new()
        } else {
            format!("{context}: ")
        };
        return Err(format!("{prefix}lam must be > 0"));
    }
    let lam_f = lam_f.clamp(0.15, 8.0);
    Ok((cx_f, cy_f, lam_f, phi_f))
}

/// Python-name alias retained for direct port call sites.
pub fn _normalize_transform<A: NumberLike, B: NumberLike, C: NumberLike, D: NumberLike>(
    cx: A,
    cy: B,
    lam: C,
    phi_deg: D,
    context: &str,
) -> Result<(f64, f64, f64, f64), String> {
    normalize_transform(cx, cy, lam, phi_deg, context)
}

/// Sign input conversion for `normalize_sign`.
pub trait SignLike {
    fn to_sign_int(&self) -> Result<i32, String>;
}

impl SignLike for Value {
    fn to_sign_int(&self) -> Result<i32, String> {
        py_int(self).and_then(|value| {
            i32::try_from(value).map_err(|_| "integer out of range".to_string())
        })
    }
}

impl SignLike for i64 {
    fn to_sign_int(&self) -> Result<i32, String> {
        i32::try_from(*self).map_err(|_| "integer out of range".to_string())
    }
}

impl SignLike for i32 {
    fn to_sign_int(&self) -> Result<i32, String> {
        Ok(*self)
    }
}

impl SignLike for str {
    fn to_sign_int(&self) -> Result<i32, String> {
        let value = Value::String(self.to_string());
        py_int(&value).and_then(|number| {
            i32::try_from(number).map_err(|_| "integer out of range".to_string())
        })
    }
}

impl SignLike for String {
    fn to_sign_int(&self) -> Result<i32, String> {
        self.as_str().to_sign_int()
    }
}

impl<T: SignLike + ?Sized> SignLike for &T {
    fn to_sign_int(&self) -> Result<i32, String> {
        <T as SignLike>::to_sign_int(*self)
    }
}

/// Normalize an optional sign (`None` -> template default; otherwise +1/-1).
pub fn normalize_sign<S: SignLike>(
    sign: Option<S>,
    default: i32,
    context: &str,
) -> Result<i32, String> {
    let Some(raw) = sign else {
        return Ok(default);
    };
    let value = raw.to_sign_int().map_err(|_| {
        let prefix = if context.is_empty() {
            String::new()
        } else {
            format!("{context}: ")
        };
        format!("{prefix}sign must be +1 or -1")
    })?;
    if value != -1 && value != 1 {
        let prefix = if context.is_empty() {
            String::new()
        } else {
            format!("{context}: ")
        };
        return Err(format!("{prefix}sign must be +1 or -1"));
    }
    Ok(value)
}

pub fn _normalize_sign<S: SignLike>(
    sign: Option<S>,
    default: i32,
    context: &str,
) -> Result<i32, String> {
    normalize_sign(sign, default, context)
}

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------

fn prefix(context: &str) -> String {
    if context.is_empty() {
        String::new()
    } else {
        format!("{context}: ")
    }
}

fn candidate_field<'a>(candidate: &'a Value, key: &str) -> Option<&'a Value> {
    match get_field(candidate, key) {
        Some(Value::Null) | None => None,
        Some(value) => Some(value),
    }
}

fn object_with(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}

fn python_float_repr(value: f64) -> String {
    if value == value.trunc() && value.is_finite() && value.abs() < 1e15 {
        // Python's repr of float always keeps `.0` for integral values.
        format!("{value:.1}")
    } else {
        let text = format!("{value}");
        if text == "NaN" {
            "nan".to_string()
        } else if text == "inf" {
            "inf".to_string()
        } else if text == "-inf" {
            "-inf".to_string()
        } else {
            text
        }
    }
}

fn py_list_repr(values: &[f64]) -> String {
    let items: Vec<String> = values.iter().map(|v| python_float_repr(*v)).collect();
    format!("[{}]", items.join(", "))
}

fn py_point(p: [f64; 2]) -> Value {
    Value::Array(vec![json_f64(p[0]), json_f64(p[1])])
}

fn py_points(points: &[[f64; 2]]) -> Value {
    Value::Array(points.iter().map(|p| py_point(*p)).collect())
}

fn bbox_of(points: &[[f64; 2]]) -> (f64, f64, f64, f64) {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in points {
        if p[0] < min_x {
            min_x = p[0];
        }
        if p[0] > max_x {
            max_x = p[0];
        }
        if p[1] < min_y {
            min_y = p[1];
        }
        if p[1] > max_y {
            max_y = p[1];
        }
    }
    (min_x, min_y, max_x, max_y)
}

// ---------------------------------------------------------------------------
// candidate_from_bbox
// ---------------------------------------------------------------------------

fn candidate_from_bbox_ctx(
    bbox: &Value,
    template: &Template,
    endplate_angle_deg: Option<f64>,
    context: &str,
) -> Result<Value, String> {
    let pre = prefix(context);
    if bbox.is_string() {
        return Err(format!(
            "{pre}bbox must be a list of 4 numbers [x0, y0, x1, y1]"
        ));
    }
    let Some(items) = bbox.as_array() else {
        return Err(format!(
            "{pre}bbox must be a list of 4 numbers [x0, y0, x1, y1]"
        ));
    };
    if items.len() != 4 {
        return Err(format!(
            "{pre}bbox must contain 4 numbers [x0, y0, x1, y1], got {}",
            items.len()
        ));
    }
    let names = ["bbox x0", "bbox y0", "bbox x1", "bbox y1"];
    let mut values = [0.0f64; 4];
    for (index, name) in names.iter().enumerate() {
        values[index] = finite_number(&items[index], name, context)?;
    }
    let (x0, y0, x1, y1) = (values[0], values[1], values[2], values[3]);
    let width = x1 - x0;
    let height = y1 - y0;
    if width <= 0.0 || height <= 0.0 {
        return Err(format!(
            "{pre}bbox must satisfy x1 > x0 and y1 > y0; got {}",
            py_list_repr(&values)
        ));
    }

    let angle = match endplate_angle_deg {
        Some(value) => Some(finite_number(value, "endplate_angle_deg", context)?),
        None => None,
    };
    let phi = match angle {
        Some(angle) => geometry::wrap_deg(angle - template.endplate.angle_deg),
        None => 0.0,
    };

    let local = geometry::similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        [0.0, 0.0],
        1.0,
        phi,
    );
    let (min_x, min_y, max_x, max_y) = bbox_of(&local);
    let tw = max_x - min_x;
    let th = max_y - min_y;
    if tw <= 1e-9 || th <= 1e-9 {
        return Err(format!("{pre}template has degenerate bounding box"));
    }
    let lam_raw = (width * tw + height * th) / (tw * tw + th * th);
    let cx = 0.5 * (x0 + x1);
    let cy = 0.5 * (y0 + y1);
    let (cx_f, cy_f, lam_f, phi_f) =
        normalize_transform(cx, cy, lam_raw, phi, context)?;
    Ok(object_with(vec![
        ("cx", json_f64(cx_f)),
        ("cy", json_f64(cy_f)),
        ("lam", json_f64(lam_f)),
        ("phi_deg", json_f64(phi_f)),
        (
            "bbox",
            Value::Array(values.iter().map(|v| json_f64(*v)).collect()),
        ),
        (
            "endplate_angle_deg",
            match angle {
                Some(value) => json_f64(value),
                None => Value::Null,
            },
        ),
        ("lam_raw", json_f64(lam_raw)),
        (
            "lam_clamped",
            Value::Bool((lam_f - lam_raw).abs() > 1e-9),
        ),
        ("input_mode", Value::String("bbox".to_string())),
    ]))
}

pub fn candidate_from_bbox(
    bbox: &Value,
    template: &Template,
    endplate_angle_deg: Option<f64>,
) -> Result<Value, String> {
    candidate_from_bbox_ctx(bbox, template, endplate_angle_deg, "")
}

pub fn candidate_from_bbox_with_context(
    bbox: &Value,
    template: &Template,
    endplate_angle_deg: Option<f64>,
    context: &str,
) -> Result<Value, String> {
    candidate_from_bbox_ctx(bbox, template, endplate_angle_deg, context)
}

// ---------------------------------------------------------------------------
// candidate_from_quad
// ---------------------------------------------------------------------------

fn candidate_from_quad_ctx(
    quad: &Value,
    template: &Template,
    endplate_angle_deg: Option<f64>,
    context: &str,
) -> Result<Value, String> {
    let pre = prefix(context);
    if quad.is_string() {
        return Err(format!("{pre}quad must be 4 points [[x,y], ...]"));
    }
    let Some(rows) = quad.as_array() else {
        return Err(format!("{pre}quad must be 4 points [[x,y], ...]"));
    };
    if rows.len() != 4 {
        return Err(format!(
            "{pre}quad must contain exactly 4 points, got {}",
            rows.len()
        ));
    }
    let mut points: Vec<[f64; 2]> = Vec::with_capacity(4);
    for (index, point) in rows.iter().enumerate() {
        if point.is_string() {
            return Err(format!("{pre}quad point {index} must be [x, y]"));
        }
        let Some(coords) = point.as_array() else {
            return Err(format!("{pre}quad point {index} must be [x, y]"));
        };
        if coords.len() != 2 {
            return Err(format!("{pre}quad point {index} must be [x, y]"));
        }
        let x = finite_number(&coords[0], &format!("quad[{index}].x"), context)?;
        let y = finite_number(&coords[1], &format!("quad[{index}].y"), context)?;
        points.push([x, y]);
    }
    let (q0, q1, q2, q3) = (points[0], points[1], points[2], points[3]);
    let center_x = points.iter().map(|p| p[0]).sum::<f64>() / 4.0;
    let center_y = points.iter().map(|p| p[1]).sum::<f64>() / 4.0;
    let top = (q1[0] - q0[0], q1[1] - q0[1]);
    let bottom = (q2[0] - q3[0], q2[1] - q3[1]);
    let left = (q3[0] - q0[0], q3[1] - q0[1]);
    let right = (q2[0] - q1[0], q2[1] - q1[1]);
    let width = 0.5 * (top.0.hypot(top.1) + bottom.0.hypot(bottom.1));
    let height = 0.5 * (left.0.hypot(left.1) + right.0.hypot(right.1));
    if width <= 1e-6 || height <= 1e-6 {
        return Err(format!("{pre}quad has degenerate width/height"));
    }
    let target_angle = match endplate_angle_deg {
        Some(value) => finite_number(value, "endplate_angle_deg", context)?,
        None => {
            let mut angles: Vec<f64> = Vec::new();
            for vector in [top, bottom] {
                if vector.0.hypot(vector.1) > 1e-6 {
                    angles.push(vector.1.atan2(vector.0));
                }
            }
            if angles.is_empty() {
                0.0
            } else {
                let sum_c: f64 = angles.iter().map(|a| (2.0 * a).cos()).sum();
                let sum_s: f64 = angles.iter().map(|a| (2.0 * a).sin()).sum();
                (0.5 * sum_s.atan2(sum_c)).to_degrees()
            }
        }
    };
    let target_angle = geometry::wrap_deg(target_angle);
    let phi = geometry::wrap_deg(target_angle - template.endplate.angle_deg);
    let aligned = geometry::similarity_apply(
        template.contour_array(),
        template.centroid_array(),
        [0.0, 0.0],
        1.0,
        -template.endplate.angle_deg,
    );
    let (min_x, min_y, max_x, max_y) = bbox_of(&aligned);
    let tw = max_x - min_x;
    let th = max_y - min_y;
    if tw <= 1e-9 || th <= 1e-9 {
        return Err(format!("{pre}template has degenerate bounding box"));
    }
    let lam_raw = (width * tw + height * th) / (tw * tw + th * th);
    let (cx_f, cy_f, lam_f, phi_f) =
        normalize_transform(center_x, center_y, lam_raw, phi, context)?;
    let xs: Vec<f64> = points.iter().map(|p| p[0]).collect();
    let ys: Vec<f64> = points.iter().map(|p| p[1]).collect();
    let min_x_p = xs.iter().cloned().fold(f64::INFINITY, f64::min);
    let min_y_p = ys.iter().cloned().fold(f64::INFINITY, f64::min);
    let max_x_p = xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let max_y_p = ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    Ok(object_with(vec![
        ("cx", json_f64(cx_f)),
        ("cy", json_f64(cy_f)),
        ("lam", json_f64(lam_f)),
        ("phi_deg", json_f64(phi_f)),
        (
            "bbox",
            Value::Array(vec![
                json_f64(min_x_p),
                json_f64(min_y_p),
                json_f64(max_x_p),
                json_f64(max_y_p),
            ]),
        ),
        ("quad", py_points(&points)),
        ("endplate_angle_deg", json_f64(target_angle)),
        ("lam_raw", json_f64(lam_raw)),
        (
            "lam_clamped",
            Value::Bool((lam_f - lam_raw).abs() > 1e-9),
        ),
        ("input_mode", Value::String("quad".to_string())),
    ]))
}

pub fn candidate_from_quad(
    quad: &Value,
    template: &Template,
    endplate_angle_deg: Option<f64>,
) -> Result<Value, String> {
    candidate_from_quad_ctx(quad, template, endplate_angle_deg, "")
}

pub fn candidate_from_quad_with_context(
    quad: &Value,
    template: &Template,
    endplate_angle_deg: Option<f64>,
    context: &str,
) -> Result<Value, String> {
    candidate_from_quad_ctx(quad, template, endplate_angle_deg, context)
}

// ---------------------------------------------------------------------------
// candidate_from_endplate_points
// ---------------------------------------------------------------------------

fn candidate_from_endplate_points_ctx(
    points: &Value,
    template: &Template,
    context: &str,
) -> Result<Value, String> {
    let pre = prefix(context);
    if points.is_string() {
        return Err(format!(
            "{pre}endplate_points must be 2 points [[x1,y1],[x2,y2]]"
        ));
    }
    let Some(rows) = points.as_array() else {
        return Err(format!(
            "{pre}endplate_points must be 2 points [[x1,y1],[x2,y2]]"
        ));
    };
    if rows.len() != 2 {
        return Err(format!(
            "{pre}endplate_points must contain exactly 2 points, got {}",
            rows.len()
        ));
    }
    let mut coords: Vec<[f64; 2]> = Vec::with_capacity(2);
    for (index, point) in rows.iter().enumerate() {
        if point.is_string() {
            return Err(format!(
                "{pre}endplate_points[{index}] must be [x, y]"
            ));
        }
        let Some(pair) = point.as_array() else {
            return Err(format!(
                "{pre}endplate_points[{index}] must be [x, y]"
            ));
        };
        if pair.len() != 2 {
            return Err(format!(
                "{pre}endplate_points[{index}] must be [x, y]"
            ));
        }
        let x = finite_number(
            &pair[0],
            &format!("endplate_points[{index}].x"),
            context,
        )?;
        let y = finite_number(
            &pair[1],
            &format!("endplate_points[{index}].y"),
            context,
        )?;
        coords.push([x, y]);
    }
    let (p1, p2) = (coords[0], coords[1]);
    let target_chord = [p2[0] - p1[0], p2[1] - p1[1]];
    let target_len = target_chord[0].hypot(target_chord[1]);
    if target_len < 1e-6 {
        return Err(format!(
            "{pre}endplate_points must be distinct points"
        ));
    }
    let arc = &template.endplate.arc_points;
    if arc.len() < 2 {
        return Err(format!(
            "{pre}template has no endplate arc points"
        ));
    }
    let t1 = arc[0];
    let t2 = arc[arc.len() - 1];
    let template_chord = [t2[0] - t1[0], t2[1] - t1[1]];
    let template_len = template_chord[0].hypot(template_chord[1]);
    if template_len < 1e-6 {
        return Err(format!(
            "{pre}template endplate arc chord is degenerate"
        ));
    }
    let template_angle = template_chord[1].atan2(template_chord[0]).to_degrees();
    let target_angle = target_chord[1].atan2(target_chord[0]).to_degrees();
    let phi = geometry::wrap_deg(target_angle - template_angle);
    let lam_raw = target_len / template_len;
    let phi_rad = phi.to_radians();
    let (sin_phi, cos_phi) = phi_rad.sin_cos();
    let rot = [[cos_phi, -sin_phi], [sin_phi, cos_phi]];
    let template_mid = [
        0.5 * (t1[0] + t2[0]),
        0.5 * (t1[1] + t2[1]),
    ];
    let target_mid = [0.5 * (p1[0] + p2[0]), 0.5 * (p1[1] + p2[1])];
    let centroid = template.centroid_array();
    let offset = [
        centroid[0] - template_mid[0],
        centroid[1] - template_mid[1],
    ];
    let rotated = [
        rot[0][0] * offset[0] + rot[0][1] * offset[1],
        rot[1][0] * offset[0] + rot[1][1] * offset[1],
    ];
    let target_centroid = [
        target_mid[0] + rotated[0] * lam_raw,
        target_mid[1] + rotated[1] * lam_raw,
    ];
    let (cx_f, cy_f, lam_f, phi_f) = normalize_transform(
        target_centroid[0],
        target_centroid[1],
        lam_raw,
        phi,
        context,
    )?;
    let tilt = geometry::wrap_deg(template.endplate.angle_deg + phi_f);
    Ok(object_with(vec![
        ("cx", json_f64(cx_f)),
        ("cy", json_f64(cy_f)),
        ("lam", json_f64(lam_f)),
        ("phi_deg", json_f64(phi_f)),
        ("endplate_points", py_points(&coords)),
        ("endplate_angle_deg", json_f64(tilt)),
        (
            "target_endplate_line_angle_deg",
            json_f64(geometry::wrap_deg(target_angle)),
        ),
        ("bbox", Value::Null),
        ("lam_raw", json_f64(lam_raw)),
        (
            "lam_clamped",
            Value::Bool((lam_f - lam_raw).abs() > 1e-9),
        ),
        (
            "input_mode",
            Value::String("endplate_points".to_string()),
        ),
    ]))
}

pub fn candidate_from_endplate_points(
    points: &Value,
    template: &Template,
) -> Result<Value, String> {
    candidate_from_endplate_points_ctx(points, template, "")
}

pub fn candidate_from_endplate_points_with_context(
    points: &Value,
    template: &Template,
    context: &str,
) -> Result<Value, String> {
    candidate_from_endplate_points_ctx(points, template, context)
}

// ---------------------------------------------------------------------------
// resolve_candidate
// ---------------------------------------------------------------------------

const ALLOWED_KEYS: &[&str] = &[
    "anchor_direction",
    "anchor_frame",
    "anchor_is_draft",
    "anchor_review_state",
    "anchor_source",
    "angle_deg",
    "area_px2",
    "bbox",
    "chain_broken",
    "color",
    "confidence",
    "contour_bbox",
    "cx",
    "cy",
    "deltas",
    "detail",
    "endplate_angle_deg",
    "endplate_points",
    "frames_tracked",
    "geometry_warning",
    "input_mode",
    "is_seed",
    "label",
    "lam",
    "lam_clamped",
    "lam_drift_ratio",
    "lam_raw",
    "low_confidence",
    "max_step_px",
    "max_step_rot_deg",
    "max_step_scale_pct",
    "mean_confidence",
    "min_confidence",
    "phi_deg",
    "quad",
    "resolution",
    "score",
    "seed_vertebra",
    "sign",
    "source",
    "source_image",
    "template",
    "template_source",
    "template_version",
    "trusted",
    "vertebra",
    "warnings",
    "width",
];

pub fn resolve_candidate(
    candidate: &Value,
    template: &Template,
    context: &str,
) -> Result<Value, String> {
    let pre = prefix(context);
    if !candidate.is_object() {
        return Err(format!("{pre}candidate must be an object"));
    }
    let Some(candidate_map) = candidate.as_object() else {
        unreachable!()
    };
    let mut unknown: Vec<String> = candidate_map
        .keys()
        .filter(|key| !ALLOWED_KEYS.contains(&key.as_str()))
        .cloned()
        .collect();
    unknown.sort();
    if !unknown.is_empty() {
        let hints: [(&str, &str); 9] = [
            ("version", "template_version"),
            ("template", "template_version"),
            ("source_image", "template_source"),
            ("rotation", "phi_deg"),
            ("rotate", "phi_deg"),
            ("theta", "phi_deg"),
            ("angle_deg", "endplate_angle_deg"),
            ("scale", "lam"),
            ("center", "cx, cy"),
        ];
        let hint_text = unknown
            .iter()
            .filter_map(|key| {
                hints
                    .iter()
                    .find(|(hint_key, _)| hint_key == key)
                    .map(|(hint_key, target)| format!("{hint_key} -> {target}"))
            })
            .collect::<Vec<_>>()
            .join("; ");
        let mut message = format!(
            "{pre}unknown candidate field(s): {}",
            unknown.join(", ")
        );
        if !hint_text.is_empty() {
            message.push_str(&format!(" ({hint_text})"));
        }
        message.push_str(&format!("; allowed: {}", ALLOWED_KEYS.join(", ")));
        return Err(message);
    }

    let has_bbox = candidate_field(candidate, "bbox").is_some();
    let has_quad = candidate_field(candidate, "quad").is_some();
    let has_endplate = candidate_field(candidate, "endplate_points").is_some();
    let present: Vec<&str> = ["cx", "cy", "lam", "phi_deg"]
        .iter()
        .copied()
        .filter(|key| candidate_field(candidate, key).is_some())
        .collect();
    let angle = candidate_field(candidate, "endplate_angle_deg");
    let modes = usize::from(has_bbox) + usize::from(has_quad) + usize::from(has_endplate);
    if modes > 1 {
        return Err(format!(
            "{pre}provide only one of bbox / quad / endplate_points"
        ));
    }
    let mut resolved = if modes >= 1 {
        if !present.is_empty() {
            let kind = if has_bbox {
                "bbox"
            } else if has_quad {
                "quad"
            } else {
                "endplate_points"
            };
            return Err(format!(
                "{pre}provide either {kind} (+ optional endplate_angle_deg) or cx/cy/lam/phi_deg, not both (got {} with {kind})",
                present.join(", ")
            ));
        }
        if has_endplate {
            if angle.is_some() {
                return Err(format!(
                    "{pre}endplate_points already defines the endplate angle; do not pass endplate_angle_deg"
                ));
            }
            candidate_from_endplate_points_ctx(
                candidate_field(candidate, "endplate_points").unwrap(),
                template,
                context,
            )?
        } else if has_quad {
            let angle_f = match angle {
                Some(value) => Some(finite_number(value, "endplate_angle_deg", context)?),
                None => None,
            };
            candidate_from_quad_ctx(
                candidate_field(candidate, "quad").unwrap(),
                template,
                angle_f,
                context,
            )?
        } else {
            let angle_f = match angle {
                Some(value) => Some(finite_number(value, "endplate_angle_deg", context)?),
                None => None,
            };
            candidate_from_bbox_ctx(
                candidate_field(candidate, "bbox").unwrap(),
                template,
                angle_f,
                context,
            )?
        }
    } else {
        if angle.is_some() && candidate_field(candidate, "phi_deg").is_some() {
            return Err(format!(
                "{pre}provide either phi_deg or endplate_angle_deg, not both"
            ));
        }
        for key in ["cx", "cy", "lam"] {
            if candidate_field(candidate, key).is_none() {
                return Err(format!(
                    "{pre}missing field '{key}' (provide bbox/quad or cx/cy/lam/phi_deg)"
                ));
            }
        }
        let phi_value: Value;
        let phi_ref: &Value = match candidate_field(candidate, "phi_deg") {
            Some(value) => value,
            None => {
                let Some(angle_value) = angle else {
                    return Err(format!(
                        "{pre}missing field 'phi_deg' (provide bbox/quad, phi_deg, or endplate_angle_deg)"
                    ));
                };
                let angle_f = finite_number(angle_value, "endplate_angle_deg", context)?;
                phi_value = json_f64(geometry::wrap_deg(
                    angle_f - template.endplate.angle_deg,
                ));
                &phi_value
            }
        };
        let cx_raw = candidate_field(candidate, "cx").unwrap();
        let cy_raw = candidate_field(candidate, "cy").unwrap();
        let lam_raw_field = candidate_field(candidate, "lam").unwrap();
        let (cx, cy, lam, phi) = normalize_transform(
            cx_raw,
            cy_raw,
            lam_raw_field,
            phi_ref,
            context,
        )?;
        let angle_value = match angle {
            Some(value) => json_f64(finite_number(value, "endplate_angle_deg", context)?),
            None => Value::Null,
        };
        object_with(vec![
            ("cx", json_f64(cx)),
            ("cy", json_f64(cy)),
            ("lam", json_f64(lam)),
            ("phi_deg", json_f64(phi)),
            ("bbox", Value::Null),
            ("endplate_angle_deg", angle_value),
            ("lam_raw", json_f64(lam)),
            ("lam_clamped", Value::Bool(false)),
            ("input_mode", Value::String("transform".to_string())),
        ])
    };

    let sign = normalize_sign(candidate_field(candidate, "sign"), template.endplate.sign, context)?;
    if let Some(map) = resolved.as_object_mut() {
        map.insert("sign".to_string(), json_i64(sign as i64));
        map.insert(
            "vertebra".to_string(),
            Value::String(template.vertebra.clone()),
        );
        map.insert(
            "template_version".to_string(),
            json_i64(template.version as i64),
        );
        map.insert(
            "template_source".to_string(),
            Value::String(template.source_image.clone()),
        );
    }
    Ok(resolved)
}

/// Convenience wrapper matching Python's private name.
pub fn _resolve_candidate(
    candidate: &Value,
    template: &Template,
    context: &str,
) -> Result<Value, String> {
    resolve_candidate(candidate, template, context)
}

// ---------------------------------------------------------------------------
// adjust_candidate
// ---------------------------------------------------------------------------

fn py_repr_str(value: &str) -> String {
    let has_single = value.contains('\'');
    let has_double = value.contains('"');
    let quote = if has_single && !has_double { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

pub fn adjust_candidate(
    candidate: &Value,
    dx: f64,
    dy: f64,
    scale_factor: f64,
    rotate_deg: f64,
) -> Result<Value, String> {
    if !candidate.is_object() {
        return Err("candidate must be an object".to_string());
    }
    let vertebra = match get_field(candidate, "vertebra") {
        Some(value) => crate::json_util::py_str(value),
        None => String::new(),
    };
    if !VERTEBRAE.contains(&vertebra.as_str()) {
        return Err(format!(
            "invalid vertebra: {}",
            py_repr_str(&vertebra)
        ));
    }
    for key in ["cx", "cy", "lam", "phi_deg"] {
        if candidate_field(candidate, key).is_none() {
            return Err(format!("candidate missing field '{key}'"));
        }
    }
    let (cx, cy, lam, phi) = normalize_transform(
        candidate_field(candidate, "cx").unwrap(),
        candidate_field(candidate, "cy").unwrap(),
        candidate_field(candidate, "lam").unwrap(),
        candidate_field(candidate, "phi_deg").unwrap(),
        "candidate",
    )?;
    let dx_f = finite_number(dx, "dx", "")?;
    let dy_f = finite_number(dy, "dy", "")?;
    let scale_f = finite_number(scale_factor, "scale_factor", "")?;
    if scale_f <= 0.0 {
        return Err("scale_factor must be > 0".to_string());
    }
    let rotate_f = finite_number(rotate_deg, "rotate_deg", "")?;
    let new_cx = cx + dx_f;
    let new_cy = cy + dy_f;
    let lam_unclamped = lam * scale_f;
    let lam_clamped = !(0.15..=8.0).contains(&lam_unclamped);
    let new_lam = lam_unclamped.clamp(0.15, 8.0);
    let new_phi = geometry::wrap_deg(phi + rotate_f);
    let deltas = object_with(vec![
        ("dx", json_f64(dx_f)),
        ("dy", json_f64(dy_f)),
        ("scale_factor", json_f64(scale_f)),
        ("rotate_deg", json_f64(rotate_f)),
        ("cx_before", json_f64(round4(cx))),
        ("cy_before", json_f64(round4(cy))),
        ("lam_before", json_f64(round6(lam))),
        ("phi_deg_before", json_f64(round4(phi))),
        (
            "lam_effective_scale",
            json_f64(round6(new_lam / lam)),
        ),
        (
            "phi_delta_effective",
            json_f64(round4(
                (new_phi - phi + 180.0).rem_euclid(360.0) - 180.0,
            )),
        ),
        ("lam_clamped", Value::Bool(lam_clamped)),
    ]);
    let mut result = Map::new();
    result.insert("vertebra".to_string(), Value::String(vertebra));
    result.insert("cx".to_string(), json_f64(round4(new_cx)));
    result.insert("cy".to_string(), json_f64(round4(new_cy)));
    result.insert("lam".to_string(), json_f64(round6(new_lam)));
    result.insert("phi_deg".to_string(), json_f64(round4(new_phi)));
    result.insert("deltas".to_string(), deltas);
    if let Some(sign_value) = candidate_field(candidate, "sign") {
        let sign = normalize_sign(Some(sign_value), 1, "candidate")?;
        result.insert("sign".to_string(), json_i64(sign as i64));
    }
    for key in ["template_version", "template_source", "color", "label", "detail", "width"] {
        if let Some(value) = get_field(candidate, key) {
            result.insert(key.to_string(), value.clone());
        }
    }
    Ok(Value::Object(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn template() -> Template {
        Template::build(
            "L3",
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            "R01.jpg",
            -1,
            2.0,
        )
        .unwrap()
    }

    #[test]
    fn finite_and_normalize_validation_errors() {
        assert_eq!(
            finite_number(&json!("x"), "cx", "ctx").unwrap_err(),
            "ctx: cx must be numeric"
        );
        assert_eq!(
            finite_number(&json!(null), "cx", "").unwrap_err(),
            "cx must be numeric"
        );
        assert_eq!(
            finite_number(f64::INFINITY, "cx", "").unwrap_err(),
            "cx must be finite"
        );
        assert_eq!(
            normalize_transform(0.0, 0.0, 0.0, 0.0, "ctx").unwrap_err(),
            "ctx: lam must be > 0"
        );
        let (_, _, lam, _) = normalize_transform(1, 2, 100.0, 0.0, "").unwrap();
        assert_eq!(lam, 8.0);
        assert_eq!(
            normalize_sign(Some(json!(0)), 1, "ctx").unwrap_err(),
            "ctx: sign must be +1 or -1"
        );
        assert_eq!(normalize_sign(Some(json!(-1)), 1, "").unwrap(), -1);
        assert_eq!(normalize_sign(Option::<Value>::None, 1, "").unwrap(), 1);
    }

    #[test]
    fn bbox_candidate_unrotated_rotated_and_clamped() {
        let tpl = template();
        let res = candidate_from_bbox(&json!([80, 40, 180, 160]), &tpl, None).unwrap();
        assert_eq!(res["cx"], json!(130.0));
        assert_eq!(res["cy"], json!(100.0));
        assert!((res["lam"].as_f64().unwrap() - 2.0).abs() < 1e-9);
        assert_eq!(res["phi_deg"], json!(0.0));
        assert_eq!(res["bbox"], json!([80.0, 40.0, 180.0, 160.0]));
        assert_eq!(res["lam_clamped"], json!(false));
        assert_eq!(res["input_mode"], json!("bbox"));

        let phi = geometry::wrap_deg(30.0 - tpl.endplate.angle_deg);
        let local = geometry::similarity_apply(
            tpl.contour_array(),
            tpl.centroid_array(),
            [0.0, 0.0],
            1.0,
            phi,
        );
        let (min_x, min_y, max_x, max_y) = bbox_of(&local);
        let (tw, th) = (max_x - min_x, max_y - min_y);
        let target = json!([
            50.0 - tw,
            40.0 - th,
            50.0 + tw,
            40.0 + th
        ]);
        let shifted = candidate_from_bbox(&target, &tpl, Some(30.0)).unwrap();
        assert!((shifted["phi_deg"].as_f64().unwrap() - 30.0).abs() < 1e-9);
        assert!((shifted["lam"].as_f64().unwrap() - 2.0).abs() < 1e-5);
        assert!((shifted["cx"].as_f64().unwrap() - 50.0).abs() < 1e-9);
        assert!((shifted["cy"].as_f64().unwrap() - 40.0).abs() < 1e-9);

        let nonuniform = candidate_from_bbox(&json!([0, 0, 75, 150]), &tpl, None).unwrap();
        let expected = (75.0 * 50.0 + 150.0 * 60.0) / (50.0_f64.powi(2) + 60.0_f64.powi(2));
        assert!((nonuniform["lam"].as_f64().unwrap() - expected).abs() < 1e-9);
        let huge = candidate_from_bbox(&json!([0, 0, 2000, 2000]), &tpl, None).unwrap();
        assert_eq!(huge["lam"], json!(8.0));
        assert_eq!(huge["lam_clamped"], json!(true));
    }

    #[test]
    fn bbox_validation_errors() {
        let tpl = template();
        assert!(candidate_from_bbox(&json!([10, 10, 10, 50]), &tpl, None)
            .unwrap_err()
            .contains("bbox must satisfy"));
        assert!(candidate_from_bbox(&json!([10, 10, 50]), &tpl, None)
            .unwrap_err()
            .contains("bbox must contain 4 numbers"));
        assert!(candidate_from_bbox(&json!(["a", 0, 10, 10]), &tpl, None)
            .unwrap_err()
            .contains("bbox x0 must be numeric"));
        assert_eq!(
            candidate_from_bbox(&json!([0, 0, 10, 10]), &tpl, Some(f64::INFINITY))
                .unwrap_err(),
            "endplate_angle_deg must be finite"
        );
    }

    #[test]
    fn quad_candidate_recovers_rotation_scale_and_center() {
        let tpl = template();
        let (cx, cy) = (120.0, 100.0);
        let (half_w, half_h) = (50.0, 60.0);
        let angle = 30.0_f64.to_radians();
        let (c, s) = (angle.cos(), angle.sin());
        let corners = [
            (-half_w, -half_h),
            (half_w, -half_h),
            (half_w, half_h),
            (-half_w, half_h),
        ];
        let quad: Vec<[f64; 2]> = corners
            .iter()
            .map(|(x, y)| [cx + x * c - y * s, cy + x * s + y * c])
            .collect();
        let res = candidate_from_quad(&py_points(&quad), &tpl, None).unwrap();
        assert_eq!(res["input_mode"], json!("quad"));
        assert!((res["cx"].as_f64().unwrap() - cx).abs() < 1e-4);
        assert!((res["cy"].as_f64().unwrap() - cy).abs() < 2e-4);
        assert!((res["lam"].as_f64().unwrap() - 2.0).abs() < 2e-4);
        assert!((res["phi_deg"].as_f64().unwrap() - 30.0).abs() < 2e-4);
        let override_angle = candidate_from_quad(&py_points(&quad), &tpl, Some(15.0)).unwrap();
        assert!((override_angle["phi_deg"].as_f64().unwrap() - 15.0).abs() < 2e-4);

        let square_quad =
            json!([[60, 40], [160, 40], [160, 160], [60, 160]]);
        let plain = candidate_from_quad(&square_quad, &tpl, None).unwrap();
        assert_eq!(plain["cx"], json!(110.0));
        assert_eq!(plain["cy"], json!(100.0));
    }

    #[test]
    fn endplate_points_candidate_recovers_transform_and_reversal() {
        let tpl = template();
        let (cx, cy, lam, phi) = (120.0, 90.0, 1.6, 20.0);
        let arc = &tpl.endplate.arc_points;
        let endpoints = geometry::similarity_apply(
            &[arc[0], arc[arc.len() - 1]],
            tpl.centroid_array(),
            [cx, cy],
            lam,
            phi,
        );
        let pts = py_points(&endpoints);
        let res = candidate_from_endplate_points(&pts, &tpl).unwrap();
        assert_eq!(res["input_mode"], json!("endplate_points"));
        assert!((res["cx"].as_f64().unwrap() - cx).abs() < 1e-3);
        assert!((res["cy"].as_f64().unwrap() - cy).abs() < 1e-3);
        assert!((res["lam"].as_f64().unwrap() - lam).abs() < 1e-3);
        assert!((res["phi_deg"].as_f64().unwrap() - phi).abs() < 1e-3);
        let rev_pts = json!([[endpoints[1][0], endpoints[1][1]], [endpoints[0][0], endpoints[0][1]]]);
        let rev = candidate_from_endplate_points(&rev_pts, &tpl).unwrap();
        assert!((rev["cx"].as_f64().unwrap() - cx).abs() < 1e-3);
        assert!((rev["cy"].as_f64().unwrap() - cy).abs() < 1e-3);
        assert!((rev["lam"].as_f64().unwrap() - lam).abs() < 1e-3);
        assert!((rev["phi_deg"].as_f64().unwrap() - phi).abs() < 1e-3);
        assert!(res["bbox"].is_null());
        assert!(res["endplate_points"].as_array().unwrap().len() == 2);
        assert_eq!(res["lam_clamped"], json!(false));
    }

    #[test]
    fn resolve_candidate_modes_and_errors() {
        let tpl = template();
        let resolved = resolve_candidate(
            &json!({
                "vertebra": "L3",
                "bbox": [70, 50, 170, 170],
                "endplate_angle_deg": 0.0,
                "template_version": 1
            }),
            &tpl,
            "candidate (L3)",
        )
        .unwrap();
        assert_eq!(resolved["cx"], json!(120.0));
        assert_eq!(resolved["cy"], json!(110.0));
        assert_eq!(resolved["sign"], json!(-1));
        assert_eq!(resolved["template_version"], json!(1));
        assert_eq!(resolved["template_source"], json!("R01.jpg"));
        assert_eq!(resolved["input_mode"], json!("bbox"));

        let transform = resolve_candidate(
            &json!({"cx": 10, "cy": 20, "lam": 0.5, "phi_deg": 85, "sign": 1}),
            &tpl,
            "",
        )
        .unwrap();
        assert_eq!(transform["input_mode"], json!("transform"));
        assert_eq!(transform["sign"], json!(1));
        assert_eq!(transform["lam_raw"], json!(0.5));
        assert_eq!(transform["lam_clamped"], json!(false));

        // Localizer metadata (score/confidence/source/angle_deg) is accepted
        // without weakening unknown-field validation.
        let with_meta = resolve_candidate(
            &json!({
                "vertebra": "L3",
                "cx": 10, "cy": 20, "lam": 0.5, "phi_deg": 0,
                "angle_deg": 0, "sign": -1,
                "template_version": 1, "template_source": "R01.jpg",
                "score": 0.71, "confidence": 0.9, "source": "global_localizer"
            }),
            &tpl,
            "",
        )
        .unwrap();
        assert_eq!(with_meta["cx"], json!(10.0));

        let by_angle = resolve_candidate(
            &json!({"cx": 10, "cy": 20, "lam": 1.0, "endplate_angle_deg": 10.0}),
            &tpl,
            "",
        )
        .unwrap();
        assert!((by_angle["phi_deg"].as_f64().unwrap() - 10.0).abs() < 1e-9);

        let err = resolve_candidate(
            &json!({"cx": 1, "cy": 2, "lam": 1, "phi_deg": 0, "version": 1}),
            &tpl,
            "",
        )
        .unwrap_err();
        assert!(err.contains("unknown candidate field(s): version"));
        assert!(err.contains("version -> template_version"));
        assert!(err.contains("; allowed: anchor_direction"));

        let both = resolve_candidate(
            &json!({"bbox": [0, 0, 10, 10], "cx": 1}),
            &tpl,
            "",
        )
        .unwrap_err();
        assert!(both.contains("not both (got cx with bbox)"));
        assert!(resolve_candidate(
            &json!({"endplate_points": [[0, 0], [10, 0]], "endplate_angle_deg": 0}),
            &tpl,
            "",
        )
        .unwrap_err()
        .contains("already defines the endplate angle"));
        assert!(resolve_candidate(
            &json!({"phi_deg": 0, "endplate_angle_deg": 0, "cx": 1, "cy": 2, "lam": 1}),
            &tpl,
            "",
        )
        .unwrap_err()
        .contains("provide either phi_deg or endplate_angle_deg"));
        assert!(resolve_candidate(
            &json!({"vertebra": "L3", "cx": 1, "cy": 2, "lam": 1}),
            &tpl,
            "",
        )
        .unwrap_err()
        .contains("missing field 'phi_deg'"));
        assert_eq!(
            resolve_candidate(&json!([]), &tpl, "ctx").unwrap_err(),
            "ctx: candidate must be an object"
        );
    }

    #[test]
    fn adjust_candidate_shifts_scales_wraps_and_roundtrips_fields() {
        let candidate = json!({
            "vertebra": "L3",
            "cx": 100.0,
            "cy": 80.0,
            "lam": 0.5,
            "phi_deg": 85.0,
            "sign": -1,
            "template_version": 2,
            "template_source": "高剂量X线/R01.jpg"
        });
        let adjusted =
            adjust_candidate(&candidate, 5.0, -3.0, 1.2, 10.0).unwrap();
        assert_eq!(adjusted["vertebra"], json!("L3"));
        assert_eq!(adjusted["cx"], json!(105.0));
        assert_eq!(adjusted["cy"], json!(77.0));
        assert_eq!(adjusted["lam"], json!(0.6));
        assert_eq!(adjusted["phi_deg"], json!(-85.0));
        assert_eq!(adjusted["sign"], json!(-1));
        assert_eq!(adjusted["template_version"], json!(2));
        assert_eq!(adjusted["template_source"], json!("高剂量X线/R01.jpg"));
        assert_eq!(adjusted["deltas"]["dx"], json!(5.0));
        assert_eq!(adjusted["deltas"]["lam_before"], json!(0.5));
        assert_eq!(adjusted["deltas"]["lam_clamped"], json!(false));

        let clamped = adjust_candidate(&candidate, 0.0, 0.0, 100.0, 0.0).unwrap();
        assert_eq!(clamped["lam"], json!(8.0));
        assert_eq!(clamped["deltas"]["lam_clamped"], json!(true));
        assert!((clamped["deltas"]["lam_effective_scale"].as_f64().unwrap() - 16.0).abs() < 1e-9);

        assert!(adjust_candidate(&candidate, 0.0, 0.0, 0.0, 0.0)
            .unwrap_err()
            .contains("scale_factor"));
        assert!(adjust_candidate(&candidate, f64::NAN, 0.0, 1.0, 0.0)
            .unwrap_err()
            .contains("finite"));
        assert!(adjust_candidate(
            &json!({"vertebra": "XX", "cx": 1, "cy": 2, "lam": 0.5, "phi_deg": 0}),
            0.0,
            0.0,
            1.0,
            0.0,
        )
        .unwrap_err()
        .contains("invalid vertebra"));
        assert!(adjust_candidate(
            &json!({"vertebra": "L3", "cx": 1, "cy": 2, "lam": 0.5}),
            0.0,
            0.0,
            1.0,
            0.0,
        )
        .unwrap_err()
        .contains("candidate missing field 'phi_deg'"));
    }
}
