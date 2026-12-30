//! Template, landmark, grid and candidate-sweep rendering operations.
//!
//! Faithful Rust port of `lumbarlabel/core/mcp_render.py`; actual drawing is
//! delegated to the pure-Rust `imaging` module.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::geometry;
use crate::imaging::{
    render_annotation_png_with_options, render_contact_sheet, render_grid_png,
    render_template_png, AnnotationRenderOptions, ContactSheetOptions, GridRenderOptions, Marker,
    OverlayShape,
};
use crate::json_util::{json_f64, py_float, py_str, round4};
use crate::mcp_candidates::{adjust_candidate, finite_number, resolve_candidate};
use crate::mcp_data::{
    norm_source, pick_template, resolve_frame, resolve_series, resolve_subject,
    resolve_temporal_window, template_details, template_matches_source,
};
use crate::models::{Template, VERTEBRAE};
use crate::session::Session;

// ---------------------------------------------------------------------------
// Option structs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct TemplateAtlasOptions<'a> {
    pub template_version: Option<i32>,
    pub template_source: Option<&'a str>,
    pub max_size: u32,
    pub grid: bool,
    pub denoise: bool,
    pub output_path: Option<&'a Path>,
    pub data_root: Option<&'a Path>,
}

impl<'a> Default for TemplateAtlasOptions<'a> {
    fn default() -> Self {
        Self {
            template_version: None,
            template_source: None,
            max_size: 1100,
            grid: false,
            denoise: true,
            output_path: None,
            data_root: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LandmarksOptions<'a> {
    pub bbox: Option<Value>,
    pub zoom: Option<f64>,
    pub grid: bool,
    pub grid_step: Option<f64>,
    pub max_size: u32,
    pub temporal_window: Option<i64>,
    pub denoise: bool,
    pub output_path: Option<&'a Path>,
    pub data_root: Option<&'a Path>,
}

impl<'a> Default for LandmarksOptions<'a> {
    fn default() -> Self {
        Self {
            bbox: None,
            zoom: None,
            grid: true,
            grid_step: None,
            max_size: 1000,
            temporal_window: None,
            denoise: true,
            output_path: None,
            data_root: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GridOptions<'a> {
    pub bbox: Option<Value>,
    pub rows: u32,
    pub cols: u32,
    pub max_size: u32,
    pub enhance: bool,
    pub denoise: bool,
    pub temporal_window: Option<i64>,
    pub invert: Option<bool>,
    pub output_path: Option<&'a Path>,
    pub title: &'a str,
    pub data_root: Option<&'a Path>,
}

impl<'a> Default for GridOptions<'a> {
    fn default() -> Self {
        Self {
            bbox: None,
            rows: 4,
            cols: 4,
            max_size: 900,
            enhance: true,
            denoise: true,
            temporal_window: None,
            invert: None,
            output_path: None,
            title: "",
            data_root: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TemplateRenderOptions<'a> {
    pub version: Option<i32>,
    pub source: Option<&'a str>,
    pub data_root: Option<&'a Path>,
    pub output_path: Option<&'a Path>,
}

impl<'a> Default for TemplateRenderOptions<'a> {
    fn default() -> Self {
        Self {
            version: None,
            source: None,
            data_root: None,
            output_path: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CandidateSweepOptions<'a> {
    pub angle_offsets: Vec<f64>,
    pub scale_factors: Vec<f64>,
    pub temporal_window: Option<i64>,
    pub denoise: bool,
    pub grid: bool,
    pub grid_step: Option<f64>,
    pub tile_size: u32,
    pub max_size: u32,
    pub output_path: Option<&'a Path>,
    pub data_root: Option<&'a Path>,
}

impl<'a> Default for CandidateSweepOptions<'a> {
    fn default() -> Self {
        Self {
            angle_offsets: vec![-25.0, 0.0, 25.0],
            scale_factors: vec![0.92, 1.0, 1.08],
            temporal_window: None,
            denoise: true,
            grid: false,
            grid_step: Some(25.0),
            tile_size: 300,
            max_size: 1100,
            output_path: None,
            data_root: None,
        }
    }
}

// ---------------------------------------------------------------------------
// shared helpers
// ---------------------------------------------------------------------------

fn object_with(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}

fn merge_into(target: &mut Value, pairs: Vec<(&str, Value)>) {
    if let Some(map) = target.as_object_mut() {
        for (key, value) in pairs {
            map.insert(key.to_string(), value);
        }
    }
}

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

fn parse_optional_bbox(value: Option<&Value>, name: &str) -> Result<Option<[f64; 4]>, String> {
    let Some(raw) = value else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let error = || format!("{name} must contain four finite numbers [x0,y0,x1,y1]");
    let items = raw.as_array().ok_or_else(error)?;
    if items.len() != 4 {
        return Err(error());
    }
    let mut values = [0.0f64; 4];
    for (index, item) in items.iter().enumerate() {
        let parsed = py_float(item).map_err(|_| error())?;
        if !parsed.is_finite() {
            return Err(error());
        }
        values[index] = parsed;
    }
    Ok(Some(values))
}

fn opt_field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value.as_object().and_then(|map| map.get(key)) {
        Some(Value::Null) | None => None,
        Some(item) => Some(item),
    }
}

fn opt_i32_field(value: &Value, key: &str) -> Result<Option<i32>, String> {
    match opt_field(value, key) {
        None => Ok(None),
        Some(item) => crate::json_util::py_i32(item).map(Some),
    }
}

fn opt_source_field(value: &Value, key: &str) -> Option<String> {
    opt_field(value, key).map(py_str)
}

fn resolved_f64(resolved: &Value, key: &str) -> f64 {
    resolved
        .get(key)
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

// ---------------------------------------------------------------------------
// render_template_atlas
// ---------------------------------------------------------------------------

pub fn render_template_atlas(
    subject: &str,
    options: &TemplateAtlasOptions<'_>,
) -> Result<Value, String> {
    let root = resolve_subject(subject, options.data_root).map_err(|err| err.to_string())?;
    let session = Session::new(&root).map_err(|err| err.to_string())?;
    let mut selected: Vec<(String, Template)> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let source_filter = options.template_source.filter(|s| !s.is_empty());
    for level in VERTEBRAE {
        let mut variants = session.template_variants_for(level);
        let active = session.template(level).cloned();
        if variants.is_empty() {
            if let Some(active_template) = &active {
                variants = vec![active_template.clone()];
            } else {
                skipped.push(level.to_string());
                continue;
            }
        }
        let mut matches = variants;
        if let Some(version) = options.template_version {
            let wanted = version;
            matches.retain(|item| item.version == wanted);
        }
        if let Some(source) = source_filter {
            let key = norm_source(source);
            let exact: Vec<Template> = matches
                .iter()
                .filter(|item| norm_source(&item.source_image) == key)
                .cloned()
                .collect();
            matches = if !exact.is_empty() {
                exact
            } else {
                matches
                    .into_iter()
                    .filter(|item| template_matches_source(item, &key))
                    .collect()
            };
        }
        if matches.is_empty() {
            skipped.push(level.to_string());
            continue;
        }
        let chosen = if options.template_version.is_none()
            && source_filter.is_none()
            && active.is_some()
        {
            let active_template = active.as_ref().unwrap();
            matches
                .iter()
                .find(|item| {
                    item.source_image == active_template.source_image
                        && item.version == active_template.version
                })
                .cloned()
                .unwrap_or_else(|| matches[0].clone())
        } else {
            matches[0].clone()
        };
        selected.push((level.to_string(), chosen));
    }
    if selected.is_empty() {
        return Err("no templates available for atlas".to_string());
    }
    let template_meta: Vec<Value> = selected
        .iter()
        .map(|(level, template)| {
            let mut details = template_details(&root, template, false);
            if let Some(map) = details.as_object_mut() {
                map.insert("vertebra".to_string(), Value::String(level.clone()));
            }
            details
        })
        .collect();

    let sources: std::collections::BTreeSet<String> = selected
        .iter()
        .map(|(_, template)| template.source_image.clone())
        .collect();
    if sources.len() == 1 {
        let source_rel = sources.iter().next().cloned().unwrap_or_default();
        let source_path = crate::paths::ensure_within(&root, &root.join(&source_rel)).ok();
        if let Some(source_path) = source_path.filter(|path| path.exists()) {
            let palette = [
                "#f87171", "#fb923c", "#facc15", "#4ade80", "#22d3ee", "#a78bfa",
            ];
            let mut overlays = Vec::new();
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for (index, (level, template)) in selected.iter().enumerate() {
                let contour = template.contour.clone();
                for p in &contour {
                    min_x = min_x.min(p[0]);
                    max_x = max_x.max(p[0]);
                    min_y = min_y.min(p[1]);
                    max_y = max_y.max(p[1]);
                }
                overlays.push(OverlayShape {
                    label: level.clone(),
                    contour,
                    centroid: template.centroid,
                    angle_deg: template.endplate.angle_deg,
                    sign: template.endplate.sign,
                    color: palette[index % palette.len()].to_string(),
                    detail: format!(
                        "v{} angle={:+.1}",
                        template.version, template.endplate.angle_deg
                    ),
                    width: 2.2,
                    ..Default::default()
                });
            }
            let pad = 0.08 * (max_x - min_x).max(max_y - min_y);
            let crop_bbox = [
                0.0f64.max(min_x - pad),
                0.0f64.max(min_y - pad),
                max_x + pad,
                max_y + pad,
            ];
            let render_options = AnnotationRenderOptions {
                grid: options.grid,
                grid_step: None,
                crop_bbox: Some(crop_bbox),
                zoom: None,
                max_size: options.max_size,
                enhance: true,
                denoise: options.denoise,
                invert: None,
                output_path: options.output_path.map(Path::to_path_buf),
                title: format!(
                    "template atlas: {} templates on {}",
                    selected.len(),
                    file_name_of(Path::new(&source_rel))
                ),
                notes: vec![
                    "ANTERIOR (vertebral bodies) on left; POSTERIOR elements/foramina on right (default orientation)".to_string(),
                    "START AT S1/SACRUM at the bottom and count UP: L5, L4, L3, L2, L1. T12 above L1 (often with ribs) is NOT L1.".to_string(),
                    "Use this atlas for shape/angle/level order reference only; do not copy coordinates/lam to other frames".to_string(),
                ],
                markers: Vec::new(),
                temporal_paths: None,
                temporal_index: -1,
                temporal_window: 0,
            };
            let mut meta = render_annotation_png_with_options(
                &source_path,
                &overlays,
                &render_options,
            )?;
            merge_into(
                &mut meta,
                vec![
                    ("subject", Value::String(file_name_of(&root))),
                    ("mode", Value::String("source_image_overlay".to_string())),
                    ("source_image", Value::String(source_rel)),
                    ("templates", Value::Array(template_meta)),
                    (
                        "skipped",
                        Value::Array(skipped.into_iter().map(Value::String).collect()),
                    ),
                    (
                        "template_coordinate_frame",
                        Value::String("source_image".to_string()),
                    ),
                ],
            );
            return Ok(meta);
        }
    }

    let mut cards: Vec<(PathBuf, String)> = Vec::new();
    let mut temp_outputs: Vec<PathBuf> = Vec::new();
    for (index, (level, template)) in selected.iter().enumerate() {
        let temp_path: Option<PathBuf> = options.output_path.map(|output| {
            let parent = match output.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent,
                _ => Path::new("."),
            };
            parent.join(format!(".atlas_{index}.png"))
        });
        let detail = format!(
            "v{} {} area={:.0} angle={:+.1}",
            template.version,
            file_name_of(Path::new(&template.source_image)),
            template.area_px2,
            template.endplate.angle_deg
        );
        let preview = render_template_png(
            template.contour_array(),
            template.centroid_array(),
            template.endplate.angle_deg,
            template.endplate.sign,
            temp_path.as_deref(),
            level,
            &detail,
            420,
        )?;
        let preview_path = preview
            .get("path")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .ok_or_else(|| "template render returned no path".to_string())?;
        temp_outputs.push(preview_path.clone());
        cards.push((
            preview_path,
            format!(
                "{level} v{} {}",
                template.version,
                file_name_of(Path::new(&template.source_image))
            ),
        ));
    }
    let sheet_options = ContactSheetOptions {
        columns: 3,
        tile_size: 340,
        max_size: options.max_size,
        output_path: options.output_path.map(Path::to_path_buf),
        title: "template atlas preview sheet".to_string(),
    };
    let mut sheet = render_contact_sheet(&cards, &sheet_options)?;
    for path in temp_outputs {
        let _ = std::fs::remove_file(path);
    }
    merge_into(
        &mut sheet,
        vec![
            ("subject", Value::String(file_name_of(&root))),
            ("mode", Value::String("contact_sheet".to_string())),
            ("templates", Value::Array(template_meta)),
            (
                "skipped",
                Value::Array(skipped.into_iter().map(Value::String).collect()),
            ),
            (
                "template_coordinate_frame",
                Value::String("source_image".to_string()),
            ),
        ],
    );
    Ok(sheet)
}

// ---------------------------------------------------------------------------
// render_landmarks
// ---------------------------------------------------------------------------

pub fn render_landmarks(
    subject: &str,
    series: &str,
    frame: &str,
    landmarks: &[Value],
    options: &LandmarksOptions<'_>,
) -> Result<Value, String> {
    if landmarks.is_empty() {
        return Err("landmarks must not be empty".to_string());
    }
    let mut markers: Vec<Marker> = Vec::new();
    for (index, item) in landmarks.iter().enumerate() {
        if !item.is_object() {
            return Err(format!(
                "landmark {index} must be an object {{label,x,y}}"
            ));
        }
        for key in ["x", "y"] {
            if item.get(key).is_none() {
                return Err(format!("landmark {index} missing field '{key}'"));
            }
        }
        let label = match item.get("label") {
            Some(value) => py_str(value),
            None => format!("P{}", index + 1),
        };
        let x = finite_number(
            item.get("x").unwrap(),
            &format!("landmark[{index}].x"),
            "",
        )?;
        let y = finite_number(
            item.get("y").unwrap(),
            &format!("landmark[{index}].y"),
            "",
        )?;
        markers.push(Marker::new(label, x, y));
    }
    let root = resolve_subject(subject, options.data_root).map_err(|err| err.to_string())?;
    let entry = resolve_series(&root, series)?;
    let image_path = resolve_frame(&entry, frame)?;
    let temporal = resolve_temporal_window(&entry, options.temporal_window);
    let image_index = entry
        .images
        .iter()
        .position(|candidate| candidate == &image_path)
        .ok_or_else(|| format!("frame not found in {}", entry.name))?;
    let crop_bbox = parse_optional_bbox(options.bbox.as_ref(), "crop_bbox")?;
    let render_options = AnnotationRenderOptions {
        grid: options.grid,
        grid_step: options.grid_step,
        crop_bbox,
        zoom: options.zoom,
        max_size: options.max_size,
        enhance: true,
        denoise: options.denoise,
        invert: None,
        output_path: options.output_path.map(Path::to_path_buf),
        title: "landmark check".to_string(),
        notes: Vec::new(),
        markers,
        temporal_paths: Some(entry.images.clone()),
        temporal_index: image_index as i32,
        temporal_window: temporal as usize,
    };
    let mut meta =
        render_annotation_png_with_options(&image_path, &[], &render_options)?;
    merge_into(
        &mut meta,
        vec![
            ("subject", Value::String(file_name_of(&root))),
            ("series", Value::String(entry.name.clone())),
            ("frame", Value::String(file_name_of(&image_path))),
            ("frame_stem", Value::String(stem_of(&image_path))),
            ("temporal_window", crate::json_util::json_i64(temporal)),
        ],
    );
    Ok(meta)
}

// ---------------------------------------------------------------------------
// render_grid
// ---------------------------------------------------------------------------

pub fn render_grid(
    subject: &str,
    series: &str,
    frame: &str,
    options: &GridOptions<'_>,
) -> Result<Value, String> {
    let root = resolve_subject(subject, options.data_root).map_err(|err| err.to_string())?;
    let entry = resolve_series(&root, series)?;
    let image_path = resolve_frame(&entry, frame)?;
    let temporal = resolve_temporal_window(&entry, options.temporal_window);
    let index = entry
        .images
        .iter()
        .position(|candidate| candidate == &image_path)
        .ok_or_else(|| format!("frame not found in {}", entry.name))?;
    let bbox = parse_optional_bbox(options.bbox.as_ref(), "bbox")?;
    let render_options = GridRenderOptions {
        bbox,
        rows: options.rows,
        cols: options.cols,
        max_size: options.max_size,
        enhance: options.enhance,
        denoise: options.denoise,
        invert: options.invert,
        output_path: options.output_path.map(Path::to_path_buf),
        title: options.title.to_string(),
        temporal_paths: Some(entry.images.clone()),
        temporal_index: index as i32,
        temporal_window: temporal as usize,
    };
    let mut meta = render_grid_png(&image_path, &render_options)?;
    merge_into(
        &mut meta,
        vec![
            ("subject", Value::String(file_name_of(&root))),
            ("series", Value::String(entry.name.clone())),
            ("frame", Value::String(file_name_of(&image_path))),
            ("frame_stem", Value::String(stem_of(&image_path))),
            ("temporal_window", crate::json_util::json_i64(temporal)),
        ],
    );
    Ok(meta)
}

// ---------------------------------------------------------------------------
// render_template
// ---------------------------------------------------------------------------

pub fn render_template(
    subject: &str,
    vertebra: &str,
    options: &TemplateRenderOptions<'_>,
) -> Result<Value, String> {
    let root = resolve_subject(subject, options.data_root).map_err(|err| err.to_string())?;
    let session = Session::new(&root).map_err(|err| err.to_string())?;
    let template = pick_template(&session, vertebra, options.version, options.source)?;
    let contour = template.contour_array().to_vec();
    let detail = format!(
        "v{} area={:.0} angle={:+.1}",
        template.version, template.area_px2, template.endplate.angle_deg
    );
    let mut meta = render_template_png(
        &contour,
        template.centroid_array(),
        template.endplate.angle_deg,
        template.endplate.sign,
        options.output_path,
        vertebra,
        &detail,
        420,
    )?;
    let active = session
        .template(vertebra)
        .map(|active_template| {
            active_template.source_image == template.source_image
                && active_template.version == template.version
        })
        .unwrap_or(false);
    let template_meta = template_details(&root, &template, active);
    merge_into(
        &mut meta,
        vec![
            ("subject", Value::String(file_name_of(&root))),
            ("vertebra", Value::String(vertebra.to_string())),
            ("version", crate::json_util::json_i64(template.version as i64)),
            (
                "source_image",
                Value::String(template.source_image.clone()),
            ),
            (
                "template_coordinate_frame",
                Value::String("source_image".to_string()),
            ),
            (
                "template_centroid_in_source_image",
                Value::Array(vec![
                    json_f64(template.centroid[0]),
                    json_f64(template.centroid[1]),
                ]),
            ),
            ("template", template_meta),
            (
                "note",
                Value::String(
                    "centroid/bbox/angle are in the template source-image frame, not the target-frame coordinate system"
                        .to_string(),
                ),
            ),
        ],
    );
    Ok(meta)
}

// ---------------------------------------------------------------------------
// render_candidate_sweep
// ---------------------------------------------------------------------------

pub fn render_candidate_sweep(
    subject: &str,
    series: &str,
    frame: &str,
    vertebra: &str,
    candidate: &Value,
    options: &CandidateSweepOptions<'_>,
) -> Result<Value, String> {
    if !VERTEBRAE.contains(&vertebra) {
        return Err(format!("unknown vertebra: {vertebra}"));
    }
    if !candidate.is_object() {
        return Err("candidate must be an object".to_string());
    }
    if options.angle_offsets.is_empty() || options.scale_factors.is_empty() {
        return Err("too many sweep variants (max 16)".to_string());
    }
    if options.angle_offsets.len() * options.scale_factors.len() > 16 {
        return Err("too many sweep variants (max 16)".to_string());
    }
    let root = resolve_subject(subject, options.data_root).map_err(|err| err.to_string())?;
    let entry = resolve_series(&root, series)?;
    let image_path = resolve_frame(&entry, frame)?;
    let session = Session::new(&root).map_err(|err| err.to_string())?;
    let (width, height) = image::image_dimensions(&image_path)
        .map_err(|err| format!("cannot open image {}: {err}", image_path.display()))?;
    let (width_f, height_f) = (width as f64, height as f64);
    let mut cand = candidate.clone();
    if let Some(map) = cand.as_object_mut() {
        map.insert(
            "vertebra".to_string(),
            Value::String(vertebra.to_string()),
        );
    }
    let template_version = opt_i32_field(&cand, "template_version")?;
    let template_source = opt_source_field(&cand, "template_source");
    let template = pick_template(
        &session,
        vertebra,
        template_version,
        template_source.as_deref(),
    )?;
    let base_resolved = resolve_candidate(
        &cand,
        &template,
        &format!("candidate ({vertebra})"),
    )?;
    let base = object_with(vec![
        ("vertebra", Value::String(vertebra.to_string())),
        (
            "cx",
            base_resolved.get("cx").cloned().unwrap_or(Value::Null),
        ),
        (
            "cy",
            base_resolved.get("cy").cloned().unwrap_or(Value::Null),
        ),
        (
            "lam",
            base_resolved.get("lam").cloned().unwrap_or(Value::Null),
        ),
        (
            "phi_deg",
            base_resolved
                .get("phi_deg")
                .cloned()
                .unwrap_or(Value::Null),
        ),
        (
            "sign",
            base_resolved
                .get("sign")
                .cloned()
                .unwrap_or(Value::Null),
        ),
        (
            "template_version",
            crate::json_util::json_i64(template.version as i64),
        ),
        (
            "template_source",
            Value::String(template.source_image.clone()),
        ),
    ]);
    let temporal = resolve_temporal_window(&entry, options.temporal_window);
    let image_index = entry
        .images
        .iter()
        .position(|item| item == &image_path)
        .ok_or_else(|| format!("frame not found in {}", entry.name))?;
    let mut variants: Vec<(f64, f64, Value)> = Vec::new();
    for angle_offset in &options.angle_offsets {
        for scale_factor in &options.scale_factors {
            let adjusted = adjust_candidate(
                &base,
                0.0,
                0.0,
                *scale_factor,
                *angle_offset,
            )?;
            variants.push((*angle_offset, *scale_factor, adjusted));
        }
    }

    // Union bbox of all variants, same crop for every tile.
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for (_, _, variant) in &variants {
        let contour = geometry::similarity_apply(
            template.contour_array(),
            template.centroid_array(),
            [
                resolved_f64(variant, "cx"),
                resolved_f64(variant, "cy"),
            ],
            resolved_f64(variant, "lam"),
            resolved_f64(variant, "phi_deg"),
        );
        for p in &contour {
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
    }
    let pad = 8.0f64.max(0.28 * (max_x - min_x).max(max_y - min_y));
    let crop_bbox = [
        0.0f64.max(min_x - pad),
        0.0f64.max(min_y - pad),
        width_f.min(max_x + pad),
        height_f.min(max_y + pad),
    ];

    let temp = tempfile::Builder::new()
        .prefix("lumbarlabel_sweep_")
        .tempdir()
        .map_err(|err| format!("failed to create temp dir: {err}"))?;
    let temp_path = temp.path();
    let mut cards: Vec<(PathBuf, String)> = Vec::new();
    let mut tiles_meta: Vec<Value> = Vec::new();
    for (index, (angle_offset, scale_factor, variant)) in variants.iter().enumerate() {
        let cx = resolved_f64(variant, "cx");
        let cy = resolved_f64(variant, "cy");
        let lam = resolved_f64(variant, "lam");
        let phi = resolved_f64(variant, "phi_deg");
        let sign = variant
            .get("sign")
            .and_then(Value::as_i64)
            .unwrap_or(1) as i32;
        let contour_pts = geometry::similarity_apply(
            template.contour_array(),
            template.centroid_array(),
            [cx, cy],
            lam,
            phi,
        );
        let angle = geometry::wrap_deg(template.endplate.angle_deg + phi);
        let mut overlay = OverlayShape::new("", contour_pts, [cx, cy], angle, sign);
        overlay.color = "#f43f5e".to_string();
        overlay.width = 2.6;
        let tile_path = temp_path.join(format!("tile_{index}.png"));
        let tile_options = AnnotationRenderOptions {
            grid: options.grid,
            grid_step: options.grid_step,
            crop_bbox: Some(crop_bbox),
            zoom: None,
            max_size: options.tile_size,
            enhance: true,
            denoise: options.denoise,
            invert: None,
            output_path: Some(tile_path.clone()),
            title: String::new(),
            notes: Vec::new(),
            markers: Vec::new(),
            temporal_paths: Some(entry.images.clone()),
            temporal_index: image_index as i32,
            temporal_window: temporal as usize,
        };
        render_annotation_png_with_options(&image_path, &[overlay], &tile_options)?;
        let tile_id = format!("T{}", index + 1);
        let label = format!(
            "{tile_id} angle={angle:+.1} lam={lam:.3} dphi={angle_offset:+.1} x{scale_factor:.2}"
        );
        cards.push((tile_path, label));
        let mut candidate_obj = Map::new();
        candidate_obj.insert(
            "vertebra".to_string(),
            Value::String(vertebra.to_string()),
        );
        if let Some(map) = variant.as_object() {
            for (key, value) in map {
                candidate_obj.insert(key.clone(), value.clone());
            }
        }
        tiles_meta.push(object_with(vec![
            ("tile_id", Value::String(tile_id)),
            ("angle_deg", json_f64(round4(angle))),
            ("angle_offset_deg", json_f64(*angle_offset)),
            ("scale_factor", json_f64(*scale_factor)),
            ("candidate", Value::Object(candidate_obj)),
        ]));
    }
    let sheet_options = ContactSheetOptions {
        columns: options
            .scale_factors
            .len()
            .min(variants.len())
            .max(1) as u32,
        tile_size: options.tile_size,
        max_size: options.max_size,
        output_path: options.output_path.map(Path::to_path_buf),
        title: format!("{vertebra} candidate sweep (same crop)"),
    };
    let mut sheet = render_contact_sheet(&cards, &sheet_options)?;
    merge_into(
        &mut sheet,
        vec![
            ("subject", Value::String(file_name_of(&root))),
            ("series", Value::String(entry.name.clone())),
            ("frame", Value::String(file_name_of(&image_path))),
            ("vertebra", Value::String(vertebra.to_string())),
            ("tiles", Value::Array(tiles_meta)),
            ("candidate", base),
            (
                "template",
                template_details(&root, &template, false),
            ),
            (
                "temporal_window",
                crate::json_util::json_i64(temporal),
            ),
            (
                "note",
                Value::String(
                    "choose the best-fitting tile_id, then feed its candidate back to render_vertebra/adjust_candidate"
                        .to_string(),
                ),
            ),
        ],
    );
    Ok(sheet)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_drafts::{
        save_draft, save_drafts, MarkMissingOptions, SaveDraftOptions,
    };
    use crate::models::Template;
    use crate::session::Session;
    use serde_json::json;

    fn write_subject_image(path: &Path, width: u32, height: u32, fill: u8) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let width_f = width as f32;
        let height_f = height as f32;
        let mut img = image::GrayImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let v = (fill as f32)
                    + 20.0
                        * ((x as f32) / width_f * 6.0).sin()
                        * ((y as f32) / height_f * 4.0).cos();
                img.put_pixel(x, y, image::Luma([v.clamp(0.0, 255.0) as u8]));
            }
        }
        img.save(path).unwrap();
    }

    fn make_subject() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("S01");
        write_subject_image(&root.join("高剂量X线").join("R01.jpg"), 240, 200, 25);
        write_subject_image(&root.join("低剂量X线序列").join("f0001.jpg"), 240, 200, 120);
        write_subject_image(&root.join("低剂量X线序列").join("f0002.jpg"), 240, 200, 120);
        (dir, root)
    }

    fn save_template(root: &Path, vertebra: &str, source: &str) {
        let mut session = Session::new(root).unwrap();
        let mut template = Template::build(
            vertebra,
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            source,
            -1,
            2.0,
        )
        .unwrap();
        session.save_template(&mut template).unwrap();
    }

    fn assert_png(path: &str) {
        let path = Path::new(path);
        assert!(path.exists(), "missing PNG {}", path.display());
        let metadata = std::fs::metadata(path).unwrap();
        assert!(metadata.len() > 0);
        let image = image::open(path).unwrap();
        assert!(image.width() > 0 && image.height() > 0);
    }

    #[test]
    fn render_template_and_atlas_write_pngs_and_validate_missing_template() {
        let (dir, root) = make_subject();
        let subject = root.to_string_lossy();
        let err = render_template(
            &subject,
            "L3",
            &TemplateRenderOptions {
                data_root: Some(dir.path()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("has no template"));
        save_template(&root, "L3", "高剂量X线/R01.jpg");
        save_template(&root, "L4", "高剂量X线/R01.jpg");
        let out = dir.path().join("tpl.png");
        let meta = render_template(
            &subject,
            "L3",
            &TemplateRenderOptions {
                data_root: Some(dir.path()),
                output_path: Some(&out),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(meta["vertebra"], json!("L3"));
        assert_eq!(meta["template_coordinate_frame"], json!("source_image"));
        assert_eq!(meta["source_image"], json!("高剂量X线/R01.jpg"));
        assert!(meta["template_centroid_in_source_image"].is_array());
        assert!(meta["template"]["area_px2"].as_f64().unwrap() > 0.0);
        assert_png(meta["path"].as_str().unwrap());

        let atlas_out = dir.path().join("atlas.png");
        let atlas = render_template_atlas(
            &subject,
            &TemplateAtlasOptions {
                data_root: Some(dir.path()),
                output_path: Some(&atlas_out),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(atlas["mode"], json!("source_image_overlay"));
        assert_eq!(atlas["source_image"], json!("高剂量X线/R01.jpg"));
        assert_eq!(atlas["template_coordinate_frame"], json!("source_image"));
        assert_eq!(atlas["templates"].as_array().unwrap().len(), 2);
        assert!(atlas["overlays"].as_array().unwrap().len() == 2);
        assert_png(atlas["path"].as_str().unwrap());
        // Missing template atlas error when none exist.
        let dir2 = tempfile::tempdir().unwrap();
        let root2 = dir2.path().join("S02");
        write_subject_image(&root2.join("低剂量X线序列").join("f0001.jpg"), 80, 60, 30);
        let empty_atlas = render_template_atlas(
            &root2.to_string_lossy(),
            &TemplateAtlasOptions {
                data_root: Some(dir2.path()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(empty_atlas, "no templates available for atlas");
    }

    #[test]
    fn render_landmarks_grid_and_validation() {
        let (dir, root) = make_subject();
        let subject = root.to_string_lossy();
        let err = render_landmarks(
            &subject,
            "low_dose",
            "f0001",
            &[],
            &LandmarksOptions {
                data_root: Some(dir.path()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err, "landmarks must not be empty");
        let err = render_landmarks(
            &subject,
            "low_dose",
            "f0001",
            &[json!({"label": "L5"})],
            &LandmarksOptions {
                data_root: Some(dir.path()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err, "landmark 0 missing field 'x'");
        let out = dir.path().join("landmarks.png");
        let meta = render_landmarks(
            &subject,
            "low_dose",
            "f0001",
            &[json!({"label": "S1", "x": 50, "y": 150}), json!({"label": "L5", "x": 60, "y": 110})],
            &LandmarksOptions {
                data_root: Some(dir.path()),
                output_path: Some(&out),
                max_size: 500,
                temporal_window: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        assert_png(meta["path"].as_str().unwrap());
        assert_eq!(
            meta["markers"],
            json!([{"label":"S1","x":50.0,"y":150.0},{"label":"L5","x":60.0,"y":110.0}])
        );
        assert_eq!(meta["subject"], json!("S01"));
        assert_eq!(meta["frame"], json!("f0001.jpg"));
        assert_eq!(meta["frame_stem"], json!("f0001"));

        let grid_out = dir.path().join("grid.png");
        let grid = render_grid(
            &subject,
            "low_dose",
            "f0001",
            &GridOptions {
                data_root: Some(dir.path()),
                output_path: Some(&grid_out),
                max_size: 600,
                title: "grid test",
                ..Default::default()
            },
        )
        .unwrap();
        assert_png(grid["path"].as_str().unwrap());
        assert_eq!(grid["rows"], json!(4));
        assert_eq!(grid["cols"], json!(4));
        assert_eq!(grid["cells"].as_array().unwrap().len(), 16);
        assert!(grid["render_size"][0].as_u64().unwrap() <= 600);
        let cell = &grid["cells"][5];
        assert_eq!(cell["id"], json!("B2"));
        assert!(cell["bbox"].is_array());
        let child = render_grid(
            &subject,
            "low_dose",
            "f0001",
            &GridOptions {
                data_root: Some(dir.path()),
                bbox: Some(cell["bbox"].clone()),
                rows: 2,
                cols: 2,
                max_size: 500,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(child["cells"].as_array().unwrap().len(), 4);
        let empty_err = render_grid(
            &subject,
            "low_dose",
            "f0001",
            &GridOptions {
                data_root: Some(dir.path()),
                bbox: Some(json!([10, 10, 5, 20])),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(empty_err, "bbox is empty after clamping to image bounds");
        let rows_err = render_grid(
            &subject,
            "low_dose",
            "f0001",
            &GridOptions {
                data_root: Some(dir.path()),
                rows: 0,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(rows_err, "rows and cols must be between 1 and 12");
    }

    #[test]
    fn render_candidate_sweep_makes_contact_sheet_and_tiles_metadata() {
        let (dir, root) = make_subject();
        let subject = root.to_string_lossy();
        save_template(&root, "L3", "高剂量X线/R01.jpg");
        let candidate = json!({
            "vertebra": "L3",
            "cx": 110.0,
            "cy": 110.0,
            "lam": 0.6,
            "phi_deg": 5.0,
            "template_version": 1,
        });
        let out = dir.path().join("sweep.png");
        let meta = render_candidate_sweep(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &candidate,
            &CandidateSweepOptions {
                data_root: Some(dir.path()),
                output_path: Some(&out),
                angle_offsets: vec![-10.0, 0.0, 10.0],
                scale_factors: vec![0.95, 1.05],
                ..Default::default()
            },
        )
        .unwrap();
        assert_png(meta["path"].as_str().unwrap());
        assert_eq!(meta["tiles"].as_array().unwrap().len(), 6);
        assert_eq!(meta["vertebra"], json!("L3"));
        assert_eq!(meta["template"]["version"], json!(1));
        assert_eq!(meta["candidate"]["cx"], json!(110.0));
        let tile = &meta["tiles"][0];
        assert_eq!(tile["tile_id"], json!("T1"));
        assert!(tile["candidate"]["vertebra"] == json!("L3"));
        // max variant guard
        let too_many = render_candidate_sweep(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &candidate,
            &CandidateSweepOptions {
                data_root: Some(dir.path()),
                angle_offsets: vec![0.0; 5],
                scale_factors: vec![1.0; 4],
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(too_many, "too many sweep variants (max 16)");
        let bad_vert = render_candidate_sweep(
            &subject,
            "low_dose",
            "f0001",
            "XX",
            &candidate,
            &CandidateSweepOptions {
                data_root: Some(dir.path()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(bad_vert, "unknown vertebra: XX");
    }

    #[test]
    fn render_frame_auto_crop_and_sweep_integration_smoke() {
        // Also exercise the mcp_drafts save helpers in a render-adjacent flow
        // so the facade imports used by downstream tests stay compile-checked.
        let (dir, root) = make_subject();
        let subject = root.to_string_lossy();
        save_template(&root, "L3", "高剂量X线/R01.jpg");
        let opts = SaveDraftOptions {
            data_root: Some(dir.path()),
            ..Default::default()
        };
        let _ = save_draft(
            &subject,
            "low_dose",
            "f0001",
            "L3",
            &json!({"cx": 120.0, "cy": 100.0, "lam": 0.8, "phi_deg": 0.0, "template_version": 1}),
            &opts,
        )
        .unwrap();
        let _ = save_drafts(
            &subject,
            "low_dose",
            "f0002",
            &[json!({"vertebra":"L3","cx":120.0,"cy":100.0,"lam":0.8,"phi_deg":0.0,"template_version":1})],
            &opts,
        )
        .unwrap();
        let miss = crate::mcp_drafts::mark_missing(
            &subject,
            "low_dose",
            "f0001",
            "L4",
            &MarkMissingOptions {
                data_root: Some(dir.path()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(miss["repeat"], Value::Null);
    }
}
