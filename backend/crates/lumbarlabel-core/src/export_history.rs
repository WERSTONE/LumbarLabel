//! Persistent export history stored in the app config directory.
//!
//! Mirrors ``src/lumbarlabel/core/export_history.py``.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Map, Value};
use uuid::Uuid;

use crate::app_settings::{atomic_write_utf8, config_dir, now_iso};

pub const SCHEMA: &str = "lumbarlabel/export-history/1";
pub const MAX_ENTRIES: usize = 100;

static HISTORY_LOCK: Mutex<()> = Mutex::new(());

/// Return a filesystem-safe subject name matching the frontend rules.
pub fn safe_subject_name(subject: &str) -> String {
    let mut output = String::with_capacity(subject.len());
    let mut last_replaced = false;
    for ch in subject.chars() {
        let forbidden = matches!(
            ch,
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
        ) || (ch as u32) <= 0x1f;
        if forbidden {
            if !last_replaced {
                output.push('_');
            }
            last_replaced = true;
        } else {
            output.push(ch);
            last_replaced = false;
        }
    }
    let trimmed = output.trim_matches(|ch: char| ch == '.' || ch.is_whitespace());
    if trimmed.is_empty() {
        "export".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Build the download/export-history filename for one export request.
pub fn export_filename(subject: &str, format_name: &str, confirmed_only: bool) -> String {
    let safe = safe_subject_name(subject);
    let suffix = if confirmed_only { "_confirmed" } else { "" };
    match format_name {
        "qc_report" => format!("{safe}_qc_report.html"),
        "csv" => format!("{safe}{suffix}_measurements.csv.zip"),
        "labelme" => format!("{safe}{suffix}_labelme.zip"),
        "branches" => format!("{safe}{suffix}_branches.csv.zip"),
        _ => format!("{safe}{suffix}_all.zip"),
    }
}

pub fn history_path() -> PathBuf {
    config_dir().join("export_history.json")
}

fn read_entries_unlocked() -> Vec<Value> {
    let path = history_path();
    let Ok(text) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(Value::Object(payload)) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(Value::Array(raw)) = payload.get("entries") else {
        return Vec::new();
    };
    let mut entries: Vec<Value> = raw
        .iter()
        .filter(|item| item.is_object())
        .cloned()
        .collect();
    entries.truncate(MAX_ENTRIES);
    entries
}

fn write_entries_unlocked(entries: &[Value]) -> Result<(), String> {
    let path = history_path();
    let mut payload = Map::new();
    payload.insert("schema".to_string(), Value::String(SCHEMA.to_string()));
    payload.insert(
        "entries".to_string(),
        Value::Array(entries.iter().take(MAX_ENTRIES).cloned().collect()),
    );
    let content = serde_json::to_string_pretty(&Value::Object(payload))
        .map_err(|err| format!("无法序列化导出历史：{err}"))?;
    atomic_write_utf8(&path, &content, true)
}

/// Append one export entry (newest first). Never raises on IO failure.
pub fn append_entry(
    subject: &str,
    format: &str,
    filename: &str,
    confirmed_only: bool,
    series: Option<&str>,
    frame_start: Option<&str>,
    frame_end: Option<&str>,
) -> Value {
    let mut entry = Map::new();
    entry.insert(
        "id".to_string(),
        Value::String(Uuid::new_v4().to_string()),
    );
    entry.insert(
        "subject".to_string(),
        Value::String(subject.to_string()),
    );
    entry.insert(
        "format".to_string(),
        Value::String(format.to_string()),
    );
    entry.insert(
        "series".to_string(),
        series
            .map(|value| Value::String(value.to_string()))
            .unwrap_or(Value::Null),
    );
    entry.insert(
        "frame_start".to_string(),
        frame_start
            .map(|value| Value::String(value.to_string()))
            .unwrap_or(Value::Null),
    );
    entry.insert(
        "frame_end".to_string(),
        frame_end
            .map(|value| Value::String(value.to_string()))
            .unwrap_or(Value::Null),
    );
    entry.insert(
        "confirmed_only".to_string(),
        Value::Bool(confirmed_only),
    );
    entry.insert(
        "filename".to_string(),
        Value::String(filename.to_string()),
    );
    entry.insert("created_at".to_string(), Value::String(now_iso()));
    let entry = Value::Object(entry);

    let result = (|| -> Result<(), String> {
        let _guard = HISTORY_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut entries = read_entries_unlocked();
        entries.insert(0, entry.clone());
        write_entries_unlocked(&entries)
    })();
    // History is best-effort; export must still succeed.
    let _ = result;
    entry
}

/// Return newest-first history entries, optionally filtered by subject.
pub fn list_entries(subject: Option<&str>, limit: i64) -> Vec<Value> {
    let entries = {
        let _guard = HISTORY_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        read_entries_unlocked()
    };
    let entries: Vec<Value> = match subject {
        Some(expected) => entries
            .into_iter()
            .filter(|item| item.get("subject").and_then(Value::as_str) == Some(expected))
            .collect(),
        None => entries,
    };
    if limit <= 0 {
        return Vec::new();
    }
    entries
        .into_iter()
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_settings::{EnvGuard, ENV_TEST_LOCK};
    use tempfile::tempdir;

    #[test]
    fn safe_subject_and_export_filename_rules() {
        assert_eq!(safe_subject_name("0001"), "0001");
        assert_eq!(
            safe_subject_name("a\\b/c:d*e?f\"g<h>i|j\x00\x1fk"),
            "a_b_c_d_e_f_g_h_i_j_k"
        );
        assert_eq!(safe_subject_name("  ..name..  "), "name");
        assert_eq!(safe_subject_name("..."), "export");
        assert_eq!(safe_subject_name(""), "export");
        assert_eq!(safe_subject_name("..a:b.."), "a_b");

        assert_eq!(export_filename("0001", "csv", false), "0001_measurements.csv.zip");
        assert_eq!(
            export_filename("0001", "csv", true),
            "0001_confirmed_measurements.csv.zip"
        );
        assert_eq!(export_filename("0001", "labelme", false), "0001_labelme.zip");
        assert_eq!(
            export_filename("0001", "labelme", true),
            "0001_confirmed_labelme.zip"
        );
        assert_eq!(
            export_filename("0001", "branches", false),
            "0001_branches.csv.zip"
        );
        assert_eq!(
            export_filename("0001", "branches", true),
            "0001_confirmed_branches.csv.zip"
        );
        assert_eq!(export_filename("0001", "all", false), "0001_all.zip");
        assert_eq!(
            export_filename("0001", "all", true),
            "0001_confirmed_all.zip"
        );
        assert_eq!(
            export_filename("0001", "qc_report", false),
            "0001_qc_report.html"
        );
        assert_eq!(
            export_filename("0001", "qc_report", true),
            "0001_qc_report.html"
        );
        assert_eq!(
            export_filename("..a:b..", "csv", false),
            "a_b_measurements.csv.zip"
        );
    }

    #[test]
    fn append_filter_limit_cap_and_corrupt_recovery() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let mut env = EnvGuard::new();
        env.set(
            "LUMBARLABEL_CONFIG_DIR",
            &temp.path().join("config").to_string_lossy(),
        );

        let first = append_entry(
            "0001",
            "csv",
            "0001_measurements.csv.zip",
            false,
            Some("low_dose"),
            None,
            None,
        );
        let second = append_entry(
            "0002",
            "labelme",
            "0002_confirmed_labelme.zip",
            true,
            None,
            None,
            None,
        );
        let third = append_entry(
            "0001",
            "all",
            "0001_all.zip",
            false,
            None,
            Some("f0001"),
            None,
        );
        assert!(first["id"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(first["created_at"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(first["series"] == "low_dose");
        assert!(first["frame_start"].is_null());
        assert_eq!(first["confirmed_only"], false);

        let entries = list_entries(None, 20);
        let ids: Vec<_> = entries
            .iter()
            .map(|entry| entry["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            vec![
                third["id"].as_str().unwrap(),
                second["id"].as_str().unwrap(),
                first["id"].as_str().unwrap()
            ]
        );

        let filtered = list_entries(Some("0001"), 20);
        let formats: Vec<_> = filtered
            .iter()
            .map(|entry| entry["format"].as_str().unwrap())
            .collect();
        assert_eq!(formats, vec!["all", "csv"]);
        assert_eq!(list_entries(Some("0002"), 1)[0]["confirmed_only"], true);
        assert!(list_entries(None, 0).is_empty());
        assert!(list_entries(None, -2).is_empty());

        let path = history_path();
        assert!(path.exists());
        let stored: Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(stored["schema"], "lumbarlabel/export-history/1");

        for index in 0..105 {
            append_entry("0003", "csv", &format!("f{index}.zip"), false, None, None, None);
        }
        let capped = list_entries(None, 200);
        assert_eq!(capped.len(), 100);
        assert_eq!(capped[0]["filename"], "f104.zip");

        fs::write(&path, "{broken").unwrap();
        assert!(list_entries(None, 20).is_empty());
        // Reading corrupt history must not rewrite the file.
        assert_eq!(fs::read_to_string(&path).unwrap(), "{broken");
        let recovered = append_entry("0004", "csv", "recovered.zip", false, None, None, None);
        let listed = list_entries(None, 20);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["id"], recovered["id"]);
        assert!(path.exists());
    }
}
