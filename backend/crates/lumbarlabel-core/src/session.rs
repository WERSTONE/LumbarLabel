//! Session state: subject, templates and the currently open frame.
//!
//! Mirrors `lumbarlabel/core/session.py` and the frame-detail/transaction
//! helpers used by the API layer.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::json_util::json_i64;
use crate::models::{
    FrameAnnotation, Measurement, MissingRecord, Template, frame_status,
};
use crate::paths::resolve_path;
use crate::series::{Branch, SeriesMeta};
use crate::store::{FileSignature, StoreError, SubjectStore};
use serde_json::{Map, Value};

pub struct Session {
    pub root: PathBuf,
    pub store: SubjectStore,
    pub templates: BTreeMap<String, Template>,
    pub template_variants: BTreeMap<String, Vec<Template>>,
    pub series_meta: BTreeMap<String, SeriesMeta>,
    pub image_path: Option<PathBuf>,
    pub frame: FrameAnnotation,
    pub active_repeat: Option<String>,
    frame_signature: Option<FileSignature>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("root", &self.root)
            .field("image_path", &self.image_path)
            .field("active_repeat", &self.active_repeat)
            .field("frame", &self.frame)
            .finish()
    }
}

impl Session {
    pub fn new<P: AsRef<Path>>(root: P) -> Result<Self, StoreError> {
        let root = resolve_path(root.as_ref());
        let store = SubjectStore::new(&root)?;
        let templates = store.load_templates();
        let mut template_variants = store.load_template_variants();
        let series_meta = store.load_series_meta();
        for (vertebra, template) in &templates {
            let variants = template_variants.entry(vertebra.clone()).or_default();
            if !variants
                .iter()
                .any(|item| item.source_image == template.source_image)
            {
                variants.push(template.clone());
            }
        }
        let frame = FrameAnnotation::new("", 0, 0);
        Ok(Self {
            root,
            store,
            templates,
            template_variants,
            series_meta,
            image_path: None,
            frame,
            active_repeat: None,
            frame_signature: None,
        })
    }

    // -- subject ------------------------------------------------------------

