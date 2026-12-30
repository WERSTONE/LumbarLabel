//! Implementations of the 22 MCP tools backed by `lumbarlabel_core::mcp_ops`.

use std::path::Path;

use serde_json::{json, Map, Value};

use lumbarlabel_core::mcp_ops::{
    self, CandidateSweepOptions, FitOptions, GridOptions, LandmarksOptions,
    MarkMissingOptions, RenderFrameOptions, RenderVertebraOptions, SaveDraftOptions,
    TemplateAtlasOptions, TemplateRenderOptions,
};

/// Result of a successful tool call.
pub enum ToolResult {
    /// Serialize a JSON value as a single text content item.
    Json(Value),
    /// Return a raw text content item (used by `get_annotation_guide`).
    Text(String),
    /// Return an image plus metadata JSON text.
    Image { png: Vec<u8>, meta: Value },
}

// ---------------------------------------------------------------------------
// argument parsing helpers
// ---------------------------------------------------------------------------

fn opt_value<'a>(args: &'a Value, key: &str) -> Option<&'a Value> {
    args.get(key).filter(|value| !value.is_null())
}

fn req_string(args: &Value, key: &str) -> Result<String, String> {
    match args.get(key) {
        None | Some(Value::Null) => Err(format!("缺少必填参数: {key}")),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(format!("参数 {key} 必须是字符串")),
    }
}

fn opt_string(args: &Value, key: &str) -> Result<Option<String>, String> {
    match opt_value(args, key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("参数 {key} 必须是字符串")),
    }
}

fn number_from_value(value: &Value, key: &str) -> Result<f64, String> {
    match value.as_f64() {
        Some(number) if number.is_finite() => Ok(number),
        _ => Err(format!("参数 {key} 必须是有限数字")),
    }
}

fn int_from_value(value: &Value, key: &str) -> Result<i64, String> {
    if let Some(number) = value.as_i64() {
        return Ok(number);
    }
    if let Some(number) = value.as_u64() {
        return i64::try_from(number).map_err(|_| format!("参数 {key} 超出整数范围"));
    }
    if let Some(number) = value.as_f64() {
        if number.is_finite() && number.fract() == 0.0 && number >= i64::MIN as f64 && number <= i64::MAX as f64 {
            return Ok(number as i64);
        }
    }
    Err(format!("参数 {key} 必须是整数"))
}

fn opt_f64(args: &Value, key: &str) -> Result<Option<f64>, String> {
    match opt_value(args, key) {
        None => Ok(None),
        Some(value) => Ok(Some(number_from_value(value, key)?)),
    }
}

fn f64_default(args: &Value, key: &str, default: f64) -> Result<f64, String> {
    Ok(opt_f64(args, key)?.unwrap_or(default))
}

fn opt_i64(args: &Value, key: &str) -> Result<Option<i64>, String> {
    match opt_value(args, key) {
        None => Ok(None),
        Some(value) => Ok(Some(int_from_value(value, key)?)),
    }
}

fn i64_default(args: &Value, key: &str, default: i64) -> Result<i64, String> {
    Ok(opt_i64(args, key)?.unwrap_or(default))
}

fn opt_i32(args: &Value, key: &str) -> Result<Option<i32>, String> {
    match opt_i64(args, key)? {
        None => Ok(None),
        Some(value) => i32::try_from(value)
            .map(Some)
            .map_err(|_| format!("参数 {key} 超出 32 位整数范围")),
    }
}

fn u32_default(args: &Value, key: &str, default: u32) -> Result<u32, String> {
    match opt_i64(args, key)? {
        None => Ok(default),
        Some(value) => {
            if value < 0 || value > u32::MAX as i64 {
                return Err(format!("参数 {key} 超出范围"));
            }
            Ok(value as u32)
        }
    }
}

fn opt_bool(args: &Value, key: &str) -> Result<Option<bool>, String> {
    match opt_value(args, key) {
        None => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(format!("参数 {key} 必须是布尔值")),
    }
}

fn bool_default(args: &Value, key: &str, default: bool) -> Result<bool, String> {
    Ok(opt_bool(args, key)?.unwrap_or(default))
}

fn req_array<'a>(args: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Err(format!("缺少必填参数: {key}")),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(format!("参数 {key} 必须是数组")),
    }
}

