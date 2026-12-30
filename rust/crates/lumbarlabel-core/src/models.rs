//! Typed data objects shared by the core and the UI.
//!
//! JSON layout and rounding mirror `lumbarlabel/core/models.py` exactly.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Local, SecondsFormat};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::geometry::{self, GeometryError};
use crate::json_util::{
    get_field, json_f64, json_i64, json_string_opt, json_usize, parse_indices, parse_point2,
    parse_points, py_str, py_truthy, require_field, round4, round6, round8, field_float,
    field_int, field_required_float, field_string, py_float,
};

pub type Point = geometry::Point;

pub const VERTEBRAE: [&str; 6] = ["L1", "L2", "L3", "L4", "L5", "S1"];
pub const FRAME_SCHEMA: &str = "lumbarlabel/frame/2";
pub const TEMPLATES_SCHEMA: &str = "lumbarlabel/templates/2";
pub const SERIES_SCHEMA: &str = "lumbarlabel/series/1";
pub const SPEC_VERSION: &str = "measure-v3";

/// Local-timezone ISO-8601 timestamp with second precision, e.g.
/// `2026-12-30T15:00:00+08:00` (matches Python
/// `datetime.now().astimezone().isoformat(timespec="seconds")`).
pub fn now_iso() -> String {
    Local::now().to_rfc3339_opts(SecondsFormat::Secs, false)
}

fn points_to_value(points: &[Point]) -> Value {
    Value::Array(
        points
            .iter()
            .map(|p| Value::Array(vec![json_f64(p[0]), json_f64(p[1])]))
            .collect(),
    )
}

fn point_to_value(point: Point) -> Value {
    Value::Array(vec![json_f64(point[0]), json_f64(point[1])])
}

fn object_to_value(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}

fn required_points(data: &Value, key: &str) -> Result<Vec<Point>, String> {
    parse_points(require_field(data, key)?, key)
}

// ---------------------------------------------------------------------------
// Endplate
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Endplate {
    pub angle_deg: f64,
    pub sign: i32,
    pub rms_px: f64,
    pub span_px: f64,
    pub arc_indices: Vec<usize>,
    pub arc_points: Vec<Point>,
}

impl Endplate {
    pub fn new(
        angle_deg: f64,
        sign: i32,
        rms_px: f64,
        span_px: f64,
        arc_indices: Vec<usize>,
        arc_points: Vec<Point>,
    ) -> Self {
        Self {
            angle_deg,
            sign,
            rms_px,
            span_px,
            arc_indices,
            arc_points,
        }
    }

    pub fn to_value(&self) -> Value {
        object_to_value(vec![
            ("angle_deg", json_f64(round6(self.angle_deg))),
            ("sign", json_i64(self.sign as i64)),
            ("rms_px", json_f64(round4(self.rms_px))),
            ("span_px", json_f64(round4(self.span_px))),
            (
                "arc_indices",
                Value::Array(self.arc_indices.iter().map(|i| json_usize(*i)).collect()),
            ),
            ("arc_points", points_to_value(&self.arc_points)),
        ])
    }

    pub fn to_dict(&self) -> Value {
        self.to_value()
    }

    pub fn from_value(data: &Value) -> Result<Self, String> {
        if !data.is_object() {
            return Err("endplate must be an object".to_string());
        }
        let angle_deg = field_required_float(data, "angle_deg")?;
        let sign = field_int(data, "sign", 1)?;
        let rms_px = field_float(data, "rms_px", 0.0)?;
        let span_px = field_float(data, "span_px", 0.0)?;
        let arc_indices = match get_field(data, "arc_indices") {
            Some(v) => parse_indices(v, "arc_indices")?,
            None => Vec::new(),
        };
        let arc_points = match get_field(data, "arc_points") {
            Some(v) => parse_points(v, "arc_points")?,
            None => Vec::new(),
        };
        Ok(Self {
            angle_deg,
            sign,
            rms_px,
            span_px,
            arc_indices,
            arc_points,
        })
    }

    pub fn from_dict(data: &Value) -> Result<Self, String> {
        Self::from_value(data)
    }
}