    pub fn subject_name(&self) -> String {
        self.root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    pub fn series_meta_for(&mut self, series: &str) -> &mut SeriesMeta {
        self.series_meta
            .entry(series.to_string())
            .or_insert_with(|| SeriesMeta::new(series))
    }

    pub fn save_series_meta(&mut self, meta: &SeriesMeta) -> Result<(), StoreError> {
        let key = meta.series.clone();
        let had_previous = self.series_meta.contains_key(&key);
        let previous = self.series_meta.get(&key).cloned();
        self.series_meta.insert(key.clone(), meta.clone());
        let result = self.store.save_series_meta(&self.series_meta);
        if result.is_err() {
            if had_previous {
                if let Some(previous) = previous {
                    self.series_meta.insert(key, previous);
                }
            } else {
                self.series_meta.remove(&key);
            }
        }
        result
    }

    /// Persist the current in-memory series metadata map without replacing an
    /// entry (useful after mutating a `series_meta_for` reference in place).
    pub fn persist_series_meta(&mut self) -> Result<(), StoreError> {
        self.store.save_series_meta(&self.series_meta)
    }

    pub fn series_branches(&self, series: &str) -> Vec<Branch> {
        self.series_meta
            .get(series)
            .map(|meta| meta.branches.clone())
            .unwrap_or_default()
    }

    pub fn save_branches(
        &mut self,
        series: &str,
        branches: Vec<Branch>,
    ) -> Result<(), StoreError> {
        let mut meta = self
            .series_meta
            .get(series)
            .cloned()
            .unwrap_or_else(|| SeriesMeta::new(series));
        meta.branches = branches;
        self.save_series_meta(&meta)
    }

    // -- frame --------------------------------------------------------------

    pub fn open_image(
        &mut self,
        path: &Path,
        width: i32,
        height: i32,
    ) -> FrameAnnotation {
        let frame = self.store.load_frame(path, width, height);
        let signature = self.store.file_signature(&self.store.frame_path(path));
        self.image_path = Some(path.to_path_buf());
        self.active_repeat = None;
        self.frame = frame;
        self.frame_signature = signature;
        self.frame.clone()
    }

    pub fn open_repeat(
        &mut self,
        path: &Path,
        repeat_id: &str,
        width: i32,
        height: i32,
    ) -> Result<FrameAnnotation, StoreError> {
        self.image_path = Some(path.to_path_buf());
        self.active_repeat = Some(repeat_id.to_string());
        let frame = self.store.load_repeat(path, repeat_id, width, height)?;
        let repeat_path = self.store.repeat_path(path, repeat_id)?;
        let signature = self.store.file_signature(&repeat_path);
        self.frame = frame;
        self.frame_signature = signature;
        Ok(self.frame.clone())
    }

    pub fn repeat_ids(&self) -> Vec<String> {
        match &self.image_path {
            Some(image) => self.store.list_repeats(image),
            None => Vec::new(),
        }
    }

    pub fn list_repeats_for(&self, image: &Path) -> Vec<String> {
        self.store.list_repeats(image)
    }

    pub fn load_repeat_frame(
        &self,
        image: &Path,
        repeat_id: &str,
        width: i32,
        height: i32,
    ) -> Result<FrameAnnotation, StoreError> {
        self.store.load_repeat(image, repeat_id, width, height)
    }

    pub fn save_repeat_frame(
        &self,
        image: &Path,
        repeat_id: &str,
        frame: &mut FrameAnnotation,
    ) -> Result<(), StoreError> {
        self.store.save_repeat(image, repeat_id, frame)
    }

    pub fn delete_repeat_frame(
        &self,
        image: &Path,
        repeat_id: &str,
    ) -> Result<(), StoreError> {
        self.store.delete_repeat(image, repeat_id)
    }

    /// Load a frame/repeat into this session without changing
    /// `image_path`/`active_repeat` (helper for listing/reads).
    pub fn load_frame_for(
        &self,
        image: &Path,
        width: i32,
        height: i32,
    ) -> FrameAnnotation {
        self.store.load_frame(image, width, height)
    }

    pub fn current_frame_path(&self) -> Result<Option<PathBuf>, StoreError> {
        let Some(image) = &self.image_path else {
            return Ok(None);
        };
        if let Some(repeat) = &self.active_repeat {
            Ok(Some(self.store.repeat_path(image, repeat)?))
        } else {
            Ok(Some(self.store.frame_path(image)))
        }
    }

    pub fn save_frame(&mut self) -> Result<(), StoreError> {
        let Some(image_path) = self.image_path.clone() else {
            return Ok(());
        };
        let snapshot_updated_at = self.frame.updated_at.clone();
        let snapshot_image = self.frame.image.clone();
        let empty = self.frame.vertebrae.is_empty() && self.frame.missing.is_empty();
        let Some(path) = self.current_frame_path()? else {
            return Ok(());
        };
        if self.store.file_signature(&path) != self.frame_signature {
            return Err(StoreError::ExternalModified(
                "标注文件已被外部修改；请重新载入当前帧（F5）后再保存".to_string(),
            ));
        }
        let result: Result<(), StoreError> = if let Some(repeat) = self.active_repeat.clone() {
            if empty {
                self.store.delete_repeat(&image_path, &repeat)
            } else {
                self.store
                    .save_repeat(&image_path, &repeat, &mut self.frame)
            }
        } else if empty {
            self.store.delete_frame(&image_path)
        } else {
            self.store.save_frame(&image_path, &mut self.frame)
        };
        match result {
            Ok(()) => {
                self.frame_signature = self.store.file_signature(&path);
                Ok(())
            }
            Err(err) => {
                self.frame.updated_at = snapshot_updated_at;
                self.frame.image = snapshot_image;
                Err(err)
            }
        }
    }

    /// Mirror the API's `_save_frame_transactionally`: snapshot the frame via
    /// its JSON representation, run the mutation, save, and restore the whole
    /// frame if either step fails. External-modification conflicts surface as
    /// `StoreError::ExternalModified` for the API layer to map to HTTP 409.
    pub fn save_frame_transactionally<F>(&mut self, mutate: F) -> Result<(), StoreError>
    where
        F: FnOnce(&mut FrameAnnotation) -> Result<(), StoreError>,
    {
        let snapshot = self.frame.to_value();
        let result = (|| -> Result<(), StoreError> {
            mutate(&mut self.frame)?;
            self.save_frame()
        })();
        if result.is_err() {
            if let Ok(restored) = FrameAnnotation::from_value(&snapshot) {
                self.frame = restored;
            }
        }
        result
    }

    pub fn add_measurement(&mut self, measurement: Measurement) -> Result<(), StoreError> {
        let snapshot = self.frame.clone();
        let vertebra = measurement.vertebra.clone();
        self.frame.missing.remove(&vertebra);
        self.frame.vertebrae.insert(vertebra, measurement);
        match self.save_frame() {
            Ok(()) => Ok(()),
            Err(err) => {
                self.frame = snapshot;
                Err(err)
            }
        }
    }

    pub fn remove_measurement(&mut self, vertebra: &str) -> Result<(), StoreError> {
        if !self.frame.vertebrae.contains_key(vertebra) {
            return Ok(());
        }
        let snapshot = self.frame.clone();
        self.frame.vertebrae.remove(vertebra);
        match self.save_frame() {
            Ok(()) => Ok(()),
            Err(err) => {
                self.frame = snapshot;
                Err(err)
            }
        }
    }

    pub fn mark_missing(&mut self, record: MissingRecord) -> Result<(), StoreError> {
        let snapshot = self.frame.clone();
        let vertebra = record.vertebra.clone();
        self.frame.vertebrae.remove(&vertebra);
        self.frame.missing.insert(vertebra, record);
        match self.save_frame() {
            Ok(()) => Ok(()),
            Err(err) => {
                self.frame = snapshot;
                Err(err)
            }
        }
    }

    pub fn clear_missing(&mut self, vertebra: &str) -> Result<(), StoreError> {
        if !self.frame.missing.contains_key(vertebra) {
            return Ok(());
        }
        let snapshot = self.frame.clone();
        self.frame.missing.remove(vertebra);
        match self.save_frame() {
            Ok(()) => Ok(()),
            Err(err) => {
                self.frame = snapshot;
                Err(err)
            }
        }
    }

    pub fn measurement(&self, vertebra: &str) -> Option<&Measurement> {
        self.frame.vertebrae.get(vertebra)
    }

    pub fn missing_record(&self, vertebra: &str) -> Option<&MissingRecord> {
        self.frame.missing.get(vertebra)
    }

    pub fn frame_status(&self) -> &'static str {
        frame_status(&self.frame)
    }

