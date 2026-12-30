//! Per-subject QC thresholds and ignored QC issues.
//!
//! Storage lives in ``<subject>/.anno/qc_settings.json``.  Reads are tolerant:
//! a missing or corrupt file falls back to defaults without renaming/removing
//! the existing file.  Mirrors ``src/lumbarlabel/core/qc_settings.py``.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value};

use crate::app_settings::{atomic_write_utf8, now_iso};

pub const SCHEMA: &str = "lumbarlabel/qc-settings/1";

pub const DEFAULT_THRESHOLDS: [(&str, f64); 4] = [
    ("angle_threshold", 25.0),
    ("shift_ratio", 0.35),
    ("lam_ratio", 0.15),
    ("edge_threshold", 0.25),
];

pub const THRESHOLD_RANGES: [(&str, f64, f64); 4] = [
    ("angle_threshold", 1.0, 120.0),
    ("shift_ratio", 0.05, 2.0),
    ("lam_ratio", 0.02, 2.0),
    ("edge_threshold", 0.0, 1.0),
];

const IGNORE_KEY_FIELDS: [&str; 4] = ["series", "frame", "vertebra", "kind"];

static SETTINGS_LOCK: Mutex<()> = Mutex::new(());

pub fn settings_path(root: &Path) -> PathBuf {
    root.join(".anno").join("qc_settings.json")
}

fn fmt_general(value: f64) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    if value.fract() == 0.0 && value.abs() < 1_000_000.0 {
        return format!("{value:.0}");
    }
    format!("{value}")
}

fn validate_threshold(name: &str, value: &Value) -> Result<f64, String> {
    let Some((_, low, high)) = THRESHOLD_RANGES
        .iter()
        .find(|(candidate, _, _)| *candidate == name)
    else {
        return Err(format!("未知阈值字段：{name}"));
    };
    let number = match value {
        Value::Number(raw) => raw
            .as_f64()
            .ok_or_else(|| format!("阈值 {name} 必须是有限数字"))?,
        _ => return Err(format!("阈值 {name} 必须是数字")),
    };
    if !number.is_finite() {
        return Err(format!("阈值 {name} 必须是有限数字"));
    }
    if number < *low || number > *high {
        return Err(format!(
            "阈值 {name} 超出范围 {}..{}：{}",
            fmt_general(*low),
            fmt_general(*high),
            fmt_general(number)
        ));
    }
    Ok(number)
}

/// Normalize a raw thresholds value (unknown/invalid entries fall back to the
/// default for that field).
pub fn normalize_thresholds(raw: Option<&Value>) -> Value {
    let mut thresholds = Map::new();
    for (name, default) in DEFAULT_THRESHOLDS {
        thresholds.insert(name.to_string(), Value::from(default));
    }
    if let Some(Value::Object(object)) = raw {
        for (name, _) in DEFAULT_THRESHOLDS {
            if let Some(value) = object.get(name) {
                if let Ok(number) = validate_threshold(name, value) {
                    thresholds.insert(name.to_string(), Value::from(number));
                }
            }
        }
    }
    Value::Object(thresholds)
}

pub fn default_thresholds() -> Value {
    normalize_thresholds(None)
}

fn normalize_ignored(raw: Option<&Value>) -> Vec<Value> {
    let mut ignored: Vec<Value> = Vec::new();
    let mut seen: HashSet<(String, String, String, String)> = HashSet::new();
    let Some(Value::Array(items)) = raw else {
        return ignored;
    };
    for item in items {
        let Value::Object(object) = item else {
            continue;
        };
        let mut values: Vec<String> = Vec::with_capacity(4);
        let mut valid = true;
        for field in IGNORE_KEY_FIELDS {
            match object.get(field).and_then(Value::as_str) {
                Some(value) if !value.is_empty() => values.push(value.to_string()),
                _ => {
                    valid = false;
                    break;
                }
            }
        }
        if !valid {
            continue;
        }
        let key = (
            values[0].clone(),
            values[1].clone(),
            values[2].clone(),
            values[3].clone(),
        );
        if !seen.insert(key) {
            continue;
        }
        let note = object
            .get("note")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let created_at = object
            .get("created_at")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(now_iso);
        let mut entry = Map::new();
        entry.insert("series".to_string(), Value::String(values[0].clone()));
        entry.insert("frame".to_string(), Value::String(values[1].clone()));
        entry.insert("vertebra".to_string(), Value::String(values[2].clone()));
        entry.insert("kind".to_string(), Value::String(values[3].clone()));
        entry.insert("note".to_string(), Value::String(note));
        entry.insert("created_at".to_string(), Value::String(created_at));
        ignored.push(Value::Object(entry));
    }
    ignored
}

