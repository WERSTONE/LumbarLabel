//! Subject scanning and on-disk persistence.
//!
//! Layout created inside a subject folder:
//!
//! ```text
//! <subject>/.anno/templates.json
//! <subject>/.anno/series.json
//! <subject>/.anno/frames/<series>__<stem>.json
//! <subject>/.anno/repeats/<series>__<stem>__<repeat>.json
//! ```
//!
//! This is a faithful port of `lumbarlabel/core/store.py`; read paths never
//! create directories or quarantine/rename corrupt files.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use chrono::Local;
use fs2::FileExt;
use serde::Serialize;
use serde_json::{Map, Number, Value};
use uuid::Uuid;

use crate::json_util::to_pretty_json;
use crate::models::{
    frame_status, FrameAnnotation, Template, SPEC_VERSION, TEMPLATES_SCHEMA, SERIES_SCHEMA,
};
use crate::paths::resolve_path;
use crate::series::{is_image_extension, SeriesMeta};
pub use crate::series::{classify_series, natural_cmp, natural_key, scan_subject, Series, IMAGE_EXTS};

// ---------------------------------------------------------------------------
// Errors / repeat ids / locks
// ---------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{0}")]
    Message(String),
    #[error("path error: {0}")]
    Path(String),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("json error: {0}")]
    Json(String),
    #[error("{0}")]
    InvalidRepeatId(String),
    #[error("{0}")]
    ExternalModified(String),
}

/// Metadata signature used for external-modification detection:
/// `(mtime_ns, size)`.
pub type FileSignature = (i128, u64);

pub fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

fn valid_repeat_id(text: &str) -> bool {
    let char_count = text.chars().count();
    if !(1..=64).contains(&char_count) {
        return false;
    }
    text.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

pub fn normalize_repeat_id_label(
    value: Option<&str>,
    label: &str,
) -> Result<Option<String>, StoreError> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let text = raw.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if !valid_repeat_id(text) {
        return Err(StoreError::InvalidRepeatId(format!(
            "invalid {label}: '{text}'; allowed characters are [A-Za-z0-9._-] with length 1..64"
        )));
    }
    Ok(Some(text.to_string()))
}

pub fn normalize_repeat_id(value: Option<&str>) -> Result<Option<String>, StoreError> {
    normalize_repeat_id_label(value, "repeat")
}

/// Normalize a repeat id coming from a JSON body (None/null -> None, non-string
/// -> error, string -> trimmed/validated).
pub fn normalize_repeat_id_json(
    value: Option<&Value>,
    label: &str,
) -> Result<Option<String>, StoreError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => normalize_repeat_id_label(Some(text), label),
        Some(_) => Err(StoreError::InvalidRepeatId(format!(
            "{label} must be a string"
        ))),
    }
}

