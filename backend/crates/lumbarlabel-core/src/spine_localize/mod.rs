//! Deterministic global lumbar vertebra localization (port of prototype B).
//!
//! The algorithm only uses the target image pixels, the active template
//! geometry and the template source-image dimensions. It never reads frame
//! annotations or ground-truth coordinates.
//!
//! Pipeline:
//! 1. Grayscale preprocessing (Gaussian, CLAHE, Sobel, saturated gradient).
//! 2. Body mask + Euclidean distance transform gating + automatic polarity.
//! 3. Multi-scale / multi-angle global contour gradient matching (coarse).
//! 4. Spatial/orientation NMS + weak source-frame framing prior.
//! 5. Chain DP over L1..S1 allowing missing levels.
//! 6. Full-resolution bounded Powell refinement (independent + 2 joint passes).
//! 7. Optional overlay preview PNG.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Instant;

use serde_json::{json, Map, Value};

use crate::geometry;
use crate::imaging::load_gray;
use crate::json_util::{json_f64, json_f64_opt, json_i64, round4, round6};
use crate::mcp_data::{resolve_frame, resolve_series, resolve_subject};
use crate::models::{Template, VERTEBRAE};
use crate::session::Session;

mod candidates;
mod chain;
mod geom;
mod params;
mod preprocess;
mod preview;
mod refine;
mod s1;
#[cfg(test)]
mod tests;

use candidates::{generate_level_candidates, CoarseCand};
use chain::build_and_rank_chains;
use geom::{build_level_geoms, resolve_source_dimensions, LevelGeom};
use params::Params;
use preprocess::{body_region, resize_area, sobel_normalized_preprocess};
use preview::render_preview;
use refine::{refine_selected, RefinedPlacement};
use s1::run_s1_specialized;

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Options for [`locate_vertebrae`].
#[derive(Debug, Clone)]
pub struct LocateOptions {
    /// Only return / need these vertebrae (the full chain is still used for
    /// detection). `None` returns every available template level.
    pub vertebrae: Option<Vec<String>>,
    /// Whether to include per-level alternative candidates.
    pub include_alternatives: bool,
    /// Maximum number of alternatives per level (default 5).
    pub max_alternatives: usize,
}

impl Default for LocateOptions {
    fn default() -> Self {
        Self {
            vertebrae: None,
            include_alternatives: false,
            max_alternatives: 5,
        }
    }
}

