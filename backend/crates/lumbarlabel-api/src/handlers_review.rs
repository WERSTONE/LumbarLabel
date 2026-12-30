//! QC, review queue, repeatability, export and QC report endpoints.
//!
//! Faithful Rust port of `src/lumbarlabel/api/handlers_review.py`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use lumbarlabel_core::export::{self, ExportError};
use lumbarlabel_core::export_history;
use lumbarlabel_core::models::{FrameAnnotation, VERTEBRAE};
use lumbarlabel_core::paths::{resolve_subject, PathError};
use lumbarlabel_core::qc;
use lumbarlabel_core::qc_settings;
use lumbarlabel_core::repeatability;
use lumbarlabel_core::series::{resolve_frame, resolve_series, scan_subject, Series};
use lumbarlabel_core::session::Session;
use lumbarlabel_core::store::{normalize_repeat_id_label, SubjectStore};
use serde_json::{json, Map, Number, Value};

use crate::common::{
    content_disposition, map_store_error, query_bool, query_int, query_value, ApiError, ApiResult,
    BinaryResponse, Query,
};
use crate::state::ApiState;

// ---------------------------------------------------------------------------
// Small local helpers
// ---------------------------------------------------------------------------

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn data_root_of(state: &ApiState) -> PathBuf {
    state.data_root()
}

fn resolve_subject_root(state: &ApiState, subject: &str) -> ApiResult<PathBuf> {
    resolve_subject(subject, Some(&data_root_of(state))).map_err(|err| match err {
        PathError::NotFound(message) => ApiError::not_found(message.clone(), message),
        PathError::Invalid(message) | PathError::OutsideRoot(message) => {
            ApiError::bad_request(message.clone(), message)
        }
    })
}

/// Mirror Python `_resolve_series` exception classes: no series at all is
/// `FileNotFoundError` (404), unknown/ambiguous series is `ValueError` (400).
fn resolve_series_api(root: &Path, series: &str) -> ApiResult<Series> {
    resolve_series(root, series).map_err(|message| {
        if message.starts_with("no image series found") {
            ApiError::not_found(message.clone(), message)
        } else {
            ApiError::bad_request(message.clone(), message)
        }
    })
}

/// Mirror Python `_resolve_frame`: missing frame is 404, ambiguous stem 400.
fn resolve_frame_api(series: &Series, frame: &str) -> ApiResult<PathBuf> {
    resolve_frame(series, frame).map_err(|message| {
        if message.starts_with("frame not found") {
            ApiError::not_found(message.clone(), message)
        } else {
            ApiError::bad_request(message.clone(), message)
        }
    })
}

fn py_repr(value: &str) -> String {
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

fn map_export_error(err: ExportError) -> ApiError {
    match err {
        ExportError::InvalidScope(message) => {
            ApiError::bad_request("导出范围无效", message)
        }
        ExportError::NotFound(message) => {
            ApiError::bad_request("导出范围无效", message)
        }
        ExportError::Io(inner) => match inner.kind() {
            std::io::ErrorKind::NotFound => {
                ApiError::not_found("导出目标不存在", inner.to_string())
            }
            std::io::ErrorKind::PermissionDenied => {
                ApiError::new(403, "导出目标不可访问", inner.to_string())
            }
            _ => ApiError::internal("导出失败", inner.to_string()),
        },
        other => ApiError::internal("导出失败", other.to_string()),
    }
}

fn export_scope_from_query(
    query: &Query,
) -> ApiResult<(Option<String>, Option<String>, Option<String>)> {
    let series = query_value(query, "series", false, None)?;
    let frame_start = query_value(query, "frame_start", false, None)?;
    let frame_end = query_value(query, "frame_end", false, None)?;
    Ok((series, frame_start, frame_end))
}

fn json_field<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    value.and_then(|item| item.get(key))
}

fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            other => out.push(other),
        }
    }
    out
}

fn esc_value(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => html_escape(text),
        Some(Value::Bool(flag)) => {
            if *flag {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Some(Value::Number(number)) => number.to_string(),
        Some(other) => html_escape(&other.to_string()),
    }
}

fn esc_str(value: &str) -> String {
    html_escape(value)
}

fn parse_float_value(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        _ => None,
    }
}

fn qc_report_number(value: Option<&Value>, digits: usize) -> String {
    let Some(value) = value else {
        return "—".to_string();
    };
    if value.is_null() {
        return "—".to_string();
    }
    match parse_float_value(Some(value)) {
        Some(number) if number.is_finite() => format!("{:.*}", digits, number),
        _ => esc_value(Some(value)),
    }
}

fn qc_report_number_f64(value: f64, digits: usize) -> String {
    if value.is_finite() {
        format!("{:.*}", digits, value)
    } else {
        html_escape(&format!("{value}"))
    }
}

// ---------------------------------------------------------------------------
// repeats / compare / aggregate
// ---------------------------------------------------------------------------

pub fn repeats_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let series = query_value(query, "series", true, None)?.expect("required series");
    let frame = query_value(query, "frame", true, None)?.expect("required frame");
    let root = resolve_subject_root(state, &subject)?;
    let entry = resolve_series_api(&root, &series)?;
    let image_path = resolve_frame_api(&entry, &frame)?;
    let session = Session::new(&root).map_err(map_store_error)?;
    Ok(json!({
        "subject": file_name(&root),
        "series": entry.name,
        "frame": file_name(&image_path),
        "repeat_ids": session.store.list_subject_repeats(),
    }))
}

pub fn repeat_compare_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let series = query_value(query, "series", true, None)?.expect("required series");
    let frame = query_value(query, "frame", true, None)?.expect("required frame");
    let raw_repeat = query_value(query, "repeat", true, None)?;
    let repeat = normalize_repeat_id_label(
        raw_repeat.as_deref(),
        "query parameter 'repeat'",
    )
    .map_err(|err| ApiError::bad_request(err.to_string(), err.to_string()))?;
    let Some(repeat) = repeat else {
        return Err(ApiError::bad_request(
            "query parameter 'repeat' must not be empty",
            "repeat id is empty after normalization",
        ));
    };
    let allow_empty = query_bool(query, "allow_empty", Some(false))?.unwrap_or(false);
    let root = resolve_subject_root(state, &subject)?;
    let entry = resolve_series_api(&root, &series)?;
    let image_path = resolve_frame_api(&entry, &frame)?;
    let session = Session::new(&root).map_err(map_store_error)?;
    let subject_repeat_ids = session.store.list_subject_repeats();
    if !subject_repeat_ids.iter().any(|item| item == &repeat) && !allow_empty {
        return Err(ApiError::not_found(
            format!("repeat not found: {repeat}"),
            format!("available repeat_ids: {subject_repeat_ids:?}"),
        ));
    }
    let (width_u, height_u) = image::image_dimensions(&image_path).map_err(|err| {
        ApiError::internal(
            "无法读取图像尺寸",
            format!("{}: {err}", image_path.display()),
        )
    })?;
    let width = width_u as i32;
    let height = height_u as i32;
    let primary = session.store.load_frame(&image_path, width, height);
    let repeat_path = session
        .store
        .repeat_path(&image_path, &repeat)
        .map_err(map_store_error)?;
    let repeated = if repeat_path.exists() {
        session
            .store
            .load_repeat(&image_path, &repeat, width, height)
            .map_err(map_store_error)?
    } else {
        FrameAnnotation::new(&session.store.rel(&image_path), width, height)
    };
    Ok(repeatability::compare_frames(&primary, &repeated))
}

pub fn repeat_aggregate_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let root = resolve_subject_root(state, &subject)?;
    repeatability::aggregate_repeatability(&root).map_err(map_store_error)
}

// ---------------------------------------------------------------------------
// QC payload
// ---------------------------------------------------------------------------