/// Cross-process advisory lock guard on `<path>.lock`.
pub struct FileLock {
    file: fs::File,
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

pub fn lock_path_for(path: &Path) -> PathBuf {
    sidecar_path(path, ".lock")
}

pub fn file_lock_with_timeout(
    path: &Path,
    timeout: Duration,
) -> Result<FileLock, StoreError> {
    let lock_path = lock_path_for(path);
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(&lock_path)?;
    let start = Instant::now();
    loop {
        match FileExt::try_lock_exclusive(&file) {
            Ok(()) => return Ok(FileLock { file }),
            Err(_) => {
                if start.elapsed() > timeout {
                    return Err(StoreError::Message(format!(
                        "timeout waiting for annotation lock: {}",
                        lock_path.display()
                    )));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// Default 5-second advisory file lock.
pub fn file_lock(path: &Path) -> Result<FileLock, StoreError> {
    file_lock_with_timeout(path, Duration::from_secs(5))
}

/// Delete an annotation JSON together with its `.bak` / `.lock` sidecars.
/// Sidecar cleanup is best-effort; only exact companion paths are touched.
pub fn remove_annotation_file(path: &Path) -> Result<(), StoreError> {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(StoreError::Io(err)),
    }
    for suffix in [".bak", ".lock"] {
        let _ = fs::remove_file(sidecar_path(path, suffix));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// SubjectStore
// ---------------------------------------------------------------------------

pub struct SubjectStore {
    pub root: PathBuf,
    pub fallback: bool,
    pub anno_dir: PathBuf,
    pub frames_dir: PathBuf,
    pub repeats_dir: PathBuf,
    load_errors: Mutex<Vec<String>>,
    corrupt_paths: Mutex<HashSet<PathBuf>>,
    collision_cache: Mutex<HashMap<PathBuf, HashSet<String>>>,
}

impl std::fmt::Debug for SubjectStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubjectStore")
            .field("root", &self.root)
            .field("fallback", &self.fallback)
            .field("anno_dir", &self.anno_dir)
            .finish()
    }
}

impl SubjectStore {
    pub fn new<P: AsRef<Path>>(root: P) -> Result<Self, StoreError> {
        let root = resolve_path(root.as_ref());
        let anno_dir = root.join(".anno");
        if anno_dir.exists() && !anno_dir.is_dir() {
            return Err(StoreError::Message(format!(
                "无法在对象目录创建标注目录 {}: 存在同名文件而不是目录",
                anno_dir.display()
            )));
        }
        let frames_dir = anno_dir.join("frames");
        let repeats_dir = anno_dir.join("repeats");
        Ok(Self {
            root,
            fallback: false,
            anno_dir,
            frames_dir,
            repeats_dir,
            load_errors: Mutex::new(Vec::new()),
            corrupt_paths: Mutex::new(HashSet::new()),
            collision_cache: Mutex::new(HashMap::new()),
        })
    }

    pub fn load_errors(&self) -> Vec<String> {
        self.load_errors.lock().unwrap().clone()
    }

    pub fn load_error_count(&self) -> usize {
        self.load_errors.lock().unwrap().len()
    }

    pub fn clear_load_errors(&self) {
        self.load_errors.lock().unwrap().clear();
    }

    pub fn templates_path(&self) -> PathBuf {
        self.anno_dir.join("templates.json")
    }

    pub fn series_meta_path(&self) -> PathBuf {
        self.anno_dir.join("series.json")
    }

    // -- storage location ---------------------------------------------------

    pub fn rel(&self, path: &Path) -> String {
        let resolved = resolve_path(path);
        if let Ok(rel) = resolved.strip_prefix(&self.root) {
            let parts: Vec<String> = rel
                .components()
                .filter_map(|component| match component {
                    Component::Normal(value) => {
                        Some(value.to_string_lossy().into_owned())
                    }
                    _ => None,
                })
                .collect();
            if !parts.is_empty() {
                return parts.join("/");
            }
        }
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    pub fn safe_component(value: &str) -> String {
        value
            .chars()
            .map(|c| match c {
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
                other => other,
            })
            .collect()
    }

    fn series_name(&self, image: &Path) -> String {
        match image.parent() {
            Some(parent) if parent == self.root.as_path() => "images".to_string(),
            Some(parent) => parent
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            None => "images".to_string(),
        }
    }

    fn colliding_stems(&self, directory: &Path) -> HashSet<String> {
        if let Some(cached) = self
            .collision_cache
            .lock()
            .unwrap()
            .get(directory)
            .cloned()
        {
            return cached;
        }
        if !directory.is_dir() {
            return HashSet::new();
        }
        let Ok(entries) = fs::read_dir(directory) else {
            return HashSet::new();
        };
        let mut counts: HashMap<String, usize> = HashMap::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || !is_image_extension(&path) {
                continue;
            }
            if let Some(stem) = path.file_stem() {
                let key = stem.to_string_lossy().to_lowercase();
                *counts.entry(key).or_insert(0) += 1;
            }
        }
        let colliding: HashSet<String> = counts
            .into_iter()
            .filter(|(_, count)| *count > 1)
            .map(|(stem, _)| stem)
            .collect();
        self.collision_cache
            .lock()
            .unwrap()
            .insert(directory.to_path_buf(), colliding.clone());
        colliding
    }

    fn has_stem_collision(&self, image: &Path) -> bool {
        let Some(stem) = image.file_stem() else {
            return false;
        };
        let key = stem.to_string_lossy().to_lowercase();
        let directory = image.parent().unwrap_or_else(|| Path::new(""));
        self.colliding_stems(directory).contains(&key)
    }

    fn annotation_base(&self, image: &Path) -> String {
        let safe_series = Self::safe_component(&self.series_name(image));
        if self.has_stem_collision(image) {
            let file_name = image
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let safe_file = Self::safe_component(&file_name);
            format!("{safe_series}__{safe_file}")
        } else {
            let stem = image
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            format!("{safe_series}__{stem}")
        }
    }

    pub fn frame_path(&self, image: &Path) -> PathBuf {
        self.frames_dir
            .join(format!("{}.json", self.annotation_base(image)))
    }

    pub fn is_annotated(&self, image: &Path) -> bool {
        self.frame_path(image).exists()
    }

    /// none | partial | draft | confirmed.
    pub fn frame_status(&self, image: &Path) -> String {
        if !self.frame_path(image).exists() {
            return "none".to_string();
        }
        let frame = self.load_frame(image, 0, 0);
        frame_status(&frame).to_string()
    }

    // -- corrupt / load helpers ---------------------------------------------

    fn note_load_error(&self, path: &Path, message: &str) {
        self.load_errors
            .lock()
            .unwrap()
            .push(format!("{}: {}", path.display(), message));
    }

    fn mark_corrupt(&self, path: &Path, reason: &str) {
        self.note_load_error(path, reason);
        self.corrupt_paths.lock().unwrap().insert(path.to_path_buf());
    }

    fn load_json_file(&self, path: &Path) -> (bool, Option<Value>) {
        if !path.exists() {
            return (false, None);
        }
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.mark_corrupt(path, &format!("cannot read JSON: {err}"));
                return (false, None);
            }
        };
        let text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(err) => {
                self.mark_corrupt(path, &format!("invalid text encoding: {err}"));
                return (false, None);
            }
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(value) => (true, Some(value)),
            Err(err) => {
                self.mark_corrupt(path, &format!("invalid JSON: {err}"));
                (false, None)
            }
        }
    }

    // -- templates ----------------------------------------------------------

    pub fn load_templates(&self) -> BTreeMap<String, Template> {
        let path = self.templates_path();
        let (ok, data) = self.load_json_file(&path);
        if !ok {
            return BTreeMap::new();
        }
        let Some(data) = data else {
            return BTreeMap::new();
        };
        if !data.is_object() {
            self.mark_corrupt(&path, "invalid structure: root is not an object");
            return BTreeMap::new();
        }
        let raw = match data.get("templates") {
            Some(value) => value,
            None => return BTreeMap::new(),
        };
        let Some(raw) = raw.as_object() else {
            self.mark_corrupt(&path, "invalid structure: templates is not an object");
            return BTreeMap::new();
        };
        let mut templates = BTreeMap::new();
        for (vertebra, payload) in raw {
            match Template::from_value(vertebra, payload) {
                Ok(template) => {
                    templates.insert(vertebra.clone(), template);
                }
                Err(err) => {
                    self.note_load_error(
                        &path,
                        &format!("invalid template '{vertebra}': {err}"),
                    );
                }
            }
        }
        templates
    }

    pub fn load_template_variants(&self) -> BTreeMap<String, Vec<Template>> {
        let path = self.templates_path();
        let (ok, data) = self.load_json_file(&path);
        if !ok {
            return BTreeMap::new();
        }
        let Some(data) = data else {
            return BTreeMap::new();
        };
        if !data.is_object() {
            self.mark_corrupt(&path, "invalid structure: root is not an object");
            return BTreeMap::new();
        }
        let raw = match data.get("template_variants") {
            Some(value) => value,
            None => return BTreeMap::new(),
        };
        let Some(raw) = raw.as_object() else {
            self.mark_corrupt(
                &path,
                "invalid structure: template_variants is not an object",
            );
            return BTreeMap::new();
        };
        let mut variants: BTreeMap<String, Vec<Template>> = BTreeMap::new();
        for (vertebra, items) in raw {
            let Some(items) = items.as_array() else {
                self.note_load_error(
                    &path,
                    &format!(
                        "invalid template_variants entry '{vertebra}': expected list"
                    ),
                );
                continue;
            };
            let mut parsed = Vec::new();
            for payload in items {
                match Template::from_value(vertebra, payload) {
                    Ok(template) => parsed.push(template),
                    Err(err) => {
                        self.note_load_error(
                            &path,
                            &format!(
                                "invalid template variant '{vertebra}': {err}"
                            ),
                        );
                    }
                }
            }
            if !parsed.is_empty() {
                variants.insert(vertebra.clone(), parsed);
            }
        }
        variants
    }

    pub fn save_templates(
        &self,
        templates: &BTreeMap<String, Template>,
        variants: Option<&BTreeMap<String, Vec<Template>>>,
    ) -> Result<(), StoreError> {
        let mut payload = Map::new();
        payload.insert(
            "schema".to_string(),
            Value::String(TEMPLATES_SCHEMA.to_string()),
        );
        payload.insert(
            "spec_version".to_string(),
            Value::String(SPEC_VERSION.to_string()),
        );
        payload.insert(
            "subject".to_string(),
            Value::String(
                self.root
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
        );
        payload.insert("anterior_sign".to_string(), Value::Number(Number::from(1)));
        let mut templates_map = Map::new();
        for (key, template) in templates {
            templates_map.insert(key.clone(), template.to_value());
        }
        payload.insert("templates".to_string(), Value::Object(templates_map));
        let variant_map: BTreeMap<String, Vec<Template>> = match variants {
            Some(variants) => variants.clone(),
            None => templates
                .iter()
                .map(|(key, template)| (key.clone(), vec![template.clone()]))
                .collect(),
        };
        let mut variants_map = Map::new();
        for (key, items) in &variant_map {
            if items.is_empty() {
                continue;
            }
            variants_map.insert(
                key.clone(),
                Value::Array(items.iter().map(|item| item.to_value()).collect()),
            );
        }
        payload.insert(
            "template_variants".to_string(),
            Value::Object(variants_map),
        );
        let path = self.templates_path();
        self.write_json(&path, &Value::Object(payload), false)
    }

    // -- series metadata / action branches ----------------------------------

    pub fn load_series_meta(&self) -> BTreeMap<String, SeriesMeta> {
        let path = self.series_meta_path();
        let (ok, data) = self.load_json_file(&path);
        if !ok {
            return BTreeMap::new();
        }
        let Some(data) = data else {
            return BTreeMap::new();
        };
        if !data.is_object() {
            self.mark_corrupt(&path, "invalid structure: root is not an object");
            return BTreeMap::new();
        }
        let raw = match data.get("series") {
            Some(value) => value,
            None => return BTreeMap::new(),
        };
        let Some(raw) = raw.as_object() else {
            self.mark_corrupt(&path, "invalid structure: series is not an object");
            return BTreeMap::new();
        };
        let mut result = BTreeMap::new();
        for (series, payload) in raw {
            match SeriesMeta::from_value(series, payload) {
                Ok(meta) => {
                    result.insert(series.clone(), meta);
                }
                Err(err) => {
                    self.note_load_error(
                        &path,
                        &format!("invalid series meta '{series}': {err}"),
                    );
                }
            }
        }
        result
    }

    pub fn save_series_meta(
        &self,
        metas: &BTreeMap<String, SeriesMeta>,
    ) -> Result<(), StoreError> {
        let mut root = Map::new();
        root.insert(
            "schema".to_string(),
            Value::String(SERIES_SCHEMA.to_string()),
        );
        let mut series = Map::new();
        for (name, meta) in metas {
            series.insert(name.clone(), meta.to_value());
        }
        root.insert("series".to_string(), Value::Object(series));
        let path = self.series_meta_path();
        self.write_json(&path, &Value::Object(root), false)
    }

    // -- frames -------------------------------------------------------------

    fn load_frame_file(
        &self,
        path: &Path,
        image: &Path,
        width: i32,
        height: i32,
    ) -> FrameAnnotation {
        let make_default = || FrameAnnotation::new(&self.rel(image), width, height);
        if !path.exists() {
            return make_default();
        }
        let (ok, data) = self.load_json_file(path);
        if !ok {
            return make_default();
        }
        let Some(data) = data else {
            return make_default();
        };
        if !data.is_object() {
            self.mark_corrupt(path, "invalid structure: root is not an object");
            return make_default();
        }
        let mut frame = match FrameAnnotation::from_value(&data) {
            Ok(frame) => frame,
            Err(err) => {
                self.mark_corrupt(path, &format!("invalid frame structure: {err}"));
                return make_default();
            }
        };
        if frame.width <= 0 {
            frame.width = width;
        }
        if frame.height <= 0 {
            frame.height = height;
        }
        frame
    }

    pub fn load_frame(
        &self,
        image: &Path,
        width: i32,
        height: i32,
    ) -> FrameAnnotation {
        self.load_frame_file(&self.frame_path(image), image, width, height)
    }

    pub fn load_frame_default(&self, image: &Path) -> FrameAnnotation {
        self.load_frame(image, 0, 0)
    }

    pub fn save_frame(
        &self,
        image: &Path,
        frame: &mut FrameAnnotation,
    ) -> Result<(), StoreError> {
        self.save_frame_opts(image, frame, false)
    }

    pub fn save_frame_locked(
        &self,
        image: &Path,
        frame: &mut FrameAnnotation,
    ) -> Result<(), StoreError> {
        self.save_frame_opts(image, frame, true)
    }

    pub fn save_frame_opts(
        &self,
        image: &Path,
        frame: &mut FrameAnnotation,
        locked: bool,
    ) -> Result<(), StoreError> {
        frame.touch();
        if frame.image.is_empty() {
            frame.image = self.rel(image);
        }
        let value = frame.to_value();
        self.write_json(&self.frame_path(image), &value, locked)
    }

    pub fn delete_frame(&self, image: &Path) -> Result<(), StoreError> {
        let path = self.frame_path(image);
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(StoreError::Io(err)),
        }
    }

    // -- blind repeats ------------------------------------------------------

    pub fn repeat_prefix(&self, image: &Path) -> String {
        format!("{}__", self.annotation_base(image))
    }

    pub fn repeat_path(
        &self,
        image: &Path,
        repeat_id: &str,
    ) -> Result<PathBuf, StoreError> {
        let normalized = normalize_repeat_id(Some(repeat_id))?.ok_or_else(|| {
            StoreError::InvalidRepeatId("repeat id must not be empty".to_string())
        })?;
        Ok(self.repeats_dir.join(format!(
            "{}{}.json",
            self.repeat_prefix(image),
            normalized
        )))
    }

    pub fn list_repeats(&self, image: &Path) -> Vec<String> {
        let prefix = self.repeat_prefix(image);
        if !self.repeats_dir.exists() {
            return Vec::new();
        }
        let Ok(entries) = fs::read_dir(&self.repeats_dir) else {
            return Vec::new();
        };
        let mut ids = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = match path.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => continue,
            };
            if name.len() <= 5 || !name.ends_with(".json") {
                continue;
            }
            if name.len() > prefix.len() + 5 && name.starts_with(&prefix) {
                let repeat_id = &name[prefix.len()..name.len() - 5];
                if valid_repeat_id(repeat_id) {
                    ids.push(repeat_id.to_string());
                }
            }
        }
        ids.sort_by(|a, b| natural_cmp(a, b));
        ids
    }

