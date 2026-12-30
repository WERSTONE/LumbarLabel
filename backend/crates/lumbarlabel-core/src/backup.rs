//! Read-only health checks plus subject annotation backup/restore helpers.
//!
//! Mirrors `src/lumbarlabel/core/backup.py`.  Backups only touch the subject's
//! `.anno` directory; original images are never modified.  `subject_health`
//! reads files directly and never creates directories or quarantines/renames
//! any file.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use regex::Regex;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::paths::resolve_path;

pub const MAX_HEALTH_ISSUES: usize = 100;
const MAX_BACKUP_ENTRIES: usize = 50_000;
const MAX_BACKUP_ENTRY_BYTES: u64 = 8 * 1024 * 1024;
const MAX_BACKUP_TOTAL_BYTES: u64 = 128 * 1024 * 1024;
const MAX_BACKUP_CENTRAL_DIR_BYTES: u64 = 32 * 1024 * 1024;

fn anno_dir(root: &Path) -> PathBuf {
    root.join(".anno")
}

fn file_name_string(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn backup_name_regex() -> &'static Regex {
    static BACKUP_NAME_RE: OnceLock<Regex> = OnceLock::new();
    BACKUP_NAME_RE.get_or_init(|| {
        Regex::new(r"\Abackup-(\d{8})-(\d{6})-([A-Za-z0-9]+)\.zip\z").unwrap()
    })
}

fn format_local_iso(value: &DateTime<Local>) -> String {
    value.format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

fn relative_to_anno(anno_dir: &Path, path: &Path) -> String {
    match path.strip_prefix(anno_dir) {
        Ok(relative) => {
            let parts: Vec<String> = relative
                .components()
                .filter_map(|component| match component {
                    Component::Normal(value) => {
                        Some(value.to_string_lossy().into_owned())
                    }
                    _ => None,
                })
                .collect();
            if parts.is_empty() {
                file_name_string(path)
            } else {
                parts.join("/")
            }
        }
        Err(_) => file_name_string(path),
    }
}

/// Active annotation JSON files as `(archive_name, path)` in Python's order:
/// templates.json, series.json, frames/<sorted>, repeats/<sorted>.
fn active_annotation_files(anno_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    for name in ["templates.json", "series.json"] {
        let path = anno_dir.join(name);
        if path.is_file() {
            entries.push((name.to_string(), path));
        }
    }
    for sub in ["frames", "repeats"] {
        let directory = anno_dir.join(sub);
        if !directory.is_dir() {
            continue;
        }
        let Ok(read_dir) = fs::read_dir(&directory) else {
            continue;
        };
        let mut children: Vec<PathBuf> =
            read_dir.flatten().map(|entry| entry.path()).collect();
        children.sort_by(|a, b| file_name_string(a).cmp(&file_name_string(b)));
        for path in children {
            if !path.is_file() {
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
                entries.push((format!("{sub}/{}", file_name_string(&path)), path));
            }
        }
    }
    entries
}

fn json_problem(path: &Path) -> Option<String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => return Some(format!("无法读取文件：{err}")),
    };
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(err) => return Some(format!("文件不是有效的 UTF-8 文本：{err}")),
    };
    if let Err(err) = serde_json::from_str::<Value>(&text) {
        return Some(format!("JSON 解析失败：{err}"));
    }
    None
}

fn quarantined_files(anno_dir: &Path) -> Vec<PathBuf> {
    let mut results = Vec::new();
    if !anno_dir.is_dir() {
        return results;
    }
    walk_quarantined(anno_dir, &mut results);
    results
}

fn walk_quarantined(dir: &Path, results: &mut Vec<PathBuf>) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<(String, PathBuf)> = Vec::new();
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if name != "backups" {
                dirs.push((name, path));
            }
        } else {
            files.push((name, path));
        }
    }
    dirs.sort_by(|a, b| a.0.cmp(&b.0));
    files.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, path) in files {
        if name.contains(".corrupt-") && path.is_file() {
            results.push(path);
        }
    }
    for (_name, path) in dirs {
        walk_quarantined(&path, results);
    }
}

fn backup_created_at(name: &str, modified: std::time::SystemTime) -> String {
    if let Some(captures) = backup_name_regex().captures(name) {
        let stamp = format!("{}{}", &captures[1], &captures[2]);
        if let Ok(naive) = NaiveDateTime::parse_from_str(&stamp, "%Y%m%d%H%M%S") {
            if let Some(parsed) = Local.from_local_datetime(&naive).earliest() {
                return format_local_iso(&parsed);
            }
        }
    }
    let converted: DateTime<Local> = modified.into();
    format_local_iso(&converted)
}

fn mtime_nanos(modified: std::time::SystemTime) -> i128 {
    match modified.duration_since(UNIX_EPOCH) {
        Ok(delta) => {
            delta.as_secs() as i128 * 1_000_000_000 + delta.subsec_nanos() as i128
        }
        Err(err) => {
            let delta = err.duration();
            -(delta.as_secs() as i128 * 1_000_000_000 + delta.subsec_nanos() as i128)
        }
    }
}