pub fn qc_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let series = query_value(query, "series", false, None)?;
    let repeat = crate::common::parse_repeat_query(query, "repeat")?;
    let limit = query_int(query, "limit", Some(1000))?.unwrap_or(1000);
    if !(1..=5000).contains(&limit) {
        return Err(ApiError::bad_request(
            "query parameter 'limit' must be between 1 and 5000",
            format!("got limit={limit}"),
        ));
    }
    let root = resolve_subject_root(state, &subject)?;
    let settings = qc_settings::get_settings(&root);
    let thresholds = qc_settings::threshold_kwargs(settings.get("thresholds"));
    let all_issues = qc::scan_subject_qc_with_thresholds(
        &root,
        series.as_deref(),
        repeat.as_deref(),
        &thresholds,
    )
    .map_err(map_store_error)?;
    let all_count = all_issues.len();
    let ignored: Vec<Value> = settings
        .get("ignored")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let issues = qc_settings::filter_issues(all_issues, &ignored);
    let ignored_count = all_count.saturating_sub(issues.len());
    let total = issues.len();
    let limit_usize = (limit as usize).min(total);
    let page: Vec<Value> = issues
        .iter()
        .take(limit_usize)
        .map(|issue| issue.to_dict())
        .collect();
    let mut payload = Map::new();
    payload.insert("subject".to_string(), Value::String(file_name(&root)));
    payload.insert("count".to_string(), json!(total));
    payload.insert("total".to_string(), json!(total));
    payload.insert(
        "truncated".to_string(),
        Value::Bool(total > page.len()),
    );
    payload.insert("issues".to_string(), Value::Array(page));
    if ignored_count > 0 {
        payload.insert("ignored_count".to_string(), json!(ignored_count));
    }
    Ok(Value::Object(payload))
}

// ---------------------------------------------------------------------------
// Review queue
// ---------------------------------------------------------------------------

fn review_queue_item_records(
    root: &Path,
    store: &SubjectStore,
    series: &Series,
    image: &Path,
    repeat: Option<&str>,
) -> ApiResult<Vec<Value>> {
    let frame = match repeat {
        Some(repeat_id) => {
            let path = store
                .repeat_path(image, repeat_id)
                .map_err(map_store_error)?;
            if !path.exists() {
                return Ok(Vec::new());
            }
            store
                .load_repeat(image, repeat_id, 0, 0)
                .map_err(map_store_error)?
        }
        None => {
            if !store.is_annotated(image) {
                return Ok(Vec::new());
            }
            store.load_frame(image, 0, 0)
        }
    };
    let mut keys: BTreeSet<String> = BTreeSet::new();
    for key in frame.vertebrae.keys() {
        keys.insert(key.clone());
    }
    for key in frame.missing.keys() {
        keys.insert(key.clone());
    }
    let mut vertebra_keys: Vec<String> = keys.into_iter().collect();
    vertebra_keys.sort_by(|left, right| {
        let left_index = VERTEBRAE
            .iter()
            .position(|item| item == left)
            .unwrap_or(VERTEBRAE.len());
        let right_index = VERTEBRAE
            .iter()
            .position(|item| item == right)
            .unwrap_or(VERTEBRAE.len());
        left_index
            .cmp(&right_index)
            .then_with(|| left.cmp(right))
    });
    let root_name = file_name(root);
    let image_name = file_name(image);
    let mut frame_items = Vec::new();
    for vertebra in vertebra_keys {
        if let Some(measurement) = frame.vertebrae.get(&vertebra) {
            if measurement.review_state == "draft" {
                let source = measurement.source.clone();
                let is_ai = source.to_lowercase().starts_with("llm");
                let lam = measurement
                    .transform
                    .as_ref()
                    .map(|transform| transform.lam)
                    .unwrap_or(1.0);
                let edge_score = match measurement.edge_score {
                    Some(value) => Number::from_f64(value)
                        .map(Value::Number)
                        .unwrap_or(Value::Null),
                    None => Value::Null,
                };
                let centroid = vec![
                    Number::from_f64(measurement.centroid[0])
                        .map(Value::Number)
                        .unwrap_or(Value::Null),
                    Number::from_f64(measurement.centroid[1])
                        .map(Value::Number)
                        .unwrap_or(Value::Null),
                ];
                frame_items.push(json!({
                    "subject": root_name,
                    "record_type": "measurement",
                    "series": series.name,
                    "frame": image_name,
                    "vertebra": vertebra,
                    "source": source,
                    "ai": is_ai,
                    "review_state": measurement.review_state,
                    "angle_deg": measurement.angle_deg,
                    "lam": lam,
                    "centroid": centroid,
                    "edge_score": edge_score,
                    "template_version": measurement.template_version,
                    "template_source": measurement.template_source,
                }));
            }
        }
        if let Some(record) = frame.missing.get(&vertebra) {
            if record.review_state == "draft" {
                let source = record.source.clone();
                let is_ai = source.to_lowercase().starts_with("llm");
                frame_items.push(json!({
                    "subject": root_name,
                    "record_type": "missing",
                    "series": series.name,
                    "frame": image_name,
                    "vertebra": vertebra,
                    "source": source,
                    "ai": is_ai,
                    "review_state": record.review_state,
                    "missing_reason": record.reason,
                    "note": record.note,
                }));
            }
        }
    }
    Ok(frame_items)
}

pub fn review_queue_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", false, None)?;
    let series_filter = query_value(query, "series", false, None)?;
    let kind_filter = query_value(query, "kind", false, None)?
        .unwrap_or_else(|| "all".to_string())
        .trim()
        .to_lowercase();
    if !matches!(kind_filter.as_str(), "all" | "ai" | "manual" | "missing") {
        return Err(ApiError::bad_request(
            "query parameter 'kind' must be one of: all, ai, manual, missing",
            format!("got kind={}", py_repr(&kind_filter)),
        ));
    }
    let repeat = crate::common::parse_repeat_query(query, "repeat")?;
    if repeat.is_some() && subject.is_none() {
        return Err(ApiError::bad_request(
            "query parameter 'repeat' requires 'subject'",
            "repeat scope is per-subject; pass subject together with repeat",
        ));
    }
    let limit = query_int(query, "limit", Some(500))?.unwrap_or(500);
    if !(1..=2000).contains(&limit) {
        return Err(ApiError::bad_request(
            "query parameter 'limit' must be between 1 and 2000",
            format!("got limit={limit}"),
        ));
    }
    let offset = query_int(query, "offset", Some(0))?.unwrap_or(0);
    if offset < 0 {
        return Err(ApiError::bad_request(
            "query parameter 'offset' must be >= 0",
            format!("got offset={offset}"),
        ));
    }

    let roots: Vec<PathBuf>;
    let response_subject: Option<String>;
    if let Some(subject_value) = subject.as_deref() {
        let root = resolve_subject_root(state, subject_value)?;
        response_subject = Some(file_name(&root));
        roots = vec![root];
    } else {
        let data_root = data_root_of(state);
        let resolved_root = if data_root.is_dir() {
            Some(lumbarlabel_core::paths::resolve_path(&data_root))
        } else {
            None
        };
        let mut found = Vec::new();
        if let Some(resolved_root) = resolved_root {
            if let Ok(read_dir) = fs::read_dir(&data_root) {
                let mut children: Vec<PathBuf> = read_dir
                    .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                    .collect();
                children.sort_by(|left, right| file_name(left).cmp(&file_name(right)));
                for child in children {
                    if !child.is_dir() {
                        continue;
                    }
                    if file_name(&child).starts_with('.') {
                        continue;
                    }
                    let resolved_child =
                        lumbarlabel_core::paths::resolve_path(&child);
                    if resolved_child.parent() != Some(resolved_root.as_path()) {
                        continue;
                    }
                    found.push(resolved_child);
                }
            }
        }
        response_subject = None;
        roots = found;
    }

    let mut all_items: Vec<Value> = Vec::new();
    for root in &roots {
        let series_list = scan_subject(root);
        if series_list.is_empty() {
            continue;
        }
        let store = SubjectStore::new(root).map_err(map_store_error)?;
        for series in &series_list {
            for image in &series.images {
                let frame_items = review_queue_item_records(
                    root,
                    &store,
                    series,
                    image,
                    repeat.as_deref(),
                )?;
                all_items.extend(frame_items);
            }
        }
    }

    let filtered_items: Vec<Value> = match series_filter.as_deref() {
        Some(expected) => all_items
            .into_iter()
            .filter(|item| item.get("series").and_then(Value::as_str) == Some(expected))
            .collect(),
        None => all_items,
    };
    let all_count = filtered_items.len();
    let ai_count = filtered_items
        .iter()
        .filter(|item| item.get("ai") == Some(&Value::Bool(true)))
        .count();
    let missing_count = filtered_items
        .iter()
        .filter(|item| {
            item.get("record_type").and_then(Value::as_str) == Some("missing")
        })
        .count();
    let manual_count = all_count - ai_count;
    let mut frame_set: BTreeSet<(String, String, String)> = BTreeSet::new();
    for item in &filtered_items {
        let subject_key = item
            .get("subject")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let series_key = item
            .get("series")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let frame_key = item
            .get("frame")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        frame_set.insert((subject_key, series_key, frame_key));
    }

    let type_items: Vec<&Value> = match kind_filter.as_str() {
        "ai" => filtered_items
            .iter()
            .filter(|item| item.get("ai") == Some(&Value::Bool(true)))
            .collect(),
        "manual" => filtered_items
            .iter()
            .filter(|item| item.get("ai") != Some(&Value::Bool(true)))
            .collect(),
        "missing" => filtered_items
            .iter()
            .filter(|item| {
                item.get("record_type").and_then(Value::as_str) == Some("missing")
            })
            .collect(),
        _ => filtered_items.iter().collect(),
    };
    let total = type_items.len();
    let offset_usize = offset as usize;
    let limit_usize = limit as usize;
    let start = offset_usize.min(total);
    let end = start.saturating_add(limit_usize).min(total);
    let page: Vec<Value> = type_items[start..end]
        .iter()
        .map(|item| (*item).clone())
        .collect();

    let mut counts = Map::new();
    counts.insert("all".to_string(), json!(all_count));
    counts.insert("ai_drafts".to_string(), json!(ai_count));
    counts.insert("manual_drafts".to_string(), json!(manual_count));
    counts.insert("missing_drafts".to_string(), json!(missing_count));
    counts.insert("frames".to_string(), json!(frame_set.len()));

    let mut payload = Map::new();
    payload.insert(
        "subject".to_string(),
        response_subject
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    payload.insert("count".to_string(), json!(page.len()));
    payload.insert("offset".to_string(), json!(offset));
    payload.insert("total".to_string(), json!(total));
    payload.insert(
        "truncated".to_string(),
        Value::Bool(offset + (page.len() as i64) < total as i64),
    );
    payload.insert("counts".to_string(), Value::Object(counts));
    payload.insert("items".to_string(), Value::Array(page));
    Ok(Value::Object(payload))
}

