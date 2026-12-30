//! Shared local template library stored in the app config directory.
//!
//! Mirrors `src/lumbarlabel/core/template_library.py`.  The library lives at
//! `config_dir()/template_library.json`; missing or corrupt files fall back to
//! an empty library without modifying or renaming the existing file.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value};
use uuid::Uuid;

use crate::app_settings::config_dir;
use crate::models::{now_iso, VERTEBRAE};
use crate::session::Session;

pub const LIBRARY_SCHEMA: &str = "lumbarlabel/template-library/1";
pub const LIBRARY_FILENAME: &str = "template_library.json";
pub const MAX_NAME_LENGTH: usize = 80;
pub const MAX_ENTRIES: usize = 100;

static LIBRARY_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateLibraryConflictError {
    pub message: String,
}

impl TemplateLibraryConflictError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for TemplateLibraryConflictError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TemplateLibraryConflictError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateLibraryError {
    Conflict(TemplateLibraryConflictError),
    Validation(String),
    Io(String),
}

impl TemplateLibraryError {
    pub fn is_conflict(&self) -> bool {
        matches!(self, Self::Conflict(_))
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Conflict(err) => &err.message,
            Self::Validation(message) => message,
            Self::Io(message) => message,
        }
    }
}

impl fmt::Display for TemplateLibraryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for TemplateLibraryError {}

impl From<TemplateLibraryConflictError> for TemplateLibraryError {
    fn from(value: TemplateLibraryConflictError) -> Self {
        Self::Conflict(value)
    }
}

pub fn library_path() -> PathBuf {
    config_dir().join(LIBRARY_FILENAME)
}

fn empty_library() -> Value {
    let mut map = Map::new();
    map.insert(
        "schema".to_string(),
        Value::String(LIBRARY_SCHEMA.to_string()),
    );
    map.insert("entries".to_string(), Value::Array(Vec::new()));
    Value::Object(map)
}