/// Return `.anno/backups/*.zip` metadata, newest first.
pub fn list_subject_backups(root: &Path) -> Vec<Value> {
    let backups_dir = anno_dir(root).join("backups");
    if !backups_dir.is_dir() {
        return Vec::new();
    }
    let Ok(read_dir) = fs::read_dir(&backups_dir) else {
        return Vec::new();
    };
    let mut rows: Vec<((i128, String, String), Value)> = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_zip = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("zip"))
            .unwrap_or(false);
        if !is_zip {
            continue;
        }
        let Ok(metadata) = fs::metadata(&path) else {
            continue;
        };
        let name = file_name_string(&path);
        let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
        let created_at = backup_created_at(&name, modified);
        let mut info = Map::new();
        info.insert("name".to_string(), Value::String(name.clone()));
        info.insert(
            "created_at".to_string(),
            Value::String(created_at.clone()),
        );
        info.insert(
            "size_bytes".to_string(),
            Value::Number(metadata.len().into()),
        );
        let key = (mtime_nanos(modified), created_at, name);
        rows.push((key, Value::Object(info)));
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    rows.into_iter().map(|(_, value)| value).collect()
}

/// Scan active annotation JSON files and quarantined leftovers read-only.
pub fn subject_health(root: &Path) -> Value {
    let anno_dir = anno_dir(root);
    let mut all_issues: Vec<Value> = Vec::new();
    for (_arcname, path) in active_annotation_files(&anno_dir) {
        if let Some(problem) = json_problem(&path) {
            let mut issue = Map::new();
            issue.insert(
                "kind".to_string(),
                Value::String("invalid_json".to_string()),
            );
            issue.insert(
                "path".to_string(),
                Value::String(relative_to_anno(&anno_dir, &path)),
            );
            issue.insert("detail".to_string(), Value::String(problem));
            all_issues.push(Value::Object(issue));
        }
    }
    for path in quarantined_files(&anno_dir) {
        let mut issue = Map::new();
        issue.insert(
            "kind".to_string(),
            Value::String("quarantined".to_string()),
        );
        issue.insert(
            "path".to_string(),
            Value::String(relative_to_anno(&anno_dir, &path)),
        );
        issue.insert(
            "detail".to_string(),
            Value::String("检测到损坏标注隔离文件（.corrupt-*）".to_string()),
        );
        all_issues.push(Value::Object(issue));
    }
    let issue_count = all_issues.len();
    let truncated = issue_count > MAX_HEALTH_ISSUES;
    let issues: Vec<Value> = all_issues.into_iter().take(MAX_HEALTH_ISSUES).collect();
    let backups = list_subject_backups(root);
    let last_backup = backups
        .first()
        .and_then(|backup| backup.get("name"))
        .cloned()
        .unwrap_or(Value::Null);
    let mut result = Map::new();
    result.insert("ok".to_string(), Value::Bool(issue_count == 0));
    result.insert(
        "issue_count".to_string(),
        Value::Number(issue_count.into()),
    );
    result.insert("issues".to_string(), Value::Array(issues));
    result.insert("truncated".to_string(), Value::Bool(truncated));
    result.insert("backups".to_string(), Value::Array(backups));
    result.insert("last_backup".to_string(), last_backup);
    Value::Object(result)
}

/// Paths of active annotation files currently present for a subject.
pub fn active_annotation_paths(root: &Path) -> Vec<PathBuf> {
    active_annotation_files(&anno_dir(root))
        .into_iter()
        .map(|(_, path)| path)
        .collect()
}

/// Archive active annotation files into `.anno/backups`.
pub fn create_subject_backup(root: &Path) -> Result<Value, String> {
    if !root.is_dir() {
        return Err(format!("对象目录不存在：{}", root.display()));
    }
    let anno_dir = anno_dir(root);
    let backups_dir = anno_dir.join("backups");
    fs::create_dir_all(&backups_dir)
        .map_err(|err| format!("无法创建备份目录 {}：{err}", backups_dir.display()))?;
    let now = Local::now();
    let stamp = now.format("%Y%m%d-%H%M%S").to_string();
    let created_at = format_local_iso(&now);
    let name = loop {
        let candidate = format!(
            "backup-{stamp}-{}.zip",
            &Uuid::new_v4().simple().to_string()[..6]
        );
        if !backups_dir.join(&candidate).exists() {
            break candidate;
        }
    };
    let target = backups_dir.join(&name);
    let files = active_annotation_files(&anno_dir);
    let temp = backups_dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    let build = (|| -> Result<(), String> {
        let file = fs::File::create(&temp)
            .map_err(|err| format!("无法创建临时备份文件 {}：{err}", temp.display()))?;
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (arcname, path) in &files {
            let data = fs::read(path)
                .map_err(|err| format!("无法读取标注文件 {}：{err}", path.display()))?;
            writer
                .start_file(arcname.as_str(), options)
                .map_err(|err| format!("无法写入备份：{err}"))?;
            writer
                .write_all(&data)
                .map_err(|err| format!("无法写入备份：{err}"))?;
        }
        writer
            .finish()
            .map_err(|err| format!("无法完成备份：{err}"))?;
        Ok(())
    })();
    if let Err(err) = build {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&temp, &target) {
        let _ = fs::remove_file(&temp);
        return Err(format!("无法写入备份文件 {}：{err}", target.display()));
    }
    let size = fs::metadata(&target).map(|meta| meta.len()).unwrap_or(0);
    let mut result = Map::new();
    result.insert("name".to_string(), Value::String(name));
    result.insert("created_at".to_string(), Value::String(created_at));
    result.insert("size_bytes".to_string(), Value::Number(size.into()));
    result.insert(
        "files_count".to_string(),
        Value::Number((files.len() as u64).into()),
    );
    Ok(Value::Object(result))
}

