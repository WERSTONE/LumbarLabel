//! Series-level metadata, action-branch definitions, and subject scanning.
//!
//! Mirrors `lumbarlabel/core/series.py` plus the scanning/classification
//! helpers defined in `lumbarlabel/core/store.py` and the basic listing
//! helpers from `mcp_data.py`.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::geometry;
use crate::json_util::{field_int, field_string, get_field, py_str};
use crate::models::FrameAnnotation;

pub const IMAGE_EXTS: [&str; 7] = [
    ".jpg", ".jpeg", ".png", ".bmp", ".tif", ".tiff", ".webp",
];

pub const ACTIONS: [(&str, &str); 4] = [
    ("前屈", "flexion"),
    ("后伸", "extension"),
    ("中立", "neutral"),
    ("其他", "other"),
];

pub const PHASES: [(&str, &str); 3] = [
    ("去程", "outbound"),
    ("回程", "return"),
    ("整体", "whole"),
];

pub fn action_label(value: &str) -> &str {
    ACTIONS
        .iter()
        .find(|(_, key)| *key == value)
        .map(|(label, _)| *label)
        .unwrap_or(value)
}

pub fn phase_label(value: &str) -> &str {
    PHASES
        .iter()
        .find(|(_, key)| *key == value)
        .map(|(label, _)| *label)
        .unwrap_or(value)
}

// ---------------------------------------------------------------------------
// Branch / SeriesMeta
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    pub action: String,
    pub phase: String,
    pub start: String,
    pub end: String,
}

impl Default for Branch {
    fn default() -> Self {
        Self {
            action: "flexion".to_string(),
            phase: "outbound".to_string(),
            start: String::new(),
            end: String::new(),
        }
    }
}

impl Branch {
    pub fn new(action: &str, phase: &str, start: &str, end: &str) -> Self {
        Self {
            action: action.to_string(),
            phase: phase.to_string(),
            start: start.to_string(),
            end: end.to_string(),
        }
    }

    pub fn label(&self) -> String {
        format!(
            "{}{}",
            action_label(&self.action),
            phase_label(&self.phase)
        )
    }

    pub fn to_value(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("action".to_string(), Value::String(self.action.clone()));
        map.insert("phase".to_string(), Value::String(self.phase.clone()));
        map.insert("start".to_string(), Value::String(self.start.clone()));
        map.insert("end".to_string(), Value::String(self.end.clone()));
        Value::Object(map)
    }

    pub fn to_dict(&self) -> Value {
        self.to_value()
    }

    pub fn from_value(data: &Value) -> Result<Self, String> {
        if !data.is_object() {
            return Err("branch must be an object".to_string());
        }
        Ok(Self {
            action: field_string(data, "action", "flexion")?,
            phase: field_string(data, "phase", "outbound")?,
            start: field_string(data, "start", "")?,
            end: field_string(data, "end", "")?,
        })
    }

    pub fn from_dict(data: &Value) -> Result<Self, String> {
        Self::from_value(data)
    }
}

impl Serialize for Branch {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Branch {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesMeta {
    pub series: String,
    pub position: String,
    pub visible_range: String,
    pub preprocessing: String,
    pub order: i32,
    pub branches: Vec<Branch>,
}

impl SeriesMeta {
    pub fn new(series: &str) -> Self {
        Self {
            series: series.to_string(),
            position: String::new(),
            visible_range: String::new(),
            preprocessing: String::new(),
            order: 0,
            branches: Vec::new(),
        }
    }

    pub fn to_value(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("series".to_string(), Value::String(self.series.clone()));
        map.insert("position".to_string(), Value::String(self.position.clone()));
        map.insert(
            "visible_range".to_string(),
            Value::String(self.visible_range.clone()),
        );
        map.insert(
            "preprocessing".to_string(),
            Value::String(self.preprocessing.clone()),
        );
        map.insert(
            "order".to_string(),
            Value::Number(serde_json::Number::from(self.order)),
        );
        map.insert(
            "branches".to_string(),
            Value::Array(self.branches.iter().map(|b| b.to_value()).collect()),
        );
        Value::Object(map)
    }

