//! Backup status, create and restore endpoints for subject annotations.
//!
//! Mirrors `src/lumbarlabel/api/handlers_backup.py`.

use lumbarlabel_core::backup::{
    active_annotation_paths, backup_restore_paths, create_subject_backup,
    restore_subject_backup, subject_health,
};
use lumbarlabel_core::paths::resolve_subject;
use serde_json::{json, Map, Value};

use crate::common::{
    body_required_str, map_path_error, query_value, ApiError, ApiResult, Body, Query,
};
use crate::history::capture_history_files;
use crate::state::ApiState;

fn subject_name(root: &std::path::Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn resolve_subject_for(state: &ApiState, subject: &str) -> ApiResult<std::path::PathBuf> {
    resolve_subject(subject, Some(&state.data_root())).map_err(map_path_error)
}

pub fn backup_status_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let root = resolve_subject_for(state, &subject)?;
    let health = subject_health(&root);
    let mut health_subset = Map::new();
    for key in ["ok", "issue_count", "issues", "truncated"] {
        health_subset.insert(
            key.to_string(),
            health.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    let backups = health
        .get("backups")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let last_backup = health
        .get("last_backup")
        .cloned()
        .unwrap_or(Value::Null);
    Ok(json!({
        "subject": subject_name(&root),
        "health": Value::Object(health_subset),
        "backups": backups,
        "last_backup": last_backup,
    }))
}

pub fn backup_create_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let _guard = state.mutation_lock.lock().unwrap();
    let root = resolve_subject_for(state, &subject)?;
    let backup = create_subject_backup(&root).map_err(|err| {
        if err.starts_with("对象目录不存在") {
            ApiError::bad_request(err, "invalid request")
        } else {
            ApiError::internal(err.clone(), format!("{err}"))
        }
    })?;
    Ok(json!({
        "ok": true,
        "subject": subject_name(&root),
        "backup": backup,
    }))
}

fn map_restore_lookup_error(err: String, context: &str) -> ApiError {
    if err.starts_with("备份不存在") {
        ApiError::not_found("备份不存在", err)
    } else {
        ApiError::bad_request(context, err)
    }
}

pub fn backup_restore_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let name = body_required_str(body, "name")?;
    if !matches!(body.get("overwrite_confirmed"), Some(Value::Bool(true))) {
        return Err(ApiError::new(
            409,
            "恢复备份会覆盖当前标注（包括已确认记录）",
            "请显式传入 overwrite_confirmed: true 以确认覆盖已确认记录",
        ));
    }
    let _guard = state.mutation_lock.lock().unwrap();
    let root = resolve_subject_for(state, &subject)?;
    let target_paths = backup_restore_paths(&root, &name)
        .map_err(|err| map_restore_lookup_error(err, "无效的备份"))?;
    let mut paths = active_annotation_paths(&root);
    paths.extend(target_paths);
    let history_before = capture_history_files(&paths)?;
    let result = restore_subject_backup(&root, &name, true)
        .map_err(|err| map_restore_lookup_error(err, "无法恢复备份"))?;
    state.record_history(
        &root,
        &format!("恢复备份：{name}"),
        history_before,
        None,
        None,
    )?;
    let history = state.history_summary(&root);
    Ok(json!({
        "ok": true,
        "subject": subject_name(&root),
        "restored_from": result.get("restored_from").cloned().unwrap_or(Value::Null),
        "restored_files": result.get("restored_files").cloned().unwrap_or(Value::Null),
        "safety_backup": result.get("safety_backup").cloned().unwrap_or(Value::Null),
        "files": result.get("files").cloned().unwrap_or_else(|| Value::Array(Vec::new())),
        "history": history,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumbarlabel_core::models::Measurement;
    use lumbarlabel_core::session::Session;
    use std::fs;

    fn body(pairs: Value) -> Body {
        pairs.as_object().cloned().unwrap()
    }

    fn make_subject(data_root: &std::path::Path) -> std::path::PathBuf {
        let root = data_root.join("0100");
        let high = root.join("high_dose");
        fs::create_dir_all(&high).unwrap();
        let image = high.join("f1.jpg");
        fs::write(&image, b"synthetic-original-image-bytes").unwrap();
        let mut session = Session::new(&root).unwrap();
        session.open_image(&image, 160, 120);
        let mut measurement = Measurement::new(
            "L2",
            vec![[0.0, 0.0], [20.0, 0.0], [20.0, 10.0], [0.0, 10.0]],
            [60.0, 50.0],
            3.0,
            1,
            200.0,
        );
        measurement.edge_score = Some(0.9);
        session.add_measurement(measurement).unwrap();
        root
    }

    #[test]
    fn backup_handlers_enforce_confirmation_and_record_history() {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let root = make_subject(&data_root);
        let state = ApiState::new(Some(data_root.to_str().unwrap()), None);

        let status = backup_status_payload(
            &state,
            &[("subject".to_string(), vec!["0100".to_string()])]
                .into_iter()
                .collect(),
        )
        .unwrap();
        assert_eq!(status["subject"], "0100");
        assert_eq!(status["health"]["ok"], true);
        assert_eq!(status["backups"], json!([]));
        assert!(status["last_backup"].is_null());

        let created = backup_create_payload(&state, &body(json!({"subject": "0100"}))).unwrap();
        assert_eq!(created["ok"], true);
        assert_eq!(created["subject"], "0100");
        let backup_name = created["backup"]["name"].as_str().unwrap().to_string();
        assert!(backup_name.ends_with(".zip"));
        assert!(!state.history_summary(&root)["can_undo"].as_bool().unwrap());

        let frame_file = root
            .join(".anno")
            .join("frames")
            .join("high_dose__f1.json");
        let original = fs::read_to_string(&frame_file).unwrap();
        let changed = r#"{"schema":"changed"}"#;
        fs::write(&frame_file, changed).unwrap();

        let denied = backup_restore_payload(
            &state,
            &body(json!({"subject": "0100", "name": backup_name})),
        )
        .unwrap_err();
        assert_eq!(denied.status, 409);
        let denied_string = backup_restore_payload(
            &state,
            &body(json!({
                "subject": "0100",
                "name": backup_name,
                "overwrite_confirmed": "true",
            })),
        )
        .unwrap_err();
        assert_eq!(denied_string.status, 409);
        assert_eq!(fs::read_to_string(&frame_file).unwrap(), changed);

        let restored = backup_restore_payload(
            &state,
            &body(json!({
                "subject": "0100",
                "name": backup_name,
                "overwrite_confirmed": true,
            })),
        )
        .unwrap();
        assert_eq!(restored["ok"], true);
        assert_eq!(restored["restored_from"], backup_name);
        assert_eq!(restored["restored_files"], 1);
        assert!(restored["safety_backup"].is_string());
        assert_eq!(restored["history"]["can_undo"], true);
        assert_eq!(
            restored["history"]["undo_label"],
            format!("恢复备份：{backup_name}")
        );
        assert_eq!(fs::read_to_string(&frame_file).unwrap(), original);
    }

    #[test]
    fn restore_maps_missing_and_invalid_backup_names() {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let _root = make_subject(&data_root);
        let state = ApiState::new(Some(data_root.to_str().unwrap()), None);

        let missing = backup_restore_payload(
            &state,
            &body(json!({
                "subject": "0100",
                "name": "backup-missing.zip",
                "overwrite_confirmed": true,
            })),
        )
        .unwrap_err();
        assert_eq!(missing.status, 404);
        assert_eq!(missing.message, "备份不存在");

        let invalid = backup_restore_payload(
            &state,
            &body(json!({
                "subject": "0100",
                "name": "../evil.zip",
                "overwrite_confirmed": true,
            })),
        )
        .unwrap_err();
        assert_eq!(invalid.status, 400);
        assert_eq!(invalid.message, "无效的备份");
    }
}