impl Serialize for Endplate {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Endplate {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------------------
// Template
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Template {
    pub vertebra: String,
    pub contour: Vec<Point>,
    pub centroid: Point,
    pub area_px2: f64,
    pub linear_size_px: f64,
    pub endplate: Endplate,
    pub source_image: String,
    pub version: i32,
    pub created_at: String,
}

impl Template {
    /// Build a template from a contour and endplate arc indices.
    pub fn build(
        vertebra: &str,
        contour: &[Point],
        arc_indices: &[usize],
        source_image: &str,
        sign: i32,
        step: f64,
    ) -> Result<Self, GeometryError> {
        let pts = contour.to_vec();
        let area = geometry::polygon_area(&pts);
        let centroid = geometry::polygon_centroid(&pts)?;
        let raw_arc = geometry::arc_points(&pts, arc_indices)?;
        let arc_pts = geometry::resample_polyline(&raw_arc, step);
        let line = geometry::fit_line(&arc_pts)?;
        let angle = geometry::wrap_deg(line.angle_rad.to_degrees());
        let endplate = Endplate {
            angle_deg: angle,
            sign,
            rms_px: line.rms,
            span_px: line.span,
            arc_indices: arc_indices.to_vec(),
            arc_points: raw_arc,
        };
        Ok(Self {
            vertebra: vertebra.to_string(),
            contour: pts,
            centroid,
            area_px2: area,
            linear_size_px: area.max(1e-9).sqrt(),
            endplate,
            source_image: source_image.to_string(),
            version: 1,
            created_at: now_iso(),
        })
    }

    /// Convenience wrapper with Python's default `sign=1`, `step=2.0`.
    pub fn build_default(
        vertebra: &str,
        contour: &[Point],
        arc_indices: &[usize],
        source_image: &str,
    ) -> Result<Self, GeometryError> {
        Self::build(vertebra, contour, arc_indices, source_image, 1, 2.0)
    }

    pub fn contour_array(&self) -> &[Point] {
        &self.contour
    }

    pub fn centroid_array(&self) -> Point {
        self.centroid
    }

    pub fn to_value(&self) -> Value {
        let directed =
            geometry::directed_angle_deg(self.endplate.angle_deg, self.endplate.sign);
        let theta = directed.to_radians();
        object_to_value(vec![
            ("version", json_i64(self.version as i64)),
            ("source_image", Value::String(self.source_image.clone())),
            ("contour", points_to_value(&self.contour)),
            ("centroid", point_to_value(self.centroid)),
            ("area_px2", json_f64(round4(self.area_px2))),
            ("linear_size_px", json_f64(round4(self.linear_size_px))),
            ("scale_percent", json_f64(100.0)),
            ("angle_deg", json_f64(round6(self.endplate.angle_deg))),
            ("sign", json_i64(self.endplate.sign as i64)),
            ("directed_angle_deg", json_f64(round6(directed))),
            (
                "direction_unit",
                Value::Array(vec![
                    json_f64(round8(theta.cos())),
                    json_f64(round8(theta.sin())),
                ]),
            ),
            ("endplate", self.endplate.to_value()),
            ("created_at", Value::String(self.created_at.clone())),
        ])
    }

    pub fn to_dict(&self) -> Value {
        self.to_value()
    }

    pub fn from_value(vertebra: &str, data: &Value) -> Result<Self, String> {
        if !data.is_object() {
            return Err("template must be an object".to_string());
        }
        let area = field_float(data, "area_px2", 0.0)?;
        let contour = required_points(data, "contour")?;
        let centroid = parse_point2(require_field(data, "centroid")?, "centroid")?;
        let linear_size_px = match get_field(data, "linear_size_px") {
            Some(v) => py_float(v)?,
            None => area.max(1e-9).sqrt(),
        };
        let endplate = Endplate::from_value(require_field(data, "endplate")?)?;
        let source_image = field_string(data, "source_image", "")?;
        let version = field_int(data, "version", 1)?;
        let created_at = match get_field(data, "created_at") {
            Some(v) => py_str(v),
            None => now_iso(),
        };
        Ok(Self {
            vertebra: vertebra.to_string(),
            contour,
            centroid,
            area_px2: area,
            linear_size_px,
            endplate,
            source_image,
            version,
            created_at,
        })
    }

    pub fn from_dict(vertebra: &str, data: &Value) -> Result<Self, String> {
        Self::from_value(vertebra, data)
    }
}

impl Serialize for Template {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Template {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let vertebra = get_field(&value, "vertebra")
            .map(py_str)
            .unwrap_or_default();
        Self::from_value(&vertebra, &value).map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------------------
// Transform
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Transform {
    pub cx: f64,
    pub cy: f64,
    pub lam: f64,
    pub phi_deg: f64,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            cx: 0.0,
            cy: 0.0,
            lam: 1.0,
            phi_deg: 0.0,
        }
    }
}

impl Transform {
    pub fn new(cx: f64, cy: f64, lam: f64, phi_deg: f64) -> Self {
        Self {
            cx,
            cy,
            lam,
            phi_deg,
        }
    }