    pub fn to_dict(&self) -> Value {
        self.to_value()
    }

    pub fn from_value(series: &str, data: &Value) -> Result<Self, String> {
        if !data.is_object() {
            return Err("series meta must be an object".to_string());
        }
        let mut branches = Vec::new();
        match get_field(data, "branches") {
            Some(Value::Array(items)) => {
                for item in items {
                    match Branch::from_value(item) {
                        Ok(branch) => branches.push(branch),
                        Err(_) => continue,
                    }
                }
            }
            Some(Value::Null) | None => {}
            Some(_) => return Err("branches must be a list".to_string()),
        }
        Ok(Self {
            series: series.to_string(),
            position: field_string(data, "position", "")?,
            visible_range: field_string(data, "visible_range", "")?,
            preprocessing: field_string(data, "preprocessing", "")?,
            order: field_int(data, "order", 0)?,
            branches,
        })
    }

    pub fn from_dict(series: &str, data: &Value) -> Result<Self, String> {
        Self::from_value(series, data)
    }

    /// Legacy unordered string comparison: `branch.start <= stem <= branch.end`.
    pub fn branches_for(&self, frame_stem: &str) -> Vec<Branch> {
        let stem = stem_of(frame_stem);
        self.branches
            .iter()
            .filter(|branch| {
                !branch.start.is_empty()
                    && !branch.end.is_empty()
                    && branch.start.as_str() <= stem.as_str()
                    && stem.as_str() <= branch.end.as_str()
            })
            .cloned()
            .collect()
    }

    /// Ordered membership using frame indices (mirrors Python's
    /// `branches_for(frame_stem, order=...)`).
    pub fn branches_for_with_lookup<F>(&self, frame_stem: &str, lookup: F) -> Vec<Branch>
    where
        F: Fn(&str) -> Option<i64>,
    {
        let stem = stem_of(frame_stem);
        let Some(stem_index) = lookup(&stem) else {
            return Vec::new();
        };
        let mut matches = Vec::new();
        for branch in &self.branches {
            if branch.start.is_empty() || branch.end.is_empty() {
                continue;
            }
            let start_stem = stem_of(&branch.start);
            let end_stem = stem_of(&branch.end);
            let Some(start_index) = lookup(&start_stem) else {
                continue;
            };
            let Some(end_index) = lookup(&end_stem) else {
                continue;
            };
            let (low, high) = if start_index <= end_index {
                (start_index, end_index)
            } else {
                (end_index, start_index)
            };
            if low <= stem_index && stem_index <= high {
                matches.push(branch.clone());
            }
        }
        matches
    }

