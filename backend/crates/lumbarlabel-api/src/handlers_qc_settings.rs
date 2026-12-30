//! QC threshold settings and ignored-issue endpoints.
//!
//! Mirrors `src/lumbarlabel/api/handlers_qc_settings.py`.

use std::path::{Path, PathBuf};

use lumbarlabel_core::paths::resolve_subject;
use lumbarlabel_core::qc_settings;
use serde_json::{json, Map, Value};

use crate::common::{
    body_optional_str, body_required_str, map_path_error, query_value, ApiError, ApiResult, Body,
    Query,
};
use crate::state::ApiState;

fn resolve_subject_for(root: &Path, subject: &str) -> ApiResult<PathBuf> {
    resolve_subject(subject, Some(root)).map_err(map_path_error)
}

fn subject_name(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn settings_payload(root: &Path, settings: &Value) -> Value {
    let thresholds = settings
        .get("thresholds")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let ignored = settings
        .get("ignored")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    json!({
        "subject": subject_name(root),
        "thresholds": thresholds,
        "ignored": ignored,
    })
}

fn py_type_name(value: &Value) -> &'static str {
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

pub fn qc_settings_get_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let root = resolve_subject_for(&state.data_root(), &subject)?;
    let settings = qc_settings::get_settings(&root);
    Ok(settings_payload(&root, &settings))
}

pub fn qc_settings_update_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    match body.get("thresholds") {
        Some(Value::Object(_)) => {}
        Some(other) => {
            return Err(ApiError::bad_request(
                "field 'thresholds' must be an object",
                format!("got {}", py_type_name(other)),
            ))
        }
        None => {
            return Err(ApiError::bad_request(
                "field 'thresholds' must be an object",
                "got NoneType",
            ))
        }
    }
    let thresholds = body.get("thresholds").expect("thresholds object");
    let _guard = state.mutation_lock.lock().unwrap();
    let root = resolve_subject_for(&state.data_root(), &subject)?;
    let settings = qc_settings::save_thresholds(&root, thresholds)
        .map_err(|err| ApiError::bad_request("无效的 QC 阈值设置", err))?;
    Ok(settings_payload(&root, &settings))
}

pub fn qc_ignore_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let frame = body_required_str(body, "frame")?;
    let vertebra = body_required_str(body, "vertebra")?;
    let kind = body_required_str(body, "kind")?;
    let note = body_optional_str(body, "note", Some(""))?.unwrap_or_default();
    let _guard = state.mutation_lock.lock().unwrap();
    let root = resolve_subject_for(&state.data_root(), &subject)?;
    let settings = qc_settings::add_ignored_fields(
        &root,
        &series,
        &frame,
        &vertebra,
        &kind,
        Some(note.as_str()),
    )
    .map_err(|err| ApiError::bad_request("无法添加 QC 忽略规则", err))?;
    Ok(settings_payload(&root, &settings))
}

pub fn qc_ignore_clear_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let _guard = state.mutation_lock.lock().unwrap();
    let root = resolve_subject_for(&state.data_root(), &subject)?;
    let settings = qc_settings::clear_ignored(&root)
        .map_err(|err| ApiError::internal(err, "internal I/O error"))?;
    Ok(settings_payload(&root, &settings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn body(value: Value) -> Body {
        value.as_object().cloned().unwrap()
    }

    fn make_subject(data_root: &Path) -> PathBuf {
        let root = data_root.join("0001");
        fs::create_dir_all(root.join("low_dose")).unwrap();
        fs::write(root.join("low_dose").join("f0001.jpg"), b"x").unwrap();
        root
    }

    #[test]
    fn qc_settings_get_update_validation_ignore_and_clear() {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let root = make_subject(&data_root);
        let state = ApiState::new(Some(data_root.to_str().unwrap()), None);

        let query: Query = [("subject".to_string(), vec!["0001".to_string()])]
            .into_iter()
            .collect();
        let initial = qc_settings_get_payload(&state, &query).unwrap();
        assert_eq!(
            initial,
            json!({
                "subject": "0001",
                "thresholds": qc_settings::default_thresholds(),
                "ignored": [],
            })
        );
        assert!(!root.join(".anno").exists());

        let updated = qc_settings_update_payload(
            &state,
            &body(json!({"subject": "0001", "thresholds": {"angle_threshold": 12.5}})),
        )
        .unwrap();
        assert_eq!(updated["thresholds"]["angle_threshold"], 12.5);
        assert_eq!(updated["thresholds"]["shift_ratio"], 0.35);

        let invalid = qc_settings_update_payload(
            &state,
            &body(json!({"subject": "0001", "thresholds": {"angle_threshold": 999}})),
        )
        .unwrap_err();
        assert_eq!(invalid.status, 400);
        assert_eq!(invalid.message, "无效的 QC 阈值设置");

        let wrong_type = qc_settings_update_payload(
            &state,
            &body(json!({"subject": "0001", "thresholds": ["bad"]})),
        )
        .unwrap_err();
        assert_eq!(wrong_type.status, 400);
        assert_eq!(wrong_type.message, "field 'thresholds' must be an object");
        assert_eq!(wrong_type.detail, "got list");

        let ignored = qc_ignore_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "series": "low_dose",
                "frame": "f0001.jpg",
                "vertebra": "L3",
                "kind": "angle_jump",
                "note": "reviewed",
            })),
        )
        .unwrap();
        assert_eq!(ignored["ignored"].as_array().unwrap().len(), 1);
        assert_eq!(ignored["ignored"][0]["note"], "reviewed");

        let bad_kind = qc_ignore_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "series": "low_dose",
                "frame": "f0001.jpg",
                "vertebra": "L3",
                "kind": "",
            })),
        )
        .unwrap_err();
        assert_eq!(bad_kind.status, 400);
        assert!(bad_kind.message.contains("kind"));
        assert!(bad_kind.message.contains("must not be empty"));

        let cleared =
            qc_ignore_clear_payload(&state, &body(json!({"subject": "0001"}))).unwrap();
        assert_eq!(cleared["ignored"], json!([]));
        assert_eq!(
            qc_settings::get_settings(&root)["ignored"],
            json!([])
        );
    }
}
