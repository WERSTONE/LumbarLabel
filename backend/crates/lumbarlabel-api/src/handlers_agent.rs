//! Agent configuration, capability probe and job HTTP handlers.
//!
//! Mirrors `src/lumbarlabel/api/handlers_agent.py`.

use lumbarlabel_core::agent::{
    normalize_base_url, test_vision_tool_calling, AgentConfig, AgentManagerError,
};
use lumbarlabel_core::paths::resolve_subject;
use lumbarlabel_core::series::{resolve_frame, resolve_series};
use serde_json::{json, Map, Value};

use crate::common::{
    body_optional_int, body_optional_str, body_required_str, map_path_error, parse_repeat,
    parse_repeat_query, query_int, query_value, require_vertebra, ApiError, ApiResult,
    BinaryResponse, Body, Query,
};
use crate::state::ApiState;

fn map_series_error(err: String) -> ApiError {
    let message = err;
    if message.to_lowercase().starts_with("no image series found") {
        ApiError::new(404, message, "resource not found")
    } else {
        ApiError::new(400, message, "invalid request")
    }
}

fn map_frame_error(err: String) -> ApiError {
    let message = err;
    if message.to_lowercase().contains("frame not found") {
        ApiError::new(404, message, "resource not found")
    } else {
        ApiError::new(400, message, "invalid request")
    }
}

fn map_preflight_error(err: AgentManagerError) -> ApiError {
    let message = err.message().to_string();
    match err {
        AgentManagerError::InvalidInput(_) => {
            let lower = message.to_lowercase();
            if lower.contains("subject not found")
                || lower.contains("no image series found")
                || lower.contains("frame not found")
            {
                ApiError::new(404, message, "resource not found")
            } else {
                ApiError::new(400, message, "invalid request")
            }
        }
        AgentManagerError::Conflict(_) => ApiError::new(409, message.clone(), message),
        AgentManagerError::NotFound(_) => ApiError::new(404, message, "resource not found"),
        AgentManagerError::Internal(_) => ApiError::new(500, message, "internal server error"),
    }
}

fn map_start_error(err: AgentManagerError) -> ApiError {
    let message = err.message().to_string();
    match err {
        AgentManagerError::InvalidInput(_) => ApiError::new(400, message, "invalid request"),
        AgentManagerError::Conflict(_) => {
            ApiError::new(409, message, "agent job already running for subject")
        }
        AgentManagerError::NotFound(_) => ApiError::new(404, message, "resource not found"),
        AgentManagerError::Internal(_) => ApiError::new(500, message, "internal server error"),
    }
}

pub async fn agent_config_payload(state: &ApiState) -> ApiResult<Value> {
    Ok(state.agent_manager.public_config())
}

pub async fn agent_config_update_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let mut updates = Map::new();
    for key in ["enabled", "base_url", "model", "max_steps", "timeout_s"] {
        if let Some(value) = body.get(key) {
            if !value.is_null() {
                updates.insert(key.to_string(), value.clone());
            }
        }
    }
    if body.get("clear_api_key") == Some(&Value::Bool(true)) {
        updates.insert("clear_api_key".to_string(), Value::Bool(true));
    }
    if let Some(value) = body.get("api_key") {
        if !value.is_null() {
            updates.insert("api_key".to_string(), value.clone());
        }
    }
    state
        .agent_manager
        .update_config(&Value::Object(updates))
        .map_err(|err| ApiError::new(400, err, "invalid request"))
}

pub async fn agent_test_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let mut overrides = Map::new();
    for key in ["base_url", "model", "api_key"] {
        if let Some(Value::String(value)) = body.get(key) {
            if !value.trim().is_empty() {
                overrides.insert(key.to_string(), Value::String(value.clone()));
            }
        }
    }
    Ok(state
        .agent_manager
        .test_connection(&Value::Object(overrides))
        .await)
}