fn load_settings_unlocked(root: &Path) -> Value {
    let path = settings_path(root);
    let mut raw = Value::Null;
    if path.exists() {
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
                raw = parsed;
            }
        }
    }
    if !raw.is_object() {
        raw = Value::Object(Map::new());
    }
    let mut settings = Map::new();
    settings.insert("schema".to_string(), Value::String(SCHEMA.to_string()));
    settings.insert(
        "thresholds".to_string(),
        normalize_thresholds(raw.get("thresholds")),
    );
    settings.insert(
        "ignored".to_string(),
        Value::Array(normalize_ignored(raw.get("ignored"))),
    );
    Value::Object(settings)
}

fn write_settings_unlocked(root: &Path, settings: &Value) -> Result<(), String> {
    let path = settings_path(root);
    let mut payload = Map::new();
    payload.insert("schema".to_string(), Value::String(SCHEMA.to_string()));
    payload.insert(
        "thresholds".to_string(),
        settings
            .get("thresholds")
            .cloned()
            .unwrap_or_else(default_thresholds),
    );
    payload.insert(
        "ignored".to_string(),
        settings
            .get("ignored")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    );
    let content = serde_json::to_string_pretty(&Value::Object(payload))
        .map_err(|err| format!("无法序列化 QC 设置：{err}"))?;
    atomic_write_utf8(&path, &content, true)
}

/// Return normalized settings (schema + thresholds + ignored list).
pub fn get_settings(root: &Path) -> Value {
    let _guard = SETTINGS_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    load_settings_unlocked(root)
}

/// Validate and persist a partial threshold update, returning settings.
pub fn save_thresholds(root: &Path, updates: &Value) -> Result<Value, String> {
    let Value::Object(object) = updates else {
        return Err("thresholds 必须是对象".to_string());
    };
    let mut validated = Map::new();
    for (name, value) in object {
        let number = validate_threshold(name, value)?;
        validated.insert(name.clone(), Value::from(number));
    }
    let _guard = SETTINGS_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut settings = load_settings_unlocked(root);
    let Some(thresholds) = settings.get_mut("thresholds").and_then(Value::as_object_mut) else {
        return Err("QC 设置结构无效".to_string());
    };
    for (name, value) in validated {
        thresholds.insert(name, value);
    }
    write_settings_unlocked(root, &settings)?;
    Ok(settings)
}

/// Add an ignored-QC rule; duplicate keys are idempotent.
pub fn add_ignored(root: &Path, item: &Value) -> Result<Value, String> {
    let Value::Object(object) = item else {
        return Err("ignore 项必须是对象".to_string());
    };
    let mut values: Vec<String> = Vec::with_capacity(4);
    for field in IGNORE_KEY_FIELDS {
        match object.get(field) {
            Some(Value::String(value)) if !value.trim().is_empty() => {
                values.push(value.clone());
            }
            _ => return Err(format!("忽略项缺少必填字段：{field}")),
        }
    }
    let note = match object.get("note") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(value)) => value.clone(),
        Some(_) => return Err("忽略项 note 必须是字符串".to_string()),
    };
    let mut entry = Map::new();
    entry.insert("series".to_string(), Value::String(values[0].clone()));
    entry.insert("frame".to_string(), Value::String(values[1].clone()));
    entry.insert("vertebra".to_string(), Value::String(values[2].clone()));
    entry.insert("kind".to_string(), Value::String(values[3].clone()));
    entry.insert("note".to_string(), Value::String(note));
    entry.insert("created_at".to_string(), Value::String(now_iso()));
    let entry = Value::Object(entry);
    let key = (
        values[0].clone(),
        values[1].clone(),
        values[2].clone(),
        values[3].clone(),
    );

    let _guard = SETTINGS_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut settings = load_settings_unlocked(root);
    let mut existing: HashSet<(String, String, String, String)> = HashSet::new();
    if let Some(Value::Array(items)) = settings.get("ignored") {
        for skip in items {
            if let Some(obj) = skip.as_object() {
                let field = |name: &str| -> String {
                    match obj.get(name) {
                        Some(Value::String(value)) => value.clone(),
                        Some(Value::Null) | None => String::new(),
                        Some(other) => other.to_string(),
                    }
                };
                existing.insert((
                    field("series"),
                    field("frame"),
                    field("vertebra"),
                    field("kind"),
                ));
            }
        }
    }
    if !existing.contains(&key) {
        if let Some(Value::Array(items)) = settings.get_mut("ignored") {
            items.push(entry);
        }
        write_settings_unlocked(root, &settings)?;
    }
    Ok(settings)
}