    // -- templates ----------------------------------------------------------

    pub fn template(&self, vertebra: &str) -> Option<&Template> {
        self.templates.get(vertebra)
    }

    pub fn template_variants_for(&self, vertebra: &str) -> Vec<Template> {
        self.template_variants
            .get(vertebra)
            .cloned()
            .unwrap_or_default()
    }

    pub fn select_template(
        &mut self,
        vertebra: &str,
        source_image: &str,
        version: Option<i32>,
    ) -> Result<bool, StoreError> {
        let found = self
            .template_variants
            .get(vertebra)
            .and_then(|items| {
                items.iter().find(|template| {
                    template.source_image == source_image
                        && version.map_or(true, |wanted| template.version == wanted)
                })
            })
            .cloned();
        let Some(template) = found else {
            return Ok(false);
        };
        let had_previous = self.templates.contains_key(vertebra);
        let previous = self.templates.get(vertebra).cloned();
        self.templates.insert(vertebra.to_string(), template);
        if let Err(err) = self.persist_templates() {
            if had_previous {
                if let Some(previous) = previous {
                    self.templates.insert(vertebra.to_string(), previous);
                }
            } else {
                self.templates.remove(vertebra);
            }
            return Err(err);
        }
        Ok(true)
    }

    pub fn save_template(&mut self, template: &mut Template) -> Result<(), StoreError> {
        let vertebra = template.vertebra.clone();
        let variants_existed = self.template_variants.contains_key(&vertebra);
        let variants_before = self
            .template_variants
            .get(&vertebra)
            .cloned()
            .unwrap_or_default();
        let template_existed = self.templates.contains_key(&vertebra);
        let template_before = self.templates.get(&vertebra).cloned();
        let version_before = template.version;
        let max_version = self
            .template_variants
            .get(&vertebra)
            .map(|items| items.iter().map(|item| item.version).max().unwrap_or(0))
            .unwrap_or(0);
        template.version = max_version + 1;
        let variants = self
            .template_variants
            .entry(vertebra.clone())
            .or_default();
        if let Some(index) = variants
            .iter()
            .position(|item| item.source_image == template.source_image)
        {
            variants[index] = template.clone();
        } else {
            variants.push(template.clone());
        }
        self.templates
            .insert(vertebra.clone(), template.clone());
        if let Err(err) = self.persist_templates() {
            template.version = version_before;
            if variants_existed {
                self.template_variants
                    .insert(vertebra.clone(), variants_before);
            } else {
                self.template_variants.remove(&vertebra);
            }
            if template_existed {
                if let Some(previous) = template_before {
                    self.templates.insert(vertebra.clone(), previous);
                }
            } else {
                self.templates.remove(&vertebra);
            }
            return Err(err);
        }
        Ok(())
    }