// ---------------------------------------------------------------------------
// Export summary / history / response
// ---------------------------------------------------------------------------

pub fn export_summary_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let (series, frame_start, frame_end) = export_scope_from_query(query)?;
    let root = resolve_subject_root(state, &subject)?;
    let payload = export::export_summary_for_root(
        &root,
        series.as_deref(),
        frame_start.as_deref(),
        frame_end.as_deref(),
    )
    .map_err(map_export_error)?;
    let mut map = match payload {
        Value::Object(map) => map,
        other => {
            let mut map = Map::new();
            map.insert("value".to_string(), other);
            map
        }
    };
    let mut scope = Map::new();
    if let Some(value) = &series {
        scope.insert("series".to_string(), Value::String(value.clone()));
    }
    if let Some(value) = &frame_start {
        scope.insert("frame_start".to_string(), Value::String(value.clone()));
    }
    if let Some(value) = &frame_end {
        scope.insert("frame_end".to_string(), Value::String(value.clone()));
    }
    if !scope.is_empty() {
        map.insert("scope".to_string(), Value::Object(scope));
    }
    Ok(Value::Object(map))
}

pub fn export_history_payload(_state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", false, None)?;
    let limit = query_int(query, "limit", Some(20))?.unwrap_or(20);
    if !(1..=100).contains(&limit) {
        return Err(ApiError::bad_request(
            "query parameter 'limit' must be between 1 and 100",
            format!("got limit={limit}"),
        ));
    }
    let entries = export_history::list_entries(subject.as_deref(), limit);
    let total = export_history::list_entries(
        subject.as_deref(),
        export_history::MAX_ENTRIES as i64,
    )
    .len();
    Ok(json!({
        "entries": entries,
        "total": total,
    }))
}

fn collect_export_files(root: &Path) -> Vec<(String, PathBuf)> {
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
        let Ok(read_dir) = fs::read_dir(dir) else {
            return;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, base, out);
            } else if path.is_file() {
                let Ok(relative) = path.strip_prefix(base) else {
                    continue;
                };
                let name = relative
                    .components()
                    .map(|component| component.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((name, path));
            }
        }
    }
    walk(root, root, &mut files);
    files.sort_by(|left, right| left.0.cmp(&right.0));
    files
}

pub fn export_response(state: &ApiState, query: &Query) -> ApiResult<BinaryResponse> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let format_name = query_value(query, "format", false, Some("all"))?
        .unwrap_or_else(|| "all".to_string());
    if !matches!(format_name.as_str(), "csv" | "labelme" | "branches" | "all") {
        return Err(ApiError::bad_request(
            format!("invalid format: {}", py_repr(&format_name)),
            "available: csv, labelme, branches, all".to_string(),
        ));
    }
    let confirmed_only = query_bool(query, "confirmed_only", Some(false))?.unwrap_or(false);
    let (series, frame_start, frame_end) = export_scope_from_query(query)?;
    let root = resolve_subject_root(state, &subject)?;
    let temp_parent = tempfile::Builder::new()
        .prefix("lumbarlabel_export_")
        .tempdir()
        .map_err(|err| ApiError::internal("导出失败", err.to_string()))?;
    let out_dir = temp_parent.path().join("export");
    fs::create_dir_all(&out_dir).map_err(|err| ApiError::internal("导出失败", err.to_string()))?;
    match format_name.as_str() {
        "csv" => {
            export::export_csv(
                &root,
                &out_dir,
                confirmed_only,
                series.as_deref(),
                frame_start.as_deref(),
                frame_end.as_deref(),
            )
            .map_err(map_export_error)?;
        }
        "labelme" => {
            export::export_labelme(
                &root,
                &out_dir,
                confirmed_only,
                series.as_deref(),
                frame_start.as_deref(),
                frame_end.as_deref(),
            )
            .map_err(map_export_error)?;
        }
        "branches" => {
            export::export_branch_csv(
                &root,
                &out_dir,
                confirmed_only,
                series.as_deref(),
                frame_start.as_deref(),
                frame_end.as_deref(),
            )
            .map_err(map_export_error)?;
        }
        _ => {
            export::export_all(
                &root,
                &out_dir,
                confirmed_only,
                series.as_deref(),
                frame_start.as_deref(),
                frame_end.as_deref(),
            )
            .map_err(map_export_error)?;
        }
    }

    let files = collect_export_files(&out_dir);
    let cursor = Cursor::new(Vec::<u8>::new());
    let mut writer = zip::ZipWriter::new(cursor);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (archive_name, path) in files {
        let data = fs::read(&path)
            .map_err(|err| ApiError::internal("导出失败", format!("{}: {err}", path.display())))?;
        writer
            .start_file(archive_name, options)
            .map_err(|err| ApiError::internal("导出失败", err.to_string()))?;
        writer
            .write_all(&data)
            .map_err(|err| ApiError::internal("导出失败", err.to_string()))?;
    }
    let cursor = writer
        .finish()
        .map_err(|err| ApiError::internal("导出失败", err.to_string()))?;
    let bytes = cursor.into_inner();

    let filename =
        export_history::export_filename(&file_name(&root), &format_name, confirmed_only);
    export_history::append_entry(
        &file_name(&root),
        &format_name,
        &filename,
        confirmed_only,
        series.as_deref(),
        frame_start.as_deref(),
        frame_end.as_deref(),
    );
    drop(temp_parent);
    Ok(BinaryResponse::new(bytes, "application/zip")
        .with_header("Content-Disposition", content_disposition(&filename))
        .with_header("Cache-Control", "no-store"))
}