fn normalize_entry(raw: &Value) -> Option<Value> {
    let object = raw.as_object()?;
    let entry_id = object.get("id").and_then(Value::as_str)?;
    if entry_id.is_empty() {
        return None;
    }
    let name = object.get("name").and_then(Value::as_str)?;
    if name.is_empty() {
        return None;
    }
    let templates = object.get("templates").and_then(Value::as_object)?;
    let vertebrae: Vec<Value> = object
        .get("vertebrae")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(|s| Value::String(s.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let mut normalized_templates = Map::new();
    for (level, items) in templates {
        let Some(items) = items.as_array() else {
            continue;
        };
        let valid_items: Vec<Value> = items
            .iter()
            .filter(|item| item.is_object())
            .cloned()
            .collect();
        if !valid_items.is_empty() {
            normalized_templates.insert(level.clone(), Value::Array(valid_items));
        }
    }
    if normalized_templates.is_empty() {
        return None;
    }
    let source_subject = object
        .get("source_subject")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let created_at = object
        .get("created_at")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut entry = Map::new();
    entry.insert("id".to_string(), Value::String(entry_id.to_string()));
    entry.insert("name".to_string(), Value::String(name.to_string()));
    entry.insert(
        "source_subject".to_string(),
        Value::String(source_subject),
    );
    entry.insert("created_at".to_string(), Value::String(created_at));
    entry.insert("vertebrae".to_string(), Value::Array(vertebrae));
    entry.insert(
        "templates".to_string(),
        Value::Object(normalized_templates),
    );
    Some(Value::Object(entry))
}

fn load_library_unlocked() -> Value {
    let path = library_path();
    let Ok(text) = fs::read_to_string(&path) else {
        return empty_library();
    };
    let Ok(payload) = serde_json::from_str::<Value>(&text) else {
        return empty_library();
    };
    let Some(object) = payload.as_object() else {
        return empty_library();
    };
    if object.get("schema").and_then(Value::as_str) != Some(LIBRARY_SCHEMA) {
        return empty_library();
    }
    let Some(raw_entries) = object.get("entries").and_then(Value::as_array) else {
        return empty_library();
    };
    let mut entries = Vec::new();
    for raw in raw_entries {
        if let Some(entry) = normalize_entry(raw) {
            entries.push(entry);
        }
    }
    let mut result = Map::new();
    result.insert(
        "schema".to_string(),
        Value::String(LIBRARY_SCHEMA.to_string()),
    );
    result.insert("entries".to_string(), Value::Array(entries));
    Value::Object(result)
}

fn write_library_unlocked(entries: &[Value]) -> Result<(), TemplateLibraryError> {
    let path = library_path();
    let mut payload = Map::new();
    payload.insert(
        "schema".to_string(),
        Value::String(LIBRARY_SCHEMA.to_string()),
    );
    payload.insert("entries".to_string(), Value::Array(entries.to_vec()));
    let content = serde_json::to_string_pretty(&Value::Object(payload))
        .map_err(|err| TemplateLibraryError::Io(format!("无法序列化模板库：{err}")))?;
    crate::app_settings::atomic_write_utf8(&path, &content, false)
        .map_err(TemplateLibraryError::Io)
}

/// Load the normalized library payload.  Missing/corrupt files yield an empty
/// library (`Ok`) without touching the existing file, matching Python.
pub fn load_library() -> Result<Value, TemplateLibraryError> {
    let _guard = LIBRARY_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Ok(load_library_unlocked())
}

pub fn load_library_lossy() -> Value {
    load_library().unwrap_or_else(|_| empty_library())
}

/// List entries newest first by `created_at` (then `id` for stability).
pub fn list_entries() -> Vec<Value> {
    let payload = {
        let _guard = LIBRARY_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        load_library_unlocked()
    };
    let mut entries = payload
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    entries.sort_by(|a, b| {
        let key = |item: &Value| -> (String, String) {
            (
                item.get("created_at")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                item.get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            )
        };
        key(b).cmp(&key(a))
    });
    entries
}

pub fn get_entry(entry_id: &str) -> Option<Value> {
    let _guard = LIBRARY_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let payload = load_library_unlocked();
    payload
        .get("entries")
        .and_then(Value::as_array)
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| entry.get("id").and_then(Value::as_str) == Some(entry_id))
                .cloned()
        })
}

fn validate_name(name: &str) -> Result<String, TemplateLibraryError> {
    let cleaned = name.trim();
    if cleaned.is_empty() {
        return Err(TemplateLibraryError::Validation(
            "template library name must not be empty".to_string(),
        ));
    }
    if cleaned.chars().count() > MAX_NAME_LENGTH {
        return Err(TemplateLibraryError::Validation(format!(
            "template library name is too long (max {MAX_NAME_LENGTH} characters)"
        )));
    }
    Ok(cleaned.to_string())
}

fn validate_vertebrae(
    vertebrae: Option<&[String]>,
) -> Result<Vec<String>, TemplateLibraryError> {
    let values: Vec<String> = match vertebrae {
        None => VERTEBRAE.iter().map(|level| (*level).to_string()).collect(),
        Some(items) => items.to_vec(),
    };
    let mut levels: Vec<String> = Vec::new();
    for item in values {
        if !VERTEBRAE.contains(&item.as_str()) {
            let rendered = item.replace('\\', "\\\\").replace('\'', "\\'");
            return Err(TemplateLibraryError::Validation(format!(
                "unknown vertebra: '{rendered}'"
            )));
        }
        if !levels.iter().any(|existing| existing == &item) {
            levels.push(item);
        }
    }
    Ok(levels)
}

