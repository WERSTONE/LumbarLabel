//! Repeatability comparison between primary and blind-repeat annotations.
//!
//! Mirrors `src/lumbarlabel/core/repeatability.py`.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{Map, Value};

use crate::json_util::{json_f64, json_f64_opt, json_usize};
use crate::models::{FrameAnnotation, VERTEBRAE};
use crate::series::scan_subject;
use crate::store::{StoreError, SubjectStore};

fn row_missing(
    vertebra: &str,
    status: &str,
    primary: Option<&crate::models::Measurement>,
    repeat: Option<&crate::models::Measurement>,
) -> Value {
    let mut map = Map::new();
    map.insert(
        "vertebra".to_string(),
        Value::String(vertebra.to_string()),
    );
    map.insert("status".to_string(), Value::String(status.to_string()));
    map.insert("distance_px".to_string(), Value::Null);
    map.insert("angle_diff_deg".to_string(), Value::Null);
    map.insert("area_ratio".to_string(), Value::Null);
    map.insert(
        "primary_angle".to_string(),
        primary
            .map(|m| json_f64(m.angle_deg))
            .unwrap_or(Value::Null),
    );
    map.insert(
        "repeat_angle".to_string(),
        repeat
            .map(|m| json_f64(m.angle_deg))
            .unwrap_or(Value::Null),
    );
    map.insert("sign_match".to_string(), Value::Null);
    map.insert("sign_mismatch".to_string(), Value::Null);
    Value::Object(map)
}

pub fn compare_frames(primary: &FrameAnnotation, repeat: &FrameAnnotation) -> Value {
    let mut rows: Vec<Value> = Vec::new();
    let mut distances: Vec<f64> = Vec::new();
    let mut angles: Vec<f64> = Vec::new();
    let mut area_ratios: Vec<f64> = Vec::new();

    for vertebra in VERTEBRAE {
        let p = primary.vertebrae.get(vertebra);
        let r = repeat.vertebrae.get(vertebra);
        if p.is_none() && r.is_none() {
            continue;
        }
        if p.is_none() || r.is_none() {
            let status = if r.is_none() {
                "missing_in_repeat"
            } else {
                "missing_in_primary"
            };
            rows.push(row_missing(vertebra, status, p, r));
            continue;
        }
        let p = p.unwrap();
        let r = r.unwrap();
        let dx = r.centroid[0] - p.centroid[0];
        let dy = r.centroid[1] - p.centroid[1];
        let distance = dx.hypot(dy);
        let sign_match = p.sign == r.sign;
        let mut angle_diff: Option<f64> = None;
        if p.direction_status == "measured" && r.direction_status == "measured" {
            let delta =
                (r.directed_angle_deg() - p.directed_angle_deg() + 180.0).rem_euclid(360.0)
                    - 180.0;
            let value = delta.abs();
            angle_diff = Some(value);
            angles.push(value);
        }
        let area_ratio = if p.area_px2 > 0.0 {
            Some(r.area_px2 / p.area_px2)
        } else {
            None
        };
        distances.push(distance);
        if let Some(ratio) = area_ratio {
            area_ratios.push(ratio);
        }

        let mut map = Map::new();
        map.insert(
            "vertebra".to_string(),
            Value::String(vertebra.to_string()),
        );
        map.insert("status".to_string(), Value::String("both".to_string()));
        map.insert("distance_px".to_string(), json_f64(distance));
        map.insert(
            "angle_diff_deg".to_string(),
            json_f64_opt(angle_diff),
        );
        map.insert("area_ratio".to_string(), json_f64_opt(area_ratio));
        map.insert("primary_angle".to_string(), json_f64(p.angle_deg));
        map.insert("repeat_angle".to_string(), json_f64(r.angle_deg));
        map.insert(
            "primary_review".to_string(),
            Value::String(p.review_state.clone()),
        );
        map.insert(
            "repeat_review".to_string(),
            Value::String(r.review_state.clone()),
        );
        map.insert("sign_match".to_string(), Value::Bool(sign_match));
        map.insert(
            "sign_mismatch".to_string(),
            Value::Bool(!sign_match),
        );
        rows.push(Value::Object(map));
    }

    let missing_in_repeat = rows
        .iter()
        .filter(|row| row.get("status").and_then(Value::as_str) == Some("missing_in_repeat"))
        .count();
    let missing_in_primary = rows
        .iter()
        .filter(|row| row.get("status").and_then(Value::as_str) == Some("missing_in_primary"))
        .count();
    let sign_mismatch_count = rows
        .iter()
        .filter(|row| {
            row.get("status").and_then(Value::as_str) == Some("both")
                && row.get("sign_mismatch") == Some(&Value::Bool(true))
        })
        .count();

    let mean_or_null = |values: &[f64]| -> Value {
        if values.is_empty() {
            Value::Null
        } else {
            json_f64(values.iter().sum::<f64>() / values.len() as f64)
        }
    };
    let max_or_null = |values: &[f64]| -> Value {
        match values
            .iter()
            .copied()
            .fold(None::<f64>, |acc, value| match acc {
                Some(current) => Some(current.max(value)),
                None => Some(value),
            }) {
            Some(value) => json_f64(value),
            None => Value::Null,
        }
    };

    let mut summary = Map::new();
    summary.insert("n".to_string(), json_usize(distances.len()));
    summary.insert(
        "mean_distance_px".to_string(),
        mean_or_null(&distances),
    );
    summary.insert("max_distance_px".to_string(), max_or_null(&distances));
    summary.insert(
        "mean_angle_diff_deg".to_string(),
        mean_or_null(&angles),
    );
    summary.insert(
        "max_angle_diff_deg".to_string(),
        max_or_null(&angles),
    );
    summary.insert(
        "mean_area_ratio".to_string(),
        mean_or_null(&area_ratios),
    );
    summary.insert(
        "missing_in_repeat".to_string(),
        json_usize(missing_in_repeat),
    );
    summary.insert(
        "missing_in_primary".to_string(),
        json_usize(missing_in_primary),
    );
    summary.insert(
        "sign_mismatch".to_string(),
        json_usize(sign_mismatch_count),
    );

    let mut root = Map::new();
    root.insert("rows".to_string(), Value::Array(rows));
    root.insert("summary".to_string(), Value::Object(summary));
    Value::Object(root)
}