/// Deterministic global localization for one subject/series/frame.
pub fn locate_vertebrae(
    subject_name: &str,
    series_name: &str,
    frame_name: &str,
    data_root: Option<&Path>,
    options: &LocateOptions,
    output_path: Option<&Path>,
) -> Result<Value, String> {
    let started = Instant::now();
    if let Some(levels) = &options.vertebrae {
        for level in levels {
            if !VERTEBRAE.contains(&level.as_str()) {
                return Err(format!("unknown vertebra: {level}"));
            }
        }
    }
    let root = resolve_subject(subject_name, data_root).map_err(|err| err.to_string())?;
    let entry = resolve_series(&root, series_name)?;
    let image_path = resolve_frame(&entry, frame_name)?;

    let gray_array = load_gray(&image_path)?;
    let (h, w) = gray_array.dim();
    if h == 0 || w == 0 {
        return Err("image has zero size".to_string());
    }
    let gray: Vec<f32> = gray_array.iter().copied().collect();

    let session = Session::new(&root).map_err(|err| err.to_string())?;
    let mut warnings: Vec<String> = Vec::new();
    let mut templates: BTreeMap<String, Template> = BTreeMap::new();
    for level in VERTEBRAE {
        if let Some(template) = session.template(level) {
            templates.insert(level.to_string(), template.clone());
        }
    }
    if templates.is_empty() {
        return Err(format!(
            "对象 {} 没有可用模板",
            root.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        ));
    }

    // Source image dimensions for the scale hint lam0 = target_h / source_h.
    let first_source = VERTEBRAE
        .iter()
        .find_map(|level| templates.get(*level).map(|t| t.source_image.clone()))
        .unwrap_or_default();
    let source_size = resolve_source_dimensions(&root, &first_source);
    let source_h = match source_size {
        Some((_sw, sh)) if sh > 0 => sh as f64,
        _ => {
            warnings.push(format!(
                "模板源图 '{}' 尺寸不可用，假设源图高度 2874",
                first_source
            ));
            2874.0
        }
    };

    let geoms = build_level_geoms(&templates, source_h, &mut warnings);
    let outcome = run_core(
        &gray,
        w,
        h,
        &geoms,
        source_h,
        &mut warnings,
        options,
    )?;

    // Filter requested vertices.
    let wanted: Option<BTreeSet<String>> = options.vertebrae.as_ref().map(|items| {
        items
            .iter()
            .map(|item| item.to_string())
            .collect::<BTreeSet<_>>()
    });
    let is_wanted = |level: &str| match &wanted {
        Some(set) => set.contains(level),
        None => true,
    };

    // Add warnings for missing requested levels.
    if let Some(set) = &wanted {
        for level in VERTEBRAE {
            if set.contains(level) && !outcome.selected.contains_key(level) {
                let already = warnings
                    .iter()
                    .any(|w| w.starts_with(&format!("{level}:")));
                if !already {
                    warnings.push(format!(
                        "{level}: 未选出候选（缺少模板、位于视野外或证据不足）"
                    ));
                }
            }
        }
    }

    let mut candidates_json: Vec<Value> = Vec::new();
    for level in VERTEBRAE {
        if !is_wanted(level) {
            continue;
        }
        let Some(geom) = geoms.get(level) else {
            continue;
        };
        let Some(placement) = outcome.selected.get(level) else {
            continue;
        };
        candidates_json.push(placement_to_value(level, geom, placement));
    }

    let mut alternatives_json = Map::new();
    if options.include_alternatives {
        let max_alts = options.max_alternatives;
        for level in VERTEBRAE {
            if !is_wanted(level) {
                continue;
            }
            let Some(geom) = geoms.get(level) else {
                continue;
            };
            let mut rows: Vec<Value> = Vec::new();
            if max_alts > 0 {
                if let Some(pool) = outcome.pools.get(level) {
                    let selected_coarse = outcome.selected_coarse.get(level);
                    for cand in pool {
                        if rows.len() >= max_alts {
                            break;
                        }
                        if let Some(sel) = selected_coarse {
                            if cand.x == sel.x
                                && cand.y == sel.y
                                && cand.lam == sel.lam
                                && cand.phi == sel.phi
                            {
                                continue;
                            }
                        }
                        rows.push(coarse_to_value(level, geom, cand));
                    }
                }
            }
            alternatives_json.insert(level.to_string(), Value::Array(rows));
        }
    }

    // Optional preview overlay.
    if let Some(path) = output_path {
        let filtered: Vec<(&str, &LevelGeom, &RefinedPlacement)> = VERTEBRAE
            .iter()
            .filter(|level| is_wanted(level))
            .filter_map(|level| {
                let geom = geoms.get(*level)?;
                let placement = outcome.selected.get(*level)?;
                Some((*level, geom, placement))
            })
            .collect();
        render_preview(&gray, w, h, &filtered, path)?;
    }

    let template_version = geoms
        .values()
        .next()
        .map(|geom| geom.version)
        .unwrap_or(1);
    let template_source = geoms
        .values()
        .next()
        .map(|geom| geom.source_image.clone())
        .unwrap_or_default();

    let elapsed_ms = started.elapsed().as_millis() as u64;

    let mut root_map = Map::new();
    root_map.insert("ok".to_string(), Value::Bool(true));
    root_map.insert(
        "subject".to_string(),
        Value::String(
            root.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ),
    );
    root_map.insert("series".to_string(), Value::String(entry.name.clone()));
    root_map.insert(
        "frame".to_string(),
        Value::String(
            image_path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| frame_name.to_string()),
        ),
    );
    root_map.insert(
        "image_size".to_string(),
        Value::Array(vec![json_i64(w as i64), json_i64(h as i64)]),
    );
    root_map.insert(
        "polarity".to_string(),
        json_i64(outcome.polarity as i64),
    );
    root_map.insert("elapsed_ms".to_string(), json_i64(elapsed_ms as i64));
    root_map.insert(
        "template_version".to_string(),
        json_i64(template_version as i64),
    );
    root_map.insert(
        "template_source".to_string(),
        Value::String(template_source),
    );
    root_map.insert("candidates".to_string(), Value::Array(candidates_json));
    root_map.insert(
        "alternatives".to_string(),
        Value::Object(alternatives_json),
    );
    if let Some(anchor) = &outcome.level_anchor {
        root_map.insert("level_anchor".to_string(), anchor.clone());
    }
    if let Some(conf) = outcome.offset_confidence {
        root_map.insert("offset_confidence".to_string(), json_f64(round4(conf)));
    }
    if let Some(s1) = &outcome.s1_classification {
        root_map.insert("s1_classification".to_string(), s1.clone());
    }
    root_map.insert(
        "warnings".to_string(),
        Value::Array(
            warnings
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
    );
    Ok(Value::Object(root_map))
}

