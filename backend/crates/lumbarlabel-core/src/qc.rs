//! Lightweight QC scan for suspicious adjacent-frame annotations.
//!
//! Faithful port of `src/lumbarlabel/core/qc.py` (no numpy dependency; centroid
//! distances are plain Euclidean `hypot`).

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::geometry;
use crate::json_util::json_f64;
use crate::models::{Measurement, VERTEBRAE};
use crate::qc_settings::{self, QcIssueKey};
use crate::series::scan_subject;
use crate::store::{normalize_repeat_id, StoreError, SubjectStore};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QCIssue {
    pub series: String,
    pub frame: String,
    pub vertebra: String,
    pub kind: String,
    pub value: f64,
    pub reference: String,
    pub message: String,
}

impl QCIssue {
    pub fn to_dict(&self) -> Value {
        let mut map = Map::new();
        map.insert("series".to_string(), Value::String(self.series.clone()));
        map.insert("frame".to_string(), Value::String(self.frame.clone()));
        map.insert(
            "vertebra".to_string(),
            Value::String(self.vertebra.clone()),
        );
        map.insert("kind".to_string(), Value::String(self.kind.clone()));
        map.insert("value".to_string(), json_f64(self.value));
        map.insert(
            "reference".to_string(),
            Value::String(self.reference.clone()),
        );
        map.insert(
            "message".to_string(),
            Value::String(self.message.clone()),
        );
        Value::Object(map)
    }

    pub fn to_value(&self) -> Value {
        self.to_dict()
    }
}

impl QcIssueKey for QCIssue {
    fn key_fields(&self) -> [Option<String>; 4] {
        [
            Some(self.series.clone()),
            Some(self.frame.clone()),
            Some(self.vertebra.clone()),
            Some(self.kind.clone()),
        ]
    }
}

fn lam_of(measurement: &Measurement) -> f64 {
    match &measurement.transform {
        Some(transform) => transform.lam,
        None => 1.0,
    }
}

