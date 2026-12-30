//! Action/phase branch listing and editing endpoints.
//!
//! Faithful Rust port of `lumbarlabel/api/handlers_branches.py`.

use std::path::Path;

use lumbarlabel_core::paths::resolve_subject;
use lumbarlabel_core::series::{resolve_series, Branch, Series, ACTIONS, PHASES};
use lumbarlabel_core::session::Session;
use serde_json::{Map, Value};

use crate::common::{
    body_optional_int, body_required_int, body_required_str, map_core_error, map_path_error,
    map_store_error, query_value, ApiError, ApiResult, Body, Query,
};
use crate::history::capture_history_files;
use crate::state::ApiState;

fn subject_name(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn py_repr_str(value: &str) -> String {
    let mut out = String::new();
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

fn branch_value(branch: &Branch) -> Value {
    let mut value = branch.to_value();
    if let Value::Object(ref mut map) = value {
        map.insert("label".to_string(), Value::String(branch.label()));
    }
    value
}

pub fn branch_rows(branches: &[Branch]) -> Vec<Value> {
    branches.iter().map(branch_value).collect()
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn file_stem_of(path: &Path) -> String {
    path.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn branches_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let series = query_value(query, "series", true, None)?.expect("required series");
    let data_root = state.data_root();
    let root = resolve_subject(&subject, Some(&data_root)).map_err(map_path_error)?;
    let entry = resolve_series(&root, &series).map_err(map_core_error)?;
    let mut session = Session::new(&root).map_err(map_store_error)?;
    let meta = session.series_meta_for(&entry.name);
    let mut payload = Map::new();
    payload.insert("subject".to_string(), Value::String(subject_name(&root)));
    payload.insert("series".to_string(), Value::String(entry.name.clone()));
    payload.insert(
        "branches".to_string(),
        Value::Array(branch_rows(&meta.branches)),
    );
    Ok(Value::Object(payload))
}

pub fn validate_branch_fields(action: &str, phase: &str) -> ApiResult<()> {
    let mut action_values: Vec<&str> = ACTIONS.iter().map(|(_, value)| *value).collect();
    action_values.sort_unstable();
    if !action_values.contains(&action) {
        return Err(ApiError::bad_request(
            format!("invalid action: {}", py_repr_str(action)),
            format!("available: {}", action_values.join(", ")),
        ));
    }
    let mut phase_values: Vec<&str> = PHASES.iter().map(|(_, value)| *value).collect();
    phase_values.sort_unstable();
    if !phase_values.contains(&phase) {
        return Err(ApiError::bad_request(
            format!("invalid phase: {}", py_repr_str(phase)),
            format!("available: {}", phase_values.join(", ")),
        ));
    }
    Ok(())
}

pub fn resolve_branch_stem(entry: &Series, value: &str) -> ApiResult<(String, usize)> {
    let images = &entry.images;
    // Python dict comprehension: duplicate stems/names keep the last index
    // while retaining the first key insertion position.
    let find_stem_index = |stem: &str| -> Option<usize> {
        images
            .iter()
            .enumerate()
            .filter(|(_, image)| file_stem_of(image) == stem)
            .map(|(index, _)| index)
            .last()
    };
    if find_stem_index(value).is_some() {
        if let Some(index) = find_stem_index(value) {
            return Ok((value.to_string(), index));
        }
    }
    let name_match = images
        .iter()
        .enumerate()
        .filter(|(_, image)| file_name_of(image) == value)
        .map(|(index, image)| (index, file_stem_of(image)))
        .last();
    if let Some((_, stem)) = name_match {
        if let Some(index) = find_stem_index(&stem) {
            return Ok((stem, index));
        }
    }
    let stem = {
        let raw = Path::new(value);
        raw.file_stem()
            .map(|part| part.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    if let Some(index) = find_stem_index(&stem) {
        return Ok((stem, index));
    }
    // Preserve Python dict key order (first occurrence) for the error detail.
    let mut available: Vec<String> = Vec::new();
    for image in images {
        let stem = file_stem_of(image);
        if !available.contains(&stem) {
            available.push(stem);
        }
    }
    Err(ApiError::bad_request(
        format!("frame not found in series {}: {}", entry.name, value),
        format!("available stems: {}", available.join(", ")),
    ))
}

pub fn save_branch_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let action = body_required_str(body, "action")?;
    let phase = body_required_str(body, "phase")?;
    let start = body_required_str(body, "start")?;
    let end = body_required_str(body, "end")?;
    let index = body_optional_int(body, "index")?;
    validate_branch_fields(&action, &phase)?;

    let _guard = state.mutation_lock.lock().unwrap();
    let data_root = state.data_root();
    let root = resolve_subject(&subject, Some(&data_root)).map_err(map_path_error)?;
    let entry = resolve_series(&root, &series).map_err(map_core_error)?;
    let (mut start_stem, start_index) = resolve_branch_stem(&entry, &start)?;
    let (mut end_stem, end_index) = resolve_branch_stem(&entry, &end)?;
    if end_index < start_index {
        std::mem::swap(&mut start_stem, &mut end_stem);
    }
    let branch = Branch::new(&action, &phase, &start_stem, &end_stem);
    let mut session = Session::new(&root).map_err(map_store_error)?;
    let (saved_index, created, meta_after) = {
        let meta = session.series_meta_for(&entry.name);
        let (saved_index, created) = if let Some(index) = index {
            if index < 0 || index as usize >= meta.branches.len() {
                return Err(ApiError::not_found(
                    format!("branch index not found: {index}"),
                    format!("branches: {}", meta.branches.len()),
                ));
            }
            meta.branches[index as usize] = branch.clone();
            (index, false)
        } else {
            meta.branches.push(branch.clone());
            ((meta.branches.len() - 1) as i64, true)
        };
        (saved_index, created, meta.clone())
    };
    let history_before = capture_history_files(&[session.store.series_meta_path()])?;
    session
        .save_series_meta(&meta_after)
        .map_err(map_store_error)?;
    let label = if created {
        "新建动作分支"
    } else {
        "更新动作分支"
    };
    state.record_history(
        &root,
        label,
        history_before,
        Some(entry.name.clone()),
        None,
    )?;

    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert("subject".to_string(), Value::String(subject_name(&root)));
    payload.insert("series".to_string(), Value::String(entry.name.clone()));
    payload.insert("index".to_string(), Value::from(saved_index));
    payload.insert("created".to_string(), Value::Bool(created));
    payload.insert("branch".to_string(), branch_value(&branch));
    payload.insert(
        "branches".to_string(),
        Value::Array(branch_rows(&meta_after.branches)),
    );
    Ok(Value::Object(payload))
}

pub fn delete_branch_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let index = body_required_int(body, "index")?;

    let _guard = state.mutation_lock.lock().unwrap();
    let data_root = state.data_root();
    let root = resolve_subject(&subject, Some(&data_root)).map_err(map_path_error)?;
    let entry = resolve_series(&root, &series).map_err(map_core_error)?;
    let mut session = Session::new(&root).map_err(map_store_error)?;
    let (removed, meta_after) = {
        let meta = session.series_meta_for(&entry.name);
        if index < 0 || index as usize >= meta.branches.len() {
            return Err(ApiError::not_found(
                format!("branch index not found: {index}"),
                format!("branches: {}", meta.branches.len()),
            ));
        }
        let removed = meta.branches.remove(index as usize);
        (removed, meta.clone())
    };
    let history_before = capture_history_files(&[session.store.series_meta_path()])?;
    session
        .save_series_meta(&meta_after)
        .map_err(map_store_error)?;
    state.record_history(
        &root,
        "删除动作分支",
        history_before,
        Some(entry.name.clone()),
        None,
    )?;

    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert("subject".to_string(), Value::String(subject_name(&root)));
    payload.insert("series".to_string(), Value::String(entry.name.clone()));
    payload.insert("index".to_string(), Value::from(index));
    payload.insert("deleted".to_string(), branch_value(&removed));
    payload.insert(
        "branches".to_string(),
        Value::Array(branch_rows(&meta_after.branches)),
    );
    Ok(Value::Object(payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumbarlabel_core::session::Session;
    use serde_json::json;
    use std::fs;

    fn make_state() -> (tempfile::TempDir, ApiState) {
        let dir = tempfile::tempdir().unwrap();
        let state = ApiState::new(Some(dir.path().to_str().unwrap()), None);
        let root = state.data_root();
        let low = root.join("SUBJ").join("low");
        fs::create_dir_all(&low).unwrap();
        for name in ["f0001.png", "f0002.png", "f0003.png"] {
            let img = image::RgbImage::from_pixel(32, 32, image::Rgb([10, 20, 30]));
            img.save(low.join(name)).unwrap();
        }
        (dir, state)
    }

    fn body(value: Value) -> Body {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn branches_crud_and_validation_and_history() {
        let (_dir, state) = make_state();
        let query: Query = [
            ("subject".to_string(), vec!["SUBJ".to_string()]),
            ("series".to_string(), vec!["low".to_string()]),
        ]
        .into_iter()
        .collect();
        let initial = branches_payload(&state, &query).unwrap();
        assert_eq!(initial["branches"].as_array().unwrap().len(), 0);

        let created = save_branch_payload(
            &state,
            &body(json!({
                "subject": "SUBJ",
                "series": "low",
                "action": "flexion",
                "phase": "outbound",
                "start": "f0001",
                "end": "f0003"
            })),
        )
        .unwrap();
        assert_eq!(created["ok"], json!(true));
        assert_eq!(created["index"], json!(0));
        assert_eq!(created["created"], json!(true));
        assert_eq!(created["branch"]["start"], json!("f0001"));
        assert_eq!(created["branch"]["end"], json!("f0003"));
        assert_eq!(created["branch"]["label"], json!("前屈去程"));

        let second = save_branch_payload(
            &state,
            &body(json!({
                "subject": "SUBJ",
                "series": "low",
                "action": "extension",
                "phase": "return",
                "start": "f0001.png",
                "end": "f0002.png"
            })),
        )
        .unwrap();
        assert_eq!(second["index"], json!(1));

        let updated = save_branch_payload(
            &state,
            &body(json!({
                "subject": "SUBJ",
                "series": "low",
                "action": "neutral",
                "phase": "whole",
                "start": "f0003",
                "end": "f0001",
                "index": 0
            })),
        )
        .unwrap();
        assert_eq!(updated["created"], json!(false));
        assert_eq!(updated["branch"]["label"], json!("中立整体"));
        assert_eq!(updated["branch"]["start"], json!("f0001"));
        assert_eq!(updated["branch"]["end"], json!("f0003"));

        for (value, expected) in [
            (
                json!({"subject":"SUBJ","series":"low","action":"bogus","phase":"outbound","start":"f0001","end":"f0002"}),
                "invalid action",
            ),
            (
                json!({"subject":"SUBJ","series":"low","action":"flexion","phase":"bogus","start":"f0001","end":"f0002"}),
                "invalid phase",
            ),
            (
                json!({"subject":"SUBJ","series":"low","action":"flexion","phase":"outbound","start":"missing","end":"f0002"}),
                "frame not found in series low: missing",
            ),
        ] {
            let err = save_branch_payload(&state, &body(value)).unwrap_err();
            assert_eq!(err.status, 400);
            assert!(err.message.contains(expected), "{}", err.message);
        }

        let bad_update = save_branch_payload(
            &state,
            &body(json!({
                "subject": "SUBJ", "series": "low",
                "action": "flexion", "phase": "outbound",
                "start": "f0001", "end": "f0002", "index": 99
            })),
        )
        .unwrap_err();
        assert_eq!(bad_update.status, 404);

        let deleted = delete_branch_payload(
            &state,
            &body(json!({"subject": "SUBJ", "series": "low", "index": 0})),
        )
        .unwrap();
        assert_eq!(deleted["deleted"]["label"], json!("中立整体"));
        assert_eq!(deleted["branches"].as_array().unwrap().len(), 1);
        assert_eq!(deleted["branches"][0]["action"], json!("extension"));

        let bad_delete = delete_branch_payload(
            &state,
            &body(json!({"subject": "SUBJ", "series": "low", "index": 5})),
        )
        .unwrap_err();
        assert_eq!(bad_delete.status, 404);

        let root = state.data_root().join("SUBJ");
        let summary = state.history_summary(&root);
        assert_eq!(summary["can_undo"], json!(true));
        assert_eq!(summary["undo_label"], json!("删除动作分支"));
        assert_eq!(summary["undo_count"], json!(4));
        let session = Session::new(&root).unwrap();
        assert_eq!(session.series_branches("low").len(), 1);
    }

    #[test]
    fn resolve_branch_stem_accepts_name_and_path() {
        let (_dir, state) = make_state();
        let root = state.data_root().join("SUBJ");
        let entry = resolve_series(&root, "low").unwrap();
        assert_eq!(
            resolve_branch_stem(&entry, "f0002").unwrap(),
            ("f0002".to_string(), 1)
        );
        assert_eq!(
            resolve_branch_stem(&entry, "f0002.png").unwrap(),
            ("f0002".to_string(), 1)
        );
        assert_eq!(
            resolve_branch_stem(&entry, "some/dir/f0003.png").unwrap(),
            ("f0003".to_string(), 2)
        );
    }
}