    /// All blind-repeat ids present on any frame of this subject.
    pub fn list_subject_repeats(&self) -> Vec<String> {
        if !self.repeats_dir.exists() {
            return Vec::new();
        }
        let prefixes: Vec<String> = scan_subject(&self.root)
            .iter()
            .flat_map(|series| series.images.iter())
            .map(|image| self.repeat_prefix(image))
            .collect();
        if prefixes.is_empty() {
            return Vec::new();
        }
        let Ok(entries) = fs::read_dir(&self.repeats_dir) else {
            return Vec::new();
        };
        let mut names = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = match path.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => continue,
            };
            if name.len() > 5 && name.ends_with(".json") {
                names.push(name);
            }
        }
        let mut ids: BTreeSet<String> = BTreeSet::new();
        for name in names {
            for prefix in &prefixes {
                if name.len() > prefix.len() + 5
                    && name.starts_with(prefix)
                    && name.ends_with(".json")
                {
                    let repeat_id = &name[prefix.len()..name.len() - 5];
                    if valid_repeat_id(repeat_id) {
                        ids.insert(repeat_id.to_string());
                    }
                    break;
                }
            }
        }
        let mut out: Vec<String> = ids.into_iter().collect();
        out.sort_by(|a, b| natural_cmp(a, b));
        out
    }

    pub fn load_repeat(
        &self,
        image: &Path,
        repeat_id: &str,
        width: i32,
        height: i32,
    ) -> Result<FrameAnnotation, StoreError> {
        let path = self.repeat_path(image, repeat_id)?;
        Ok(self.load_frame_file(&path, image, width, height))
    }

    pub fn save_repeat(
        &self,
        image: &Path,
        repeat_id: &str,
        frame: &mut FrameAnnotation,
    ) -> Result<(), StoreError> {
        self.save_repeat_opts(image, repeat_id, frame, false)
    }

    pub fn save_repeat_locked(
        &self,
        image: &Path,
        repeat_id: &str,
        frame: &mut FrameAnnotation,
    ) -> Result<(), StoreError> {
        self.save_repeat_opts(image, repeat_id, frame, true)
    }

    pub fn save_repeat_opts(
        &self,
        image: &Path,
        repeat_id: &str,
        frame: &mut FrameAnnotation,
        locked: bool,
    ) -> Result<(), StoreError> {
        frame.touch();
        if frame.image.is_empty() {
            frame.image = self.rel(image);
        }
        let path = self.repeat_path(image, repeat_id)?;
        let value = frame.to_value();
        self.write_json(&path, &value, locked)
    }

    pub fn delete_repeat(
        &self,
        image: &Path,
        repeat_id: &str,
    ) -> Result<(), StoreError> {
        let path = self.repeat_path(image, repeat_id)?;
        remove_annotation_file(&path)
    }

    // -- json ---------------------------------------------------------------

    pub fn file_signature(&self, path: &Path) -> Option<FileSignature> {
        Self::signature_of(path)
    }

    pub fn signature_of(path: &Path) -> Option<FileSignature> {
        let metadata = fs::metadata(path).ok()?;
        let modified = metadata.modified().ok()?;
        let nanos = match modified.duration_since(UNIX_EPOCH) {
            Ok(duration) => duration.as_nanos() as i128,
            Err(err) => -(err.duration().as_nanos() as i128),
        };
        Some((nanos, metadata.len()))
    }

    /// Remove all `.json` files in frames/ or repeats/? Not part of the
    /// Python API; kept out intentionally.
    fn write_json(
        &self,
        path: &Path,
        data: &Value,
        locked: bool,
    ) -> Result<(), StoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        if locked {
            self.write_json_locked(path, data)
        } else {
            let _guard = file_lock(path)?;
            self.write_json_locked(path, data)
        }
    }

    fn preserve_corrupt_copy(&self, path: &Path) {
        let now = Local::now();
        let stamp = format!(
            "{}-{:06}",
            now.format("%Y%m%d-%H%M%S"),
            now.timestamp_subsec_micros()
        );
        let base_name = path
            .file_name()
            .map(|name| name.to_os_string())
            .unwrap_or_default();
        let build_target = |suffix: String| {
            let mut name = base_name.clone();
            name.push(suffix);
            path.with_file_name(name)
        };
        let mut target = build_target(format!(".corrupt-{stamp}"));
        let mut counter = 1;
        while target.exists() {
            target = build_target(format!(".corrupt-{stamp}-{counter}"));
            counter += 1;
        }
        let _ = fs::copy(path, target);
    }

    fn write_json_locked(&self, path: &Path, data: &Value) -> Result<(), StoreError> {
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let tmp_name = format!(
            "{}.{}.{}.tmp",
            file_name,
            std::process::id(),
            Uuid::new_v4().simple()
        );
        let tmp = path.with_file_name(tmp_name);
        let text = to_pretty_json(data).map_err(StoreError::Json)?;
        let write_result = (|| -> io::Result<()> {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.flush()?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp);
            return Err(StoreError::Io(err));
        }
        if path.exists() {
            let is_corrupt = self.corrupt_paths.lock().unwrap().contains(path);
            if is_corrupt {
                self.preserve_corrupt_copy(path);
            } else {
                let bak = sidecar_path(path, ".bak");
                let _ = fs::copy(path, bak);
            }
        }
        if let Err(err) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(StoreError::Io(err));
        }
        self.corrupt_paths.lock().unwrap().remove(path);
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Frame listing helper (mirrors the basic shape of mcp_data.list_frames)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct FrameRow {
    pub name: String,
    pub stem: String,
    pub status: String,
    pub drafts: usize,
    pub ai_drafts: usize,
}

