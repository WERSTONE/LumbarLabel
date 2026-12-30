use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderName, Method, Request, Response, StatusCode, Uri};
use axum::routing::any;
use axum::Router;
use lumbarlabel_core::paths::resolve_path;
use serde_json::Value;

use crate::common::{
    content_type_for_static, parse_query, ApiError, ApiResult, BinaryResponse, Body as JsonBody,
    Query,
};
use crate::state::ApiState;

pub const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const TOKEN_HEADER: &str = "x-lumbarlabel-token";

enum HandlerOutcome {
    Json(Value),
    Binary(BinaryResponse),
}

fn configured_api_token() -> Option<String> {
    match std::env::var("LUMBARLABEL_API_TOKEN") {
        Ok(raw) if !raw.is_empty() => Some(raw),
        _ => None,
    }
}

fn ct_eq(left: &str, right: &str) -> bool {
    let a = left.as_bytes();
    let b = right.as_bytes();
    let max_len = a.len().max(b.len());
    let mut diff = (a.len() ^ b.len()) as u8;
    for index in 0..max_len {
        let x = *a.get(index).unwrap_or(&0);
        let y = *b.get(index).unwrap_or(&0);
        diff |= x ^ y;
    }
    diff == 0
}

fn origin_allowed(origin: &str) -> bool {
    let value = origin.trim();
    if value.is_empty() {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "http://tauri.localhost" | "https://tauri.localhost" | "tauri://localhost"
    ) {
        return true;
    }
    let Some(rest) = lower.strip_prefix("http://") else {
        return false;
    };
    let (host, port) = match rest.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    if host != "127.0.0.1" && host != "localhost" {
        return false;
    }
    if let Some(port) = port {
        if port.is_empty() || !port.chars().all(|ch| ch.is_ascii_digit()) {
            return false;
        }
        match port.parse::<u32>() {
            Ok(number) if (1..=65535).contains(&number) => true,
            _ => false,
        }
    } else {
        true
    }
}

fn authorize(
    method: &str,
    path: &str,
    headers: &HeaderMap,
    query: &Query,
) -> ApiResult<()> {
    let Some(expected) = configured_api_token() else {
        return Ok(());
    };
    if method == "GET" && path == "/api/health" {
        return Ok(());
    }
    if !(path == "/api" || path.starts_with("/api/")) {
        return Ok(());
    }
    let mut candidates: Vec<String> = Vec::new();
    if let Some(value) = headers.get(TOKEN_HEADER).and_then(|v| v.to_str().ok()) {
        candidates.push(value.to_string());
    }
    if let Some(values) = query.get("token") {
        candidates.extend(values.iter().cloned());
    }
    for candidate in candidates {
        if ct_eq(&candidate, &expected) {
            return Ok(());
        }
    }
    Err(ApiError::new(
        401,
        "unauthorized",
        "missing or invalid API token (X-LumbarLabel-Token or token query parameter)",
    ))
}

fn authorize_mutation(headers: &HeaderMap) -> ApiResult<()> {
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|value| value.to_str().ok()) {
        if !origin.is_empty() && !origin_allowed(origin) {
            return Err(ApiError::new(
                403,
                "cross-origin request rejected",
                format!("origin not allowed: {origin}"),
            ));
        }
    }
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if content_type != "application/json" {
        return Err(ApiError::new(
            415,
            "Content-Type must be application/json",
            format!(
                "got {}",
                if content_type.is_empty() {
                    "missing"
                } else {
                    content_type.as_str()
                }
            ),
        ));
    }
    Ok(())
}

fn apply_cors(mut builder: axum::http::response::Builder, headers: &HeaderMap) -> axum::http::response::Builder {
    builder = builder.header("Vary", "Origin");
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|value| value.to_str().ok()) {
        if origin_allowed(origin) {
            builder = builder
                .header("Access-Control-Allow-Origin", origin)
                .header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
                .header(
                    "Access-Control-Allow-Headers",
                    "Content-Type, X-LumbarLabel-Token",
                )
                .header("Access-Control-Max-Age", "86400");
        }
    }
    builder
}

