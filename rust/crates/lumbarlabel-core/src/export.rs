//! Dataset export: training CSV, LabelMe-style polygon JSON, branch CSVs and
//! the `summary.json` report.
//!
//! Faithful Rust port of `lumbarlabel/core/export.py`, plus the scope/stats
//! helpers reused by the API layer (`handlers_review._export_summary_for_root`).

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::geometry;
use crate::json_util::{json_f64, json_i64, json_usize, to_pretty_json};
use crate::models::{
    frame_status, FrameAnnotation, Measurement, MissingRecord, SPEC_VERSION, VERTEBRAE,
};
use crate::series::{alpha_for_frame, branch_u, scan_subject, Series};
use crate::store::{StoreError, SubjectStore};

pub const CSV_FIELDS: [&str; 31] = [
    "subject",
    "series",
    "image",
    "frame_index",
    "vertebra",
    "record_type",
    "x_px",
    "y_px",
    "angle_deg",
    "sign",
    "directed_angle_deg",
    "direction_x",
    "direction_y",
    "area_px2",
    "linear_size_px",
    "lambda",
    "scale_percent",
    "phi_deg",
    "area_ratio",
    "template_area_px2",
    "template_linear_size_px",
    "position_status",
    "direction_status",
    "missing_reason",
    "missing_note",
    "review_state",
    "frame_status",
    "edge_score",
    "source",
    "template_version",
    "template_source",
];

pub const BRANCH_FIELDS: [&str; 9] = [
    "series",
    "action",
    "phase",
    "start",
    "end",
    "frames",
    "alpha_start",
    "alpha_end",
    "status",
];

pub const BRANCH_U_FIELDS: [&str; 9] = [
    "series",
    "frame",
    "branch_action",
    "branch_phase",
    "branch_start",
    "branch_end",
    "alpha",
    "u",
    "status",
];

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    /// Python `ValueError` for invalid export scope (reversed range, empty
    /// argument, unknown/ambiguous frame, frame range without a series).
    #[error("{0}")]
    InvalidScope(String),
    /// Series not found. In Python `_scope_series` raises `ValueError` with
    /// the same message; exposed separately so callers may map it to 400/404.
    #[error("{0}")]
    NotFound(String),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("csv error: {0}")]
    Csv(String),
    #[error("json error: {0}")]
    Json(String),
    #[error("store error: {0}")]
    Store(String),
}

impl ExportError {
    pub fn is_invalid_scope(&self) -> bool {
        matches!(self, Self::InvalidScope(_))
    }

    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::NotFound(_))
    }

    /// True for the errors Python `export.py` represents as `ValueError`
    /// (all scope validation failures, including an unknown series).
    pub fn is_scope_error(&self) -> bool {
        matches!(self, Self::InvalidScope(_) | Self::NotFound(_))
    }

    pub fn is_io(&self) -> bool {
        matches!(self, Self::Io(_))
    }
}

impl From<StoreError> for ExportError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Io(err) => Self::Io(err),
            other => Self::Store(other.to_string()),
        }
    }
}

impl From<csv::Error> for ExportError {
    fn from(error: csv::Error) -> Self {
        match error.into_kind() {
            csv::ErrorKind::Io(err) => Self::Io(err),
            other => Self::Csv(format!("{other:?}")),
        }
    }
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn file_name_string(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn file_stem_string(path: &Path) -> String {
    path.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn subject_name(root: &Path) -> String {
    file_name_string(root)
}

fn py_repr(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('\'');
    out
}

/// Shortest f64 formatting matching Python's `str(float)` for finite values
/// (importantly `1.0` stays `"1.0"` instead of Rust's `"1"`).
fn python_float_str(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_string();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-inf".to_string()
        } else {
            "inf".to_string()
        };
    }
    let text = format!("{value}");
    if !text.contains('.') && !text.contains('e') && !text.contains('E') {
        format!("{text}.0")
    } else {
        text
    }
}

fn fmt_f64(value: f64, digits: usize) -> String {
    format!("{:.*}", digits, value)
}

fn opt_f64(value: Option<f64>, digits: usize) -> String {
    match value {
        Some(number) => fmt_f64(number, digits),
        None => String::new(),
    }
}

fn frame_index_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:^|_)f(\d+)$").expect("valid frame index regex"))
}

/// Mirrors Python `_frame_index(image, fallback)`.
pub fn frame_index(image: &Path, fallback: Option<usize>) -> String {
    let stem = file_stem_string(image);
    if let Some(captures) = frame_index_regex().captures(&stem) {
        if let Some(group) = captures.get(1) {
            return group.as_str().to_string();
        }
    }
    match fallback {
        Some(value) => value.to_string(),
        None => String::new(),
    }
}

// ---------------------------------------------------------------------------
// Scope resolution
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ScopedSeries {
    pub series: Series,
    pub images: Vec<PathBuf>,
    pub start_index: usize,
    pub end_index: usize,
}

/// Mirrors Python `_resolve_scope_frame(series, value)`.
pub fn resolve_scope_frame(series: &Series, value: &str) -> Result<usize, ExportError> {
    if value.is_empty() {
        return Err(ExportError::InvalidScope(
            "frame_start/frame_end must not be empty".to_string(),
        ));
    }
    for (index, image) in series.images.iter().enumerate() {
        if file_name_string(image) == value {
            return Ok(index);
        }
    }
    let raw_path = Path::new(value);
    let base = file_name_string(raw_path);
    if base != value {
        for (index, image) in series.images.iter().enumerate() {
            if file_name_string(image) == base {
                return Ok(index);
            }
        }
    }
    let stem = file_stem_string(raw_path);
    let matches: Vec<usize> = series
        .images
        .iter()
        .enumerate()
        .filter(|(_, image)| file_stem_string(image) == stem)
        .map(|(index, _)| index)
        .collect();
    if matches.len() == 1 {
        return Ok(matches[0]);
    }
    if matches.len() > 1 {
        return Err(ExportError::InvalidScope(format!(
            "ambiguous frame stem in series {}: {}",
            series.name,
            py_repr(value)
        )));
    }
    Err(ExportError::InvalidScope(format!(
        "frame not found in series {}: {value}",
        series.name
    )))
}

/// Mirrors Python `_scope_series`, returning the resolved series entries with
/// their scoped image slices and inclusive indices into `series.images`.
pub fn scope_series(
    root: &Path,
    series: Option<&str>,
    frame_start: Option<&str>,
    frame_end: Option<&str>,
) -> Result<Vec<ScopedSeries>, ExportError> {
    let entries = scan_subject(root);
    let Some(series_name) = series else {
        if frame_start.is_some() || frame_end.is_some() {
            return Err(ExportError::InvalidScope(
                "frame_start/frame_end require an explicit series".to_string(),
            ));
        }
        return Ok(entries
            .into_iter()
            .map(|entry| {
                let images = entry.images.clone();
                let end_index = images.len().saturating_sub(1);
                ScopedSeries {
                    series: entry,
                    images,
                    start_index: 0,
                    end_index,
                }
            })
            .collect());
    };

    let Some(entry) = entries.iter().find(|entry| entry.name == series_name) else {
        let available = entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let available = if available.is_empty() {
            "none".to_string()
        } else {
            available
        };
        return Err(ExportError::NotFound(format!(
            "series not found: {series_name}; available: {available}"
        )));
    };
    let entry = entry.clone();
    let images = entry.images.clone();
    let start_index = match frame_start {
        Some(value) => resolve_scope_frame(&entry, value)?,
        None => 0,
    };
    let end_index = match frame_end {
        Some(value) => resolve_scope_frame(&entry, value)?,
        None => images.len().saturating_sub(1),
    };
    if start_index > end_index {
        return Err(ExportError::InvalidScope(format!(
            "frame_start is after frame_end: {} > {}",
            py_repr(frame_start.unwrap_or("")),
            py_repr(frame_end.unwrap_or(""))
        )));
    }
    let scoped_images = if images.is_empty() {
        Vec::new()
    } else {
        images[start_index..=end_index].to_vec()
    };
    Ok(vec![ScopedSeries {
        series: entry,
        images: scoped_images,
        start_index,
        end_index,
    }])
}

fn filter_frame(frame: &FrameAnnotation, confirmed_only: bool) -> FrameAnnotation {
    if !confirmed_only {
        return frame.clone();
    }
    FrameAnnotation {
        image: frame.image.clone(),
        width: frame.width,
        height: frame.height,
        vertebrae: frame
            .vertebrae
            .iter()
            .filter(|(_, value)| value.review_state == "confirmed")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
        missing: frame
            .missing
            .iter()
            .filter(|(_, value)| value.review_state == "confirmed")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
        updated_at: frame.updated_at.clone(),
    }
}

struct AnnotatedFrame {
    series: Series,
    image: PathBuf,
    frame: FrameAnnotation,
    /// 1-based series frame index (`start_index + offset + 1`).
    index: usize,
}

fn annotated_frames(
    store: &SubjectStore,
    scoped: &[ScopedSeries],
    confirmed_only: bool,
) -> Vec<AnnotatedFrame> {
    let mut result = Vec::new();
    for scoped_entry in scoped {
        for (offset, image) in scoped_entry.images.iter().enumerate() {
            let frame = filter_frame(&store.load_frame(image, 0, 0), confirmed_only);
            if frame.vertebrae.is_empty() && frame.missing.is_empty() {
                continue;
            }
            result.push(AnnotatedFrame {
                series: scoped_entry.series.clone(),
                image: image.clone(),
                frame,
                index: scoped_entry.start_index + offset + 1,
            });
        }
    }
    result
}