fn collect_templates(
    session: &Session,
    levels: &[String],
) -> (Vec<String>, Map<String, Value>) {
    let mut selected_vertebrae: Vec<String> = Vec::new();
    let mut templates: Map<String, Value> = Map::new();
    for level in levels {
        let active = session.template(level);
        let mut variants = session.template_variants_for(level);
        if variants.is_empty() {
            if let Some(active) = active {
                variants = vec![active.clone()];
            }
        }
        if variants.is_empty() {
            continue;
        }
        let mut rows: Vec<Value> = Vec::new();
        for item in &variants {
            let mut payload = item.to_dict();
            let is_active = match active {
                Some(active) => {
                    item.source_image == active.source_image
                        && item.version == active.version
                }
                None => false,
            };
            if let Value::Object(map) = &mut payload {
                map.insert("active".to_string(), Value::Bool(is_active));
            }
            rows.push(payload);
        }
        selected_vertebrae.push(level.clone());
        templates.insert(level.clone(), Value::Array(rows));
    }
    (selected_vertebrae, templates)
}

fn build_entry(
    id: &str,
    name: &str,
    source_subject: &str,
    created_at: &str,
    vertebrae: Vec<String>,
    templates: Map<String, Value>,
) -> Value {
    let mut entry = Map::new();
    entry.insert("id".to_string(), Value::String(id.to_string()));
    entry.insert("name".to_string(), Value::String(name.to_string()));
    entry.insert(
        "source_subject".to_string(),
        Value::String(source_subject.to_string()),
    );
    entry.insert(
        "created_at".to_string(),
        Value::String(created_at.to_string()),
    );
    entry.insert(
        "vertebrae".to_string(),
        Value::Array(vertebrae.into_iter().map(Value::String).collect()),
    );
    entry.insert("templates".to_string(), Value::Object(templates));
    Value::Object(entry)
}

/// Save a snapshot of a subject's templates into the shared library.
///
/// `overwrite = true` replaces the existing entry with the same trimmed name
/// while keeping its original `id`.
pub fn save_entry_from_session(
    session: &Session,
    name: &str,
    vertebrae: Option<&[String]>,
    overwrite: bool,
) -> Result<Value, TemplateLibraryError> {
    let cleaned_name = validate_name(name)?;
    let levels = validate_vertebrae(vertebrae)?;
    let (selected_vertebrae, templates) = collect_templates(session, &levels);
    if selected_vertebrae.is_empty() {
        return Err(TemplateLibraryError::Validation(
            "no templates selected for the requested vertebrae".to_string(),
        ));
    }
    let source_subject = session
        .root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();

    let _guard = LIBRARY_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let payload = load_library_unlocked();
    let mut entries: Vec<Value> = payload
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let existing_index = entries.iter().position(|item| {
        item.get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            == cleaned_name
    });
    if existing_index.is_some() && !overwrite {
        return Err(TemplateLibraryError::Conflict(
            TemplateLibraryConflictError::new(format!(
                "template library entry already exists: {cleaned_name}"
            )),
        ));
    }
    let now = now_iso();
    let entry = match existing_index {
        None => {
            if entries.len() >= MAX_ENTRIES {
                return Err(TemplateLibraryError::Validation(format!(
                    "template library is full (max {MAX_ENTRIES} entries)"
                )));
            }
            let id = Uuid::new_v4().simple().to_string()[..10].to_string();
            let entry = build_entry(
                &id,
                &cleaned_name,
                &source_subject,
                &now,
                selected_vertebrae,
                templates,
            );
            entries.push(entry.clone());
            entry
        }
        Some(index) => {
            let id = entries[index]
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| {
                    Uuid::new_v4().simple().to_string()[..10].to_string()
                });
            let entry = build_entry(
                &id,
                &cleaned_name,
                &source_subject,
                &now,
                selected_vertebrae,
                templates,
            );
            entries[index] = entry.clone();
            entry
        }
    };
    write_library_unlocked(&entries)?;
    Ok(entry)
}

pub fn save_entry_from_subject<P: AsRef<Path>>(
    root: P,
    name: &str,
    vertebrae: Option<&[String]>,
    overwrite: bool,
) -> Result<Value, TemplateLibraryError> {
    let session = Session::new(root.as_ref())
        .map_err(|err| TemplateLibraryError::Validation(err.to_string()))?;
    save_entry_from_session(&session, name, vertebrae, overwrite)
}