struct CoreOutcome {
    polarity: i32,
    #[allow(dead_code)]
    lam0: f64,
    #[allow(dead_code)]
    scale: f64,
    #[allow(dead_code)]
    ds: usize,
    selected: BTreeMap<String, RefinedPlacement>,
    selected_coarse: BTreeMap<String, CoarseCand>,
    pools: BTreeMap<String, Vec<CoarseCand>>,
    level_anchor: Option<Value>,
    offset_confidence: Option<f64>,
    s1_classification: Option<Value>,
}

// ---------------------------------------------------------------------------
// Core pipeline
// ---------------------------------------------------------------------------

fn run_core(
    gray: &[f32],
    w: usize,
    h: usize,
    geoms: &BTreeMap<String, LevelGeom>,
    source_h: f64,
    warnings: &mut Vec<String>,
    _options: &LocateOptions,
) -> Result<CoreOutcome, String> {
    let params = Params::default();
    if geoms.is_empty() {
        return Err("no usable templates".to_string());
    }
    if source_h <= 0.0 || !source_h.is_finite() {
        return Err("invalid template source image height".to_string());
    }
    let lam0 = h as f64 / source_h;
    let scale = lam0 / (958.0 / 2874.0);
    let ds_calc = (lam0 * 320.0 / 32.0).round_ties_even() as i64;
    let ds = ds_calc.max(1) as usize;
    if w < ds + 2 || h < ds + 2 {
        return Err(format!(
            "image {}x{} is too small for downsampling factor {}",
            w, h, ds
        ));
    }

    let sigma = params.sigma0 * scale;
    let (gx, gy) = sobel_normalized_preprocess(gray, w, h, sigma, &params);
    let body = body_region(gray, w, h);

    // Polarity from body mean versus background mode.
    let mut body_sum = 0.0f64;
    let mut body_count = 0usize;
    for (i, &v) in gray.iter().enumerate() {
        if body.mask[i] {
            body_sum += v as f64;
            body_count += 1;
        }
    }
    let body_mean = if body_count > 0 {
        body_sum / body_count as f64
    } else {
        gray.iter().map(|&v| v as f64).sum::<f64>() / (w * h) as f64
    };
    let polarity = if body_mean < body.bg as f64 { 1 } else { -1 };
    let pol_f = polarity as f32;
    let pol_f64 = polarity as f64;

    let dw = w / ds;
    let dh = h / ds;
    let gxd = resize_area(&gx, w, h, dw, dh);
    let gyd = resize_area(&gy, w, h, dw, dh);
    let dtc = resize_area(&body.dt, w, h, dw, dh);

    // Generate coarse candidates per level. Levels are independent, so run
    // them in parallel while preserving deterministic result order.
    let geom_list: Vec<&LevelGeom> = VERTEBRAE
        .iter()
        .filter_map(|level| geoms.get(*level))
        .collect();
    let generated: Vec<(String, Vec<CoarseCand>, Vec<CoarseCand>)> =
        std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for geom in geom_list.iter() {
            let gxd_ref = &gxd;
            let gyd_ref = &gyd;
            let dtc_ref = &dtc;
            let params_ref = &params;
            handles.push(scope.spawn(move || {
                let (cands, legacy) = generate_level_candidates(
                    geom,
                    gxd_ref,
                    gyd_ref,
                    dtc_ref,
                    dw,
                    dh,
                    ds,
                    lam0,
                    pol_f,
                    h,
                    params_ref,
                );
                (geom.level.clone(), cands, legacy)
            }));
        }
        handles
            .into_iter()
            .map(|handle| handle.join().expect("candidate generation thread panicked"))
            .collect()
    });
    let mut pools: BTreeMap<String, Vec<CoarseCand>> = BTreeMap::new();
    let mut legacy_pools: BTreeMap<String, Vec<CoarseCand>> = BTreeMap::new();
    for (level, cands, legacy) in generated {
        pools.insert(level.clone(), cands);
        legacy_pools.insert(level, legacy);
    }

    // Diagnostics on candidate pools.
    for level in VERTEBRAE {
        if geoms.contains_key(level) {
            let count = pools.get(level).map(|p| p.len()).unwrap_or(0);
            if count == 0 {
                warnings.push(format!(
                    "{level}: 没有候选通过轮廓/体部掩模筛选"
                ));
            }
        }
    }

    let ranked = build_and_rank_chains(
        geoms,
        &pools,
        &legacy_pools,
        &params,
        &gx,
        &gy,
        w,
        h,
        &body.mask,
        &body.dt,
        lam0,
    );
    let level_anchor;
    let offset_confidence;
    let mut top_selected: BTreeMap<String, CoarseCand> = BTreeMap::new();
    if !ranked.is_empty() {
        top_selected = ranked[0].selected.clone();
        let top = &ranked[0];
        for level in VERTEBRAE {
            if geoms.contains_key(level)
                && !top.selected.contains_key(level)
                && pools.get(level).map(|p| !p.is_empty()).unwrap_or(false)
            {
                warnings.push(format!(
                    "{level}: 存在候选但链式约束未选中该层（可能视野外或证据不足）"
                ));
            }
        }
        if !top.features.has_l1 {
            warnings.push("missing_L1".to_string());
        }
        if !top.features.has_l2 {
            warnings.push("missing_L2".to_string());
        }
        if !top.features.has_l5 {
            warnings.push("missing_L5".to_string());
        }
        if top.features.rib_anchor.is_none() {
            warnings.push("rib_cue_unavailable".to_string());
        }
        if top.chain_conf < 0.5 {
            warnings.push("low_confidence".to_string());
        }
        let mut alt_values: Vec<Value> = Vec::new();
        for ch in ranked.iter().skip(1).take(4) {
            let levels: Vec<Value> = ch
                .selected
                .keys()
                .map(|lv| Value::String(lv.clone()))
                .collect();
            alt_values.push(json!({
                "rank": ch.rank,
                "shift_vs_top_levels": ch.shift_vs_top_levels,
                "score": round6(ch.anatomy_score),
                "confidence": round4(ch.chain_conf),
                "dp_shift_center": round4(ch.dp_shift_center),
                "levels": levels,
                "rib_anchor": json_f64_opt(ch.features.rib_anchor),
                "unary_mean": round6(ch.features.unary_mean),
                "missing_lumbar_visible": ch.features.missing_lumbar_visible,
                "source_prior": ch.source_prior,
            }));
        }
        let top_levels: Vec<Value> = top
            .selected
            .keys()
            .map(|lv| Value::String(lv.clone()))
            .collect();
        level_anchor = Some(json!({
            "score": round6(top.anatomy_score),
            "confidence": round4(top.chain_conf),
            "rib_anchor": json_f64_opt(top.features.rib_anchor),
            "unary_mean": round6(top.features.unary_mean),
            "missing_lumbar": top.features.missing_lumbar,
            "missing_lumbar_visible": top.features.missing_lumbar_visible,
            "n_levels": top.features.n_levels,
            "levels": top_levels,
            "dp_shift_center": round4(top.dp_shift_center),
            "source_prior": top.source_prior,
            "alternatives": alt_values,
        }));
        offset_confidence = Some(top.chain_conf);
    } else {
        level_anchor = None;
        offset_confidence = None;
    }

    let mut refined = if ranked.is_empty() {
        BTreeMap::new()
    } else {
        refine_selected(&gx, &gy, w, h, geoms, &top_selected, lam0, ds, pol_f64, &params)
    };

    let mut s1_classification = None;
    if geoms.contains_key("S1") {
        if refined.contains_key("L5") {
            if let Some(s1_out) = run_s1_specialized(
                gray,
                &gx,
                &gy,
                w,
                h,
                geoms,
                &refined,
                &body.mask,
                pol_f64,
                lam0,
            ) {
                s1_classification = Some(s1_out.classification);
                if let Some(p) = s1_out.placement {
                    refined.insert("S1".to_string(), p);
                    warnings.retain(|w| !w.starts_with("S1: 存在候选但链式约束未选中"));
                } else {
                    refined.remove("S1");
                    warnings.retain(|w| !w.starts_with("S1: 存在候选但链式约束未选中"));
                    warnings.push(format!(
                        "S1: 未补出（tier={}, action={}）",
                        s1_out.tier, s1_out.action
                    ));
                }
            }
        } else if !refined.contains_key("S1") {
            warnings.push("S1: 缺少 L5 先验，未执行专项搜索".to_string());
        }
    }

    for level in VERTEBRAE {
        if let Some(p) = refined.get(level) {
            let conf = p
                .confidence
                .unwrap_or_else(|| confidence_from_score(p.score));
            if conf < 0.25 {
                warnings.push(format!(
                    "{level}: 置信度偏低（{:.2}, 分数 {:.3}），请人工复核",
                    conf, p.score
                ));
            }
        }
    }
    if refined.is_empty() {
        warnings.push("未定位到任何椎体；图像可能缺乏可用的脊柱对比度".to_string());
    }

    Ok(CoreOutcome {
        polarity,
        lam0,
        scale,
        ds,
        selected: refined,
        selected_coarse: if ranked.is_empty() {
            BTreeMap::new()
        } else {
            ranked[0].selected.clone()
        },
        pools,
        level_anchor,
        offset_confidence,
        s1_classification,
    })
}