// ---------------------------------------------------------------------------
// CSV rows
// ---------------------------------------------------------------------------

fn measurement_row(
    subject: &str,
    series: &str,
    image: &Path,
    frame: &FrameAnnotation,
    vertebra: &str,
    measurement: &Measurement,
    fallback_index: Option<usize>,
) -> Vec<String> {
    let transform = measurement.transform.as_ref();
    let direction_measured = measurement.direction_status == "measured";
    let lam = transform.map(|t| t.lam).unwrap_or(1.0);
    let mut template_area = measurement.template_area_px2;
    if template_area <= 0.0 {
        template_area = if lam != 0.0 {
            measurement.area_px2 / (lam * lam)
        } else {
            measurement.area_px2
        };
    }
    let template_linear = if measurement.template_linear_size_px != 0.0 {
        measurement.template_linear_size_px
    } else {
        template_area.max(0.0).sqrt()
    };
    let direction = measurement.direction_unit();
    let image_name = file_name_string(image);
    let row = vec![
        subject.to_string(),
        series.to_string(),
        image_name,
        frame_index(image, fallback_index),
        vertebra.to_string(),
        "measurement".to_string(),
        fmt_f64(measurement.centroid[0], 4),
        fmt_f64(measurement.centroid[1], 4),
        if direction_measured {
            fmt_f64(measurement.angle_deg, 6)
        } else {
            String::new()
        },
        if direction_measured {
            measurement.sign.to_string()
        } else {
            String::new()
        },
        if direction_measured {
            fmt_f64(measurement.directed_angle_deg(), 6)
        } else {
            String::new()
        },
        if direction_measured {
            fmt_f64(direction[0], 8)
        } else {
            String::new()
        },
        if direction_measured {
            fmt_f64(direction[1], 8)
        } else {
            String::new()
        },
        fmt_f64(measurement.area_px2, 4),
        fmt_f64(measurement.linear_size_px(), 4),
        fmt_f64(lam, 6),
        fmt_f64(lam * 100.0, 4),
        transform
            .map(|t| fmt_f64(t.phi_deg, 6))
            .unwrap_or_default(),
        fmt_f64(measurement.area_ratio(), 6),
        fmt_f64(template_area, 4),
        fmt_f64(template_linear, 4),
        measurement.position_status.clone(),
        measurement.direction_status.clone(),
        measurement.missing_reason.clone().unwrap_or_default(),
        measurement.missing_note.clone(),
        measurement.review_state.clone(),
        frame_status(frame).to_string(),
        opt_f64(measurement.edge_score, 6),
        measurement.source.clone(),
        measurement.template_version.to_string(),
        measurement.template_source.clone(),
    ];
    debug_assert_eq!(row.len(), CSV_FIELDS.len());
    row
}

fn missing_row(
    subject: &str,
    series: &str,
    image: &Path,
    frame: &FrameAnnotation,
    vertebra: &str,
    record: &MissingRecord,
    fallback_index: Option<usize>,
) -> Vec<String> {
    let image_name = file_name_string(image);
    let mut row = vec![
        subject.to_string(),
        series.to_string(),
        image_name,
        frame_index(image, fallback_index),
        vertebra.to_string(),
        "missing".to_string(),
    ];
    row.extend((0..15).map(|_| String::new()));
    row.extend([
        record.position.clone(),
        record.direction.clone(),
        record.reason.clone(),
        record.note.clone(),
        record.review_state.clone(),
        frame_status(frame).to_string(),
        String::new(),
        record.source.clone(),
        String::new(),
        String::new(),
    ]);
    debug_assert_eq!(row.len(), CSV_FIELDS.len());
    row
}

// ---------------------------------------------------------------------------
// CSV IO
// ---------------------------------------------------------------------------

const UTF8_BOM: &[u8; 3] = b"\xEF\xBB\xBF";

fn create_csv_writer(path: &Path) -> Result<csv::Writer<File>, ExportError> {
    let mut file = File::create(path)?;
    file.write_all(UTF8_BOM)?;
    Ok(csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_writer(file))
}

fn write_csv_rows(
    path: &Path,
    header: &[&str],
    rows: &[Vec<String>],
) -> Result<(), ExportError> {
    let mut writer = create_csv_writer(path)?;
    writer.write_record(header.iter().copied())?;
    for row in rows {
        writer.write_record(row.iter().map(|value| value.as_str()))?;
    }
    writer.flush()?;
    Ok(())
}

fn read_csv_rows(path: &Path) -> Result<(Vec<String>, Vec<Vec<String>>), ExportError> {
    let bytes = fs::read(path)?;
    let data = bytes.strip_prefix(UTF8_BOM).unwrap_or(&bytes);
    let mut reader = csv::ReaderBuilder::new().has_headers(true).from_reader(data);
    let headers: Vec<String> = reader
        .headers()?
        .iter()
        .map(|value| value.to_string())
        .collect();
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record?;
        rows.push(
            record
                .iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>(),
        );
    }
    Ok((headers, rows))
}

// ---------------------------------------------------------------------------
// export_csv
// ---------------------------------------------------------------------------

pub fn export_csv(
    root: &Path,
    out_dir: &Path,
    confirmed_only: bool,
    series: Option<&str>,
    frame_start: Option<&str>,
    frame_end: Option<&str>,
) -> Result<(PathBuf, usize), ExportError> {
    let scoped = scope_series(root, series, frame_start, frame_end)?;
    fs::create_dir_all(out_dir)?;
    let path = out_dir.join("annotations.csv");
    let subject = subject_name(root);
    let store = SubjectStore::new(root)?;
    let frames = annotated_frames(&store, &scoped, confirmed_only);
    let mut writer = create_csv_writer(&path)?;
    writer.write_record(CSV_FIELDS.iter().copied())?;
    let mut count = 0usize;
    for annotated in &frames {
        for vertebra in VERTEBRAE {
            if let Some(measurement) = annotated.frame.vertebrae.get(vertebra) {
                let row = measurement_row(
                    &subject,
                    &annotated.series.name,
                    &annotated.image,
                    &annotated.frame,
                    vertebra,
                    measurement,
                    Some(annotated.index),
                );
                writer.write_record(row.iter().map(|value| value.as_str()))?;
                count += 1;
                continue;
            }
            if let Some(record) = annotated.frame.missing.get(vertebra) {
                let row = missing_row(
                    &subject,
                    &annotated.series.name,
                    &annotated.image,
                    &annotated.frame,
                    vertebra,
                    record,
                    Some(annotated.index),
                );
                writer.write_record(row.iter().map(|value| value.as_str()))?;
                count += 1;
            }
        }
    }
    writer.flush()?;
    Ok((path, count))
}

// ---------------------------------------------------------------------------
// export_labelme
// ---------------------------------------------------------------------------

fn axis_points(measurement: &Measurement) -> Vec<[f64; 2]> {
    let length = (0.4 * measurement.area_px2.max(1.0).sqrt()).max(12.0);
    let center = measurement.centroid;
    let angle = geometry::directed_angle_deg(measurement.angle_deg, measurement.sign);
    let unit = geometry::unit_vector(angle);
    let half = length / 2.0;
    vec![
        [
            center[0] - unit[0] * half,
            center[1] - unit[1] * half,
        ],
        [
            center[0] + unit[0] * half,
            center[1] + unit[1] * half,
        ],
    ]
}

fn labelme_filename(series_entry: &Series, image: &Path) -> String {
    let stem = file_stem_string(image);
    let stem_key = stem.to_lowercase();
    let stem_count = series_entry
        .images
        .iter()
        .filter(|item| file_stem_string(item).to_lowercase() == stem_key)
        .count();
    if stem_count > 1 {
        format!("{}.json", file_name_string(image))
    } else {
        format!("{stem}.json")
    }
}