fn finalize(
    status: u16,
    content_type: &str,
    body: Vec<u8>,
    extra_headers: &[(String, String)],
    request_headers: &HeaderMap,
    is_head: bool,
) -> Response<Body> {
    let mut builder = Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, body.len().to_string());
    builder = apply_cors(builder, request_headers);
    for (name, value) in extra_headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    let payload = if is_head { Vec::new() } else { body };
    builder.body(Body::from(payload)).unwrap_or_else(|_| {
        Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .body(Body::empty())
            .unwrap()
    })
}

fn json_response(
    status: u16,
    payload: &Value,
    request_headers: &HeaderMap,
    is_head: bool,
) -> Response<Body> {
    let body = serde_json::to_vec(payload).unwrap_or_else(|_| b"{}".to_vec());
    let mut headers = vec![("Cache-Control".to_string(), "no-store".to_string())];
    let _ = &mut headers;
    finalize(
        status,
        "application/json; charset=utf-8",
        body,
        &headers,
        request_headers,
        is_head,
    )
}

fn error_response(err: &ApiError, request_headers: &HeaderMap, is_head: bool) -> Response<Body> {
    let payload = serde_json::json!({"error": err.message, "detail": err.detail});
    json_response(err.status, &payload, request_headers, is_head)
}

fn outcome_response(
    outcome: HandlerOutcome,
    request_headers: &HeaderMap,
    is_head: bool,
) -> Response<Body> {
    match outcome {
        HandlerOutcome::Json(value) => json_response(200, &value, request_headers, is_head),
        HandlerOutcome::Binary(binary) => {
            let mut headers = binary.headers;
            let has_cache = headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("cache-control"));
            if !has_cache {
                headers.push(("Cache-Control".to_string(), "no-store".to_string()));
            }
            finalize(
                200,
                &binary.content_type,
                binary.bytes,
                &headers,
                request_headers,
                is_head,
            )
        }
    }
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

async fn read_json_body(headers: &HeaderMap, body: Body) -> ApiResult<JsonBody> {
    let raw_length = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok());
    let Some(raw_length) = raw_length else {
        return Err(ApiError::bad_request(
            "request body is required",
            "Content-Length header is missing",
        ));
    };
    let length: i64 = raw_length.trim().parse().map_err(|_| {
        ApiError::bad_request(
            "invalid Content-Length header",
            format!("got '{raw_length}'"),
        )
    })?;
    if length < 0 {
        return Err(ApiError::bad_request(
            "invalid Content-Length header",
            format!("got {length}"),
        ));
    }
    if length as usize > MAX_BODY_BYTES {
        return Err(ApiError::new(
            413,
            "request body too large",
            format!("maximum {MAX_BODY_BYTES} bytes"),
        ));
    }
    let bytes = match axum::body::to_bytes(body, MAX_BODY_BYTES + 1).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return Err(ApiError::new(
                413,
                "request body too large",
                format!("maximum {MAX_BODY_BYTES} bytes"),
            ))
        }
    };
    if bytes.len() > MAX_BODY_BYTES {
        return Err(ApiError::new(
            413,
            "request body too large",
            format!("maximum {MAX_BODY_BYTES} bytes"),
        ));
    }
    if bytes.is_empty() {
        return Err(ApiError::bad_request(
            "request body must be a JSON object",
            "empty request body",
        ));
    }
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(err) => {
            return Err(ApiError::bad_request(
                "request body must be UTF-8",
                err.to_string(),
            ))
        }
    };
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(err) => {
            return Err(ApiError::bad_request(
                "invalid JSON request body",
                err.to_string(),
            ))
        }
    };
    match value {
        Value::Object(map) => Ok(map),
        other => Err(ApiError::bad_request(
            "request body must be a JSON object",
            format!("got {}", json_type_name(&other)),
        )),
    }
}

fn decoded_path_segment(raw: &str) -> String {
    percent_encoding::percent_decode_str(raw)
        .decode_utf8_lossy()
        .into_owned()
}

