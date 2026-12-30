use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use lumbarlabel_core::models::now_iso;
use lumbarlabel_core::store::{file_lock, StoreError};
use serde_json::{json, Map, Value};

use crate::common::{map_store_error, ApiError, ApiResult};

pub const HISTORY_LIMIT: usize = 30;

#[derive(Debug, Clone)]
pub struct FileSnapshot {
    pub path: PathBuf,
    pub existed: bool,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub label: String,
    pub before: Vec<FileSnapshot>,
    pub after: Vec<FileSnapshot>,
    pub created_at: String,
    pub series: Option<String>,
    pub frame: Option<String>,
}

#[derive(Debug, Default)]
pub struct HistoryState {
    pub undo: Vec<HistoryEntry>,
    pub redo: Vec<HistoryEntry>,
}

pub fn capture_history_files(paths: &[PathBuf]) -> ApiResult<Vec<FileSnapshot>> {
    let mut snapshots = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        let key = path.to_string_lossy().into_owned();
        if !seen.insert(key) {
            continue;
        }
        match fs::read(path) {
            Ok(data) => snapshots.push(FileSnapshot {
                path: path.clone(),
                existed: true,
                data,
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                snapshots.push(FileSnapshot {
                    path: path.clone(),
                    existed: false,
                    data: Vec::new(),
                })
            }
            Err(err) => {
                return Err(ApiError::internal(
                    "failed to capture undo snapshot",
                    format!("{}: {err}", path.display()),
                ))
            }
        }
    }
    Ok(snapshots)
}

pub fn restore_history_files(snapshots: &[FileSnapshot], locked: bool) -> ApiResult<()> {
    for snapshot in snapshots {
        let path = &snapshot.path;
        let _guard = if locked {
            None
        } else {
            Some(file_lock(path).map_err(map_store_error)?)
        };
        if snapshot.existed {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|err| {
                    ApiError::internal(
                        "failed to restore history snapshot",
                        format!("{}: {err}", path.display()),
                    )
                })?;
            }
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let temp = path.with_file_name(format!(
                ".{file_name}.restore-{}",
                uuid::Uuid::new_v4().simple()
            ));
            let write_result = fs::write(&temp, &snapshot.data)
                .and_then(|_| fs::rename(&temp, path));
            let _ = fs::remove_file(&temp);
            if let Err(err) = write_result {
                return Err(ApiError::internal(
                    "failed to restore history snapshot",
                    format!("{}: {err}", path.display()),
                ));
            }
        } else {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(ApiError::internal(
                        "failed to restore history snapshot",
                        format!("{}: {err}", path.display()),
                    ))
                }
            }
        }
    }
    Ok(())
}

pub fn snapshots_match(first: &[FileSnapshot], second: &[FileSnapshot]) -> bool {
    if first.len() != second.len() {
        return false;
    }
    first.iter().zip(second.iter()).all(|(left, right)| {
        left.path == right.path && left.existed == right.existed && left.data == right.data
    })
}

pub fn record_history_entry(
    history: &mut HistoryState,
    label: &str,
    before: Vec<FileSnapshot>,
    series: Option<String>,
    frame: Option<String>,
) -> ApiResult<bool> {
    let paths: Vec<PathBuf> = before.iter().map(|snapshot| snapshot.path.clone()).collect();
    let after = capture_history_files(&paths)?;
    if snapshots_match(&before, &after) {
        return Ok(false);
    }
    let entry = HistoryEntry {
        label: label.to_string(),
        before,
        after,
        created_at: now_iso(),
        series,
        frame,
    };
    history.undo.push(entry);
    if history.undo.len() > HISTORY_LIMIT {
        let excess = history.undo.len() - HISTORY_LIMIT;
        history.undo.drain(0..excess);
    }
    history.redo.clear();
    Ok(true)
}

pub fn history_state_payload(history: &HistoryState) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert(
        "can_undo".to_string(),
        Value::Bool(!history.undo.is_empty()),
    );
    map.insert(
        "can_redo".to_string(),
        Value::Bool(!history.redo.is_empty()),
    );
    map.insert(
        "undo_label".to_string(),
        history
            .undo
            .last()
            .map(|entry| Value::String(entry.label.clone()))
            .unwrap_or(Value::Null),
    );
    map.insert(
        "redo_label".to_string(),
        history
            .redo
            .last()
            .map(|entry| Value::String(entry.label.clone()))
            .unwrap_or(Value::Null),
    );
    map.insert(
        "undo_count".to_string(),
        Value::from(history.undo.len() as i64),
    );
    map.insert(
        "redo_count".to_string(),
        Value::from(history.redo.len() as i64),
    );
    map
}