    /// Convenience wrapper returning the saved template with its bumped
    /// version (mirrors Python's `saved = session.save_template(template)`).
    pub fn save_template_owned(
        &mut self,
        mut template: Template,
    ) -> Result<Template, StoreError> {
        self.save_template(&mut template)?;
        Ok(template)
    }

    pub fn delete_template(
        &mut self,
        vertebra: &str,
        source_image: Option<&str>,
    ) -> Result<(), StoreError> {
        let variants_existed = self.template_variants.contains_key(vertebra);
        let variants_before = self
            .template_variants
            .get(vertebra)
            .cloned()
            .unwrap_or_default();
        let template_existed = self.templates.contains_key(vertebra);
        let template_before = self.templates.get(vertebra).cloned();
        let variants = self
            .template_variants
            .get(vertebra)
            .cloned()
            .unwrap_or_default();
        let active = self.templates.get(vertebra).cloned();
        let target_source = source_image
            .map(|value| value.to_string())
            .or_else(|| active.as_ref().map(|item| item.source_image.clone()));
        let remaining: Vec<Template> = match target_source {
            Some(target) => variants
                .into_iter()
                .filter(|item| item.source_image != target)
                .collect(),
            None => Vec::new(),
        };
        if !remaining.is_empty() {
            let mut best = remaining[0].clone();
            for item in remaining.iter().skip(1) {
                if item.version > best.version {
                    best = item.clone();
                }
            }
            self.template_variants
                .insert(vertebra.to_string(), remaining);
            self.templates.insert(vertebra.to_string(), best);
        } else {
            self.template_variants.remove(vertebra);
            self.templates.remove(vertebra);
        }
        if let Err(err) = self.persist_templates() {
            if variants_existed {
                self.template_variants
                    .insert(vertebra.to_string(), variants_before);
            } else {
                self.template_variants.remove(vertebra);
            }
            if template_existed {
                if let Some(previous) = template_before {
                    self.templates.insert(vertebra.to_string(), previous);
                }
            } else {
                self.templates.remove(vertebra);
            }
            return Err(err);
        }
        Ok(())
    }

    pub fn persist_templates(&self) -> Result<(), StoreError> {
        self.store
            .save_templates(&self.templates, Some(&self.template_variants))
    }
}