/// Convenience wrapper for the API's flat ignore-rule fields.
pub fn add_ignored_fields(
    root: &Path,
    series: &str,
    frame: &str,
    vertebra: &str,
    kind: &str,
    note: Option<&str>,
) -> Result<Value, String> {
    let mut item = Map::new();
    item.insert("series".to_string(), Value::String(series.to_string()));
    item.insert("frame".to_string(), Value::String(frame.to_string()));
    item.insert("vertebra".to_string(), Value::String(vertebra.to_string()));
    item.insert("kind".to_string(), Value::String(kind.to_string()));
    if let Some(note) = note {
        item.insert("note".to_string(), Value::String(note.to_string()));
    }
    add_ignored(root, &Value::Object(item))
}

pub fn clear_ignored(root: &Path) -> Result<Value, String> {
    let _guard = SETTINGS_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut settings = load_settings_unlocked(root);
    let has_ignored = settings
        .get("ignored")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty());
    if let Some(object) = settings.as_object_mut() {
        object.insert("ignored".to_string(), Value::Array(Vec::new()));
    }
    if has_ignored {
        write_settings_unlocked(root, &settings)?;
    }
    Ok(settings)
}

/// Key extraction used for filtering QC issues.
pub trait QcIssueKey {
    fn key_fields(&self) -> [Option<String>; 4];
}