    pub fn to_value(&self) -> Value {
        object_to_value(vec![
            ("cx", json_f64(round4(self.cx))),
            ("cy", json_f64(round4(self.cy))),
            ("lam", json_f64(round6(self.lam))),
            ("phi_deg", json_f64(round4(self.phi_deg))),
        ])
    }

    pub fn to_dict(&self) -> Value {
        self.to_value()
    }

    pub fn from_value(data: &Value) -> Result<Self, String> {
        if !data.is_object() {
            return Err("transform must be an object".to_string());
        }
        Ok(Self {
            cx: field_required_float(data, "cx")?,
            cy: field_required_float(data, "cy")?,
            lam: field_float(data, "lam", 1.0)?,
            phi_deg: field_float(data, "phi_deg", 0.0)?,
        })
    }

    pub fn from_dict(data: &Value) -> Result<Self, String> {
        Self::from_value(data)
    }

    pub fn interpolate(&self, other: &Transform, t: f64) -> Transform {
        let delta_phi = (other.phi_deg - self.phi_deg + 180.0).rem_euclid(360.0) - 180.0;
        Transform {
            cx: self.cx + (other.cx - self.cx) * t,
            cy: self.cy + (other.cy - self.cy) * t,
            lam: self.lam + (other.lam - self.lam) * t,
            phi_deg: self.phi_deg + delta_phi * t,
        }
    }
}

impl Serialize for Transform {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Transform {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------------------
// Measurement
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Measurement {
    pub vertebra: String,
    pub contour: Vec<Point>,
    pub centroid: Point,
    pub angle_deg: f64,
    pub sign: i32,
    pub area_px2: f64,
    pub source: String,
    pub template_version: i32,
    pub template_source: String,
    pub transform: Option<Transform>,
    pub position_status: String,
    pub direction_status: String,
    pub missing_reason: Option<String>,
    pub missing_note: String,
    pub review_state: String,
    pub template_area_px2: f64,
    pub template_linear_size_px: f64,
    pub edge_score: Option<f64>,
}

impl Measurement {
    pub fn new(
        vertebra: &str,
        contour: Vec<Point>,
        centroid: Point,
        angle_deg: f64,
        sign: i32,
        area_px2: f64,
    ) -> Self {
        Self {
            vertebra: vertebra.to_string(),
            contour,
            centroid,
            angle_deg,
            sign,
            area_px2,
            source: "template".to_string(),
            template_version: 1,
            template_source: String::new(),
            transform: None,
            position_status: "measured".to_string(),
            direction_status: "measured".to_string(),
            missing_reason: None,
            missing_note: String::new(),
            review_state: "confirmed".to_string(),
            template_area_px2: 0.0,
            template_linear_size_px: 0.0,
            edge_score: None,
        }
    }

    pub fn from_template(template: &Template, transform: &Transform) -> Self {
        let dst = geometry::similarity_apply(
            &template.contour,
            template.centroid,
            [transform.cx, transform.cy],
            transform.lam,
            transform.phi_deg,
        );
        let area = template.area_px2 * transform.lam * transform.lam;
        let angle_deg =
            geometry::wrap_deg(template.endplate.angle_deg + transform.phi_deg);
        Self {
            vertebra: template.vertebra.clone(),
            contour: dst,
            centroid: [transform.cx, transform.cy],
            angle_deg,
            sign: template.endplate.sign,
            area_px2: area,
            source: "template".to_string(),
            template_version: template.version,
            template_source: template.source_image.clone(),
            transform: Some(transform.clone()),
            position_status: "measured".to_string(),
            direction_status: "measured".to_string(),
            missing_reason: None,
            missing_note: String::new(),
            review_state: "confirmed".to_string(),
            template_area_px2: template.area_px2,
            template_linear_size_px: template.linear_size_px,
            edge_score: None,
        }
    }

    pub fn linear_size_px(&self) -> f64 {
        self.area_px2.max(0.0).sqrt()
    }

    pub fn directed_angle_deg(&self) -> f64 {
        geometry::directed_angle_deg(self.angle_deg, self.sign)
    }

    pub fn direction_unit(&self) -> Point {
        geometry::unit_vector(self.directed_angle_deg())
    }

    pub fn scale_percent(&self) -> f64 {
        let lam = self.transform.as_ref().map(|t| t.lam).unwrap_or(1.0);
        lam * 100.0
    }

