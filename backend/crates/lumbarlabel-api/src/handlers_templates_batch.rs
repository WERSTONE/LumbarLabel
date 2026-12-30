//! Template editing plus batch-apply and carry-forward endpoints.
//!
//! Faithful port of `src/lumbarlabel/api/handlers_templates_batch.py`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use lumbarlabel_core::geometry;
use lumbarlabel_core::models::{
    frame_status, FrameAnnotation, Measurement, Template, Transform, VERTEBRAE,
};
use lumbarlabel_core::paths::resolve_subject as core_resolve_subject;
use lumbarlabel_core::series::{resolve_frame, resolve_series, Series};
use lumbarlabel_core::session::Session;
use lumbarlabel_core::store::{file_lock, SubjectStore};
use serde_json::{json, Map, Value};

use crate::common::{
    body_bool, body_required_int, body_required_str, map_path_error, map_store_error,
    parse_arc_indices, parse_contour, parse_repeat, query_value, require_vertebra, ApiError,
    ApiResult, Body, Query,
};
use crate::frame_store::{
    frame_detail_payload, repeat_payload_fields, template_summary_payload, templates_payload,
    LoadedFrame,
};
use crate::history::{capture_history_files, FileSnapshot};
use crate::state::ApiState;

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

fn path_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn resolve_subject_for(state: &ApiState, subject: &str) -> ApiResult<PathBuf> {
    core_resolve_subject(subject, Some(&state.data_root())).map_err(map_path_error)
}

fn resolve_series_checked(root: &Path, series: &str) -> ApiResult<Series> {
    match resolve_series(root, series) {
        Ok(entry) => Ok(entry),
        Err(message) => {
            // Python raises FileNotFoundError when no series exist, and
            // ValueError for unknown/ambiguous series names.
            if message.starts_with("no image series found") {
                Err(ApiError::not_found(message.clone(), message))
            } else {
                Err(ApiError::bad_request(message.clone(), message))
            }
        }
    }
}

fn resolve_frame_checked(series: &Series, frame: &str) -> ApiResult<PathBuf> {
    match resolve_frame(series, frame) {
        Ok(path) => Ok(path),
        Err(message) => {
            // Missing frame is FileNotFoundError; ambiguous stem is ValueError.
            if message.starts_with("frame not found") {
                Err(ApiError::not_found(message.clone(), message))
            } else {
                Err(ApiError::bad_request(message.clone(), message))
            }
        }
    }
}

fn load_frame_checked(
    state: &ApiState,
    subject: &str,
    series: &str,
    frame: &str,
    repeat: Option<&str>,
) -> ApiResult<LoadedFrame> {
    let root = resolve_subject_for(state, subject)?;
    let entry = resolve_series_checked(&root, series)?;
    let image_path = resolve_frame_checked(&entry, frame)?;
    let mut session = Session::new(&root).map_err(map_store_error)?;
    let (width_u, height_u) = image::image_dimensions(&image_path).map_err(|err| {
        ApiError::internal(
            "无法读取图像尺寸",
            format!("{}: {err}", image_path.display()),
        )
    })?;
    let width = width_u as i32;
    let height = height_u as i32;
    let annotation = match repeat {
        Some(repeat_id) => session
            .open_repeat(&image_path, repeat_id, width, height)
            .map_err(map_store_error)?,
        None => session.open_image(&image_path, width, height),
    };
    Ok(LoadedFrame {
        root,
        series: entry,
        image_path,
        session,
        annotation,
        width,
        height,
    })
}

fn frame_history_paths(
    session: &Session,
    image: &Path,
    repeat: Option<&str>,
) -> ApiResult<Vec<PathBuf>> {
    match repeat {
        Some(repeat_id) => Ok(vec![session
            .store
            .repeat_path(image, repeat_id)
            .map_err(map_store_error)?]),
        None => Ok(vec![session.store.frame_path(image)]),
    }
}

fn norm_source(source: &str) -> String {
    source
        .replace('\\', "/")
        .trim_matches('/')
        .to_string()
}

fn template_matches_source(item: &Template, source_key: &str) -> bool {
    let item_key = norm_source(&item.source_image);
    if item_key == source_key {
        return true;
    }
    let item_name = Path::new(&item_key)
        .file_name()
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_default();
    let source_name = Path::new(source_key)
        .file_name()
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_default();
    item_name == source_name
}

fn python_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                "int"
            } else {
                "float"
            }
        }
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// Python-ish `repr` for error detail strings.
fn py_repr(value: &Value) -> String {
    match value {
        Value::String(text) => format!("'{text}'"),
        other => other.to_string(),
    }
}

fn normalize_sign(raw: Option<&Value>, default: i32, context: &str) -> ApiResult<i32> {
    let Some(value) = raw else {
        return Ok(default);
    };
    if value.is_null() {
        return Ok(default);
    }
    let prefix = if context.is_empty() {
        String::new()
    } else {
        format!("{context}: ")
    };
    let err = || {
        ApiError::bad_request(
            format!("{prefix}sign must be +1 or -1"),
            format!("{prefix}sign must be +1 or -1"),
        )
    };
    let parsed: i64 = match value {
        Value::Bool(flag) => {
            if *flag {
                1
            } else {
                0
            }
        }
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                value
            } else if let Some(value) = number.as_u64() {
                value as i64
            } else if let Some(value) = number.as_f64() {
                if !value.is_finite() {
                    return Err(err());
                }
                value.trunc() as i64
            } else {
                return Err(err());
            }
        }
        Value::String(text) => text.trim().parse::<i64>().map_err(|_| err())?,
        Value::Null | Value::Array(_) | Value::Object(_) => return Err(err()),
    };
    if parsed != -1 && parsed != 1 {
        return Err(err());
    }
    Ok(parsed as i32)
}

fn roundtrip_transform(value: &Transform) -> ApiResult<Transform> {
    Transform::from_dict(&value.to_value())
        .map_err(|err| ApiError::internal("failed to copy transform", err))
}

// ---------------------------------------------------------------------------
// Template listing / saving / deleting / importing
// ---------------------------------------------------------------------------

pub fn templates_get_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let root = resolve_subject_for(state, &subject)?;
    let session = Session::new(&root).map_err(map_store_error)?;
    Ok(json!({
        "subject": path_name(&root),
        "templates": templates_payload(&session),
    }))
}