impl SubjectStore {
    pub fn list_frames(
        &self,
        series: &Series,
        status: Option<&str>,
        repeat: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<FrameRow>, StoreError> {
        if let Some(status) = status {
            if !matches!(status, "none" | "partial" | "draft" | "confirmed") {
                return Err(StoreError::Message(format!(
                    "invalid status: {status:?}; available: none, partial, draft, confirmed"
                )));
            }
        }
        if limit == 0 {
            return Err(StoreError::Message("limit must be > 0".to_string()));
        }
        let repeat_id = normalize_repeat_id_label(repeat, "repeat")?;
        let mut rows = Vec::new();
        for image in series.images.iter().skip(offset) {
            let frame = if let Some(ref repeat_id) = repeat_id {
                if self.list_repeats(image).contains(repeat_id) {
                    Some(self.load_repeat(image, repeat_id, 0, 0)?)
                } else {
                    None
                }
            } else if self.is_annotated(image) {
                Some(self.load_frame(image, 0, 0))
            } else {
                None
            };
            let (state, drafts, ai_drafts) = match frame {
                None => ("none".to_string(), 0usize, 0usize),
                Some(frame) => {
                    let mut drafts = 0usize;
                    let mut ai_drafts = 0usize;
                    for measurement in frame.vertebrae.values() {
                        if measurement.review_state == "draft" {
                            drafts += 1;
                            if measurement.source.to_lowercase().starts_with("llm") {
                                ai_drafts += 1;
                            }
                        }
                    }
                    for record in frame.missing.values() {
                        if record.review_state == "draft" {
                            drafts += 1;
                            if record.source.to_lowercase().starts_with("llm") {
                                ai_drafts += 1;
                            }
                        }
                    }
                    (
                        frame_status(&frame).to_string(),
                        drafts,
                        ai_drafts,
                    )
                }
            };
            if let Some(wanted) = status {
                if state != wanted {
                    continue;
                }
            }
            rows.push(FrameRow {
                name: image
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                stem: image
                    .file_stem()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                status: state,
                drafts,
                ai_drafts,
            });
            if rows.len() >= limit {
                break;
            }
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Measurement, MissingRecord, Transform};

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"fake").unwrap();
    }