fn normalize_api_path(raw: &str) -> String {
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

async fn dispatch_get(state: &ApiState, path: &str, query: &Query) -> ApiResult<HandlerOutcome> {
    use crate::{
        handlers_agent, handlers_analytics, handlers_backup, handlers_branches,
        handlers_mcp_config, handlers_qc_settings, handlers_review,
        handlers_template_library, handlers_templates_batch, handlers_workspace,
    };
    let json = |value: ApiResult<Value>| value.map(HandlerOutcome::Json);
    match path {
        "/api/health" => json(handlers_workspace::health_payload(state)),
        "/api/settings/scan" => json(handlers_workspace::data_root_scan_payload(state, query)),
        "/api/backup" => json(handlers_backup::backup_status_payload(state, query)),
        "/api/mcp/config" => json(handlers_mcp_config::mcp_config_payload(state, query)),
        "/api/analytics/curves" => json(handlers_analytics::analytics_curves_payload(state, query)),
        "/api/qc/settings" => json(handlers_qc_settings::qc_settings_get_payload(state, query)),
        "/api/template-library" => json(handlers_template_library::template_library_get_payload(state, query)),
        "/api/subjects" => json(handlers_workspace::subjects_payload(state)),
        "/api/series" => json(handlers_workspace::series_payload(state, query)),
        "/api/frames" => json(handlers_workspace::frames_payload(state, query)),
        "/api/context" => json(handlers_workspace::context_payload(state, query)),
        "/api/image" => handlers_workspace::image_response(state, query).map(HandlerOutcome::Binary),
        "/api/template_atlas" => handlers_workspace::template_atlas_response(state, query).map(HandlerOutcome::Binary),
        "/api/templates" => json(handlers_templates_batch::templates_get_payload(state, query)),
        "/api/branches" => json(handlers_branches::branches_payload(state, query)),
        "/api/qc" => json(handlers_review::qc_payload(state, query)),
        "/api/review/queue" => json(handlers_review::review_queue_payload(state, query)),
        "/api/export/summary" => json(handlers_review::export_summary_payload(state, query)),
        "/api/export/history" => json(handlers_review::export_history_payload(state, query)),
        "/api/export/qc-report" => handlers_review::qc_report_response(state, query).map(HandlerOutcome::Binary),
        "/api/export" => handlers_review::export_response(state, query).map(HandlerOutcome::Binary),
        "/api/repeats" => json(handlers_review::repeats_payload(state, query)),
        "/api/repeats/compare" => json(handlers_review::repeat_compare_payload(state, query)),
        "/api/repeats/aggregate" => json(handlers_review::repeat_aggregate_payload(state, query)),
        "/api/history" => json(crate::handlers_history::history_get_payload(state, query)),
        "/api/history/log" => json(crate::handlers_history::history_log_payload_endpoint(state, query)),
        "/api/agent/config" => json(handlers_agent::agent_config_payload(state).await),
        "/api/agent/track_preflight" => json(handlers_agent::agent_track_preflight_payload(state, query).await),
        "/api/agent/jobs" => json(handlers_agent::agent_jobs_list_payload(state, query).await),
        _ => {
            if let Some(job_id) = path
                .strip_prefix("/api/agent/jobs/")
                .and_then(|rest| rest.strip_suffix("/preview"))
            {
                let id = decoded_path_segment(job_id);
                return handlers_agent::agent_job_preview_response(state, &id, query)
                    .await
                    .map(HandlerOutcome::Binary);
            }
            if let Some(job_id) = path.strip_prefix("/api/agent/jobs/") {
                if !job_id.contains('/') {
                    let id = decoded_path_segment(job_id);
                    return json(handlers_agent::agent_job_get_payload(state, &id, query).await);
                }
            }
            crate::server::unknown_api_endpoint(path)
        }
    }
}

fn unknown_api_endpoint<T>(path: &str) -> ApiResult<T> {
    Err(ApiError::not_found(
        "not found",
        format!("unknown API endpoint: {path}"),
    ))
}

async fn dispatch_post(state: &ApiState, path: &str, body: &JsonBody) -> ApiResult<HandlerOutcome> {
    use crate::{
        handlers_agent, handlers_backup, handlers_branches, handlers_measurements,
        handlers_qc_settings, handlers_template_library, handlers_templates_batch,
        handlers_workspace,
    };
    let json = |value: ApiResult<Value>| value.map(HandlerOutcome::Json);
    match path {
        "/api/settings/data_root" => json(handlers_workspace::data_root_payload(state, body)),
        "/api/backup/create" => json(handlers_backup::backup_create_payload(state, body)),
        "/api/backup/restore" => json(handlers_backup::backup_restore_payload(state, body)),
        "/api/qc/settings" => json(handlers_qc_settings::qc_settings_update_payload(state, body)),
        "/api/qc/ignore" => json(handlers_qc_settings::qc_ignore_payload(state, body)),
        "/api/qc/ignore/clear" => json(handlers_qc_settings::qc_ignore_clear_payload(state, body)),
        "/api/history/jump" => json(crate::handlers_history::history_jump_payload(state, body)),
        "/api/history/undo" => json(crate::handlers_history::history_step_payload(state, body, "undo")),
        "/api/history/redo" => json(crate::handlers_history::history_step_payload(state, body, "redo")),
        "/api/template-library/save" => json(handlers_template_library::template_library_save_payload(state, body)),
        "/api/template-library/import" => json(handlers_template_library::template_library_import_payload(state, body)),
        "/api/template-library/delete" => json(handlers_template_library::template_library_delete_payload(state, body)),
        "/api/resolve" => json(handlers_measurements::resolve_payload(state, body)),
        "/api/guidance/suggest" => json(handlers_measurements::guidance_payload(state, body)),
        "/api/measurements/save" => json(handlers_measurements::save_measurement_payload(state, body)),
        "/api/measurements/confirm" => json(handlers_measurements::confirm_payload(state, body)),
        "/api/measurements/delete" => json(handlers_measurements::delete_payload(state, body)),
        "/api/measurements/batch_apply" => json(handlers_templates_batch::batch_apply_payload(state, body)),
        "/api/measurements/batch_preview" => json(handlers_templates_batch::batch_preview_payload(state, body)),
        "/api/measurements/carry" => json(handlers_templates_batch::carry_payload(state, body)),
        "/api/missing" => json(handlers_measurements::mark_missing_payload(state, body)),
        "/api/missing/clear" => json(handlers_measurements::clear_missing_payload(state, body)),
        "/api/templates" => json(handlers_templates_batch::save_template_payload(state, body)),
        "/api/templates/import" => json(handlers_templates_batch::import_templates_payload(state, body)),
        "/api/templates/delete" => json(handlers_templates_batch::delete_template_payload(state, body)),
        "/api/templates/select" => {
            json(handlers_measurements::select_template_payload(state, body))
        }
        "/api/branches" => json(handlers_branches::save_branch_payload(state, body)),
        "/api/branches/delete" => json(handlers_branches::delete_branch_payload(state, body)),
        "/api/repeats/delete" => json(crate::handlers_history::delete_repeat_payload(state, body)),
        "/api/agent/config" => json(handlers_agent::agent_config_update_payload(state, body).await),
        "/api/agent/test" => json(handlers_agent::agent_test_payload(state, body).await),
        "/api/agent/test_capabilities" => json(handlers_agent::agent_test_capabilities_payload(state, body).await),
        "/api/agent/jobs" => json(handlers_agent::agent_job_create_payload(state, body).await),
        _ => {
            if let Some(job_id) = path
                .strip_prefix("/api/agent/jobs/")
                .and_then(|rest| rest.strip_suffix("/cancel"))
            {
                let id = decoded_path_segment(job_id);
                return json(handlers_agent::agent_job_cancel_payload(state, &id).await);
            }
            if let Some(job_id) = path
                .strip_prefix("/api/agent/jobs/")
                .and_then(|rest| rest.strip_suffix("/retry"))
            {
                let id = decoded_path_segment(job_id);
                return json(handlers_agent::agent_job_retry_payload(state, &id).await);
            }
            if let Some(job_id) = path
                .strip_prefix("/api/agent/jobs/")
                .and_then(|rest| rest.strip_suffix("/pause"))
            {
                let id = decoded_path_segment(job_id);
                return json(handlers_agent::agent_job_pause_payload(state, &id).await);
            }
            if let Some(job_id) = path
                .strip_prefix("/api/agent/jobs/")
                .and_then(|rest| rest.strip_suffix("/resume"))
            {
                let id = decoded_path_segment(job_id);
                return json(handlers_agent::agent_job_resume_payload(state, &id).await);
            }
            unknown_api_endpoint(path)
        }
    }
}

fn lexical_resolve(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn static_candidate(static_root: &Path, relative: &str, decoded: &str) -> ApiResult<PathBuf> {
    let join_path = static_root.join(relative);
    let resolved = match std::fs::canonicalize(&join_path) {
        Ok(path) => path,
        Err(_) => lexical_resolve(&join_path),
    };
    if !resolved.starts_with(static_root) {
        return Err(ApiError::new(
            403,
            "forbidden static path",
            format!("path escapes static root: '{decoded}'"),
        ));
    }
    Ok(resolved)
}

fn serve_static(state: &ApiState, raw_path: &str, headers: &HeaderMap, is_head: bool) -> ApiResult<BinaryResponse> {
    let Some(static_dir) = &state.static_dir else {
        return Err(ApiError::not_found(
            "not found",
            "static frontend is not configured (start with --static)",
        ));
    };
    let decoded_bytes = percent_encoding::percent_decode_str(raw_path).collect::<Vec<u8>>();
    let decoded = String::from_utf8(decoded_bytes).map_err(|err| {
        ApiError::bad_request("invalid URL encoding", err.to_string())
    })?;
    if decoded.contains('\0') {
        return Err(ApiError::bad_request(
            "invalid URL path",
            "null byte in path",
        ));
    }
    let static_root = std::fs::canonicalize(static_dir).unwrap_or_else(|_| resolve_path(static_dir));
    let relative = decoded.trim_start_matches('/');
    let mut target;
    if relative.is_empty() {
        target = match std::fs::canonicalize(static_root.join("index.html")) {
            Ok(path) => path,
            Err(_) => lexical_resolve(&static_root.join("index.html")),
        };
        if !target.starts_with(&static_root) {
            return Err(ApiError::new(
                403,
                "forbidden static path",
                format!("path escapes static root: '{decoded}'"),
            ));
        }
    } else {
        target = static_candidate(&static_root, relative, &decoded)?;
        if target.is_dir() {
            target = match std::fs::canonicalize(target.join("index.html")) {
                Ok(path) => path,
                Err(_) => lexical_resolve(&target.join("index.html")),
            };
            if !target.starts_with(&static_root) {
                return Err(ApiError::new(
                    403,
                    "forbidden static path",
                    "index escapes static root",
                ));
            }
        }
    }
    let _ = headers;
    if target.is_file() {
        let data = std::fs::read(&target).map_err(|err| {
            ApiError::internal("failed to read static file", format!("{}: {err}", target.display()))
        })?;
        let content_type = content_type_for_static(&target);
        let _ = is_head;
        return Ok(BinaryResponse::new(data, content_type)
            .with_header("Cache-Control", "no-cache"));
    }
    let index = static_root.join("index.html");
    if index.is_file() {
        let data = std::fs::read(&index).map_err(|err| {
            ApiError::internal("failed to read static file", format!("{}: {err}", index.display()))
        })?;
        return Ok(BinaryResponse::new(data, "text/html; charset=utf-8")
            .with_header("Cache-Control", "no-cache"));
    }
    Err(ApiError::not_found(
        "not found",
        format!("static file not found: {decoded:?}"),
    ))
}

async fn dispatch(State(state): State<Arc<ApiState>>, request: Request<Body>) -> Response<Body> {
    let method = request.method().clone();
    let headers = request.headers().clone();
    let uri = request.uri().clone();
    let (parts, body) = request.into_parts();
    let method_text = method.as_str().to_string();
    let is_head = method == Method::HEAD;
    let raw_path = parts.uri.path().to_string();

    let result: ApiResult<Response<Body>> = match method {
        Method::OPTIONS => {
            let mut builder = Response::builder()
                .status(StatusCode::NO_CONTENT)
                .header(header::CONTENT_LENGTH, "0");
            builder = apply_cors(builder, &headers);
            Ok(builder.body(Body::empty()).unwrap())
        }
        Method::GET | Method::HEAD => {
            let effective_method = if is_head { "GET" } else { method_text.as_str() };
            let path = normalize_api_path(&raw_path);
            let query = parse_query(uri.query());
            if path == "/api" || path.starts_with("/api/") {
                if let Err(err) = authorize(effective_method, &path, &headers, &query) {
                    return error_response(&err, &headers, is_head);
                }
                if path == "/api" {
                    Ok(error_response(
                        &unknown_api_endpoint::<()>(&path).unwrap_err(),
                        &headers,
                        is_head,
                    ))
                } else {
                    match dispatch_get(&state, &path, &query).await {
                        Ok(outcome) => Ok(outcome_response(outcome, &headers, is_head)),
                        Err(err) => Err(err),
                    }
                }
            } else {
                match serve_static(&state, &raw_path, &headers, is_head) {
                    Ok(binary) => {
                        let mut extra = binary.headers;
                        if !extra.iter().any(|(n, _)| n.eq_ignore_ascii_case("cache-control")) {
                            extra.push(("Cache-Control".to_string(), "no-store".to_string()));
                        }
                        Ok(finalize(
                            200,
                            &binary.content_type,
                            binary.bytes,
                            &extra,
                            &headers,
                            is_head,
                        ))
                    }
                    Err(err) => Err(err),
                }
            }
        }
        Method::POST => {
            let path = normalize_api_path(&raw_path);
            if !(path == "/api" || path.starts_with("/api/")) {
                Ok(error_response(
                    &ApiError::not_found("not found", format!("unknown endpoint: {path}")),
                    &headers,
                    false,
                ))
            } else {
                let query = parse_query(uri.query());
                let auth_result = authorize("POST", &path, &headers, &query);
                if let Err(err) = auth_result {
                    Ok(error_response(&err, &headers, false))
                } else if path == "/api" {
                    Ok(error_response(
                        &ApiError::not_found("not found", format!("unknown API endpoint: {path}")),
                        &headers,
                        false,
                    ))
                } else {
                    match authorize_mutation(&headers) {
                        Err(err) => Ok(error_response(&err, &headers, false)),
                        Ok(()) => match read_json_body(&headers, body).await {
                            Err(err) => Ok(error_response(&err, &headers, false)),
                            Ok(body) => match dispatch_post(&state, &path, &body).await {
                                Ok(outcome) => Ok(outcome_response(outcome, &headers, false)),
                                Err(err) => Err(err),
                            },
                        },
                    }
                }
            }
        }
        _ => Ok(error_response(
            &ApiError::new(
                405,
                "method not allowed",
                format!("method {method_text} is not supported"),
            ),
            &headers,
            false,
        )),
    };
    match result {
        Ok(response) => response,
        Err(err) => error_response(&err, &headers, is_head),
    }
}

pub fn build_router(state: Arc<ApiState>) -> Router {
    Router::new().fallback(any(dispatch)).with_state(state)
}

pub async fn serve(state: Arc<ApiState>, host: &str, port: u16) -> anyhow::Result<()> {
    if host != "127.0.0.1" && host != "localhost" {
        anyhow::bail!("the LumbarLabel API only binds loopback addresses (127.0.0.1)");
    }
    let listener = tokio::net::TcpListener::bind((host, port)).await?;
    let local = listener.local_addr()?;
    let display_host = match host {
        "localhost" => local.ip().to_string(),
        _ => host.to_string(),
    };
    println!(
        "LumbarLabel API listening on http://{}:{} (data_root={})",
        display_host,
        local.port(),
        state.data_root().display()
    );
    let app = build_router(state);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

#[allow(dead_code)]
fn _socket_addr_unused(_addr: SocketAddr) {}

#[allow(dead_code)]
fn _token_header_unused() -> HeaderName {
    HeaderName::from_static(TOKEN_HEADER)
}

#[allow(dead_code)]
fn _uri_unused(_uri: &Uri) {}