/// Parse the optional `vertebrae` selection (defaults to all protocol levels).
pub fn parse_template_levels(body: &Body) -> ApiResult<Vec<String>> {
    let Some(raw) = body.get("vertebrae") else {
        return Ok(VERTEBRAE.iter().map(|level| (*level).to_string()).collect());
    };
    if raw.is_null() {
        return Ok(VERTEBRAE.iter().map(|level| (*level).to_string()).collect());
    }
    let Some(items) = raw.as_array() else {
        return Err(ApiError::bad_request(
            "field 'vertebrae' must be a list of vertebra names",
            format!("got {}", python_type_name(raw)),
        ));
    };
    let mut levels: Vec<String> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let Some(level) = item.as_str() else {
            return Err(ApiError::bad_request(
                format!("vertebrae[{index}] must be a string"),
                format!("got {}", py_repr(item)),
            ));
        };
        if !VERTEBRAE.contains(&level) {
            return Err(ApiError::bad_request(
                format!("unknown vertebra: {}", py_repr(item)),
                format!("available: {}", VERTEBRAE.join(", ")),
            ));
        }
        if !levels.iter().any(|existing| existing == level) {
            levels.push(level.to_string());
        }
    }
    Ok(levels)
}

pub fn import_variants_into_target<F>(
    state: &ApiState,
    target_root: &Path,
    target_session: &mut Session,
    levels: &[String],
    mut source_provider: F,
    overwrite_existing: bool,
    history_label: &str,
) -> ApiResult<(Map<String, Value>, Vec<Value>)>
where
    F: FnMut(&str) -> (Vec<Template>, Option<Template>),
{
    let mut imported: Map<String, Value> = Map::new();
    let mut skipped: Vec<Value> = Vec::new();
    let mut history_before: Option<Vec<FileSnapshot>> = None;
    let mut wrote_any = false;

    for level in levels {
        let (mut source_variants, source_active) = source_provider(level.as_str());
        if source_variants.is_empty() {
            if let Some(active) = &source_active {
                source_variants = vec![active.clone()];
            }
        }
        source_variants.sort_by_key(|item| item.version);
        if source_variants.is_empty() {
            skipped.push(json!({
                "vertebra": level,
                "source_image": "",
                "reason": "no_source_template",
            }));
            continue;
        }

        let mut target_variants_before = target_session.template_variants_for(level);
        if target_variants_before.is_empty() {
            if let Some(active) = target_session.template(level) {
                target_variants_before = vec![active.clone()];
            }
        }
        let had_templates = !target_variants_before.is_empty();
        let original_active = target_session.template(level).cloned();
        let mut existing_by_key: HashMap<String, Template> = HashMap::new();
        for item in &target_variants_before {
            existing_by_key.insert(norm_source(&item.source_image), item.clone());
        }
        let mut imported_entries: Vec<Value> = Vec::new();
        let mut saved_pairs: Vec<(Template, Template)> = Vec::new();
        let mut saved_active: Option<Template> = None;
        let mut level_wrote = false;
        let source_active_key = source_active
            .as_ref()
            .map(|item| norm_source(&item.source_image));

        for src_template in &source_variants {
            let src_key = norm_source(&src_template.source_image);
            let existing = existing_by_key.get(&src_key).cloned();
            if existing.is_some() && !overwrite_existing {
                skipped.push(json!({
                    "vertebra": level,
                    "source_image": src_template.source_image,
                    "reason": "source_exists",
                }));
                continue;
            }
            let new_template = Template::from_dict(level, &src_template.to_value())
                .map_err(|err| {
                    ApiError::bad_request(format!("failed to load template: {err}"), err)
                })?;
            if let Some(ref existing) = existing {
                if existing.source_image != new_template.source_image {
                    // Let save_template replace the normalized match in place
                    // instead of appending a duplicate variant.
                    if let Some(items) = target_session.template_variants.get_mut(level) {
                        if let Some(item) = items
                            .iter_mut()
                            .find(|item| item.source_image == existing.source_image)
                        {
                            item.source_image = new_template.source_image.clone();
                        }
                    }
                }
            }
            if history_before.is_none() {
                history_before = Some(capture_history_files(&[
                    target_session.store.templates_path(),
                ])?);
            }
            let saved = target_session
                .save_template_owned(new_template)
                .map_err(map_store_error)?;
            wrote_any = true;
            level_wrote = true;
            imported_entries.push(json!({
                "version": saved.version,
                "source_image": saved.source_image,
            }));
            saved_pairs.push((src_template.clone(), saved.clone()));
            if let Some(active) = &source_active {
                if source_active_key.as_deref() == Some(src_key.as_str())
                    && src_template.version == active.version
                {
                    saved_active = Some(saved.clone());
                }
            }
            existing_by_key.insert(src_key, saved);
        }

        if !imported_entries.is_empty() {
            imported.insert(level.clone(), Value::Array(imported_entries));
        }

        if level_wrote {
            let mut active_changed = false;
            if !had_templates {
                if let Some(active) = &source_active {
                    let mut chosen = saved_active.clone();
                    if chosen.is_none() {
                        let active_key = norm_source(&active.source_image);
                        for (src_template, saved) in &saved_pairs {
                            if norm_source(&src_template.source_image) == active_key {
                                chosen = Some(saved.clone());
                                break;
                            }
                        }
                    }
                    if let Some(chosen) = chosen {
                        target_session.templates.insert(level.clone(), chosen);
                        active_changed = true;
                    }
                }
            } else if let Some(original_active) = &original_active {
                let active_key = norm_source(&original_active.source_image);
                let variants = target_session.template_variants_for(level);
                let mut desired: Option<Template> = None;
                for item in &variants {
                    if item.source_image == original_active.source_image
                        && norm_source(&item.source_image) == active_key
                    {
                        desired = Some(item.clone());
                        break;
                    }
                }
                if desired.is_none() {
                    for item in &variants {
                        if norm_source(&item.source_image) == active_key {
                            desired = Some(item.clone());
                            break;
                        }
                    }
                }
                if let Some(desired) = desired {
                    let same = target_session
                        .template(level)
                        .map(|current| current == &desired)
                        .unwrap_or(false);
                    if !same {
                        target_session.templates.insert(level.clone(), desired);
                        active_changed = true;
                    }
                }
            }
            if active_changed {
                target_session.persist_templates().map_err(map_store_error)?;
            }
        }
    }

    if wrote_any {
        let before = history_before.expect("history snapshot captured before writes");
        state.record_history(target_root, history_label, before, None, None)?;
    }
    Ok((imported, skipped))
}

pub fn import_templates_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let source_subject = body_required_str(body, "source_subject")?;
    let levels = parse_template_levels(body)?;
    let overwrite_existing = body_bool(body, "overwrite_existing", false)?;

    let _guard = state
        .mutation_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let target_root = resolve_subject_for(state, &subject)?;
    let source_root = resolve_subject_for(state, &source_subject)?;
    if target_root == source_root {
        return Err(ApiError::bad_request(
            "source and target subject must differ",
            format!("both resolve to {}", target_root.display()),
        ));
    }
    let source_session = Session::new(&source_root).map_err(map_store_error)?;
    let mut target_session = Session::new(&target_root).map_err(map_store_error)?;

    let mut source_provider = |level: &str| {
        (
            source_session.template_variants_for(level),
            source_session.template(level).cloned(),
        )
    };
    let (imported, skipped) = import_variants_into_target(
        state,
        &target_root,
        &mut target_session,
        &levels,
        &mut source_provider,
        overwrite_existing,
        &format!("导入模板（来自 {}）", path_name(&source_root)),
    )?;

    Ok(json!({
        "ok": true,
        "subject": path_name(&target_root),
        "source_subject": path_name(&source_root),
        "imported": Value::Object(imported),
        "skipped": Value::Array(skipped),
        "templates": templates_payload(&target_session),
    }))
}