fn points_value(points: &[[f64; 2]]) -> Value {
    Value::Array(
        points
            .iter()
            .map(|point| {
                Value::Array(vec![json_f64(point[0]), json_f64(point[1])])
            })
            .collect(),
    )
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

fn build_shape(
    label: &str,
    points: &[[f64; 2]],
    group_id: usize,
    description: &str,
    shape_type: &str,
) -> Value {
    let mut map = Map::new();
    map.insert("label".to_string(), Value::String(label.to_string()));
    map.insert("points".to_string(), points_value(points));
    map.insert("group_id".to_string(), json_usize(group_id));
    map.insert(
        "description".to_string(),
        Value::String(description.to_string()),
    );
    map.insert(
        "shape_type".to_string(),
        Value::String(shape_type.to_string()),
    );
    map.insert("flags".to_string(), empty_object());
    map.insert("mask".to_string(), Value::Null);
    Value::Object(map)
}

pub fn export_labelme(
    root: &Path,
    out_dir: &Path,
    confirmed_only: bool,
    series: Option<&str>,
    frame_start: Option<&str>,
    frame_end: Option<&str>,
) -> Result<(PathBuf, usize), ExportError> {
    let scoped = scope_series(root, series, frame_start, frame_end)?;
    let labelme_dir = out_dir.join("labelme");
    fs::create_dir_all(&labelme_dir)?;
    let store = SubjectStore::new(root)?;
    let frames = annotated_frames(&store, &scoped, confirmed_only);
    let mut count = 0usize;
    for annotated in &frames {
        let series_dir =
            labelme_dir.join(SubjectStore::safe_component(&annotated.series.name));
        fs::create_dir_all(&series_dir)?;
        let mut shapes: Vec<Value> = Vec::new();
        let mut flags = Map::new();
        let mut missing = Map::new();
        let mut measurements_meta = Map::new();

        for (index, vertebra) in VERTEBRAE.iter().enumerate() {
            if let Some(measurement) = annotated.frame.vertebrae.get(*vertebra) {
                let lam = measurement
                    .transform
                    .as_ref()
                    .map(|transform| transform.lam);
                let mut meta = Map::new();
                meta.insert(
                    "centroid".to_string(),
                    Value::Array(vec![
                        json_f64(crate::json_util::round4(measurement.centroid[0])),
                        json_f64(crate::json_util::round4(measurement.centroid[1])),
                    ]),
                );
                meta.insert(
                    "angle_deg".to_string(),
                    json_f64(crate::json_util::round6(measurement.angle_deg)),
                );
                meta.insert("sign".to_string(), json_i64(measurement.sign as i64));
                meta.insert(
                    "directed_angle_deg".to_string(),
                    json_f64(crate::json_util::round6(measurement.directed_angle_deg())),
                );
                let direction = measurement.direction_unit();
                meta.insert(
                    "direction_unit".to_string(),
                    Value::Array(vec![
                        json_f64(crate::json_util::round8(direction[0])),
                        json_f64(crate::json_util::round8(direction[1])),
                    ]),
                );
                meta.insert(
                    "area_px2".to_string(),
                    json_f64(crate::json_util::round4(measurement.area_px2)),
                );
                meta.insert(
                    "linear_size_px".to_string(),
                    json_f64(crate::json_util::round4(measurement.linear_size_px())),
                );
                meta.insert(
                    "lambda".to_string(),
                    json_f64(crate::json_util::round6(lam.unwrap_or(1.0))),
                );
                meta.insert(
                    "scale_percent".to_string(),
                    json_f64(crate::json_util::round4(measurement.scale_percent())),
                );
                meta.insert(
                    "area_ratio".to_string(),
                    json_f64(crate::json_util::round6(measurement.area_ratio())),
                );
                meta.insert(
                    "position_status".to_string(),
                    Value::String(measurement.position_status.clone()),
                );
                meta.insert(
                    "direction_status".to_string(),
                    Value::String(measurement.direction_status.clone()),
                );
                meta.insert(
                    "review_state".to_string(),
                    Value::String(measurement.review_state.clone()),
                );
                meta.insert(
                    "template_source".to_string(),
                    Value::String(measurement.template_source.clone()),
                );
                meta.insert(
                    "edge_score".to_string(),
                    match measurement.edge_score {
                        Some(value) => json_f64(value),
                        None => Value::Null,
                    },
                );
                measurements_meta.insert(vertebra.to_string(), Value::Object(meta));

                let lambda_text = match lam {
                    Some(value) => python_float_str(value),
                    None => String::new(),
                };
                let description = format!(
                    "position={};direction={};angle_deg={};sign={};review={};lambda={}",
                    measurement.position_status,
                    measurement.direction_status,
                    fmt_f64(measurement.angle_deg, 4),
                    measurement.sign,
                    measurement.review_state,
                    lambda_text
                );
                let contour: Vec<[f64; 2]> = measurement.contour.clone();
                shapes.push(build_shape(
                    vertebra,
                    &contour,
                    index + 1,
                    &description,
                    "polygon",
                ));
                if measurement.direction_status == "measured" {
                    let axis = axis_points(measurement);
                    shapes.push(build_shape(
                        &format!("{vertebra}_axis"),
                        &axis,
                        index + 1,
                        &format!("sign={}", measurement.sign),
                        "linestrip",
                    ));
                }
                continue;
            }
            if let Some(record) = annotated.frame.missing.get(*vertebra) {
                flags.insert(format!("missing_{vertebra}"), Value::Bool(true));
                let mut missing_meta = Map::new();
                missing_meta.insert(
                    "position".to_string(),
                    Value::String(record.position.clone()),
                );
                missing_meta.insert(
                    "direction".to_string(),
                    Value::String(record.direction.clone()),
                );
                missing_meta.insert(
                    "reason".to_string(),
                    Value::String(record.reason.clone()),
                );
                missing_meta.insert("note".to_string(), Value::String(record.note.clone()));
                missing_meta.insert(
                    "review_state".to_string(),
                    Value::String(record.review_state.clone()),
                );
                missing_meta.insert(
                    "source".to_string(),
                    Value::String(record.source.clone()),
                );
                missing.insert(vertebra.to_string(), Value::Object(missing_meta));
            }
        }

        let mut lumbarlabel = Map::new();
        lumbarlabel.insert(
            "schema".to_string(),
            Value::String("lumbarlabel/labelme-export/1".to_string()),
        );
        lumbarlabel.insert(
            "spec_version".to_string(),
            Value::String(SPEC_VERSION.to_string()),
        );
        lumbarlabel.insert(
            "frame_status".to_string(),
            Value::String(frame_status(&annotated.frame).to_string()),
        );
        lumbarlabel.insert("missing".to_string(), Value::Object(missing));
        lumbarlabel.insert(
            "measurements".to_string(),
            Value::Object(measurements_meta),
        );

        let mut document = Map::new();
        document.insert("version".to_string(), Value::String("5.0.1".to_string()));
        document.insert("flags".to_string(), Value::Object(flags));
        document.insert("shapes".to_string(), Value::Array(shapes));
        document.insert(
            "imagePath".to_string(),
            Value::String(store.rel(&annotated.image)),
        );
        document.insert("imageData".to_string(), Value::Null);
        document.insert(
            "imageHeight".to_string(),
            json_i64(annotated.frame.height as i64),
        );
        document.insert(
            "imageWidth".to_string(),
            json_i64(annotated.frame.width as i64),
        );
        document.insert("lumbarlabel".to_string(), Value::Object(lumbarlabel));

        let text = to_pretty_json(&Value::Object(document)).map_err(ExportError::Json)?;
        let filename = labelme_filename(&annotated.series, &annotated.image);
        fs::write(series_dir.join(filename), text)?;
        count += 1;
    }
    Ok((labelme_dir, count))
}

// ---------------------------------------------------------------------------
// export_branch_csv
// ---------------------------------------------------------------------------

pub fn export_branch_csv(
    root: &Path,
    out_dir: &Path,
    confirmed_only: bool,
    series: Option<&str>,
    frame_start: Option<&str>,
    frame_end: Option<&str>,
) -> Result<(PathBuf, PathBuf, usize), ExportError> {
    let scoped = scope_series(root, series, frame_start, frame_end)?;
    fs::create_dir_all(out_dir)?;
    let store = SubjectStore::new(root)?;
    let metas = store.load_series_meta();
    let mut branch_rows: Vec<Vec<String>> = Vec::new();
    let mut u_rows: Vec<Vec<String>> = Vec::new();

    for scoped_entry in &scoped {
        let Some(meta) = metas.get(&scoped_entry.series.name) else {
            continue;
        };
        if meta.branches.is_empty() {
            continue;
        }
        let series_entry = &scoped_entry.series;
        let mut frames: HashMap<String, FrameAnnotation> = HashMap::new();
        let mut order: HashMap<String, usize> = HashMap::new();
        for (index, image) in series_entry.images.iter().enumerate() {
            let stem = file_stem_string(image);
            frames.insert(
                stem.clone(),
                filter_frame(&store.load_frame(image, 0, 0), confirmed_only),
            );
            order.insert(stem, index);
        }
        let scope_start = scoped_entry.start_index;
        let scope_end = scoped_entry.end_index;
        for branch in &meta.branches {
            let Some(start_raw) = order.get(&branch.start).copied() else {
                continue;
            };
            let Some(end_raw) = order.get(&branch.end).copied() else {
                continue;
            };
            let (low, high) = if start_raw <= end_raw {
                (start_raw, end_raw)
            } else {
                (end_raw, start_raw)
            };
            if low < scope_start || high > scope_end {
                continue;
            }
            let (start_index, end_index) = if end_raw < start_raw {
                (end_raw, start_raw)
            } else {
                (start_raw, end_raw)
            };
            let start_frame = frames.get(&branch.start);
            let end_frame = frames.get(&branch.end);
            let alpha_start = start_frame.and_then(alpha_for_frame);
            let alpha_end = end_frame.and_then(alpha_for_frame);
            let valid = alpha_start.is_some() && alpha_end.is_some();
            let branch_status = if !valid {
                "missing_L1_S1_direction"
            } else if (alpha_end.unwrap() - alpha_start.unwrap()).abs() < 1e-9 {
                "unavailable"
            } else {
                "ok"
            };
            branch_rows.push(vec![
                series_entry.name.clone(),
                branch.action.clone(),
                branch.phase.clone(),
                branch.start.clone(),
                branch.end.clone(),
                (end_index - start_index + 1).to_string(),
                opt_f64(alpha_start, 6),
                opt_f64(alpha_end, 6),
                branch_status.to_string(),
            ]);
            for image in &series_entry.images[start_index..=end_index] {
                let stem = file_stem_string(image);
                let frame = frames.get(&stem).expect("frame loaded for series image");
                let alpha = alpha_for_frame(frame);
                let u = branch_u(alpha, alpha_start, alpha_end);
                u_rows.push(vec![
                    series_entry.name.clone(),
                    stem,
                    branch.action.clone(),
                    branch.phase.clone(),
                    branch.start.clone(),
                    branch.end.clone(),
                    opt_f64(alpha, 6),
                    opt_f64(u, 6),
                    if u.is_some() {
                        "ok".to_string()
                    } else {
                        "unavailable".to_string()
                    },
                ]);
            }
        }
    }

    let branch_path = out_dir.join("branches.csv");
    let u_path = out_dir.join("branch_u.csv");
    write_csv_rows(&branch_path, &BRANCH_FIELDS, &branch_rows)?;
    write_csv_rows(&u_path, &BRANCH_U_FIELDS, &u_rows)?;
    Ok((branch_path, u_path, branch_rows.len()))
}

// ---------------------------------------------------------------------------
// Summary stats
// ---------------------------------------------------------------------------

fn map_from_counts(counts: &BTreeMap<String, usize>) -> Value {
    let mut map = Map::new();
    for (key, value) in counts {
        map.insert(key.clone(), json_usize(*value));
    }
    Value::Object(map)
}

fn count_map(keys: &[&str]) -> BTreeMap<String, usize> {
    let mut map = BTreeMap::new();
    for key in keys {
        map.insert((*key).to_string(), 0);
    }
    map
}

/// Mirrors Python `export._export_summary_stats`, including reading the
/// written branch CSV files back to build the branch counters.
pub fn export_summary_stats(
    root: &Path,
    confirmed_only: bool,
    branch_path: &Path,
    branch_u_path: &Path,
    series: Option<&str>,
    frame_start: Option<&str>,
    frame_end: Option<&str>,
) -> Result<Value, ExportError> {
    let scoped = scope_series(root, series, frame_start, frame_end)?;
    let store = SubjectStore::new(root)?;
    let mut frame_counts = count_map(&[
        "total",
        "annotated",
        "confirmed",
        "partial",
        "draft",
        "none",
    ]);
    let mut measurement_counts = count_map(&["total", "confirmed", "draft", "ai_drafts"]);
    let mut missing_counts = count_map(&["total", "confirmed", "draft", "ai_drafts"]);

    for scoped_entry in &scoped {
        for image in &scoped_entry.images {
            *frame_counts.get_mut("total").unwrap() += 1;
            let frame = filter_frame(&store.load_frame(image, 0, 0), confirmed_only);
            if frame.vertebrae.is_empty() && frame.missing.is_empty() {
                *frame_counts.get_mut("none").unwrap() += 1;
                continue;
            }
            *frame_counts.get_mut("annotated").unwrap() += 1;
            let status = frame_status(&frame);
            if let Some(count) = frame_counts.get_mut(status) {
                *count += 1;
            }
            for measurement in frame.vertebrae.values() {
                *measurement_counts.get_mut("total").unwrap() += 1;
                if measurement.review_state == "draft" {
                    *measurement_counts.get_mut("draft").unwrap() += 1;
                    if measurement
                        .source
                        .to_lowercase()
                        .starts_with("llm")
                    {
                        *measurement_counts.get_mut("ai_drafts").unwrap() += 1;
                    }
                } else {
                    *measurement_counts.get_mut("confirmed").unwrap() += 1;
                }
            }
            for record in frame.missing.values() {
                *missing_counts.get_mut("total").unwrap() += 1;
                if record.review_state == "draft" {
                    *missing_counts.get_mut("draft").unwrap() += 1;
                    if record.source.to_lowercase().starts_with("llm") {
                        *missing_counts.get_mut("ai_drafts").unwrap() += 1;
                    }
                } else {
                    *missing_counts.get_mut("confirmed").unwrap() += 1;
                }
            }
        }
    }

    let mut branch_counts: BTreeMap<String, usize> = BTreeMap::new();
    branch_counts.insert("total".to_string(), 0);
    let (headers, rows) = read_csv_rows(branch_path)?;
    let status_index = headers.iter().position(|header| header == "status");
    for row in &rows {
        *branch_counts.get_mut("total").unwrap() += 1;
        let status = status_index
            .and_then(|index| row.get(index))
            .map(|value| value.as_str())
            .filter(|value| !value.is_empty())
            .unwrap_or("unknown");
        *branch_counts.entry(status.to_string()).or_insert(0) += 1;
    }
    let (_, u_rows) = read_csv_rows(branch_u_path)?;
    let u_row_count = u_rows.len();
    branch_counts.insert("u_rows".to_string(), u_row_count);

    let drafts_total = measurement_counts["draft"] + missing_counts["draft"];
    let ai_drafts_total =
        measurement_counts["ai_drafts"] + missing_counts["ai_drafts"];
    let mut summary = Map::new();
    summary.insert(
        "subject".to_string(),
        Value::String(subject_name(root)),
    );
    summary.insert(
        "confirmed_only".to_string(),
        Value::Bool(confirmed_only),
    );
    summary.insert("frames".to_string(), map_from_counts(&frame_counts));
    summary.insert(
        "measurements".to_string(),
        map_from_counts(&measurement_counts),
    );
    summary.insert("missing".to_string(), map_from_counts(&missing_counts));
    summary.insert("branches".to_string(), map_from_counts(&branch_counts));
    summary.insert("drafts_total".to_string(), json_usize(drafts_total));
    summary.insert(
        "ai_drafts_total".to_string(),
        json_usize(ai_drafts_total),
    );
    Ok(Value::Object(summary))
}

/// Mirrors API `handlers_review._export_summary_for_root`: all primary frame
/// records regardless of review state, with frame draft/AI counters and no
/// `confirmed_only` field.
pub fn export_summary_for_root(
    root: &Path,
    series: Option<&str>,
    frame_start: Option<&str>,
    frame_end: Option<&str>,
) -> Result<Value, ExportError> {
    let scoped = scope_series(root, series, frame_start, frame_end)?;
    let store = SubjectStore::new(root)?;
    let mut frame_counts = count_map(&[
        "total",
        "confirmed",
        "partial",
        "draft",
        "none",
        "with_drafts",
        "with_ai_drafts",
    ]);
    let mut measurement_counts = count_map(&["total", "confirmed", "draft", "ai_drafts"]);
    let mut missing_counts = count_map(&["total", "confirmed", "draft", "ai_drafts"]);

    for scoped_entry in &scoped {
        for image in &scoped_entry.images {
            *frame_counts.get_mut("total").unwrap() += 1;
            if !store.is_annotated(image) {
                *frame_counts.get_mut("none").unwrap() += 1;
                continue;
            }
            let frame = store.load_frame(image, 0, 0);
            let status = frame_status(&frame);
            if let Some(count) = frame_counts.get_mut(status) {
                *count += 1;
            }
            let mut has_draft = false;
            let mut has_ai_draft = false;
            for measurement in frame.vertebrae.values() {
                *measurement_counts.get_mut("total").unwrap() += 1;
                let is_ai = measurement.source.to_lowercase().starts_with("llm");
                if measurement.review_state == "draft" {
                    *measurement_counts.get_mut("draft").unwrap() += 1;
                    has_draft = true;
                    if is_ai {
                        *measurement_counts.get_mut("ai_drafts").unwrap() += 1;
                        has_ai_draft = true;
                    }
                } else {
                    *measurement_counts.get_mut("confirmed").unwrap() += 1;
                }
            }
            for record in frame.missing.values() {
                *missing_counts.get_mut("total").unwrap() += 1;
                let is_ai = record.source.to_lowercase().starts_with("llm");
                if record.review_state == "draft" {
                    *missing_counts.get_mut("draft").unwrap() += 1;
                    has_draft = true;
                    if is_ai {
                        *missing_counts.get_mut("ai_drafts").unwrap() += 1;
                        has_ai_draft = true;
                    }
                } else {
                    *missing_counts.get_mut("confirmed").unwrap() += 1;
                }
            }
            if has_draft {
                *frame_counts.get_mut("with_drafts").unwrap() += 1;
            }
            if has_ai_draft {
                *frame_counts.get_mut("with_ai_drafts").unwrap() += 1;
            }
        }
    }

    let drafts_total = measurement_counts["draft"] + missing_counts["draft"];
    let ai_drafts_total =
        measurement_counts["ai_drafts"] + missing_counts["ai_drafts"];
    let mut summary = Map::new();
    summary.insert(
        "subject".to_string(),
        Value::String(subject_name(root)),
    );
    summary.insert("frames".to_string(), map_from_counts(&frame_counts));
    summary.insert(
        "measurements".to_string(),
        map_from_counts(&measurement_counts),
    );
    summary.insert("missing".to_string(), map_from_counts(&missing_counts));
    summary.insert("drafts_total".to_string(), json_usize(drafts_total));
    summary.insert(
        "ai_drafts_total".to_string(),
        json_usize(ai_drafts_total),
    );
    Ok(Value::Object(summary))
}

// ---------------------------------------------------------------------------
// export_all
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ExportAllResult {
    pub csv: PathBuf,
    pub csv_rows: usize,
    pub labelme_dir: PathBuf,
    pub labelme_images: usize,
    pub branches: PathBuf,
    pub branch_u: PathBuf,
    pub branch_rows: usize,
    pub summary: PathBuf,
    pub summary_data: Value,
}

impl ExportAllResult {
    /// Python `export_all` dict shape (paths rendered as strings).
    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert(
            "csv".to_string(),
            Value::String(self.csv.to_string_lossy().into_owned()),
        );
        map.insert("csv_rows".to_string(), json_usize(self.csv_rows));
        map.insert(
            "labelme_dir".to_string(),
            Value::String(self.labelme_dir.to_string_lossy().into_owned()),
        );
        map.insert(
            "labelme_images".to_string(),
            json_usize(self.labelme_images),
        );
        map.insert(
            "branches".to_string(),
            Value::String(self.branches.to_string_lossy().into_owned()),
        );
        map.insert(
            "branch_u".to_string(),
            Value::String(self.branch_u.to_string_lossy().into_owned()),
        );
        map.insert(
            "branch_rows".to_string(),
            json_usize(self.branch_rows),
        );
        map.insert(
            "summary".to_string(),
            Value::String(self.summary.to_string_lossy().into_owned()),
        );
        map.insert("summary_data".to_string(), self.summary_data.clone());
        Value::Object(map)
    }
}

