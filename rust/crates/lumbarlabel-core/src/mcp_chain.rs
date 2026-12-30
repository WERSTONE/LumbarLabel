//! Template-atlas based chain initialization proposals (read-only).
//!
//! Mirrors ``lumbarlabel/core/mcp_chain.py``.  Only templates are read; frame
//! annotations are never accessed, so this is safe in blind mode.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Map, Value};

use crate::geometry;
use crate::json_util::{get_field, json_f64, json_i64, py_i32, py_str, round4, round6};
use crate::mcp_candidates::{normalize_sign, normalize_transform, resolve_candidate};
use crate::mcp_data::{pick_template, resolve_frame, resolve_series, resolve_subject};
use crate::models::{Template, VERTEBRAE};
use crate::session::Session;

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

fn resolved_f64(resolved: &Value, key: &str) -> f64 {
    resolved
        .get(key)
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

fn resolved_sign(resolved: &Value) -> i32 {
    resolved
        .get("sign")
        .and_then(Value::as_i64)
        .unwrap_or(1) as i32
}

fn py_repr_string(value: &str) -> String {
    let has_single = value.contains('\'');
    let has_double = value.contains('"');
    let quote = if has_single && !has_double { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn opt_i32_from_json(value: &Value) -> Result<Option<i32>, String> {
    if value.is_null() {
        return Ok(None);
    }
    py_i32(value).map(Some)
}

/// Propose rough placements for all vertebrae from one confident seed vertebra.
#[allow(clippy::too_many_arguments)]
pub fn propose_chain_from_seed<S: AsRef<Path>>(
    subject: S,
    series_name: &str,
    frame: &str,
    vertebra: &str,
    candidate: Option<&Value>,
    cx: Option<f64>,
    cy: Option<f64>,
    lam: Option<f64>,
    phi_deg: Option<f64>,
    sign: Option<i32>,
    template_version: Option<i32>,
    template_source: Option<&str>,
    data_root: Option<&Path>,
) -> Result<Value, String> {
    if !VERTEBRAE.contains(&vertebra) {
        return Err(format!("unknown vertebra: {vertebra}"));
    }
    let root = resolve_subject(subject.as_ref(), data_root).map_err(|err| err.to_string())?;
    let entry = resolve_series(&root, series_name)?;
    let image_path = resolve_frame(&entry, frame)?;
    let session = Session::new(&root).map_err(|err| err.to_string())?;

    let mut template_version = template_version;
    let mut source_owned: Option<String> = template_source.map(str::to_string);
    if let Some(candidate_value) = candidate {
        if candidate_value.is_object() {
            if template_version.is_none() {
                if let Some(value) = get_field(candidate_value, "template_version") {
                    template_version = opt_i32_from_json(value)?;
                }
            }
            if source_owned.is_none() {
                if let Some(value) = get_field(candidate_value, "template_source") {
                    if !value.is_null() {
                        source_owned = Some(py_str(value));
                    }
                }
            }
        }
    }
    let seed_template = pick_template(
        &session,
        vertebra,
        template_version,
        source_owned.as_deref(),
    )?;

    let (seed_cx, seed_cy, seed_lam, seed_phi, seed_sign) = if let Some(candidate_value) = candidate
    {
        if !candidate_value.is_object() {
            return Err("candidate must be an object".to_string());
        }
        let mut seed_cand = candidate_value.clone();
        if let Some(map) = seed_cand.as_object_mut() {
            map.entry("vertebra".to_string())
                .or_insert_with(|| Value::String(vertebra.to_string()));
        }
        let resolved = resolve_candidate(
            &seed_cand,
            &seed_template,
            &format!("seed candidate ({vertebra})"),
        )?;
        (
            resolved_f64(&resolved, "cx"),
            resolved_f64(&resolved, "cy"),
            resolved_f64(&resolved, "lam"),
            resolved_f64(&resolved, "phi_deg"),
            resolved_sign(&resolved),
        )
    } else {
        for (name, value) in [
            ("cx", cx.is_some()),
            ("cy", cy.is_some()),
            ("lam", lam.is_some()),
            ("phi_deg", phi_deg.is_some()),
        ] {
            if !value {
                return Err(format!(
                    "provide candidate or explicit cx/cy/lam/phi_deg (missing {name})"
                ));
            }
        }
        let context = format!("seed ({vertebra})");
        let (cx_f, cy_f, lam_f, phi_f) = normalize_transform(
            cx.unwrap_or(0.0),
            cy.unwrap_or(0.0),
            lam.unwrap_or(1.0),
            phi_deg.unwrap_or(0.0),
            &context,
        )?;
        let sign_f = normalize_sign(sign, seed_template.endplate.sign, &context)?;
        (cx_f, cy_f, lam_f, phi_f, sign_f)
    };

    let phi_rad = seed_phi.to_radians();
    let (sin_phi, cos_phi) = phi_rad.sin_cos();
    let seed_center = seed_template.centroid_array();
    let source_image = seed_template.source_image.clone();
    let seed_version = seed_template.version;
    let mut candidates = Vec::new();
    let mut skipped = Vec::new();

    for level in VERTEBRAE {
        let variants = session.template_variants_for(level);
        let same_source: Vec<Template> = variants
            .into_iter()
            .filter(|item| item.source_image == source_image)
            .collect();
        if same_source.is_empty() {
            skipped.push(Value::String(level.to_string()));
            continue;
        }
        let template = same_source
            .iter()
            .find(|item| item.version == seed_version)
            .cloned()
            .unwrap_or_else(|| same_source[0].clone());
        let delta = [
            template.centroid[0] - seed_center[0],
            template.centroid[1] - seed_center[1],
        ];
        let target_delta = [
            (cos_phi * delta[0] - sin_phi * delta[1]) * seed_lam,
            (sin_phi * delta[0] + cos_phi * delta[1]) * seed_lam,
        ];
        let pred_cx = seed_cx + target_delta[0];
        let pred_cy = seed_cy + target_delta[1];
        let pred_angle = geometry::wrap_deg(template.endplate.angle_deg + seed_phi);
        let level_sign = if level == vertebra {
            seed_sign
        } else {
            template.endplate.sign
        };
        candidates.push(object_with(vec![
            ("vertebra", Value::String(level.to_string())),
            ("cx", json_f64(round4(pred_cx))),
            ("cy", json_f64(round4(pred_cy))),
            ("lam", json_f64(round6(seed_lam))),
            ("phi_deg", json_f64(round4(seed_phi))),
            ("angle_deg", json_f64(round4(pred_angle))),
            ("sign", json_i64(level_sign as i64)),
            (
                "template_version",
                json_i64(template.version as i64),
            ),
            (
                "template_source",
                Value::String(template.source_image.clone()),
            ),
            ("input_mode", Value::String("chain_seed".to_string())),
            ("is_seed", Value::Bool(level == vertebra)),
        ]));
    }

    Ok(object_with(vec![
        ("found", Value::Bool(!candidates.is_empty())),
        ("subject", Value::String(file_name_of(&root))),
        ("series", Value::String(entry.name.clone())),
        ("frame", Value::String(file_name_of(&image_path))),
        ("seed_vertebra", Value::String(vertebra.to_string())),
        ("source_image", Value::String(source_image)),
        ("candidates", Value::Array(candidates)),
        ("skipped", Value::Array(skipped)),
        (
            "note",
            Value::String(
                "proposed by mapping template atlas geometry through the seed transform; relative layout is preserved but posture/angles may differ — render and visually adjust every vertebra before saving".to_string(),
            ),
        ),
    ]))
}

fn propose_chain_from_seeds_slice<S: AsRef<Path>>(
    subject: S,
    series_name: &str,
    frame: &str,
    seeds: &[Value],
    template_version: Option<i32>,
    template_source: Option<&str>,
    data_root: Option<&Path>,
) -> Result<Value, String> {
    if seeds.is_empty() {
        return Err("seeds must not be empty".to_string());
    }
    let root = resolve_subject(subject.as_ref(), data_root).map_err(|err| err.to_string())?;
    let entry = resolve_series(&root, series_name)?;
    let image_path = resolve_frame(&entry, frame)?;
    let session = Session::new(&root).map_err(|err| err.to_string())?;

    let mut resolved_seeds: Vec<(String, Value, Template)> = Vec::new();
    for (index, seed) in seeds.iter().enumerate() {
        if !seed.is_object() {
            return Err(format!("seed {index} must be an object"));
        }
        let level = match get_field(seed, "vertebra") {
            Some(value) => py_str(value),
            None => String::new(),
        };
        if !VERTEBRAE.contains(&level.as_str()) {
            return Err(format!(
                "seed {index} has invalid vertebra: {}",
                py_repr_string(&level)
            ));
        }
        let seed_map = seed.as_object().unwrap();
        let seed_version: Option<i32> = match seed_map.get("template_version") {
            None => template_version,
            Some(value) => opt_i32_from_json(value)?,
        };
        let seed_source: Option<String> = match seed_map.get("template_source") {
            None => template_source.map(str::to_string),
            Some(Value::Null) => None,
            Some(value) => Some(py_str(value)),
        };
        let template = pick_template(
            &session,
            &level,
            seed_version,
            seed_source.as_deref(),
        )?;
        let resolved = resolve_candidate(
            seed,
            &template,
            &format!("seed {index} ({level})"),
        )?;
        resolved_seeds.push((level, resolved, template));
    }
    if resolved_seeds.is_empty() {
        return Err("no usable seeds".to_string());
    }
    let source_image = resolved_seeds[0].2.source_image.clone();
    let source_version = resolved_seeds[0].2.version;
    resolved_seeds.retain(|(_, _, template)| template.source_image == source_image);
    if resolved_seeds.is_empty() {
        return Err("seeds must share the same template source_image".to_string());
    }

    let source_pts: Vec<[f64; 2]> = resolved_seeds
        .iter()
        .map(|(_, _, template)| template.centroid)
        .collect();
    let target_pts: Vec<[f64; 2]> = resolved_seeds
        .iter()
        .map(|(_, resolved, _)| {
            [
                resolved_f64(resolved, "cx"),
                resolved_f64(resolved, "cy"),
            ]
        })
        .collect();

    let (map_center, scale_fit): (Box<dyn Fn([f64; 2]) -> [f64; 2]>, f64) =
        if resolved_seeds.len() >= 2 {
            let count = source_pts.len() as f64;
            let src_c = [
                source_pts.iter().map(|p| p[0]).sum::<f64>() / count,
                source_pts.iter().map(|p| p[1]).sum::<f64>() / count,
            ];
            let dst_c = [
                target_pts.iter().map(|p| p[0]).sum::<f64>() / count,
                target_pts.iter().map(|p| p[1]).sum::<f64>() / count,
            ];
            let mut denominator = 0.0;
            let mut a_num = 0.0;
            let mut b_num = 0.0;
            for (src, dst) in source_pts.iter().zip(target_pts.iter()) {
                let sx = src[0] - src_c[0];
                let sy = src[1] - src_c[1];
                let dx = dst[0] - dst_c[0];
                let dy = dst[1] - dst_c[1];
                denominator += sx * sx + sy * sy;
                a_num += sx * dx + sy * dy;
                b_num += sx * dy - sy * dx;
            }
            if denominator < 1e-9 {
                return Err("seed template centroids are degenerate".to_string());
            }
            let a = a_num / denominator;
            let b = b_num / denominator;
            let fit_rot = [[a, -b], [b, a]];
            let map_center = move |point: [f64; 2]| -> [f64; 2] {
                let delta = [point[0] - src_c[0], point[1] - src_c[1]];
                [
                    fit_rot[0][0] * delta[0] + fit_rot[0][1] * delta[1] + dst_c[0],
                    fit_rot[1][0] * delta[0] + fit_rot[1][1] * delta[1] + dst_c[1],
                ]
            };
            (Box::new(map_center), a.hypot(b))
        } else {
            let (_, resolved, template) = &resolved_seeds[0];
            let seed_c = template.centroid;
            let target_c = [
                resolved_f64(resolved, "cx"),
                resolved_f64(resolved, "cy"),
            ];
            let phi_rad = resolved_f64(resolved, "phi_deg").to_radians();
            let (sin_phi, cos_phi) = phi_rad.sin_cos();
            let seed_lam = resolved_f64(resolved, "lam");
            let rot = [
                [cos_phi * seed_lam, -sin_phi * seed_lam],
                [sin_phi * seed_lam, cos_phi * seed_lam],
            ];
            let map_center = move |point: [f64; 2]| -> [f64; 2] {
                let delta = [point[0] - seed_c[0], point[1] - seed_c[1]];
                [
                    rot[0][0] * delta[0] + rot[0][1] * delta[1] + target_c[0],
                    rot[1][0] * delta[0] + rot[1][1] * delta[1] + target_c[1],
                ]
            };
            (Box::new(map_center), seed_lam)
        };

    let seed_levels: Vec<f64> = resolved_seeds
        .iter()
        .map(|(level, _, _)| {
            VERTEBRAE
                .iter()
                .position(|item| item == level)
                .unwrap_or(0) as f64
        })
        .collect();
    let seed_phis: Vec<f64> = resolved_seeds
        .iter()
        .map(|(_, resolved, _)| resolved_f64(resolved, "phi_deg"))
        .collect();
    let unique_seed_levels: BTreeSet<usize> = resolved_seeds
        .iter()
        .map(|(level, _, _)| {
            VERTEBRAE
                .iter()
                .position(|item| item == level)
                .unwrap_or(0)
        })
        .collect();
    let predict_phi: Box<dyn Fn(&str) -> f64> = if unique_seed_levels.len() >= 2 {
        let count = seed_levels.len() as f64;
        let mean_x = seed_levels.iter().sum::<f64>() / count;
        let mean_y = seed_phis.iter().sum::<f64>() / count;
        let mut num = 0.0;
        let mut den = 0.0;
        for (x, y) in seed_levels.iter().zip(seed_phis.iter()) {
            let dx = x - mean_x;
            num += dx * (y - mean_y);
            den += dx * dx;
        }
        let slope = if den.abs() < 1e-15 { 0.0 } else { num / den };
        let intercept = mean_y - slope * mean_x;
        Box::new(move |level: &str| -> f64 {
            let level_index = VERTEBRAE
                .iter()
                .position(|item| *item == level)
                .unwrap_or(0) as f64;
            geometry::wrap_deg(slope * level_index + intercept)
        })
    } else {
        let constant_phi = seed_phis.iter().sum::<f64>() / seed_phis.len() as f64;
        Box::new(move |_level: &str| -> f64 { constant_phi })
    };

    let mut seed_by_level: BTreeMap<String, Value> = BTreeMap::new();
    for (level, resolved, _) in &resolved_seeds {
        seed_by_level.insert(level.clone(), resolved.clone());
    }

    let mut candidates = Vec::new();
    let mut skipped = Vec::new();
    for level in VERTEBRAE {
        let variants = session.template_variants_for(level);
        let same_source: Vec<Template> = variants
            .into_iter()
            .filter(|item| item.source_image == source_image)
            .collect();
        if same_source.is_empty() {
            skipped.push(Value::String(level.to_string()));
            continue;
        }
        let template = same_source
            .iter()
            .find(|item| item.version == source_version)
            .cloned()
            .unwrap_or_else(|| same_source[0].clone());
        if let Some(seed) = seed_by_level.get(level) {
            let seed_cx = resolved_f64(seed, "cx");
            let seed_cy = resolved_f64(seed, "cy");
            let seed_lam = resolved_f64(seed, "lam");
            let seed_phi = resolved_f64(seed, "phi_deg");
            let seed_sign = resolved_sign(seed);
            let angle = geometry::wrap_deg(template.endplate.angle_deg + seed_phi);
            candidates.push(object_with(vec![
                ("vertebra", Value::String(level.to_string())),
                ("cx", json_f64(round4(seed_cx))),
                ("cy", json_f64(round4(seed_cy))),
                ("lam", json_f64(round6(seed_lam))),
                ("phi_deg", json_f64(round4(seed_phi))),
                ("angle_deg", json_f64(round4(angle))),
                ("sign", json_i64(seed_sign as i64)),
                (
                    "template_version",
                    json_i64(template.version as i64),
                ),
                (
                    "template_source",
                    Value::String(template.source_image.clone()),
                ),
                ("input_mode", Value::String("chain_seed".to_string())),
                ("is_seed", Value::Bool(true)),
            ]));
            continue;
        }
        let center = map_center(template.centroid);
        let phi_deg = predict_phi(level);
        let angle = geometry::wrap_deg(template.endplate.angle_deg + phi_deg);
        candidates.push(object_with(vec![
            ("vertebra", Value::String(level.to_string())),
            ("cx", json_f64(round4(center[0]))),
            ("cy", json_f64(round4(center[1]))),
            ("lam", json_f64(round6(scale_fit))),
            ("phi_deg", json_f64(round4(phi_deg))),
            ("angle_deg", json_f64(round4(angle))),
            ("sign", json_i64(template.endplate.sign as i64)),
            (
                "template_version",
                json_i64(template.version as i64),
            ),
            (
                "template_source",
                Value::String(template.source_image.clone()),
            ),
            ("input_mode", Value::String("chain_seeds".to_string())),
            ("is_seed", Value::Bool(false)),
        ]));
    }

    let seed_levels_out: Vec<Value> = resolved_seeds
        .iter()
        .map(|(level, _, _)| Value::String(level.clone()))
        .collect();

    Ok(object_with(vec![
        ("found", Value::Bool(!candidates.is_empty())),
        ("subject", Value::String(file_name_of(&root))),
        ("series", Value::String(entry.name.clone())),
        ("frame", Value::String(file_name_of(&image_path))),
        ("source_image", Value::String(source_image)),
        ("seeds", Value::Array(seed_levels_out)),
        ("candidates", Value::Array(candidates)),
        ("skipped", Value::Array(skipped)),
        (
            "note",
            Value::String(
                "proposed by fitting template atlas coordinates to >=2 seed placements and a linear angle trend; posture is non-rigid — render and refine every vertebra".to_string(),
            ),
        ),
    ]))
}

/// Propose rough placements for all vertebrae from two or more seed candidates.
pub fn propose_chain_from_seeds<S: AsRef<Path>>(
    subject: S,
    series_name: &str,
    frame: &str,
    seeds: &[Value],
    template_version: Option<i32>,
    template_source: Option<&str>,
    data_root: Option<&Path>,
) -> Result<Value, String> {
    propose_chain_from_seeds_slice(
        subject,
        series_name,
        frame,
        seeds,
        template_version,
        template_source,
        data_root,
    )
}

/// Convenience wrapper accepting a JSON array for `seeds`.
pub fn propose_chain_from_seeds_value<S: AsRef<Path>>(
    subject: S,
    series_name: &str,
    frame: &str,
    seeds: &Value,
    template_version: Option<i32>,
    template_source: Option<&str>,
    data_root: Option<&Path>,
) -> Result<Value, String> {
    let items = seeds
        .as_array()
        .ok_or_else(|| "seeds must be a list of objects".to_string())?;
    propose_chain_from_seeds_slice(
        subject,
        series_name,
        frame,
        items,
        template_version,
        template_source,
        data_root,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Template;
    use serde_json::json;

    fn write_fake_image(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, b"fake").unwrap();
    }

    fn make_subject() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("S01");
        write_fake_image(&root.join("低剂量X线序列").join("f0001.jpg"));
        write_fake_image(&root.join("高剂量X线").join("R01.jpg"));
        (dir, root)
    }

    fn square_contour(offset_y: f64) -> Vec<[f64; 2]> {
        vec![
            [20.0, 20.0 + offset_y],
            [70.0, 20.0 + offset_y],
            [70.0, 80.0 + offset_y],
            [20.0, 80.0 + offset_y],
        ]
    }

    fn save_template(
        root: &Path,
        vertebra: &str,
        source: &str,
        offset_y: f64,
    ) -> Template {
        let mut session = Session::new(root).unwrap();
        let mut template = Template::build(
            vertebra,
            &square_contour(offset_y),
            &[0, 1],
            source,
            -1,
            2.0,
        )
        .unwrap();
        session.save_template(&mut template).unwrap();
        template
    }

    #[test]
    fn chain_from_seed_maps_template_relative_geometry() {
        let (dir, root) = make_subject();
        let data_root = dir.path();
        save_template(&root, "L3", "高剂量X线/R01.jpg", 0.0);
        save_template(&root, "L4", "高剂量X线/R01.jpg", 0.0);
        let result = propose_chain_from_seed(
            &root,
            "low_dose",
            "f0001",
            "L3",
            None,
            Some(120.0),
            Some(100.0),
            Some(1.5),
            Some(90.0),
            None,
            Some(1),
            None,
            Some(data_root),
        )
        .unwrap();
        assert_eq!(result["found"], json!(true));
        let by_vertebra: BTreeMap<String, &Value> = result["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["vertebra"].as_str().unwrap().to_string(),
                    item,
                )
            })
            .collect();
        assert_eq!(by_vertebra.len(), 2);
        assert_eq!(by_vertebra["L3"]["cx"], json!(120.0));
        assert_eq!(by_vertebra["L3"]["cy"], json!(100.0));
        assert_eq!(by_vertebra["L4"]["cx"], json!(120.0));
        assert_eq!(by_vertebra["L4"]["cy"], json!(100.0));
        assert_eq!(by_vertebra["L4"]["phi_deg"], json!(90.0));
        assert_eq!(by_vertebra["L4"]["input_mode"], json!("chain_seed"));
        assert_eq!(by_vertebra["L3"]["is_seed"], json!(true));
        assert_eq!(result["skipped"], json!(["L1", "L2", "L5", "S1"]));
        assert_eq!(result["seed_vertebra"], json!("L3"));
        assert_eq!(result["source_image"], json!("高剂量X线/R01.jpg"));

        save_template(&root, "L3", "高剂量X线/R02.jpg", 0.0);
        let via_candidate = propose_chain_from_seed(
            &root,
            "low_dose",
            "f0001",
            "L3",
            Some(&json!({
                "vertebra": "L3",
                "cx": 120,
                "cy": 100,
                "lam": 1.5,
                "phi_deg": 90.0,
                "template_version": 1,
                "template_source": "高剂量X线/R01.jpg"
            })),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(data_root),
        )
        .unwrap();
        assert_eq!(via_candidate["found"], json!(true));
        assert_eq!(
            via_candidate["source_image"],
            json!("高剂量X线/R01.jpg")
        );
        // Template selection runs before explicit-parameter validation.
        assert!(propose_chain_from_seed(
            &root,
            "low_dose",
            "f0001",
            "L3",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(data_root),
        )
        .unwrap_err()
        .contains("multiple template variants"));
        assert_eq!(
            propose_chain_from_seed(
                &root,
                "low_dose",
                "f0001",
                "L3",
                None,
                None,
                None,
                None,
                None,
                None,
                Some(1),
                None,
                Some(data_root),
            )
            .unwrap_err(),
            "provide candidate or explicit cx/cy/lam/phi_deg (missing cx)"
        );
    }

    #[test]
    fn chain_from_seeds_fits_similarity_and_linear_angle_trend() {
        let (dir, root) = make_subject();
        let data_root = dir.path();
        let l3 = save_template(&root, "L3", "高剂量X线/R01.jpg", 0.0);
        let l4 = save_template(&root, "L4", "高剂量X线/R01.jpg", 60.0);
        let l5 = save_template(&root, "L5", "高剂量X线/R01.jpg", 120.0);
        let seeds = vec![
            json!({
                "vertebra": "L3",
                "cx": 100,
                "cy": 100,
                "lam": 1.0,
                "phi_deg": 0.0,
                "template_version": l3.version
            }),
            json!({
                "vertebra": "L4",
                "cx": 100,
                "cy": 160,
                "lam": 1.0,
                "phi_deg": 10.0,
                "template_version": l4.version
            }),
        ];
        let chain = propose_chain_from_seeds(
            &root,
            "low_dose",
            "f0001",
            &seeds,
            None,
            None,
            Some(data_root),
        )
        .unwrap();
        let by_vertebra: BTreeMap<String, &Value> = chain["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["vertebra"].as_str().unwrap().to_string(),
                    item,
                )
            })
            .collect();
        assert_eq!(by_vertebra.len(), 3);
        assert_eq!(by_vertebra["L3"]["is_seed"], json!(true));
        assert_eq!(by_vertebra["L4"]["is_seed"], json!(true));
        assert_eq!(by_vertebra["L5"]["cx"], json!(100.0));
        assert!((by_vertebra["L5"]["cy"].as_f64().unwrap() - 220.0).abs() < 1e-3);
        assert!(
            (by_vertebra["L5"]["phi_deg"].as_f64().unwrap() - 20.0).abs() < 1e-3
        );
        assert_eq!(by_vertebra["L5"]["input_mode"], json!("chain_seeds"));
        assert_eq!(by_vertebra["L5"]["is_seed"], json!(false));
        assert_eq!(chain["seeds"], json!(["L3", "L4"]));
        assert_eq!(chain["skipped"], json!(["L1", "L2", "S1"]));
        assert_eq!(l3.version, 1);
        assert_eq!(l4.version, 1);
        assert_eq!(l5.version, 1);

        assert_eq!(
            propose_chain_from_seeds(
                &root,
                "low_dose",
                "f0001",
                &[],
                None,
                None,
                Some(data_root)
            )
            .unwrap_err(),
            "seeds must not be empty"
        );
        assert_eq!(
            propose_chain_from_seeds(
                &root,
                "low_dose",
                "f0001",
                &[json!({"vertebra": "XX"})],
                None,
                None,
                Some(data_root)
            )
            .unwrap_err(),
            "seed 0 has invalid vertebra: 'XX'"
        );
        assert_eq!(
            propose_chain_from_seeds(
                &root,
                "low_dose",
                "f0001",
                &[json!("bad")],
                None,
                None,
                Some(data_root)
            )
            .unwrap_err(),
            "seed 0 must be an object"
        );
    }
}