    fn make_subject(name: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(name);
        fs::create_dir_all(&root).unwrap();
        (dir, root)
    }

    fn fixture_subject() -> (tempfile::TempDir, PathBuf) {
        let (dir, root) = make_subject("D01");
        for name in ["D01-R02.jpg", "D01-R01.jpg", "D01-R10.jpg"] {
            touch(&root.join("high_dose").join(name));
        }
        for idx in [90, 15, 40] {
            touch(&root.join("low_dose").join(format!("D01_f{idx:04}.jpg")));
        }
        (dir, root)
    }

    #[test]
    fn read_paths_do_not_create_anno_directory() {
        let (dir, root) = make_subject("S1");
        let image = root.join("high_dose").join("f1.jpg");
        touch(&image);
        let store = SubjectStore::new(&root).unwrap();
        assert!(!store.fallback);
        assert_eq!(store.anno_dir, store.root.join(".anno"));
        assert_eq!(store.frames_dir, store.anno_dir.join("frames"));
        assert_eq!(store.repeats_dir, store.anno_dir.join("repeats"));
        assert!(!root.join(".anno").exists());

        assert!(store.load_templates().is_empty());
        assert!(store.load_template_variants().is_empty());
        assert!(store.load_series_meta().is_empty());
        assert!(store.load_frame(&image, 0, 0).vertebrae.is_empty());
        assert!(store.load_repeat(&image, "R1", 0, 0).unwrap().vertebrae.is_empty());
        assert!(!store.is_annotated(&image));
        assert_eq!(store.frame_status(&image), "none");
        assert!(store.list_repeats(&image).is_empty());
        assert!(store.list_subject_repeats().is_empty());
        assert_eq!(scan_subject(&root).len(), 1);
        assert!(!root.join(".anno").exists());

        // Session construction is also read-only.
        let session = crate::session::Session::new(&root).unwrap();
        assert!(session.template("L1").is_none());
        assert!(session.template_variants_for("L1").is_empty());
        assert!(!root.join(".anno").exists());
        drop(session);
        drop(dir);
    }