// ---------------------------------------------------------------------------
// QC report HTML
// ---------------------------------------------------------------------------

struct ReportNote {
    series: String,
    frame: String,
    vertebra: String,
    kind: &'static str,
    review_state: String,
    note: String,
}

fn collect_report_notes(root: &Path) -> ApiResult<Vec<ReportNote>> {
    let session = Session::new(root).map_err(map_store_error)?;
    let mut rows = Vec::new();
    for series in scan_subject(root) {
        for image in series.images {
            if !session.store.is_annotated(&image) {
                continue;
            }
            let frame = session.store.load_frame(&image, 0, 0);
            for (vertebra, record) in frame.missing.iter() {
                let note = record.note.trim().to_string();
                if !note.is_empty() {
                    rows.push(ReportNote {
                        series: series.name.clone(),
                        frame: file_name(&image),
                        vertebra: vertebra.clone(),
                        kind: "缺失记录",
                        review_state: record.review_state.clone(),
                        note,
                    });
                }
            }
            for (vertebra, measurement) in frame.vertebrae.iter() {
                let note = measurement.missing_note.trim().to_string();
                if !note.is_empty() {
                    rows.push(ReportNote {
                        series: series.name.clone(),
                        frame: file_name(&image),
                        vertebra: vertebra.clone(),
                        kind: "测量备注",
                        review_state: measurement.review_state.clone(),
                        note,
                    });
                }
            }
        }
    }
    Ok(rows)
}

