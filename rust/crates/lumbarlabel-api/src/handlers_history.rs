use std::path::{Path, PathBuf};

use lumbarlabel_core::models::FrameAnnotation;
use lumbarlabel_core::paths::resolve_subject;
use lumbarlabel_core::series::scan_subject;
use lumbarlabel_core::session::Session;
use lumbarlabel_core::store::remove_annotation_file;
use serde_json::{json, Map, Value};

use crate::common::{
    body_required_int, body_required_str, map_path_error, map_store_error, parse_repeat, ApiError,
    ApiResult, Body, Query,
};
use crate::history::{
    apply_history_step, capture_history_files, history_log_payload, history_state_payload,
    restore_history_files, snapshots_match, FileSnapshot,
};
use crate::state::ApiState;

pub fn resolve_subject_for(state: &ApiState, subject: &str) -> ApiResult<PathBuf> {
    resolve_subject(subject, Some(&state.data_root())).map_err(map_path_error)
}

pub fn subject_name(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn frame_history_paths(
    session: &Session,
    image_path: &Path,
    repeat: Option<&str>,
) -> ApiResult<Vec<PathBuf>> {
    match repeat {
        Some(repeat_id) => Ok(vec![session
            .store
            .repeat_path(image_path, repeat_id)
            .map_err(map_store_error)?]),
        None => Ok(vec![session.store.frame_path(image_path)]),
    }
}

pub fn repeat_history_paths(root: &Path, repeat: &str) -> Vec<PathBuf> {
    let Ok(session) = Session::new(root) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for series in scan_subject(root) {
        for image in series.images {
            if session.store.list_repeats(&image).iter().any(|id| id == repeat) {
                if let Ok(path) = session.store.repeat_path(&image, repeat) {
                    paths.push(path);
                }
            }
        }
    }
    paths
}

pub fn history_get_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = crate::common::query_value(query, "subject", true, None)?
        .expect("required subject");
    let root = resolve_subject_for(state, &subject)?;
    let mut payload = Map::new();
    payload.insert("subject".to_string(), Value::String(subject_name(&root)));
    if let Value::Object(summary) = state.history_summary(&root) {
        for (key, value) in summary {
            payload.insert(key, value);
        }
    }
    Ok(Value::Object(payload))
}

pub fn history_step_payload(state: &ApiState, body: &Body, direction: &str) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let _lock = state.mutation_lock.lock().unwrap();
    let root = resolve_subject_for(state, &subject)?;
    let (entry, summary) = state.with_history(&root, |history| {
        apply_history_step(history, direction)
    })?;
    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert("subject".to_string(), Value::String(subject_name(&root)));
    payload.insert("action".to_string(), Value::String(entry.label));
    payload.insert("history".to_string(), Value::Object(summary));
    Ok(Value::Object(payload))
}

pub fn history_log_payload_endpoint(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = crate::common::query_value(query, "subject", true, None)?
        .expect("required subject");
    let root = resolve_subject_for(state, &subject)?;
    let log = state.with_history(&root, |history| history_log_payload(history));
    let mut payload = Map::new();
    payload.insert("subject".to_string(), Value::String(subject_name(&root)));
    if let Value::Object(map) = log {
        for (key, value) in map {
            payload.insert(key, value);
        }
    }
    Ok(Value::Object(payload))
}

pub fn history_jump_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let position = body_required_int(body, "position")?;
    let _lock = state.mutation_lock.lock().unwrap();
    let root = resolve_subject_for(state, &subject)?;
    let summary = state.with_history(&root, |history| -> ApiResult<Map<String, Value>> {
        let total = (history.undo.len() + history.redo.len()) as i64;
        let mut current = history.undo.len() as i64;
        if position < 0 || position > total {
            return Err(ApiError::bad_request(
                format!("历史位置超出范围：{position}"),
                format!("valid range: 0..{total}"),
            ));
        }
        while current != position {
            let direction = if current > position { "undo" } else { "redo" };
            let (_entry, summary) = apply_history_step(history, direction)?;
            current = history.undo.len() as i64;
            let _ = summary;
        }
        Ok(history_state_payload(history))
    })?;
    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert("subject".to_string(), Value::String(subject_name(&root)));
    payload.insert(
        "action".to_string(),
        Value::String(format!("跳到历史位置 {position}")),
    );
    payload.insert("history".to_string(), Value::Object(summary));
    payload.insert("position".to_string(), Value::from(position));
    Ok(Value::Object(payload))
}

pub fn delete_repeat_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let repeat = parse_repeat(body.get("repeat"), "field 'repeat'")?;
    let repeat = match repeat {
        Some(value) if !value.is_empty() => value,
        _ => {
            return Err(ApiError::bad_request(
                "field 'repeat' is required",
                "repeat must not be empty",
            ))
        }
    };
    let _lock = state.mutation_lock.lock().unwrap();
    let root = resolve_subject_for(state, &subject)?;
    let paths = repeat_history_paths(&root, &repeat);
    if paths.is_empty() {
        return Err(ApiError::not_found(
            format!("repeat not found: {repeat}"),
            "no blind repeat files exist for this subject",
        ));
    }
    let before = capture_history_files(&paths)?;
    for path in &paths {
        remove_annotation_file(path).map_err(map_store_error)?;
    }
    state.record_history(
        &root,
        &format!("删除盲标 {repeat}"),
        before,
        None,
        None,
    )?;
    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert("subject".to_string(), Value::String(subject_name(&root)));
    payload.insert("repeat".to_string(), Value::String(repeat));
    payload.insert("deleted".to_string(), Value::from(paths.len() as i64));
    payload.insert("history".to_string(), state.history_summary(&root));
    Ok(Value::Object(payload))
}

pub fn history_summary_for(state: &ApiState, root: &Path) -> Value {
    state.history_summary(root)
}

pub fn capture_and_record(
    state: &ApiState,
    root: &Path,
    label: &str,
    before: Vec<FileSnapshot>,
    series: Option<String>,
    frame: Option<String>,
) -> ApiResult<bool> {
    state.record_history(root, label, before, series, frame)
}

#[allow(dead_code)]
pub fn restore_snapshots(snapshots: &[FileSnapshot], locked: bool) -> ApiResult<()> {
    restore_history_files(snapshots, locked)
}

#[allow(dead_code)]
pub fn snapshots_equal(first: &[FileSnapshot], second: &[FileSnapshot]) -> bool {
    snapshots_match(first, second)
}

#[allow(dead_code)]
fn _frame_annotation_unused(_frame: &FrameAnnotation) {}

#[allow(dead_code)]
fn _json_unused() -> Value {
    json!({})
}