pub fn save_template_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let frame = body_required_str(body, "frame")?;
    let vertebra = require_vertebra(body, "vertebra")?;
    let points = parse_contour(body.get("contour"))?;
    let indices = parse_arc_indices(body.get("arc_indices"), points.len())?;
    let long_arc = body_bool(body, "long_arc", false)?;
    let sign_raw = body.get("sign");

    let _guard = state
        .mutation_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let root = resolve_subject_for(state, &subject)?;
    let entry = resolve_series_checked(&root, &series)?;
    let image_path = resolve_frame_checked(&entry, &frame)?;
    let mut session = Session::new(&root).map_err(map_store_error)?;
    let default_sign = session
        .template(&vertebra)
        .map(|item| item.endplate.sign)
        .unwrap_or(1);
    let sign = normalize_sign(sign_raw, default_sign, "template")?;
    let ordered = geometry::arc_indices_points(
        &points,
        indices[0] as i64,
        indices[1] as i64,
        long_arc,
    )
    .map_err(|err| {
        ApiError::bad_request(
            format!("invalid endplate arc: {err}"),
            err.to_string(),
        )
    })?;
    if ordered.len() < 2 {
        return Err(ApiError::bad_request(
            "endplate arc is too short",
            format!("resolved arc indices: {ordered:?}"),
        ));
    }
    let source_image = session.store.rel(&image_path);
    let template = Template::build(
        &vertebra,
        &points,
        &ordered,
        &source_image,
        sign,
        2.0,
    )
    .map_err(|err| {
        ApiError::bad_request(
            format!("failed to build template: {err}"),
            err.to_string(),
        )
    })?;
    let history_before = capture_history_files(&[session.store.templates_path()])?;
    let saved = session
        .save_template_owned(template)
        .map_err(map_store_error)?;
    state.record_history(
        &root,
        &format!("保存 {vertebra} 模板"),
        history_before,
        None,
        None,
    )?;
    let summary = template_summary_payload(&saved, true);
    Ok(json!({
        "ok": true,
        "subject": path_name(&root),
        "series": entry.name,
        "frame": path_name(&image_path),
        "vertebra": vertebra,
        "template": summary,
        "templates": templates_payload(&session),
    }))
}

pub fn delete_template_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let vertebra = require_vertebra(body, "vertebra")?;
    let source_image = body_required_str(body, "source_image")?;

    let _guard = state
        .mutation_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let root = resolve_subject_for(state, &subject)?;
    let mut session = Session::new(&root).map_err(map_store_error)?;
    let mut variants = session.template_variants_for(&vertebra);
    if variants.is_empty() {
        if let Some(active) = session.template(&vertebra) {
            variants = vec![active.clone()];
        }
    }
    let mut matched = variants
        .iter()
        .find(|item| item.source_image == source_image)
        .cloned();
    if matched.is_none() {
        let key = norm_source(&source_image);
        let mut candidates: Vec<Template> = variants
            .iter()
            .filter(|item| norm_source(&item.source_image) == key)
            .cloned()
            .collect();
        if candidates.is_empty() {
            candidates = variants
                .iter()
                .filter(|item| template_matches_source(item, &key))
                .cloned()
                .collect();
        }
        if candidates.len() == 1 {
            matched = Some(candidates[0].clone());
        } else if candidates.len() > 1 {
            let matches: Vec<Value> = candidates
                .iter()
                .map(|item| Value::String(item.source_image.clone()))
                .collect();
            return Err(ApiError::bad_request(
                format!("{vertebra}: ambiguous template source"),
                format!("matches: {matches:?}"),
            ));
        }
    }
    let Some(matched) = matched else {
        let available: Vec<Value> = variants
            .iter()
            .map(|item| {
                json!({
                    "version": item.version,
                    "source_image": item.source_image,
                })
            })
            .collect();
        return Err(ApiError::new(
            404,
            format!("{vertebra}: template variant not found"),
            format!(
                "source_image={source_image:?}; available={available:?}"
            ),
        ));
    };
    let history_before = capture_history_files(&[session.store.templates_path()])?;
    session
        .delete_template(&vertebra, Some(&matched.source_image))
        .map_err(map_store_error)?;
    state.record_history(
        &root,
        &format!("删除 {vertebra} 模板"),
        history_before,
        None,
        None,
    )?;
    Ok(json!({
        "ok": true,
        "subject": path_name(&root),
        "vertebra": vertebra,
        "deleted": matched.source_image,
        "templates": templates_payload(&session),
    }))
}

// ---------------------------------------------------------------------------
// Batch preview / apply
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn write_batch_draft(
    store: &SubjectStore,
    repeat: Option<&str>,
    level: &str,
    template: &Template,
    image: &Path,
    target: &mut FrameAnnotation,
    placement: &Transform,
    overwrite: bool,
    created: &mut usize,
    overwritten: &mut usize,
    failed: &mut usize,
) -> bool {
    let mut measurement = Measurement::from_template(template, placement);
    measurement.review_state = "draft".to_string();
    target
        .vertebrae
        .insert(level.to_string(), measurement);
    let result = match repeat {
        Some(repeat_id) => store.save_repeat_locked(image, repeat_id, target),
        None => store.save_frame_locked(image, target),
    };
    if result.is_err() {
        *failed += 1;
        return false;
    }
    if overwrite {
        *overwritten += 1;
    } else {
        *created += 1;
    }
    true
}