pub fn history_state_value(history: &HistoryState) -> Value {
    Value::Object(history_state_payload(history))
}

/// Apply one undo/redo step. Caller must hold the state mutation lock.
pub fn apply_history_step(
    history: &mut HistoryState,
    direction: &str,
) -> ApiResult<(HistoryEntry, Map<String, Value>)> {
    if direction != "undo" && direction != "redo" {
        return Err(ApiError::bad_request(
            "invalid history direction",
            format!("unknown direction: {direction}"),
        ));
    }
    let entry = if direction == "undo" {
        history.undo.last().cloned()
    } else {
        history.redo.last().cloned()
    };
    let Some(entry) = entry else {
        return Err(ApiError::new(
            409,
            format!("nothing to {direction}"),
            format!("{direction} stack is empty"),
        ));
    };
    let (expected, target_snapshots) = if direction == "undo" {
        (&entry.after, &entry.before)
    } else {
        (&entry.before, &entry.after)
    };
    let paths: Vec<PathBuf> = expected.iter().map(|snapshot| snapshot.path.clone()).collect();
    let mut guards = Vec::with_capacity(paths.len());
    for path in &paths {
        guards.push(file_lock(path).map_err(map_store_error)?);
    }
    let current = capture_history_files(&paths)?;
    if !snapshots_match(expected, &current) {
        return Err(ApiError::new(
            409,
            "标注文件已被外部修改，无法撤销/重做；请先重新载入当前帧",
            "annotation files changed since this history step; history preserved, reload and retry",
        ));
    }
    restore_history_files(target_snapshots, true)?;
    drop(guards);
    let summary;
    if direction == "undo" {
        history.undo.pop();
        history.redo.push(entry.clone());
        summary = history_state_payload(history);
    } else {
        history.redo.pop();
        history.undo.push(entry.clone());
        summary = history_state_payload(history);
    }
    Ok((entry, summary))
}

pub fn history_log_payload(history: &mut HistoryState) -> Value {
    let undo_entries = history.undo.clone();
    let redo_entries = history.redo.clone();
    let mut payload = history_state_payload(history);
    let mut entries: Vec<Value> = Vec::new();
    for entry in &undo_entries {
        let mut row = Map::new();
        row.insert("index".to_string(), Value::from(entries.len() as i64));
        row.insert("label".to_string(), Value::String(entry.label.clone()));
        row.insert(
            "created_at".to_string(),
            Value::String(entry.created_at.clone()),
        );
        row.insert("state".to_string(), Value::String("applied".to_string()));
        row.insert(
            "series".to_string(),
            entry
                .series
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        row.insert(
            "frame".to_string(),
            entry
                .frame
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        entries.push(Value::Object(row));
    }
    for entry in redo_entries.iter().rev() {
        let mut row = Map::new();
        row.insert("index".to_string(), Value::from(entries.len() as i64));
        row.insert("label".to_string(), Value::String(entry.label.clone()));
        row.insert(
            "created_at".to_string(),
            Value::String(entry.created_at.clone()),
        );
        row.insert("state".to_string(), Value::String("undone".to_string()));
        row.insert(
            "series".to_string(),
            entry
                .series
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        row.insert(
            "frame".to_string(),
            entry
                .frame
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        entries.push(Value::Object(row));
    }
    payload.insert(
        "position".to_string(),
        Value::from(undo_entries.len() as i64),
    );
    payload.insert("entries".to_string(), Value::Array(entries));
    Value::Object(payload)
}

pub fn history_for_root<'a>(
    histories: &'a mut HashMap<String, HistoryState>,
    root: &Path,
) -> &'a mut HistoryState {
    let key = std::fs::canonicalize(root)
        .unwrap_or_else(|_| root.to_path_buf())
        .to_string_lossy()
        .into_owned();
    histories.entry(key).or_default()
}

pub fn history_summary_value(
    histories: &Mutex<HashMap<String, HistoryState>>,
    root: &Path,
) -> ApiResult<Value> {
    let key = std::fs::canonicalize(root)
        .unwrap_or_else(|_| root.to_path_buf())
        .to_string_lossy()
        .into_owned();
    let map = histories.lock().unwrap();
    let history = map.get(&key);
    Ok(match history {
        Some(history) => history_state_value(history),
        None => history_state_value(&HistoryState::default()),
    })
}

/// Error response shape: `{error, detail}` (matches the Python server).
pub fn error_payload(err: &ApiError) -> Value {
    json!({"error": err.message, "detail": err.detail})
}

#[allow(dead_code)]
fn _store_error_to_api(err: StoreError) -> ApiError {
    map_store_error(err)
}