/// Build the `frame_detail` payload used by API responses.
pub fn frame_detail(
    frame: &FrameAnnotation,
    store: &SubjectStore,
    image_path: &Path,
) -> Value {
    let image = if frame.image.is_empty() {
        store.rel(image_path)
    } else {
        frame.image.clone()
    };
    let mut vertebrae = Map::new();
    for (level, measurement) in &frame.vertebrae {
        let mut value = measurement.to_value();
        if let Value::Object(ref mut map) = value {
            map.insert("vertebra".to_string(), Value::String(level.clone()));
        }
        vertebrae.insert(level.clone(), value);
    }
    let mut missing = Map::new();
    for (level, record) in &frame.missing {
        missing.insert(level.clone(), record.to_value());
    }
    let mut root = Map::new();
    root.insert(
        "width".to_string(),
        json_i64(frame.width as i64),
    );
    root.insert(
        "height".to_string(),
        json_i64(frame.height as i64),
    );
    root.insert("image".to_string(), Value::String(image));
    root.insert(
        "updated_at".to_string(),
        Value::String(frame.updated_at.clone()),
    );
    root.insert("vertebrae".to_string(), Value::Object(vertebrae));
    root.insert("missing".to_string(), Value::Object(missing));
    Value::Object(root)
}

impl Session {
    pub fn current_frame_detail(&self, image_path: &Path) -> Value {
        frame_detail(&self.frame, &self.store, image_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Transform, VERTEBRAE};
    use serde_json::json;
    use std::fs;

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"fake").unwrap();
    }

    fn make_subject(name: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(name);
        let image = root.join("low_dose").join("f1.jpg");
        touch(&image);
        touch(&root.join("high_dose").join("R01.jpg"));
        touch(&root.join("high_dose").join("R02.jpg"));
        (dir, root, image)
    }

    fn square_contour() -> Vec<[f64; 2]> {
        vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]
    }

    fn test_template(vertebra: &str, source: &str) -> Template {
        Template::build(vertebra, &square_contour(), &[0, 1], source, 1, 2.0).unwrap()
    }

    #[test]
    fn session_version_bump_and_delete() {
        let (_dir, root, _image) = make_subject("S");
        let mut session = Session::new(&root).unwrap();
        let mut t1 = test_template("L4", "high_dose/R01.jpg");
        session.save_template(&mut t1).unwrap();
        assert_eq!(t1.version, 1);
        let mut t2 = test_template("L4", "high_dose/R02.jpg");
        session.save_template(&mut t2).unwrap();
        assert_eq!(t2.version, 2);
        assert!(session.template("L4").unwrap().source_image.ends_with("R02.jpg"));
        assert_eq!(session.template_variants_for("L4").len(), 2);
        session.delete_template("L4", Some(&t2.source_image)).unwrap();
        assert!(session.template("L4").unwrap().source_image.ends_with("R01.jpg"));
        session.delete_template("L4", Some("high_dose/R01.jpg")).unwrap();
        assert!(session.template("L4").is_none());
        assert!(session.template_variants_for("L4").is_empty());
        assert!(!root.join(".anno").exists() == false);
    }

    #[test]
    fn multiple_templates_per_vertebra_and_switch() {
        let (_dir, root, _image) = make_subject("S");
        let mut session = Session::new(&root).unwrap();
        for (index, source) in ["R01", "R02"].iter().enumerate() {
            let template =
                test_template("L3", &format!("high_dose/{source}.jpg"));
            let saved = session.save_template_owned(template).unwrap();
            assert_eq!(saved.version, (index + 1) as i32);
        }
        let variants = session.template_variants_for("L3");
        assert_eq!(variants.len(), 2);
        assert_eq!(
            variants.iter().map(|t| t.source_image.clone()).collect::<Vec<_>>(),
            vec!["high_dose/R01.jpg", "high_dose/R02.jpg"]
        );
        assert!(session
            .select_template("L3", "high_dose/R01.jpg", None)
            .unwrap());
        assert_eq!(
            session.template("L3").unwrap().source_image,
            "high_dose/R01.jpg"
        );
        assert_eq!(session.template("L3").unwrap().version, 1);
        let reloaded = Session::new(&root).unwrap();
        assert_eq!(reloaded.template_variants_for("L3").len(), 2);
        assert_eq!(reloaded.template("L3").unwrap().version, 1);
    }

    #[test]
    fn empty_frame_removes_json_and_missing_roundtrip() {
        let (_dir, root, image) = make_subject("S");
        let mut session = Session::new(&root).unwrap();
        session.open_image(&image, 100, 80);
        session
            .add_measurement(Measurement::new(
                "L3",
                square_contour(),
                [5.0, 5.0],
                0.0,
                1,
                100.0,
            ))
            .unwrap();
        let path = session.store.frame_path(&image);
        assert!(path.exists());
        session.remove_measurement("L3").unwrap();
        assert!(!path.exists());

        let mut record = MissingRecord::new("L4");
        record.reason = "occluded".to_string();
        record.direction = "not_attempted".to_string();
        record.note = "与 L3 重叠".to_string();
        session.mark_missing(record).unwrap();
        assert!(path.exists());
        let frame = session.store.load_frame(&image, 0, 0);
        assert_eq!(frame.missing["L4"].reason, "occluded");
        assert_eq!(frame.missing["L4"].direction, "not_attempted");
        assert!(frame.vertebrae.is_empty());
        session.clear_missing("L4").unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn measurement_replaces_missing_and_completes_frame() {
        let (_dir, root, image) = make_subject("S");
        let mut session = Session::new(&root).unwrap();
        let mut record = MissingRecord::new("L4");
        record.reason = "blurred".to_string();
        session.open_image(&image, 100, 80);
        session.mark_missing(record).unwrap();
        session
            .add_measurement(Measurement::new(
                "L4",
                square_contour(),
                [5.0, 5.0],
                0.0,
                1,
                100.0,
            ))
            .unwrap();
        assert!(!session.frame.missing.contains_key("L4"));
        assert!(session.frame.vertebrae.contains_key("L4"));
        assert_eq!(session.store.frame_status(&image), "partial");
        for level in ["L1", "L2", "L3", "L5", "S1"] {
            session.mark_missing(MissingRecord::new(level)).unwrap();
        }
        assert_eq!(session.store.frame_status(&image), "confirmed");
        let payload = session.frame.to_value();
        assert_eq!(payload["summary"]["recorded"], 6);
        assert_eq!(payload["summary"]["total"], 6);
        for level in VERTEBRAE {
            // all protocol levels are recorded either way
            assert!(
                payload["vertebrae"].get(level).is_some()
                    || payload["missing"].get(level).is_some()
            );
        }
    }

    #[test]
    fn external_modification_is_detected() {
        let (_dir, root, image) = make_subject("S");
        let mut session = Session::new(&root).unwrap();
        session.open_image(&image, 100, 80);
        session
            .add_measurement(Measurement::new(
                "L3",
                square_contour(),
                [5.0, 5.0],
                0.0,
                1,
                100.0,
            ))
            .unwrap();
        let path = session.store.frame_path(&image);
        // External writer touches/changes file contents.
        let mut external = session.store.load_frame(&image, 0, 0);
        external.width = 123;
        crate::store::SubjectStore::new(&root)
            .unwrap()
            .save_frame(&image, &mut external)
            .unwrap();
        // Force a different mtime/size so signature definitely differs.
        std::thread::sleep(std::time::Duration::from_millis(5));
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        use std::io::Write;
        f.write_all(b"\n").unwrap();
        drop(f);
        std::thread::sleep(std::time::Duration::from_millis(5));
        let old = session.frame.clone();
        let result = session.save_frame_transactionally(|frame| {
            frame.vertebrae.get_mut("L3").unwrap().review_state =
                "draft".to_string();
            Ok(())
        });
        match result {
            Err(StoreError::ExternalModified(_)) => {}
            other => panic!("expected ExternalModified, got {other:?}"),
        }
        assert_eq!(session.frame.vertebrae["L3"].review_state, old.vertebrae["L3"].review_state);
    }

    #[test]
    fn mutation_rolls_back_on_write_error() {
        let (_dir, root, image) = make_subject("S");
        let mut session = Session::new(&root).unwrap();
        session.open_image(&image, 100, 80);
        session
            .add_measurement(Measurement::new(
                "L3",
                square_contour(),
                [5.0, 5.0],
                0.0,
                1,
                100.0,
            ))
            .unwrap();
        let before = session.frame.to_value();
        let path = session.store.frame_path(&image);
        // Sabotage the destination so writing fails (destination is a dir).
        fs::remove_file(&path).unwrap();
        fs::create_dir_all(path.join("blocker")).unwrap();
        assert!(session
            .add_measurement(Measurement::new(
                "L2",
                square_contour(),
                [8.0, 9.0],
                0.0,
                1,
                100.0
            ))
            .is_err());
        assert_eq!(session.frame.to_value(), before);
        assert!(session.remove_measurement("L3").is_err());
        assert_eq!(session.frame.to_value(), before);
        assert!(session
            .mark_missing(MissingRecord::new("L5"))
            .is_err());
        assert_eq!(session.frame.to_value(), before);
        assert!(session.save_frame().is_err());
        assert_eq!(session.frame.to_value(), before);
    }

    #[test]
    fn series_meta_rolls_back_on_write_error() {
        let (_dir, root, _image) = make_subject("S");
        let mut session = Session::new(&root).unwrap();
        let mut original = SeriesMeta::new("low_dose");
        original.position = "standing".to_string();
        session.save_series_meta(&original).unwrap();
        let path = session.store.series_meta_path();
        fs::remove_file(&path).unwrap();
        fs::create_dir_all(path.join("blocker")).unwrap();
        let mut replacement = SeriesMeta::new("low_dose");
        replacement.position = "supine".to_string();
        assert!(session.save_series_meta(&replacement).is_err());
        assert_eq!(session.series_meta["low_dose"].position, "standing");
        let fresh = SeriesMeta::new("high_dose");
        assert!(session.save_series_meta(&fresh).is_err());
        assert!(!session.series_meta.contains_key("high_dose"));
    }

    #[test]
    fn template_mutations_roll_back_on_write_error() {
        let (_dir, root, _image) = make_subject("S");
        let mut session = Session::new(&root).unwrap();
        let mut t1 = test_template("L3", "high_dose/R01.jpg");
        let mut t2 = test_template("L3", "high_dose/R02.jpg");
        session.save_template(&mut t1).unwrap();
        session.save_template(&mut t2).unwrap();
        let variants_before = session.template_variants_for("L3");
        let path = session.store.templates_path();
        fs::remove_file(&path).unwrap();
        fs::create_dir_all(path.join("blocker")).unwrap();

        assert!(session
            .select_template("L3", "high_dose/R01.jpg", None)
            .is_err());
        assert_eq!(
            session.templates["L3"].source_image,
            "high_dose/R02.jpg"
        );

        let mut new_vertebra = test_template("L4", "high_dose/R01.jpg");
        assert!(session.save_template(&mut new_vertebra).is_err());
        assert!(!session.templates.contains_key("L4"));
        assert!(!session.template_variants.contains_key("L4"));
        assert_eq!(new_vertebra.version, 1);

        let mut replacement = test_template("L3", "high_dose/R02.jpg");
        assert!(session.save_template(&mut replacement).is_err());
        assert_eq!(replacement.version, 1);
        assert_eq!(
            session.templates["L3"].source_image,
            "high_dose/R02.jpg"
        );
        let after_variants = session.template_variants_for("L3");
        assert_eq!(
            after_variants
                .iter()
                .map(|t| t.source_image.clone())
                .collect::<Vec<_>>(),
            variants_before
                .iter()
                .map(|t| t.source_image.clone())
                .collect::<Vec<_>>()
        );

        let mut appended = test_template("L3", "high_dose/R03.jpg");
        assert!(session.save_template(&mut appended).is_err());
        assert_eq!(appended.version, 1);
        assert_eq!(session.template_variants_for("L3").len(), 2);

        assert!(session
            .delete_template("L3", Some("high_dose/R02.jpg"))
            .is_err());
        assert_eq!(
            session.templates["L3"].source_image,
            "high_dose/R02.jpg"
        );
        assert_eq!(session.template_variants_for("L3").len(), 2);
    }

    #[test]
    fn repeat_isolation_and_removal() {
        let (_dir, root, image) = make_subject("S");
        let mut session = Session::new(&root).unwrap();
        session.open_image(&image, 100, 80);
        session
            .add_measurement(Measurement::new(
                "L2",
                square_contour(),
                [5.0, 5.0],
                0.0,
                1,
                100.0,
            ))
            .unwrap();
        assert!(session.repeat_ids().is_empty());
        session.open_repeat(&image, "R2", 100, 80).unwrap();
        assert_eq!(session.active_repeat.as_deref(), Some("R2"));
        session
            .add_measurement(Measurement::new(
                "L2",
                square_contour(),
                [95.0, 50.0],
                0.0,
                1,
                100.0,
            ))
            .unwrap();
        assert_eq!(session.repeat_ids(), vec!["R2"]);
        assert_eq!(session.store.list_subject_repeats(), vec!["R2"]);

        session.open_image(&image, 100, 80);
        assert!(session.active_repeat.is_none());
        assert_eq!(session.frame.vertebrae["L2"].centroid, [5.0, 5.0]);
        assert_eq!(session.repeat_ids(), vec!["R2"]);

        session.open_repeat(&image, "R2", 100, 80).unwrap();
        assert_eq!(session.repeat_ids(), vec!["R2"]);
        session.remove_measurement("L2").unwrap();
        assert!(session.repeat_ids().is_empty());
        assert!(session.store.is_annotated(&image));
    }

    #[test]
    fn frame_detail_includes_vertebra_and_fallback_image() {
        let (_dir, root, image) = make_subject("S");
        let mut session = Session::new(&root).unwrap();
        session.open_image(&image, 40, 30);
        session
            .add_measurement(Measurement::new(
                "L3",
                square_contour(),
                [5.0, 5.0],
                0.0,
                1,
                100.0,
            ))
            .unwrap();
        let mut missing = MissingRecord::new("L4");
        missing.reason = "occluded".to_string();
        session.mark_missing(missing).unwrap();
        let detail = frame_detail(&session.frame, &session.store, &image);
        assert_eq!(detail["width"], json!(40));
        assert_eq!(detail["height"], json!(30));
        assert_eq!(detail["image"], json!(session.store.rel(&image)));
        assert_eq!(detail["vertebrae"]["L3"]["vertebra"], json!("L3"));
        assert!(detail["missing"]["L4"].get("vertebra").is_none());
        let mut empty = FrameAnnotation::new("", 0, 0);
        empty.width = 12;
        empty.height = 13;
        let detail = frame_detail(&empty, &session.store, &image);
        assert_eq!(detail["image"], json!(session.store.rel(&image)));
    }

    #[test]
    fn branches_read_write_and_transform_helper() {
        let (_dir, root, _image) = make_subject("S");
        let mut session = Session::new(&root).unwrap();
        session
            .save_branches(
                "low_dose",
                vec![Branch::new("flexion", "outbound", "f1", "f2")],
            )
            .unwrap();
        assert_eq!(session.series_branches("low_dose").len(), 1);
        let again = Session::new(&root).unwrap();
        assert_eq!(again.series_meta["low_dose"].branches[0].label(), "前屈去程");
        let m = Measurement::from_template(
            &test_template("L2", "x.jpg"),
            &Transform::new(100.0, 200.0, 1.5, 30.0),
        );
        assert!((m.angle_deg - 30.0).abs() < 1e-9);
        assert!((m.area_px2 - 100.0 * 2.25).abs() < 1e-9);
    }
}