pub fn batch_preview_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let frame = body_required_str(body, "frame")?;
    let vertebra = require_vertebra(body, "vertebra")?;
    let count = body_required_int(body, "count")?;
    if !(1..=50).contains(&count) {
        return Err(ApiError::bad_request(
            "field 'count' must be between 1 and 50",
            format!("got {count}"),
        ));
    }
    let repeat = parse_repeat(body.get("repeat"), "field 'repeat'")?;
    let all_templates = body_bool(body, "all_templates", false)?;
    let overwrite_drafts = body_bool(body, "overwrite_drafts", false)?;

    let LoadedFrame {
        root,
        series: entry,
        image_path,
        session,
        width,
        height,
        ..
    } = load_frame_checked(state, &subject, &series, &frame, repeat.as_deref())?;

    let levels: Vec<String> = if all_templates {
        let items: Vec<String> = VERTEBRAE
            .iter()
            .filter(|level| session.template(level).is_some())
            .map(|level| (*level).to_string())
            .collect();
        if items.is_empty() {
            return Err(ApiError::bad_request(
                "no active templates available",
                "create at least one template before batch applying",
            ));
        }
        items
    } else {
        if session.template(&vertebra).is_none() {
            return Err(ApiError::bad_request(
                format!("{vertebra} has no active template"),
                "create or select a template first",
            ));
        }
        vec![vertebra]
    };

    let current_index = entry
        .images
        .iter()
        .position(|image| image == &image_path)
        .ok_or_else(|| ApiError::internal("frame not in series", path_name(&image_path)))?;
    let start = current_index + 1;
    let end = (start + count as usize).min(entry.images.len());
    let target_images: Vec<PathBuf> = if start >= entry.images.len() {
        Vec::new()
    } else {
        entry.images[start..end].to_vec()
    };

    let mut frames: Vec<Value> = Vec::new();
    let mut total_planned = 0usize;
    let mut total_overwritten = 0usize;
    let mut total_skipped = 0usize;

    for image in &target_images {
        let mut target = match repeat.as_deref() {
            Some(repeat_id) => session
                .store
                .load_repeat(image, repeat_id, width, height)
                .map_err(map_store_error)?,
            None => session.store.load_frame(image, width, height),
        };
        if target.width <= 0 {
            target.width = width;
        }
        if target.height <= 0 {
            target.height = height;
        }
        let mut planned: Vec<Value> = Vec::new();
        let mut overwritten: Vec<Value> = Vec::new();
        let mut skipped: Vec<Value> = Vec::new();
        for level in &levels {
            if let Some(measurement) = target.vertebrae.get(level) {
                if measurement.review_state == "confirmed" {
                    skipped.push(json!({"vertebra": level, "reason": "confirmed"}));
                    continue;
                }
                if overwrite_drafts {
                    overwritten.push(Value::String(level.clone()));
                    continue;
                }
                skipped.push(json!({"vertebra": level, "reason": "existing"}));
                continue;
            }
            if let Some(record) = target.missing.get(level) {
                let reason = if record.review_state == "confirmed" {
                    "confirmed"
                } else {
                    "missing"
                };
                skipped.push(json!({"vertebra": level, "reason": reason}));
                continue;
            }
            planned.push(Value::String(level.clone()));
        }
        total_planned += planned.len();
        total_overwritten += overwritten.len();
        total_skipped += skipped.len();
        let index = entry
            .images
            .iter()
            .position(|item| item == image)
            .map(|position| position + 1)
            .unwrap_or(0);
        frames.push(json!({
            "frame": path_name(image),
            "index": index,
            "planned": planned,
            "overwritten": overwritten,
            "skipped": skipped,
        }));
    }

    Ok(json!({
        "ok": true,
        "subject": path_name(&root),
        "series": entry.name,
        "frame": path_name(&image_path),
        "repeat": repeat,
        "count_requested": count,
        "count_actual": target_images.len(),
        "all_templates": all_templates,
        "overwrite_drafts": overwrite_drafts,
        "vertebrae": levels,
        "frames": frames,
        "total_planned": total_planned,
        "total_overwritten": total_overwritten,
        "total_skipped": total_skipped,
    }))
}