fn value_as_python_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Bool(flag) => {
            if *flag {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

impl QcIssueKey for Value {
    fn key_fields(&self) -> [Option<String>; 4] {
        if let Value::Object(object) = self {
            IGNORE_KEY_FIELDS.map(|field| {
                object
                    .get(field)
                    .filter(|value| !value.is_null())
                    .map(value_as_python_str)
            })
        } else {
            [None, None, None, None]
        }
    }
}

fn issue_key<T: QcIssueKey>(issue: &T) -> (String, String, String, String) {
    let fields = issue.key_fields();
    let at = |index: usize| fields[index].clone().unwrap_or_default();
    (at(0), at(1), at(2), at(3))
}

fn ignored_key_set(ignored: &[Value]) -> HashSet<(String, String, String, String)> {
    let mut keys = HashSet::new();
    for item in ignored {
        let Value::Object(object) = item else {
            continue;
        };
        let field = |name: &str| -> String {
            match object.get(name) {
                None => String::new(),
                Some(Value::Null) => "None".to_string(),
                Some(value) => value_as_python_str(value),
            }
        };
        let key = (
            field("series"),
            field("frame"),
            field("vertebra"),
            field("kind"),
        );
        if !key.0.is_empty() && !key.1.is_empty() && !key.2.is_empty() && !key.3.is_empty() {
            keys.insert(key);
        }
    }
    keys
}

/// Filter out QC issues whose (series, frame, vertebra, kind) key is ignored.
pub fn filter_issues<T: QcIssueKey>(issues: Vec<T>, ignored: &[Value]) -> Vec<T> {
    let ignored_keys = ignored_key_set(ignored);
    issues
        .into_iter()
        .filter(|issue| !ignored_keys.contains(&issue_key(issue)))
        .collect()
}

/// Return all threshold values normalized to defaults + overrides.
pub fn threshold_kwargs(thresholds: Option<&Value>) -> BTreeMap<String, f64> {
    let normalized = normalize_thresholds(thresholds);
    let mut result = BTreeMap::new();
    if let Value::Object(object) = normalized {
        for (name, _) in DEFAULT_THRESHOLDS {
            if let Some(value) = object.get(name).and_then(Value::as_f64) {
                result.insert(name.to_string(), value);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_settings::ENV_TEST_LOCK;
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn defaults_partial_update_and_validation() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let root = temp.path().join("subject");
        let path = settings_path(&root);
        assert_eq!(path, root.join(".anno").join("qc_settings.json"));
        assert!(!root.exists());
        let defaults = get_settings(&root);
        assert_eq!(defaults["thresholds"], json!({
            "angle_threshold": 25.0,
            "shift_ratio": 0.35,
            "lam_ratio": 0.15,
            "edge_threshold": 0.25,
        }));
        assert_eq!(defaults["ignored"], json!([]));
        assert!(!root.exists(), "read must not create .anno");

        let updated = save_thresholds(&root, &json!({"angle_threshold": 12.5})).unwrap();
        assert_eq!(updated["thresholds"]["angle_threshold"], 12.5);
        assert_eq!(updated["thresholds"]["shift_ratio"], 0.35);
        let stored: Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(stored["schema"], "lumbarlabel/qc-settings/1");
        assert_eq!(stored["thresholds"]["angle_threshold"], 12.5);
        let reloaded = get_settings(&root);
        assert_eq!(reloaded["thresholds"]["angle_threshold"], 12.5);
        assert_eq!(reloaded["thresholds"]["shift_ratio"], 0.35);

        let invalid_updates = [
            json!({"angle_threshold": 0}),
            json!({"angle_threshold": 121}),
            json!({"shift_ratio": 0.04}),
            json!({"shift_ratio": 2.01}),
            json!({"lam_ratio": 0.01}),
            json!({"lam_ratio": 2.1}),
            json!({"edge_threshold": -0.1}),
            json!({"edge_threshold": 1.1}),
            json!({"unknown": 1.0}),
            json!({"angle_threshold": "25"}),
            json!({"angle_threshold": true}),
        ];
        for bad in invalid_updates {
            assert!(
                save_thresholds(&root, &bad).is_err(),
                "expected invalid update to fail: {bad}"
            );
        }
        assert_eq!(
            get_settings(&root)["thresholds"]["angle_threshold"],
            12.5
        );
        assert_eq!(
            save_thresholds(&root, &json!(["bad"])).unwrap_err(),
            "thresholds 必须是对象"
        );
        assert_eq!(
            save_thresholds(&root, &json!({"unknown": 1})).unwrap_err(),
            "未知阈值字段：unknown"
        );
        assert_eq!(
            save_thresholds(&root, &json!({"angle_threshold": "25"})).unwrap_err(),
            "阈值 angle_threshold 必须是数字"
        );
        assert_eq!(
            save_thresholds(&root, &json!({"angle_threshold": true})).unwrap_err(),
            "阈值 angle_threshold 必须是数字"
        );
        assert_eq!(
            save_thresholds(&root, &json!({"angle_threshold": 121})).unwrap_err(),
            "阈值 angle_threshold 超出范围 1..120：121"
        );
        assert_eq!(
            save_thresholds(&root, &json!({"shift_ratio": 0.04})).unwrap_err(),
            "阈值 shift_ratio 超出范围 0.05..2：0.04"
        );
    }

    #[test]
    fn corrupt_settings_falls_back_without_renaming() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("corrupt");
        let path = settings_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{broken json").unwrap();
        let settings = get_settings(&root);
        assert_eq!(settings["thresholds"], default_thresholds());
        assert_eq!(settings["ignored"], json!([]));
        assert!(path.exists());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{broken json");
        let entries: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("qc_settings.json.corrupt-")
            })
            .collect();
        assert!(entries.is_empty());
    }

    #[test]
    fn stored_thresholds_and_ignored_are_normalized() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("subject");
        let path = settings_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            json!({
                "schema": "lumbarlabel/qc-settings/1",
                "thresholds": {
                    "angle_threshold": 50,
                    "edge_threshold": 2,
                    "unknown": 5
                },
                "ignored": [
                    {"series": "s", "frame": "f", "vertebra": "L3", "kind": "k", "note": 5},
                    {"series": "s", "frame": "f", "vertebra": "L3", "kind": "k", "note": "dup"},
                    {"series": "", "frame": "f", "vertebra": "L3", "kind": "k"},
                    {"series": "s", "frame": "f", "vertebra": "L2", "kind": "k", "note": "ok", "created_at": "2024-01-01T00:00:00+00:00"},
                    "bad"
                ]
            })
            .to_string(),
        )
        .unwrap();
        let settings = get_settings(&root);
        assert_eq!(settings["thresholds"]["angle_threshold"], 50.0);
        assert_eq!(settings["thresholds"]["edge_threshold"], 0.25);
        assert!(settings["thresholds"].get("unknown").is_none());
        let ignored = settings["ignored"].as_array().unwrap();
        assert_eq!(ignored.len(), 2);
        assert_eq!(ignored[0]["note"], "");
        assert!(!ignored[0]["created_at"].as_str().unwrap().is_empty());
        assert_eq!(ignored[1]["vertebra"], "L2");
        assert_eq!(ignored[1]["note"], "ok");
        assert_eq!(ignored[1]["created_at"], "2024-01-01T00:00:00+00:00");
    }

    #[test]
    fn ignored_rules_dedupe_filter_and_clear() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("subject");
        let item = json!({
            "series": "low_dose",
            "frame": "f0003.jpg",
            "vertebra": "L3",
            "kind": "angle_jump",
            "note": "已知伪影",
        });
        let first = add_ignored(&root, &item).unwrap();
        let first_ignored = first["ignored"].as_array().unwrap();
        assert_eq!(first_ignored.len(), 1);
        assert_eq!(first_ignored[0]["note"], "已知伪影");
        assert!(!first_ignored[0]["created_at"].as_str().unwrap().is_empty());

        let mut duplicate_item = item.clone();
        duplicate_item["note"] = json!("另一个备注");
        let duplicate = add_ignored(&root, &duplicate_item).unwrap();
        let dup_ignored = duplicate["ignored"].as_array().unwrap();
        assert_eq!(dup_ignored.len(), 1);
        assert_eq!(dup_ignored[0]["note"], "已知伪影");

        let issues = vec![
            json!({"series": "low_dose", "frame": "f0003.jpg", "vertebra": "L3", "kind": "angle_jump"}),
            json!({"series": "low_dose", "frame": "f0004.jpg", "vertebra": "L3", "kind": "angle_jump"}),
            json!({"series": "low_dose", "frame": "f0003.jpg", "vertebra": "L2", "kind": "angle_jump"}),
        ];
        let filtered = filter_issues(issues, dup_ignored);
        let pairs: Vec<_> = filtered
            .iter()
            .map(|issue| {
                (
                    issue["frame"].as_str().unwrap(),
                    issue["vertebra"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(pairs, vec![("f0004.jpg", "L3"), ("f0003.jpg", "L2")]);

        let cleared = clear_ignored(&root).unwrap();
        assert_eq!(cleared["ignored"], json!([]));
        assert_eq!(get_settings(&root)["ignored"], json!([]));

        assert_eq!(
            add_ignored(&root, &json!(["bad"])).unwrap_err(),
            "ignore 项必须是对象"
        );
        assert_eq!(
            add_ignored(
                &root,
                &json!({"series": "s", "frame": "f", "vertebra": "L3", "kind": ""})
            )
            .unwrap_err(),
            "忽略项缺少必填字段：kind"
        );
        assert_eq!(
            add_ignored(
                &root,
                &json!({"series": "s", "frame": "f", "vertebra": "L3", "kind": "k", "note": 3})
            )
            .unwrap_err(),
            "忽略项 note 必须是字符串"
        );
    }

    #[test]
    fn threshold_kwargs_and_fields_helper() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("subject");
        let kwargs = threshold_kwargs(Some(&json!({"angle_threshold": 30})));
        assert_eq!(kwargs["angle_threshold"], 30.0);
        assert_eq!(kwargs["edge_threshold"], 0.25);
        assert_eq!(kwargs.len(), 4);

        let settings = add_ignored_fields(
            &root,
            "low_dose",
            "f1.jpg",
            "L3",
            "angle_jump",
            Some("note"),
        )
        .unwrap();
        assert_eq!(settings["ignored"][0]["note"], "note");
    }
}