    pub fn area_ratio(&self) -> f64 {
        let mut template_area = self.template_area_px2;
        if template_area <= 0.0 {
            let lam = self.transform.as_ref().map(|t| t.lam).unwrap_or(1.0);
            template_area = if lam != 0.0 {
                self.area_px2 / (lam * lam)
            } else {
                0.0
            };
        }
        if template_area > 0.0 {
            self.area_px2 / template_area
        } else {
            0.0
        }
    }

    pub fn to_value(&self) -> Value {
        let lam = self.transform.as_ref().map(|t| t.lam).unwrap_or(1.0);
        let mut template_area = self.template_area_px2;
        if template_area <= 0.0 {
            template_area = if lam != 0.0 {
                self.area_px2 / (lam * lam)
            } else {
                self.area_px2
            };
        }
        let template_linear = if self.template_linear_size_px != 0.0 {
            self.template_linear_size_px
        } else {
            template_area.max(0.0).sqrt()
        };
        let directed = if self.direction_status == "measured" {
            json_f64(round6(self.directed_angle_deg()))
        } else {
            Value::Null
        };
        let direction_unit = if self.direction_status == "measured" {
            let unit = self.direction_unit();
            Value::Array(vec![
                json_f64(round8(unit[0])),
                json_f64(round8(unit[1])),
            ])
        } else {
            Value::Null
        };
        let mut pairs = vec![
            ("source", Value::String(self.source.clone())),
            ("template_version", json_i64(self.template_version as i64)),
            (
                "template_source",
                Value::String(self.template_source.clone()),
            ),
            ("contour", points_to_value(&self.contour)),
            ("centroid", point_to_value(self.centroid)),
            ("angle_deg", json_f64(round6(self.angle_deg))),
            ("sign", json_i64(self.sign as i64)),
            ("area_px2", json_f64(round4(self.area_px2))),
            (
                "position_status",
                Value::String(self.position_status.clone()),
            ),
            (
                "direction_status",
                Value::String(self.direction_status.clone()),
            ),
            (
                "missing_reason",
                json_string_opt(self.missing_reason.as_deref()),
            ),
            ("missing_note", Value::String(self.missing_note.clone())),
            ("review_state", Value::String(self.review_state.clone())),
            ("directed_angle_deg", directed),
            ("direction_unit", direction_unit),
            ("linear_size_px", json_f64(round4(self.linear_size_px()))),
            ("scale_percent", json_f64(round4(self.scale_percent()))),
            ("area_ratio", json_f64(round6(self.area_ratio()))),
            ("template_area_px2", json_f64(round4(template_area))),
            (
                "template_linear_size_px",
                json_f64(round4(template_linear)),
            ),
            (
                "edge_score",
                match self.edge_score {
                    Some(value) => json_f64(round6(value)),
                    None => Value::Null,
                },
            ),
        ];
        if let Some(transform) = &self.transform {
            pairs.push(("transform", transform.to_value()));
        }
        object_to_value(pairs)
    }

    pub fn to_dict(&self) -> Value {
        self.to_value()
    }

    pub fn from_value(vertebra: &str, data: &Value) -> Result<Self, String> {
        if !data.is_object() {
            return Err("measurement must be an object".to_string());
        }
        let contour = required_points(data, "contour")?;
        let centroid = parse_point2(require_field(data, "centroid")?, "centroid")?;
        let angle_deg = field_required_float(data, "angle_deg")?;
        let sign = field_int(data, "sign", 1)?;
        let area_px2 = field_float(data, "area_px2", 0.0)?;
        let source = field_string(data, "source", "template")?;
        let template_version = field_int(data, "template_version", 1)?;
        let template_source = field_string(data, "template_source", "")?;
        let transform = match get_field(data, "transform") {
            Some(value) if py_truthy(value) => Some(Transform::from_value(value)?),
            _ => None,
        };
        let position_status = field_string(data, "position_status", "measured")?;
        let direction_status = field_string(data, "direction_status", "measured")?;
        let missing_reason = match get_field(data, "missing_reason") {
            Some(value) if py_truthy(value) => Some(py_str(value)),
            _ => None,
        };
        let missing_note = field_string(data, "missing_note", "")?;
        let review_state = field_string(data, "review_state", "confirmed")?;
        let template_area_px2 = field_float(data, "template_area_px2", 0.0)?;
        let template_linear_size_px = field_float(data, "template_linear_size_px", 0.0)?;
        let edge_score = match get_field(data, "edge_score") {
            Some(Value::Null) | None => None,
            Some(value) => Some(py_float(value)?),
        };
        Ok(Self {
            vertebra: vertebra.to_string(),
            contour,
            centroid,
            angle_deg,
            sign,
            area_px2,
            source,
            template_version,
            template_source,
            transform,
            position_status,
            direction_status,
            missing_reason,
            missing_note,
            review_state,
            template_area_px2,
            template_linear_size_px,
            edge_score,
        })
    }