pub async fn agent_test_capabilities_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let base = state.agent_manager.config();
    let mut base_url = base.base_url.clone();
    let mut base_url_changed = false;
    if let Some(raw) = body.get("base_url").and_then(Value::as_str) {
        if !raw.trim().is_empty() {
            base_url = normalize_base_url(raw)
                .map_err(|err| ApiError::new(400, err, "invalid request"))?;
            base_url_changed = base_url.trim_end_matches('/')
                != base.base_url.trim().trim_end_matches('/');
        }
    }
    let model = match body.get("model").and_then(Value::as_str) {
        Some(raw) if !raw.trim().is_empty() => raw.trim().to_string(),
        _ => base.model.clone(),
    };
    let api_key = match body.get("api_key").and_then(Value::as_str) {
        Some(raw) if !raw.trim().is_empty() => raw.trim().to_string(),
        _ if base_url_changed => String::new(),
        _ => base.api_key.clone(),
    };
    let config = AgentConfig {
        enabled: base.enabled,
        provider: base.provider,
        base_url,
        model,
        api_key,
        api_key_source: base.api_key_source,
        max_steps: base.max_steps,
        timeout_s: base.timeout_s,
    };
    Ok(test_vision_tool_calling(&config).await)
}

pub async fn agent_track_preflight_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.unwrap_or_default();
    let series = query_value(query, "series", true, None)?.unwrap_or_default();
    let frame = query_value(query, "frame", true, None)?.unwrap_or_default();
    let repeat = parse_repeat_query(query, "repeat")?;
    if repeat.is_some() {
        return Err(ApiError::new(
            400,
            "blind repeat scope does not support batch tracking preflight",
            "batch tracking is only available on primary annotations",
        ));
    }
    let frame_count = query_int(query, "frame_count", None)?;
    if let Some(count) = frame_count {
        if count < 1 {
            return Err(ApiError::new(
                400,
                "query parameter 'frame_count' must be >= 1",
                format!("got frame_count={count}"),
            ));
        }
    }
    state
        .agent_manager
        .track_preflight(&subject, &series, &frame, frame_count, None)
        .map_err(map_preflight_error)
}

pub async fn agent_jobs_list_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", false, None)?;
    let raw_limit = query_int(query, "limit", Some(20))?.unwrap_or(20);
    let limit = if raw_limit == 0 { 20 } else { raw_limit };
    let jobs = state
        .agent_manager
        .list_jobs(subject.as_deref(), limit);
    Ok(json!({ "jobs": jobs }))
}

pub async fn agent_job_create_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let series = body_required_str(body, "series")?;
    let frame = body_required_str(body, "frame")?;
    let task = body_required_str(body, "task")?;
    let repeat = parse_repeat(body.get("repeat"), "field 'repeat'")?;
    let frame_count = body_optional_int(body, "frame_count")?;
    let vertebra = if task == "annotate_vertebra" || task == "adjust_annotation" {
        Some(require_vertebra(body, "vertebra")?)
    } else {
        None
    };
    let instruction = if task == "adjust_annotation" {
        body_optional_str(body, "instruction", None)?
    } else {
        None
    };

    let data_root = state.data_root();
    let root = resolve_subject(&subject, Some(&data_root)).map_err(map_path_error)?;
    let entry = resolve_series(&root, &series).map_err(map_series_error)?;
    let image_path = resolve_frame(&entry, &frame).map_err(map_frame_error)?;

    let subject_name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Some(active) = state
        .agent_manager
        .active_job_for_subject(&subject_name, Some(&root))
    {
        let active_id = active
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("None");
        return Err(ApiError::new(
            409,
            "该对象已有 AI 助手任务正在运行",
            format!("active job: {active_id}"),
        ));
    }

    let frame_name = image_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let payload = json!({
        "subject": subject_name,
        "series": entry.name,
        "frame": frame_name,
        "repeat": repeat,
        "task": task,
        "vertebra": vertebra,
        "instruction": instruction,
        "frame_count": frame_count,
    });
    state
        .agent_manager
        .start_job(&payload, None)
        .map_err(map_start_error)
}

