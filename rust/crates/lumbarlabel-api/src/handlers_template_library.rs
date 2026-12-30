//! Local shared template library endpoints (save/list/import/delete).
//!
//! Faithful port of `src/lumbarlabel/api/handlers_template_library.py`.

use lumbarlabel_core::models::Template;
use lumbarlabel_core::paths::resolve_subject;
use lumbarlabel_core::session::Session;
use lumbarlabel_core::template_library::{
    delete_entry, get_entry, list_entries, save_entry_from_session, TemplateLibraryError,
};
use serde_json::{json, Map, Value};

use crate::common::{
    body_bool, body_required_str, map_path_error, map_store_error, ApiError, ApiResult, Body, Query,
};
use crate::frame_store::templates_payload;
use crate::handlers_templates_batch::{import_variants_into_target, parse_template_levels};
use crate::state::ApiState;

fn map_library_error(err: TemplateLibraryError) -> ApiError {
    match err {
        TemplateLibraryError::Conflict(conflict) => {
            let message = conflict.message.clone();
            ApiError::new(409, message.clone(), message)
        }
        TemplateLibraryError::Validation(message) => {
            ApiError::bad_request(message.clone(), message)
        }
        TemplateLibraryError::Io(message) => ApiError::internal(message.clone(), message),
    }
}

fn resolve_subject_for(state: &ApiState, subject: &str) -> ApiResult<std::path::PathBuf> {
    resolve_subject(subject, Some(&state.data_root())).map_err(map_path_error)
}

fn path_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn template_library_get_payload(
    _state: &ApiState,
    _query: &Query,
) -> ApiResult<Value> {
    let entries = list_entries();
    Ok(json!({
        "entries": Value::Array(entries),
    }))
}

pub fn template_library_save_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let name = body_required_str(body, "name")?;
    let levels = parse_template_levels(body)?;
    let overwrite = body_bool(body, "overwrite", false)?;

    let _guard = state
        .mutation_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let root = resolve_subject_for(state, &subject)?;
    let session = Session::new(&root).map_err(map_store_error)?;
    let entry = save_entry_from_session(&session, &name, Some(&levels), overwrite)
        .map_err(map_library_error)?;
    Ok(json!({
        "ok": true,
        "entry": entry,
    }))
}

fn entry_templates_for_level(
    entry: &Value,
    level: &str,
) -> (Vec<Template>, Option<Template>) {
    let raw_items = entry
        .get("templates")
        .and_then(Value::as_object)
        .and_then(|templates| templates.get(level))
        .and_then(Value::as_array);
    let Some(raw_items) = raw_items else {
        return (Vec::new(), None);
    };
    let mut variants: Vec<Template> = Vec::new();
    let mut active: Option<Template> = None;
    for payload in raw_items {
        if !payload.is_object() {
            continue;
        }
        let Ok(template) = Template::from_value(level, payload) else {
            continue;
        };
        if payload.get("active").and_then(Value::as_bool) == Some(true) {
            active = Some(template.clone());
        }
        variants.push(template);
    }
    (variants, active)
}

pub fn template_library_import_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let subject = body_required_str(body, "subject")?;
    let entry_id = body_required_str(body, "entry_id")?;
    let levels = parse_template_levels(body)?;
    let overwrite_existing = body_bool(body, "overwrite_existing", false)?;

    let _guard = state
        .mutation_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let target_root = resolve_subject_for(state, &subject)?;
    let Some(entry) = get_entry(&entry_id) else {
        return Err(ApiError::new(
            404,
            format!("template library entry not found: {entry_id}"),
            format!("entry_id='{entry_id}'"),
        ));
    };
    let mut target_session = Session::new(&target_root).map_err(map_store_error)?;
    let entry_name = entry
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let entry_id_value = entry
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let history_label = format!("导入模板（来自模板库 {entry_name}）");

    let source_provider = |level: &str| entry_templates_for_level(&entry, level);
    let (imported, skipped) = import_variants_into_target(
        state,
        &target_root,
        &mut target_session,
        &levels,
        source_provider,
        overwrite_existing,
        &history_label,
    )?;

    let mut payload = Map::new();
    payload.insert("ok".to_string(), Value::Bool(true));
    payload.insert(
        "subject".to_string(),
        Value::String(path_name(&target_root)),
    );
    payload.insert(
        "source_subject".to_string(),
        Value::String(entry_name.clone()),
    );
    payload.insert(
        "entry_id".to_string(),
        Value::String(entry_id_value),
    );
    payload.insert(
        "entry_name".to_string(),
        Value::String(entry_name),
    );
    payload.insert("imported".to_string(), Value::Object(imported));
    payload.insert("skipped".to_string(), Value::Array(skipped));
    payload.insert(
        "templates".to_string(),
        templates_payload(&target_session),
    );
    Ok(Value::Object(payload))
}

pub fn template_library_delete_payload(state: &ApiState, body: &Body) -> ApiResult<Value> {
    let entry_id = body_required_str(body, "id")?;
    let _guard = state
        .mutation_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let deleted = delete_entry(&entry_id).map_err(map_library_error)?;
    if !deleted {
        return Err(ApiError::new(
            404,
            format!("template library entry not found: {entry_id}"),
            format!("entry_id='{entry_id}'"),
        ));
    }
    let entries = list_entries();
    Ok(json!({
        "ok": true,
        "entries": Value::Array(entries),
    }))
}
