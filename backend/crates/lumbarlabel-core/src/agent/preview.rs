//! Read-only pending-level inspection and cross-frame tracking preflight.
//!
//! Mirrors ``src/lumbarlabel/core/agent/preview.py``.  This module also hosts
//! the small helper used by the toolbox to read rendered PNG preview bytes
//! before handing them to the job (which bumps ``preview_version``).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::config::{clamp_int, DEFAULT_TRACK_FRAMES, MAX_TRACK_FRAMES};
use crate::json_util::py_truthy;
use crate::mcp_data;
use crate::models::VERTEBRAE;
use crate::series;

/// Read render output bytes and remove the temporary render file.
///
/// Mirrors the read/unlink behaviour of ``AgentToolbox._image_result``.
pub fn take_render_preview(path: &Path) -> Result<Vec<u8>, String> {
    let result = fs::read(path).map_err(|err| format!("render output missing: {err}"));
    let _ = fs::remove_file(path);
    result
}

fn level_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => crate::json_util::py_str(other),
    }
}

fn template_levels_from_context(context: &Value) -> BTreeSet<String> {
    let mut levels = BTreeSet::new();
    match context.get("templates") {
        Some(Value::Object(map)) => {
            for (level, variants) in map {
                if py_truthy(variants) {
                    levels.insert(level.clone());
                }
            }
        }
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(map) = item.as_object() {
                    if let Some(vertebra) = map.get("vertebra") {
                        if py_truthy(vertebra) {
                            levels.insert(level_string(vertebra));
                        }
                    }
                }
            }
        }
        _ => {}
    }
    levels
}

/// Return pending (unrecorded + templated) vertebrae for one frame.
pub fn pending_levels_for_frame(
    subject: &str,
    series_name: &str,
    frame: &str,
    data_root: Option<&Path>,
) -> Result<(Vec<String>, String), String> {
    let context = mcp_data::get_frame_context(
        subject,
        series_name,
        frame,
        data_root,
        20,
        true,
        None,
    )?;
    let mut unrecorded = BTreeSet::new();
    match context.get("unrecorded") {
        Some(Value::Array(items)) => {
            for item in items {
                unrecorded.insert(level_string(item));
            }
        }
        Some(Value::Object(map)) => {
            for key in map.keys() {
                unrecorded.insert(key.clone());
            }
        }
        _ => {}
    }
    let template_levels = template_levels_from_context(&context);
    let pending: Vec<String> = VERTEBRAE
        .iter()
        .filter(|level| {
            unrecorded.contains(**level) && template_levels.contains(**level)
        })
        .map(|level| (*level).to_string())
        .collect();
    if !pending.is_empty() {
        return Ok((pending, String::new()));
    }
    let reason = if unrecorded.is_empty() {
        "already_recorded"
    } else {
        "no_template"
    };
    Ok((Vec::new(), reason.to_string()))
}

fn resolve_frame_for_preflight(
    subject: &str,
    series_name: &str,
    frame: &str,
    data_root: Option<&Path>,
) -> Result<(PathBuf, crate::series::Series, PathBuf), String> {
    let root = mcp_data::resolve_subject(subject, data_root)
        .map_err(|err| err.to_string())?;
    let entry = series::resolve_series(&root, series_name)?;
    let image_path = series::resolve_frame(&entry, frame)?;
    Ok((root, entry, image_path))
}