    pub fn from_dict(vertebra: &str, data: &Value) -> Result<Self, String> {
        Self::from_value(vertebra, data)
    }
}

impl Serialize for Measurement {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Measurement {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let vertebra = get_field(&value, "vertebra")
            .map(py_str)
            .unwrap_or_default();
        Self::from_value(&vertebra, &value).map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------------------
// MissingRecord
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct MissingRecord {
    pub vertebra: String,
    pub reason: String,
    pub position: String,
    pub direction: String,
    pub note: String,
    pub anchor: Option<Point>,
    pub review_state: String,
    pub source: String,
}

impl MissingRecord {
    pub fn new(vertebra: &str) -> Self {
        Self {
            vertebra: vertebra.to_string(),
            reason: "occluded".to_string(),
            position: "missing".to_string(),
            direction: "missing".to_string(),
            note: String::new(),
            anchor: None,
            review_state: "confirmed".to_string(),
            source: "human".to_string(),
        }
    }

    pub fn to_value(&self) -> Value {
        let mut pairs = vec![
            ("reason", Value::String(self.reason.clone())),
            ("position", Value::String(self.position.clone())),
            ("direction", Value::String(self.direction.clone())),
            ("note", Value::String(self.note.clone())),
            (
                "review_state",
                Value::String(self.review_state.clone()),
            ),
            ("source", Value::String(self.source.clone())),
        ];
        if let Some(anchor) = self.anchor {
            pairs.push(("anchor", point_to_value(anchor)));
        }
        object_to_value(pairs)
    }

    pub fn to_dict(&self) -> Value {
        self.to_value()
    }

    pub fn from_value(vertebra: &str, data: &Value) -> Result<Self, String> {
        if !data.is_object() {
            return Err("missing record must be an object".to_string());
        }
        let anchor = match get_field(data, "anchor") {
            Some(value) if py_truthy(value) => Some(parse_point2(value, "anchor")?),
            _ => None,
        };
        Ok(Self {
            vertebra: vertebra.to_string(),
            reason: field_string(data, "reason", "occluded")?,
            position: field_string(data, "position", "missing")?,
            direction: field_string(data, "direction", "missing")?,
            note: field_string(data, "note", "")?,
            anchor,
            review_state: field_string(data, "review_state", "confirmed")?,
            source: field_string(data, "source", "human")?,
        })
    }

    pub fn from_dict(vertebra: &str, data: &Value) -> Result<Self, String> {
        Self::from_value(vertebra, data)
    }
}

impl Serialize for MissingRecord {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for MissingRecord {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let vertebra = get_field(&value, "vertebra")
            .map(py_str)
            .unwrap_or_default();
        Self::from_value(&vertebra, &value).map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------------------
// FrameAnnotation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct FrameAnnotation {
    pub image: String,
    pub width: i32,
    pub height: i32,
    pub vertebrae: BTreeMap<String, Measurement>,
    pub missing: BTreeMap<String, MissingRecord>,
    pub updated_at: String,
}

impl Default for FrameAnnotation {
    fn default() -> Self {
        Self::new("", 0, 0)
    }
}

impl FrameAnnotation {
    pub fn new(image: &str, width: i32, height: i32) -> Self {
        Self {
            image: image.to_string(),
            width,
            height,
            vertebrae: BTreeMap::new(),
            missing: BTreeMap::new(),
            updated_at: now_iso(),
        }
    }

    pub fn touch(&mut self) {
        self.updated_at = now_iso();
    }