// ---------------------------------------------------------------------------
// JSON helpers / confidence / preview
// ---------------------------------------------------------------------------

fn confidence_from_score(score: f64) -> f64 {
    if !score.is_finite() {
        return 0.0;
    }
    ((score - 0.15) / 0.50).clamp(0.0, 1.0)
}

fn placement_to_value(level: &str, geom: &LevelGeom, p: &RefinedPlacement) -> Value {
    let angle = geometry::wrap_deg(geom.angle_deg + p.phi_deg);
    json!({
        "vertebra": level,
        "cx": round4(p.cx),
        "cy": round4(p.cy),
        "lam": round6(p.lam),
        "phi_deg": round4(p.phi_deg),
        "angle_deg": round6(angle),
        "sign": json_i64(geom.sign as i64),
        "template_version": json_i64(geom.version as i64),
        "template_source": geom.source_image,
        "score": round6(p.score),
        "confidence": round4(
            p.confidence
                .unwrap_or_else(|| confidence_from_score(p.score))
        ),
        "source": "global_localizer",
    })
}

fn coarse_to_value(level: &str, geom: &LevelGeom, c: &CoarseCand) -> Value {
    let angle = geometry::wrap_deg(geom.angle_deg + c.phi);
    json!({
        "vertebra": level,
        "cx": round4(c.x),
        "cy": round4(c.y),
        "lam": round6(c.lam),
        "phi_deg": round4(c.phi),
        "angle_deg": round6(angle),
        "sign": json_i64(geom.sign as i64),
        "template_version": json_i64(geom.version as i64),
        "template_source": geom.source_image,
        "score": round6(c.score),
        "confidence": round4(confidence_from_score(c.score)),
        "source": "global_localizer",
    })
}