// ---------------------------------------------------------------------------
// Restore validation / helpers
// ---------------------------------------------------------------------------

pub fn validate_backup_name(name: &str) -> Result<String, String> {
    let clean = if name.is_empty()
        || name != name.trim()
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.contains(':')
        || name == "."
        || name == ".."
        || Path::new(name).file_name().and_then(|value| value.to_str()) != Some(name)
        || name.chars().any(|ch| (ch as u32) < 32)
        || !name.to_lowercase().ends_with(".zip")
    {
        return Err("无效的备份文件名".to_string());
    } else {
        name.to_string()
    };
    Ok(clean)
}

fn resolve_backup_path(root: &Path, name: &str) -> Result<PathBuf, String> {
    let clean_name = validate_backup_name(name)?;
    let backups_dir = anno_dir(root).join("backups");
    let target = backups_dir.join(&clean_name);
    let resolved_dir = resolve_path(&backups_dir);
    let resolved_target = resolve_path(&target);
    if resolved_target.parent() != Some(resolved_dir.as_path()) {
        return Err("备份文件必须位于 .anno/backups 目录内".to_string());
    }
    if !target.is_file() {
        return Err(format!("备份不存在：{clean_name}"));
    }
    Ok(target)
}

fn safe_archive_json_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".json") else {
        return false;
    };
    if stem.is_empty()
        || stem == "."
        || stem == ".."
        || stem.starts_with('.')
        || stem.ends_with('.')
        || stem.ends_with(' ')
        || name.contains("..")
    {
        return false;
    }
    if name
        .chars()
        .any(|ch| matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*') || (ch as u32) < 32)
    {
        return false;
    }
    true
}

fn pure_posix_as_posix(filename: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for segment in filename.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        parts.push(segment);
    }
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

fn validate_archive_entry(filename: &str) -> Result<Vec<String>, String> {
    if filename.is_empty()
        || filename.contains('\0')
        || filename.contains('\\')
        || filename.starts_with('/')
        || filename.contains(':')
    {
        return Err(format!("备份包含非法条目路径：{filename:?}"));
    }
    if pure_posix_as_posix(filename) != filename {
        return Err(format!("备份包含未规范化条目路径：{filename:?}"));
    }
    let parts: Vec<&str> = filename.split('/').collect();
    if parts
        .iter()
        .any(|part| *part == "" || *part == "." || *part == "..")
    {
        return Err(format!("备份包含路径穿越条目：{filename:?}"));
    }
    if parts.len() == 1 && matches!(parts[0], "templates.json" | "series.json") {
        return Ok(parts.into_iter().map(str::to_string).collect());
    }
    if parts.len() == 2
        && matches!(parts[0], "frames" | "repeats")
        && safe_archive_json_name(parts[1])
    {
        return Ok(parts.into_iter().map(str::to_string).collect());
    }
    Err(format!("备份包含不支持的条目：{filename:?}"))
}