fn stats(values: &[f64]) -> Value {
    let mut map = Map::new();
    map.insert("n".to_string(), json_usize(values.len()));
    if values.is_empty() {
        map.insert("mean".to_string(), Value::Null);
        map.insert("std".to_string(), Value::Null);
        map.insert("max".to_string(), Value::Null);
        return Value::Object(map);
    }
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let variance = if values.len() > 1 {
        values
            .iter()
            .map(|value| {
                let diff = value - mean;
                diff * diff
            })
            .sum::<f64>()
            / (values.len() as f64 - 1.0)
    } else {
        0.0
    };
    let max = values
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, |acc, value| acc.max(value));
    map.insert("mean".to_string(), json_f64(mean));
    map.insert("std".to_string(), json_f64(variance.sqrt()));
    map.insert("max".to_string(), json_f64(max));
    Value::Object(map)
}

fn row_number(row: &Value, key: &str) -> Option<f64> {
    row.get(key).and_then(Value::as_f64)
}

pub fn aggregate_repeatability(root: &Path) -> Result<Value, StoreError> {
    let store = SubjectStore::new(root)?;
    let mut rows: Vec<Value> = Vec::new();
    let mut frames: BTreeSet<(String, String)> = BTreeSet::new();
    let mut repeats: BTreeSet<String> = BTreeSet::new();

    for series in scan_subject(&store.root) {
        for image in &series.images {
            let repeat_ids = store.list_repeats(image);
            if repeat_ids.is_empty() {
                continue;
            }
            let primary = store.load_frame(image, 0, 0);
            let frame_name = image
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let stem = image
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            for repeat_id in repeat_ids {
                let repeat = store.load_repeat(image, &repeat_id, 0, 0)?;
                repeats.insert(repeat_id.clone());
                let result = compare_frames(&primary, &repeat);
                if let Some(result_rows) = result.get("rows").and_then(Value::as_array) {
                    for row in result_rows {
                        let mut merged = row.as_object().cloned().unwrap_or_default();
                        merged.insert(
                            "series".to_string(),
                            Value::String(series.name.clone()),
                        );
                        merged.insert(
                            "frame".to_string(),
                            Value::String(frame_name.clone()),
                        );
                        merged.insert(
                            "repeat".to_string(),
                            Value::String(repeat_id.clone()),
                        );
                        rows.push(Value::Object(merged));
                    }
                }
                frames.insert((series.name.clone(), stem.clone()));
            }
        }
    }

    let distances: Vec<f64> = rows
        .iter()
        .filter_map(|row| row_number(row, "distance_px"))
        .collect();
    let angles: Vec<f64> = rows
        .iter()
        .filter_map(|row| row_number(row, "angle_diff_deg"))
        .collect();
    let ratios: Vec<f64> = rows
        .iter()
        .filter_map(|row| row_number(row, "area_ratio"))
        .collect();

    let mut by_vertebra = Map::new();
    for vertebra in VERTEBRAE {
        let subset: Vec<&Value> = rows
            .iter()
            .filter(|row| row.get("vertebra").and_then(Value::as_str) == Some(vertebra))
            .collect();
        let pairs = subset
            .iter()
            .filter(|row| row.get("status").and_then(Value::as_str) == Some("both"))
            .count();
        let sign_mismatch = subset
            .iter()
            .filter(|row| row.get("sign_mismatch") == Some(&Value::Bool(true)))
            .count();
        let distance_values: Vec<f64> = subset
            .iter()
            .filter_map(|row| row_number(row, "distance_px"))
            .collect();
        let angle_values: Vec<f64> = subset
            .iter()
            .filter_map(|row| row_number(row, "angle_diff_deg"))
            .collect();
        let ratio_values: Vec<f64> = subset
            .iter()
            .filter_map(|row| row_number(row, "area_ratio"))
            .collect();
        let mut entry = Map::new();
        entry.insert("pairs".to_string(), json_usize(pairs));
        entry.insert(
            "sign_mismatch".to_string(),
            json_usize(sign_mismatch),
        );
        entry.insert("distance".to_string(), stats(&distance_values));
        entry.insert("angle".to_string(), stats(&angle_values));
        entry.insert("area_ratio".to_string(), stats(&ratio_values));
        by_vertebra.insert(vertebra.to_string(), Value::Object(entry));
    }

    let missing_in_repeat = rows
        .iter()
        .filter(|row| row.get("status").and_then(Value::as_str) == Some("missing_in_repeat"))
        .count();
    let missing_in_primary = rows
        .iter()
        .filter(|row| row.get("status").and_then(Value::as_str) == Some("missing_in_primary"))
        .count();
    let sign_mismatch = rows
        .iter()
        .filter(|row| row.get("sign_mismatch") == Some(&Value::Bool(true)))
        .count();

    let mut summary = Map::new();
    summary.insert("frames".to_string(), json_usize(frames.len()));
    summary.insert("repeats".to_string(), json_usize(repeats.len()));
    summary.insert("pairs".to_string(), json_usize(distances.len()));
    summary.insert("distance".to_string(), stats(&distances));
    summary.insert("angle".to_string(), stats(&angles));
    summary.insert("area_ratio".to_string(), stats(&ratios));
    summary.insert(
        "missing_in_repeat".to_string(),
        json_usize(missing_in_repeat),
    );
    summary.insert(
        "missing_in_primary".to_string(),
        json_usize(missing_in_primary),
    );
    summary.insert("sign_mismatch".to_string(), json_usize(sign_mismatch));

    let mut root = Map::new();
    root.insert("summary".to_string(), Value::Object(summary));
    root.insert("by_vertebra".to_string(), Value::Object(by_vertebra));
    root.insert("rows".to_string(), Value::Array(rows));
    Ok(Value::Object(root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Measurement;
    use crate::session::Session;
    use tempfile::tempdir;

    fn measurement(vertebra: &str, cx: f64, angle: f64, area: f64, sign: i32) -> Measurement {
        Measurement::new(
            vertebra,
            vec![
                [cx - 10.0, 10.0],
                [cx + 10.0, 10.0],
                [cx + 10.0, 30.0],
                [cx - 10.0, 30.0],
            ],
            [cx, 20.0],
            angle,
            sign,
            area,
        )
    }

    fn frame_of(vertebra: &str, cx: f64, angle: f64, area: f64, sign: i32) -> FrameAnnotation {
        let mut frame = FrameAnnotation::new("x", 100, 80);
        frame
            .vertebrae
            .insert(vertebra.to_string(), measurement(vertebra, cx, angle, area, sign));
        frame
    }

    #[test]
    fn compare_both_missing_and_sign_flip() {
        let primary = frame_of("L3", 40.0, 2.0, 1000.0, 1);
        let repeat = frame_of("L3", 43.0, 5.0, 1100.0, 1);
        let result = compare_frames(&primary, &repeat);
        let summary = &result["summary"];
        assert_eq!(summary["n"], 1);
        assert!((summary["mean_distance_px"].as_f64().unwrap() - 3.0).abs() < 1e-9);
        assert!((summary["mean_angle_diff_deg"].as_f64().unwrap() - 3.0).abs() < 1e-9);
        assert!((summary["mean_area_ratio"].as_f64().unwrap() - 1.1).abs() < 1e-9);
        let row = &result["rows"][0];
        assert_eq!(row["vertebra"], "L3");
        assert_eq!(row["status"], "both");
        assert_eq!(row["sign_match"], true);
        assert_eq!(row["sign_mismatch"], false);
        assert_eq!(row["primary_review"], "confirmed");
        assert_eq!(row["repeat_review"], "confirmed");

        // Sign flip => 180 degree difference (non-measured direction doesn't
        // contribute to angle stats).
        let p = frame_of("L3", 40.0, 2.0, 1000.0, 1);
        let r = frame_of("L3", 40.0, 2.0, 1000.0, -1);
        let result = compare_frames(&p, &r);
        let row = &result["rows"][0];
        assert_eq!(row["sign_match"], false);
        assert_eq!(row["sign_mismatch"], true);
        assert!((row["angle_diff_deg"].as_f64().unwrap() - 180.0).abs() < 1e-9);
        assert_eq!(result["summary"]["sign_mismatch"], 1);
        assert!((result["summary"]["mean_angle_diff_deg"].as_f64().unwrap() - 180.0).abs() < 1e-9);

        let p = frame_of("L1", 10.0, 0.0, 100.0, 1);
        let mut r = FrameAnnotation::new("x", 100, 80);
        r.vertebrae
            .insert("L2".to_string(), measurement("L2", 20.0, 0.0, 100.0, 1));
        let result = compare_frames(&p, &r);
        let rows = result["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let l1 = rows.iter().find(|row| row["vertebra"] == "L1").unwrap();
        assert_eq!(l1["status"], "missing_in_repeat");
        assert!(l1.get("primary_review").is_none());
        assert!(l1["distance_px"].is_null());
        assert_eq!(l1["primary_angle"].as_f64().unwrap(), 0.0);
        let l2 = rows.iter().find(|row| row["vertebra"] == "L2").unwrap();
        assert_eq!(l2["status"], "missing_in_primary");
        assert!(l2["repeat_angle"].as_f64().is_some());
        assert_eq!(result["summary"]["missing_in_repeat"], 1);
        assert_eq!(result["summary"]["missing_in_primary"], 1);
        assert_eq!(result["summary"]["n"], 0);
        assert!(result["summary"]["mean_distance_px"].is_null());

        // No angle stats when either side is not measured; area_ratio null
        // when primary area <= 0.
        let mut p = frame_of("L3", 10.0, 20.0, 0.0, 1);
        p.vertebrae.get_mut("L3").unwrap().direction_status = "missing".into();
        let mut r = frame_of("L3", 14.0, 50.0, 200.0, 1);
        r.vertebrae.get_mut("L3").unwrap().direction_status = "missing".into();
        let result = compare_frames(&p, &r);
        let row = &result["rows"][0];
        assert!(row["angle_diff_deg"].is_null());
        assert!(row["area_ratio"].is_null());
        assert!((row["distance_px"].as_f64().unwrap() - 4.0).abs() < 1e-9);
        assert_eq!(result["summary"]["n"], 1);
        assert!(result["summary"]["mean_angle_diff_deg"].is_null());
        assert!(result["summary"]["mean_area_ratio"].is_null());
        let _ = p;
    }

    #[test]
    fn aggregate_repeatability_and_empty_subject() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("D01");
        let low = root.join("low_dose");
        std::fs::create_dir_all(&low).unwrap();
        let image = low.join("D01_f0015.jpg");
        std::fs::write(&image, b"x").unwrap();
        let mut session = Session::new(&root).unwrap();
        session.open_image(&image, 100, 80);
        session
            .add_measurement(measurement("L3", 40.0, 2.0, 1000.0, 1))
            .unwrap();
        session.open_repeat(&image, "R2", 100, 80).unwrap();
        session
            .add_measurement(measurement("L3", 43.0, 5.0, 1100.0, 1))
            .unwrap();

        let result = aggregate_repeatability(&root).unwrap();
        assert_eq!(result["summary"]["frames"], 1);
        assert_eq!(result["summary"]["repeats"], 1);
        assert_eq!(result["summary"]["pairs"], 1);
        assert!(
            (result["summary"]["distance"]["mean"].as_f64().unwrap() - 3.0).abs() < 1e-9
        );
        assert!(
            (result["by_vertebra"]["L3"]["angle"]["mean"].as_f64().unwrap() - 3.0).abs()
                < 1e-9
        );
        assert_eq!(result["by_vertebra"]["L3"]["pairs"], 1);
        assert_eq!(result["by_vertebra"]["L1"]["distance"]["n"], 0);
        let row = &result["rows"][0];
        assert_eq!(row["series"], "low_dose");
        assert_eq!(row["frame"], "D01_f0015.jpg");
        assert_eq!(row["repeat"], "R2");

        let empty = tempdir().unwrap();
        let result = aggregate_repeatability(empty.path()).unwrap();
        assert_eq!(result["summary"]["frames"], 0);
        assert_eq!(result["summary"]["pairs"], 0);
        assert!(result["summary"]["distance"]["mean"].is_null());
        assert_eq!(result["rows"].as_array().unwrap().len(), 0);
        assert_eq!(result["by_vertebra"].as_object().unwrap().len(), 6);
    }
}