fn opt_array<'a>(args: &'a Value, key: &str) -> Result<Option<&'a Vec<Value>>, String> {
    match opt_value(args, key) {
        None => Ok(None),
        Some(Value::Array(items)) => Ok(Some(items)),
        Some(_) => Err(format!("参数 {key} 必须是数组")),
    }
}

fn opt_object_value(args: &Value, key: &str) -> Result<Option<Value>, String> {
    match opt_value(args, key) {
        None => Ok(None),
        Some(value @ Value::Object(_)) => Ok(Some(value.clone())),
        Some(_) => Err(format!("参数 {key} 必须是对象")),
    }
}

fn req_object_value(args: &Value, key: &str) -> Result<Value, String> {
    match args.get(key) {
        None | Some(Value::Null) => Err(format!("缺少必填参数: {key}")),
        Some(value @ Value::Object(_)) => Ok(value.clone()),
        Some(_) => Err(format!("参数 {key} 必须是对象")),
    }
}

fn validate_bbox(value: &Value, key: &str) -> Result<Value, String> {
    let items = value
        .as_array()
        .ok_or_else(|| format!("参数 {key} 必须是 [x0,y0,x1,y1] 数组"))?;
    if items.len() != 4 {
        return Err(format!("参数 {key} 必须包含 4 个数字 [x0,y0,x1,y1]"));
    }
    for (index, item) in items.iter().enumerate() {
        number_from_value(item, &format!("{key}[{index}]"))?;
    }
    Ok(value.clone())
}

fn opt_bbox(args: &Value, key: &str) -> Result<Option<Value>, String> {
    match opt_value(args, key) {
        None => Ok(None),
        Some(value) => Ok(Some(validate_bbox(value, key)?)),
    }
}

fn validate_points(value: &Value, key: &str) -> Result<Value, String> {
    let rows = value
        .as_array()
        .ok_or_else(|| format!("参数 {key} 必须是 [[x,y], ...] 数组"))?;
    for (row_index, row) in rows.iter().enumerate() {
        let pair = row
            .as_array()
            .ok_or_else(|| format!("参数 {key}[{row_index}] 必须是 [x,y] 数组"))?;
        if pair.len() != 2 {
            return Err(format!("参数 {key}[{row_index}] 必须包含 2 个数字 [x,y]"));
        }
        for (col_index, item) in pair.iter().enumerate() {
            number_from_value(item, &format!("{key}[{row_index}][{col_index}]"))?;
        }
    }
    Ok(value.clone())
}

fn opt_points(args: &Value, key: &str) -> Result<Option<Value>, String> {
    match opt_value(args, key) {
        None => Ok(None),
        Some(value) => Ok(Some(validate_points(value, key)?)),
    }
}

fn opt_number_list(args: &Value, key: &str) -> Result<Option<Vec<f64>>, String> {
    match opt_array(args, key)? {
        None => Ok(None),
        Some(items) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                out.push(number_from_value(item, &format!("{key}[{index}]"))?);
            }
            Ok(Some(out))
        }
    }
}

fn opt_string_list(args: &Value, key: &str) -> Result<Option<Vec<String>>, String> {
    match opt_array(args, key)? {
        None => Ok(None),
        Some(items) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                match item {
                    Value::String(text) => out.push(text.clone()),
                    _ => return Err(format!("参数 {key}[{index}] 必须是字符串")),
                }
            }
            Ok(Some(out))
        }
    }
}

fn render_result(meta: Value) -> Result<ToolResult, String> {
    let path = meta
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| "渲染结果缺少 path 字段".to_string())?;
    let bytes = std::fs::read(path)
        .map_err(|err| format!("无法读取渲染图像 {}: {err}", path))?;
    Ok(ToolResult::Image { png: bytes, meta })
}

pub fn args_object(args: &Value) -> Result<&Value, String> {
    if args.is_object() {
        Ok(args)
    } else {
        Err("arguments 必须是 JSON 对象".to_string())
    }
}

// ---------------------------------------------------------------------------
// dispatch
// ---------------------------------------------------------------------------