    #[test]
    fn lazy_writes_create_required_directories() {
        let (dir, root) = make_subject("S2");
        let image = root.join("high_dose").join("f1.jpg");
        touch(&image);
        let store = SubjectStore::new(&root).unwrap();
        assert!(!root.join(".anno").exists());

        let contour = [[0.0, 0.0], [40.0, 0.0], [40.0, 30.0], [0.0, 30.0]];
        let template = Template::build("L3", &contour, &[0, 1], "high_dose/f1.jpg", 1, 2.0).unwrap();
        let mut templates = BTreeMap::new();
        templates.insert("L3".to_string(), template);
        store.save_templates(&templates, None).unwrap();
        assert!(store.templates_path().is_file());
        assert!(!root.join(".anno").join("frames").exists());

        let mut metas = BTreeMap::new();
        let mut meta = SeriesMeta::new("high_dose");
        meta.position = "AP".to_string();
        metas.insert("high_dose".to_string(), meta);
        store.save_series_meta(&metas).unwrap();
        assert!(store.series_meta_path().is_file());

        let mut frame = FrameAnnotation::new(&store.rel(&image), 12, 13);
        store.save_frame(&image, &mut frame).unwrap();
        assert!(store.frame_path(&image).is_file());

        let mut repeat = FrameAnnotation::new(&store.rel(&image), 21, 22);
        store.save_repeat(&image, "R1", &mut repeat).unwrap();
        assert!(store.repeat_path(&image, "R1").unwrap().is_file());
        drop(dir);
    }

    #[test]
    fn store_roundtrip_template_and_frame() {
        let (_dir, root) = fixture_subject();
        let store = SubjectStore::new(&root).unwrap();
        let contour = [[0.0, 0.0], [40.0, 0.0], [40.0, 30.0], [0.0, 30.0]];
        let template = Template::build("L3", &contour, &[0, 1], "high_dose/D01-R01.jpg", 1, 2.0).unwrap();
        let mut templates = BTreeMap::new();
        templates.insert("L3".to_string(), template.clone());
        store.save_templates(&templates, None).unwrap();
        let loaded = store.load_templates();
        assert_eq!(loaded.keys().cloned().collect::<Vec<_>>(), vec!["L3"]);
        assert!((loaded["L3"].area_px2 - 1200.0).abs() < 1e-9);
        assert!(loaded["L3"].endplate.angle_deg.abs() < 1e-9);
        assert!((loaded["L3"].linear_size_px - 1200.0f64.sqrt()).abs() < 1e-4);

        let image = root.join("low_dose").join("D01_f0015.jpg");
        let mut frame = FrameAnnotation::new(&store.rel(&image), 100, 80);
        let measurement = Measurement::from_template(
            &template,
            &Transform::new(10.0, 20.0, 2.0, 90.0),
        );
        frame.vertebrae.insert("L3".to_string(), measurement);
        store.save_frame(&image, &mut frame).unwrap();

        let again = store.load_frame(&image, 0, 0);
        assert_eq!(again.vertebrae["L3"].centroid, [10.0, 20.0]);
        assert!((again.vertebrae["L3"].area_px2 - 1200.0 * 4.0).abs() < 1e-6);
        assert!((again.vertebrae["L3"].angle_deg - 90.0).abs() < 1e-6);
    }

    #[test]
    fn corrupt_json_is_quarantined_and_preserved_on_write_only() {
        let (_dir, root) = fixture_subject();
        let store = SubjectStore::new(&root).unwrap();
        fs::create_dir_all(store.templates_path().parent().unwrap()).unwrap();
        fs::write(store.templates_path(), "{not json").unwrap();
        let templates_bak = sidecar_path(&store.templates_path(), ".bak");
        fs::write(&templates_bak, "{\"previous\": \"backup\"}").unwrap();

        assert!(store.load_templates().is_empty());
        assert!(store.load_error_count() >= 1);
        assert_eq!(fs::read_to_string(store.templates_path()).unwrap(), "{not json");
        let corrupt_before = fs::read_dir(store.templates_path().parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .count();
        assert_eq!(corrupt_before, 0);

        let contour = [[0.0, 0.0], [40.0, 0.0], [40.0, 30.0], [0.0, 30.0]];
        let template = Template::build("L3", &contour, &[0, 1], "high_dose/D01-R01.jpg", 1, 2.0).unwrap();
        let mut templates = BTreeMap::new();
        templates.insert("L3".to_string(), template);
        store.save_templates(&templates, None).unwrap();
        assert!((store.load_templates()["L3"].area_px2 - 1200.0).abs() < 1e-9);
        assert_eq!(
            fs::read_to_string(&templates_bak).unwrap(),
            "{\"previous\": \"backup\"}"
        );
        let corrupt_files: Vec<PathBuf> = fs::read_dir(store.templates_path().parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().contains(".corrupt-"))
                    .unwrap_or(false)
            })
            .collect();
        assert_eq!(corrupt_files.len(), 1);
        assert_eq!(fs::read_to_string(&corrupt_files[0]).unwrap(), "{not json");