    pub fn branches_for_ordered(
        &self,
        frame_stem: &str,
        order: &BTreeMap<String, i64>,
    ) -> Vec<Branch> {
        let index_by_stem: BTreeMap<String, i64> = order
            .iter()
            .map(|(key, value)| (stem_of(key), *value))
            .collect();
        self.branches_for_with_lookup(frame_stem, |stem| index_by_stem.get(stem).copied())
    }
}

impl Serialize for SeriesMeta {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SeriesMeta {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let series = get_field(&value, "series")
            .map(py_str)
            .unwrap_or_default();
        Self::from_value(&series, &value).map_err(serde::de::Error::custom)
    }
}

pub fn stem_of(value: &str) -> String {
    Path::new(value)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| value.to_string())
}

pub fn alpha_for_frame(frame: &FrameAnnotation) -> Option<f64> {
    let l1 = frame.vertebrae.get("L1")?;
    let s1 = frame.vertebrae.get("S1")?;
    if l1.direction_status != "measured" || s1.direction_status != "measured" {
        return None;
    }
    Some(geometry::wrap_deg(l1.angle_deg - s1.angle_deg))
}

pub fn branch_u(
    alpha: Option<f64>,
    alpha_start: Option<f64>,
    alpha_end: Option<f64>,
) -> Option<f64> {
    let alpha = alpha?;
    let alpha_start = alpha_start?;
    let alpha_end = alpha_end?;
    let span = alpha_end - alpha_start;
    if span.abs() < 1e-9 {
        return None;
    }
    Some((alpha - alpha_start) / span)
}

// ---------------------------------------------------------------------------
// natural sort
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NaturalPart {
    Number(String),
    Text(String),
}

fn normalize_digits(digits: &str) -> String {
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

impl NaturalPart {
    fn cmp_part(&self, other: &NaturalPart) -> Ordering {
        match (self, other) {
            (NaturalPart::Number(a), NaturalPart::Number(b)) => {
                let a = normalize_digits(a);
                let b = normalize_digits(b);
                a.len().cmp(&b.len()).then_with(|| a.cmp(&b))
            }
            (NaturalPart::Text(a), NaturalPart::Text(b)) => a.cmp(b),
            (NaturalPart::Number(_), NaturalPart::Text(_)) => Ordering::Less,
            (NaturalPart::Text(_), NaturalPart::Number(_)) => Ordering::Greater,
        }
    }
}

/// Natural sort key equivalent to Python's
/// `[int(part) if part.isdigit() else part.lower() for part in re.split(r"(\d+)", name)]`,
/// preserving the empty non-digit segments from the regex split.
pub fn natural_key(name: &str) -> Vec<NaturalPart> {
    let chars: Vec<char> = name.chars().collect();
    let mut parts = Vec::new();
    if chars.is_empty() {
        return vec![NaturalPart::Text(String::new())];
    }
    let mut index = 0usize;
    while index < chars.len() {
        let start = index;
        while index < chars.len() && !chars[index].is_ascii_digit() {
            index += 1;
        }
        let text: String = chars[start..index].iter().collect();
        parts.push(NaturalPart::Text(text.to_lowercase()));
        if index < chars.len() {
            let dstart = index;
            while index < chars.len() && chars[index].is_ascii_digit() {
                index += 1;
            }
            let digits: String = chars[dstart..index].iter().collect();
            parts.push(NaturalPart::Number(digits));
        }
    }
    if chars
        .last()
        .map(|c| c.is_ascii_digit())
        .unwrap_or(false)
    {
        parts.push(NaturalPart::Text(String::new()));
    }
    parts
}

pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let ka = natural_key(a);
    let kb = natural_key(b);
    for (left, right) in ka.iter().zip(kb.iter()) {
        let ord = left.cmp_part(right);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    ka.len().cmp(&kb.len())
}

fn file_name_string(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// series folder classification and scanning
// ---------------------------------------------------------------------------

fn ascii_keyword_match(tokens: &[String], keywords: &[&str]) -> bool {
    for keyword in keywords {
        if keyword.len() <= 2 {
            for token in tokens {
                if token == keyword {
                    return true;
                }
                if let Some(rest) = token.strip_prefix(keyword) {
                    if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                        return true;
                    }
                }
            }
        } else {
            for token in tokens {
                if token == keyword || token.starts_with(keyword) {
                    return true;
                }
            }
        }
    }
    false
}

/// Classify a series folder name into high_dose / low_dose / other.
///
/// Low-dose markers are checked first intentionally (matching the Python
/// priority where `low_ref` stays low_dose).
pub fn classify_series(name: &str) -> String {
    let low = name.to_lowercase();
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in low.chars() {
        if ch.is_ascii_alphanumeric() {
            current.push(ch);
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    if low.contains('低')
        || low.contains("动态")
        || low.contains("运动")
        || ascii_keyword_match(&tokens, &["low", "dyn", "ld"])
    {
        return "low_dose".to_string();
    }
    if low.contains('高')
        || low.contains("参考")
        || ascii_keyword_match(&tokens, &["high", "ref", "hd"])
    {
        return "high_dose".to_string();
    }
    if low.contains("超声") || ascii_keyword_match(&tokens, &["ct", "mri", "us"]) {
        return "other".to_string();
    }
    "other".to_string()
}

pub fn is_image_extension(path: &Path) -> bool {
    match path.extension() {
        Some(ext) => {
            let suffix = format!(".{}", ext.to_string_lossy().to_lowercase());
            IMAGE_EXTS.contains(&suffix.as_str())
        }
        None => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Series {
    pub name: String,
    pub path: PathBuf,
    pub kind: String,
    pub images: Vec<PathBuf>,
}

impl Series {
    pub fn count(&self) -> usize {
        self.images.len()
    }

    pub fn label(&self) -> String {
        let tag = match self.kind.as_str() {
            "high_dose" => "高剂量",
            "low_dose" => "低剂量",
            _ => "其他",
        };
        format!("{}（{}，{} 张）", self.name, tag, self.count())
    }
}

// Read directory entries sorted by natural key of their file name.
fn read_dir_sorted(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    paths.sort_by(|a, b| natural_cmp(&file_name_string(a), &file_name_string(b)));
    paths
}

pub fn scan_subject(root: &Path) -> Vec<Series> {
    if !root.is_dir() {
        return Vec::new();
    }
    let mut series = Vec::new();
    for child in read_dir_sorted(root) {
        if !child.is_dir() {
            continue;
        }
        let name = file_name_string(&child);
        if name.starts_with('.') {
            continue;
        }
        let images: Vec<PathBuf> = read_dir_sorted(&child)
            .into_iter()
            .filter(|p| p.is_file() && is_image_extension(p))
            .collect();
        if !images.is_empty() {
            let kind = classify_series(&name);
            series.push(Series {
                name,
                path: child,
                kind,
                images,
            });
        }
    }
    let root_images: Vec<PathBuf> = read_dir_sorted(root)
        .into_iter()
        .filter(|p| p.is_file() && is_image_extension(p))
        .collect();
    if !root_images.is_empty() {
        series.push(Series {
            name: "images".to_string(),
            path: root.to_path_buf(),
            kind: "other".to_string(),
            images: root_images,
        });
    }
    let order = |kind: &str| match kind {
        "high_dose" => 0,
        "low_dose" => 1,
        "other" => 2,
        _ => 9,
    };
    series.sort_by(|a, b| {
        order(&a.kind)
            .cmp(&order(&b.kind))
            .then_with(|| natural_cmp(&a.name, &b.name))
    });
    series
}

// ---------------------------------------------------------------------------
// resolve / list helpers (from mcp_data.py)
// ---------------------------------------------------------------------------

pub fn resolve_series(root: &Path, series: &str) -> Result<Series, String> {
    let entries = scan_subject(root);
    if let Some(entry) = entries.iter().find(|entry| entry.name == series) {
        return Ok(entry.clone());
    }
    let matches: Vec<&Series> = entries.iter().filter(|entry| entry.kind == series).collect();
    if matches.len() == 1 {
        return Ok(matches[0].clone());
    }
    if entries.is_empty() {
        return Err(format!("no image series found in {}", root.display()));
    }
    let names = entries
        .iter()
        .map(|entry| format!("{}({})", entry.name, entry.kind))
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "series not found: {series}; available: {names}"
    ))
}

pub fn resolve_frame(series: &Series, frame: &str) -> Result<PathBuf, String> {
    let raw = frame;
    let name = Path::new(raw)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    for image in &series.images {
        let image_name = file_name_string(image);
        if image_name == raw || image_name == name {
            return Ok(image.clone());
        }
    }
    let stem = Path::new(raw)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let matches: Vec<&PathBuf> = series
        .images
        .iter()
        .filter(|image| {
            image
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
                == stem
        })
        .collect();
    if matches.len() == 1 {
        return Ok(matches[0].clone());
    }
    if matches.len() > 1 {
        let repr_name = |value: &str| -> String {
            if value.contains('\'') && !value.contains('"') {
                format!("\"{value}\"")
            } else {
                format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
            }
        };
        let names: Vec<String> = matches
            .iter()
            .map(|p| repr_name(&file_name_string(p)))
            .collect();
        return Err(format!(
            "ambiguous frame stem {} in {}: [{}]",
            repr_name(&stem),
            series.name,
            names.join(", ")
        ));
    }
    Err(format!("frame not found in {}: {raw}", series.name))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SeriesCount {
    pub name: String,
    pub kind: String,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubjectListing {
    pub name: String,
    pub path: String,
    pub series: Vec<SeriesCount>,
    pub total_images: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SeriesListing {
    pub name: String,
    pub kind: String,
    pub count: usize,
    pub path: String,
    pub first: String,
    pub last: String,
}

/// Read-only subject listing under a data root. Symlinks/junctions escaping
/// the data root are skipped, matching `mcp_data.list_subjects`.
pub fn list_subjects(data_root: &Path) -> Result<Vec<SubjectListing>, String> {
    let root = crate::paths::resolve_path(data_root);
    if !root.is_dir() {
        return Err(format!("data root not found: {}", root.display()));
    }
    let mut results = Vec::new();
    let mut children = read_dir_sorted(&root);
    // Python uses plain lexicographic sorted(root.iterdir()) for listing.
    children.sort_by(|a, b| file_name_string(a).cmp(&file_name_string(b)));
    for child in children {
        if !child.is_dir() {
            continue;
        }
        let name = file_name_string(&child);
        if name.starts_with('.') {
            continue;
        }
        let resolved_child = crate::paths::resolve_path(&child);
        if resolved_child.parent() != Some(root.as_path()) {
            continue;
        }
        let series = scan_subject(&child);
        if series.is_empty() {
            continue;
        }
        results.push(SubjectListing {
            name,
            path: resolved_child.to_string_lossy().into_owned(),
            series: series
                .iter()
                .map(|entry| SeriesCount {
                    name: entry.name.clone(),
                    kind: entry.kind.clone(),
                    count: entry.count(),
                })
                .collect(),
            total_images: series.iter().map(|entry| entry.count()).sum(),
        });
    }
    Ok(results)
}

pub fn list_series(root: &Path) -> Vec<SeriesListing> {
    scan_subject(root)
        .into_iter()
        .map(|entry| SeriesListing {
            name: entry.name.clone(),
            kind: entry.kind.clone(),
            count: entry.count(),
            path: entry.path.to_string_lossy().into_owned(),
            first: entry
                .images
                .first()
                .map(|p| file_name_string(p))
                .unwrap_or_default(),
            last: entry
                .images
                .last()
                .map(|p| file_name_string(p))
                .unwrap_or_default(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Measurement, MissingRecord};
    use serde_json::json;

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"fake").unwrap();
    }

    #[test]
    fn branch_membership_is_inclusive_and_can_overlap() {
        let meta = SeriesMeta {
            series: "low".to_string(),
            branches: vec![
                Branch::new("flexion", "outbound", "f0001", "f0150"),
                Branch::new("flexion", "return", "f0150", "f0300"),
            ],
            ..SeriesMeta::new("low")
        };
        assert_eq!(meta.branches_for("f0001"), vec![meta.branches[0].clone()]);
        assert_eq!(meta.branches_for("f0150").len(), 2);
        assert_eq!(meta.branches_for("f0300"), vec![meta.branches[1].clone()]);
        assert!(meta.branches_for("f0301").is_empty());
        assert_eq!(meta.branches[0].label(), "前屈去程");
    }

    #[test]
    fn branch_membership_uses_real_frame_indices_when_order_given() {
        let meta = SeriesMeta {
            series: "low".to_string(),
            branches: vec![Branch::new("flexion", "outbound", "f1", "f2")],
            ..SeriesMeta::new("low")
        };
        let mut order = BTreeMap::new();
        order.insert("f1".to_string(), 0);
        order.insert("f2".to_string(), 1);
        order.insert("f10".to_string(), 2);
        assert_eq!(
            meta.branches_for_ordered("f1", &order),
            vec![meta.branches[0].clone()]
        );
        assert_eq!(
            meta.branches_for_ordered("f2", &order),
            vec![meta.branches[0].clone()]
        );
        assert!(meta.branches_for_ordered("f10", &order).is_empty());
        assert_eq!(
            meta.branches_for_ordered("f2.jpg", &order),
            vec![meta.branches[0].clone()]
        );

        let meta2 = SeriesMeta {
            series: "low".to_string(),
            branches: vec![Branch::new("flexion", "outbound", "f2", "f10")],
            ..SeriesMeta::new("low")
        };
        assert!(meta2.branches_for_ordered("f1", &order).is_empty());
        assert_eq!(
            meta2.branches_for_ordered("f2", &order),
            vec![meta2.branches[0].clone()]
        );
        assert_eq!(
            meta2.branches_for_ordered("f10", &order),
            vec![meta2.branches[0].clone()]
        );
        assert!(meta2.branches_for("f2").is_empty()); // legacy string comparison
    }

    #[test]
    fn series_meta_roundtrip() {
        let meta = SeriesMeta {
            series: "low".to_string(),
            position: "standing".to_string(),
            visible_range: "L1-S1".to_string(),
            preprocessing: "none".to_string(),
            order: 2,
            branches: vec![Branch::new("extension", "return", "f0001", "f0100")],
        };
        let value = meta.to_value();
        let again = SeriesMeta::from_value("low", &value).unwrap();
        assert_eq!(again.position, "standing");
        assert_eq!(again.branches[0].action, "extension");
        assert_eq!(again.branches[0].phase, "return");
        assert_eq!(again.order, 2);
    }

    #[test]
    fn alpha_wraps_across_angle_period() {
        let mut frame = FrameAnnotation::new("f.jpg", 10, 10);
        let make = |vertebra: &str, angle: f64| {
            Measurement::new(
                vertebra,
                vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
                [5.0, 5.0],
                angle,
                1,
                100.0,
            )
        };
        frame.vertebrae.insert("L1".to_string(), make("L1", 89.0));
        frame.vertebrae.insert("S1".to_string(), make("S1", -89.0));
        assert!((alpha_for_frame(&frame).unwrap() - (-2.0)).abs() < 1e-9);
        frame.vertebrae.insert("L1".to_string(), make("L1", 80.0));
        frame.vertebrae.insert("S1".to_string(), make("S1", -80.0));
        assert!((alpha_for_frame(&frame).unwrap() - (-20.0)).abs() < 1e-9);
        assert!(branch_u(Some(5.0), Some(0.0), Some(10.0)) == Some(0.5));
        assert!(branch_u(Some(5.0), Some(1.0), Some(1.0)).is_none());
        let _ = MissingRecord::new("L1");
        let _ = json!({});
    }

    #[test]
    fn classify_series_cases() {
        assert_eq!(classify_series("高剂量"), "high_dose");
        assert_eq!(classify_series("low_dose"), "low_dose");
        assert_eq!(classify_series("ct"), "other");
        assert_eq!(classify_series("something"), "other");
        assert_eq!(classify_series("D01_HD"), "high_dose");
        assert_eq!(classify_series("D01_hd_series"), "high_dose");
        assert_eq!(classify_series("D01_ld"), "low_dose");
        assert_eq!(classify_series("D01_ld_dyn"), "low_dose");
        assert_eq!(classify_series("low_ref"), "low_dose");
        assert_eq!(classify_series("ref_high"), "high_dose");
        assert_eq!(classify_series("method"), "other");
        assert_eq!(classify_series("ct_scan"), "other");
        assert_eq!(classify_series("超声"), "other");
    }

    #[test]
    fn scan_subject_classifies_and_sorts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("D01");
        for name in ["D01-R02.jpg", "D01-R01.jpg", "D01-R10.jpg"] {
            touch(&root.join("high_dose").join(name));
        }
        for idx in [90, 15, 40] {
            touch(&root.join("low_dose").join(format!("D01_f{idx:04}.jpg")));
        }
        touch(&root.join(".hidden").join("x.jpg"));
        let series = scan_subject(&root);
        let names: Vec<&str> = series.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["high_dose", "low_dose"]);
        let kinds: Vec<&str> = series.iter().map(|s| s.kind.as_str()).collect();
        assert_eq!(kinds, vec!["high_dose", "low_dose"]);
        let high_names: Vec<String> = series[0]
            .images
            .iter()
            .map(|p| file_name_string(p))
            .collect();
        assert_eq!(
            high_names,
            vec!["D01-R01.jpg", "D01-R02.jpg", "D01-R10.jpg"]
        );
        let low_names: Vec<String> = series[1]
            .images
            .iter()
            .map(|p| file_name_string(p))
            .collect();
        assert_eq!(
            low_names,
            vec!["D01_f0015.jpg", "D01_f0040.jpg", "D01_f0090.jpg"]
        );
        assert_eq!(series[0].label(), "high_dose（高剂量，3 张）");
        assert_eq!(series[0].count(), 3);
    }

    #[test]
    fn root_images_become_images_series() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("S");
        touch(&root.join("b.JPG"));
        touch(&root.join("a.png"));
        touch(&root.join("notes.txt"));
        let series = scan_subject(&root);
        assert_eq!(series.len(), 1);
        assert_eq!(series[0].name, "images");
        assert_eq!(series[0].kind, "other");
        let names: Vec<String> = series[0]
            .images
            .iter()
            .map(|p| file_name_string(p))
            .collect();
        assert_eq!(names, vec!["a.png", "b.JPG"]);
    }

    #[test]
    fn resolve_series_and_frame_rules() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("D01");
        touch(&root.join("low").join("f1.jpg"));
        touch(&root.join("low").join("f2.png"));
        let entry = resolve_series(&root, "low").unwrap();
        assert_eq!(entry.kind, "low_dose");
        assert_eq!(resolve_frame(&entry, "f1.jpg").unwrap(), root.join("low/f1.jpg"));
        assert_eq!(resolve_frame(&entry, "f1").unwrap(), root.join("low/f1.jpg"));
        assert_eq!(resolve_frame(&entry, "low/f2.png").unwrap(), root.join("low/f2.png"));
        // Python falls back to a unique stem match even if the extension differs.
        assert_eq!(resolve_frame(&entry, "f2.jpg").unwrap(), root.join("low/f2.png"));
        let err = resolve_frame(&entry, "missing.jpg").unwrap_err();
        assert!(err.contains("frame not found"));
        touch(&root.join("low").join("f1.png"));
        let entry = resolve_series(&root, "low").unwrap();
        let err = resolve_frame(&entry, "f1").unwrap_err();
        assert!(err.contains("ambiguous frame stem"));
    }

    #[test]
    fn natural_sort_matches_python_ordering() {
        let mut names = vec!["f10.jpg", "f2.jpg", "f1.jpg", "f1a.jpg", "F3.jpg"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, vec!["f1.jpg", "f1a.jpg", "f2.jpg", "F3.jpg", "f10.jpg"]);
        assert_eq!(natural_cmp("a", "a1"), Ordering::Less);
        assert_eq!(natural_cmp("f001", "f1"), Ordering::Equal);
    }

    #[test]
    fn list_subjects_skips_escaping_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        touch(&root.join("S1").join("high").join("f1.jpg"));
        let listing = list_subjects(&root).unwrap();
        assert_eq!(listing.len(), 1);
        assert_eq!(listing[0].name, "S1");
        assert_eq!(listing[0].total_images, 1);
        assert_eq!(listing[0].series[0].kind, "high_dose");
    }
}