    pub fn to_value(&self) -> Value {
        let mut recorded: BTreeSet<&str> = BTreeSet::new();
        for key in self.vertebrae.keys() {
            recorded.insert(key.as_str());
        }
        for key in self.missing.keys() {
            recorded.insert(key.as_str());
        }
        let unrecorded: Vec<Value> = VERTEBRAE
            .iter()
            .filter(|level| !recorded.contains(**level))
            .map(|level| Value::String((*level).to_string()))
            .collect();
        let draft = self
            .vertebrae
            .values()
            .filter(|m| m.review_state == "draft")
            .count()
            + self
                .missing
                .values()
                .filter(|r| r.review_state == "draft")
                .count();
        let draft_missing = self
            .missing
            .values()
            .filter(|r| r.review_state == "draft")
            .count();
        let mut summary = Map::new();
        summary.insert("recorded".to_string(), json_usize(recorded.len()));
        summary.insert("total".to_string(), json_usize(VERTEBRAE.len()));
        summary.insert("unrecorded".to_string(), Value::Array(unrecorded));
        summary.insert("draft".to_string(), json_usize(draft));
        summary.insert("draft_missing".to_string(), json_usize(draft_missing));
        summary.insert("missing".to_string(), json_usize(self.missing.len()));

        let mut vertebrae = Map::new();
        for (key, measurement) in &self.vertebrae {
            vertebrae.insert(key.clone(), measurement.to_value());
        }
        let mut missing = Map::new();
        for (key, record) in &self.missing {
            missing.insert(key.clone(), record.to_value());
        }
        let mut root = Map::new();
        root.insert("schema".to_string(), Value::String(FRAME_SCHEMA.to_string()));
        root.insert(
            "spec_version".to_string(),
            Value::String(SPEC_VERSION.to_string()),
        );
        root.insert("image".to_string(), Value::String(self.image.clone()));
        root.insert("width".to_string(), json_i64(self.width as i64));
        root.insert("height".to_string(), json_i64(self.height as i64));
        root.insert(
            "updated_at".to_string(),
            Value::String(self.updated_at.clone()),
        );
        root.insert(
            "frame_status".to_string(),
            Value::String(frame_status(self).to_string()),
        );
        root.insert("summary".to_string(), Value::Object(summary));
        root.insert("vertebrae".to_string(), Value::Object(vertebrae));
        root.insert("missing".to_string(), Value::Object(missing));
        Value::Object(root)
    }

    pub fn to_dict(&self) -> Value {
        self.to_value()
    }

    pub fn from_value(data: &Value) -> Result<Self, String> {
        if !data.is_object() {
            return Err("frame data must be an object".to_string());
        }
        let mut vertebrae = BTreeMap::new();
        match get_field(data, "vertebrae") {
            Some(Value::Object(map)) => {
                for (key, payload) in map {
                    let measurement = Measurement::from_value(key, payload)
                        .map_err(|err| format!("vertebra {key:?}: {err}"))?;
                    vertebrae.insert(key.clone(), measurement);
                }
            }
            None => {}
            Some(_) => return Err("vertebrae must be an object".to_string()),
        }
        let mut missing = BTreeMap::new();
        match get_field(data, "missing") {
            Some(Value::Object(map)) => {
                for (key, payload) in map {
                    let record = MissingRecord::from_value(key, payload)
                        .map_err(|err| format!("missing {key:?}: {err}"))?;
                    missing.insert(key.clone(), record);
                }
            }
            None => {}
            Some(_) => return Err("missing must be an object".to_string()),
        }
        let image = field_string(data, "image", "")?;
        let width = field_int(data, "width", 0)?;
        let height = field_int(data, "height", 0)?;
        let updated_at = match get_field(data, "updated_at") {
            Some(v) => py_str(v),
            None => now_iso(),
        };
        Ok(Self {
            image,
            width,
            height,
            vertebrae,
            missing,
            updated_at,
        })
    }

    pub fn from_dict(data: &Value) -> Result<Self, String> {
        Self::from_value(data)
    }
}

impl Serialize for FrameAnnotation {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for FrameAnnotation {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// none | partial | draft | confirmed.
///
/// A frame is complete only when every protocol vertebra has either a
/// measurement or a missing record; draft records take precedence.
pub fn frame_status(frame: &FrameAnnotation) -> &'static str {
    let recorded_count = {
        let mut set: BTreeSet<&str> = BTreeSet::new();
        for key in frame.vertebrae.keys() {
            set.insert(key.as_str());
        }
        for key in frame.missing.keys() {
            set.insert(key.as_str());
        }
        set
    };
    if recorded_count.is_empty() {
        return "none";
    }
    if frame
        .vertebrae
        .values()
        .any(|m| m.review_state == "draft")
        || frame
            .missing
            .values()
            .any(|r| r.review_state == "draft")
    {
        return "draft";
    }
    if VERTEBRAE.iter().any(|level| !recorded_count.contains(*level)) {
        return "partial";
    }
    "confirmed"
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn now_iso_is_local_iso_seconds() {
        let stamp = now_iso();
        assert!(chrono::DateTime::parse_from_rfc3339(&stamp).is_ok(), "{stamp}");
        assert_eq!(stamp.len() >= 19, true);
        // seconds precision: no fractional second dot in the time portion
        assert!(!stamp[..19].contains('.'));
    }