pub fn batch_apply_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let frame = body_required_str(body, "frame")?;
    let vertebra = require_vertebra(body, "vertebra")?;
    let count = body_required_int(body, "count")?;
    if count <= 0 {
        return Err(ApiError::bad_request(
            "field 'count' must be > 0",
            format!("got {count}"),
        ));
    }
    let repeat = parse_repeat(body.get("repeat"), "field 'repeat'")?;
    let all_templates = body_bool(body, "all_templates", false)?;
    let overwrite_drafts = body_bool(body, "overwrite_drafts", false)?;

    let _guard = state
        .mutation_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let LoadedFrame {
        root,
        series: entry,
        image_path,
        session,
        annotation,
        width,
        height,
    } = load_frame_checked(state, &subject, &series, &frame, repeat.as_deref())?;

    let levels: Vec<String> = if all_templates {
        let items: Vec<String> = VERTEBRAE
            .iter()
            .filter(|level| session.template(level).is_some())
            .map(|level| (*level).to_string())
            .collect();
        if items.is_empty() {
            return Err(ApiError::bad_request(
                "no active templates available",
                "create at least one template before batch applying",
            ));
        }
        items
    } else {
        if session.template(&vertebra).is_none() {
            return Err(ApiError::bad_request(
                format!("{vertebra} has no active template"),
                "create or select a template first",
            ));
        }
        vec![vertebra.clone()]
    };

    let current_index = entry
        .images
        .iter()
        .position(|image| image == &image_path)
        .ok_or_else(|| ApiError::internal("frame not in series", path_name(&image_path)))?;
    let start = current_index + 1;
    let end = (start + count as usize).min(entry.images.len());
    let target_images: Vec<PathBuf> = if start >= entry.images.len() {
        Vec::new()
    } else {
        entry.images[start..end].to_vec()
    };

    let mut history_paths: Vec<PathBuf> = Vec::new();
    let mut target_paths: Vec<PathBuf> = Vec::new();
    for image in &target_images {
        history_paths.extend(frame_history_paths(
            &session,
            image,
            repeat.as_deref(),
        )?);
        let path = match repeat.as_deref() {
            Some(repeat_id) => session
                .store
                .repeat_path(image, repeat_id)
                .map_err(map_store_error)?,
            None => session.store.frame_path(image),
        };
        target_paths.push(path);
    }

    let mut _locks = Vec::with_capacity(target_paths.len());
    for path in &target_paths {
        _locks.push(file_lock(path).map_err(map_store_error)?);
    }
    let history_before = capture_history_files(&history_paths)?;

    let load_target_frame = |image: &Path| -> ApiResult<FrameAnnotation> {
        let mut target = match repeat.as_deref() {
            Some(repeat_id) => session
                .store
                .load_repeat(image, repeat_id, width, height)
                .map_err(map_store_error)?,
            None => session.store.load_frame(image, width, height),
        };
        if target.width <= 0 {
            target.width = width;
        }
        if target.height <= 0 {
            target.height = height;
        }
        Ok(target)
    };

    let mut total_created = 0usize;
    let mut total_overwritten = 0usize;
    let mut total_skipped = 0usize;
    let mut total_failed = 0usize;
    let mut all_anchors: Vec<String> = Vec::new();
    let mut by_vertebra: Map<String, Value> = Map::new();

    for level in &levels {
        let template = session
            .template(level)
            .cloned()
            .ok_or_else(|| ApiError::bad_request(format!("{level} has no active template"), ""))?;
        let mut seed: Option<Transform> = None;
        if let Some(current_measurement) = annotation.vertebrae.get(level) {
            if let Some(transform) = &current_measurement.transform {
                seed = Some(roundtrip_transform(transform)?);
            }
        }
        if seed.is_none() && current_index > 0 {
            let previous_image = entry.images[current_index - 1].clone();
            let previous_frame = load_target_frame(&previous_image)?;
            if let Some(previous_measurement) = previous_frame.vertebrae.get(level) {
                if let Some(transform) = &previous_measurement.transform {
                    seed = Some(roundtrip_transform(transform)?);
                }
            }
        }
        let mut seed = seed.unwrap_or_else(|| {
            Transform::new(width as f64 * 0.5, height as f64 * 0.5, 1.0, 0.0)
        });

        let mut target_frames: Vec<(PathBuf, FrameAnnotation)> =
            Vec::with_capacity(target_images.len());
        for image in &target_images {
            target_frames.push((image.clone(), load_target_frame(image)?));
        }

        let mut created = 0usize;
        let mut overwritten = 0usize;
        let mut skipped = 0usize;
        let mut failed = 0usize;
        let mut anchor_names: Vec<String> = Vec::new();
        let mut pending: Vec<(usize, PathBuf, FrameAnnotation, bool)> = Vec::new();
        let mut aborted = false;
        let mut seed_pos: i64 = -1;

        for (target_index, (image, target)) in target_frames.into_iter().enumerate() {
            if target.missing.contains_key(level) {
                skipped += 1;
                continue;
            }
            let existing = target.vertebrae.get(level);
            if let Some(existing) = existing {
                let is_confirmed = existing.review_state == "confirmed";
                let transform = existing.transform.clone();
                if !is_confirmed {
                    if overwrite_drafts {
                        pending.push((target_index, image, target, true));
                    } else {
                        skipped += 1;
                    }
                    continue;
                }
                skipped += 1;
                if let Some(transform) = transform {
                    let anchor_transform = roundtrip_transform(&transform)?;
                    let span = target_index as f64 - seed_pos as f64;
                    for (pindex, pimage, pframe, poverwrite) in pending.iter_mut() {
                        let step = (*pindex as f64 - seed_pos as f64) / span;
                        let placement = seed.interpolate(&anchor_transform, step);
                        if !write_batch_draft(
                            &session.store,
                            repeat.as_deref(),
                            level,
                            &template,
                            pimage,
                            pframe,
                            &placement,
                            *poverwrite,
                            &mut created,
                            &mut overwritten,
                            &mut failed,
                        ) {
                            aborted = true;
                            break;
                        }
                    }
                    pending.clear();
                    if aborted {
                        break;
                    }
                    anchor_names.push(path_name(&image));
                    seed = anchor_transform;
                    seed_pos = target_index as i64;
                }
                continue;
            }
            pending.push((target_index, image, target, false));
        }

        if !aborted {
            for (_pindex, pimage, pframe, poverwrite) in pending.iter_mut() {
                let placement = roundtrip_transform(&seed)?;
                if !write_batch_draft(
                    &session.store,
                    repeat.as_deref(),
                    level,
                    &template,
                    pimage,
                    pframe,
                    &placement,
                    *poverwrite,
                    &mut created,
                    &mut overwritten,
                    &mut failed,
                ) {
                    break;
                }
            }
        }

        by_vertebra.insert(
            level.clone(),
            json!({
                "created": created,
                "overwritten": overwritten,
                "skipped": skipped,
                "failed": failed,
                "anchors": anchor_names,
            }),
        );
        total_created += created;
        total_overwritten += overwritten;
        total_skipped += skipped;
        total_failed += failed;
        for anchor in anchor_names {
            if !all_anchors.iter().any(|item| item == &anchor) {
                all_anchors.push(anchor);
            }
        }
    }

    let history_label = if all_templates {
        "批量应用全部模板".to_string()
    } else {
        format!("批量应用 {vertebra}")
    };
    state.record_history(
        &root,
        &history_label,
        history_before,
        Some(entry.name.clone()),
        Some(path_name(&image_path)),
    )?;
    drop(_locks);

    let detail = frame_detail_payload(&annotation, &session, &image_path);
    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert("subject".to_string(), Value::String(path_name(&root)));
    payload.insert("series".to_string(), Value::String(entry.name.clone()));
    payload.insert("frame".to_string(), detail);
    payload.insert("vertebra".to_string(), Value::String(vertebra));
    payload.insert(
        "vertebrae".to_string(),
        Value::Array(levels.iter().map(|l| Value::String(l.clone())).collect()),
    );
    payload.insert("all_templates".to_string(), Value::Bool(all_templates));
    payload.insert(
        "overwrite_drafts".to_string(),
        Value::Bool(overwrite_drafts),
    );
    payload.insert("count".to_string(), json!(count));
    payload.insert(
        "targets".to_string(),
        Value::Array(
            target_images
                .iter()
                .map(|image| Value::String(path_name(image)))
                .collect(),
        ),
    );
    payload.insert("created".to_string(), json!(total_created));
    payload.insert("overwritten".to_string(), json!(total_overwritten));
    payload.insert("total_overwritten".to_string(), json!(total_overwritten));
    payload.insert("skipped".to_string(), json!(total_skipped));
    payload.insert("failed".to_string(), json!(total_failed));
    payload.insert(
        "anchors".to_string(),
        Value::Array(all_anchors.into_iter().map(Value::String).collect()),
    );
    payload.insert("by_vertebra".to_string(), Value::Object(by_vertebra));
    payload.insert(
        "frame_status".to_string(),
        Value::String(frame_status(&annotation).to_string()),
    );
    for (key, value) in repeat_payload_fields(&session) {
        payload.insert(key, value);
    }
    Ok(Value::Object(payload))
}

// ---------------------------------------------------------------------------
// Carry-forward
// ---------------------------------------------------------------------------