        // Frame corrupt file behaves the same way.
        let image = root.join("low_dose").join("D01_f0015.jpg");
        let frame_path = store.frame_path(&image);
        fs::create_dir_all(frame_path.parent().unwrap()).unwrap();
        fs::write(&frame_path, "{broken").unwrap();
        let frame_bak = sidecar_path(&frame_path, ".bak");
        fs::write(&frame_bak, "{\"previous\": \"frame backup\"}").unwrap();
        let errors_before = store.load_error_count();
        assert!(store.load_frame(&image, 0, 0).vertebrae.is_empty());
        assert!(store.load_error_count() > errors_before);
        assert_eq!(fs::read_to_string(&frame_path).unwrap(), "{broken");
        let corrupt_frames = fs::read_dir(frame_path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .count();
        assert_eq!(corrupt_frames, 0);

        let mut frame = FrameAnnotation::new(&store.rel(&image), 10, 10);
        store.save_frame(&image, &mut frame).unwrap();
        assert!(frame_path.exists());
        assert_eq!(
            fs::read_to_string(&frame_bak).unwrap(),
            "{\"previous\": \"frame backup\"}"
        );
        let corrupt_frames: Vec<PathBuf> = fs::read_dir(frame_path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().contains(".corrupt-"))
                    .unwrap_or(false)
            })
            .collect();
        assert_eq!(corrupt_frames.len(), 1);
        assert_eq!(fs::read_to_string(&corrupt_frames[0]).unwrap(), "{broken");

        // Structurally invalid JSON is reported and left in place.
        fs::write(store.templates_path(), "{\"templates\": []}").unwrap();
        let errors_before = store.load_error_count();
        assert!(store.load_templates().is_empty());
        assert!(store.load_error_count() > errors_before);
        assert_eq!(
            fs::read_to_string(store.templates_path()).unwrap(),
            "{\"templates\": []}"
        );

        fs::write(&frame_path, "[1, 2, 3]").unwrap();
        let errors_before = store.load_error_count();
        assert!(store.load_frame(&image, 0, 0).vertebrae.is_empty());
        assert!(store.load_error_count() > errors_before);
        assert_eq!(fs::read_to_string(&frame_path).unwrap(), "[1, 2, 3]");
    }

    #[test]
    fn solo_image_keeps_legacy_annotation_and_repeat_paths() {
        let (_dir, root) = make_subject("S4");
        let image = root.join("high_dose").join("f1.jpg");
        touch(&image);
        let store = SubjectStore::new(&root).unwrap();
        assert_eq!(store.frame_path(&image), store.frames_dir.join("high_dose__f1.json"));
        assert_eq!(
            store.repeat_path(&image, "R1").unwrap(),
            store.repeats_dir.join("high_dose__f1__R1.json")
        );
        let mut repeat = FrameAnnotation::new(&store.rel(&image), 21, 22);
        store.save_repeat(&image, "R1", &mut repeat).unwrap();
        assert_eq!(store.list_repeats(&image), vec!["R1"]);
        assert_eq!(store.list_subject_repeats(), vec!["R1"]);
    }

    #[test]
    fn same_stem_different_extensions_have_distinct_paths() {
        let (_dir, root) = make_subject("S5");
        let jpg = root.join("high_dose").join("f1.jpg");
        let png = root.join("high_dose").join("f1.png");
        touch(&jpg);
        touch(&png);
        let store = SubjectStore::new(&root).unwrap();
        let jpg_frame = store.frame_path(&jpg);
        let png_frame = store.frame_path(&png);
        assert_eq!(jpg_frame.file_name().unwrap(), "high_dose__f1.jpg.json");
        assert_eq!(png_frame.file_name().unwrap(), "high_dose__f1.png.json");
        assert_ne!(jpg_frame, png_frame);
        assert_eq!(store.repeat_prefix(&jpg), "high_dose__f1.jpg__");
        assert_eq!(store.repeat_prefix(&png), "high_dose__f1.png__");
        assert_ne!(
            store.repeat_path(&jpg, "R1").unwrap(),
            store.repeat_path(&png, "R1").unwrap()
        );

        // Legacy shared files are intentionally ignored.
        let legacy_frame = store.frames_dir.join("high_dose__f1.json");
        let legacy_repeat = store.repeats_dir.join("high_dose__f1__OLD.json");
        fs::create_dir_all(legacy_frame.parent().unwrap()).unwrap();
        fs::create_dir_all(legacy_repeat.parent().unwrap()).unwrap();
        let mut legacy = FrameAnnotation::new("high_dose/f1.jpg", 77, 77);
        legacy.vertebrae.insert(
            "L3".to_string(),
            Measurement::new(
                "L3",
                vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
                [5.0, 5.0],
                0.0,
                1,
                100.0,
            ),
        );
        fs::write(&legacy_frame, to_pretty_json(&legacy.to_value()).unwrap()).unwrap();
        let mut legacy_rep = FrameAnnotation::new("high_dose/f1.jpg", 88, 88);
        legacy_rep.missing.insert("L4".to_string(), MissingRecord::new("L4"));
        fs::write(&legacy_repeat, to_pretty_json(&legacy_rep.to_value()).unwrap()).unwrap();
        assert_eq!(store.load_frame(&jpg, 5, 6).width, 5);
        assert_eq!(store.load_frame(&png, 5, 6).width, 5);
        assert_eq!(store.load_repeat(&jpg, "OLD", 5, 6).unwrap().width, 5);
        assert!(store.list_repeats(&jpg).is_empty());
        assert!(store.list_repeats(&png).is_empty());
        assert!(store.list_subject_repeats().is_empty());

        let mut jpg_f = FrameAnnotation::new(&store.rel(&jpg), 11, 12);
        let mut png_f = FrameAnnotation::new(&store.rel(&png), 13, 14);
        store.save_frame(&jpg, &mut jpg_f).unwrap();
        store.save_frame(&png, &mut png_f).unwrap();
        let mut jpg_r = FrameAnnotation::new(&store.rel(&jpg), 21, 22);
        let mut png_r = FrameAnnotation::new(&store.rel(&png), 23, 24);
        store.save_repeat(&jpg, "R1", &mut jpg_r).unwrap();
        store.save_repeat(&png, "R1", &mut png_r).unwrap();
        assert_eq!(store.load_frame(&jpg, 0, 0).width, 11);
        assert_eq!(store.load_frame(&png, 0, 0).width, 13);
        assert_eq!(store.load_repeat(&jpg, "R1", 0, 0).unwrap().width, 21);
        assert_eq!(store.load_repeat(&png, "R1", 0, 0).unwrap().width, 23);
        assert!(jpg_frame.is_file() && png_frame.is_file());
        assert_eq!(store.list_repeats(&jpg), vec!["R1"]);
        assert_eq!(store.list_repeats(&png), vec!["R1"]);
        assert_eq!(store.list_subject_repeats(), vec!["R1"]);
        assert!(!fs::read_to_string(&legacy_frame).unwrap().is_empty());
    }

    #[test]
    fn collision_detection_is_case_insensitive_for_extensions() {
        let (_dir, root) = make_subject("S6");
        let upper = root.join("low").join("f2.JPG");
        let lower = root.join("low").join("f2.png");
        touch(&upper);
        touch(&lower);
        let store = SubjectStore::new(&root).unwrap();
        assert_ne!(store.frame_path(&upper), store.frame_path(&lower));
        assert_eq!(
            store.frame_path(&upper).file_name().unwrap(),
            "low__f2.JPG.json"
        );
        assert_eq!(
            store.frame_path(&lower).file_name().unwrap(),
            "low__f2.png.json"
        );
    }

    #[test]
    fn delete_repeat_removes_only_target_json_bak_lock() {
        let (_dir, root) = fixture_subject();
        let store = SubjectStore::new(&root).unwrap();
        let image = root.join("low_dose").join("D01_f0015.jpg");
        let mut frame = FrameAnnotation::new(&store.rel(&image), 100, 80);
        store.save_repeat(&image, "R2", &mut frame).unwrap();
        store.save_repeat(&image, "R2", &mut frame).unwrap();
        store.save_repeat(&image, "R2_A", &mut frame).unwrap();
        store.save_repeat(&image, "R2_A", &mut frame).unwrap();
        let target = store.repeat_path(&image, "R2").unwrap();
        let peer = store.repeat_path(&image, "R2_A").unwrap();
        for path in [&target, &peer] {
            assert!(path.exists());
            assert!(sidecar_path(path, ".bak").exists());
            assert!(sidecar_path(path, ".lock").exists());
        }
        store.delete_repeat(&image, "R2").unwrap();
        assert!(!target.exists());
        assert!(!sidecar_path(&target, ".bak").exists());
        assert!(!sidecar_path(&target, ".lock").exists());
        assert!(peer.exists());
        assert!(sidecar_path(&peer, ".bak").exists());
        assert!(sidecar_path(&peer, ".lock").exists());
        assert_eq!(store.list_repeats(&image), vec!["R2_A"]);
    }

    #[test]
    fn repeat_validation_and_isolation() {
        assert_eq!(normalize_repeat_id(None).unwrap(), None);
        assert_eq!(normalize_repeat_id(Some("  R1 ")).unwrap(), Some("R1".to_string()));
        assert!(normalize_repeat_id(Some("bad/id")).is_err());
        assert!(normalize_repeat_id(Some("")).unwrap().is_none());
        let (_dir, root) = fixture_subject();
        let store = SubjectStore::new(&root).unwrap();
        let image = root.join("low_dose").join("D01_f0015.jpg");
        assert!(store.repeat_path(&image, "../x").is_err());
        assert!(store.repeat_path(&image, "").is_err());
        let mut frame = FrameAnnotation::new(&store.rel(&image), 100, 80);
        frame
            .missing
            .insert("L4".to_string(), MissingRecord::new("L4"));
        store.save_repeat(&image, "R__odd", &mut frame).unwrap();
        assert_eq!(store.list_repeats(&image), vec!["R__odd"]);
        assert_eq!(store.list_subject_repeats(), vec!["R__odd"]);
        // invalid repeat id doesn't create anything
        assert!(!root.join(".anno").join("repeats").join("bad").exists());
    }

    #[test]
    fn subject_store_rejects_anno_as_file_without_fallback() {
        let (dir, root) = make_subject("S7");
        fs::write(root.join(".anno"), "not a directory").unwrap();
        let err = SubjectStore::new(&root).unwrap_err();
        assert!(err.to_string().contains("标注目录"));
        drop(dir);
    }

    #[test]
    fn file_lock_is_reentrant_only_after_drop_and_creates_lock_sidecar() {
        let (dir, root) = make_subject("S8");
        let path = root.join(".anno").join("frame.json");
        let lock = file_lock_with_timeout(&path, Duration::from_secs(1)).unwrap();
        assert!(lock_path_for(&path).exists());
        // A second lock request should time out quickly.
        let second = file_lock_with_timeout(&path, Duration::from_millis(50));
        assert!(second.is_err());
        drop(lock);
        let _again = file_lock_with_timeout(&path, Duration::from_secs(1)).unwrap();
        drop(dir);
    }

    #[test]
    fn frame_status_and_saved_summary() {
        let (_dir, root) = fixture_subject();
        let store = SubjectStore::new(&root).unwrap();
        let image = root.join("low_dose").join("D01_f0015.jpg");
        assert_eq!(store.frame_status(&image), "none");
        let mut frame = FrameAnnotation::new(&store.rel(&image), 100, 80);
        frame.vertebrae.insert(
            "L3".to_string(),
            Measurement::new(
                "L3",
                vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
                [5.0, 5.0],
                0.0,
                1,
                100.0,
            ),
        );
        store.save_frame(&image, &mut frame).unwrap();
        assert_eq!(store.frame_status(&image), "partial");
        let payload = store.load_frame(&image, 0, 0).to_value();
        assert_eq!(payload["frame_status"], "partial");
        assert_eq!(payload["summary"]["recorded"], 1);
        for level in ["L1", "L2", "L4", "L5", "S1"] {
            frame.missing.insert(
                level.to_string(),
                MissingRecord {
                    vertebra: level.to_string(),
                    reason: "out_of_view".to_string(),
                    ..MissingRecord::new(level)
                },
            );
        }
        store.save_frame(&image, &mut frame).unwrap();
        assert_eq!(store.frame_status(&image), "confirmed");
        assert_eq!(
            store.load_frame(&image, 0, 0).to_value()["summary"]["recorded"],
            6
        );
    }

    #[test]
    fn list_frames_basic_status_filtering() {
        let (_dir, root) = fixture_subject();
        let store = SubjectStore::new(&root).unwrap();
        let series = crate::series::resolve_series(&root, "low_dose").unwrap();
        let rows = store.list_frames(&series, Some("none"), None, 2, 0).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.status == "none"));
        assert_eq!(rows[0].name, "D01_f0015.jpg");
    }
}