fn read_le_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Validate the raw ZIP central directory before handing the archive to the
/// `zip` crate. `zip::ZipArchive` stores entries in a name-keyed map and
/// silently drops duplicate names; scanning raw entries lets us reject
/// duplicates, ZIP64/multi-disk archives, and oversized bombs before reading
/// any payload.
fn validate_zip_central_directory(file: &mut fs::File) -> Result<usize, String> {
    let corrupt = |detail: &str| format!("备份压缩包已损坏或无法读取：{detail}");
    let file_len = file
        .metadata()
        .map_err(|err| format!("备份压缩包已损坏或无法读取：{err}"))?
        .len();
    if file_len < 22 {
        return Err(corrupt("missing end of central directory"));
    }
    let tail_len = file_len.min(22 + 65535) as usize;
    let tail_start = file_len - tail_len as u64;
    file.seek(SeekFrom::Start(tail_start))
        .map_err(|err| format!("备份压缩包已损坏或无法读取：{err}"))?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail)
        .map_err(|err| format!("备份压缩包已损坏或无法读取：{err}"))?;
    let mut eocd_pos = None;
    for pos in (0..=tail_len.saturating_sub(22)).rev() {
        if tail[pos..pos + 4] == [0x50, 0x4b, 0x05, 0x06] {
            let comment_len = read_le_u16(&tail, pos + 20).unwrap_or(0) as usize;
            if pos + 22 + comment_len == tail_len {
                eocd_pos = Some(pos);
                break;
            }
        }
    }
    let Some(pos) = eocd_pos else {
        return Err(corrupt("missing end of central directory"));
    };
    let disk = read_le_u16(&tail, pos + 4).unwrap_or(0xffff);
    let cd_disk = read_le_u16(&tail, pos + 6).unwrap_or(0xffff);
    let entries_on_disk = read_le_u16(&tail, pos + 8).unwrap_or(0);
    let entries_total_raw = read_le_u16(&tail, pos + 10).unwrap_or(0);
    let cd_size = read_le_u32(&tail, pos + 12).unwrap_or(0) as u64;
    let cd_offset = read_le_u32(&tail, pos + 16).unwrap_or(0) as u64;
    if entries_total_raw == 0xffff || cd_size == 0xffff_ffff || cd_offset == 0xffff_ffff {
        return Err("备份压缩包格式不受支持：ZIP64".to_string());
    }
    if disk != 0 || cd_disk != 0 || entries_on_disk != entries_total_raw {
        return Err("备份压缩包格式不受支持：多卷压缩包".to_string());
    }
    let entries_total = entries_total_raw as usize;
    if entries_total > MAX_BACKUP_ENTRIES {
        return Err(format!(
            "备份包含过多条目：{entries_total}（上限 {MAX_BACKUP_ENTRIES}）"
        ));
    }
    if cd_offset
        .checked_add(cd_size)
        .map_or(true, |end| end > file_len)
    {
        return Err(corrupt("central directory out of range"));
    }
    if cd_size > MAX_BACKUP_CENTRAL_DIR_BYTES {
        return Err("备份压缩包中央目录过大".to_string());
    }
    file.seek(SeekFrom::Start(cd_offset))
        .map_err(|err| format!("备份压缩包已损坏或无法读取：{err}"))?;
    let mut central = vec![0u8; cd_size as usize];
    file.read_exact(&mut central)
        .map_err(|err| format!("备份压缩包已损坏或无法读取：{err}"))?;
    let mut seen: HashSet<Vec<u8>> = HashSet::new();
    let mut total_uncompressed = 0u64;
    let mut offset = 0usize;
    for _ in 0..entries_total {
        if offset + 46 > central.len() || central[offset..offset + 4] != [0x50, 0x4b, 0x01, 0x02] {
            return Err(corrupt("invalid central directory entry"));
        }
        let compressed = read_le_u32(&central, offset + 20).unwrap_or(0) as u64;
        let uncompressed = read_le_u32(&central, offset + 24).unwrap_or(0) as u64;
        let name_len = read_le_u16(&central, offset + 28).unwrap_or(0) as usize;
        let extra_len = read_le_u16(&central, offset + 30).unwrap_or(0) as usize;
        let comment_len = read_le_u16(&central, offset + 32).unwrap_or(0) as usize;
        if compressed == 0xffff_ffff || uncompressed == 0xffff_ffff {
            return Err("备份压缩包格式不受支持：ZIP64".to_string());
        }
        let entry_end = offset
            .checked_add(46)
            .and_then(|value| value.checked_add(name_len))
            .and_then(|value| value.checked_add(extra_len))
            .and_then(|value| value.checked_add(comment_len))
            .ok_or_else(|| corrupt("central directory entry overflow"))?;
        if entry_end > central.len() {
            return Err(corrupt("truncated central directory entry"));
        }
        let name_bytes = central[offset + 46..offset + 46 + name_len].to_vec();
        let name = String::from_utf8_lossy(&name_bytes).into_owned();
        if !seen.insert(name_bytes) {
            return Err(format!("备份包含重复条目：{name:?}"));
        }
        if !name.ends_with('/') {
            if uncompressed > MAX_BACKUP_ENTRY_BYTES {
                return Err(format!(
                    "备份条目过大：{name}（上限 {MAX_BACKUP_ENTRY_BYTES} 字节）"
                ));
            }
            total_uncompressed = total_uncompressed.saturating_add(uncompressed);
            if total_uncompressed > MAX_BACKUP_TOTAL_BYTES {
                return Err(format!(
                    "备份解压后总大小超过限制（上限 {MAX_BACKUP_TOTAL_BYTES} 字节）"
                ));
            }
        }
        offset = entry_end;
    }
    if offset != central.len() {
        return Err(corrupt("unexpected trailing central directory data"));
    }
    Ok(entries_total)
}

fn read_backup_entries(backup_path: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut file = fs::File::open(backup_path).map_err(|err| {
        format!("备份压缩包已损坏或无法读取：{err}")
    })?;
    let expected_entries = validate_zip_central_directory(&mut file)?;
    file.seek(SeekFrom::Start(0))
        .map_err(|err| format!("备份压缩包已损坏或无法读取：{err}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|err| {
        format!("备份压缩包已损坏或无法读取：{err}")
    })?;
    if archive.len() != expected_entries {
        return Err(format!(
            "备份包含重复条目或无法读取全部条目：期望 {expected_entries}，实际 {}",
            archive.len()
        ));
    }
    let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut total_uncompressed = 0u64;
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).map_err(|err| {
            format!("备份压缩包已损坏或无法读取：{err}")
        })?;
        let raw_name = file.name().to_string();
        if file.is_dir() || raw_name.ends_with('/') {
            return Err(format!("备份包含目录条目：{raw_name:?}"));
        }
        validate_archive_entry(&raw_name)?;
        if entries.contains_key(&raw_name) {
            return Err(format!("备份包含重复条目：{raw_name:?}"));
        }
        if file.size() > MAX_BACKUP_ENTRY_BYTES {
            return Err(format!(
                "备份条目过大：{raw_name}（上限 {MAX_BACKUP_ENTRY_BYTES} 字节）"
            ));
        }
        let mut data = Vec::new();
        {
            let mut limited = (&mut file).take(MAX_BACKUP_ENTRY_BYTES + 1);
            limited.read_to_end(&mut data).map_err(|err| {
                format!("备份压缩包已损坏或无法读取：{err}")
            })?;
        }
        if data.len() as u64 > MAX_BACKUP_ENTRY_BYTES {
            return Err(format!(
                "备份条目过大：{raw_name}（上限 {MAX_BACKUP_ENTRY_BYTES} 字节）"
            ));
        }
        total_uncompressed = total_uncompressed.saturating_add(data.len() as u64);
        if total_uncompressed > MAX_BACKUP_TOTAL_BYTES {
            return Err(format!(
                "备份解压后总大小超过限制（上限 {MAX_BACKUP_TOTAL_BYTES} 字节）"
            ));
        }
        entries.insert(raw_name, data);
    }
    Ok(entries)
}