/// Scan a subject for suspicious annotation jumps.
///
/// Parameter order mirrors the Rust-facing API agreed for the migration:
/// `(root, series, repeat, angle_threshold, shift_ratio, lam_ratio,
/// edge_threshold)`.  The Python keyword-only `series`/`repeat` filters are
/// plain `Option<&str>` arguments here.
pub fn scan_subject_qc(
    root: &std::path::Path,
    series: Option<&str>,
    repeat: Option<&str>,
    angle_threshold: f64,
    shift_ratio: f64,
    lam_ratio: f64,
    edge_threshold: f64,
) -> Result<Vec<QCIssue>, StoreError> {
    let store = SubjectStore::new(root)?;
    let repeat_id = normalize_repeat_id(repeat)?;
    let mut issues: Vec<QCIssue> = Vec::new();

    for series_entry in scan_subject(&store.root) {
        if let Some(wanted) = series {
            if series_entry.name != wanted {
                continue;
            }
        }
        let mut previous: HashMap<String, Measurement> = HashMap::new();
        for image in &series_entry.images {
            let frame = match &repeat_id {
                Some(id) => store.load_repeat(image, id, 0, 0)?,
                None => store.load_frame(image, 0, 0),
            };
            if frame.vertebrae.is_empty() && frame.missing.is_empty() {
                previous.clear();
                continue;
            }
            let frame_name = image
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            for vertebra in VERTEBRAE {
                let Some(measurement) = frame.vertebrae.get(vertebra) else {
                    previous.remove(vertebra);
                    continue;
                };
                if let Some(prior) = previous.get(vertebra) {
                    if prior.direction_status == "measured"
                        && measurement.direction_status == "measured"
                    {
                        let angle_delta = geometry::wrap_deg(
                            measurement.angle_deg - prior.angle_deg,
                        )
                        .abs();
                        if angle_delta > angle_threshold {
                            issues.push(QCIssue {
                                series: series_entry.name.clone(),
                                frame: frame_name.clone(),
                                vertebra: vertebra.to_string(),
                                kind: "angle_jump".to_string(),
                                value: angle_delta,
                                reference: format!("{:+.1}°", prior.angle_deg),
                                message: format!("角度跳变 {:.1}°", angle_delta),
                            });
                        }
                        if measurement.sign != prior.sign {
                            issues.push(QCIssue {
                                series: series_entry.name.clone(),
                                frame: frame_name.clone(),
                                vertebra: vertebra.to_string(),
                                kind: "sign_flip".to_string(),
                                value: 180.0,
                                reference: format!("sign={}", prior.sign),
                                message: "方向 sign 与上一标注帧相反".to_string(),
                            });
                        }
                    }
                    let size = measurement
                        .linear_size_px()
                        .max(prior.linear_size_px())
                        .max(1.0);
                    let dx = measurement.centroid[0] - prior.centroid[0];
                    let dy = measurement.centroid[1] - prior.centroid[1];
                    let shift = dx.hypot(dy);
                    if shift / size > shift_ratio {
                        issues.push(QCIssue {
                            series: series_entry.name.clone(),
                            frame: frame_name.clone(),
                            vertebra: vertebra.to_string(),
                            kind: "centroid_shift".to_string(),
                            value: shift,
                            reference: format!("{:.2} × size", shift / size),
                            message: format!("质心位移 {:.0} px", shift),
                        });
                    }
                    let lam = lam_of(measurement);
                    let prior_lam = lam_of(prior);
                    if prior_lam > 1e-6
                        && (lam / prior_lam - 1.0).abs() > lam_ratio
                    {
                        issues.push(QCIssue {
                            series: series_entry.name.clone(),
                            frame: frame_name.clone(),
                            vertebra: vertebra.to_string(),
                            kind: "lambda_jump".to_string(),
                            value: lam,
                            reference: format!("λ={:.3}", prior_lam),
                            message: format!(
                                "λ 跳变 {:.3}→{:.3}",
                                prior_lam, lam
                            ),
                        });
                    }
                }
                if let Some(edge_score) = measurement.edge_score {
                    if edge_score < edge_threshold {
                        issues.push(QCIssue {
                            series: series_entry.name.clone(),
                            frame: frame_name.clone(),
                            vertebra: vertebra.to_string(),
                            kind: "low_edge_score".to_string(),
                            value: edge_score,
                            reference: "edge 0.25".to_string(),
                            message: format!("边缘贴合低 {:.2}", edge_score),
                        });
                    }
                }
                previous.insert(vertebra.to_string(), measurement.clone());
            }
        }
    }
    Ok(issues)
}