    #[test]
    fn endplate_roundtrip_and_rounding() {
        let plate = Endplate::new(1.23456789, -1, 0.123456, 12.345678, vec![0, 1], vec![[0.0, 0.0], [1.5, 2.5]]);
        let value = plate.to_value();
        assert_eq!(value["angle_deg"], json!(1.234568));
        assert_eq!(value["rms_px"], json!(0.1235));
        assert_eq!(value["span_px"], json!(12.3457));
        let again = Endplate::from_value(&value).unwrap();
        assert_eq!(again.sign, -1);
        assert!((again.angle_deg - 1.234568).abs() < 1e-12);
    }

    #[test]
    fn template_build_and_roundtrip() {
        let contour = [[0.0, 0.0], [40.0, 0.0], [40.0, 30.0], [0.0, 30.0]];
        let template = Template::build("L3", &contour, &[0, 1], "high_dose/x.jpg", 1, 2.0).unwrap();
        assert!((template.area_px2 - 1200.0).abs() < 1e-9);
        assert!(template.endplate.angle_deg.abs() < 1e-9);
        assert!((template.linear_size_px - 1200.0f64.sqrt()).abs() < 1e-9);

        let value = template.to_value();
        assert_eq!(value["angle_deg"], json!(0.0));
        assert_eq!(value["scale_percent"], json!(100.0));
        assert_eq!(value["direction_unit"], json!([1.0, 0.0]));
        let again = Template::from_value("L3", &value).unwrap();
        assert_eq!(again.vertebra, "L3");
        assert_eq!(again.version, 1);
        assert_eq!(again.endplate.arc_indices, vec![0, 1]);
        assert!((again.area_px2 - 1200.0).abs() < 1e-9);
    }

    #[test]
    fn transform_interpolate_and_roundtrip() {
        let start = Transform::new(0.0, 0.0, 1.0, 170.0);
        let end = Transform::new(10.0, 20.0, 2.0, -170.0);
        let middle = start.interpolate(&end, 0.5);
        assert!((middle.cx - 5.0).abs() < 1e-9);
        assert!((middle.cy - 10.0).abs() < 1e-9);
        assert!((middle.lam - 1.5).abs() < 1e-9);
        assert!(middle.phi_deg.abs() <= 180.0);
        let value = Transform::new(1.234567, 2.345678, 1.2345678, 9.876543).to_value();
        assert_eq!(value["cx"], json!(1.2346));
        assert_eq!(value["cy"], json!(2.3457));
        assert_eq!(value["lam"], json!(1.234568));
        assert_eq!(value["phi_deg"], json!(9.8765));
    }

    #[test]
    fn measurement_from_template_and_derived_metrics() {
        let contour = [[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]];
        let template = Template::build("L3", &contour, &[0, 1], "x.jpg", 1, 2.0).unwrap();
        let transform = Transform::new(10.0, 20.0, 2.0, 90.0);
        let measurement = Measurement::from_template(&template, &transform);
        assert!((measurement.area_px2 - 400.0 * 4.0).abs() < 1e-9);
        assert!((measurement.angle_deg - 90.0).abs() < 1e-9);
        assert_eq!(measurement.centroid, [10.0, 20.0]);
        let value = measurement.to_value();
        assert_eq!(value["area_px2"], json!(1600.0));
        assert_eq!(value["scale_percent"], json!(200.0));
        assert_eq!(value["area_ratio"], json!(4.0));
        assert_eq!(value["direction_unit"], json!([0.0, 1.0]));
        let again = Measurement::from_value("L3", &value).unwrap();
        assert!((again.template_area_px2 - 400.0).abs() < 1e-9);
        assert!((again.area_ratio() - 4.0).abs() < 1e-9);
    }