pub async fn agent_job_get_payload(
    state: &ApiState,
    job_id: &str,
    query: &Query,
) -> ApiResult<Value> {
    let raw_after = query_int(query, "after", Some(0))?.unwrap_or(0);
    let after = if raw_after == 0 { 0 } else { raw_after };
    match state.agent_manager.get_job(job_id, after) {
        Some(job) => Ok(job),
        None => Err(ApiError::new(
            404,
            "agent job not found",
            format!("job id: {job_id}"),
        )),
    }
}

pub async fn agent_job_cancel_payload(state: &ApiState, job_id: &str) -> ApiResult<Value> {
    match state.agent_manager.cancel_job(job_id) {
        Some(job) => Ok(job),
        None => Err(ApiError::new(
            404,
            "agent job not found",
            format!("job id: {job_id}"),
        )),
    }
}

pub async fn agent_job_retry_payload(state: &ApiState, job_id: &str) -> ApiResult<Value> {
    match state.agent_manager.retry_job(job_id) {
        Ok(Some(job)) => Ok(job),
        Ok(None) => Err(ApiError::new(
            404,
            "agent job not found",
            format!("job id: {job_id}"),
        )),
        Err(err) => {
            let status = err.status_code();
            let message = err.message().to_string();
            Err(ApiError::new(
                status,
                message,
                "agent job cannot be retried",
            ))
        }
    }
}

pub async fn agent_job_preview_response(
    state: &ApiState,
    job_id: &str,
    query: &Query,
) -> ApiResult<BinaryResponse> {
    let version = match query_int(query, "v", Some(0))?.or(query_int(query, "version", Some(0))?) {
        Some(value) if value > 0 => Some(value as u64),
        _ => None,
    };
    match state.agent_manager.get_preview_version(job_id, version) {
        Some(bytes) => Ok(BinaryResponse::new(bytes, "image/png")
            .with_header("Cache-Control", "no-store")),
        None => Err(ApiError::new(
            404,
            "agent preview not available",
            match version {
                Some(version) => format!("job id: {job_id}, version: {version}"),
                None => format!("job id: {job_id}"),
            },
        )),
    }
}

pub async fn agent_job_pause_payload(state: &ApiState, job_id: &str) -> ApiResult<Value> {
    match state.agent_manager.pause_job(job_id) {
        Some(job) => Ok(job),
        None => Err(ApiError::new(
            404,
            "agent job not found",
            format!("job id: {job_id}"),
        )),
    }
}

