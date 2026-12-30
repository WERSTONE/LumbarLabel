//! Read-only analytics endpoints (QC curve time series).
//!
//! Mirrors `src/lumbarlabel/api/handlers_analytics.py`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use lumbarlabel_core::models::{frame_status, Measurement, VERTEBRAE};
use lumbarlabel_core::paths::resolve_subject;
use lumbarlabel_core::qc::scan_subject_qc_with_thresholds;
use lumbarlabel_core::qc_settings;
use lumbarlabel_core::series::{self, Series};
use lumbarlabel_core::store::{normalize_repeat_id_label, SubjectStore};
use serde_json::{json, Map, Value};

use crate::common::{
    json_number, map_path_error, map_store_error, query_value, ApiError, ApiResult, Query,
};
use crate::state::ApiState;

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn stem_of(path: &Path) -> String {
    path.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn map_lookup_error(err: String) -> ApiError {
    let lower = err.to_lowercase();
    if err.starts_with("subject not found")
        || err.starts_with("no image series found")
        || err.starts_with("frame not found")
    {
        ApiError::not_found(err.clone(), err)
    } else if err.starts_with("series not found") || err.starts_with("invalid repeat") {
        ApiError::bad_request(err.clone(), err)
    } else if lower.contains("已被外部修改") || lower.contains("external") {
        ApiError::conflict(err.clone(), err)
    } else if lower.contains("not found") || lower.contains("未找到") {
        ApiError::not_found(err.clone(), err)
    } else {
        ApiError::bad_request(err.clone(), err)
    }
}

fn resolve_series_api(root: &Path, series_name: &str) -> ApiResult<Series> {
    series::resolve_series(root, series_name).map_err(map_lookup_error)
}

fn measurement_point(measurement: &Measurement) -> Value {
    let lam = measurement
        .transform
        .as_ref()
        .map(|transform| transform.lam)
        .unwrap_or(1.0);
    let directed = if measurement.direction_status == "measured" {
        json_number(measurement.directed_angle_deg())
    } else {
        Value::Null
    };
    let mut point = Map::new();
    point.insert(
        "angle_deg".to_string(),
        json_number(measurement.angle_deg),
    );
    point.insert("directed_angle_deg".to_string(), directed);
    point.insert("lam".to_string(), json_number(lam));
    point.insert(
        "centroid".to_string(),
        Value::Array(vec![
            json_number(measurement.centroid[0]),
            json_number(measurement.centroid[1]),
        ]),
    );
    point.insert("area_px2".to_string(), json_number(measurement.area_px2));
    point.insert(
        "review_state".to_string(),
        Value::String(measurement.review_state.clone()),
    );
    point.insert(
        "source".to_string(),
        Value::String(measurement.source.clone()),
    );
    Value::Object(point)
}

pub fn analytics_curves_payload(state: &ApiState, query: &Query) -> ApiResult<Value> {
    let subject = query_value(query, "subject", true, None)?.expect("required subject");
    let series_name = query_value(query, "series", true, None)?.expect("required series");
    let repeat_raw = query_value(query, "repeat", false, None)?;
    let repeat = match repeat_raw {
        None => None,
        Some(value) => normalize_repeat_id_label(
            Some(value.as_str()),
            "query parameter 'repeat'",
        )
        .map_err(|err| {
            let message = err.to_string();
            ApiError::bad_request(message.clone(), message)
        })?,
    };

    let data_root = state.data_root();
    let root = resolve_subject(&subject, Some(&data_root)).map_err(map_path_error)?;
    let entry = resolve_series_api(&root, &series_name)?;
    let settings = qc_settings::get_settings(&root);
    let thresholds = settings
        .get("thresholds")
        .cloned()
        .unwrap_or_else(qc_settings::default_thresholds);
    let threshold_map = qc_settings::threshold_kwargs(Some(&thresholds));
    let store = SubjectStore::new(&root).map_err(map_store_error)?;

    let mut frames: Vec<Value> = Vec::new();
    for (index, image) in entry.images.iter().enumerate() {
        let frame = match repeat.as_deref() {
            Some(repeat_id) => store
                .load_repeat(image, repeat_id, 0, 0)
                .map_err(map_store_error)?,
            None => store.load_frame(image, 0, 0),
        };
        let mut measurements = Map::new();
        for vertebra in VERTEBRAE {
            if let Some(measurement) = frame.vertebrae.get(vertebra) {
                measurements.insert(vertebra.to_string(), measurement_point(measurement));
            }
        }
        let mut recorded_set: HashSet<&str> = HashSet::new();
        for key in frame.vertebrae.keys() {
            recorded_set.insert(key.as_str());
        }
        for key in frame.missing.keys() {
            recorded_set.insert(key.as_str());
        }
        let missing: Vec<Value> = VERTEBRAE
            .iter()
            .filter(|vertebra| !frame.vertebrae.contains_key(**vertebra))
            .map(|vertebra| Value::String((*vertebra).to_string()))
            .collect();
        frames.push(json!({
            "index": (index + 1) as u64,
            "frame": file_name_of(image),
            "stem": stem_of(image),
            "status": frame_status(&frame),
            "recorded": recorded_set.len() as u64,
            "missing": missing,
            "measurements": Value::Object(measurements),
        }));
    }

    let all_issues = scan_subject_qc_with_thresholds(
        &root,
        Some(&entry.name),
        repeat.as_deref(),
        &threshold_map,
    )
    .map_err(map_store_error)?;
    let ignored: &[Value] = settings
        .get("ignored")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let issues: Vec<Value> = qc_settings::filter_issues(all_issues, ignored)
        .into_iter()
        .map(|issue| issue.to_dict())
        .collect();

    let repeat_value = match repeat {
        Some(value) => Value::String(value),
        None => Value::Null,
    };
    Ok(json!({
        "subject": file_name_of(&root),
        "series": entry.name,
        "repeat": repeat_value,
        "vertebrae": VERTEBRAE
            .iter()
            .map(|level| Value::String((*level).to_string()))
            .collect::<Vec<_>>(),
        "thresholds": thresholds,
        "frames": frames,
        "issues": issues,
    }))
}

#[allow(dead_code)]
fn _path_buf_unused(_path: PathBuf) {}

#[cfg(test)]
mod tests {
    use super::*;
    use lumbarlabel_core::models::{Measurement, MissingRecord, Transform};
    use lumbarlabel_core::session::Session;
    use std::fs;

    fn measurement(
        vertebra: &str,
        angle: f64,
        direction_status: &str,
        lam: f64,
    ) -> Measurement {
        let mut item = Measurement::new(
            vertebra,
            vec![[90.0, 90.0], [110.0, 90.0], [110.0, 110.0], [90.0, 110.0]],
            [100.0, 100.0],
            angle,
            1,
            400.0,
        );
        item.source = "template".to_string();
        item.transform = Some(Transform::new(100.0, 100.0, lam, 0.0));
        item.direction_status = direction_status.to_string();
        item.review_state = "confirmed".to_string();
        item.edge_score = Some(0.9);
        item
    }

    fn build_subject(data_root: &Path) -> PathBuf {
        let root = data_root.join("0001");
        let low = root.join("low_dose");
        fs::create_dir_all(&low).unwrap();
        for index in 1..=4 {
            fs::write(low.join(format!("f{index:04}.jpg")), b"x").unwrap();
        }
        let mut session = Session::new(&root).unwrap();
        session.open_image(&low.join("f0001.jpg"), 160, 120);
        session
            .add_measurement(measurement("L1", 10.0, "measured", 1.0))
            .unwrap();
        session
            .add_measurement(measurement("L2", 15.0, "missing", 1.0))
            .unwrap();
        let mut missing = MissingRecord::new("L4");
        missing.reason = "occluded".to_string();
        session.mark_missing(missing).unwrap();
        session.open_image(&low.join("f0003.jpg"), 160, 120);
        session
            .add_measurement(measurement("L1", 80.0, "measured", 1.0))
            .unwrap();
        session
            .add_measurement(measurement("S1", 0.0, "measured", 1.0))
            .unwrap();
        session.open_image(&low.join("f0004.jpg"), 160, 120);
        session
            .add_measurement(measurement("L1", 150.0, "measured", 1.0))
            .unwrap();
        session
            .add_measurement(measurement("S1", 0.0, "measured", 1.0))
            .unwrap();
        root
    }

    fn query(subject: &str, series: &str) -> Query {
        [
            ("subject".to_string(), vec![subject.to_string()]),
            ("series".to_string(), vec![series.to_string()]),
        ]
        .into_iter()
        .collect()
    }

    #[test]
    fn curves_frames_measurements_missing_status_and_issues() {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let _root = build_subject(&data_root);
        let state = ApiState::new(Some(data_root.to_str().unwrap()), None);
        let payload = analytics_curves_payload(&state, &query("0001", "low_dose")).unwrap();
        assert_eq!(payload["subject"], "0001");
        assert_eq!(payload["series"], "low_dose");
        assert!(payload["repeat"].is_null());
        assert_eq!(payload["vertebrae"].as_array().unwrap().len(), 6);
        assert_eq!(payload["thresholds"]["angle_threshold"], 25.0);
        let frames = payload["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 4);

        assert_eq!(frames[0]["index"], 1);
        assert_eq!(frames[0]["frame"], "f0001.jpg");
        assert_eq!(frames[0]["stem"], "f0001");
        assert_eq!(frames[0]["status"], "partial");
        assert_eq!(frames[0]["recorded"], 3);
        assert_eq!(frames[0]["missing"], json!(["L3", "L4", "L5", "S1"]));
        let measurements = frames[0]["measurements"].as_object().unwrap();
        assert_eq!(measurements.len(), 2);
        let l1 = &measurements["L1"];
        assert_eq!(l1["angle_deg"], 10.0);
        assert_eq!(l1["directed_angle_deg"], 10.0);
        assert_eq!(l1["lam"], 1.0);
        assert_eq!(l1["centroid"], json!([100.0, 100.0]));
        assert_eq!(l1["area_px2"], 400.0);
        assert_eq!(l1["review_state"], "confirmed");
        assert_eq!(l1["source"], "template");
        assert!(measurements["L2"]["directed_angle_deg"].is_null());

        assert_eq!(frames[1]["status"], "none");
        assert_eq!(frames[1]["recorded"], 0);
        assert_eq!(frames[1]["measurements"], json!({}));
        assert_eq!(frames[1]["missing"].as_array().unwrap().len(), 6);

        let issues = payload["issues"].as_array().unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0]["frame"], "f0004.jpg");
        assert_eq!(issues[0]["vertebra"], "L1");
        assert_eq!(issues[0]["kind"], "angle_jump");
        assert_eq!(issues[0]["value"], 70.0);
    }

    #[test]
    fn curves_thresholds_ignored_rules_and_read_only() {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let root = build_subject(&data_root);
        let state = ApiState::new(Some(data_root.to_str().unwrap()), None);
        let q = query("0001", "low_dose");

        qc_settings::save_thresholds(&root, &json!({"angle_threshold": 100.0})).unwrap();
        let payload = analytics_curves_payload(&state, &q).unwrap();
        assert_eq!(payload["thresholds"]["angle_threshold"], 100.0);
        assert_eq!(payload["thresholds"]["edge_threshold"], 0.25);
        assert_eq!(payload["issues"], json!([]));

        qc_settings::save_thresholds(&root, &json!({"angle_threshold": 25.0})).unwrap();
        qc_settings::add_ignored(
            &root,
            &json!({
                "series": "low_dose",
                "frame": "f0004.jpg",
                "vertebra": "L1",
                "kind": "angle_jump",
            }),
        )
        .unwrap();
        let payload = analytics_curves_payload(&state, &q).unwrap();
        assert_eq!(payload["thresholds"]["angle_threshold"], 25.0);
        assert_eq!(payload["issues"], json!([]));

        // Read-only on a fresh subject: no .anno directory is created.
        let empty_root = data_root.join("0002");
        fs::create_dir_all(empty_root.join("low_dose")).unwrap();
        fs::write(empty_root.join("low_dose").join("f0001.jpg"), b"x").unwrap();
        let payload = analytics_curves_payload(&state, &query("0002", "low_dose")).unwrap();
        assert_eq!(payload["frames"][0]["measurements"], json!({}));
        assert_eq!(payload["issues"], json!([]));
        assert!(!empty_root.join(".anno").exists());
    }

    #[test]
    fn curves_repeat_isolation() {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let root = build_subject(&data_root);
        let mut session = Session::new(&root).unwrap();
        session
            .open_repeat(&root.join("low_dose").join("f0001.jpg"), "R2", 160, 120)
            .unwrap();
        session
            .add_measurement(measurement("L1", 5.0, "measured", 1.0))
            .unwrap();
        let state = ApiState::new(Some(data_root.to_str().unwrap()), None);
        let mut q = query("0001", "low_dose");
        q.insert("repeat".to_string(), vec!["R2".to_string()]);
        let repeated = analytics_curves_payload(&state, &q).unwrap();
        assert_eq!(repeated["repeat"], "R2");
        let frames = repeated["frames"].as_array().unwrap();
        assert_eq!(frames[0]["measurements"].as_object().unwrap().len(), 1);
        assert_eq!(frames[0]["measurements"]["L1"]["angle_deg"], 5.0);
        assert_eq!(frames[1]["measurements"], json!({}));
        assert_eq!(repeated["issues"], json!([]));

        let primary = analytics_curves_payload(&state, &query("0001", "low_dose")).unwrap();
        assert_eq!(primary["issues"].as_array().unwrap().len(), 1);
    }
}
