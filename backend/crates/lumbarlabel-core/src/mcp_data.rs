//! Data-root, subject/series/frame resolution, template lookup and context
//! queries (read-only).
//!
//! Mirrors ``lumbarlabel/core/mcp_data.py``.  Path resolution reuses the R1
//! `paths`/`series` helpers; corrupt annotation files follow the R1 `SubjectStore`
//! rules and no read-only helper writes to `.anno`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::json_util::{json_f64, json_i64, json_usize, round_n};
use crate::paths::ensure_within;
use crate::models::{frame_status, Measurement, Template, VERTEBRAE};
use crate::qc_settings;
use crate::series::{self, Series};
use crate::session::Session;
use crate::store::{normalize_repeat_id, SubjectStore};

pub use crate::paths::{resolve_subject, PathError};
pub use crate::series::{resolve_frame, resolve_series};

pub fn default_data_root() -> PathBuf {
    crate::app_settings::default_data_root()
}

fn py_repr_string(value: &str) -> String {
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

fn py_float_repr(value: f64) -> String {
    if !value.is_finite() {
        if value.is_nan() {
            return "nan".to_string();
        }
        return if value.is_sign_negative() {
            "-inf".to_string()
        } else {
            "inf".to_string()
        };
    }
    if value == value.trunc() && value.abs() < 1e15 {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn stem_of(path: &Path) -> String {
    path.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn object_with(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}

fn string_array(items: &[&str]) -> Value {
    Value::Array(
        items
            .iter()
            .map(|item| Value::String((*item).to_string()))
            .collect(),
    )
}

/// Resolve the temporal window used by render helpers.
pub fn resolve_temporal_window(series_entry: &Series, value: Option<i64>) -> i64 {
    match value {
        None => {
            if series_entry.kind == "low_dose" && series_entry.images.len() > 1 {
                8
            } else {
                0
            }
        }
        Some(raw) => raw.clamp(0, 30),
    }
}

/// Python-private alias retained for direct port call sites.
pub fn _resolve_temporal_window(series_entry: &Series, value: Option<i64>) -> i64 {
    resolve_temporal_window(series_entry, value)
}

// ---------------------------------------------------------------------------
// listings
// ---------------------------------------------------------------------------

fn list_subjects_value(data_root: Option<&Path>) -> Result<Value, String> {
    let root = match data_root {
        Some(path) => crate::paths::expand_user(path),
        None => default_data_root(),
    };
    if !root.is_dir() {
        return Err(format!("data root not found: {}", root.display()));
    }
    let root_resolved = crate::paths::resolve_path(&root);
    let mut children: Vec<PathBuf> = std::fs::read_dir(&root)
        .map_err(|err| err.to_string())?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    children.sort_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
    let mut results = Vec::new();
    for child in children {
        if !child.is_dir() {
            continue;
        }
        let name = file_name_of(&child);
        if name.starts_with('.') {
            continue;
        }
        let resolved_child = crate::paths::resolve_path(&child);
        if resolved_child.parent() != Some(root_resolved.as_path()) {
            continue;
        }
        let series_entries = series::scan_subject(&child);
        if series_entries.is_empty() {
            continue;
        }
        let series_values: Vec<Value> = series_entries
            .iter()
            .map(|entry| {
                object_with(vec![
                    ("name", Value::String(entry.name.clone())),
                    ("kind", Value::String(entry.kind.clone())),
                    ("count", json_usize(entry.images.len())),
                ])
            })
            .collect();
        let total_images: usize = series_entries.iter().map(|entry| entry.images.len()).sum();
        results.push(object_with(vec![
            ("name", Value::String(name)),
            (
                "path",
                Value::String(resolved_child.to_string_lossy().into_owned()),
            ),
            ("series", Value::Array(series_values)),
            ("total_images", json_usize(total_images)),
        ]));
    }
    Ok(Value::Array(results))
}

pub fn list_subjects(data_root: Option<&Path>) -> Result<Value, String> {
    list_subjects_value(data_root)
}

pub fn list_series<S: AsRef<Path>>(
    subject: S,
    data_root: Option<&Path>,
) -> Result<Value, String> {
    let root = resolve_subject(subject, data_root).map_err(|err| err.to_string())?;
    let entries = series::scan_subject(&root);
    let results: Vec<Value> = entries
        .iter()
        .map(|entry| {
            let first = entry
                .images
                .first()
                .map(|path| file_name_of(path))
                .unwrap_or_default();
            let last = entry
                .images
                .last()
                .map(|path| file_name_of(path))
                .unwrap_or_default();
            object_with(vec![
                ("name", Value::String(entry.name.clone())),
                ("kind", Value::String(entry.kind.clone())),
                ("count", json_usize(entry.images.len())),
                (
                    "path",
                    Value::String(entry.path.to_string_lossy().into_owned()),
                ),
                ("first", Value::String(first)),
                ("last", Value::String(last)),
            ])
        })
        .collect();
    Ok(Value::Array(results))
}

// ---------------------------------------------------------------------------
// list_frames
// ---------------------------------------------------------------------------

pub fn list_frames<S: AsRef<Path>>(
    subject: S,
    series_name: &str,
    data_root: Option<&Path>,
    status: Option<&str>,
    repeat: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Value, String> {
    if let Some(status) = status {
        if !matches!(status, "none" | "partial" | "draft" | "confirmed") {
            return Err(format!(
                "invalid status: {}; available: none, partial, draft, confirmed",
                py_repr_string(status)
            ));
        }
    }
    if offset < 0 {
        return Err("offset must be >= 0".to_string());
    }
    if limit <= 0 {
        return Err("limit must be > 0".to_string());
    }
    let root = resolve_subject(subject, data_root).map_err(|err| err.to_string())?;
    let entry = series::resolve_series(&root, series_name)?;
    let store = SubjectStore::new(&root).map_err(|err| err.to_string())?;
    let repeat_id = normalize_repeat_id(repeat).map_err(|err| err.to_string())?;
    let rows = store
        .list_frames(
            &entry,
            status,
            repeat_id.as_deref(),
            limit as usize,
            offset as usize,
        )
        .map_err(|err| err.to_string())?;
    let frame_values: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            object_with(vec![
                ("name", Value::String(row.name)),
                ("stem", Value::String(row.stem)),
                ("status", Value::String(row.status)),
                ("drafts", json_usize(row.drafts)),
                ("ai_drafts", json_usize(row.ai_drafts)),
            ])
        })
        .collect();
    Ok(object_with(vec![
        ("subject", Value::String(file_name_of(&root))),
        ("series", Value::String(entry.name.clone())),
        ("kind", Value::String(entry.kind.clone())),
        ("count", json_usize(entry.images.len())),
        ("offset", json_i64(offset)),
        (
            "repeat",
            match repeat_id {
                Some(id) => Value::String(id),
                None => Value::Null,
            },
        ),
        ("frames", Value::Array(frame_values)),
    ]))
}

// ---------------------------------------------------------------------------
// templates
// ---------------------------------------------------------------------------

fn contour_bbox(template: &Template) -> (f64, f64, f64, f64) {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for point in template.contour_array() {
        if point[0] < min_x {
            min_x = point[0];
        }
        if point[0] > max_x {
            max_x = point[0];
        }
        if point[1] < min_y {
            min_y = point[1];
        }
        if point[1] > max_y {
            max_y = point[1];
        }
    }
    (min_x, min_y, max_x, max_y)
}

fn bbox_value(template: &Template) -> Value {
    let (min_x, min_y, max_x, max_y) = contour_bbox(template);
    Value::Array(vec![
        json_f64(round_n(min_x, 3)),
        json_f64(round_n(min_y, 3)),
        json_f64(round_n(max_x, 3)),
        json_f64(round_n(max_y, 3)),
    ])
}

fn centroid_value(template: &Template) -> Value {
    Value::Array(vec![
        json_f64(round_n(template.centroid[0], 3)),
        json_f64(round_n(template.centroid[1], 3)),
    ])
}

pub fn template_details(root: &Path, template: &Template, active: bool) -> Value {
    // Templates may originate from imported/library JSON; never read a source
    // image outside the subject root (absolute paths, `..`, or symlink escapes).
    let source_size = match crate::paths::ensure_within(root, &root.join(&template.source_image)) {
        Ok(source_path) => match image::image_dimensions(&source_path) {
            Ok((width, height)) => Value::Array(vec![
                json_i64(width as i64),
                json_i64(height as i64),
            ]),
            Err(_) => Value::Null,
        },
        Err(_) => Value::Null,
    };
    object_with(vec![
        ("version", json_i64(template.version as i64)),
        (
            "source_image",
            Value::String(template.source_image.clone()),
        ),
        ("active", Value::Bool(active)),
        (
            "angle_deg",
            json_f64(round_n(template.endplate.angle_deg, 4)),
        ),
        ("sign", json_i64(template.endplate.sign as i64)),
        ("area_px2", json_f64(round_n(template.area_px2, 3))),
        (
            "linear_size_px",
            json_f64(round_n(template.linear_size_px, 3)),
        ),
        ("centroid", centroid_value(template)),
        ("bbox", bbox_value(template)),
        ("source_image_size", source_size),
        (
            "template_coordinate_frame",
            Value::String("source_image".to_string()),
        ),
    ])
}

pub fn summary_template(template: &Template, active: bool) -> Value {
    object_with(vec![
        ("version", json_i64(template.version as i64)),
        (
            "source_image",
            Value::String(template.source_image.clone()),
        ),
        ("active", Value::Bool(active)),
        (
            "angle_deg",
            json_f64(round_n(template.endplate.angle_deg, 4)),
        ),
        ("sign", json_i64(template.endplate.sign as i64)),
        ("area_px2", json_f64(round_n(template.area_px2, 3))),
        (
            "linear_size_px",
            json_f64(round_n(template.linear_size_px, 3)),
        ),
        ("centroid", centroid_value(template)),
        ("bbox", bbox_value(template)),
        (
            "endplate_rms_px",
            json_f64(round_n(template.endplate.rms_px, 3)),
        ),
        (
            "endplate_span_px",
            json_f64(round_n(template.endplate.span_px, 3)),
        ),
    ])
}

/// Template summary enriched with source-image metadata needed to convert
/// template coordinates/scale onto a target frame (including low-dose frames
/// whose pixel size differs from a high-dose template source).
pub fn summary_template_with_root(root: &Path, template: &Template, active: bool) -> Value {
    let mut value = summary_template(template, active);
    let source_size = match ensure_within(root, &root.join(&template.source_image)) {
        Ok(source_path) => match image::image_dimensions(&source_path) {
            Ok((width, height)) => Value::Array(vec![
                json_i64(width as i64),
                json_i64(height as i64),
            ]),
            Err(_) => Value::Null,
        },
        Err(_) => Value::Null,
    };
    if let Some(map) = value.as_object_mut() {
        map.insert("source_image_size".to_string(), source_size);
        map.insert(
            "template_coordinate_frame".to_string(),
            Value::String("source_image".to_string()),
        );
    }
    value
}

/// Python-name aliases retained for direct port call sites.
pub fn _template_details(root: &Path, template: &Template, active: bool) -> Value {
    template_details(root, template, active)
}

pub fn _summary_template(template: &Template, active: bool) -> Value {
    summary_template(template, active)
}

fn templates_map_for_session(root: &Path, session: &Session, vertebra: Option<&str>) -> Result<Value, String> {
    let wanted: Vec<String> = match vertebra.filter(|value| !value.is_empty()) {
        Some(level) => vec![level.to_string()],
        None => VERTEBRAE.iter().map(|level| (*level).to_string()).collect(),
    };
    let mut result = Map::new();
    for level in wanted {
        if !VERTEBRAE.contains(&level.as_str()) {
            return Err(format!("unknown vertebra: {level}"));
        }
        let active = session.template(&level).cloned();
        let mut variants = session.template_variants_for(&level);
        if variants.is_empty() {
            if let Some(active_template) = &active {
                variants = vec![active_template.clone()];
            }
        }
        let items: Vec<Value> = variants
            .iter()
            .map(|item| {
                let is_active = active.as_ref().is_some_and(|active_template| {
                    item.source_image == active_template.source_image
                        && item.version == active_template.version
                });
                summary_template_with_root(root, item, is_active)
            })
            .collect();
        result.insert(level, Value::Array(items));
    }
    Ok(Value::Object(result))
}

pub fn list_templates<S: AsRef<Path>>(
    subject: S,
    vertebra: Option<&str>,
    data_root: Option<&Path>,
) -> Result<Value, String> {
    let root = resolve_subject(subject, data_root).map_err(|err| err.to_string())?;
    let session = Session::new(&root).map_err(|err| err.to_string())?;
    let templates = templates_map_for_session(&root, &session, vertebra)?;
    Ok(object_with(vec![
        ("subject", Value::String(file_name_of(&root))),
        ("templates", templates),
    ]))
}

/// Add per-frame scale hints to template summary items (shared by Agent and
/// direct MCP callers with a known current frame size).
pub fn enrich_template_hints(templates: &mut Value, width: i32, height: i32) {
    let Some(map) = templates.as_object_mut() else { return };
    for items in map.values_mut() {
        let Some(items) = items.as_array_mut() else { continue };
        for item in items {
            let Some(item_map) = item.as_object_mut() else { continue };
            let Some(source_size) = item_map
                .get("source_image_size")
                .and_then(Value::as_array)
                .cloned()
            else {
                continue;
            };
            if source_size.len() != 2 {
                continue;
            }
            let (Some(sw), Some(sh)) = (source_size[0].as_f64(), source_size[1].as_f64()) else {
                continue;
            };
            if sw <= 0.0 || sh <= 0.0 {
                continue;
            }
            let width_ratio = width as f64 / sw;
            let height_ratio = height as f64 / sh;
            let hint = (width_ratio + height_ratio) / 2.0;
            item_map.insert(
                "matches_current_frame_size".to_string(),
                Value::Bool(sw.round() as i32 == width && sh.round() as i32 == height),
            );
            item_map.insert(
                "initial_lam_hint".to_string(),
                json_f64(round_n(hint, 4)),
            );
        }
    }
}

/// Like `list_templates`, optionally resolving a current frame to include
/// `matches_current_frame_size` and `initial_lam_hint` on every variant.
pub fn list_templates_with_frame<S: AsRef<Path>>(
    subject: S,
    vertebra: Option<&str>,
    data_root: Option<&Path>,
    series_name: Option<&str>,
    frame: Option<&str>,
) -> Result<Value, String> {
    let mut value = list_templates(subject, vertebra, data_root)?;
    if let (Some(series), Some(frame)) = (series_name.filter(|v| !v.is_empty()), frame.filter(|v| !v.is_empty())) {
        let root = resolve_subject(&value["subject"].as_str().unwrap_or(""), data_root)
            .map_err(|err| err.to_string())?;
        let entry = series::resolve_series(&root, series)?;
        let image_path = series::resolve_frame(&entry, frame)?;
        let (width, height) = image::image_dimensions(&image_path)
            .map_err(|err| format!("cannot open image {}: {err}", image_path.display()))?;
        if let Some(templates) = value.get_mut("templates") {
            enrich_template_hints(templates, width as i32, height as i32);
        }
    }
    Ok(value)
}


// ---------------------------------------------------------------------------
// template selection
// ---------------------------------------------------------------------------

pub fn norm_source(source: &str) -> String {
    source.replace('\\', "/").trim_matches('/').to_string()
}

pub fn template_matches_source(item: &Template, source_key: &str) -> bool {
    let item_key = norm_source(&item.source_image);
    if item_key == source_key {
        return true;
    }
    Path::new(&item_key).file_name() == Path::new(source_key).file_name()
}

/// Python-private alias retained for direct port call sites.
pub fn _norm_source(source: &str) -> String {
    norm_source(source)
}

/// Python-private alias retained for direct port call sites.
pub fn _template_matches_source(item: &Template, source_key: &str) -> bool {
    template_matches_source(item, source_key)
}

pub fn pick_template(
    session: &Session,
    vertebra: &str,
    template_version: Option<i32>,
    template_source: Option<&str>,
) -> Result<Template, String> {
    let mut variants = session.template_variants_for(vertebra);
    let active = session.template(vertebra).cloned();
    if variants.is_empty() {
        if let Some(active_template) = &active {
            variants = vec![active_template.clone()];
        }
    }
    if variants.is_empty() {
        return Err(format!("{vertebra} has no template"));
    }
    let source_present = template_source.map(|s| !s.is_empty()).unwrap_or(false);
    if template_version.is_none() && !source_present && variants.len() > 1 {
        let available: Vec<String> = variants
            .iter()
            .map(|item| {
                let item_active = active.as_ref().is_some_and(|active_template| {
                    item.source_image == active_template.source_image
                        && item.version == active_template.version
                });
                format!(
                    "{{'version': {}, 'source': {}, 'area_px2': {}, 'active': {}}}",
                    item.version,
                    py_repr_string(&item.source_image),
                    py_float_repr(round_n(item.area_px2, 2)),
                    if item_active { "True" } else { "False" }
                )
            })
            .collect();
        return Err(format!(
            "{vertebra} has multiple template variants; specify template_version and template_source explicitly: [{}]",
            available.join(", ")
        ));
    }

    let mut matches = variants.clone();
    if let Some(version) = template_version {
        matches.retain(|item| item.version == version);
    }
    if source_present {
        let source_key = norm_source(template_source.unwrap_or(""));
        let exact: Vec<Template> = matches
            .iter()
            .filter(|item| norm_source(&item.source_image) == source_key)
            .cloned()
            .collect();
        if !exact.is_empty() {
            matches = exact;
        } else {
            matches.retain(|item| template_matches_source(item, &source_key));
        }
    }
    if template_version.is_some() || source_present {
        if matches.is_empty() {
            let available: Vec<String> = variants
                .iter()
                .map(|item| {
                    format!(
                        "{{'version': {}, 'source': {}}}",
                        item.version,
                        py_repr_string(&item.source_image)
                    )
                })
                .collect();
            let version_display = match template_version {
                Some(value) => value.to_string(),
                None => "None".to_string(),
            };
            let source_display = match template_source {
                Some(value) => value.to_string(),
                None => "None".to_string(),
            };
            return Err(format!(
                "{vertebra} template not found (version={version_display}, source={source_display}); available: [{}]",
                available.join(", ")
            ));
        }
        if matches.len() > 1 {
            let filtered = matches.clone();
            if template_version.is_some() && template_source.is_none() {
                let unique_sources: BTreeSet<String> = filtered
                    .iter()
                    .map(|item| norm_source(&item.source_image))
                    .collect();
                if unique_sources.len() > 1 {
                    let sources: Vec<String> = filtered
                        .iter()
                        .map(|item| py_repr_string(&item.source_image))
                        .collect();
                    return Err(format!(
                        "{vertebra} template version {} is ambiguous across sources: [{}]",
                        template_version.unwrap_or_default(),
                        sources.join(", ")
                    ));
                }
            }
            let tuples: Vec<String> = filtered
                .iter()
                .map(|item| {
                    format!("({}, {})", item.version, py_repr_string(&item.source_image))
                })
                .collect();
            return Err(format!(
                "{vertebra} template selection is ambiguous: [{}]",
                tuples.join(", ")
            ));
        }
        return Ok(matches[0].clone());
    }
    match active {
        Some(active_template) => Ok(active_template),
        None => Err(format!("{vertebra} has no active template")),
    }
}

/// Python-private alias retained for direct port call sites.
pub fn _pick_template(
    session: &Session,
    vertebra: &str,
    template_version: Option<i32>,
    template_source: Option<&str>,
) -> Result<Template, String> {
    pick_template(session, vertebra, template_version, template_source)
}

// ---------------------------------------------------------------------------
// measurement summary / contexts
// ---------------------------------------------------------------------------

pub fn measurement_summary(measurement: &Measurement) -> Value {
    object_with(vec![
        (
            "centroid",
            Value::Array(vec![
                json_f64(round_n(measurement.centroid[0], 3)),
                json_f64(round_n(measurement.centroid[1], 3)),
            ]),
        ),
        (
            "angle_deg",
            json_f64(round_n(measurement.angle_deg, 4)),
        ),
        ("sign", json_i64(measurement.sign as i64)),
        (
            "area_px2",
            json_f64(round_n(measurement.area_px2, 3)),
        ),
        (
            "linear_size_px",
            json_f64(round_n(measurement.linear_size_px(), 3)),
        ),
        (
            "transform",
            match &measurement.transform {
                Some(transform) => transform.to_value(),
                None => Value::Null,
            },
        ),
        (
            "template_version",
            json_i64(measurement.template_version as i64),
        ),
        (
            "template_source",
            Value::String(measurement.template_source.clone()),
        ),
        (
            "position_status",
            Value::String(measurement.position_status.clone()),
        ),
        (
            "direction_status",
            Value::String(measurement.direction_status.clone()),
        ),
        (
            "review_state",
            Value::String(measurement.review_state.clone()),
        ),
        ("source", Value::String(measurement.source.clone())),
        (
            "edge_score",
            match measurement.edge_score {
                Some(value) => json_f64(round_n(value, 5)),
                None => Value::Null,
            },
        ),
    ])
}

pub fn _measurement_summary(measurement: &Measurement) -> Value {
    measurement_summary(measurement)
}

pub fn get_frame_context<S: AsRef<Path>>(
    subject: S,
    series_name: &str,
    frame: &str,
    data_root: Option<&Path>,
    previous_lookback: i64,
    include_annotations: bool,
    repeat: Option<&str>,
) -> Result<Value, String> {
    let root = resolve_subject(subject, data_root).map_err(|err| err.to_string())?;
    let entry = series::resolve_series(&root, series_name)?;
    let image_path = series::resolve_frame(&entry, frame)?;
    let repeat_id = normalize_repeat_id(repeat).map_err(|err| err.to_string())?;
    let mut session = Session::new(&root).map_err(|err| err.to_string())?;
    let (width, height) = image::image_dimensions(&image_path)
        .map_err(|err| format!("cannot open image {}: {err}", image_path.display()))?;
    let width_i = width as i32;
    let height_i = height as i32;
    let index = entry
        .images
        .iter()
        .position(|candidate| candidate == &image_path)
        .ok_or_else(|| format!("frame not found in {}", entry.name))?;
    let frame_name = file_name_of(&image_path);
    let frame_stem = stem_of(&image_path);
    let repeat_value = match &repeat_id {
        Some(id) => Value::String(id.clone()),
        None => Value::Null,
    };
    let mut templates = templates_map_for_session(&root, &session, None)?;
    enrich_template_hints(&mut templates, width_i, height_i);
    let base = |frame_status_value: &str,
                unrecorded: Value,
                annotations: Value,
                missing: Value,
                previous: Value,
                following: Value,
                extra_hidden: bool| {
        let mut pairs = vec![
            ("subject", Value::String(file_name_of(&root))),
            (
                "subject_path",
                Value::String(root.to_string_lossy().into_owned()),
            ),
            ("series", Value::String(entry.name.clone())),
            ("kind", Value::String(entry.kind.clone())),
            ("frame", Value::String(frame_name.clone())),
            ("frame_stem", Value::String(frame_stem.clone())),
            ("repeat", repeat_value.clone()),
            ("frame_index", json_usize(index + 1)),
            ("frame_count", json_usize(entry.images.len())),
            (
                "image_size",
                Value::Array(vec![json_i64(width as i64), json_i64(height as i64)]),
            ),
            (
                "frame_status",
                Value::String(frame_status_value.to_string()),
            ),
        ];
        if extra_hidden {
            pairs.push(("existing_hidden", Value::Bool(true)));
        }
        pairs.push(("required_vertebrae", string_array(&VERTEBRAE)));
        pairs.push(("unrecorded", unrecorded));
        pairs.push(("annotations", annotations));
        pairs.push(("missing", missing));
        pairs.push(("previous_annotated_frames", previous));
        pairs.push(("next_annotated_frames", following));
        pairs.push(("templates", templates.clone()));
        object_with(pairs)
    };

    if !include_annotations {
        let all_levels = Value::Array(
            VERTEBRAE
                .iter()
                .map(|level| Value::String((*level).to_string()))
                .collect(),
        );
        return Ok(base(
            "hidden",
            all_levels,
            Value::Object(Map::new()),
            Value::Object(Map::new()),
            Value::Array(Vec::new()),
            Value::Array(Vec::new()),
            true,
        ));
    }

    let annotation = if let Some(repeat_id) = &repeat_id {
        session
            .open_repeat(&image_path, repeat_id, width_i, height_i)
            .map_err(|err| err.to_string())?
    } else {
        session.open_image(&image_path, width_i, height_i)
    };
    let store = &session.store;

    let annotated_neighbors = |indices: Vec<i64>| -> Result<Vec<Value>, String> {
        let mut rows = Vec::new();
        for neighbor_index in indices {
            let neighbor_image = &entry.images[neighbor_index as usize];
            let neighbor_frame = if let Some(repeat_id) = &repeat_id {
                store
                    .load_repeat(neighbor_image, repeat_id, width_i, height_i)
                    .map_err(|err| err.to_string())?
            } else {
                store.load_frame(neighbor_image, width_i, height_i)
            };
            if neighbor_frame.vertebrae.is_empty() && neighbor_frame.missing.is_empty() {
                continue;
            }
            let annotations = Value::Object(
                neighbor_frame
                    .vertebrae
                    .iter()
                    .map(|(level, measurement)| {
                        (level.clone(), measurement_summary(measurement))
                    })
                    .collect(),
            );
            let missing = Value::Object(
                neighbor_frame
                    .missing
                    .iter()
                    .map(|(level, record)| (level.clone(), record.to_value()))
                    .collect(),
            );
            rows.push(object_with(vec![
                (
                    "frame",
                    Value::String(file_name_of(neighbor_image)),
                ),
                ("stem", Value::String(stem_of(neighbor_image))),
                ("annotations", annotations),
                ("missing", missing),
            ]));
            let complete = VERTEBRAE.iter().all(|level| {
                neighbor_frame.vertebrae.contains_key(*level)
                    || neighbor_frame.missing.contains_key(*level)
            });
            if complete {
                break;
            }
        }
        Ok(rows)
    };

    let lookback = previous_lookback.max(1);
    let index_i = index as i64;
    let mut prev_indices = Vec::new();
    let mut cursor = index_i - 1;
    let stop = (-1i64).max(index_i - 1 - lookback);
    while cursor > stop {
        prev_indices.push(cursor);
        cursor -= 1;
    }
    let mut next_indices = Vec::new();
    let mut cursor = index_i + 1;
    let end = (entry.images.len() as i64).min(index_i + 1 + lookback);
    while cursor < end {
        next_indices.push(cursor);
        cursor += 1;
    }
    let previous = annotated_neighbors(prev_indices)?;
    let following = annotated_neighbors(next_indices)?;

    let mut recorded_levels: BTreeSet<&str> = BTreeSet::new();
    for key in annotation.vertebrae.keys() {
        recorded_levels.insert(key.as_str());
    }
    for key in annotation.missing.keys() {
        recorded_levels.insert(key.as_str());
    }
    let unrecorded_values: Vec<Value> = VERTEBRAE
        .iter()
        .filter(|level| !recorded_levels.contains(**level))
        .map(|level| Value::String((*level).to_string()))
        .collect();
    let annotations = Value::Object(
        annotation
            .vertebrae
            .iter()
            .map(|(level, measurement)| (level.clone(), measurement_summary(measurement)))
            .collect(),
    );
    let missing = Value::Object(
        annotation
            .missing
            .iter()
            .map(|(level, record)| (level.clone(), record.to_value()))
            .collect(),
    );
    Ok(base(
        frame_status(&annotation),
        Value::Array(unrecorded_values),
        annotations,
        missing,
        Value::Array(previous),
        Value::Array(following),
        false,
    ))
}

// ---------------------------------------------------------------------------
// QC issues
// ---------------------------------------------------------------------------

pub fn get_qc_issues<S: AsRef<Path>>(
    subject: S,
    data_root: Option<&Path>,
    limit: i64,
    repeat: Option<&str>,
    series_name: Option<&str>,
) -> Result<Value, String> {
    let root = resolve_subject(subject, data_root).map_err(|err| err.to_string())?;
    let repeat_id = normalize_repeat_id(repeat).map_err(|err| err.to_string())?;
    let settings = qc_settings::get_settings(&root);
    let thresholds = settings
        .get("thresholds")
        .cloned()
        .unwrap_or_else(qc_settings::default_thresholds);
    let threshold_map = qc_settings::threshold_kwargs(Some(&thresholds));
    let all_issues = crate::qc::scan_subject_qc_with_thresholds(
        &root,
        series_name,
        repeat_id.as_deref(),
        &threshold_map,
    )
    .map_err(|err| err.to_string())?;
    let ignored = settings
        .get("ignored")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let all_count = all_issues.len();
    let issues = qc_settings::filter_issues(all_issues, &ignored);
    let ignored_count = all_count - issues.len();
    let total = issues.len();
    let take = limit.max(1) as usize;
    let page: Vec<Value> = issues.iter().take(take).map(|issue| issue.to_dict()).collect();
    let page_len = page.len();
    let mut pairs = vec![
        ("subject", Value::String(file_name_of(&root))),
        (
            "repeat",
            match repeat_id {
                Some(id) => Value::String(id),
                None => Value::Null,
            },
        ),
        ("count", json_usize(total)),
        ("total", json_usize(total)),
        ("truncated", Value::Bool(total > page_len)),
        ("issues", Value::Array(page)),
    ];
    if ignored_count > 0 {
        pairs.push(("ignored_count", json_usize(ignored_count)));
    }
    Ok(object_with(pairs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{MissingRecord, Transform};
    use serde_json::json;

    fn write_image(path: &Path, width: u32, height: u32) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let image = image::RgbImage::from_pixel(width, height, image::Rgb([20, 30, 40]));
        image.save(path).unwrap();
    }

    fn make_subject() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("S01");
        write_image(&root.join("高剂量X线").join("R01.jpg"), 240, 200);
        write_image(&root.join("低剂量X线序列").join("f0001.jpg"), 160, 120);
        write_image(&root.join("低剂量X线序列").join("f0002.jpg"), 160, 120);
        write_image(&root.join("低剂量X线序列").join("f0003.jpg"), 160, 120);
        (dir, root)
    }

    fn save_template(root: &Path, vertebra: &str, source: &str, version: i32) {
        let mut session = Session::new(root).unwrap();
        let mut template = Template::build(
            vertebra,
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            source,
            -1,
            2.0,
        )
        .unwrap();
        template.version = version;
        session.save_template(&mut template).unwrap();
    }

    #[test]
    fn listings_and_temporal_window_rules() {
        let (dir, root) = make_subject();
        let data_root = dir.path();
        let subjects = list_subjects(Some(data_root)).unwrap();
        let names: Vec<&str> = subjects
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["S01"]);
        assert_eq!(subjects[0]["total_images"], json!(4));
        let series_values = list_series(&root, Some(data_root)).unwrap();
        assert_eq!(series_values.as_array().unwrap().len(), 2);
        let names: BTreeSet<&str> = series_values
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            BTreeSet::from(["低剂量X线序列", "高剂量X线"])
        );

        let frames = list_frames(
            &root,
            "low_dose",
            Some(data_root),
            None,
            None,
            40,
            0,
        )
        .unwrap();
        assert_eq!(frames["subject"], json!("S01"));
        assert_eq!(frames["series"], json!("低剂量X线序列"));
        assert_eq!(frames["kind"], json!("low_dose"));
        assert_eq!(frames["count"], json!(3));
        assert_eq!(frames["frames"][0]["name"], json!("f0001.jpg"));
        assert_eq!(frames["frames"][0]["status"], json!("none"));
        let limited = list_frames(
            &root,
            "low_dose",
            Some(data_root),
            None,
            None,
            1,
            0,
        )
        .unwrap();
        assert_eq!(limited["frames"].as_array().unwrap().len(), 1);
        assert!(list_frames(
            &root,
            "low_dose",
            Some(data_root),
            Some("bogus"),
            None,
            40,
            0
        )
        .unwrap_err()
        .contains("invalid status"));
        assert!(list_frames(
            &root,
            "low_dose",
            Some(data_root),
            None,
            None,
            0,
            0
        )
        .unwrap_err()
        .contains("limit must be > 0"));

        let high = resolve_series(&root, "high_dose").unwrap();
        assert_eq!(resolve_temporal_window(&high, None), 0);
        let low = resolve_series(&root, "low_dose").unwrap();
        assert_eq!(resolve_temporal_window(&low, None), 8);
        assert_eq!(resolve_temporal_window(&low, Some(99)), 30);
        assert_eq!(resolve_temporal_window(&low, Some(-5)), 0);
    }

    #[test]
    fn templates_variants_active_and_selection_errors() {
        let (dir, root) = make_subject();
        let data_root = dir.path();
        save_template(&root, "L3", "高剂量X线/R01.jpg", 1);
        let listed = list_templates(&root, None, Some(data_root)).unwrap();
        let items = listed["templates"]["L3"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["version"], json!(1));
        assert_eq!(items[0]["active"], json!(true));
        assert_eq!(items[0]["sign"], json!(-1));
        assert_eq!(items[0]["endplate_rms_px"], json!(0.0));
        assert_eq!(items[0]["endplate_span_px"], json!(50.0));
        assert!(list_templates(&root, Some("XX"), Some(data_root)).is_err());
        assert_eq!(
            list_templates(&root, Some("L1"), Some(data_root)).unwrap()["templates"]["L1"],
            json!([])
        );
        let session_for_details = Session::new(&root).unwrap();
        let details = template_details(
            &root,
            session_for_details.template("L3").unwrap(),
            true,
        );
        assert_eq!(details["source_image_size"], json!([240, 200]));
        assert_eq!(details["template_coordinate_frame"], json!("source_image"));
        assert_eq!(details["active"], json!(true));

        save_template(&root, "L3", "高剂量X线/R02.jpg", 2);
        let listed = list_templates(&root, Some("L3"), Some(data_root)).unwrap();
        let items = listed["templates"]["L3"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["active"], json!(false));
        assert_eq!(items[1]["active"], json!(true));
        assert_eq!(items[0]["source_image_size"], json!([240, 200]));
        assert_eq!(items[0]["template_coordinate_frame"], json!("source_image"));

        let session = Session::new(&root).unwrap();
        let err = pick_template(&session, "L3", None, None).unwrap_err();
        assert!(err.contains("multiple template variants"));
        let picked = pick_template(&session, "L3", Some(1), None).unwrap();
        assert_eq!(picked.version, 1);
        let picked = pick_template(&session, "L3", None, Some("R02.jpg")).unwrap();
        assert_eq!(picked.version, 2);
        let err = pick_template(&session, "L3", Some(9), None).unwrap_err();
        assert!(err.contains("template not found"));
        assert!(pick_template(&session, "L4", None, None)
            .unwrap_err()
            .contains("has no template"));
        assert!(norm_source("\\a\\b.jpg").starts_with("a/"));
        assert!(template_matches_source(&picked, "高剂量X线/R02.jpg"));
    }

    #[test]
    fn frame_context_hidden_and_annotated_outputs() {
        let (dir, root) = make_subject();
        let data_root = dir.path();
        save_template(&root, "L3", "高剂量X线/R01.jpg", 1);
        let hidden = get_frame_context(
            &root,
            "low_dose",
            "f0002.jpg",
            Some(data_root),
            20,
            false,
            None,
        )
        .unwrap();
        assert_eq!(hidden["frame"], json!("f0002.jpg"));
        assert_eq!(hidden["frame_stem"], json!("f0002"));
        assert_eq!(hidden["frame_index"], json!(2));
        assert_eq!(hidden["frame_count"], json!(3));
        assert_eq!(hidden["image_size"], json!([160, 120]));
        assert_eq!(hidden["frame_status"], json!("hidden"));
        assert_eq!(hidden["existing_hidden"], json!(true));
        assert_eq!(hidden["annotations"], json!({}));
        assert_eq!(hidden["missing"], json!({}));
        assert_eq!(hidden["previous_annotated_frames"], json!([]));
        assert_eq!(hidden["next_annotated_frames"], json!([]));
        assert_eq!(hidden["required_vertebrae"], json!(VERTEBRAE));
        assert_eq!(hidden["unrecorded"], json!(VERTEBRAE));
        assert_eq!(hidden["templates"]["L3"][0]["version"], json!(1));
        assert!(!root.join(".anno").join("frames").exists());

        let mut session = Session::new(&root).unwrap();
        let img1 = root.join("低剂量X线序列").join("f0001.jpg");
        let img2 = root.join("低剂量X线序列").join("f0002.jpg");
        let img3 = root.join("低剂量X线序列").join("f0003.jpg");
        session.open_image(&img1, 160, 120);
        let mut m = Measurement::new(
            "L3",
            vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            [80.0, 60.0],
            5.0,
            -1,
            400.0,
        );
        m.transform = Some(Transform::new(80.0, 60.0, 0.5, 5.0));
        m.review_state = "draft".to_string();
        m.source = "llm".to_string();
        session.add_measurement(m).unwrap();
        let mut missing = MissingRecord::new("S1");
        missing.reason = "out_of_view".to_string();
        missing.review_state = "draft".to_string();
        session.open_image(&img2, 160, 120);
        session.mark_missing(missing).unwrap();
        let _ = img3;

        let ctx = get_frame_context(
            &root,
            "low_dose",
            "f0002",
            Some(data_root),
            20,
            true,
            None,
        )
        .unwrap();
        assert_eq!(ctx["frame_status"], json!("draft"));
        assert_eq!(ctx["missing"]["S1"]["reason"], json!("out_of_view"));
        assert_eq!(ctx["annotations"], json!({}));
        assert!(
            ctx["unrecorded"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v != "S1")
        );
        let previous = ctx["previous_annotated_frames"].as_array().unwrap();
        assert_eq!(previous.len(), 1);
        assert_eq!(previous[0]["frame"], json!("f0001.jpg"));
        assert_eq!(previous[0]["annotations"]["L3"]["centroid"], json!([80.0, 60.0]));
        assert_eq!(previous[0]["annotations"]["L3"]["angle_deg"], json!(5.0));
        assert_eq!(previous[0]["annotations"]["L3"]["transform"]["lam"], json!(0.5));
        assert_eq!(previous[0]["annotations"]["L3"]["review_state"], json!("draft"));
        assert_eq!(ctx["next_annotated_frames"], json!([]));

        let frames = list_frames(
            &root,
            "low_dose",
            Some(data_root),
            Some("draft"),
            None,
            40,
            0,
        )
        .unwrap();
        assert_eq!(frames["frames"].as_array().unwrap().len(), 2);
        let row = frames["frames"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == json!("f0001.jpg"))
            .unwrap();
        assert_eq!(row["status"], json!("draft"));
        assert_eq!(row["drafts"], json!(1));
        assert_eq!(row["ai_drafts"], json!(1));

        let repeat_ctx = get_frame_context(
            &root,
            "low_dose",
            "f0002",
            Some(data_root),
            20,
            true,
            Some("R2"),
        )
        .unwrap();
        assert_eq!(repeat_ctx["repeat"], json!("R2"));
        assert_eq!(repeat_ctx["missing"], json!({}));
        assert_eq!(repeat_ctx["frame_status"], json!("none"));
    }

    #[test]
    fn qc_issues_apply_settings_filtering_and_pagination() {
        let (dir, root) = make_subject();
        let data_root = dir.path();
        let mut session = Session::new(&root).unwrap();
        let images = [
            root.join("低剂量X线序列").join("f0001.jpg"),
            root.join("低剂量X线序列").join("f0002.jpg"),
            root.join("低剂量X线序列").join("f0003.jpg"),
        ];
        for (index, angle) in [0.0_f64, 50.0, 100.0].iter().enumerate() {
            let mut m = Measurement::new(
                "L3",
                vec![[80.0, 50.0], [100.0, 50.0], [100.0, 70.0], [80.0, 70.0]],
                [90.0, 60.0],
                *angle,
                1,
                400.0,
            );
            m.transform = Some(Transform::new(90.0, 60.0, 1.0, 0.0));
            m.edge_score = Some(0.9);
            session.open_image(&images[index], 160, 120);
            session.add_measurement(m).unwrap();
        }
        let default_qc =
            get_qc_issues(&root, Some(data_root), 100, None, None).unwrap();
        assert_eq!(default_qc["total"], json!(2));
        assert_eq!(default_qc["count"], json!(2));
        assert_eq!(default_qc["truncated"], json!(false));
        assert_eq!(default_qc["issues"].as_array().unwrap().len(), 2);
        assert!(default_qc["repeat"].is_null());
        assert!(default_qc.get("ignored_count").is_none());

        let limited = get_qc_issues(&root, Some(data_root), 1, None, None).unwrap();
        assert_eq!(limited["total"], json!(2));
        assert_eq!(limited["truncated"], json!(true));
        assert_eq!(limited["issues"].as_array().unwrap().len(), 1);

        let settings = qc_settings::save_thresholds(
            &root,
            &json!({"angle_threshold": 60.0}),
        )
        .unwrap();
        assert_eq!(settings["thresholds"]["angle_threshold"], json!(60.0));
        let relaxed = get_qc_issues(&root, Some(data_root), 100, None, None).unwrap();
        assert_eq!(relaxed["total"], json!(0));

        qc_settings::save_thresholds(&root, &json!({"angle_threshold": 25.0})).unwrap();
        qc_settings::add_ignored(
            &root,
            &json!({
                "series": "低剂量X线序列",
                "frame": "f0003.jpg",
                "vertebra": "L3",
                "kind": "angle_jump",
                "note": "reviewed"
            }),
        )
        .unwrap();
        let after = get_qc_issues(&root, Some(data_root), 100, None, None).unwrap();
        assert_eq!(after["total"], json!(1));
        assert_eq!(after["ignored_count"], json!(1));
        assert_eq!(after["issues"].as_array().unwrap().len(), 1);
        assert_eq!(after["issues"][0]["frame"], json!("f0002.jpg"));
    }
    #[test]
    fn template_details_never_reads_source_image_outside_subject() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data").join("S01");
        std::fs::create_dir_all(&root).unwrap();
        let outside = temp.path().join("secret.png");
        write_image(&outside, 321, 123);
        let absolute = outside.to_string_lossy().into_owned();
        let template_abs = Template::build(
            "L3",
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            &absolute,
            1,
            2.0,
        )
        .unwrap();
        let details = template_details(&root, &template_abs, true);
        assert!(details["source_image_size"].is_null());
        let template_rel = Template::build(
            "L3",
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            "../../secret.png",
            1,
            2.0,
        )
        .unwrap();
        let details = template_details(&root, &template_rel, true);
        assert!(details["source_image_size"].is_null());
        // A normal source image inside the subject still reports its size.
        write_image(&root.join("src.png"), 111, 77);
        let template_ok = Template::build(
            "L3",
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            "src.png",
            1,
            2.0,
        )
        .unwrap();
        let details = template_details(&root, &template_ok, true);
        assert_eq!(details["source_image_size"], json!([111, 77]));
    }

}