fn load_backup_archive(
    root: &Path,
    name: &str,
) -> Result<(PathBuf, BTreeMap<String, Vec<u8>>), String> {
    let backup_path = resolve_backup_path(root, name)?;
    let entries = read_backup_entries(&backup_path)?;
    Ok((backup_path, entries))
}

fn join_arcname(base: &Path, arcname: &str) -> PathBuf {
    let mut path = base.to_path_buf();
    for part in arcname.split('/') {
        path.push(part);
    }
    path
}

/// Validated target paths a backup restore would write/delete.
pub fn backup_restore_paths(root: &Path, name: &str) -> Result<Vec<PathBuf>, String> {
    let (_backup_path, entries) = load_backup_archive(root, name)?;
    let anno_dir = anno_dir(root);
    Ok(entries
        .keys()
        .map(|arcname| join_arcname(&anno_dir, arcname))
        .collect())
}

fn atomic_write_bytes(target: &Path, data: &[u8]) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| format!("无效的目标路径：{}", target.display()))?;
    fs::create_dir_all(parent)
        .map_err(|err| format!("无法创建目录 {}：{err}", parent.display()))?;
    let name = target
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "annotation.json".to_string());
    let temp = parent.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    let result = (|| -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(data)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, target)
    })();
    if let Err(err) = result {
        let _ = fs::remove_file(&temp);
        return Err(format!("无法写入文件 {}：{err}", target.display()));
    }
    Ok(())
}