/// Path-based convenience wrapper mirroring Python `save_entry(root, ...)`.
pub fn save_entry<P: AsRef<Path>>(
    root: P,
    name: &str,
    vertebrae: Option<&[String]>,
    overwrite: bool,
) -> Result<Value, TemplateLibraryError> {
    save_entry_from_subject(root, name, vertebrae, overwrite)
}

/// Delete an entry by id; returns `Ok(false)` when it does not exist.
pub fn delete_entry(entry_id: &str) -> Result<bool, TemplateLibraryError> {
    let _guard = LIBRARY_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let payload = load_library_unlocked();
    let entries = payload
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let remaining: Vec<Value> = entries
        .iter()
        .filter(|entry| entry.get("id").and_then(Value::as_str) != Some(entry_id))
        .cloned()
        .collect();
    if remaining.len() == entries.len() {
        return Ok(false);
    }
    write_library_unlocked(&remaining)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_settings::{EnvGuard, ENV_TEST_LOCK};
    use crate::models::Template;
    use serde_json::json;
    use tempfile::tempdir;

    fn template(vertebra: &str, source: &str, sign: i32) -> Template {
        Template::build(
            vertebra,
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            source,
            sign,
            2.0,
        )
        .unwrap()
    }

    fn save_template(root: &Path, vertebra: &str, source: &str, sign: i32) {
        let mut session = Session::new(root).unwrap();
        let mut item = template(vertebra, source, sign);
        session.save_template(&mut item).unwrap();
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    fn setup_env(temp: &tempfile::TempDir) -> (EnvGuard, PathBuf, PathBuf) {
        let _ = temp;
        let mut env = EnvGuard::new();
        let config = temp.path().join("config");
        let data_root = temp.path().join("data");
        fs::create_dir_all(&data_root).unwrap();
        env.set("LUMBARLABEL_CONFIG_DIR", &config.to_string_lossy());
        env.remove("LUMBARLABEL_DATA_ROOT");
        env.remove("LUMBARLABEL_ALLOW_ANY_PATH");
        (env, config, data_root)
    }

    #[test]
    fn save_list_conflict_overwrite_and_active_flags() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let (_env, config, data_root) = setup_env(&temp);
        let source = data_root.join("源对象");
        fs::create_dir_all(&source).unwrap();
        save_template(&source, "L1", "R01.jpg", 1);
        save_template(&source, "L1", "R02.jpg", -1);
        save_template(&source, "L2", "R03.jpg", 1);

        let entry = save_entry(
            &source,
            "  我的模板  ",
            Some(&strings(&["L1", "L2", "L3"])),
            false,
        )
        .unwrap();
        assert_eq!(entry["name"], "我的模板");
        assert_eq!(entry["id"].as_str().unwrap().chars().count(), 10);
        assert_eq!(entry["source_subject"], "源对象");
        assert!(!entry["created_at"].as_str().unwrap().is_empty());
        assert_eq!(entry["vertebrae"], json!(["L1", "L2"]));
        let l1 = entry["templates"]["L1"].as_array().unwrap();
        let sources: Vec<&str> = l1
            .iter()
            .map(|item| item["source_image"].as_str().unwrap())
            .collect();
        assert_eq!(sources, vec!["R01.jpg", "R02.jpg"]);
        let active: Vec<bool> = l1
            .iter()
            .map(|item| item["active"].as_bool().unwrap())
            .collect();
        assert_eq!(active, vec![false, true]);
        let signs: Vec<i64> = l1
            .iter()
            .map(|item| item["sign"].as_i64().unwrap())
            .collect();
        assert_eq!(signs, vec![1, -1]);
        assert_eq!(entry["templates"]["L2"][0]["active"], true);

        let library_file = config.join("template_library.json");
        assert!(library_file.is_file());
        let loaded = load_library().unwrap();
        assert_eq!(loaded["schema"], LIBRARY_SCHEMA);
        assert_eq!(loaded["entries"][0]["id"], entry["id"]);
        assert_eq!(list_entries()[0], entry);
        assert_eq!(get_entry(entry["id"].as_str().unwrap()).unwrap(), entry);

        let conflict = save_entry(
            &source,
            "我的模板",
            Some(&strings(&["L1"])),
            false,
        )
        .unwrap_err();
        assert!(conflict.is_conflict(), "{conflict:?}");
        assert!(conflict.message().contains("already exists"));

        save_template(&source, "L1", "R04.jpg", 1);
        let overwritten =
            save_entry(&source, "我的模板", None, true).unwrap();
        assert_eq!(overwritten["id"], entry["id"]);
        let sources: Vec<&str> = overwritten["templates"]["L1"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["source_image"].as_str().unwrap())
            .collect();
        assert_eq!(sources, vec!["R01.jpg", "R02.jpg", "R04.jpg"]);
        let flags: Vec<bool> = overwritten["templates"]["L1"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["active"].as_bool().unwrap())
            .collect();
        assert_eq!(flags, vec![false, false, true]);
        assert_eq!(list_entries().len(), 1);
    }

    #[test]
    fn validation_rejects_bad_input_and_empty_selection() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let (_env, _config, data_root) = setup_env(&temp);
        let source = data_root.join("源对象");
        let empty = data_root.join("空对象");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&empty).unwrap();
        save_template(&source, "L1", "R01.jpg", 1);

        let no_templates = save_entry(&empty, "空模板", None, false).unwrap_err();
        assert!(!no_templates.is_conflict());
        assert_eq!(
            no_templates.message(),
            "no templates selected for the requested vertebrae"
        );

        let blank = save_entry(&source, "   ", None, false).unwrap_err();
        assert_eq!(blank.message(), "template library name must not be empty");

        let long_name = "x".repeat(81);
        let long = save_entry(&source, &long_name, None, false).unwrap_err();
        assert_eq!(
            long.message(),
            "template library name is too long (max 80 characters)"
        );

        let bad_vertebra =
            save_entry(&source, "坏椎体", Some(&strings(&["L9"])), false)
                .unwrap_err();
        assert_eq!(
            bad_vertebra.message(),
            "unknown vertebra: 'L9'"
        );
        assert!(list_entries().is_empty());
    }

    #[test]
    fn delete_entry_and_missing_ids() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let (_env, _config, data_root) = setup_env(&temp);
        let source = data_root.join("源对象");
        fs::create_dir_all(&source).unwrap();
        save_template(&source, "L1", "R01.jpg", 1);
        let entry = save_entry(&source, "待删除", None, false).unwrap();
        let id = entry["id"].as_str().unwrap().to_string();

        assert!(delete_entry(&id).unwrap());
        assert_eq!(load_library().unwrap()["entries"], json!([]));
        assert!(get_entry(&id).is_none());
        assert!(!delete_entry(&id).unwrap());
        assert!(!delete_entry("none").unwrap());
    }

    #[test]
    fn corrupt_library_falls_back_without_modifying_and_recovers_on_save() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let (_env, config, data_root) = setup_env(&temp);
        let source = data_root.join("源对象");
        fs::create_dir_all(&source).unwrap();
        save_template(&source, "S1", "低剂量/R01.jpg", -1);
        let entry = save_entry(&source, "跨根共享", None, false).unwrap();
        let id = entry["id"].as_str().unwrap().to_string();

        let library_file = config.join("template_library.json");
        fs::write(&library_file, "{corrupt").unwrap();
        assert_eq!(
            load_library().unwrap(),
            json!({"schema": LIBRARY_SCHEMA, "entries": []})
        );
        assert_eq!(
            load_library_lossy(),
            json!({"schema": LIBRARY_SCHEMA, "entries": []})
        );
        assert!(list_entries().is_empty());
        assert!(get_entry(&id).is_none());
        assert!(!delete_entry(&id).unwrap());
        assert_eq!(fs::read_to_string(&library_file).unwrap(), "{corrupt");

        let source2 = data_root.join("源对象2");
        fs::create_dir_all(&source2).unwrap();
        save_template(&source2, "L1", "R02.jpg", 1);
        let fresh = save_entry(&source2, "恢复后", None, false).unwrap();
        assert_eq!(fresh["name"], "恢复后");
        let names: Vec<String> = load_library().unwrap()["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, vec!["恢复后"]);
    }

    #[test]
    fn library_full_and_non_latest_active_variant() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let (_env, config, data_root) = setup_env(&temp);
        let source = data_root.join("源对象");
        fs::create_dir_all(&source).unwrap();
        save_template(&source, "L1", "R01.jpg", 1);
        save_template(&source, "L1", "R02.jpg", -1);
        let mut session = Session::new(&source).unwrap();
        assert!(session.select_template("L1", "R01.jpg", None).unwrap());
        let entry = save_entry_from_session(
            &session,
            "激活非最新",
            Some(&strings(&["L1"])),
            false,
        )
        .unwrap();
        let flags: Vec<bool> = entry["templates"]["L1"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["active"].as_bool().unwrap())
            .collect();
        assert_eq!(flags, vec![true, false]);
        let versions: Vec<i64> = entry["templates"]["L1"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["version"].as_i64().unwrap())
            .collect();
        assert_eq!(versions, vec![1, 2]);

        // Fill the library to MAX_ENTRIES and try saving a new entry.
        fs::create_dir_all(&config).unwrap();
        let entries: Vec<Value> = (0..MAX_ENTRIES)
            .map(|index| {
                json!({
                    "id": format!("id{index:08}"),
                    "name": format!("entry-{index}"),
                    "source_subject": "src",
                    "created_at": "2024-01-01T00:00:00+00:00",
                    "vertebrae": ["L1"],
                    "templates": {"L1": [{"source_image": "x.jpg", "version": 1}]}
                })
            })
            .collect();
        fs::write(
            config.join("template_library.json"),
            serde_json::to_string_pretty(&json!({
                "schema": LIBRARY_SCHEMA,
                "entries": entries
            }))
            .unwrap(),
        )
        .unwrap();
        let full = save_entry(&source, "新的", None, false).unwrap_err();
        assert!(!full.is_conflict());
        assert_eq!(
            full.message(),
            format!("template library is full (max {MAX_ENTRIES} entries)")
        );
        // Overwriting an existing name is still allowed when full.
        let overwritten = save_entry(&source, "entry-0", None, true).unwrap();
        assert_eq!(overwritten["id"], "id00000000");
    }

    #[test]
    fn normalization_skips_malformed_entries_and_preserves_valid_ones() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let (_env, config, data_root) = setup_env(&temp);
        fs::create_dir_all(&config).unwrap();
        let payload = json!({
            "schema": LIBRARY_SCHEMA,
            "entries": [
                "bad",
                {"id": "", "name": "x", "templates": {"L1": [{}]}},
                {"id": "a", "name": "n", "templates": {"L1": ["notdict"]}},
                {
                    "id": "good",
                    "name": "有效",
                    "source_subject": 5,
                    "created_at": null,
                    "vertebrae": ["L1", 3, "S1"],
                    "templates": {"L1": [{"x": 1}, "bad"], "L2": "bad"}
                }
            ]
        });
        fs::write(
            config.join("template_library.json"),
            serde_json::to_string(&payload).unwrap(),
        )
        .unwrap();
        let loaded = load_library().unwrap();
        let entries = loaded["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry["id"], "good");
        assert_eq!(entry["source_subject"], "");
        assert_eq!(entry["created_at"], "");
        assert_eq!(entry["vertebrae"], json!(["L1", "S1"]));
        assert_eq!(entry["templates"], json!({"L1": [{"x": 1}]}));
        // A schema mismatch also yields an empty library.
        fs::write(
            config.join("template_library.json"),
            json!({"schema": "other", "entries": [{"id": "x", "name": "n", "templates": {"L1": [{}]}}]}).to_string(),
        )
        .unwrap();
        assert_eq!(load_library().unwrap()["entries"], json!([]));
        let _ = data_root;
    }
}