/// Preview which frames/levels a batch tracking job would process without
/// touching any annotation files.
pub fn preview_track_frames(
    subject: &str,
    series_name: &str,
    frame: &str,
    frame_count: Option<&Value>,
    data_root: Option<&Path>,
) -> Result<Value, String> {
    let requested = clamp_int(
        frame_count,
        1,
        MAX_TRACK_FRAMES,
        DEFAULT_TRACK_FRAMES,
    );
    let (root, entry, image_path) =
        resolve_frame_for_preflight(subject, series_name, frame, data_root)?;
    let index = entry
        .images
        .iter()
        .position(|candidate| candidate == &image_path)
        .ok_or_else(|| format!("frame not found in {}", entry.name))?;
    let start = index + 1;
    let end = (start + requested as usize).min(entry.images.len());
    let target_images: Vec<PathBuf> = if start >= entry.images.len() {
        Vec::new()
    } else {
        entry.images[start..end].to_vec()
    };
    let root_name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let parent = root.parent().map(|path| path.to_path_buf());
    let mut frames: Vec<Value> = Vec::new();
    let mut total_pending: i64 = 0;
    let mut skipped_frames: i64 = 0;
    for target in &target_images {
        let target_name = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (pending, reason) = pending_levels_for_frame(
            &root_name,
            &entry.name,
            &target_name,
            parent.as_deref(),
        )?;
        let skipped = pending.is_empty();
        if skipped {
            skipped_frames += 1;
        }
        total_pending += pending.len() as i64;
        let mut map = Map::new();
        map.insert("frame".to_string(), Value::String(target_name));
        map.insert(
            "pending".to_string(),
            Value::Array(pending.into_iter().map(Value::String).collect()),
        );
        map.insert("skipped".to_string(), Value::Bool(skipped));
        map.insert("reason".to_string(), Value::String(reason));
        frames.push(Value::Object(map));
    }
    let frame_name = image_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(json!({
        "subject": root_name,
        "series": entry.name,
        "frame": frame_name,
        "requested_frame_count": requested,
        "frame_count": target_images.len(),
        "total_pending": total_pending,
        "skipped_frames": skipped_frames,
        "frames": frames,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Measurement, MissingRecord, Template, Transform};
    use crate::store::SubjectStore;
    use serde_json::json;
    use tempfile::tempdir;

    fn make_image(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let image = image::RgbImage::from_pixel(160, 120, image::Rgb([128, 128, 128]));
        image.save(path).unwrap();
    }

    fn save_template(root: &Path, vertebra: &str, source: &str) {
        let mut session = crate::session::Session::new(root).unwrap();
        let points = [[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]];
        let mut template = Template::build(
            vertebra,
            &points,
            &[0, 1],
            source,
            1,
            1.0,
        )
        .unwrap();
        session.save_template(&mut template).unwrap();
    }

    fn confirmed_measurement(template: &Template, vertebra: &str) -> Measurement {
        let mut measurement = Measurement::from_template(
            template,
            &Transform {
                cx: 70.0,
                cy: 50.0,
                lam: 0.8,
                phi_deg: 0.0,
            },
        );
        measurement.vertebra = vertebra.to_string();
        measurement.review_state = "confirmed".to_string();
        measurement.source = "human".to_string();
        measurement
    }

    fn build_dataset(root: &Path) -> PathBuf {
        let data_root = root.join("data");
        let subject = data_root.join("0001");
        let series_dir = subject.join("高剂量X线");
        for index in 1..=6 {
            make_image(&series_dir.join(format!("R{index:02}.jpg")));
        }
        save_template(&subject, "L1", "高剂量X线/R01.jpg");
        save_template(&subject, "L2", "高剂量X线/R01.jpg");

        let mut session = crate::session::Session::new(&subject).unwrap();
        let l1 = session.template("L1").unwrap().clone();
        let l2 = session.template("L2").unwrap().clone();
        let r01 = series_dir.join("R01.jpg");
        session.open_image(&r01, 160, 120);
        session.add_measurement(confirmed_measurement(&l1, "L1")).unwrap();

        let r02 = series_dir.join("R02.jpg");
        session.open_image(&r02, 160, 120);
        session.add_measurement(confirmed_measurement(&l1, "L1")).unwrap();
        for level in &VERTEBRAE[1..] {
            session
                .mark_missing(MissingRecord {
                    vertebra: (*level).to_string(),
                    reason: "occluded".to_string(),
                    position: "missing".to_string(),
                    direction: "missing".to_string(),
                    note: String::new(),
                    anchor: None,
                    review_state: "confirmed".to_string(),
                    source: "human".to_string(),
                })
                .unwrap();
        }

        let r04 = series_dir.join("R04.jpg");
        session.open_image(&r04, 160, 120);
        session.add_measurement(confirmed_measurement(&l1, "L1")).unwrap();
        session.add_measurement(confirmed_measurement(&l2, "L2")).unwrap();

        let subject2 = data_root.join("0002");
        let series2 = subject2.join("高剂量X线");
        make_image(&series2.join("R01.jpg"));
        make_image(&series2.join("R02.jpg"));
        subject
    }

    #[test]
    fn preflight_reports_pending_skip_reasons_and_truncation() {
        let temp = tempdir().unwrap();
        build_dataset(temp.path());
        let data_root = temp.path().join("data");

        let default = preview_track_frames(
            "0001",
            "高剂量X线",
            "R01.jpg",
            None,
            Some(&data_root),
        )
        .unwrap();
        assert_eq!(default["subject"], "0001");
        assert_eq!(default["requested_frame_count"], 3);
        assert_eq!(default["frame_count"], 3);
        assert_eq!(default["total_pending"], 2);
        assert_eq!(default["skipped_frames"], 2);
        let frames = default["frames"].as_array().unwrap();
        assert_eq!(frames[0]["frame"], "R02.jpg");
        assert_eq!(frames[0]["pending"], json!([]));
        assert_eq!(frames[0]["skipped"], true);
        assert_eq!(frames[0]["reason"], "already_recorded");
        assert_eq!(frames[1]["frame"], "R03.jpg");
        assert_eq!(frames[1]["pending"], json!(["L1", "L2"]));
        assert_eq!(frames[1]["skipped"], false);
        assert_eq!(frames[1]["reason"], "");
        assert_eq!(frames[2]["frame"], "R04.jpg");
        assert_eq!(frames[2]["pending"], json!([]));
        assert_eq!(frames[2]["skipped"], true);
        assert_eq!(frames[2]["reason"], "no_template");

        let explicit = preview_track_frames(
            "0001",
            "高剂量X线",
            "R01.jpg",
            Some(&json!(6)),
            Some(&data_root),
        )
        .unwrap();
        assert_eq!(explicit["requested_frame_count"], 6);
        assert_eq!(explicit["frame_count"], 5);
        assert_eq!(explicit["total_pending"], 6);
        assert_eq!(explicit["skipped_frames"], 2);
        let frames = explicit["frames"].as_array().unwrap();
        assert_eq!(frames[3]["frame"], "R05.jpg");
        assert_eq!(frames[4]["frame"], "R06.jpg");

        let near_end = preview_track_frames(
            "0001",
            "高剂量X线",
            "R04.jpg",
            Some(&json!(5)),
            Some(&data_root),
        )
        .unwrap();
        assert_eq!(near_end["requested_frame_count"], 5);
        assert_eq!(near_end["frame_count"], 2);
        assert_eq!(near_end["total_pending"], 4);
        assert_eq!(near_end["skipped_frames"], 0);

        let no_next = preview_track_frames(
            "0001",
            "高剂量X线",
            "R06.jpg",
            None,
            Some(&data_root),
        )
        .unwrap();
        assert_eq!(
            no_next,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R06.jpg",
                "requested_frame_count": 3,
                "frame_count": 0,
                "total_pending": 0,
                "skipped_frames": 0,
                "frames": []
            })
        );

        let no_tpl = preview_track_frames(
            "0002",
            "高剂量X线",
            "R01.jpg",
            None,
            Some(&data_root),
        )
        .unwrap();
        assert_eq!(no_tpl["frame_count"], 1);
        assert_eq!(no_tpl["total_pending"], 0);
        assert_eq!(no_tpl["skipped_frames"], 1);
        assert_eq!(
            no_tpl["frames"][0],
            json!({
                "frame": "R02.jpg",
                "pending": [],
                "skipped": true,
                "reason": "no_template"
            })
        );
    }

    #[test]
    fn pending_levels_hide_primary_in_repeat_and_validate_frames() {
        let temp = tempdir().unwrap();
        let subject = build_dataset(temp.path());
        let data_root = temp.path().join("data");
        // R01 has confirmed L1, L2 pending via templates.
        let (pending, reason) =
            pending_levels_for_frame("0001", "高剂量X线", "R01.jpg", Some(&data_root))
                .unwrap();
        assert_eq!(pending, vec!["L2".to_string()]);
        assert_eq!(reason, "");
        assert!(preview_track_frames(
            "0001",
            "高剂量X线",
            "missing.jpg",
            None,
            Some(&data_root)
        )
        .is_err());
        // Read-only check: building the preflight must not create annotation
        // files for frames with no annotations.
        let r03_anno = SubjectStore::new(&subject)
            .unwrap()
            .frame_path(&subject.join("高剂量X线").join("R03.jpg"));
        assert!(!r03_anno.exists());
    }

    #[test]
    fn preflight_clamps_frame_count_bounds() {
        let temp = tempdir().unwrap();
        build_dataset(temp.path());
        let data_root = temp.path().join("data");
        let clamped = preview_track_frames(
            "0001",
            "高剂量X线",
            "R01.jpg",
            Some(&json!(999)),
            Some(&data_root),
        )
        .unwrap();
        assert_eq!(clamped["requested_frame_count"], MAX_TRACK_FRAMES);
        assert_eq!(clamped["frame_count"], 5);
        let zero = preview_track_frames(
            "0001",
            "高剂量X线",
            "R01.jpg",
            Some(&json!(0)),
            Some(&data_root),
        )
        .unwrap();
        assert_eq!(zero["requested_frame_count"], 1);
        assert_eq!(zero["frame_count"], 1);
    }

    #[test]
    fn take_render_preview_reads_and_removes_file() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("render.png");
        fs::write(&path, b"png-bytes").unwrap();
        let bytes = take_render_preview(&path).unwrap();
        assert_eq!(bytes, b"png-bytes");
        assert!(!path.exists());
        let err = take_render_preview(&path).unwrap_err();
        assert!(err.contains("render output missing"));
    }
}