fn has_confirmed_annotations(anno_dir: &Path) -> bool {
    for (arcname, path) in active_annotation_files(anno_dir) {
        if !(arcname.starts_with("frames/") || arcname.starts_with("repeats/")) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        for key in ["vertebrae", "missing"] {
            let Some(object) = value.get(key).and_then(Value::as_object) else {
                continue;
            };
            for item in object.values() {
                if item.get("review_state").and_then(Value::as_str) == Some("confirmed")
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Restore a backup after validating every archive member strictly.
///
/// Invalid archives are rejected before any safety backup or annotation
/// modification.  When existing frame/repeat files contain confirmed records,
/// `overwrite_confirmed` must be `true`; otherwise an error containing
/// `已确认` is returned.  A safety backup is always created before existing
/// active annotation files are replaced.
pub fn restore_subject_backup(
    root: &Path,
    name: &str,
    overwrite_confirmed: bool,
) -> Result<Value, String> {
    restore_subject_backup_with_options(root, name, overwrite_confirmed, true)
}

/// Variant allowing the automatic safety backup to be disabled (tests /
/// maintenance use).  The default public restore always enables it.
pub fn restore_subject_backup_with_options(
    root: &Path,
    name: &str,
    overwrite_confirmed: bool,
    auto_backup: bool,
) -> Result<Value, String> {
    if !root.is_dir() {
        return Err(format!("对象目录不存在：{}", root.display()));
    }
    let (_backup_path, entries) = load_backup_archive(root, name)?;
    let anno_dir = anno_dir(root);
    if !overwrite_confirmed && has_confirmed_annotations(&anno_dir) {
        return Err(
            "恢复备份会覆盖当前标注（包括已确认记录）；请显式传入 overwrite_confirmed=true 以确认覆盖已确认记录"
                .to_string(),
        );
    }
    let safety_backup: Option<String> = if auto_backup {
        let created = create_subject_backup(root)?;
        created
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
    } else {
        None
    };
    for (_arcname, path) in active_annotation_files(&anno_dir) {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "无法删除标注文件 {}：{err}",
                    path.display()
                ));
            }
        }
    }
    let restored_files: Vec<String> = entries.keys().cloned().collect();
    for arcname in &restored_files {
        let target = join_arcname(&anno_dir, arcname);
        let data = entries.get(arcname).map(Vec::as_slice).unwrap_or(&[]);
        atomic_write_bytes(&target, data)?;
    }
    let mut result = Map::new();
    result.insert(
        "restored_from".to_string(),
        Value::String(name.to_string()),
    );
    result.insert(
        "restored_files".to_string(),
        Value::Number((restored_files.len() as u64).into()),
    );
    result.insert(
        "safety_backup".to_string(),
        match safety_backup {
            Some(value) => Value::String(value),
            None => Value::Null,
        },
    );
    result.insert(
        "files".to_string(),
        Value::Array(
            restored_files
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
    );
    Ok(Value::Object(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Measurement, Template};
    use crate::series::SeriesMeta;
    use crate::session::Session;
    use serde_json::json;
    use tempfile::tempdir;

    fn build_subject(data_root: &Path) -> (PathBuf, PathBuf) {
        let root = data_root.join("0100");
        let high = root.join("high_dose");
        fs::create_dir_all(&high).unwrap();
        let image = high.join("f1.jpg");
        fs::write(&image, b"synthetic-original-image-bytes").unwrap();
        let mut session = Session::new(&root).unwrap();
        let mut template = Template::build(
            "L2",
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            "high_dose/f1.jpg",
            1,
            2.0,
        )
        .unwrap();
        session.save_template(&mut template).unwrap();
        let mut meta = SeriesMeta::new("high_dose");
        meta.position = "AP".to_string();
        session.save_series_meta(&meta).unwrap();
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
        session.open_repeat(&image, "R1", 160, 120).unwrap();
        let mut repeat_measurement = Measurement::new(
            "L2",
            vec![[0.0, 0.0], [20.0, 0.0], [20.0, 10.0], [0.0, 10.0]],
            [65.0, 50.0],
            3.0,
            1,
            200.0,
        );
        repeat_measurement.edge_score = Some(0.9);
        session.add_measurement(repeat_measurement).unwrap();
        (root, image)
    }

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn health_detects_invalid_json_and_quarantine_without_renaming() {
        let temp = tempdir().unwrap();
        let (root, _image) = build_subject(&temp.path().join("data"));
        let anno = root.join(".anno");
        let broken = anno.join("frames").join("broken.json");
        fs::write(&broken, "{not valid json").unwrap();
        let quarantined = anno
            .join("repeats")
            .join("legacy.json.corrupt-20240101-000000-000000");
        fs::write(&quarantined, b"legacy corrupt content").unwrap();

        let health = subject_health(&root);
        assert_eq!(health["ok"], false);
        assert_eq!(health["issue_count"], 2);
        assert_eq!(health["truncated"], false);
        assert_eq!(health["backups"], json!([]));
        assert!(health["last_backup"].is_null());
        let issues = health["issues"].as_array().unwrap();
        let invalid = issues
            .iter()
            .find(|issue| issue["kind"] == "invalid_json")
            .unwrap();
        assert_eq!(invalid["path"], "frames/broken.json");
        assert!(invalid["detail"].as_str().unwrap().contains("JSON"));
        let quarantined_issue = issues
            .iter()
            .find(|issue| issue["kind"] == "quarantined")
            .unwrap();
        assert!(quarantined_issue["path"]
            .as_str()
            .unwrap()
            .contains("corrupt"));
        assert_eq!(
            quarantined_issue["detail"],
            "检测到损坏标注隔离文件（.corrupt-*）"
        );

        // Scanning never renames/quarantines or modifies anything.
        assert_eq!(fs::read_to_string(&broken).unwrap(), "{not valid json");
        assert!(quarantined.exists());
        let frame_names: Vec<String> = fs::read_dir(anno.join("frames"))
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(!frame_names
            .iter()
            .any(|name| name.starts_with("broken.json.corrupt-")));
    }

    #[test]
    fn health_truncates_issue_list_after_max_health_issues() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("subject");
        let frames = root.join(".anno").join("frames");
        fs::create_dir_all(&frames).unwrap();
        for index in 0..105 {
            fs::write(frames.join(format!("bad{index:03}.json")), "{bad").unwrap();
        }
        let health = subject_health(&root);
        assert_eq!(health["ok"], false);
        assert_eq!(health["issue_count"], 105);
        assert_eq!(health["truncated"], true);
        assert_eq!(health["issues"].as_array().unwrap().len(), MAX_HEALTH_ISSUES);
    }

    #[test]
    fn backup_create_list_restore_safety_backup_and_confirmation() {
        let temp = tempdir().unwrap();
        let (root, image) = build_subject(&temp.path().join("data"));
        let anno = root.join(".anno");
        fs::write(anno.join("frames").join("keep.json.bak"), "bak").unwrap();
        fs::write(
            anno.join("frames")
                .join("old.json.corrupt-20200101-000000-000000"),
            "corrupt",
        )
        .unwrap();
        fs::write(anno.join("frames").join("temp.json.tmp"), "tmp").unwrap();
        let image_before = fs::read(&image).unwrap();

        let active = active_annotation_paths(&root);
        assert_eq!(active.len(), 4);

        let created = create_subject_backup(&root).unwrap();
        let created_name = created["name"].as_str().unwrap().to_string();
        assert!(created_name.starts_with("backup-"));
        assert!(created_name.ends_with(".zip"));
        assert_eq!(created["files_count"], 4);
        let backup_path = anno.join("backups").join(&created_name);
        assert!(backup_path.is_file());
        assert_eq!(
            created["size_bytes"].as_u64().unwrap(),
            fs::metadata(&backup_path).unwrap().len()
        );
        let file = fs::File::open(&backup_path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut names: Vec<String> = (0..archive.len())
            .map(|i| archive.by_index(i).unwrap().name().to_string())
            .collect();
        names.sort();
        assert_eq!(names, vec![
            "frames/high_dose__f1.json",
            "repeats/high_dose__f1__R1.json",
            "series.json",
            "templates.json"
        ]);
        let mut templates_bytes = Vec::new();
        archive
            .by_name("templates.json")
            .unwrap()
            .read_to_end(&mut templates_bytes)
            .unwrap();
        assert_eq!(
            templates_bytes,
            fs::read(anno.join("templates.json")).unwrap()
        );
        assert!(!names.iter().any(|name| name.contains(".bak")
            || name.contains(".corrupt-")
            || name.contains(".tmp")));

        let backups = list_subject_backups(&root);
        assert_eq!(backups[0]["name"], created_name);
        assert_eq!(backups[0]["size_bytes"], created["size_bytes"]);
        let health = subject_health(&root);
        assert_eq!(health["last_backup"], created_name);
        assert_eq!(health["backups"][0]["name"], created_name);
        assert_eq!(health["issue_count"], 1);

        let frame_file = anno.join("frames").join("high_dose__f1.json");
        let repeat_file = anno.join("repeats").join("high_dose__f1__R1.json");
        let original_frame = fs::read_to_string(&frame_file).unwrap();
        fs::write(&frame_file, r#"{"changed": true}"#).unwrap();

        // Confirmed repeat records still exist => reject without flag.
        let denied = restore_subject_backup(&root, &created_name, false).unwrap_err();
        assert!(denied.contains("已确认"), "{denied}");
        assert_eq!(
            fs::read_to_string(&frame_file).unwrap(),
            r#"{"changed": true}"#
        );
        assert_eq!(list_subject_backups(&root).len(), 1);

        fs::remove_file(&repeat_file).unwrap();
        let extra_file = anno.join("frames").join("extra.json");
        fs::write(&extra_file, r#"{"extra": true}"#).unwrap();

        let restored = restore_subject_backup(&root, &created_name, true).unwrap();
        assert_eq!(restored["restored_from"], created_name);
        assert_eq!(restored["restored_files"], 4);
        let safety_name = restored["safety_backup"].as_str().unwrap().to_string();
        let safety_path = anno.join("backups").join(&safety_name);
        assert!(safety_path.is_file());
        let safety_file = fs::File::open(&safety_path).unwrap();
        let mut safety_archive = zip::ZipArchive::new(safety_file).unwrap();
        let safety_names: Vec<String> = (0..safety_archive.len())
            .map(|i| safety_archive.by_index(i).unwrap().name().to_string())
            .collect();
        assert!(safety_names.contains(&"frames/high_dose__f1.json".to_string()));
        assert!(safety_names.contains(&"frames/extra.json".to_string()));
        assert!(!safety_names
            .contains(&"repeats/high_dose__f1__R1.json".to_string()));

        assert_eq!(fs::read_to_string(&frame_file).unwrap(), original_frame);
        assert!(repeat_file.exists());
        assert!(!extra_file.exists());
        assert_eq!(fs::read(&image).unwrap(), image_before);
        assert!(anno.join("frames").join("keep.json.bak").exists());
        assert!(anno.join("frames").join("temp.json.tmp").exists());
        assert!(fs::read_dir(anno.join("frames"))
            .unwrap()
            .flatten()
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with("old.json.corrupt-")));
        let names_on_disk: Vec<String> = list_subject_backups(&root)
            .iter()
            .map(|item| item["name"].as_str().unwrap().to_string())
            .collect();
        assert!(names_on_disk.contains(&created_name));
        assert!(names_on_disk.contains(&safety_name));
        assert_eq!(restored["files"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn restore_rejects_bad_names_corrupt_and_unsupported_archives() {
        let temp = tempdir().unwrap();
        let (root, _image) = build_subject(&temp.path().join("data"));
        let anno = root.join(".anno");
        let backups = anno.join("backups");
        fs::create_dir_all(&backups).unwrap();
        let frame_file = anno.join("frames").join("high_dose__f1.json");
        let frame_before = fs::read(&frame_file).unwrap();

        let abs = temp.path().join("abs.zip").to_string_lossy().into_owned();
        for bad_name in [
            "../evil.zip",
            "sub/backup.zip",
            "..\\evil.zip",
            abs.as_str(),
            "bad.txt",
        ] {
            assert!(
                restore_subject_backup(&root, bad_name, true).is_err(),
                "expected bad name to fail: {bad_name}"
            );
        }
        let missing = restore_subject_backup(&root, "backup-missing.zip", true)
            .unwrap_err();
        assert!(missing.contains("备份不存在"), "{missing}");

        fs::write(backups.join("corrupt.zip"), b"this is not a zip archive").unwrap();
        assert!(restore_subject_backup(&root, "corrupt.zip", true).is_err());

        write_zip(&backups.join("evil.zip"), &[("../outside.json", b"{}")]);
        assert!(restore_subject_backup(&root, "evil.zip", true).is_err());
        assert!(!temp.path().join("data").join("outside.json").exists());
        assert!(!root.parent().unwrap().join("outside.json").exists());

        write_zip(
            &backups.join("evil_abs.zip"),
            &[("/tmp/outside.json", b"{}")],
        );
        assert!(restore_subject_backup(&root, "evil_abs.zip", true).is_err());

        write_zip(
            &backups.join("evil_ext.zip"),
            &[("frames/evil.txt", b"x")],
        );
        assert!(restore_subject_backup(&root, "evil_ext.zip", true).is_err());

        write_zip(
            &backups.join("dir_entry.zip"),
            &[("frames/", b"")],
        );
        assert!(restore_subject_backup(&root, "dir_entry.zip", true).is_err());

        // Invalid archives are rejected before any safety backup or change.
        let backup_names: Vec<String> = fs::read_dir(&backups)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("backup-"))
            .collect();
        assert!(backup_names.is_empty());
        assert_eq!(fs::read(&frame_file).unwrap(), frame_before);
    }

    #[test]
    fn create_backup_missing_root_and_validation_helpers() {
        let temp = tempdir().unwrap();
        let missing = temp.path().join("nope");
        assert!(create_subject_backup(&missing).is_err());
        assert!(validate_backup_name("backup-20240101-000000-abc123.zip").is_ok());
        assert!(validate_backup_name(" backup.zip").is_err());
        assert!(safe_archive_json_name("a.json"));
        assert!(!safe_archive_json_name(".hidden.json"));
        assert!(!safe_archive_json_name("a..b.json"));
        assert!(!safe_archive_json_name("a.txt"));
        assert_eq!(pure_posix_as_posix("a//b"), "a/b");
        assert!(validate_archive_entry("frames/a.json").is_ok());
        assert!(validate_archive_entry("frames/.hidden.json").is_err());
        assert!(validate_archive_entry("a/../b.json").is_err());
    }
    #[test]
    fn duplicate_entries_and_oversized_zip_are_rejected() {
        let temp = tempdir().unwrap();
        let (root, _image) = build_subject(&temp.path().join("data"));
        let backups = root.join(".anno").join("backups");
        fs::create_dir_all(&backups).unwrap();
        let frame_file = root.join(".anno").join("frames").join("f1.json");
        let frame_before = fs::read(&frame_file).unwrap_or_default();

        // Duplicate central-directory names: ZipWriter may allow appending the
        // same name twice; if not, construct the archive bytes directly.
        let duplicate_path = backups.join("backup-20250101-000000-dup001.zip");
        {
            let file = fs::File::create(&duplicate_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("frames/f1.json", options).unwrap();
            writer.write_all(b"{\"image\":\"f1.jpg\",\"width\":160,\"height\":120,\"vert\":{}}").unwrap();
            let second = writer.start_file("frames/f1.json", options);
            if second.is_ok() {
                writer.write_all(b"{\"image\":\"f1.jpg\",\"width\":160,\"height\":120,\"vert\":{}}").unwrap();
                writer.finish().unwrap();
            } else {
                drop(writer);
                // Build a minimal duplicate-entry archive (stored, no CRC validated by our central scan).
                let name = b"frames/f1.json";
                let data = b"{\"image\":\"f1.jpg\",\"width\":160,\"height\":120,\"vert\":{}}";
                let crc: u32 = 0;
                let mut out = Vec::new();
                let mut offsets = Vec::new();
                for _ in 0..2 {
                    offsets.push(out.len() as u32);
                    out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
                    out.extend_from_slice(&20u16.to_le_bytes());
                    out.extend_from_slice(&0u16.to_le_bytes());
                    out.extend_from_slice(&0u16.to_le_bytes());
                    out.extend_from_slice(&0u16.to_le_bytes());
                    out.extend_from_slice(&0x0021u16.to_le_bytes());
                    out.extend_from_slice(&crc.to_le_bytes());
                    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
                    out.extend_from_slice(&0u16.to_le_bytes());
                    out.extend_from_slice(name);
                    out.extend_from_slice(data);
                }
                let cd_start = out.len() as u32;
                for offset in &offsets {
                    out.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
                    out.extend_from_slice(&20u16.to_le_bytes());
                    out.extend_from_slice(&20u16.to_le_bytes());
                    out.extend_from_slice(&0u16.to_le_bytes());
                    out.extend_from_slice(&0u16.to_le_bytes());
                    out.extend_from_slice(&0u16.to_le_bytes());
                    out.extend_from_slice(&0x0021u16.to_le_bytes());
                    out.extend_from_slice(&crc.to_le_bytes());
                    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
                    out.extend_from_slice(&0u16.to_le_bytes());
                    out.extend_from_slice(&0u16.to_le_bytes());
                    out.extend_from_slice(&0u16.to_le_bytes());
                    out.extend_from_slice(&0u16.to_le_bytes());
                    out.extend_from_slice(&0u32.to_le_bytes());
                    out.extend_from_slice(&offset.to_le_bytes());
                    out.extend_from_slice(name);
                }
                let cd_size = out.len() as u32 - cd_start;
                out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&2u16.to_le_bytes());
                out.extend_from_slice(&2u16.to_le_bytes());
                out.extend_from_slice(&cd_size.to_le_bytes());
                out.extend_from_slice(&cd_start.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                fs::write(&duplicate_path, out).unwrap();
            }
        }
        let err = restore_subject_backup(&root, "backup-20250101-000000-dup001.zip", true)
            .unwrap_err();
        assert!(err.contains("重复条目"), "unexpected error: {err}");
        assert_eq!(fs::read(&frame_file).unwrap_or_default(), frame_before);

        // Oversized single entry (compresses to a tiny archive).
        let bomb_path = backups.join("backup-20250101-000001-bom001.zip");
        {
            let file = fs::File::create(&bomb_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer.start_file("frames/bomb.json", options).unwrap();
            let chunk = vec![b'0'; 1024 * 1024];
            for _ in 0..9 {
                writer.write_all(&chunk).unwrap();
            }
            writer.finish().unwrap();
        }
        assert!(fs::metadata(&bomb_path).unwrap().len() < 100_000);
        let err = restore_subject_backup(&root, "backup-20250101-000001-bom001.zip", true)
            .unwrap_err();
        assert!(err.contains("过大") || err.contains("总大小"), "unexpected error: {err}");
        assert_eq!(fs::read(&frame_file).unwrap_or_default(), frame_before);
    }

}