pub fn carry_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let frame = body_required_str(body, "frame")?;
    let repeat = parse_repeat(body.get("repeat"), "field 'repeat'")?;

    let _guard = state
        .mutation_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let LoadedFrame {
        root,
        series: entry,
        image_path,
        mut session,
        annotation,
        width,
        height,
    } = load_frame_checked(state, &subject, &series, &frame, repeat.as_deref())?;

    let history_before =
        capture_history_files(&frame_history_paths(&session, &image_path, repeat.as_deref())?)?;
    let current_index = entry
        .images
        .iter()
        .position(|image| image == &image_path)
        .ok_or_else(|| ApiError::internal("frame not in series", path_name(&image_path)))?;

    let mut copies: Vec<(String, Measurement)> = Vec::new();
    let mut skipped = 0usize;
    let mut previous_name: Option<String> = None;
    if current_index > 0 {
        let previous_image = entry.images[current_index - 1].clone();
        previous_name = Some(path_name(&previous_image));
        let previous_frame = match repeat.as_deref() {
            Some(repeat_id) => session
                .store
                .load_repeat(&previous_image, repeat_id, width, height)
                .map_err(map_store_error)?,
            None => session
                .store
                .load_frame(&previous_image, width, height),
        };
        for vertebra in VERTEBRAE {
            let Some(source) = previous_frame.vertebrae.get(vertebra) else {
                continue;
            };
            if annotation.vertebrae.contains_key(vertebra)
                || annotation.missing.contains_key(vertebra)
            {
                skipped += 1;
                continue;
            }
            let mut copied = Measurement::from_dict(vertebra, &source.to_value())
                .map_err(|err| ApiError::internal("failed to copy measurement", err))?;
            copied.review_state = "draft".to_string();
            copied.source = "carry".to_string();
            copies.push((vertebra.to_string(), copied));
        }
    }
    let copied_levels: Vec<String> = copies.iter().map(|(level, _)| level.clone()).collect();
    if !copies.is_empty() {
        session
            .save_frame_transactionally(|frame| {
                for (level, measurement) in copies {
                    frame.vertebrae.insert(level, measurement);
                }
                Ok(())
            })
            .map_err(map_store_error)?;
        state.record_history(
            &root,
            "沿用上一帧",
            history_before,
            Some(entry.name.clone()),
            Some(path_name(&image_path)),
        )?;
    }

    let detail = frame_detail_payload(&session.frame, &session, &image_path);
    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert("subject".to_string(), Value::String(path_name(&root)));
    payload.insert("series".to_string(), Value::String(entry.name.clone()));
    payload.insert(
        "previous_frame".to_string(),
        match previous_name {
            Some(name) => Value::String(name),
            None => Value::Null,
        },
    );
    payload.insert(
        "copied".to_string(),
        Value::Array(copied_levels.iter().cloned().map(Value::String).collect()),
    );
    payload.insert("created".to_string(), json!(copied_levels.len()));
    payload.insert("skipped".to_string(), json!(skipped));
    payload.insert("frame".to_string(), detail);
    payload.insert(
        "frame_status".to_string(),
        Value::String(frame_status(&session.frame).to_string()),
    );
    for (key, value) in repeat_payload_fields(&session) {
        payload.insert(key, value);
    }
    Ok(Value::Object(payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::parse_query;
    use lumbarlabel_core::app_settings::config_dir;
    use lumbarlabel_core::models::MissingRecord;
    use std::sync::Mutex;

    

    struct EnvGuard {
        previous: Option<String>,
    }

    impl EnvGuard {
        fn set_config(path: &Path) -> Self {
            let previous = std::env::var("LUMBARLABEL_CONFIG_DIR").ok();
            std::env::set_var("LUMBARLABEL_CONFIG_DIR", path);
            Self { previous }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var("LUMBARLABEL_CONFIG_DIR", value),
                None => std::env::remove_var("LUMBARLABEL_CONFIG_DIR"),
            }
        }
    }

    fn make_image(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let image = image::RgbImage::from_pixel(160, 120, image::Rgb([20, 30, 40]));
        image.save(path).unwrap();
    }

    fn subject(data_root: &Path, name: &str) -> PathBuf {
        let root = data_root.join(name);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn state_for(data_root: &Path) -> ApiState {
        ApiState::new(Some(&data_root.to_string_lossy()), None)
    }

    fn save_template(
        root: &Path,
        vertebra: &str,
        source: &str,
        sign: i32,
    ) -> Template {
        let mut session = Session::new(root).unwrap();
        let template = Template::build(
            vertebra,
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            source,
            sign,
            2.0,
        )
        .unwrap();
        session.save_template_owned(template).unwrap()
    }

    fn save_draft(
        root: &Path,
        image: &Path,
        vertebra: &str,
        review_state: &str,
    ) {
        let mut session = Session::new(root).unwrap();
        session.open_image(image, 160, 120);
        let template = session.template(vertebra).unwrap().clone();
        let mut measurement = Measurement::from_template(
            &template,
            &Transform::new(70.0, 50.0, 0.8, 0.0),
        );
        measurement.review_state = review_state.to_string();
        measurement.source = "human".to_string();
        session.add_measurement(measurement).unwrap();
    }

    fn mark_missing(root: &Path, image: &Path, vertebra: &str, review_state: &str) {
        let mut session = Session::new(root).unwrap();
        session.open_image(image, 160, 120);
        let mut record = MissingRecord::new(vertebra);
        record.review_state = review_state.to_string();
        session.mark_missing(record).unwrap();
    }

    fn body(value: Value) -> Body {
        value.as_object().unwrap().clone()
    }

    fn query(pairs: &[(&str, &str)]) -> Query {
        let raw = pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        parse_query(Some(&raw))
    }

    #[test]
    fn templates_get_save_delete_and_validation() {
        let _env_lock = crate::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let _env = EnvGuard::set_config(&temp.path().join("config"));
        let data_root = temp.path().join("data");
        std::fs::create_dir_all(&data_root).unwrap();
        let root = subject(&data_root, "0001");
        make_image(&root.join("高剂量X线").join("R01.jpg"));
        let state = state_for(&data_root);

        let missing_query = templates_get_payload(&state, &Query::new()).unwrap_err();
        assert_eq!(missing_query.status, 400);

        let created = save_template_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "vertebra": "L1",
                "contour": [[20,20],[60,20],[80,20],[80,80],[20,80]],
                "arc_indices": [0,2],
                "long_arc": false,
                "sign": -1,
            })),
        )
        .unwrap();
        assert_eq!(created["ok"], true);
        assert_eq!(created["template"]["version"], 1);
        assert_eq!(created["template"]["source_image"], "高剂量X线/R01.jpg");
        assert_eq!(created["template"]["active"], true);
        assert_eq!(created["template"]["sign"], -1);
        assert_eq!(created["template"]["bbox"], json!([20.0, 20.0, 80.0, 80.0]));
        assert_eq!(created["templates"]["L1"][0]["version"], 1);

        let updated = save_template_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "vertebra": "L1",
                "contour": [[20,20],[60,20],[80,20],[80,80],[20,80]],
                "arc_indices": [0,2],
                "long_arc": true,
                "sign": 1,
            })),
        )
        .unwrap();
        assert_eq!(updated["template"]["version"], 2);
        assert_eq!(updated["template"]["endplate"]["arc_indices"], json!([0, 4, 3, 2]));
        assert_eq!(updated["templates"]["L1"].as_array().unwrap().len(), 1);

        let bad_sign = save_template_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "vertebra": "L1",
                "contour": [[20,20],[60,20],[80,20],[80,80],[20,80]],
                "arc_indices": [0,2],
                "sign": 0,
            })),
        )
        .unwrap_err();
        assert_eq!(bad_sign.status, 400);
        let missing_frame = save_template_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "missing.jpg",
                "vertebra": "L1",
                "contour": [[20,20],[60,20],[80,20],[80,80],[20,80]],
                "arc_indices": [0,1],
            })),
        )
        .unwrap_err();
        assert_eq!(missing_frame.status, 404);

        let listed = templates_get_payload(&state, &query(&[("subject", "0001")])).unwrap();
        assert_eq!(listed["subject"], "0001");
        assert_eq!(listed["templates"].as_object().unwrap().len(), 6);
        assert_eq!(listed["templates"]["L1"].as_array().unwrap().len(), 1);
        assert_eq!(listed["templates"]["L2"], json!([]));

        let deleted = delete_template_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "vertebra": "L1",
                "source_image": "高剂量X线/R01.jpg",
            })),
        )
        .unwrap();
        assert_eq!(deleted["deleted"], "高剂量X线/R01.jpg");
        assert_eq!(deleted["templates"]["L1"], json!([]));
        let again = delete_template_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "vertebra": "L1",
                "source_image": "高剂量X线/R01.jpg",
            })),
        )
        .unwrap_err();
        assert_eq!(again.status, 404);
        let history = state.history_summary(&root);
        assert_eq!(history["undo_label"], "删除 L1 模板");
    }

    #[test]
    fn import_templates_versions_active_skipped_and_history() {
        let _env_lock = crate::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let _env = EnvGuard::set_config(&temp.path().join("config"));
        let data_root = temp.path().join("data");
        std::fs::create_dir_all(&data_root).unwrap();
        let source = subject(&data_root, "source");
        let target = subject(&data_root, "target");
        save_template(&source, "L1", "高剂量X线/R01.jpg", 1);
        save_template(&source, "L1", "高剂量X线/R02.jpg", -1);
        save_template(&source, "L2", "高剂量X线/R03.jpg", 1);
        let state = state_for(&data_root);

        let same = import_templates_payload(
            &state,
            &body(json!({"subject": "target", "source_subject": "target"})),
        )
        .unwrap_err();
        assert_eq!(same.status, 400);
        assert_eq!(same.message, "source and target subject must differ");

        let bad_type = import_templates_payload(
            &state,
            &body(json!({"subject": "target", "source_subject": "source", "vertebrae": "L1"})),
        )
        .unwrap_err();
        assert_eq!(bad_type.status, 400);

        let result = import_templates_payload(
            &state,
            &body(json!({"subject": "target", "source_subject": "source"})),
        )
        .unwrap();
        assert_eq!(result["imported"]["L1"][0]["version"], 1);
        assert_eq!(result["imported"]["L1"][1]["version"], 2);
        assert_eq!(result["imported"]["L2"][0]["version"], 1);
        let no_source = result["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["reason"] == "no_source_template")
            .count();
        assert_eq!(no_source, 4);
        let reloaded = Session::new(&target).unwrap();
        assert_eq!(
            reloaded.template("L1").unwrap().source_image,
            "高剂量X线/R02.jpg"
        );
        assert_eq!(reloaded.template("L1").unwrap().version, 2);
        assert_eq!(result["templates"]["L1"][1]["active"], true);
        assert_eq!(state.history_summary(&target)["undo_label"], "导入模板（来自 source）");

        // Second identical import skips everything and stays read-only.
        let before = std::fs::read(reloaded.store.templates_path()).unwrap();
        let second = import_templates_payload(
            &state,
            &body(json!({
                "subject": "target",
                "source_subject": "source",
                "vertebrae": ["L1"],
            })),
        )
        .unwrap();
        assert_eq!(second["imported"], json!({}));
        assert_eq!(
            second["skipped"].as_array().unwrap().iter().filter(|item| item["reason"] == "source_exists").count(),
            2
        );
        assert_eq!(std::fs::read(&reloaded.store.templates_path()).unwrap(), before);

        // Overwrite bumps version and preserves target active variant.
        let overwrite = import_templates_payload(
            &state,
            &body(json!({
                "subject": "target",
                "source_subject": "source",
                "vertebrae": ["L1"],
                "overwrite_existing": true,
            })),
        )
        .unwrap();
        assert_eq!(overwrite["imported"]["L1"][0]["version"], 3);
        assert_eq!(overwrite["imported"]["L1"][1]["version"], 4);
        let reloaded = Session::new(&target).unwrap();
        assert_eq!(reloaded.template_variants_for("L1").len(), 2);
    }

    #[test]
    fn batch_preview_apply_protection_overwrite_and_carry() {
        let _env_lock = crate::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let _env = EnvGuard::set_config(&temp.path().join("config"));
        let data_root = temp.path().join("data");
        std::fs::create_dir_all(&data_root).unwrap();
        let root = subject(&data_root, "0001");
        let mut frames = Vec::new();
        for index in 1..=5 {
            let image = root.join("低剂量X线序列").join(format!("f{index:04}.jpg"));
            make_image(&image);
            frames.push(image);
        }
        save_template(&root, "L1", "低剂量X线序列/f0001.jpg", 1);
        save_template(&root, "L2", "低剂量X线序列/f0001.jpg", 1);
        save_draft(&root, &frames[1], "L1", "confirmed");
        save_draft(&root, &frames[1], "L2", "draft");
        mark_missing(&root, &frames[2], "L1", "confirmed");
        mark_missing(&root, &frames[3], "L1", "draft");
        save_draft(&root, &frames[3], "L2", "confirmed");
        let state = state_for(&data_root);

        let preview_body = body(json!({
            "subject": "0001",
            "series": "低剂量X线序列",
            "frame": "f0001.jpg",
            "vertebra": "L1",
            "count": 4,
            "all_templates": true,
        }));
        let preview = batch_preview_payload(&state, &preview_body).unwrap();
        assert_eq!(preview["count_actual"], 4);
        assert_eq!(preview["vertebrae"], json!(["L1", "L2"]));
        assert_eq!(preview["total_planned"], 3);
        assert_eq!(preview["total_skipped"], 5);
        assert_eq!(preview["frames"][0]["skipped"][0], json!({"vertebra": "L1", "reason": "confirmed"}));
        assert_eq!(preview["frames"][0]["skipped"][1], json!({"vertebra": "L2", "reason": "existing"}));

        let bad_count = batch_preview_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "series": "低剂量X线序列",
                "frame": "f0001.jpg",
                "vertebra": "L1",
                "count": 51,
            })),
        )
        .unwrap_err();
        assert_eq!(bad_count.status, 400);

        let overwrite_body = body(json!({
            "subject": "0001",
            "series": "低剂量X线序列",
            "frame": "f0001.jpg",
            "vertebra": "L1",
            "count": 4,
            "all_templates": true,
            "overwrite_drafts": true,
        }));
        let preview_overwrite = batch_preview_payload(&state, &overwrite_body).unwrap();
        assert_eq!(preview_overwrite["total_planned"], 3);
        assert_eq!(preview_overwrite["total_overwritten"], 1);
        assert_eq!(preview_overwrite["total_skipped"], 4);

        let applied = batch_apply_payload(&state, &overwrite_body).unwrap();
        assert_eq!(applied["created"], 3);
        assert_eq!(applied["overwritten"], 1);
        assert_eq!(applied["total_overwritten"], 1);
        assert_eq!(applied["skipped"], 4);
        assert_eq!(applied["failed"], 0);
        assert_eq!(applied["by_vertebra"]["L2"]["created"], 2);
        assert_eq!(applied["by_vertebra"]["L2"]["overwritten"], 1);
        assert_eq!(
            state.history_summary(&root)["undo_label"],
            "批量应用全部模板"
        );

        // Confirmed and missing records remain untouched.
        let after = Session::new(&root).unwrap();
        let f2 = after.store.load_frame(&frames[1], 160, 120);
        assert_eq!(f2.vertebrae["L1"].review_state, "confirmed");
        assert_eq!(f2.vertebrae["L2"].review_state, "draft");
        assert!((f2.vertebrae["L2"].transform.as_ref().unwrap().cx - 76.6667).abs() < 1e-3);
        let f3 = after.store.load_frame(&frames[2], 160, 120);
        assert_eq!(f3.missing["L1"].review_state, "confirmed");
        assert_eq!(f3.vertebrae["L2"].review_state, "draft");
        let f4 = after.store.load_frame(&frames[3], 160, 120);
        assert_eq!(f4.missing["L1"].review_state, "draft");
        assert_eq!(f4.vertebrae["L2"].review_state, "confirmed");

        // Carry copies previous-frame measurements that are not recorded yet.
        let carry_root = subject(&data_root, "0002");
        let carry_f1 = carry_root.join("低剂量").join("c1.jpg");
        let carry_f2 = carry_root.join("低剂量").join("c2.jpg");
        make_image(&carry_f1);
        make_image(&carry_f2);
        save_template(&carry_root, "L1", "低剂量/c1.jpg", 1);
        save_draft(&carry_root, &carry_f1, "L1", "confirmed");
        let carried = carry_payload(
            &state,
            &body(json!({
                "subject": "0002",
                "series": "低剂量",
                "frame": "c2.jpg",
            })),
        )
        .unwrap();
        assert_eq!(carried["previous_frame"], "c1.jpg");
        assert_eq!(carried["frame"]["vertebrae"]["L1"]["source"], "carry");
        assert_eq!(carried["frame"]["vertebrae"]["L1"]["review_state"], "draft");
        assert_eq!(state.history_summary(&carry_root)["undo_label"], "沿用上一帧");
        let again = carry_payload(
            &state,
            &body(json!({
                "subject": "0002",
                "series": "低剂量",
                "frame": "c2.jpg",
            })),
        )
        .unwrap();
        assert_eq!(again["copied"], json!([]));
        assert_eq!(again["skipped"], 1);

        let first = carry_payload(
            &state,
            &body(json!({
                "subject": "0002",
                "series": "低剂量",
                "frame": "c1.jpg",
            })),
        )
        .unwrap();
        assert_eq!(first["previous_frame"], Value::Null);
        assert_eq!(first["copied"], json!([]));
        assert_eq!(first["created"], 0);
    }

    #[test]
    fn template_library_save_list_import_delete() {
        let _env_lock = crate::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let _env = EnvGuard::set_config(&temp.path().join("config"));
        assert_eq!(config_dir(), temp.path().join("config"));
        let data_root = temp.path().join("data");
        std::fs::create_dir_all(&data_root).unwrap();
        let source = subject(&data_root, "源对象");
        let target = subject(&data_root, "目标对象");
        save_template(&source, "L1", "R01.jpg", 1);
        save_template(&source, "L1", "R02.jpg", -1);
        save_template(&source, "L2", "R03.jpg", 1);
        let state = state_for(&data_root);

        let listed = crate::handlers_template_library::template_library_get_payload(
            &state,
            &Query::new(),
        )
        .unwrap();
        assert_eq!(listed["entries"], json!([]));

        let saved = crate::handlers_template_library::template_library_save_payload(
            &state,
            &body(json!({"subject": "源对象", "name": "  我的模板  ", "vertebrae": ["L1", "L2", "L3"]})),
        )
        .unwrap();
        let entry = &saved["entry"];
        assert_eq!(saved["ok"], true);
        assert_eq!(entry["name"], "我的模板");
        assert_eq!(entry["vertebrae"], json!(["L1", "L2"]));
        assert_eq!(entry["templates"]["L1"][0]["active"], false);
        assert_eq!(entry["templates"]["L1"][1]["active"], true);
        let entry_id = entry["id"].as_str().unwrap().to_string();

        let conflict = crate::handlers_template_library::template_library_save_payload(
            &state,
            &body(json!({"subject": "源对象", "name": "我的模板"})),
        )
        .unwrap_err();
        assert_eq!(conflict.status, 409);

        let validation = crate::handlers_template_library::template_library_save_payload(
            &state,
            &body(json!({"subject": "源对象", "name": "坏", "vertebrae": ["L9"]})),
        )
        .unwrap_err();
        assert_eq!(validation.status, 400);

        let imported = crate::handlers_template_library::template_library_import_payload(
            &state,
            &body(json!({"subject": "目标对象", "entry_id": entry_id})),
        )
        .unwrap();
        assert_eq!(imported["ok"], true);
        assert_eq!(imported["source_subject"], "我的模板");
        assert_eq!(imported["entry_id"], entry_id);
        assert_eq!(imported["imported"]["L1"][0]["version"], 1);
        assert_eq!(imported["imported"]["L1"][1]["version"], 2);
        let target_session = Session::new(&target).unwrap();
        assert_eq!(target_session.template("L1").unwrap().version, 2);
        assert_eq!(target_session.template("L1").unwrap().endplate.sign, -1);
        let missing_entry =
            crate::handlers_template_library::template_library_import_payload(
                &state,
                &body(json!({"subject": "目标对象", "entry_id": "doesnotexist"})),
            )
            .unwrap_err();
        assert_eq!(missing_entry.status, 404);

        let deleted = crate::handlers_template_library::template_library_delete_payload(
            &state,
            &body(json!({"id": entry_id})),
        )
        .unwrap();
        assert_eq!(deleted["entries"], json!([]));
        let missing_delete =
            crate::handlers_template_library::template_library_delete_payload(
                &state,
                &body(json!({"id": entry_id})),
            )
            .unwrap_err();
        assert_eq!(missing_delete.status, 404);
    }
}