pub fn call_tool(
    name: &str,
    args: &Value,
    data_root: Option<&Path>,
) -> Result<ToolResult, String> {
    let args = args_object(args)?;
    match name {
        "list_subjects" => {
            let value = mcp_ops::list_subjects(data_root)?;
            Ok(ToolResult::Json(value))
        }
        "list_series" => {
            let subject = req_string(args, "subject")?;
            let value = mcp_ops::list_series(&subject, data_root)?;
            Ok(ToolResult::Json(value))
        }
        "list_frames" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let status = opt_string(args, "status")?;
            let limit = i64_default(args, "limit", 40)?;
            let offset = i64_default(args, "offset", 0)?;
            let repeat = opt_string(args, "repeat")?;
            let value = mcp_ops::list_frames(
                &subject,
                &series,
                data_root,
                status.as_deref(),
                repeat.as_deref(),
                limit,
                offset,
            )?;
            Ok(ToolResult::Json(value))
        }
        "list_templates" => {
            let subject = req_string(args, "subject")?;
            let vertebra = opt_string(args, "vertebra")?;
            let series = opt_string(args, "series")?;
            let frame = opt_string(args, "frame")?;
            let value = mcp_ops::list_templates_with_frame(
                &subject,
                vertebra.as_deref(),
                data_root,
                series.as_deref(),
                frame.as_deref(),
            )?;
            Ok(ToolResult::Json(value))
        }
        "get_annotation_guide" => Ok(ToolResult::Text(mcp_ops::get_annotation_guide())),
        "propose_chain_from_seed" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let frame = req_string(args, "frame")?;
            let vertebra = req_string(args, "vertebra")?;
            let candidate = opt_object_value(args, "candidate")?;
            let cx = opt_f64(args, "cx")?;
            let cy = opt_f64(args, "cy")?;
            let lam = opt_f64(args, "lam")?;
            let phi_deg = opt_f64(args, "phi_deg")?;
            let sign = opt_i32(args, "sign")?;
            let template_version = opt_i32(args, "template_version")?;
            let template_source = opt_string(args, "template_source")?;
            let value = mcp_ops::propose_chain_from_seed(
                &subject,
                &series,
                &frame,
                &vertebra,
                candidate.as_ref(),
                cx,
                cy,
                lam,
                phi_deg,
                sign,
                template_version,
                template_source.as_deref(),
                data_root,
            )?;
            Ok(ToolResult::Json(value))
        }
        "adjust_candidate" => {
            let candidate = req_object_value(args, "candidate")?;
            let dx = f64_default(args, "dx", 0.0)?;
            let dy = f64_default(args, "dy", 0.0)?;
            let scale_factor = f64_default(args, "scale_factor", 1.0)?;
            let rotate_deg = f64_default(args, "rotate_deg", 0.0)?;
            let value = mcp_ops::adjust_candidate(
                &candidate,
                dx,
                dy,
                scale_factor,
                rotate_deg,
            )?;
            Ok(ToolResult::Json(value))
        }
        "fit_template" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let frame = req_string(args, "frame")?;
            let vertebra = req_string(args, "vertebra")?;
            let candidate = opt_object_value(args, "candidate")?;
            let cx = opt_f64(args, "cx")?;
            let cy = opt_f64(args, "cy")?;
            let lam = opt_f64(args, "lam")?;
            let phi_deg = opt_f64(args, "phi_deg")?;
            let sign = opt_i32(args, "sign")?;
            let template_version = opt_i32(args, "template_version")?;
            let template_source = opt_string(args, "template_source")?;
            let options = FitOptions {
                search_radius: f64_default(args, "search_radius", 24.0)?,
                scale_range: f64_default(args, "scale_range", 0.12)?,
                angle_range_deg: f64_default(args, "angle_range_deg", 10.0)?,
                max_candidates: i64_default(args, "max_candidates", 3)?.clamp(1, 5) as usize,
                temporal_window: opt_i64(args, "temporal_window")?.unwrap_or(0),
                denoise: bool_default(args, "denoise", true)?,
                invert: opt_bool(args, "invert")?,
            };
            let value = mcp_ops::fit_template(
                &subject,
                &series,
                &frame,
                &vertebra,
                candidate.as_ref(),
                cx,
                cy,
                lam,
                phi_deg,
                sign,
                template_version,
                template_source.as_deref(),
                &options,
                data_root,
            )?;
            Ok(ToolResult::Json(value))
        }
        "get_frame_context" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let frame = req_string(args, "frame")?;
            let previous_lookback = i64_default(args, "previous_lookback", 20)?;
            let include_annotations = bool_default(args, "include_annotations", true)?;
            let repeat = opt_string(args, "repeat")?;
            let value = mcp_ops::get_frame_context(
                &subject,
                &series,
                &frame,
                data_root,
                previous_lookback,
                include_annotations,
                repeat.as_deref(),
            )?;
            Ok(ToolResult::Json(value))
        }
        "render_template" => {
            let subject = req_string(args, "subject")?;
            let vertebra = req_string(args, "vertebra")?;
            let version = opt_i32(args, "version")?;
            let source = opt_string(args, "source")?;
            let options = TemplateRenderOptions {
                version,
                source: source.as_deref(),
                data_root,
                output_path: None,
            };
            let meta = mcp_ops::render_template(&subject, &vertebra, &options)?;
            render_result(meta)
        }
        "propose_chain_from_seeds" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let frame = req_string(args, "frame")?;
            let seeds = req_array(args, "seeds")?;
            for (index, seed) in seeds.iter().enumerate() {
                if !seed.is_object() {
                    return Err(format!("参数 seeds[{index}] 必须是对象"));
                }
            }
            let seeds_value = Value::Array(seeds.clone());
            let value = mcp_ops::propose_chain_from_seeds_value(
                &subject,
                &series,
                &frame,
                &seeds_value,
                None,
                None,
                data_root,
            )?;
            Ok(ToolResult::Json(value))
        }
        "render_candidate_sweep" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let frame = req_string(args, "frame")?;
            let vertebra = req_string(args, "vertebra")?;
            let candidate = req_object_value(args, "candidate")?;
            let angle_offsets = opt_number_list(args, "angle_offsets")?;
            let scale_factors = opt_number_list(args, "scale_factors")?;
            let temporal_window = opt_i64(args, "temporal_window")?;
            let denoise = bool_default(args, "denoise", true)?;
            let grid = bool_default(args, "grid", false)?;
            let tile_size = u32_default(args, "tile_size", 300)?;
            let mut options = CandidateSweepOptions::default();
            options.data_root = data_root;
            options.temporal_window = temporal_window;
            options.denoise = denoise;
            options.grid = grid;
            options.tile_size = tile_size;
            if let Some(values) = angle_offsets {
                options.angle_offsets = values;
            }
            if let Some(values) = scale_factors {
                options.scale_factors = values;
            }
            let meta = mcp_ops::render_candidate_sweep(
                &subject,
                &series,
                &frame,
                &vertebra,
                &candidate,
                &options,
            )?;
            render_result(meta)
        }
        "render_frame" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let frame = req_string(args, "frame")?;
            let candidates = match opt_value(args, "candidates") {
                None => None,
                Some(value @ Value::Object(_)) => Some(value.clone()),
                Some(Value::Array(items)) => {
                    for (index, item) in items.iter().enumerate() {
                        if !item.is_object() {
                            return Err(format!("参数 candidates[{index}] 必须是对象"));
                        }
                    }
                    Some(Value::Array(items.clone()))
                }
                Some(_) => return Err("参数 candidates 必须是对象或对象数组".to_string()),
            };
            let show_existing = bool_default(args, "show_existing", true)?;
            let grid = bool_default(args, "grid", true)?;
            let enhance = bool_default(args, "enhance", true)?;
            let denoise = bool_default(args, "denoise", true)?;
            let temporal_window = opt_i64(args, "temporal_window")?;
            let invert = opt_bool(args, "invert")?;
            let crop_bbox = opt_bbox(args, "crop_bbox")?;
            let zoom = opt_f64(args, "zoom")?;
            let max_size = u32_default(args, "max_size", 640)?;
            let grid_step = opt_f64(args, "grid_step")?;
            let title = opt_string(args, "title")?.unwrap_or_default();
            let auto_crop = bool_default(args, "auto_crop", false)?;
            let repeat = opt_string(args, "repeat")?;
            let options = RenderFrameOptions {
                candidates,
                data_root,
                show_existing,
                grid,
                enhance,
                denoise,
                temporal_window,
                invert,
                crop_bbox,
                zoom,
                max_size,
                grid_step,
                output_path: None,
                title: &title,
                auto_crop,
                repeat: repeat.as_deref(),
            };
            let meta = mcp_ops::render_frame(&subject, &series, &frame, &options)?;
            render_result(meta)
        }
        "render_template_atlas" => {
            let subject = req_string(args, "subject")?;
            let template_version = opt_i32(args, "template_version")?;
            let template_source = opt_string(args, "template_source")?;
            let max_size = u32_default(args, "max_size", 1100)?;
            let grid = bool_default(args, "grid", false)?;
            let denoise = bool_default(args, "denoise", true)?;
            let options = TemplateAtlasOptions {
                template_version,
                template_source: template_source.as_deref(),
                max_size,
                grid,
                denoise,
                output_path: None,
                data_root,
            };
            let meta = mcp_ops::render_template_atlas(&subject, &options)?;
            render_result(meta)
        }
        "render_landmarks" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let frame = req_string(args, "frame")?;
            let landmarks = req_array(args, "landmarks")?;
            for (index, item) in landmarks.iter().enumerate() {
                if !item.is_object() {
                    return Err(format!("参数 landmarks[{index}] 必须是对象"));
                }
            }
            let bbox = opt_bbox(args, "bbox")?;
            let zoom = opt_f64(args, "zoom")?;
            let grid = bool_default(args, "grid", true)?;
            let max_size = u32_default(args, "max_size", 640)?;
            let temporal_window = opt_i64(args, "temporal_window")?;
            let denoise = bool_default(args, "denoise", true)?;
            let options = LandmarksOptions {
                bbox,
                zoom,
                grid,
                grid_step: None,
                max_size,
                temporal_window,
                denoise,
                output_path: None,
                data_root,
            };
            let meta = mcp_ops::render_landmarks(
                &subject,
                &series,
                &frame,
                landmarks,
                &options,
            )?;
            render_result(meta)
        }
        "render_grid" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let frame = req_string(args, "frame")?;
            let bbox = opt_bbox(args, "bbox")?;
            let rows = u32_default(args, "rows", 4)?;
            let cols = u32_default(args, "cols", 4)?;
            let max_size = u32_default(args, "max_size", 640)?;
            let denoise = bool_default(args, "denoise", true)?;
            let temporal_window = opt_i64(args, "temporal_window")?;
            let title = opt_string(args, "title")?.unwrap_or_default();
            let options = GridOptions {
                bbox,
                rows,
                cols,
                max_size,
                enhance: true,
                denoise,
                temporal_window,
                invert: None,
                output_path: None,
                title: &title,
                data_root,
            };
            let meta = mcp_ops::render_grid(&subject, &series, &frame, &options)?;
            render_result(meta)
        }
        "render_vertebra" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let frame = req_string(args, "frame")?;
            let vertebra = req_string(args, "vertebra")?;
            let candidate = opt_object_value(args, "candidate")?;
            let template_version = opt_i32(args, "template_version")?;
            let template_source = opt_string(args, "template_source")?;
            let zoom = f64_default(args, "zoom", 3.0)?;
            let grid_step = f64_default(args, "grid_step", 25.0)?;
            let show_existing = bool_default(args, "show_existing", true)?;
            let denoise = bool_default(args, "denoise", true)?;
            let temporal_window = opt_i64(args, "temporal_window")?;
            let focus_endplate = bool_default(args, "focus_endplate", false)?;
            let max_size = u32_default(args, "max_size", 512)?;
            let repeat = opt_string(args, "repeat")?;
            let options = RenderVertebraOptions {
                candidate,
                template_version,
                template_source: template_source.as_deref(),
                zoom,
                grid_step,
                show_existing,
                focus_endplate,
                max_size,
                denoise,
                temporal_window,
                repeat: repeat.as_deref(),
                data_root,
                ..Default::default()
            };
            let meta = mcp_ops::render_vertebra(
                &subject,
                &series,
                &frame,
                &vertebra,
                &options,
            )?;
            render_result(meta)
        }
        "save_draft" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let frame = req_string(args, "frame")?;
            let vertebra = req_string(args, "vertebra")?;
            let mut params = Map::new();
            for (key, value) in [
                ("cx", opt_f64(args, "cx")?.map(|v| json!(v))),
                ("cy", opt_f64(args, "cy")?.map(|v| json!(v))),
                ("lam", opt_f64(args, "lam")?.map(|v| json!(v))),
                ("phi_deg", opt_f64(args, "phi_deg")?.map(|v| json!(v))),
                ("sign", opt_i32(args, "sign")?.map(|v| json!(v))),
                (
                    "template_version",
                    opt_i32(args, "template_version")?.map(|v| json!(v)),
                ),
                (
                    "template_source",
                    opt_string(args, "template_source")?.map(|v| json!(v)),
                ),
                ("bbox", opt_bbox(args, "bbox")?),
                ("quad", opt_points(args, "quad")?),
                ("endplate_points", opt_points(args, "endplate_points")?),
                (
                    "endplate_angle_deg",
                    opt_f64(args, "endplate_angle_deg")?.map(|v| json!(v)),
                ),
            ] {
                if let Some(value) = value {
                    params.insert(key.to_string(), value);
                }
            }
            let overwrite_confirmed = bool_default(args, "overwrite_confirmed", false)?;
            let repeat = opt_string(args, "repeat")?;
            let options = SaveDraftOptions {
                source: "llm",
                overwrite_confirmed,
                data_root,
                repeat: repeat.as_deref(),
            };
            let value = mcp_ops::save_draft(
                &subject,
                &series,
                &frame,
                &vertebra,
                &Value::Object(params),
                &options,
            )?;
            Ok(ToolResult::Json(value))
        }
        "save_drafts" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let frame = req_string(args, "frame")?;
            let candidates = req_array(args, "candidates")?;
            for (index, candidate) in candidates.iter().enumerate() {
                if !candidate.is_object() {
                    return Err(format!("参数 candidates[{index}] 必须是对象"));
                }
            }
            let overwrite_confirmed = bool_default(args, "overwrite_confirmed", false)?;
            let repeat = opt_string(args, "repeat")?;
            let options = SaveDraftOptions {
                source: "llm",
                overwrite_confirmed,
                data_root,
                repeat: repeat.as_deref(),
            };
            let value = mcp_ops::save_drafts(
                &subject,
                &series,
                &frame,
                candidates,
                &options,
            )?;
            Ok(ToolResult::Json(value))
        }
        "mark_missing" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let frame = req_string(args, "frame")?;
            let vertebra = req_string(args, "vertebra")?;
            let reason = opt_string(args, "reason")?.unwrap_or_else(|| "occluded".to_string());
            let note = opt_string(args, "note")?.unwrap_or_default();
            let overwrite_confirmed = bool_default(args, "overwrite_confirmed", false)?;
            let repeat = opt_string(args, "repeat")?;
            let options = MarkMissingOptions {
                reason: &reason,
                note: &note,
                overwrite_confirmed,
                source: "llm",
                data_root,
                repeat: repeat.as_deref(),
            };
            let value = mcp_ops::mark_missing(
                &subject,
                &series,
                &frame,
                &vertebra,
                &options,
            )?;
            Ok(ToolResult::Json(value))
        }
        "track_from_previous" => {
            let subject = req_string(args, "subject")?;
            let series = req_string(args, "series")?;
            let frame = req_string(args, "frame")?;
            let vertebrae = opt_string_list(args, "vertebrae")?;
            let max_lookback = i64_default(args, "max_lookback", 30)?;
            let repeat = opt_string(args, "repeat")?;
            let value = mcp_ops::track_from_previous(
                &subject,
                &series,
                &frame,
                vertebrae.as_deref(),
                data_root,
                max_lookback,
                repeat.as_deref(),
            )?;
            Ok(ToolResult::Json(value))
        }
        "get_qc_issues" => {
            let subject = req_string(args, "subject")?;
            let limit = i64_default(args, "limit", 100)?;
            let repeat = opt_string(args, "repeat")?;
            let value = mcp_ops::get_qc_issues(
                &subject,
                data_root,
                limit,
                repeat.as_deref(),
                None,
            )?;
            Ok(ToolResult::Json(value))
        }
        other => Err(format!("未知工具: {other}")),
    }
}