pub async fn agent_job_resume_payload(state: &ApiState, job_id: &str) -> ApiResult<Value> {
    match state.agent_manager.resume_job(job_id) {
        Some(job) => Ok(job),
        None => Err(ApiError::new(
            404,
            "agent job not found",
            format!("job id: {job_id}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    struct EnvRestore {
        saved: Vec<(String, Option<OsString>)>,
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

    fn setup() -> (tempfile::TempDir, EnvRestore, ApiState, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let mut env = EnvRestore::new();
        env.set(
            "LUMBARLABEL_CONFIG_DIR",
            &temp.path().join("config").to_string_lossy(),
        );
        for key in [
            "LUMBARLABEL_AGENT_CONFIG",
            "LUMBARLABEL_AGENT_API_KEY",
            "LUMBARLABEL_AGENT_ENABLED",
            "LUMBARLABEL_AGENT_BASE_URL",
            "LUMBARLABEL_AGENT_MODEL",
            "LUMBARLABEL_AGENT_MAX_STEPS",
            "LUMBARLABEL_AGENT_TIMEOUT_S",
            "LUMBARLABEL_ALLOW_ANY_PATH",
        ] {
            env.remove(key);
        }
        let data_root = temp.path().join("data");
        std::fs::create_dir_all(&data_root).unwrap();
        let root_text = data_root.to_string_lossy().into_owned();
        let state = ApiState::new(Some(&root_text), None);
        (temp, env, state, data_root)
    }

    fn make_image(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let image = image::RgbImage::from_pixel(160, 120, image::Rgb([110, 120, 130]));
        image.save(path).unwrap();
    }

    fn body(value: Value) -> Body {
        value.as_object().cloned().unwrap_or_default()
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

    #[tokio::test]
    async fn config_public_update_validation_and_key_safety() {
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let (_temp, _env, state, _data_root) = setup();

        let public = agent_config_payload(&state).await.unwrap();
        assert_eq!(public["enabled"], false);
        assert_eq!(public["configured"], false);
        assert_eq!(public["has_api_key"], false);
        assert_eq!(public["key_source"], "none");
        assert!(public.get("api_key").is_none());

        let invalid = agent_config_update_payload(
            &state,
            &body(json!({"base_url": "ftp://example.com"})),
        )
        .await
        .unwrap_err();
        assert_eq!(invalid.status, 400);
        assert_eq!(invalid.detail, "invalid request");
        assert!(invalid.message.contains("Base URL"));

        let capabilities_invalid = agent_test_capabilities_payload(
            &state,
            &body(json!({"base_url": "ftp://bad"})),
        )
        .await
        .unwrap_err();
        assert_eq!(capabilities_invalid.status, 400);
        assert_eq!(capabilities_invalid.detail, "invalid request");

        let updated = agent_config_update_payload(
            &state,
            &body(json!({
                "enabled": true,
                "base_url": "http://127.0.0.1:9/v1/",
                "model": "fake-vision",
                "api_key": "test-secret-key",
                "max_steps": 6,
                "timeout_s": null,
            })),
        )
        .await
        .unwrap();
        assert_eq!(updated["enabled"], true);
        assert_eq!(updated["configured"], true);
        assert_eq!(updated["has_api_key"], true);
        assert_eq!(updated["key_source"], "file");
        assert_eq!(updated["base_url"], "http://127.0.0.1:9/v1");
        assert!(updated.get("api_key").is_none());
        assert!(!updated.to_string().contains("test-secret-key"));

        // `clear_api_key` only honours the strict JSON boolean true.
        let unchanged = agent_config_update_payload(
            &state,
            &body(json!({"clear_api_key": "true"})),
        )
        .await
        .unwrap();
        assert_eq!(unchanged["has_api_key"], true);

        // Changing the endpoint without supplying a new key clears the old key.
        let changed = agent_config_update_payload(
            &state,
            &body(json!({"base_url": "http://127.0.0.1:10/v1"})),
        )
        .await
        .unwrap();
        assert_eq!(changed["has_api_key"], false);

        agent_config_update_payload(
            &state,
            &body(json!({"api_key": "second-secret"})),
        )
        .await
        .unwrap();
        let cleared = agent_config_update_payload(
            &state,
            &body(json!({"clear_api_key": true})),
        )
        .await
        .unwrap();
        assert_eq!(cleared["has_api_key"], false);
        assert!(!cleared.to_string().contains("second-secret"));
    }

    #[tokio::test]
    async fn track_preflight_validates_query_and_rejects_repeat() {
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let (_temp, _env, state, data_root) = setup();
        for name in ["R01.jpg", "R02.jpg", "R03.jpg"] {
            make_image(&data_root.join("0001").join("高剂量X线").join(name));
        }

        let repeat = agent_track_preflight_payload(
            &state,
            &query(&[
                ("subject", "0001"),
                ("series", "高剂量X线"),
                ("frame", "R01.jpg"),
                ("repeat", "R2"),
            ]),
        )
        .await
        .unwrap_err();
        assert_eq!(repeat.status, 400);
        assert_eq!(
            repeat.message,
            "blind repeat scope does not support batch tracking preflight"
        );
        assert_eq!(
            repeat.detail,
            "batch tracking is only available on primary annotations"
        );

        let zero = agent_track_preflight_payload(
            &state,
            &query(&[
                ("subject", "0001"),
                ("series", "高剂量X线"),
                ("frame", "R01.jpg"),
                ("frame_count", "0"),
            ]),
        )
        .await
        .unwrap_err();
        assert_eq!(zero.status, 400);
        assert_eq!(
            zero.message,
            "query parameter 'frame_count' must be >= 1"
        );
        assert_eq!(zero.detail, "got frame_count=0");

        let negative = agent_track_preflight_payload(
            &state,
            &query(&[
                ("subject", "0001"),
                ("series", "高剂量X线"),
                ("frame", "R01.jpg"),
                ("frame_count", "-1"),
            ]),
        )
        .await
        .unwrap_err();
        assert_eq!(negative.status, 400);
        assert_eq!(negative.detail, "got frame_count=-1");

        let non_integer = agent_track_preflight_payload(
            &state,
            &query(&[
                ("subject", "0001"),
                ("series", "高剂量X线"),
                ("frame", "R01.jpg"),
                ("frame_count", "abc"),
            ]),
        )
        .await
        .unwrap_err();
        assert_eq!(non_integer.status, 400);
        assert!(non_integer.message.contains("frame_count"));

        let missing_subject = agent_track_preflight_payload(
            &state,
            &query(&[("series", "高剂量X线"), ("frame", "R01.jpg")]),
        )
        .await
        .unwrap_err();
        assert_eq!(missing_subject.status, 400);

        let preflight = agent_track_preflight_payload(
            &state,
            &query(&[
                ("subject", "0001"),
                ("series", "高剂量X线"),
                ("frame", "R01.jpg"),
                ("frame_count", "2"),
            ]),
        )
        .await
        .unwrap();
        assert_eq!(preflight["subject"], "0001");
        assert_eq!(preflight["series"], "高剂量X线");
        assert_eq!(preflight["frame"], "R01.jpg");
        assert_eq!(preflight["requested_frame_count"], 2);
        assert_eq!(preflight["frame_count"], 2);
        assert_eq!(preflight["frames"][0]["frame"], "R02.jpg");
        assert_eq!(preflight["frames"][1]["frame"], "R03.jpg");
    }

    #[tokio::test]
    async fn job_create_validation_list_lookup_and_not_found() {
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let (_temp, _env, state, data_root) = setup();
        make_image(
            &data_root
                .join("0001")
                .join("高剂量X线")
                .join("R01.jpg"),
        );

        let empty_list = agent_jobs_list_payload(&state, &Query::new())
            .await
            .unwrap();
        assert_eq!(empty_list, json!({"jobs": []}));

        let filtered = agent_jobs_list_payload(
            &state,
            &query(&[("subject", "0001"), ("limit", "0")]),
        )
        .await
        .unwrap();
        assert_eq!(filtered, json!({"jobs": []}));

        let bad_limit = agent_jobs_list_payload(
            &state,
            &query(&[("limit", "abc")]),
        )
        .await
        .unwrap_err();
        assert_eq!(bad_limit.status, 400);

        let missing = agent_job_get_payload(&state, "missing", &Query::new())
            .await
            .unwrap_err();
        assert_eq!(missing.status, 404);
        assert_eq!(missing.message, "agent job not found");
        assert_eq!(missing.detail, "job id: missing");

        let cancel_missing = agent_job_cancel_payload(&state, "missing")
            .await
            .unwrap_err();
        assert_eq!(cancel_missing.status, 404);
        assert_eq!(cancel_missing.message, "agent job not found");
        assert_eq!(cancel_missing.detail, "job id: missing");

        let retry_missing = agent_job_retry_payload(&state, "missing")
            .await
            .unwrap_err();
        assert_eq!(retry_missing.status, 404);
        assert_eq!(retry_missing.message, "agent job not found");
        assert_eq!(retry_missing.detail, "job id: missing");

        let preview_missing =
            agent_job_preview_response(&state, "missing", &Query::new())
            .await
            .unwrap_err();
        assert_eq!(preview_missing.status, 404);
        assert_eq!(preview_missing.message, "agent preview not available");
        assert_eq!(preview_missing.detail, "job id: missing");
        let preview_version_missing = agent_job_preview_response(
            &state,
            "missing",
            &query(&[("v", "2")]),
        )
        .await
        .unwrap_err();
        assert_eq!(preview_version_missing.status, 404);
        assert_eq!(
            preview_version_missing.detail,
            "job id: missing, version: 2"
        );
        let pause_missing = agent_job_pause_payload(&state, "missing")
            .await
            .unwrap_err();
        assert_eq!(pause_missing.status, 404);
        assert_eq!(pause_missing.message, "agent job not found");
        let resume_missing = agent_job_resume_payload(&state, "missing")
            .await
            .unwrap_err();
        assert_eq!(resume_missing.status, 404);

        let missing_field = agent_job_create_payload(&state, &body(json!({})))
            .await
            .unwrap_err();
        assert_eq!(missing_field.status, 400);

        agent_config_update_payload(
            &state,
            &body(json!({
                "enabled": true,
                "base_url": "http://127.0.0.1:9/v1",
                "model": "fake-vision",
                "api_key": "test-secret-key",
            })),
        )
        .await
        .unwrap();


        let missing_vertebra = agent_job_create_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "annotate_vertebra",
            })),
        )
        .await
        .unwrap_err();
        assert_eq!(missing_vertebra.status, 400);
        assert!(missing_vertebra.message.contains("vertebra"));

        let unknown_task = agent_job_create_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "bogus",
            })),
        )
        .await
        .unwrap_err();
        assert_eq!(unknown_task.status, 400);
        assert!(unknown_task.message.contains("unknown agent task"));
        assert_eq!(unknown_task.detail, "invalid request");

        let missing_subject = agent_job_create_payload(
            &state,
            &body(json!({
                "subject": "9999",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "review",
            })),
        )
        .await
        .unwrap_err();
        assert_eq!(missing_subject.status, 404);

        let missing_series = agent_job_create_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "series": "nope",
                "frame": "R01.jpg",
                "task": "review",
            })),
        )
        .await
        .unwrap_err();
        assert_eq!(missing_series.status, 400);
        assert!(missing_series.message.contains("series not found"));

        let missing_frame = agent_job_create_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R99.jpg",
                "task": "review",
            })),
        )
        .await
        .unwrap_err();
        assert_eq!(missing_frame.status, 404);
        assert!(missing_frame.message.contains("frame not found"));

        let bad_repeat = agent_job_create_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "review",
                "repeat": ["bad"],
            })),
        )
        .await
        .unwrap_err();
        assert_eq!(bad_repeat.status, 400);
    }

    #[tokio::test]
    async fn pause_resume_snapshot_exposes_pause_pending() {
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let (_temp, _env, state, data_root) = setup();
        make_image(
            &data_root
                .join("0001")
                .join("高剂量X线")
                .join("R01.jpg"),
        );
        agent_config_update_payload(
            &state,
            &body(json!({
                "enabled": true,
                "base_url": "http://127.0.0.1:9/v1",
                "model": "fake-vision",
                "api_key": "test-secret-key",
            })),
        )
        .await
        .unwrap();

        let job = agent_job_create_payload(
            &state,
            &body(json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "review",
            })),
        )
        .await
        .unwrap();
        let id = job["id"].as_str().unwrap().to_string();
        assert_eq!(job["paused"], false);
        assert_eq!(job["pause_pending"], false);

        // The job is still queued (worker has not reached a pause boundary),
        // so a pause request is reported as pending until the worker settles.
        let paused = agent_job_pause_payload(&state, &id).await.unwrap();
        assert_eq!(paused["paused"], true);
        assert_eq!(paused["pause_pending"], true);
        let fetched = agent_job_get_payload(&state, &id, &Query::new())
            .await
            .unwrap();
        assert_eq!(fetched["paused"], true);
        assert_eq!(fetched["pause_pending"], true);
        assert!(!paused.to_string().contains("test-secret-key"));

        let resumed = agent_job_resume_payload(&state, &id).await.unwrap();
        assert_eq!(resumed["paused"], false);
        assert_eq!(resumed["pause_pending"], false);
        let cancelled = agent_job_cancel_payload(&state, &id).await.unwrap();
        assert_eq!(cancelled["status"], "cancelled");
        assert_eq!(cancelled["paused"], false);
        assert_eq!(cancelled["pause_pending"], false);
    }
}