/// Convenience wrapper accepting the normalized `QcIssue` threshold map from
/// `qc_settings::threshold_kwargs` (missing keys fall back to defaults).
pub fn scan_subject_qc_with_thresholds(
    root: &std::path::Path,
    series: Option<&str>,
    repeat: Option<&str>,
    thresholds: &BTreeMap<String, f64>,
) -> Result<Vec<QCIssue>, StoreError> {
    let defaults = qc_settings::threshold_kwargs(None);
    let get = |name: &str| -> f64 {
        thresholds
            .get(name)
            .copied()
            .unwrap_or_else(|| defaults.get(name).copied().unwrap_or(0.0))
    };
    scan_subject_qc(
        root,
        series,
        repeat,
        get("angle_threshold"),
        get("shift_ratio"),
        get("lam_ratio"),
        get("edge_threshold"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{FrameAnnotation, MissingRecord, Transform};
    use crate::session::Session;
    use serde_json::json;
    use tempfile::tempdir;

    fn measurement(
        angle: f64,
        cx: f64,
        cy: f64,
        lam: f64,
        sign: i32,
        edge: Option<f64>,
    ) -> Measurement {
        let contour = vec![
            [cx - 10.0, cy - 10.0],
            [cx + 10.0, cy - 10.0],
            [cx + 10.0, cy + 10.0],
            [cx - 10.0, cy + 10.0],
        ];
        let mut m = Measurement::new(
            "L3",
            contour,
            [cx, cy],
            angle,
            sign,
            400.0 * lam * lam,
        );
        m.transform = Some(Transform::new(cx, cy, lam, 0.0));
        m.edge_score = edge;
        m
    }

    fn subject_with_frames(root: &std::path::Path, frames: &[Measurement]) {
        let series = root.join("low");
        std::fs::create_dir_all(&series).unwrap();
        for index in 1..=frames.len() {
            std::fs::write(series.join(format!("f{index:04}.jpg")), b"x").unwrap();
        }
        let mut session = Session::new(root).unwrap();
        for (index, m) in frames.iter().enumerate() {
            let image = series.join(format!("f{:04}.jpg", index + 1));
            session.open_image(&image, 400, 300);
            session.add_measurement(m.clone()).unwrap();
        }
    }

    #[test]
    fn flags_all_five_kinds_and_matches_reference_fields() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("0001");
        let frames = vec![
            measurement(0.0, 100.0, 100.0, 1.0, 1, Some(0.8)),
            measurement(4.0, 102.0, 101.0, 1.02, 1, Some(0.7)),
            measurement(80.0, 180.0, 170.0, 1.8, -1, Some(0.1)),
        ];
        subject_with_frames(&root, &frames);

        let issues = scan_subject_qc(&root, None, None, 25.0, 0.35, 0.15, 0.25).unwrap();
        let kinds: std::collections::BTreeSet<&str> =
            issues.iter().map(|issue| issue.kind.as_str()).collect();
        for kind in [
            "angle_jump",
            "centroid_shift",
            "lambda_jump",
            "sign_flip",
            "low_edge_score",
        ] {
            assert!(kinds.contains(kind), "missing kind {kind}: {issues:?}");
        }

        let sign_flip = issues
            .iter()
            .find(|issue| issue.kind == "sign_flip")
            .unwrap();
        assert_eq!(sign_flip.series, "low");
        assert_eq!(sign_flip.frame, "f0003.jpg");
        assert_eq!(sign_flip.vertebra, "L3");
        assert_eq!(sign_flip.value, 180.0);
        assert_eq!(sign_flip.reference, "sign=1");
        assert_eq!(sign_flip.message, "方向 sign 与上一标注帧相反");

        let angle = issues
            .iter()
            .find(|issue| issue.kind == "angle_jump")
            .unwrap();
        // 80° wraps to -10° => 14° > 25? no; from 4° to 80° delta 76°. Wait:
        // wrap_deg(80 - 4) = 76 -> flagged. reference uses prior 4.0.
        assert!((angle.value - 76.0).abs() < 1e-9);
        assert_eq!(angle.reference, "+4.0°");
        assert_eq!(angle.message, "角度跳变 76.0°");

        let lambda = issues
            .iter()
            .find(|issue| issue.kind == "lambda_jump")
            .unwrap();
        assert!((lambda.value - 1.8).abs() < 1e-9);
        assert_eq!(lambda.reference, "λ=1.020");
        assert_eq!(lambda.message, "λ 跳变 1.020→1.800");

        let edge = issues
            .iter()
            .find(|issue| issue.kind == "low_edge_score")
            .unwrap();
        assert_eq!(edge.reference, "edge 0.25");
        assert_eq!(edge.message, "边缘贴合低 0.10");

        let value = issues[0].to_dict();
        assert!(value.get("series").is_some());
        assert_eq!(value.as_object().unwrap().len(), 7);
        assert_eq!(items(&value), vec![
            "frame",
            "kind",
            "message",
            "reference",
            "series",
            "value",
            "vertebra"
        ]);
    }

    fn items(value: &Value) -> Vec<&str> {
        // serde_json::Map is sorted; compare sorted key set for exact fields.
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        keys
    }

    #[test]
    fn thresholds_and_default_lam_without_transform() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("subject");
        let series = root.join("low");
        std::fs::create_dir_all(&series).unwrap();
        for index in 1..=2 {
            std::fs::write(series.join(format!("f{index}.jpg")), b"x").unwrap();
        }
        let mut first = Measurement::new(
            "L2",
            vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            [10.0, 10.0],
            0.0,
            1,
            100.0,
        );
        first.edge_score = Some(0.2);
        let mut second = first.clone();
        second.centroid = [40.0, 10.0];
        second.edge_score = Some(0.2);
        let mut session = Session::new(&root).unwrap();
        session.open_image(&series.join("f1.jpg"), 100, 100);
        session.add_measurement(first).unwrap();
        session.open_image(&series.join("f2.jpg"), 100, 100);
        session.add_measurement(second).unwrap();

        // Default lam = 1.0 when transform is absent => no lambda_jump.
        let issues = scan_subject_qc(&root, None, None, 25.0, 0.35, 0.15, 0.25).unwrap();
        let kinds: Vec<&str> = issues.iter().map(|i| i.kind.as_str()).collect();
        assert!(!kinds.contains(&"lambda_jump"));
        assert!(kinds.contains(&"centroid_shift"));
        assert_eq!(kinds.iter().filter(|k| **k == "low_edge_score").count(), 2);

        // Raise thresholds: shift ratio huge + edge threshold low => no issues.
        let issues = scan_subject_qc(&root, None, None, 120.0, 5.0, 2.0, 0.0).unwrap();
        assert!(issues.is_empty());
        // Series filter mismatch yields nothing; matching works.
        let issues =
            scan_subject_qc(&root, Some("other"), None, 25.0, 0.35, 0.15, 0.25).unwrap();
        assert!(issues.is_empty());
        let issues =
            scan_subject_qc(&root, Some("low"), None, 25.0, 0.35, 0.15, 0.25).unwrap();
        assert!(!issues.is_empty());
    }

    #[test]
    fn repeat_scan_direction_status_and_empty_frame_reset() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("subject");
        let series = root.join("low");
        std::fs::create_dir_all(&series).unwrap();
        for index in 1..=3 {
            std::fs::write(series.join(format!("f{index}.jpg")), b"x").unwrap();
        }
        let mut session = Session::new(&root).unwrap();
        // frame 1 & 2 repeats with big jump; frame 3 empty resets previous.
        let image1 = series.join("f1.jpg");
        let image2 = series.join("f2.jpg");
        let image3 = series.join("f3.jpg");
        session.open_repeat(&image1, "R1", 100, 100).unwrap();
        session
            .add_measurement(measurement(0.0, 100.0, 100.0, 1.0, 1, Some(0.9)))
            .unwrap();
        session.open_repeat(&image2, "R1", 100, 100).unwrap();
        session
            .add_measurement(measurement(80.0, 100.0, 100.0, 1.0, 1, Some(0.9)))
            .unwrap();
        session.open_repeat(&image3, "R1", 100, 100).unwrap();
        // empty repeat file: write explicit default frame to disk
        let repeat_path = session
            .store
            .repeat_path(&image3, "R1")
            .unwrap();
        let empty = FrameAnnotation::new("low/f3.jpg", 100, 100);
        std::fs::write(
            &repeat_path,
            serde_json::to_string(&empty.to_value()).unwrap(),
        )
        .unwrap();

        let issues =
            scan_subject_qc(&root, None, Some("R1"), 25.0, 0.35, 0.15, 0.25).unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].kind, "angle_jump");
        assert_eq!(issues[0].frame, "f2.jpg");

        // Missing repeat id on all frames => empty frames reset => no issues.
        let issues =
            scan_subject_qc(&root, None, Some("R9"), 25.0, 0.35, 0.15, 0.25).unwrap();
        assert!(issues.is_empty());
        // Invalid repeat id is an error.
        assert!(scan_subject_qc(&root, None, Some("bad/id"), 25.0, 0.35, 0.15, 0.25).is_err());

        // Non-measured direction suppresses angle/sign checks but keeps shift.
        let temp2 = tempdir().unwrap();
        let root2 = temp2.path().join("subject");
        let series2 = root2.join("low");
        std::fs::create_dir_all(&series2).unwrap();
        for index in 1..=2 {
            std::fs::write(series2.join(format!("f{index}.jpg")), b"x").unwrap();
        }
        let mut session2 = Session::new(&root2).unwrap();
        let mut m1 = measurement(0.0, 50.0, 50.0, 1.0, 1, None);
        m1.direction_status = "missing".to_string();
        let mut m2 = measurement(90.0, 50.0, 50.0, 1.0, -1, None);
        m2.direction_status = "missing".to_string();
        session2.open_image(&series2.join("f1.jpg"), 100, 100);
        session2.add_measurement(m1).unwrap();
        session2.open_image(&series2.join("f2.jpg"), 100, 100);
        session2.add_measurement(m2).unwrap();
        let issues = scan_subject_qc(&root2, None, None, 25.0, 0.35, 0.15, 0.25).unwrap();
        assert!(issues.is_empty(), "{issues:?}");

        // Missing vertebrae clear prior state: f1 measured, f2 missing L3,
        // f3 measured with a very different angle => no comparison with f1.
        let temp3 = tempdir().unwrap();
        let root3 = temp3.path().join("subject");
        let series3 = root3.join("low");
        std::fs::create_dir_all(&series3).unwrap();
        for index in 1..=3 {
            std::fs::write(series3.join(format!("f{index}.jpg")), b"x").unwrap();
        }
        let mut session3 = Session::new(&root3).unwrap();
        session3.open_image(&series3.join("f1.jpg"), 100, 100);
        session3
            .add_measurement(measurement(0.0, 50.0, 50.0, 1.0, 1, None))
            .unwrap();
        session3.open_image(&series3.join("f2.jpg"), 100, 100);
        let mut missing = MissingRecord::new("L3");
        missing.reason = "occluded".to_string();
        session3.mark_missing(missing).unwrap();
        session3.open_image(&series3.join("f3.jpg"), 100, 100);
        session3
            .add_measurement(measurement(80.0, 50.0, 50.0, 1.0, 1, None))
            .unwrap();
        let issues = scan_subject_qc(&root3, None, None, 25.0, 0.35, 0.15, 0.25).unwrap();
        assert!(
            !issues.iter().any(|i| i.kind == "angle_jump"),
            "missing frame must reset prior: {issues:?}"
        );
    }

    #[test]
    fn filters_with_qc_settings_key_trait() {
        let issues = vec![
            QCIssue {
                series: "s".into(),
                frame: "f.jpg".into(),
                vertebra: "L3".into(),
                kind: "angle_jump".into(),
                value: 30.0,
                reference: "+0.0°".into(),
                message: "m".into(),
            },
            QCIssue {
                series: "s".into(),
                frame: "g.jpg".into(),
                vertebra: "L3".into(),
                kind: "angle_jump".into(),
                value: 40.0,
                reference: "+0.0°".into(),
                message: "m".into(),
            },
        ];
        let ignored = vec![json!({
            "series": "s", "frame": "f.jpg", "vertebra": "L3", "kind": "angle_jump"
        })];
        let filtered = qc_settings::filter_issues(issues, &ignored);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].frame, "g.jpg");

        let thresholds = qc_settings::threshold_kwargs(Some(&json!({
            "angle_threshold": 30
        })));
        let temp = tempdir().unwrap();
        let root = temp.path().join("sub");
        subject_with_frames(
            &root,
            &[
                measurement(0.0, 100.0, 100.0, 1.0, 1, Some(0.9)),
                measurement(40.0, 100.0, 100.0, 1.0, 1, Some(0.9)),
            ],
        );
        let issues =
            scan_subject_qc_with_thresholds(&root, None, None, &thresholds).unwrap();
        assert!(issues.iter().any(|i| i.kind == "angle_jump"));
    }
}