const QC_REPORT_CSS: &str = r#":root { color-scheme: light; }
* { box-sizing: border-box; }
body {
  margin: 0; padding: 28px; background: #f8fafc; color: #1f2937;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "Microsoft YaHei", sans-serif;
  line-height: 1.55;
}
main { max-width: 1120px; margin: 0 auto; }
header { margin-bottom: 20px; }
h1 { font-size: 24px; margin: 0 0 10px; color: #0f172a; }
h2 { font-size: 17px; margin: 0 0 12px; color: #0f172a; }
.meta { display: grid; grid-template-columns: repeat(auto-fit, minmax(260px, 1fr)); gap: 6px 20px; color: #475569; font-size: 13px; }
.card { background: #fff; border: 1px solid #e2e8f0; border-radius: 10px; padding: 18px 20px; margin: 16px 0; box-shadow: 0 1px 2px rgba(15, 23, 42, 0.04); }
.stats { display: grid; grid-template-columns: repeat(auto-fit, minmax(140px, 1fr)); gap: 10px; margin-bottom: 14px; }
.stat { border: 1px solid #e2e8f0; border-radius: 8px; padding: 10px 12px; background: #f8fafc; }
.stat .label { font-size: 12px; color: #64748b; }
.stat .value { font-size: 20px; font-weight: 650; color: #0f172a; }
table { width: 100%; border-collapse: collapse; font-size: 13px; margin-top: 8px; }
th, td { border: 1px solid #e2e8f0; padding: 7px 9px; text-align: left; vertical-align: top; }
th { background: #f1f5f9; font-weight: 600; }
tbody tr:nth-child(even) { background: #f8fafc; }
.num { text-align: right; white-space: nowrap; font-variant-numeric: tabular-nums; }
.badges { display: flex; flex-wrap: wrap; gap: 8px; margin: 8px 0 10px; }
.badge { display: inline-block; padding: 3px 9px; border-radius: 999px; background: #eef2ff; color: #3730a3; font-size: 12px; }
.muted { color: #64748b; }
.footnote { color: #64748b; font-size: 12px; margin-top: 18px; }
@media print {
  body { background: #fff; padding: 0; }
  main { max-width: none; }
  .card { box-shadow: none; break-inside: avoid; }
}"#;

pub fn qc_report_response(state: &ApiState, query: &Query) -> ApiResult<BinaryResponse> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let root = resolve_subject_root(state, &subject)?;
    let root_name = file_name(&root);
    let summary = export::export_summary_for_root(&root, None, None, None)
        .map_err(map_export_error)?;
    let settings = qc_settings::get_settings(&root);
    let thresholds = qc_settings::threshold_kwargs(settings.get("thresholds"));
    let all_issues =
        qc::scan_subject_qc_with_thresholds(&root, None, None, &thresholds)
            .map_err(map_store_error)?;
    let all_issue_count = all_issues.len();
    let ignored: Vec<Value> = settings
        .get("ignored")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let issues = qc_settings::filter_issues(all_issues, &ignored);
    let ignored_count = all_issue_count.saturating_sub(issues.len());
    let repeatability =
        repeatability::aggregate_repeatability(&root).map_err(map_store_error)?;
    let notes = collect_report_notes(&root)?;
    let generated_at = chrono::Local::now()
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();

    let frames = summary.get("frames");
    let measurements = summary.get("measurements");
    let missing = summary.get("missing");
    let mut kind_counts: BTreeMap<String, usize> = BTreeMap::new();
    for issue in &issues {
        *kind_counts.entry(issue.kind.clone()).or_insert(0) += 1;
    }
    let kind_items = if kind_counts.is_empty() {
        "<span class=\"muted\">无</span>".to_string()
    } else {
        kind_counts
            .iter()
            .map(|(kind, count)| {
                format!(
                    "<span class=\"badge\">{}: {}</span>",
                    esc_str(kind),
                    count
                )
            })
            .collect::<String>()
    };
    let qc_rows: String = issues
        .iter()
        .map(|issue| {
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"num\">{}</td><td>{}</td><td>{}</td></tr>",
                esc_str(&issue.series),
                esc_str(&issue.frame),
                esc_str(&issue.vertebra),
                esc_str(&issue.kind),
                qc_report_number_f64(issue.value, 2),
                esc_str(&issue.reference),
                esc_str(&issue.message),
            )
        })
        .collect();
    let qc_table = if qc_rows.is_empty() {
        "<p class=\"muted\">未发现可疑记录。</p>".to_string()
    } else {
        format!(
            "<table><thead><tr><th>序列</th><th>帧</th><th>椎体</th><th>类型</th><th>值</th><th>参考</th><th>说明</th></tr></thead><tbody>{qc_rows}</tbody></table>"
        )
    };

    let repeat_summary = repeatability.get("summary");
    let by_vertebra = repeatability.get("by_vertebra");
    let repeat_summary_rows = [
        ("涉及帧数", esc_value(json_field(repeat_summary, "frames"))),
        ("盲标副本数", esc_value(json_field(repeat_summary, "repeats"))),
        ("可比对配对数", esc_value(json_field(repeat_summary, "pairs"))),
        (
            "重复中缺失",
            esc_value(json_field(repeat_summary, "missing_in_repeat")),
        ),
        (
            "主标注中缺失",
            esc_value(json_field(repeat_summary, "missing_in_primary")),
        ),
        (
            "方向符号不符",
            esc_value(json_field(repeat_summary, "sign_mismatch")),
        ),
        (
            "距离均值 (px)",
            qc_report_number(
                json_field(json_field(repeat_summary, "distance"), "mean"),
                2,
            ),
        ),
        (
            "距离最大 (px)",
            qc_report_number(
                json_field(json_field(repeat_summary, "distance"), "max"),
                2,
            ),
        ),
        (
            "角度差均值 (°)",
            qc_report_number(
                json_field(json_field(repeat_summary, "angle"), "mean"),
                2,
            ),
        ),
        (
            "角度差最大 (°)",
            qc_report_number(
                json_field(json_field(repeat_summary, "angle"), "max"),
                2,
            ),
        ),
        (
            "面积比均值",
            qc_report_number(
                json_field(json_field(repeat_summary, "area_ratio"), "mean"),
                3,
            ),
        ),
    ]
    .iter()
    .map(|(label, value)| {
        format!(
            "<tr><th>{}</th><td>{}</td></tr>",
            esc_str(label),
            value
        )
    })
    .collect::<String>();

    let vertebra_rows = VERTEBRAE
        .iter()
        .map(|vertebra| {
            let entry = by_vertebra
                .and_then(|value| value.get(*vertebra));
            let pairs = entry
                .and_then(|value| value.get("pairs"))
                .cloned()
                .unwrap_or_else(|| json!(0));
            let sign_mismatch = entry
                .and_then(|value| value.get("sign_mismatch"))
                .cloned()
                .unwrap_or_else(|| json!(0));
            let distance_mean = entry
                .and_then(|value| value.get("distance"))
                .and_then(|value| value.get("mean"));
            let distance_std = entry
                .and_then(|value| value.get("distance"))
                .and_then(|value| value.get("std"));
            let angle_mean = entry
                .and_then(|value| value.get("angle"))
                .and_then(|value| value.get("mean"));
            let angle_max = entry
                .and_then(|value| value.get("angle"))
                .and_then(|value| value.get("max"));
            let area_mean = entry
                .and_then(|value| value.get("area_ratio"))
                .and_then(|value| value.get("mean"));
            format!(
                "<tr><td>{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td></tr>",
                esc_str(vertebra),
                esc_value(Some(&pairs)),
                esc_value(Some(&sign_mismatch)),
                qc_report_number(distance_mean, 2),
                qc_report_number(distance_std, 2),
                qc_report_number(angle_mean, 2),
                qc_report_number(angle_max, 2),
                qc_report_number(area_mean, 3),
            )
        })
        .collect::<String>();

    let note_rows: String = notes
        .iter()
        .map(|row| {
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc_str(&row.series),
                esc_str(&row.frame),
                esc_str(&row.vertebra),
                esc_str(row.kind),
                esc_str(&row.review_state),
                esc_str(&row.note),
            )
        })
        .collect();
    let notes_section = if notes.is_empty() {
        String::new()
    } else {
        format!(
            "<section class=\"card\"><h2>备注记录</h2><table><thead><tr><th>序列</th><th>帧</th><th>椎体</th><th>类型</th><th>状态</th><th>备注</th></tr></thead><tbody>{note_rows}</tbody></table></section>"
        )
    };
    let ignored_note = if ignored_count > 0 {
        format!(
            "<p class=\"muted\">已按保存的 QC 规则忽略 {ignored_count} 条。</p>"
        )
    } else {
        String::new()
    };
    let title = format!("LumbarLabel 质控报告 · {root_name}");
    let data_root_text = data_root_of(state).to_string_lossy().into_owned();
    let frames_value = |key: &str| esc_value(json_field(frames, key));
    let measurements_value = |key: &str| esc_value(json_field(measurements, key));
    let missing_value = |key: &str| esc_value(json_field(missing, key));

    let mut html_text = String::new();
    html_text.push_str("<!doctype html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    html_text.push_str(&format!("<title>{}</title>\n", esc_str(&title)));
    html_text.push_str("<style>\n");
    html_text.push_str(QC_REPORT_CSS);
    html_text.push_str("\n</style>\n</head>\n<body>\n<main>\n<header>\n");
    html_text.push_str(&format!("<h1>{}</h1>\n", esc_str(&title)));
    html_text.push_str("<div class=\"meta\">\n");
    html_text.push_str(&format!(
        "<span>生成时间：{}</span>\n",
        esc_str(&generated_at)
    ));
    html_text.push_str(&format!(
        "<span>数据根：{}</span>\n",
        esc_str(&data_root_text)
    ));
    html_text.push_str(&format!(
        "<span>对象：{}</span>\n",
        esc_str(&root_name)
    ));
    html_text.push_str("</div>\n</header>\n<section class=\"card\">\n<h2>帧统计</h2>\n<div class=\"stats\">\n");
    for (label, key) in [
        ("总帧数", "total"),
        ("已确认", "confirmed"),
        ("部分标注", "partial"),
        ("草稿", "draft"),
        ("未标注", "none"),
        ("含 AI 草稿帧", "with_ai_drafts"),
    ] {
        html_text.push_str(&format!(
            "<div class=\"stat\"><div class=\"label\">{label}</div><div class=\"value\">{}</div></div>\n",
            frames_value(key)
        ));
    }
    html_text.push_str("</div>\n<table><thead><tr><th>记录类型</th><th>总数</th><th>已确认</th><th>草稿</th><th>AI 草稿</th></tr></thead>\n<tbody>\n");
    html_text.push_str(&format!(
        "<tr><td>测量</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td></tr>\n",
        measurements_value("total"),
        measurements_value("confirmed"),
        measurements_value("draft"),
        measurements_value("ai_drafts"),
    ));
    html_text.push_str(&format!(
        "<tr><td>缺失记录</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td></tr>\n",
        missing_value("total"),
        missing_value("confirmed"),
        missing_value("draft"),
        missing_value("ai_drafts"),
    ));
    html_text.push_str("</tbody></table>\n</section>\n<section class=\"card\">\n<h2>QC 可疑记录</h2>\n");
    html_text.push_str(&format!("<p>共 {} 条可疑记录。</p>\n", issues.len()));
    html_text.push_str(&ignored_note);
    html_text.push_str(&format!(
        "<div class=\"badges\">按类型：{kind_items}</div>\n"
    ));
    html_text.push_str(&qc_table);
    html_text.push_str("\n</section>\n<section class=\"card\">\n<h2>盲标重复性</h2>\n");
    html_text.push_str(&format!(
        "<table><tbody>{repeat_summary_rows}</tbody></table>\n"
    ));
    html_text.push_str("<h2 style=\"margin-top:18px\">按椎体汇总</h2>\n<table><thead><tr><th>椎体</th><th>配对数</th><th>符号不符</th><th>距离均值 (px)</th><th>距离标准差</th><th>角度差均值 (°)</th><th>角度差最大 (°)</th><th>面积比均值</th></tr></thead>\n");
    html_text.push_str(&format!("<tbody>{vertebra_rows}</tbody></table>\n</section>\n"));
    html_text.push_str(&notes_section);
    html_text.push('\n');
    html_text.push_str("<p class=\"footnote\">说明：本报告仅统计主标注（frames）的帧与记录状态、QC 可疑记录及盲标重复性对比；不包含盲标副本写入导出，也不会修改任何标注或影像文件。</p>\n</main>\n</body>\n</html>\n");

    let filename = export_history::export_filename(&root_name, "qc_report", false);
    export_history::append_entry(
        &root_name,
        "qc_report",
        &filename,
        false,
        None,
        None,
        None,
    );
    Ok(BinaryResponse::new(html_text.into_bytes(), "text/html; charset=utf-8")
        .with_header("Content-Disposition", content_disposition(&filename))
        .with_header("Cache-Control", "no-store"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumbarlabel_core::models::{Measurement, MissingRecord, Transform};
    use lumbarlabel_core::series::Branch;
    use std::io::Read;
    use std::sync::Mutex;

    

    struct EnvRestore {
        saved: Vec<(String, Option<std::ffi::OsString>)>,
    }

    impl EnvRestore {
        fn new() -> Self {
            Self { saved: Vec::new() }
        }
        fn set(&mut self, key: &str, value: &str) {
            if !self.saved.iter().any(|(name, _)| name == key) {
                self.saved.push((key.to_string(), std::env::var_os(key)));
            }
            std::env::set_var(key, value);
        }
        fn remove(&mut self, key: &str) {
            if !self.saved.iter().any(|(name, _)| name == key) {
                self.saved.push((key.to_string(), std::env::var_os(key)));
            }
            std::env::remove_var(key);
        }
    }

    impl Drop for EnvRestore {
        fn drop(&mut self) {
            for (key, value) in self.saved.drain(..).rev() {
                match value {
                    Some(saved) => std::env::set_var(&key, saved),
                    None => std::env::remove_var(&key),
                }
            }
        }
    }

    fn write_image(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let image = image::RgbImage::from_pixel(160, 120, image::Rgb([120, 130, 140]));
        image::DynamicImage::ImageRgb8(image).save(path).unwrap();
    }

    fn measurement(
        vertebra: &str,
        angle: f64,
        review_state: &str,
        source: &str,
        cx: f64,
    ) -> Measurement {
        let mut item = Measurement::new(
            vertebra,
            vec![
                [cx - 10.0, 50.0],
                [cx + 10.0, 50.0],
                [cx + 10.0, 70.0],
                [cx - 10.0, 70.0],
            ],
            [cx, 60.0],
            angle,
            1,
            400.0,
        );
        item.source = source.to_string();
        item.review_state = review_state.to_string();
        item.edge_score = Some(0.9);
        item
    }

    fn annotate(session: &mut Session, image: &Path, m: Measurement) {
        session.open_image(image, 160, 120);
        session.add_measurement(m).unwrap();
    }

    fn build_subject(data_root: &Path) -> PathBuf {
        let root = data_root.join("0001");
        let low = root.join("low_dose");
        let high = root.join("high_dose");
        for name in ["f1.jpg", "f2.jpg", "f3.jpg", "f4.jpg"] {
            write_image(&low.join(name));
        }
        write_image(&high.join("R01.jpg"));

        let mut session = Session::new(&root).unwrap();
        let f1 = low.join("f1.jpg");
        let f2 = low.join("f2.jpg");
        let f3 = low.join("f3.jpg");

        // f1: manual + AI drafts, plus a draft missing with script note.
        session.open_image(&f1, 160, 120);
        let mut l2 = measurement("L2", 4.0, "draft", "manual", 80.0);
        l2.transform = Some(Transform::new(80.0, 60.0, 1.25, 0.0));
        l2.edge_score = Some(0.876543);
        l2.template_version = 4;
        l2.template_source = "D01.jpg".to_string();
        session.add_measurement(l2).unwrap();
        let l3 = measurement("L3", 8.0, "draft", "llm", 90.0);
        session.add_measurement(l3).unwrap();
        let mut missing = MissingRecord::new("L4");
        missing.reason = "occluded".to_string();
        missing.note = "<script>alert(1)</script>".to_string();
        missing.source = "llm".to_string();
        missing.review_state = "draft".to_string();
        session.mark_missing(missing).unwrap();

        // f2 confirmed reference (QC baseline).
        annotate(&mut session, &f2, measurement("L2", 0.0, "confirmed", "template", 80.0));
        // f3 confirmed large angle jump + low edge score.
        let mut f3_measurement = measurement("L2", 70.0, "confirmed", "template", 80.0);
        f3_measurement.edge_score = Some(0.1);
        annotate(&mut session, &f3, f3_measurement);

        // Repeat R2 on f1.
        session.open_repeat(&f1, "R2", 160, 120).unwrap();
        let mut rep = measurement("L2", 5.5, "draft", "llm:repeat", 83.0);
        rep.review_state = "draft".to_string();
        session.add_measurement(rep).unwrap();

        // Branch metadata.
        let mut meta = session.series_meta_for("low_dose").clone();
        meta.branches
            .push(Branch::new("flexion", "outbound", "f1", "f3"));
        session.save_series_meta(&meta).unwrap();
        root
    }

    fn query(pairs: &[(&str, &str)]) -> Query {
        let mut map = Query::new();
        for (key, value) in pairs {
            map.entry((*key).to_string())
                .or_default()
                .push((*value).to_string());
        }
        map
    }

    fn test_state() -> (tempfile::TempDir, EnvRestore, ApiState, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let mut env = EnvRestore::new();
        env.set(
            "LUMBARLABEL_CONFIG_DIR",
            &temp.path().join("config").to_string_lossy(),
        );
        env.remove("LUMBARLABEL_ALLOW_ANY_PATH");
        let data_root = temp.path().join("data");
        let root = build_subject(&data_root);
        let data_root_text = data_root.to_string_lossy().into_owned();
        let state = ApiState::new(Some(&data_root_text), None);
        (temp, env, state, root)
    }

    #[test]
    fn review_queue_qc_repeats_and_compare() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let (_temp, _env, state, _root) = test_state();

        // Review queue subject view.
        let queue = review_queue_payload(&state, &query(&[("subject", "0001")])).unwrap();
        assert_eq!(queue["subject"], "0001");
        assert_eq!(queue["total"], 3);
        assert_eq!(queue["count"], 3);
        assert_eq!(queue["counts"]["all"], 3);
        assert_eq!(queue["counts"]["ai_drafts"], 2);
        assert_eq!(queue["counts"]["manual_drafts"], 1);
        assert_eq!(queue["counts"]["missing_drafts"], 1);
        assert_eq!(queue["counts"]["frames"], 1);
        let items = queue["items"].as_array().unwrap();
        let keys: Vec<_> = items
            .iter()
            .map(|item| {
                (
                    item["vertebra"].as_str().unwrap().to_string(),
                    item["record_type"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert_eq!(
            keys,
            vec![
                ("L2".to_string(), "measurement".to_string()),
                ("L3".to_string(), "measurement".to_string()),
                ("L4".to_string(), "missing".to_string()),
            ]
        );
        assert_eq!(items[0]["lam"], 1.25);
        assert_eq!(items[0]["centroid"], json!([80.0, 60.0]));
        assert_eq!(items[0]["ai"], false);
        assert_eq!(items[2]["note"], "<script>alert(1)</script>");
        assert_eq!(items[2]["ai"], true);

        // kind filter applied before pagination; counts remain full total.
        let ai = review_queue_payload(
            &state,
            &query(&[("subject", "0001"), ("kind", "ai"), ("limit", "1")]),
        )
        .unwrap();
        assert_eq!(ai["counts"]["all"], 3);
        assert_eq!(ai["total"], 2);
        assert_eq!(ai["count"], 1);
        assert_eq!(ai["truncated"], true);
        assert_eq!(ai["items"][0]["ai"], true);

        // Pagination and series filter.
        let page = review_queue_payload(
            &state,
            &query(&[("subject", "0001"), ("limit", "2"), ("offset", "2")]),
        )
        .unwrap();
        assert_eq!(page["count"], 1);
        assert_eq!(page["offset"], 2);
        assert_eq!(page["truncated"], false);
        let high = review_queue_payload(
            &state,
            &query(&[("subject", "0001"), ("series", "high_dose")]),
        )
        .unwrap();
        assert_eq!(high["total"], 0);
        assert_eq!(high["counts"]["all"], 0);

        // Repeat scope only scans the repeat file, not primary drafts.
        let repeat_queue = review_queue_payload(
            &state,
            &query(&[("subject", "0001"), ("repeat", "R2")]),
        )
        .unwrap();
        assert_eq!(repeat_queue["total"], 1);
        assert_eq!(repeat_queue["items"][0]["source"], "llm:repeat");
        assert_eq!(repeat_queue["items"][0]["frame"], "f1.jpg");

        // Global queue.
        let global = review_queue_payload(&state, &Query::new()).unwrap();
        assert!(global["subject"].is_null());
        assert_eq!(global["total"], 3);

        // Parameter validation.
        let err = review_queue_payload(&state, &query(&[("kind", "bogus")])).unwrap_err();
        assert_eq!(err.status, 400);
        let err = review_queue_payload(&state, &query(&[("repeat", "R2")])).unwrap_err();
        assert_eq!(err.status, 400);
        for pairs in [
            vec![("limit", "2001")],
            vec![("limit", "0")],
            vec![("offset", "-1")],
            vec![("limit", "abc")],
        ] {
            let result = review_queue_payload(&state, &query(&pairs));
            assert!(result.is_err(), "expected error for {pairs:?}");
            assert_eq!(result.unwrap_err().status, 400);
        }

        // QC payload with thresholds and ignored rules.
        let qc_result = qc_payload(&state, &query(&[("subject", "0001")])).unwrap();
        assert!(qc_result["total"].as_u64().unwrap() >= 1);
        assert_eq!(qc_result["count"], qc_result["total"]);
        assert_eq!(qc_result["truncated"], false);
        assert!(qc_result.get("ignored_count").is_none());
        assert!(qc_result["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "angle_jump" && issue["frame"] == "f3.jpg"));
        let limited = qc_payload(
            &state,
            &query(&[("subject", "0001"), ("limit", "1")]),
        )
        .unwrap();
        assert_eq!(limited["total"], qc_result["total"]);
        assert_eq!(limited["issues"].as_array().unwrap().len(), 1);
        assert_eq!(limited["truncated"], qc_result["total"].as_u64().unwrap() > 1);
        let filtered = qc_payload(
            &state,
            &query(&[("subject", "0001"), ("series", "high_dose")]),
        )
        .unwrap();
        assert_eq!(filtered["total"], 0);
        // Repeat QC scans only repeat annotations (no angle jump there).
        let repeat_qc = qc_payload(
            &state,
            &query(&[("subject", "0001"), ("repeat", "R2")]),
        )
        .unwrap();
        assert_eq!(repeat_qc["total"], 0);
        assert_eq!(
            qc_payload(&state, &query(&[("subject", "0001"), ("limit", "5001")]))
                .unwrap_err()
                .status,
            400
        );
        assert_eq!(
            qc_payload(&state, &query(&[("subject", "0001"), ("repeat", "R[2]")]))
                .unwrap_err()
                .status,
            400
        );

        // Ignore rules hide matching issues and report ignored_count.
        let issue = qc_result["issues"][0].clone();
        qc_settings::add_ignored_fields(
            &state.data_root().join("0001"),
            issue["series"].as_str().unwrap(),
            issue["frame"].as_str().unwrap(),
            issue["vertebra"].as_str().unwrap(),
            issue["kind"].as_str().unwrap(),
            Some("reviewed"),
        )
        .unwrap();
        let after_ignore = qc_payload(&state, &query(&[("subject", "0001")])).unwrap();
        assert_eq!(after_ignore["ignored_count"], 1);
        assert_eq!(
            after_ignore["total"].as_u64().unwrap(),
            qc_result["total"].as_u64().unwrap() - 1
        );

        // Repeats list.
        let repeats = repeats_payload(
            &state,
            &query(&[("subject", "0001"), ("series", "low_dose"), ("frame", "f1.jpg")]),
        )
        .unwrap();
        assert_eq!(repeats, json!({
            "subject": "0001",
            "series": "low_dose",
            "frame": "f1.jpg",
            "repeat_ids": ["R2"],
        }));

        // Compare existing repeat, missing repeat, allow_empty, invalid ids.
        let base = [
            ("subject", "0001"),
            ("series", "low_dose"),
            ("frame", "f1.jpg"),
        ];
        let mut compare_query = base.to_vec();
        compare_query.push(("repeat", "R2"));
        let compare = repeat_compare_payload(&state, &query(&compare_query)).unwrap();
        assert_eq!(compare["summary"]["n"], 1);
        let row = compare["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["vertebra"] == "L2")
            .unwrap();
        assert_eq!(row["status"], "both");
        assert!(row["distance_px"].as_f64().unwrap() > 0.0);

        let mut missing_query = base.to_vec();
        missing_query.push(("repeat", "R99"));
        assert_eq!(
            repeat_compare_payload(&state, &query(&missing_query))
                .unwrap_err()
                .status,
            404
        );
        missing_query.push(("allow_empty", "1"));
        let empty = repeat_compare_payload(&state, &query(&missing_query)).unwrap();
        assert!(empty["summary"]["missing_in_repeat"].as_u64().unwrap() >= 1);
        for bad in ["bad/id", "   ", "R99*"] {
            let mut bad_query = base.to_vec();
            bad_query.push(("repeat", bad));
            bad_query.push(("allow_empty", "1"));
            assert_eq!(
                repeat_compare_payload(&state, &query(&bad_query))
                    .unwrap_err()
                    .status,
                400
            );
        }

        // Aggregate.
        let aggregate =
            repeat_aggregate_payload(&state, &query(&[("subject", "0001")])).unwrap();
        assert_eq!(aggregate["summary"]["frames"], 1);
        assert_eq!(aggregate["summary"]["repeats"], 1);
        assert_eq!(aggregate["summary"]["pairs"], 1);
        assert_eq!(aggregate["rows"][0]["repeat"], "R2");
    }

    #[test]
    fn export_summary_zip_history_and_qc_report() {
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let (_temp, _env, state, root) = test_state();

        // Export summary full + scoped + invalid.
        let full =
            export_summary_payload(&state, &query(&[("subject", "0001")])).unwrap();
        assert_eq!(full["subject"], "0001");
        assert_eq!(full["frames"]["total"], 5);
        assert_eq!(full["measurements"]["total"], 4);
        assert_eq!(full["missing"]["total"], 1);
        assert_eq!(full["drafts_total"], 3);
        assert_eq!(full["ai_drafts_total"], 2);
        assert!(full.get("scope").is_none());
        let scoped = export_summary_payload(
            &state,
            &query(&[
                ("subject", "0001"),
                ("series", "low_dose"),
                ("frame_start", "f2.jpg"),
                ("frame_end", "f3.jpg"),
            ]),
        )
        .unwrap();
        assert_eq!(scoped["frames"]["total"], 2);
        assert_eq!(
            scoped["scope"],
            json!({"series": "low_dose", "frame_start": "f2.jpg", "frame_end": "f3.jpg"})
        );
        assert_eq!(
            export_summary_payload(
                &state,
                &query(&[
                    ("subject", "0001"),
                    ("series", "low_dose"),
                    ("frame_start", "f3.jpg"),
                    ("frame_end", "f2.jpg"),
                ]),
            )
            .unwrap_err()
            .status,
            400
        );
        // Invalid series is a scope error (Python ValueError -> 400).
        assert_eq!(
            export_summary_payload(
                &state,
                &query(&[("subject", "0001"), ("series", "missing")]),
            )
            .unwrap_err()
            .status,
            400
        );

        // History starts empty and validates limit.
        let history = export_history_payload(&state, &Query::new()).unwrap();
        assert_eq!(history, json!({"entries": [], "total": 0}));
        assert_eq!(
            export_history_payload(&state, &query(&[("limit", "0")]))
                .unwrap_err()
                .status,
            400
        );
        assert_eq!(
            export_history_payload(&state, &query(&[("limit", "101")]))
                .unwrap_err()
                .status,
            400
        );

        // CSV export zip + history metadata.
        let csv_zip = export_response(
            &state,
            &query(&[
                ("subject", "0001"),
                ("format", "csv"),
                ("series", "low_dose"),
                ("frame_start", "f2.jpg"),
                ("frame_end", "f3.jpg"),
            ]),
        )
        .unwrap();
        assert_eq!(csv_zip.content_type, "application/zip");
        let headers: BTreeMap<String, String> = csv_zip.headers.iter().cloned().collect();
        assert_eq!(
            headers.get("Content-Disposition").map(String::as_str),
            Some("attachment; filename=\"0001_measurements.csv.zip\"")
        );
        assert_eq!(
            headers.get("Cache-Control").map(String::as_str),
            Some("no-store")
        );
        let cursor = Cursor::new(csv_zip.bytes.clone());
        let mut archive = zip::ZipArchive::new(cursor).unwrap();
        let names: Vec<String> = archive.file_names().map(str::to_string).collect();
        assert_eq!(names, vec!["annotations.csv"]);
        let mut csv_text = String::new();
        archive
            .by_name("annotations.csv")
            .unwrap()
            .read_to_string(&mut csv_text)
            .unwrap();
        assert_eq!(csv_text.lines().count(), 3); // header + f2/f3 rows

        let history =
            export_history_payload(&state, &query(&[("subject", "0001")])).unwrap();
        assert_eq!(history["total"], 1);
        let entry = &history["entries"][0];
        assert_eq!(entry["format"], "csv");
        assert_eq!(entry["filename"], "0001_measurements.csv.zip");
        assert_eq!(entry["confirmed_only"], false);
        assert_eq!(entry["series"], "low_dose");
        assert_eq!(entry["frame_start"], "f2.jpg");
        assert_eq!(entry["frame_end"], "f3.jpg");
        assert!(entry["id"].as_str().is_some_and(|value| !value.is_empty()));
        assert!(entry["created_at"].as_str().is_some_and(|value| !value.is_empty()));

        // Labelme / branches / all confirmed-only naming + zip structure.
        let expected = [
            ("labelme", "0001_confirmed_labelme.zip"),
            ("branches", "0001_confirmed_branches.csv.zip"),
            ("all", "0001_confirmed_all.zip"),
        ];
        for (format_name, filename) in expected {
            let response = export_response(
                &state,
                &query(&[
                    ("subject", "0001"),
                    ("format", format_name),
                    ("confirmed_only", "1"),
                ]),
            )
            .unwrap();
            let headers: BTreeMap<String, String> = response.headers.iter().cloned().collect();
            assert_eq!(
                headers.get("Content-Disposition").map(String::as_str),
                Some(format!("attachment; filename=\"{filename}\"").as_str())
            );
            let cursor = Cursor::new(response.bytes);
            let archive = zip::ZipArchive::new(cursor).unwrap();
            let names: BTreeSet<String> =
                archive.file_names().map(str::to_string).collect();
            match format_name {
                "labelme" => {
                    assert!(names.contains("labelme/low_dose/f2.json"));
                    assert!(names.contains("labelme/low_dose/f3.json"));
                    assert!(!names.contains("labelme/low_dose/f1.json"));
                }
                "branches" => {
                    assert_eq!(
                        names,
                        ["branch_u.csv", "branches.csv"]
                            .into_iter()
                            .map(str::to_string)
                            .collect()
                    );
                }
                _ => {
                    assert!(names.contains("annotations.csv"));
                    assert!(names.contains("branches.csv"));
                    assert!(names.contains("branch_u.csv"));
                    assert!(names.contains("summary.json"));
                    assert!(names.iter().any(|name| name.starts_with("labelme/")));
                }
            }
            let latest = export_history_payload(
                &state,
                &query(&[("subject", "0001"), ("limit", "1")]),
            )
            .unwrap();
            assert_eq!(latest["entries"][0]["format"], format_name);
            assert_eq!(latest["entries"][0]["filename"], filename);
            assert_eq!(latest["entries"][0]["confirmed_only"], true);
        }
        let history_before_failure =
            export_history_payload(&state, &Query::new()).unwrap()["total"]
                .as_u64()
                .unwrap();
        assert_eq!(history_before_failure, 4);

        // Invalid scope format error: 400 and no history entry.
        let err = export_response(
            &state,
            &query(&[
                ("subject", "0001"),
                ("format", "csv"),
                ("series", "low_dose"),
                ("frame_start", "f3.jpg"),
                ("frame_end", "f2.jpg"),
            ]),
        )
        .unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.message, "导出范围无效");
        // Invalid format error: 400.
        let err = export_response(
            &state,
            &query(&[("subject", "0001"), ("format", "bogus")]),
        )
        .unwrap_err();
        assert_eq!(err.status, 400);
        assert!(err.message.contains("invalid format"));
        assert_eq!(
            export_history_payload(&state, &Query::new()).unwrap()["total"],
            4
        );

        // Ignore one QC rule so the report shows the ignored-rule note while
        // still containing the remaining angle_jump issue.
        qc_settings::add_ignored_fields(
            &root,
            "low_dose",
            "f3.jpg",
            "L2",
            "low_edge_score",
            Some("reviewed"),
        )
        .unwrap();

        // QC report ignores scope filters and records full-subject history.
        let before_files: BTreeMap<String, Vec<u8>> = fs::read_dir(root.join(".anno"))
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().is_file())
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    fs::read(entry.path()).unwrap(),
                )
            })
            .collect();
        let token_before = std::env::var_os("LUMBARLABEL_API_TOKEN");
        std::env::set_var("LUMBARLABEL_API_TOKEN", "TOP-SECRET-TOKEN");
        let report = qc_report_response(
            &state,
            &query(&[
                ("subject", "0001"),
                ("series", "low_dose"),
                ("frame_start", "f9.jpg"),
                ("confirmed_only", "1"),
            ]),
        )
        .unwrap();
        match token_before {
            Some(value) => std::env::set_var("LUMBARLABEL_API_TOKEN", value),
            None => std::env::remove_var("LUMBARLABEL_API_TOKEN"),
        }
        assert_eq!(report.content_type, "text/html; charset=utf-8");
        let headers: BTreeMap<String, String> = report.headers.iter().cloned().collect();
        assert_eq!(
            headers.get("Content-Disposition").map(String::as_str),
            Some("attachment; filename=\"0001_qc_report.html\"")
        );
        assert_eq!(
            headers.get("Cache-Control").map(String::as_str),
            Some("no-store")
        );
        let html = String::from_utf8(report.bytes).unwrap();
        assert!(html.contains("LumbarLabel 质控报告 · 0001"));
        assert!(html.contains("生成时间"));
        assert!(html.contains("帧统计"));
        assert!(html.contains("总帧数"));
        assert!(html.contains("含 AI 草稿帧"));
        assert!(html.contains("QC 可疑记录"));
        assert!(html.contains("angle_jump"));
        assert!(html.contains("盲标重复性"));
        assert!(html.contains("按椎体汇总"));
        assert!(html.contains("仅统计主标注"));
        assert!(html.contains("不包含盲标副本"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(!html.contains("TOP-SECRET-TOKEN"));
        // Full stats despite scoped/invalid scope query (includes high_dose).
        assert!(html.contains("<div class=\"value\">5</div>"));
        assert!(html.contains("已按保存的 QC 规则忽略 1 条。"));
        // Match Python's report template line layout exactly.
        assert!(
            html.contains(
                "<p class=\"muted\">已按保存的 QC 规则忽略 1 条。</p><div class=\"badges\">按类型："
            ),
            "{html}"
        );
        let after_files: BTreeMap<String, Vec<u8>> = fs::read_dir(root.join(".anno"))
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().is_file())
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    fs::read(entry.path()).unwrap(),
                )
            })
            .collect();
        assert_eq!(before_files, after_files);

        let latest = export_history_payload(
            &state,
            &query(&[("subject", "0001"), ("limit", "1")]),
        )
        .unwrap();
        assert_eq!(latest["entries"][0]["format"], "qc_report");
        assert_eq!(latest["entries"][0]["filename"], "0001_qc_report.html");
        assert_eq!(latest["entries"][0]["confirmed_only"], false);
        assert!(latest["entries"][0]["series"].is_null());
        assert!(latest["entries"][0]["frame_start"].is_null());
        assert!(latest["entries"][0]["frame_end"].is_null());
    }
    #[test]
    fn qc_report_without_notes_or_ignored_keeps_python_line_layout() {
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let mut env = EnvRestore::new();
        env.set(
            "LUMBARLABEL_CONFIG_DIR",
            &temp.path().join("config").to_string_lossy(),
        );
        env.remove("LUMBARLABEL_ALLOW_ANY_PATH");
        let data_root = temp.path().join("data");
        fs::create_dir_all(data_root.join("0001")).unwrap();
        let data_root_text = data_root.to_string_lossy().into_owned();
        let state = ApiState::new(Some(&data_root_text), None);
        let report = qc_report_response(
            &state,
            &query(&[("subject", "0001")]),
        )
        .unwrap();
        let html = String::from_utf8(report.bytes).unwrap();
        assert!(html.contains(
            "<p>共 0 条可疑记录。</p>\n<div class=\"badges\">按类型：<span class=\"muted\">无</span></div>\n<p class=\"muted\">未发现可疑记录。</p>\n</section>"
        ), "{html}");
        // No notes section: Python emits a blank line before the footnote.
        assert!(
            html.contains("</section>\n\n<p class=\"footnote\">"),
            "{html}"
        );
    }

}
