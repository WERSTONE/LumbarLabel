//! Neighbor-frame similarity tracking proposals (read-only).
//!
//! Faithful Rust port of `lumbarlabel/core/mcp_tracking.py`.  Uses the local
//! `tracking::track_similarity` implementation and `imaging::load_tracking_image`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ndarray::Array2;
use serde_json::{Map, Value};

use crate::geometry;
use crate::imaging::load_tracking_image;
use crate::json_util::{json_f64, json_i64, round4, round6, round_n};
use crate::mcp_data::{pick_template, resolve_frame, resolve_series, resolve_subject};
use crate::models::{FrameAnnotation, Measurement, Template, Transform, VERTEBRAE};
use crate::session::Session;
use crate::store::SubjectStore;
use crate::tracking::track_similarity;

fn object_with(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn load_annotation(
    store: &SubjectStore,
    cache: &mut HashMap<usize, FrameAnnotation>,
    images: &[PathBuf],
    index: usize,
) -> FrameAnnotation {
    if let Some(cached) = cache.get(&index) {
        return cached.clone();
    }
    let frame = store.load_frame(&images[index], 0, 0);
    cache.insert(index, frame.clone());
    frame
}

fn load_image(
    cache: &mut HashMap<PathBuf, Rc<Array2<f32>>>,
    path: &Path,
) -> Result<Rc<Array2<f32>>, String> {
    if let Some(cached) = cache.get(path) {
        return Ok(cached.clone());
    }
    let image = Rc::new(load_tracking_image(path, true)?);
    cache.insert(path.to_path_buf(), image.clone());
    Ok(image)
}

type BBox = (f64, f64, f64, f64);

fn bbox_from_points(points: &[[f64; 2]]) -> Option<BBox> {
    if points.is_empty() {
        return None;
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in points {
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    Some((min_x, min_y, max_x, max_y))
}

fn measurement_bbox(measurement: &Measurement) -> Option<BBox> {
    if let Some(bbox) = bbox_from_points(&measurement.contour) {
        return Some(bbox);
    }
    if measurement.area_px2 > 0.0 {
        let half = measurement.area_px2.sqrt() / 2.0;
        let [cx, cy] = measurement.centroid;
        return Some((cx - half, cy - half, cx + half, cy + half));
    }
    None
}

fn bbox_overlap_ratio(a: BBox, b: BBox) -> f64 {
    let ix = 0.0f64.max(a.2.min(b.2) - a.0.max(b.0));
    let iy = 0.0f64.max(a.3.min(b.3) - a.1.max(b.1));
    let inter = ix * iy;
    if inter <= 0.0 {
        return 0.0;
    }
    let area_a = 1.0f64.max((a.2 - a.0) * (a.3 - a.1));
    let area_b = 1.0f64.max((b.2 - b.0) * (b.3 - b.1));
    inter / area_a.min(area_b)
}

/// Track template placements from the nearest annotated anchor frame.
///
/// Each requested vertebra is resolved independently: prefer the nearest
/// confirmed annotation anchor within `max_lookback` frames; if none exists
/// fall back to a draft anchor and mark `anchor_is_draft`.  Returns candidate
/// transforms plus per-anchor confidence statistics (does not write).
pub fn track_from_previous(
    subject: &str,
    series: &str,
    frame: &str,
    vertebrae: Option<&[String]>,
    data_root: Option<&Path>,
    max_lookback: i64,
    repeat: Option<&str>,
) -> Result<Value, String> {
    if let Some(raw) = repeat {
        if !raw.trim().is_empty() {
            return Err("track_from_previous is not available in blind/repeat scope".to_string());
        }
    }
    if max_lookback < 1 {
        return Err("max_lookback must be >= 1".to_string());
    }
    let root = resolve_subject(subject, data_root).map_err(|err| err.to_string())?;
    let entry = resolve_series(&root, series)?;
    let image_path = resolve_frame(&entry, frame)?;
    let index = entry
        .images
        .iter()
        .position(|candidate| candidate == &image_path)
        .ok_or_else(|| format!("frame not found in {}", entry.name))?;

    // Python: list(dict.fromkeys(vertebrae)) if vertebrae else list(VERTEBRAE)
    let targets: Vec<String> = match vertebrae {
        Some(list) if !list.is_empty() => {
            let mut seen = BTreeSet::new();
            let mut out = Vec::new();
            for item in list {
                if seen.insert(item.clone()) {
                    out.push(item.clone());
                }
            }
            out
        }
        _ => VERTEBRAE.iter().map(|v| (*v).to_string()).collect(),
    };
    for level in &targets {
        if !VERTEBRAE.contains(&level.as_str()) {
            return Err(format!("unknown vertebra: {level}"));
        }
    }

    let session = Session::new(&root).map_err(|err| err.to_string())?;
    let store = &session.store;
    let mut annotation_cache: HashMap<usize, FrameAnnotation> = HashMap::new();

    struct Anchor {
        index: usize,
        measurement: Measurement,
        template: Template,
        direction: i32,
    }

    let mut anchors: Vec<(String, Anchor)> = Vec::new();
    let mut untracked: Vec<Value> = Vec::new();

    for level in &targets {
        let mut confirmed: Option<Anchor> = None;
        let mut nearest_draft: Option<Anchor> = None;
        'outer: for distance in 1..=max_lookback {
            for direction in [-1i64, 1i64] {
                let j = index as i64 + direction * distance;
                if j < 0 || j >= entry.images.len() as i64 {
                    continue;
                }
                let j_index = j as usize;
                let frame_annotation =
                    load_annotation(store, &mut annotation_cache, &entry.images, j_index);
                let Some(measurement) = frame_annotation.vertebrae.get(level) else {
                    continue;
                };
                if measurement.transform.is_none() {
                    continue;
                }
                let source = if measurement.template_source.is_empty() {
                    None
                } else {
                    Some(measurement.template_source.as_str())
                };
                let template = match pick_template(
                    &session,
                    level,
                    Some(measurement.template_version),
                    source,
                ) {
                    Ok(template) => template,
                    Err(_) => continue,
                };
                let candidate = Anchor {
                    index: j_index,
                    measurement: measurement.clone(),
                    template,
                    direction: direction as i32,
                };
                if measurement.review_state == "confirmed" {
                    confirmed = Some(candidate);
                    break 'outer;
                }
                if nearest_draft.is_none() {
                    nearest_draft = Some(candidate);
                }
            }
        }
        match confirmed.or(nearest_draft) {
            Some(anchor) => anchors.push((level.clone(), anchor)),
            None => untracked.push(object_with(vec![
                ("vertebra", Value::String(level.clone())),
                (
                    "reason",
                    Value::String(format!(
                        "no usable annotated anchor within {max_lookback} frames"
                    )),
                ),
            ])),
        }
    }

    let mut image_cache: HashMap<PathBuf, Rc<Array2<f32>>> = HashMap::new();
    let mut candidates: Vec<Value> = Vec::new();
    let low_threshold = 0.30;

    for (level, anchor) in anchors {
        let Anchor {
            index: anchor_index,
            measurement: anchor_measurement,
            template,
            direction: _direction,
        } = anchor;
        let mut transform = anchor_measurement
            .transform
            .clone()
            .unwrap_or_else(Transform::default);
        let anchor_lam = transform.lam;
        let direction_step: i64 = if anchor_index < index { 1 } else { -1 };
        let mut current_image = load_image(&mut image_cache, &entry.images[anchor_index])?;
        let mut confidences: Vec<f64> = vec![1.0];
        let mut anomaly: Option<String> = None;
        let mut max_step_px = 0.0f64;
        let mut max_step_scale = 0.0f64;
        let mut max_step_rot = 0.0f64;
        let template_linear = template.linear_size_px;
        let mut current_index = anchor_index as i64 + direction_step;
        let end_index = index as i64 + direction_step;
        while current_index != end_index {
            let ci = current_index as usize;
            let next_image = load_image(&mut image_cache, &entry.images[ci])?;
            let (next_transform, confidence) = track_similarity(
                current_image.as_ref(),
                next_image.as_ref(),
                template.contour_array(),
                template.centroid_array(),
                transform.clone(),
            )?;
            let step_px = ((next_transform.cx - transform.cx).powi(2)
                + (next_transform.cy - transform.cy).powi(2))
            .sqrt();
            let step_scale =
                ((next_transform.lam / transform.lam.max(1e-9)) - 1.0).abs() * 100.0;
            let step_rot = (((next_transform.phi_deg - transform.phi_deg + 180.0)
                .rem_euclid(360.0))
                - 180.0)
                .abs();
            max_step_px = max_step_px.max(step_px);
            max_step_scale = max_step_scale.max(step_scale);
            max_step_rot = max_step_rot.max(step_rot);
            let body_span = template_linear * transform.lam.max(1e-9);
            let center_limit = 16.0f64.max(0.22 * body_span);
            if step_px > center_limit
                || step_scale > 12.0
                || step_rot > 10.0
                || (next_transform.lam / anchor_lam - 1.0).abs() > 0.20
            {
                anomaly = Some(format!(
                    "tracking anomaly at {}: step={:.1}px scale_step={:.1}% rot_step={:.1}deg lam_ratio={:.2}",
                    file_name_of(&entry.images[ci]),
                    step_px,
                    step_scale,
                    step_rot,
                    next_transform.lam / anchor_lam
                ));
                break;
            }
            transform = next_transform;
            confidences.push(confidence);
            current_image = next_image;
            current_index += direction_step;
        }
        if let Some(reason) = anomaly {
            untracked.push(object_with(vec![
                ("vertebra", Value::String(level)),
                ("reason", Value::String(reason)),
                (
                    "anchor_frame",
                    Value::String(file_name_of(&entry.images[anchor_index])),
                ),
            ]));
            continue;
        }
        let final_confidence = if confidences.len() > 1 {
            *confidences.last().unwrap_or(&1.0)
        } else {
            1.0
        };
        let min_confidence = confidences
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min);
        let mean_confidence =
            confidences.iter().sum::<f64>() / confidences.len().max(1) as f64;
        let lam_drift = (transform.lam / anchor_lam - 1.0).abs();
        let anchor_is_draft = anchor_measurement.review_state != "confirmed";
        let low_confidence = min_confidence < low_threshold
            || lam_drift > 0.15
            || max_step_px > 12.0
            || max_step_scale > 10.0
            || max_step_rot > 8.0;
        let chain_broken = min_confidence < 0.15
            || lam_drift > 0.20
            || max_step_scale > 12.0
            || max_step_rot > 10.0;
        let trusted = !low_confidence && !anchor_is_draft;
        let anchor_direction = if anchor_index < index {
            "previous"
        } else {
            "next"
        };
        candidates.push(object_with(vec![
            ("vertebra", Value::String(level)),
            ("cx", json_f64(round4(transform.cx))),
            ("cy", json_f64(round4(transform.cy))),
            ("lam", json_f64(round6(transform.lam))),
            ("phi_deg", json_f64(round4(transform.phi_deg))),
            (
                "sign",
                json_i64(anchor_measurement.sign as i64),
            ),
            (
                "template_version",
                json_i64(template.version as i64),
            ),
            (
                "template_source",
                Value::String(template.source_image.clone()),
            ),
            ("confidence", json_f64(round4(final_confidence))),
            ("min_confidence", json_f64(round4(min_confidence))),
            (
                "mean_confidence",
                json_f64(round4(mean_confidence)),
            ),
            ("low_confidence", Value::Bool(low_confidence)),
            ("chain_broken", Value::Bool(chain_broken)),
            ("trusted", Value::Bool(trusted)),
            (
                "anchor_frame",
                Value::String(file_name_of(&entry.images[anchor_index])),
            ),
            (
                "anchor_direction",
                Value::String(anchor_direction.to_string()),
            ),
            (
                "anchor_review_state",
                Value::String(anchor_measurement.review_state.clone()),
            ),
            (
                "anchor_source",
                Value::String(anchor_measurement.source.clone()),
            ),
            ("anchor_is_draft", Value::Bool(anchor_is_draft)),
            (
                "frames_tracked",
                json_i64((index as i64 - anchor_index as i64).abs()),
            ),
            ("max_step_px", json_f64(round_n(max_step_px, 3))),
            (
                "max_step_scale_pct",
                json_f64(round_n(max_step_scale, 3)),
            ),
            (
                "max_step_rot_deg",
                json_f64(round_n(max_step_rot, 3)),
            ),
            ("lam_drift_ratio", json_f64(round4(lam_drift))),
        ]));
    }

    // Joint geometric sanity check: overlapping/duplicate boxes indicate drift.
    let mut warnings: Vec<String> = Vec::new();
    let mut boxes: BTreeMap<String, (f64, f64, f64, f64)> = BTreeMap::new();
    for item in &candidates {
        let level = item["vertebra"].as_str().unwrap_or("").to_string();
        let version = item["template_version"].as_i64().map(|v| v as i32);
        let source = item["template_source"].as_str();
        let template = pick_template(&session, &level, version, source)?;
        let cx = item["cx"].as_f64().unwrap_or(0.0);
        let cy = item["cy"].as_f64().unwrap_or(0.0);
        let lam = item["lam"].as_f64().unwrap_or(1.0);
        let phi = item["phi_deg"].as_f64().unwrap_or(0.0);
        let contour = geometry::similarity_apply(
            template.contour_array(),
            template.centroid_array(),
            [cx, cy],
            lam,
            phi,
        );
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for p in &contour {
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
        boxes.insert(level, (min_x, min_y, max_x, max_y));
    }
    let levels: Vec<&str> = VERTEBRAE
        .iter()
        .copied()
        .filter(|level| boxes.contains_key(*level))
        .collect();
    for i in 0..levels.len() {
        for j in (i + 1)..levels.len() {
            let first = levels[i];
            let second = levels[j];
            let a = boxes[first];
            let b = boxes[second];
            let ix = 0.0f64.max(a.2.min(b.2) - a.0.max(b.0));
            let iy = 0.0f64.max(a.3.min(b.3) - a.1.max(b.1));
            let inter = ix * iy;
            if inter <= 0.0 {
                continue;
            }
            let area_a = 1.0f64.max((a.2 - a.0) * (a.3 - a.1));
            let area_b = 1.0f64.max((b.2 - b.0) * (b.3 - b.1));
            let ratio = inter / area_a.min(area_b);
            if ratio > 0.35 {
                warnings.push(format!(
                    "{first}/{second} bounding boxes overlap {ratio:.2}"
                ));
                for level in [first, second] {
                    for item in candidates.iter_mut() {
                        if item["vertebra"].as_str() == Some(level) {
                            if let Some(map) = item.as_object_mut() {
                                map.insert("low_confidence".to_string(), Value::Bool(true));
                                map.insert("trusted".to_string(), Value::Bool(false));
                                map.insert("geometry_warning".to_string(), Value::Bool(true));
                            }
                        }
                    }
                }
            }
        }
    }

    // Cross-check proposals against measurements already present on the
    // current frame. A candidate that substantially overlaps a different
    // vertebra's measurement (e.g. wrong level tracked from a neighbor frame)
    // must never remain trusted.
    let current_annotation = load_annotation(store, &mut annotation_cache, &entry.images, index);
    let overlap_threshold = 0.35;
    for item in candidates.iter_mut() {
        let level = item["vertebra"].as_str().unwrap_or("").to_string();
        let Some(candidate_box) = boxes.get(&level).copied() else {
            continue;
        };
        let mut conflict: Option<(String, f64, String)> = None;
        for (other_level, measurement) in &current_annotation.vertebrae {
            if other_level == &level {
                continue;
            }
            let Some(other_box) = measurement_bbox(measurement) else {
                continue;
            };
            let ratio = bbox_overlap_ratio(candidate_box, other_box);
            if ratio > overlap_threshold {
                let replace = conflict
                    .as_ref()
                    .map_or(true, |(_, best_ratio, _)| ratio > *best_ratio);
                if replace {
                    conflict = Some((
                        other_level.clone(),
                        ratio,
                        measurement.review_state.clone(),
                    ));
                }
            }
        }
        let same_level_existing = current_annotation.vertebrae.contains_key(&level);
        let mut candidate_messages: Vec<String> = Vec::new();
        if let Some((other_level, ratio, state)) = conflict {
            let phrase = match state.as_str() {
                "confirmed" => format!("已确认 {other_level} 重叠"),
                "draft" => format!("已有 {other_level} 草稿重叠"),
                _ => format!("已有 {other_level} 测量重叠"),
            };
            let message = format!(
                "{level} 候选与当前帧{phrase}（bbox 重叠度 {:.2}），已标记为低置信度，请勿直接保存",
                ratio
            );
            let old_confidence = item
                .get("confidence")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            if let Some(map) = item.as_object_mut() {
                map.insert("trusted".to_string(), Value::Bool(false));
                map.insert("low_confidence".to_string(), Value::Bool(true));
                map.insert(
                    "conflict".to_string(),
                    Value::String("existing_measurement_overlap".to_string()),
                );
                map.insert(
                    "conflict_vertebra".to_string(),
                    Value::String(other_level),
                );
                map.insert(
                    "confidence".to_string(),
                    json_f64(round4(old_confidence.min(0.25))),
                );
            }
            candidate_messages.push(message.clone());
            warnings.push(message);
        }
        if same_level_existing {
            if let Some(map) = item.as_object_mut() {
                map.insert("trusted".to_string(), Value::Bool(false));
                map.insert("low_confidence".to_string(), Value::Bool(true));
                map.insert("existing_record".to_string(), Value::Bool(true));
            }
            let message = format!(
                "当前帧已存在 {level} 记录，{level} 候选不再标记为可信，请勿直接覆盖已有记录"
            );
            candidate_messages.push(message.clone());
            warnings.push(message);
        }
        if !candidate_messages.is_empty() {
            if let Some(map) = item.as_object_mut() {
                let mut existing_warnings = map
                    .get("warnings")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for message in candidate_messages {
                    existing_warnings.push(Value::String(message));
                }
                map.insert("warnings".to_string(), Value::Array(existing_warnings));
            }
        }
    }

    let anchor_frames: BTreeSet<String> = candidates
        .iter()
        .filter_map(|item| item["anchor_frame"].as_str().map(str::to_string))
        .collect();
    let single_anchor: Option<&String> = if anchor_frames.len() == 1 {
        anchor_frames.iter().next()
    } else {
        None
    };
    let all_previous = !candidates.is_empty()
        && candidates
            .iter()
            .all(|item| item["anchor_direction"].as_str() == Some("previous"));
    let max_frames = candidates
        .iter()
        .filter_map(|item| item["frames_tracked"].as_i64())
        .max()
        .unwrap_or(0);
    let found = !candidates.is_empty();
    let message = if found {
        "candidates are proposals only; check trusted/low_confidence/untracked and render before save_drafts"
            .to_string()
    } else {
        format!(
            "no trackable vertebrae (check anchors/untracked within {max_lookback} frames)"
        )
    };
    Ok(object_with(vec![
        ("found", Value::Bool(found)),
        ("subject", Value::String(file_name_of(&root))),
        ("series", Value::String(entry.name.clone())),
        ("frame", Value::String(file_name_of(&image_path))),
        (
            "anchor_frame",
            match single_anchor {
                Some(name) => Value::String(name.clone()),
                None => Value::Null,
            },
        ),
        (
            "previous_frame",
            if all_previous {
                match single_anchor {
                    Some(name) => Value::String(name.clone()),
                    None => Value::Null,
                }
            } else {
                Value::Null
            },
        ),
        ("frames_tracked", json_i64(max_frames)),
        ("candidates", Value::Array(candidates)),
        ("untracked", Value::Array(untracked)),
        ("warnings", Value::Array(warnings.into_iter().map(Value::String).collect())),
        ("message", Value::String(message)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::MissingRecord;
    use crate::series::scan_subject;
    use crate::store::normalize_repeat_id;

    fn write_pattern(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let width = 160u32;
        let height = 120u32;
        let mut img = image::GrayImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let value = 110.0
                    + 45.0 * ((x as f64) / 7.0).sin() * ((y as f64) / 5.0).cos();
                img.put_pixel(x, y, image::Luma([value as u8]));
            }
        }
        img.save(path).unwrap();
    }

    fn make_subject(frames: usize) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("S01");
        write_pattern(&root.join("高剂量X线").join("R01.jpg"));
        for index in 1..=frames {
            write_pattern(&root.join("低剂量X线序列").join(format!("f{index:04}.jpg")));
        }
        (dir, root)
    }

    fn save_template(root: &Path, vertebra: &str) -> Template {
        let mut session = Session::new(root).unwrap();
        let mut template = Template::build(
            vertebra,
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            "高剂量X线/R01.jpg",
            -1,
            2.0,
        )
        .unwrap();
        session.save_template(&mut template).unwrap();
        template
    }

    fn low_images(root: &Path) -> Vec<PathBuf> {
        scan_subject(root)
            .into_iter()
            .find(|s| s.kind == "low_dose")
            .unwrap()
            .images
    }

    #[test]
    fn track_prefers_nearest_confirmed_and_falls_back_to_draft() {
        let (dir, root) = make_subject(4);
        let l3_template = save_template(&root, "L3");
        let l1_template = save_template(&root, "L1");
        let images = low_images(&root);
        let mut session = Session::new(&root).unwrap();
        // f0001: draft L3 anchor
        session.open_image(&images[0], 160, 120);
        let mut draft = Measurement::from_template(
            &l3_template,
            &Transform::new(80.0, 60.0, 0.5, 0.0),
        );
        draft.source = "llm".to_string();
        draft.review_state = "draft".to_string();
        session.add_measurement(draft).unwrap();
        // f0002: confirmed L1 anchor
        session.open_image(&images[1], 160, 120);
        let mut confirmed = Measurement::from_template(
            &l1_template,
            &Transform::new(50.0, 50.0, 0.5, 0.0),
        );
        confirmed.review_state = "confirmed".to_string();
        session.add_measurement(confirmed).unwrap();

        let result = track_from_previous(
            &root.to_string_lossy(),
            "low_dose",
            &images[2].file_name().unwrap().to_string_lossy(),
            None,
            Some(dir.path()),
            3,
            None,
        )
        .unwrap();
        assert_eq!(result["found"], serde_json::json!(true));
        let candidates = result["candidates"].as_array().unwrap();
        let by_vertebra: BTreeMap<&str, &Value> = candidates
            .iter()
            .map(|item| (item["vertebra"].as_str().unwrap(), item))
            .collect();
        assert!(by_vertebra.contains_key("L3"));
        assert!(by_vertebra.contains_key("L1"));
        assert_eq!(by_vertebra["L3"]["anchor_frame"], serde_json::json!("f0001.jpg"));
        assert_eq!(by_vertebra["L3"]["anchor_direction"], serde_json::json!("previous"));
        assert_eq!(by_vertebra["L3"]["anchor_is_draft"], serde_json::json!(true));
        assert_eq!(by_vertebra["L3"]["trusted"], serde_json::json!(false));
        assert_eq!(by_vertebra["L1"]["anchor_frame"], serde_json::json!("f0002.jpg"));
        assert_eq!(by_vertebra["L1"]["anchor_is_draft"], serde_json::json!(false));
        assert_eq!(by_vertebra["L1"]["trusted"], serde_json::json!(true));
        let untracked: BTreeSet<&str> = result["untracked"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["vertebra"].as_str().unwrap())
            .collect();
        for level in ["L2", "L4", "L5", "S1"] {
            assert!(untracked.contains(level), "missing untracked {level}");
        }
        assert_eq!(result["anchor_frame"], Value::Null);
        assert_eq!(result["previous_frame"], Value::Null);
        assert!(result["frames_tracked"].as_i64().unwrap() >= 1);
        assert!(result["warnings"].is_array());
        assert!(result["message"].as_str().unwrap().contains("proposals only"));
        for key in [
            "confidence",
            "min_confidence",
            "mean_confidence",
            "chain_broken",
            "anchor_review_state",
            "anchor_source",
            "max_step_px",
            "max_step_scale_pct",
            "max_step_rot_deg",
            "lam_drift_ratio",
        ] {
            assert!(by_vertebra["L1"].get(key).is_some(), "missing key {key}");
        }
        // Each vertebra is resolved independently from its own anchor frame.
        let l3 = by_vertebra["L3"];
        assert_eq!(l3["sign"], serde_json::json!(-1));
        assert_eq!(l3["template_version"], serde_json::json!(1));
    }

    #[test]
    fn track_can_use_next_frame_anchor_direction() {
        let (dir, root) = make_subject(3);
        let l3_template = save_template(&root, "L3");
        let images = low_images(&root);
        let mut session = Session::new(&root).unwrap();
        session.open_image(&images[1], 160, 120);
        let mut anchor = Measurement::from_template(
            &l3_template,
            &Transform::new(80.0, 60.0, 0.5, 0.0),
        );
        anchor.review_state = "confirmed".to_string();
        session.add_measurement(anchor).unwrap();
        let result = track_from_previous(
            &root.to_string_lossy(),
            "low_dose",
            &images[0].file_name().unwrap().to_string_lossy(),
            Some(&["L3".to_string()]),
            Some(dir.path()),
            2,
            None,
        )
        .unwrap();
        assert_eq!(result["found"], serde_json::json!(true));
        assert_eq!(result["anchor_frame"], serde_json::json!("f0002.jpg"));
        assert_eq!(result["previous_frame"], Value::Null);
        assert_eq!(result["candidates"][0]["anchor_direction"], serde_json::json!("next"));
        assert_eq!(result["candidates"][0]["anchor_is_draft"], serde_json::json!(false));
    }

    #[test]
    fn track_respects_max_lookback_and_rejects_repeat_and_invalid_args() {
        let (dir, root) = make_subject(4);
        let l3_template = save_template(&root, "L3");
        let images = low_images(&root);
        let mut session = Session::new(&root).unwrap();
        session.open_image(&images[0], 160, 120);
        let mut anchor = Measurement::from_template(
            &l3_template,
            &Transform::new(80.0, 60.0, 0.5, 0.0),
        );
        anchor.review_state = "confirmed".to_string();
        session.add_measurement(anchor).unwrap();

        let found = track_from_previous(
            &root.to_string_lossy(),
            "low_dose",
            &images[2].file_name().unwrap().to_string_lossy(),
            Some(&["L3".to_string()]),
            Some(dir.path()),
            3,
            None,
        )
        .unwrap();
        assert_eq!(found["found"], serde_json::json!(true));
        assert_eq!(found["candidates"][0]["anchor_direction"], serde_json::json!("previous"));
        let too_far = track_from_previous(
            &root.to_string_lossy(),
            "low_dose",
            &images[3].file_name().unwrap().to_string_lossy(),
            Some(&["L3".to_string()]),
            Some(dir.path()),
            1,
            None,
        )
        .unwrap();
        assert_eq!(too_far["found"], serde_json::json!(false));
        assert_eq!(
            too_far["untracked"][0]["reason"],
            serde_json::json!("no usable annotated anchor within 1 frames")
        );

        let repeat_err = track_from_previous(
            &root.to_string_lossy(),
            "low_dose",
            "f0001",
            None,
            Some(dir.path()),
            5,
            Some("R2"),
        )
        .unwrap_err();
        assert!(repeat_err.contains("not available in blind/repeat scope"));
        let lookback_err = track_from_previous(
            &root.to_string_lossy(),
            "low_dose",
            "f0001",
            None,
            Some(dir.path()),
            0,
            None,
        )
        .unwrap_err();
        assert_eq!(lookback_err, "max_lookback must be >= 1");
        let vert_err = track_from_previous(
            &root.to_string_lossy(),
            "low_dose",
            "f0001",
            Some(&["XX".to_string()]),
            Some(dir.path()),
            3,
            None,
        )
        .unwrap_err();
        assert_eq!(vert_err, "unknown vertebra: XX");
    }

    #[test]
    fn track_untracks_when_anchor_missing_missing_records_do_not_anchor() {
        let (dir, root) = make_subject(3);
        let images = low_images(&root);
        let mut session = Session::new(&root).unwrap();
        session.open_image(&images[0], 160, 120);
        let mut record = MissingRecord::new("L3");
        record.review_state = "confirmed".to_string();
        session.mark_missing(record).unwrap();
        let result = track_from_previous(
            &root.to_string_lossy(),
            "low_dose",
            &images[1].file_name().unwrap().to_string_lossy(),
            Some(&["L3".to_string()]),
            Some(dir.path()),
            5,
            None,
        )
        .unwrap();
        assert_eq!(result["found"], serde_json::json!(false));
        assert_eq!(
            result["untracked"][0]["vertebra"],
            serde_json::json!("L3")
        );
        let _ = normalize_repeat_id(None).unwrap();
    }

    #[test]
    fn track_flags_candidate_overlapping_existing_measurement_on_current_frame() {
        let (dir, root) = make_subject(3);
        let l3_template = save_template(&root, "L3");
        let l1_template = save_template(&root, "L1");
        let images = low_images(&root);
        let mut session = Session::new(&root).unwrap();
        // f0002: confirmed L3 anchor
        session.open_image(&images[1], 160, 120);
        let mut anchor = Measurement::from_template(
            &l3_template,
            &Transform::new(80.0, 60.0, 0.5, 0.0),
        );
        anchor.review_state = "confirmed".to_string();
        anchor.source = "human".to_string();
        session.add_measurement(anchor).unwrap();
        // f0003 (current frame): confirmed L1 sitting where tracked L3 lands.
        session.open_image(&images[2], 160, 120);
        let mut existing = Measurement::from_template(
            &l1_template,
            &Transform::new(81.0, 61.0, 0.5, 0.0),
        );
        existing.vertebra = "L1".to_string();
        existing.review_state = "confirmed".to_string();
        existing.source = "human".to_string();
        session.add_measurement(existing).unwrap();

        let result = track_from_previous(
            &root.to_string_lossy(),
            "low_dose",
            &images[2].file_name().unwrap().to_string_lossy(),
            Some(&["L3".to_string()]),
            Some(dir.path()),
            2,
            None,
        )
        .unwrap();
        let candidates = result["candidates"].as_array().unwrap();
        let l3 = candidates
            .iter()
            .find(|item| item["vertebra"] == serde_json::json!("L3"))
            .expect("L3 candidate");
        assert_eq!(l3["trusted"], serde_json::json!(false));
        assert_eq!(l3["low_confidence"], serde_json::json!(true));
        assert_eq!(
            l3["conflict"],
            serde_json::json!("existing_measurement_overlap")
        );
        assert_eq!(l3["conflict_vertebra"], serde_json::json!("L1"));
        assert!(l3["confidence"].as_f64().unwrap() <= 0.25);
        assert!(l3["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("L1")));
        // All original candidate fields are preserved.
        for key in ["cx", "cy", "lam", "phi_deg", "sign", "anchor_frame"] {
            assert!(l3.get(key).is_some(), "missing key {key}");
        }
        let warnings: Vec<&str> = result["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item.as_str().unwrap())
            .collect();
        assert!(warnings
            .iter()
            .any(|warning| warning.contains("L3")
                && warning.contains("已确认 L1")
                && warning.contains("请勿直接保存")));
        assert!(result["found"].as_bool().unwrap());
        assert!(result["message"].as_str().unwrap().contains("proposals only"));
    }

    #[test]
    fn track_keeps_trusted_when_existing_measurement_does_not_overlap() {
        let (dir, root) = make_subject(3);
        let l3_template = save_template(&root, "L3");
        let l1_template = save_template(&root, "L1");
        let images = low_images(&root);
        let mut session = Session::new(&root).unwrap();
        session.open_image(&images[1], 160, 120);
        let mut anchor = Measurement::from_template(
            &l3_template,
            &Transform::new(80.0, 60.0, 0.5, 0.0),
        );
        anchor.review_state = "confirmed".to_string();
        anchor.source = "human".to_string();
        session.add_measurement(anchor).unwrap();
        session.open_image(&images[2], 160, 120);
        let mut far = Measurement::from_template(
            &l1_template,
            &Transform::new(25.0, 25.0, 0.5, 0.0),
        );
        far.vertebra = "L1".to_string();
        far.review_state = "confirmed".to_string();
        far.source = "human".to_string();
        session.add_measurement(far).unwrap();

        let result = track_from_previous(
            &root.to_string_lossy(),
            "low_dose",
            &images[2].file_name().unwrap().to_string_lossy(),
            Some(&["L3".to_string()]),
            Some(dir.path()),
            2,
            None,
        )
        .unwrap();
        let l3 = &result["candidates"][0];
        assert_eq!(l3["vertebra"], serde_json::json!("L3"));
        assert_eq!(l3["trusted"], serde_json::json!(true));
        assert_eq!(l3["low_confidence"], serde_json::json!(false));
        assert!(l3.get("conflict").is_none());
        assert!(l3.get("conflict_vertebra").is_none());
    }
}