pub fn export_all(
    root: &Path,
    out_dir: &Path,
    confirmed_only: bool,
    series: Option<&str>,
    frame_start: Option<&str>,
    frame_end: Option<&str>,
) -> Result<ExportAllResult, ExportError> {
    let _ = scope_series(root, series, frame_start, frame_end)?;
    let (csv_path, csv_rows) = export_csv(
        root,
        out_dir,
        confirmed_only,
        series,
        frame_start,
        frame_end,
    )?;
    let (labelme_dir, labelme_images) = export_labelme(
        root,
        out_dir,
        confirmed_only,
        series,
        frame_start,
        frame_end,
    )?;
    let (branch_path, u_path, branch_rows) = export_branch_csv(
        root,
        out_dir,
        confirmed_only,
        series,
        frame_start,
        frame_end,
    )?;
    let summary = export_summary_stats(
        root,
        confirmed_only,
        &branch_path,
        &u_path,
        series,
        frame_start,
        frame_end,
    )?;
    let summary_path = out_dir.join("summary.json");
    let summary_text =
        to_pretty_json(&summary).map_err(ExportError::Json)?;
    fs::write(&summary_path, summary_text)?;
    Ok(ExportAllResult {
        csv: csv_path,
        csv_rows,
        labelme_dir,
        labelme_images,
        branches: branch_path,
        branch_u: u_path,
        branch_rows,
        summary: summary_path,
        summary_data: summary,
    })
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Measurement, MissingRecord};
    use crate::series::Branch;
    use crate::session::Session;
    use tempfile::tempdir;

    const CONTOUR: [[f64; 2]; 4] = [
        [0.0, 0.0],
        [20.0, 0.0],
        [20.0, 10.0],
        [0.0, 10.0],
    ];

    fn measurement(
        vertebra: &str,
        angle: f64,
        review: &str,
        source: &str,
    ) -> Measurement {
        let mut item = Measurement::new(
            vertebra,
            CONTOUR.to_vec(),
            [10.0, 5.0],
            angle,
            1,
            200.0,
        );
        item.review_state = review.to_string();
        item.source = source.to_string();
        item
    }

    fn missing(vertebra: &str, reason: &str, review: &str) -> MissingRecord {
        let mut record = MissingRecord::new(vertebra);
        record.reason = reason.to_string();
        record.review_state = review.to_string();
        record
    }

    fn annotate(
        session: &mut Session,
        image: &Path,
        measurements: &[Measurement],
        records: &[MissingRecord],
    ) {
        session.open_image(image, 160, 120);
        for item in measurements {
            session.add_measurement(item.clone()).unwrap();
        }
        for record in records {
            session.mark_missing(record.clone()).unwrap();
        }
    }

    fn read_csv(path: &Path) -> (Vec<String>, Vec<HashMap<String, String>>) {
        let bytes = fs::read(path).unwrap();
        assert_eq!(&bytes[..3], UTF8_BOM);
        let data = &bytes[3..];
        let mut reader = csv::Reader::from_reader(data);
        let headers: Vec<String> = reader
            .headers()
            .unwrap()
            .iter()
            .map(|value| value.to_string())
            .collect();
        let rows = reader
            .records()
            .map(|record| {
                let record = record.unwrap();
                headers
                    .iter()
                    .enumerate()
                    .map(|(index, header)| {
                        (
                            header.clone(),
                            record.get(index).unwrap_or("").to_string(),
                        )
                    })
                    .collect::<HashMap<String, String>>()
            })
            .collect();
        (headers, rows)
    }

    fn build_confirmed_fixture(tmp: &Path) -> PathBuf {
        let root = tmp.join("0001");
        let high = root.join("high_dose");
        let low = root.join("low_dose");
        fs::create_dir_all(&high).unwrap();
        fs::create_dir_all(&low).unwrap();
        fs::write(high.join("R01.jpg"), b"x").unwrap();
        for index in 1..=4 {
            fs::write(low.join(format!("f{index:04}.jpg")), b"x").unwrap();
        }
        let mut session = Session::new(&root).unwrap();
        annotate(
            &mut session,
            &low.join("f0001.jpg"),
            &[
                measurement("L1", 10.0, "confirmed", "template"),
                measurement("S1", 0.0, "confirmed", "template"),
                measurement("L3", 5.0, "draft", "template"),
            ],
            &[
                missing("L4", "occluded", "confirmed"),
                missing("L5", "out_of_view", "draft"),
            ],
        );
        annotate(
            &mut session,
            &low.join("f0002.jpg"),
            &[
                measurement("L1", 20.0, "confirmed", "template"),
                measurement("S1", 0.0, "confirmed", "template"),
            ],
            &[],
        );
        annotate(
            &mut session,
            &low.join("f0003.jpg"),
            &[
                measurement("L1", 70.0, "draft", "template"),
                measurement("S1", 0.0, "confirmed", "template"),
            ],
            &[],
        );
        annotate(
            &mut session,
            &low.join("f0004.jpg"),
            &[measurement("L2", 15.0, "draft", "template")],
            &[missing("L5", "occluded", "draft")],
        );
        let mut meta = session.series_meta_for("low_dose").clone();
        meta.branches.push(Branch::new(
            "flexion",
            "outbound",
            "f0001",
            "f0003",
        ));
        meta.branches.push(Branch::new(
            "extension",
            "outbound",
            "f0001",
            "f0002",
        ));
        session.save_series_meta(&meta).unwrap();
        root
    }

    fn build_scope_fixture(tmp: &Path) -> PathBuf {
        let root = tmp.join("0001");
        let high = root.join("high_dose");
        let low = root.join("low_dose");
        fs::create_dir_all(&high).unwrap();
        fs::create_dir_all(&low).unwrap();
        for name in ["R01.jpg", "R02.jpg"] {
            fs::write(high.join(name), b"x").unwrap();
        }
        for index in 1..=5 {
            fs::write(low.join(format!("f{index:04}.jpg")), b"x").unwrap();
        }
        let mut session = Session::new(&root).unwrap();
        annotate(
            &mut session,
            &high.join("R01.jpg"),
            &[measurement("L1", 10.0, "confirmed", "template")],
            &[],
        );
        for index in 1..=5 {
            let image = low.join(format!("f{index:04}.jpg"));
            annotate(
                &mut session,
                &image,
                &[
                    measurement("L1", index as f64 * 10.0, "confirmed", "template"),
                    measurement("S1", 0.0, "confirmed", "template"),
                ],
                &[],
            );
        }
        let mut meta = session.series_meta_for("low_dose").clone();
        meta.branches.push(Branch::new(
            "flexion",
            "outbound",
            "f0001",
            "f0005",
        ));
        meta.branches.push(Branch::new(
            "extension",
            "outbound",
            "f0002",
            "f0003",
        ));
        session.save_series_meta(&meta).unwrap();
        root
    }

    #[test]
    fn frame_index_supports_new_old_and_fallback() {
        assert_eq!(frame_index(Path::new("f0001.jpg"), None), "0001");
        assert_eq!(frame_index(Path::new("D01_f0015.jpg"), None), "0015");
        assert_eq!(frame_index(Path::new("R01.jpg"), None), "");
        assert_eq!(frame_index(Path::new("R01.jpg"), Some(1)), "1");
    }

    #[test]
    fn export_csv_default_and_confirmed_only() {
        let tmp = tempdir().unwrap();
        let root = build_confirmed_fixture(tmp.path());
        let out = tmp.path().join("out");

        let (path, count) =
            export_csv(&root, &out, false, None, None, None).unwrap();
        assert_eq!(count, 11);
        let bytes = fs::read(&path).unwrap();
        assert!(bytes.windows(2).any(|pair| pair == b"\r\n"));
        let (headers, rows) = read_csv(&path);
        assert_eq!(headers, CSV_FIELDS.to_vec());
        assert_eq!(rows.len(), 11);
        assert!(rows.iter().any(|row| row["review_state"] == "draft"));
        assert!(rows.iter().any(|row| {
            row["image"] == "f0004.jpg"
                && row["vertebra"] == "L2"
                && row["review_state"] == "draft"
        }));
        let l3 = rows
            .iter()
            .find(|row| row["image"] == "f0001.jpg" && row["vertebra"] == "L3")
            .unwrap();
        assert_eq!(l3["record_type"], "measurement");
        assert_eq!(l3["angle_deg"], "5.000000");
        assert_eq!(l3["frame_status"], "draft");
        let l4 = rows
            .iter()
            .find(|row| row["image"] == "f0001.jpg" && row["vertebra"] == "L4")
            .unwrap();
        assert_eq!(l4["record_type"], "missing");
        assert_eq!(l4["missing_reason"], "occluded");
        assert_eq!(l4["x_px"], "");
        let r1 = rows.iter().find(|row| row["image"] == "f0001.jpg" && row["vertebra"] == "L1").unwrap();
        assert_eq!(r1["frame_index"], "0001");
        assert_eq!(r1["sign"], "1");
        assert_eq!(r1["direction_x"], "0.98480775");
        assert_eq!(r1["direction_y"], "0.17364818");

        let (confirmed_path, confirmed_count) =
            export_csv(&root, &tmp.path().join("confirmed"), true, None, None, None)
                .unwrap();
        let (_, confirmed_rows) = read_csv(&confirmed_path);
        assert_eq!(confirmed_count, 6);
        assert_eq!(confirmed_rows.len(), 6);
        assert!(confirmed_rows
            .iter()
            .all(|row| row["review_state"] == "confirmed"));
        assert!(confirmed_rows.iter().all(|row| row["image"] != "f0004.jpg"));
        assert!(confirmed_rows.iter().all(|row| row["vertebra"] != "L3"));
        assert!(confirmed_rows.iter().all(|row| row["vertebra"] != "L5"));
        assert!(confirmed_rows.iter().any(|row| {
            row["image"] == "f0001.jpg"
                && row["vertebra"] == "L4"
                && row["record_type"] == "missing"
        }));
        let l1_images: Vec<_> = confirmed_rows
            .iter()
            .filter(|row| row["vertebra"] == "L1")
            .map(|row| row["image"].as_str())
            .collect();
        assert_eq!(l1_images, vec!["f0001.jpg", "f0002.jpg"]);
    }

    #[test]
    fn export_csv_measurement_direction_missing_and_fallback_index() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("D01");
        let series = root.join("low_dose");
        fs::create_dir_all(&series).unwrap();
        let image = series.join("R01.jpg");
        fs::write(&image, b"x").unwrap();
        let mut session = Session::new(&root).unwrap();
        let mut item = measurement("L3", -12.5, "confirmed", "template");
        item.direction_status = "missing".to_string();
        item.missing_reason = Some("endplate_not_visible".to_string());
        item.missing_note = "终板被遮挡".to_string();
        annotate(
            &mut session,
            &image,
            &[item],
            &[missing("L4", "occluded", "confirmed")],
        );
        let (path, count) =
            export_csv(&root, &tmp.path().join("out"), false, None, None, None)
                .unwrap();
        assert_eq!(count, 2);
        let (_, rows) = read_csv(&path);
        let l3 = rows.iter().find(|row| row["vertebra"] == "L3").unwrap();
        assert_eq!(l3["record_type"], "measurement");
        assert_eq!(l3["angle_deg"], "");
        assert_eq!(l3["position_status"], "measured");
        assert_eq!(l3["direction_status"], "missing");
        assert_eq!(l3["missing_reason"], "endplate_not_visible");
        assert_eq!(l3["missing_note"], "终板被遮挡");
        assert_eq!(l3["review_state"], "confirmed");
        assert_eq!(l3["frame_status"], "partial");
        assert_ne!(l3["linear_size_px"], "");
        assert_eq!(l3["direction_x"], "");
        assert_ne!(l3["area_ratio"], "");
        assert_eq!(l3["frame_index"], "1");
        let l4 = rows.iter().find(|row| row["vertebra"] == "L4").unwrap();
        assert_eq!(l4["record_type"], "missing");
        assert_eq!(l4["missing_reason"], "occluded");
        assert_eq!(l4["x_px"], "");
    }

    #[test]
    fn export_labelme_structure_confirmed_and_collision() {
        let tmp = tempdir().unwrap();
        let root = build_confirmed_fixture(tmp.path());
        let (default_dir, default_images) =
            export_labelme(&root, &tmp.path().join("default"), false, None, None, None)
                .unwrap();
        assert_eq!(default_images, 4);
        assert!(default_dir.join("low_dose").join("f0004.json").exists());
        let f1: Value = serde_json::from_str(
            &fs::read_to_string(default_dir.join("low_dose").join("f0001.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(f1["version"], "5.0.1");
        assert_eq!(f1["imagePath"], "low_dose/f0001.jpg");
        assert_eq!(f1["imageWidth"], 160);
        assert_eq!(f1["imageHeight"], 120);
        assert_eq!(f1["flags"]["missing_L5"], true);
        assert_eq!(f1["lumbarlabel"]["schema"], "lumbarlabel/labelme-export/1");
        assert_eq!(f1["lumbarlabel"]["spec_version"], "measure-v3");
        assert_eq!(f1["lumbarlabel"]["missing"]["L5"]["reason"], "out_of_view");
        assert!(f1["lumbarlabel"]["measurements"]["L3"].is_object());

        let (confirmed_dir, confirmed_images) = export_labelme(
            &root,
            &tmp.path().join("confirmed"),
            true,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(confirmed_images, 3);
        assert!(!confirmed_dir.join("low_dose").join("f0004.json").exists());
        let f1: Value = serde_json::from_str(
            &fs::read_to_string(confirmed_dir.join("low_dose").join("f0001.json")).unwrap(),
        )
        .unwrap();
        let labels: Vec<String> = f1["shapes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|shape| shape["label"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(labels, vec!["L1", "L1_axis", "S1", "S1_axis"]);
        assert_eq!(f1["flags"], serde_json::json!({"missing_L4": true}));
        assert_eq!(
            f1["lumbarlabel"]["missing"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            vec!["L4"]
        );
        assert_eq!(
            f1["lumbarlabel"]["measurements"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            vec!["L1", "S1"]
        );
        let axis = &f1["shapes"][1];
        assert_eq!(axis["shape_type"], "linestrip");
        assert_eq!(axis["group_id"], 1);
        assert_eq!(axis["description"], "sign=1");
        assert_eq!(axis["points"][0].as_array().unwrap().len(), 2);
        let polygon = &f1["shapes"][0];
        assert_eq!(polygon["shape_type"], "polygon");
        assert_eq!(polygon["mask"], Value::Null);
        assert_eq!(polygon["description"].as_str().unwrap().contains("review=confirmed"), true);
        assert_eq!(
            f1["lumbarlabel"]["measurements"]["L1"]["lambda"],
            serde_json::json!(1.0)
        );
        assert_eq!(
            f1["lumbarlabel"]["measurements"]["L1"]["direction_unit"],
            serde_json::json!([0.98480775, 0.17364818])
        );

        let f3: Value = serde_json::from_str(
            &fs::read_to_string(confirmed_dir.join("low_dose").join("f0003.json")).unwrap(),
        )
        .unwrap();
        let f3_labels: Vec<String> = f3["shapes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|shape| shape["label"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(f3_labels, vec!["S1", "S1_axis"]);

        // Duplicate stems within a series fall back to <filename>.json.
        let collision_root = tmp.path().join("collision").join("0001");
        let collision_series = collision_root.join("low_dose");
        fs::create_dir_all(&collision_series).unwrap();
        fs::write(collision_series.join("f0001.jpg"), b"x").unwrap();
        fs::write(collision_series.join("f0001.png"), b"x").unwrap();
        let mut session = Session::new(&collision_root).unwrap();
        annotate(
            &mut session,
            &collision_series.join("f0001.jpg"),
            &[measurement("L1", 10.0, "confirmed", "template")],
            &[],
        );
        annotate(
            &mut session,
            &collision_series.join("f0001.png"),
            &[measurement("L1", 20.0, "confirmed", "template")],
            &[],
        );
        let (collision_dir, collision_count) = export_labelme(
            &collision_root,
            &tmp.path().join("collision_out"),
            false,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(collision_count, 2);
        let mut files: Vec<String> = fs::read_dir(collision_dir.join("low_dose"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        assert_eq!(files, vec!["f0001.jpg.json", "f0001.png.json"]);
    }

    #[test]
    fn export_labelme_preserves_chinese_series_directory() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("0001");
        let series = root.join("低剂量X线序列");
        fs::create_dir_all(&series).unwrap();
        let image = series.join("f0001.jpg");
        fs::write(&image, b"x").unwrap();
        let mut session = Session::new(&root).unwrap();
        annotate(
            &mut session,
            &image,
            &[measurement("L2", 30.0, "confirmed", "template")],
            &[],
        );
        let (dir, count) =
            export_labelme(&root, &tmp.path().join("out"), false, None, None, None)
                .unwrap();
        assert_eq!(count, 1);
        let doc: Value = serde_json::from_str(
            &fs::read_to_string(dir.join("低剂量X线序列").join("f0001.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(doc["imagePath"], "低剂量X线序列/f0001.jpg");
    }

    #[test]
    fn export_branch_csv_default_confirmed_scope_and_degenerate() {
        let tmp = tempdir().unwrap();
        let root = build_confirmed_fixture(tmp.path());
        let (branch_path, u_path, count) = export_branch_csv(
            &root,
            &tmp.path().join("default_branches"),
            false,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(count, 2);
        let (headers, branches) = read_csv(&branch_path);
        assert_eq!(headers, BRANCH_FIELDS.to_vec());
        let flexion = branches
            .iter()
            .find(|row| row["action"] == "flexion")
            .unwrap();
        assert_eq!(flexion["alpha_start"], "10.000000");
        assert_eq!(flexion["alpha_end"], "70.000000");
        assert_eq!(flexion["status"], "ok");
        assert_eq!(flexion["frames"], "3");
        let extension = branches
            .iter()
            .find(|row| row["action"] == "extension")
            .unwrap();
        assert_eq!(extension["alpha_end"], "20.000000");
        let (_, u_rows) = read_csv(&u_path);
        let flexion_u: Vec<&str> = u_rows
            .iter()
            .filter(|row| row["branch_action"] == "flexion")
            .map(|row| row["u"].as_str())
            .collect();
        assert_eq!(
            flexion_u,
            vec!["0.000000", "0.166667", "1.000000"]
        );
        let extension_u: Vec<&str> = u_rows
            .iter()
            .filter(|row| row["branch_action"] == "extension")
            .map(|row| row["u"].as_str())
            .collect();
        assert_eq!(extension_u, vec!["0.000000", "1.000000"]);

        let (confirmed_branch, confirmed_u, confirmed_count) = export_branch_csv(
            &root,
            &tmp.path().join("confirmed_branches"),
            true,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(confirmed_count, 2);
        let (_, branches) = read_csv(&confirmed_branch);
        let flexion = branches
            .iter()
            .find(|row| row["action"] == "flexion")
            .unwrap();
        assert_eq!(flexion["alpha_start"], "10.000000");
        assert_eq!(flexion["alpha_end"], "");
        assert_eq!(flexion["status"], "missing_L1_S1_direction");
        assert_eq!(flexion["frames"], "3");
        let extension = branches
            .iter()
            .find(|row| row["action"] == "extension")
            .unwrap();
        assert_eq!(extension["status"], "ok");
        let (_, u_rows) = read_csv(&confirmed_u);
        let flexion_rows: Vec<&HashMap<String, String>> = u_rows
            .iter()
            .filter(|row| row["branch_action"] == "flexion")
            .collect();
        let alphas: Vec<&str> = flexion_rows
            .iter()
            .map(|row| row["alpha"].as_str())
            .collect();
        assert_eq!(alphas, vec!["10.000000", "20.000000", ""]);
        assert!(flexion_rows
            .iter()
            .all(|row| row["u"].is_empty() && row["status"] == "unavailable"));

        // Degenerate alpha span -> unavailable branch status and empty u.
        let deg_root = tmp.path().join("degenerate").join("0001");
        let deg_series = deg_root.join("low_dose");
        fs::create_dir_all(&deg_series).unwrap();
        for index in 1..=3 {
            fs::write(deg_series.join(format!("f{index:04}.jpg")), b"x").unwrap();
        }
        let mut session = Session::new(&deg_root).unwrap();
        for index in 1..=3 {
            let image = deg_series.join(format!("f{index:04}.jpg"));
            annotate(
                &mut session,
                &image,
                &[
                    measurement("L1", 10.0, "confirmed", "template"),
                    measurement("S1", 0.0, "confirmed", "template"),
                ],
                &[],
            );
        }
        let mut meta = session.series_meta_for("low_dose").clone();
        meta.branches.push(Branch::new(
            "flexion",
            "outbound",
            "f0001",
            "f0003",
        ));
        session.save_series_meta(&meta).unwrap();
        let (deg_branch, deg_u, deg_count) = export_branch_csv(
            &deg_root,
            &tmp.path().join("degenerate_out"),
            false,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(deg_count, 1);
        let (_, deg_branches) = read_csv(&deg_branch);
        assert_eq!(deg_branches[0]["status"], "unavailable");
        let (_, deg_u_rows) = read_csv(&deg_u);
        assert_eq!(deg_u_rows.len(), 3);
        assert!(deg_u_rows
            .iter()
            .all(|row| row["u"].is_empty() && row["status"] == "unavailable"));

        // Scope fixture: branch range filtering and empty branch series output.
        let scope_root = build_scope_fixture(tmp.path());
        let (high_path, high_u_path, high_count) = export_branch_csv(
            &scope_root,
            &tmp.path().join("high_branches"),
            false,
            Some("high_dose"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(high_count, 0);
        let (high_headers, high_rows) = read_csv(&high_path);
        assert_eq!(high_headers, BRANCH_FIELDS.to_vec());
        assert!(high_rows.is_empty());
        let (_, high_u_rows) = read_csv(&high_u_path);
        assert!(high_u_rows.is_empty());

        let (scoped_path, scoped_u_path, scoped_count) = export_branch_csv(
            &scope_root,
            &tmp.path().join("scoped_branches"),
            false,
            Some("low_dose"),
            Some("f0002"),
            Some("f0003"),
        )
        .unwrap();
        assert_eq!(scoped_count, 1);
        let (_, scoped_branches) = read_csv(&scoped_path);
        assert_eq!(scoped_branches[0]["action"], "extension");
        assert_eq!(scoped_branches[0]["frames"], "2");
        assert_eq!(scoped_branches[0]["status"], "ok");
        let (_, scoped_u_rows) = read_csv(&scoped_u_path);
        let frames: Vec<&str> = scoped_u_rows
            .iter()
            .map(|row| row["frame"].as_str())
            .collect();
        assert_eq!(frames, vec!["f0002", "f0003"]);
        let us: Vec<&str> = scoped_u_rows
            .iter()
            .map(|row| row["u"].as_str())
            .collect();
        assert_eq!(us, vec!["0.000000", "1.000000"]);
    }

    #[test]
    fn export_all_writes_summary_and_files() {
        let tmp = tempdir().unwrap();
        let root = build_confirmed_fixture(tmp.path());
        let out = tmp.path().join("all");
        let result =
            export_all(&root, &out, false, None, None, None).unwrap();
        assert_eq!(result.csv_rows, 11);
        assert_eq!(result.labelme_images, 4);
        assert_eq!(result.branch_rows, 2);
        assert!(result.csv.exists());
        assert!(result.labelme_dir.is_dir());
        assert!(result.branches.exists());
        assert!(result.branch_u.exists());
        assert!(result.summary.exists());
        let summary: Value =
            serde_json::from_str(&fs::read_to_string(&result.summary).unwrap()).unwrap();
        assert_eq!(summary["subject"], "0001");
        assert_eq!(summary["confirmed_only"], false);
        assert_eq!(summary["frames"]["total"], 5);
        assert_eq!(summary["frames"]["annotated"], 4);
        assert_eq!(summary["frames"]["none"], 1);
        assert_eq!(summary["measurements"]["total"], 8);
        assert_eq!(summary["missing"]["total"], 3);
        assert_eq!(summary["branches"]["total"], 2);
        assert_eq!(summary["branches"]["ok"], 2);
        assert_eq!(summary["branches"]["u_rows"], 5);
        assert_eq!(summary["drafts_total"], 5);
        assert_eq!(summary["ai_drafts_total"], 0);
        assert_eq!(result.summary_data, summary);
        let value = result.to_value();
        assert_eq!(value["csv_rows"], 11);
        assert_eq!(value["labelme_images"], 4);
        assert_eq!(value["branch_rows"], 2);

        let confirmed = export_all(
            &root,
            &tmp.path().join("all_confirmed"),
            true,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(confirmed.csv_rows, 6);
        assert_eq!(confirmed.labelme_images, 3);
        assert_eq!(confirmed.branch_rows, 2);
        let summary = confirmed.summary_data;
        assert_eq!(summary["confirmed_only"], true);
        assert_eq!(summary["frames"]["total"], 5);
        assert_eq!(summary["frames"]["annotated"], 3);
        assert_eq!(summary["frames"]["none"], 2);
        assert_eq!(summary["measurements"]["total"], 5);
        assert_eq!(summary["measurements"]["confirmed"], 5);
        assert_eq!(summary["missing"]["total"], 1);
        assert_eq!(summary["missing"]["confirmed"], 1);
        assert_eq!(summary["branches"]["total"], 2);
        assert_eq!(
            summary["branches"]["missing_L1_S1_direction"],
            1
        );
        assert_eq!(summary["branches"]["ok"], 1);
        assert_eq!(summary["branches"]["u_rows"], 5);
        assert_eq!(summary["drafts_total"], 0);
        assert_eq!(summary["ai_drafts_total"], 0);
        assert!(!confirmed
            .labelme_dir
            .join("low_dose")
            .join("f0004.json")
            .exists());
    }

    #[test]
    fn export_scope_all_series_frame_range_and_errors() {
        let tmp = tempdir().unwrap();
        let root = build_scope_fixture(tmp.path());
        let out = tmp.path().join("out");

        let (default_path, default_count) =
            export_csv(&root, &out.join("default"), false, None, None, None).unwrap();
        assert_eq!(default_count, 11);
        let (_, rows) = read_csv(&default_path);
        assert_eq!(rows.len(), 11);
        assert!(rows.iter().any(|row| row["series"] == "high_dose"));
        assert!(rows.iter().any(|row| row["series"] == "low_dose"));

        let (series_path, series_count) = export_csv(
            &root,
            &out.join("series"),
            false,
            Some("low_dose"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(series_count, 10);
        let (_, rows) = read_csv(&series_path);
        assert!(rows.iter().all(|row| row["series"] == "low_dose"));

        let (range_path, range_count) = export_csv(
            &root,
            &out.join("range"),
            false,
            Some("low_dose"),
            Some("f0002.jpg"),
            Some("f0004"),
        )
        .unwrap();
        assert_eq!(range_count, 6);
        let (_, rows) = read_csv(&range_path);
        let images: Vec<&str> = rows.iter().map(|row| row["image"].as_str()).collect();
        assert_eq!(
            images,
            vec![
                "f0002.jpg",
                "f0002.jpg",
                "f0003.jpg",
                "f0003.jpg",
                "f0004.jpg",
                "f0004.jpg"
            ]
        );

        let (start_path, start_count) = export_csv(
            &root,
            &out.join("start"),
            false,
            Some("low_dose"),
            Some("f0004"),
            None,
        )
        .unwrap();
        assert_eq!(start_count, 4);
        let (_, rows) = read_csv(&start_path);
        let images: std::collections::HashSet<&str> =
            rows.iter().map(|row| row["image"].as_str()).collect();
        assert_eq!(
            images,
            ["f0004.jpg", "f0005.jpg"].into_iter().collect()
        );

        let (end_path, end_count) = export_csv(
            &root,
            &out.join("end"),
            false,
            Some("low_dose"),
            None,
            Some("f0002.jpg"),
        )
        .unwrap();
        assert_eq!(end_count, 4);
        let (_, rows) = read_csv(&end_path);
        let images: std::collections::HashSet<&str> =
            rows.iter().map(|row| row["image"].as_str()).collect();
        assert_eq!(
            images,
            ["f0001.jpg", "f0002.jpg"].into_iter().collect()
        );

        // scope_series direct inspection.
        let all_scoped = scope_series(&root, None, None, None).unwrap();
        assert_eq!(all_scoped.len(), 2);
        let low = all_scoped
            .iter()
            .find(|entry| entry.series.name == "low_dose")
            .unwrap();
        assert_eq!(low.images.len(), 5);
        assert_eq!((low.start_index, low.end_index), (0, 4));
        let scoped = scope_series(
            &root,
            Some("low_dose"),
            Some("f0002"),
            Some("f0004.jpg"),
        )
        .unwrap();
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].images.len(), 3);
        assert_eq!((scoped[0].start_index, scoped[0].end_index), (1, 3));

        // Invalid scope arguments.
        let cases: Vec<(Option<&str>, Option<&str>, Option<&str>)> = vec![
            (None, Some("f0001"), None),
            (Some("low_dose"), Some("f0004"), Some("f0002")),
            (Some("low_dose"), Some("nope.jpg"), None),
            (Some("low_dose"), None, Some("nope")),
            (Some("low_dose"), Some(""), None),
            (Some("low_dose"), None, Some("")),
        ];
        for (series, start, end) in cases {
            let err = export_csv(
                &root,
                &tmp.path().join("invalid"),
                false,
                series,
                start,
                end,
            )
            .unwrap_err();
            assert!(
                matches!(err, ExportError::InvalidScope(_)),
                "expected InvalidScope, got {err:?}"
            );
            let err = scope_series(&root, series, start, end).unwrap_err();
            assert!(err.is_scope_error());
        }
        let err = scope_series(&root, Some("missing_series"), None, None).unwrap_err();
        assert!(matches!(err, ExportError::NotFound(_)));
        assert!(err.is_scope_error());
        assert!(err.to_string().contains("series not found: missing_series"));
        assert!(!tmp.path().join("invalid").exists());

        // Scope filtering through labelme + export_all + summary stats.
        let (labelme_dir, labelme_count) = export_labelme(
            &root,
            &tmp.path().join("labelme"),
            false,
            Some("low_dose"),
            Some("f0002"),
            Some("f0004"),
        )
        .unwrap();
        assert_eq!(labelme_count, 3);
        let low_dir = labelme_dir.join("low_dose");
        assert!(low_dir.join("f0002.json").exists());
        assert!(low_dir.join("f0003.json").exists());
        assert!(low_dir.join("f0004.json").exists());
        assert!(!low_dir.join("f0001.json").exists());

        let result = export_all(
            &root,
            &tmp.path().join("all_scoped"),
            false,
            Some("low_dose"),
            Some("f0002"),
            Some("f0004"),
        )
        .unwrap();
        assert_eq!(result.csv_rows, 6);
        assert_eq!(result.labelme_images, 3);
        assert_eq!(result.branch_rows, 1);
        let summary = result.summary_data;
        assert_eq!(summary["frames"]["total"], 3);
        assert_eq!(summary["measurements"]["total"], 6);
        assert_eq!(summary["branches"]["total"], 1);
        assert_eq!(summary["branches"]["u_rows"], 2);
    }

    #[test]
    fn export_handles_empty_subject() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("empty").join("0001");
        fs::create_dir_all(&root).unwrap();
        let out = tmp.path().join("out");
        let (csv_path, count) =
            export_csv(&root, &out.join("csv"), false, None, None, None).unwrap();
        assert_eq!(count, 0);
        let (headers, rows) = read_csv(&csv_path);
        assert_eq!(headers, CSV_FIELDS.to_vec());
        assert!(rows.is_empty());

        let (labelme_dir, images) =
            export_labelme(&root, &out.join("labelme"), false, None, None, None).unwrap();
        assert_eq!(images, 0);
        assert!(labelme_dir.is_dir());

        let (branch_path, u_path, branch_rows) =
            export_branch_csv(&root, &out.join("branches"), false, None, None, None).unwrap();
        assert_eq!(branch_rows, 0);
        let (headers, rows) = read_csv(&branch_path);
        assert_eq!(headers, BRANCH_FIELDS.to_vec());
        assert!(rows.is_empty());
        let (headers, rows) = read_csv(&u_path);
        assert_eq!(headers, BRANCH_U_FIELDS.to_vec());
        assert!(rows.is_empty());

        let result = export_all(&root, &out.join("all"), false, None, None, None).unwrap();
        assert_eq!(result.csv_rows, 0);
        assert_eq!(result.labelme_images, 0);
        assert_eq!(result.branch_rows, 0);
        let summary = result.summary_data;
        assert_eq!(summary["subject"], "0001");
        assert_eq!(summary["frames"]["total"], 0);
        assert_eq!(summary["measurements"]["total"], 0);
        assert_eq!(summary["missing"]["total"], 0);
        assert_eq!(summary["branches"]["total"], 0);
        assert_eq!(summary["branches"]["u_rows"], 0);
    }

    #[test]
    fn export_summary_for_root_counts_drafts_ai_and_ignores_repeats() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("0001");
        let low = root.join("low_dose");
        fs::create_dir_all(&low).unwrap();
        let image = low.join("f0001.jpg");
        fs::write(&image, b"x").unwrap();
        let mut session = Session::new(&root).unwrap();
        let mut l2 = measurement("L2", 10.0, "confirmed", "web");
        l2.source = "web".to_string();
        let mut l3 = measurement("L3", 20.0, "draft", "llm:test");
        l3.source = "llm:test".to_string();
        let mut missing_l5 = missing("L5", "occluded", "draft");
        missing_l5.source = "llm:test".to_string();
        annotate(
            &mut session,
            &image,
            &[l2, l3],
            &[missing_l5],
        );
        // A repeat file must not affect the primary-frame summary.
        session.open_repeat(&image, "R2", 160, 120).unwrap();
        session
            .add_measurement(measurement("L2", 30.0, "draft", "llm:test"))
            .unwrap();
        let summary = export_summary_for_root(&root, None, None, None).unwrap();
        assert_eq!(summary["subject"], "0001");
        assert!(summary.get("confirmed_only").is_none());
        assert_eq!(summary["frames"]["total"], 1);
        assert_eq!(summary["frames"]["draft"], 1);
        assert_eq!(summary["frames"]["with_drafts"], 1);
        assert_eq!(summary["frames"]["with_ai_drafts"], 1);
        assert_eq!(summary["measurements"]["total"], 2);
        assert_eq!(summary["measurements"]["confirmed"], 1);
        assert_eq!(summary["measurements"]["draft"], 1);
        assert_eq!(summary["measurements"]["ai_drafts"], 1);
        assert_eq!(summary["missing"]["total"], 1);
        assert_eq!(summary["missing"]["draft"], 1);
        assert_eq!(summary["missing"]["ai_drafts"], 1);
        assert_eq!(summary["drafts_total"], 2);
        assert_eq!(summary["ai_drafts_total"], 2);

        let err = export_summary_for_root(
            &root,
            Some("low_dose"),
            Some("f0002"),
            Some("f0001"),
        )
        .unwrap_err();
        assert!(matches!(err, ExportError::InvalidScope(_)));
    }
}