    #[test]
    fn measurement_saves_derived_metrics_and_visibility() {
        let mut measurement = Measurement::new(
            "L3",
            vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            [10.0, 10.0],
            10.0,
            1,
            400.0,
        );
        measurement.transform = Some(Transform::new(10.0, 10.0, 1.2, 0.0));
        measurement.template_area_px2 = 100.0;
        measurement.template_linear_size_px = 10.0;
        measurement.edge_score = Some(0.42);
        measurement.direction_status = "missing".to_string();
        measurement.missing_reason = Some("endplate_not_visible".to_string());
        measurement.missing_note = "终板被遮挡".to_string();
        measurement.review_state = "draft".to_string();
        let payload = measurement.to_value();
        assert_eq!(payload["linear_size_px"], json!(20.0));
        assert_eq!(payload["scale_percent"], json!(120.0));
        assert_eq!(payload["area_ratio"], json!(4.0));
        assert_eq!(payload["edge_score"], json!(0.42));
        assert!(payload["directed_angle_deg"].is_null());
        assert!(payload["direction_unit"].is_null());
        let again = Measurement::from_value("L3", &payload).unwrap();
        assert_eq!(again.position_status, "measured");
        assert_eq!(again.direction_status, "missing");
        assert_eq!(again.missing_reason.as_deref(), Some("endplate_not_visible"));
        assert_eq!(again.missing_note, "终板被遮挡");
        assert_eq!(again.review_state, "draft");
    }

    #[test]
    fn measurement_without_transform_omits_transform_key() {
        let measurement = Measurement::new(
            "L3",
            vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            [5.0, 5.0],
            0.0,
            1,
            100.0,
        );
        let payload = measurement.to_value();
        assert!(payload.get("transform").is_none());
        assert_eq!(payload["linear_size_px"], json!(10.0));
        assert_eq!(payload["scale_percent"], json!(100.0));
        assert_eq!(payload["template_area_px2"], json!(100.0));
    }

    #[test]
    fn missing_record_roundtrip() {
        let mut record = MissingRecord::new("L4");
        record.reason = "blurred".to_string();
        record.direction = "not_attempted".to_string();
        record.note = "与 L3 重叠".to_string();
        record.anchor = Some([1.234567, 2.5]);
        let value = record.to_value();
        assert_eq!(value["anchor"], json!([1.234567, 2.5]));
        let again = MissingRecord::from_value("L4", &value).unwrap();
        assert_eq!(again, record);
        let mut no_anchor = MissingRecord::new("L5");
        no_anchor.anchor = None;
        assert!(no_anchor.to_value().get("anchor").is_none());
    }

    #[test]
    fn frame_status_completion_and_summary() {
        let mut frame = FrameAnnotation::new("f.jpg", 100, 80);
        assert_eq!(frame_status(&frame), "none");
        frame.vertebrae.insert(
            "L3".to_string(),
            Measurement::new(
                "L3",
                vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
                [5.0, 5.0],
                0.0,
                1,
                100.0,
            ),
        );
        assert_eq!(frame_status(&frame), "partial");
        let payload = frame.to_value();
        assert_eq!(payload["frame_status"], json!("partial"));
        assert_eq!(payload["summary"]["recorded"], json!(1));
        assert_eq!(payload["summary"]["total"], json!(6));
        assert_eq!(payload["summary"]["unrecorded"], json!(["L1", "L2", "L4", "L5", "S1"]));
        frame.vertebrae.get_mut("L3").unwrap().review_state = "draft".to_string();
        assert_eq!(frame_status(&frame), "draft");
        frame.vertebrae.get_mut("L3").unwrap().review_state = "confirmed".to_string();
        for level in ["L1", "L2", "L4", "L5", "S1"] {
            frame.missing.insert(
                level.to_string(),
                MissingRecord {
                    vertebra: level.to_string(),
                    reason: "out_of_view".to_string(),
                    ..MissingRecord::new(level)
                },
            );
        }
        assert_eq!(frame_status(&frame), "confirmed");
        let payload = frame.to_value();
        assert_eq!(payload["summary"]["recorded"], json!(6));
        assert_eq!(payload["schema"], json!("lumbarlabel/frame/2"));
        assert_eq!(payload["spec_version"], json!("measure-v3"));
        let again = FrameAnnotation::from_value(&payload).unwrap();
        assert_eq!(again.vertebrae.len(), 1);
        assert_eq!(again.missing.len(), 5);
        assert_eq!(again.vertebrae["L3"].vertebra, "L3");
    }

    #[test]
    fn serde_roundtrip_uses_python_compatible_json() {
        let mut frame = FrameAnnotation::new("low/f.jpg", 12, 13);
        frame.vertebrae.insert(
            "L3".to_string(),
            Measurement::new(
                "L3",
                vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
                [5.0, 5.0],
                1.23456789,
                1,
                100.123456,
            ),
        );
        let text = serde_json::to_string(&frame).unwrap();
        assert!(text.contains("\"angle_deg\":1.234568"));
        let back: FrameAnnotation = serde_json::from_str(&text).unwrap();
        assert_eq!(back.vertebrae["L3"].vertebra, "L3");
        assert_eq!(back.image, "low/f.jpg");
    }
}
