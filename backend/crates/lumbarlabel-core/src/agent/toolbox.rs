//! Whitelisted tool execution bound to a single agent job scope.
//!
//! Mirrors ``src/lumbarlabel/core/agent/toolbox.py``.  Every write goes through
//! the draft-only MCP operations; confirmed records and non-LLM drafts are
//! never overwritten, and blind/repeat scope never reads primary annotations.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Map, Value};

use super::config::{clamp_int, AgentConfig};
use super::jobs::AgentJob;
use super::preview::take_render_preview;
use super::tools::{
    compact_meta, is_read_only_tool, is_review_tool, is_write_tool, tool_defs,
};
use crate::json_util::{py_float, py_i32, py_int, py_str, py_truthy};
use crate::mcp_candidates::adjust_candidate;
use crate::mcp_chain::{propose_chain_from_seed, propose_chain_from_seeds};
use crate::mcp_data;
use crate::mcp_drafts::{self, MarkMissingOptions, SaveDraftOptions};
use crate::mcp_frame_render::{
    render_frame, render_vertebra, RenderFrameOptions, RenderVertebraOptions,
};
use crate::mcp_guide::get_annotation_guide;
use crate::mcp_render::{
    render_grid, render_landmarks, render_template, GridOptions, LandmarksOptions,
    TemplateRenderOptions,
};
use crate::mcp_tracking::track_from_previous;
use crate::models::{frame_status, FrameAnnotation, Measurement, VERTEBRAE};
use crate::paths::resolve_path;
use crate::series::{self, Series};
use crate::session::Session;
use crate::spine_enhance::{render_bone_enhanced, BoneEnhanceOptions};
use crate::spine_localize::{locate_vertebrae, LocateOptions};
use crate::template_fit::{fit_template, FitOptions};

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

fn get_arg<'a>(args: &'a Value, key: &str) -> Option<&'a Value> {
    args.get(key).filter(|value| !value.is_null())
}

fn arg_truthy_str(args: &Value, key: &str, default: &str) -> String {
    match args.get(key) {
        Some(value) if py_truthy(value) => py_str(value),
        _ => default.to_string(),
    }
}

fn arg_bool(args: &Value, key: &str, default: bool) -> bool {
    match args.get(key) {
        Some(value) => py_truthy(value),
        None => default,
    }
}

fn arg_float(args: &Value, key: &str, default: f64) -> Result<f64, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => py_float(value).map_err(|_| format!("{key} must be numeric")),
    }
}

/// Python `float(args.get(key, default) or default)` semantics.
fn arg_float_truthy(args: &Value, key: &str, default: f64) -> Result<f64, String> {
    match args.get(key) {
        Some(value) if py_truthy(value) => {
            py_float(value).map_err(|_| format!("{key} must be numeric"))
        }
        _ => Ok(default),
    }
}

fn arg_opt_i32(args: &Value, key: &str) -> Result<Option<i32>, String> {
    match get_arg(args, key) {
        None => Ok(None),
        Some(value) => py_i32(value).map(Some),
    }
}

fn arg_opt_i64(args: &Value, key: &str) -> Result<Option<i64>, String> {
    match get_arg(args, key) {
        None => Ok(None),
        Some(value) => py_int(value).map(Some),
    }
}

fn arg_opt_f64(args: &Value, key: &str) -> Result<Option<f64>, String> {
    match get_arg(args, key) {
        None => Ok(None),
        Some(value) => py_float(value)
            .map(Some)
            .map_err(|_| format!("{key} must be numeric")),
    }
}

fn arg_opt_string(args: &Value, key: &str) -> Option<String> {
    get_arg(args, key).map(py_str)
}

fn arg_opt_bool(args: &Value, key: &str) -> Option<bool> {
    get_arg(args, key).map(py_truthy)
}

/// Canonical serialization of tool arguments for duplicate-call detection:
/// object keys are recursively sorted, arrays keep their order.
fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    let key_text = serde_json::to_string(key).unwrap_or_default();
                    format!("{key_text}:{}", canonical_json(&map[key]))
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canonical_json).collect();
            format!("[{}]", parts.join(","))
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

const REPEAT_CALL_ERROR: &str = "重复调用：与上一步相同的工具和参数已执行过，不会提供新信息。请改用下一步：fit_template / render_vertebra / adjust_candidate / save_draft / mark_missing。";

fn observation_limit_error(limit_label: &str) -> String {
    format!(
        "已达到观察上限（{limit_label}）。请不要继续观察，直接用已有信息执行 fit_template / render_vertebra / adjust_candidate，或 save_draft / mark_missing。"
    )
}

fn is_llm_source(source: &str) -> bool {
    source.to_lowercase().starts_with("llm")
}

pub(crate) fn validate_adjust_measurement(
    annotation: &FrameAnnotation,
    vertebra: &str,
) -> Result<Measurement, String> {
    if !VERTEBRAE.contains(&vertebra) {
        return Err(format!(
            "adjust_annotation 需要合法的 vertebra（L1..S1），收到 '{}'",
            vertebra
        ));
    }
    if let Some(record) = annotation.missing.get(vertebra) {
        if record.review_state == "confirmed" {
            return Err(format!(
                "{vertebra}: 已确认为缺失记录，不能由 AI 微调或覆盖；仅支持微调已有的 AI 草稿标注"
            ));
        }
        if record.review_state == "draft" && !is_llm_source(&record.source) {
            let source = if record.source.is_empty() {
                "unknown".to_string()
            } else {
                record.source.clone()
            };
            return Err(format!(
                "{vertebra}: 已有人工缺失草稿（source={source}），人工草稿不能由 AI 覆盖；仅支持微调已有的 AI 草稿标注"
            ));
        }
        return Err(format!(
            "{vertebra}: 当前是缺失记录，仅支持微调已有的 AI 草稿标注"
        ));
    }
    let Some(measurement) = annotation.vertebrae.get(vertebra) else {
        return Err(format!(
            "{vertebra}: 没有已有的 AI 草稿标注；仅支持微调已有的 AI 草稿标注"
        ));
    };
    if measurement.review_state == "confirmed" {
        return Err(format!(
            "{vertebra}: 已确认记录不能由 AI 微调或覆盖"
        ));
    }
    if measurement.review_state != "draft" {
        return Err(format!(
            "{vertebra}: 当前标注状态为 {}，仅支持微调已有的 AI 草稿标注",
            measurement.review_state
        ));
    }
    if !is_llm_source(&measurement.source) {
        let source = if measurement.source.is_empty() {
            "unknown".to_string()
        } else {
            measurement.source.clone()
        };
        return Err(format!(
            "{vertebra}: 已有人工草稿（source={source}），人工草稿不能由 AI 覆盖；仅支持微调已有的 AI 草稿标注"
        ));
    }
    Ok(measurement.clone())
}

fn measurement_to_candidate(
    session: &Session,
    measurement: &Measurement,
) -> Result<Value, String> {
    let vertebra = measurement.vertebra.as_str();
    if !VERTEBRAE.contains(&vertebra) {
        return Err(format!("unknown vertebra: {vertebra}"));
    }
    let source = measurement.template_source.trim();
    let template = mcp_data::pick_template(
        session,
        vertebra,
        Some(measurement.template_version),
        if source.is_empty() { None } else { Some(source) },
    )
    .or_else(|_| {
        mcp_data::pick_template(
            session,
            vertebra,
            Some(measurement.template_version),
            None,
        )
    })
    .or_else(|_| mcp_data::pick_template(session, vertebra, None, None))?;
    let (cx, cy, lam, phi) = match &measurement.transform {
        Some(transform) => (
            transform.cx,
            transform.cy,
            transform.lam,
            transform.phi_deg,
        ),
        None => {
            let cx = measurement.centroid[0];
            let cy = measurement.centroid[1];
            let phi = crate::geometry::wrap_deg(
                measurement.angle_deg - template.endplate.angle_deg,
            );
            let area_lam = if measurement.area_px2 > 0.0 && template.area_px2 > 0.0 {
                Some((measurement.area_px2 / template.area_px2).sqrt())
            } else {
                None
            };
            let lam = area_lam
                .or_else(|| {
                    let measured = measurement.linear_size_px();
                    if measured > 0.0 && template.linear_size_px > 0.0 {
                        Some(measured / template.linear_size_px)
                    } else {
                        None
                    }
                })
                .unwrap_or(1.0);
            (cx, cy, lam, phi)
        }
    };
    let (cx, cy, lam, phi) = crate::mcp_candidates::normalize_transform(
        cx,
        cy,
        lam,
        phi,
        "adjust candidate",
    )?;
    Ok(json!({
        "vertebra": vertebra,
        "cx": cx,
        "cy": cy,
        "lam": lam,
        "phi_deg": phi,
        "sign": measurement.sign,
        "template_version": template.version,
        "template_source": template.source_image,
    }))
}

/// Validate an adjust target and build its seeded standard candidate from the
/// active scope (primary frame or repeat annotations only).
pub fn adjust_annotation_seed_candidate(
    root: &Path,
    image_path: &Path,
    repeat: Option<&str>,
    vertebra: &str,
) -> Result<Value, String> {
    let (width, height) = image::image_dimensions(image_path)
        .map_err(|err| format!("cannot open image {}: {err}", image_path.display()))?;
    let mut session = Session::new(root).map_err(|err| err.to_string())?;
    let annotation = match repeat {
        Some(repeat_id) => session
            .open_repeat(image_path, repeat_id, width as i32, height as i32)
            .map_err(|err| err.to_string())?,
        None => session.open_image(image_path, width as i32, height as i32),
    };
    let measurement = validate_adjust_measurement(&annotation, vertebra)?;
    measurement_to_candidate(&session, &measurement)
        .map_err(|err| format!("无法生成 {vertebra} 的起始候选：{err}"))
}

#[derive(Debug, Clone, Copy)]
struct ObservationBudget {
    locate_vertebrae: usize,
    render_bone_enhanced: usize,
    render_frame: usize,
    render_template: usize,
    render_vertebra: usize,
    grid_landmarks: usize,
    fit_template: usize,
    fit_template_per_vertebra: Option<usize>,
    adjust_candidate: Option<usize>,
}

fn observation_budget(task: &str) -> Option<ObservationBudget> {
    match task {
        "annotate_vertebra" => Some(ObservationBudget {
            locate_vertebrae: 1,
            render_bone_enhanced: 1,
            render_frame: 1,
            render_template: 1,
            render_vertebra: 3,
            grid_landmarks: 1,
            fit_template: 2,
            fit_template_per_vertebra: None,
            adjust_candidate: Some(2),
        }),
        "annotate_frame" => Some(ObservationBudget {
            locate_vertebrae: 1,
            render_bone_enhanced: 1,
            render_frame: 2,
            render_template: 1,
            render_vertebra: 4,
            grid_landmarks: 1,
            fit_template: 8,
            fit_template_per_vertebra: Some(2),
            adjust_candidate: Some(6),
        }),
        "adjust_annotation" => Some(ObservationBudget {
            locate_vertebrae: 0,
            render_bone_enhanced: 1,
            render_frame: 0,
            render_template: 1,
            render_vertebra: 2,
            grid_landmarks: 0,
            fit_template: 2,
            fit_template_per_vertebra: None,
            adjust_candidate: Some(2),
        }),
        "review" => Some(ObservationBudget {
            locate_vertebrae: 1,
            render_bone_enhanced: 1,
            render_frame: 1,
            render_template: 1,
            render_vertebra: 2,
            grid_landmarks: 1,
            fit_template: 0,
            fit_template_per_vertebra: None,
            adjust_candidate: Some(0),
        }),
        // Each frame of a batch tracking job gets a fresh toolbox, so these
        // limits are naturally per frame.
        "track_frames" => Some(ObservationBudget {
            locate_vertebrae: 1,
            render_bone_enhanced: 1,
            render_frame: 1,
            render_template: 1,
            render_vertebra: 2,
            grid_landmarks: 1,
            fit_template: 4,
            fit_template_per_vertebra: None,
            adjust_candidate: None,
        }),
        _ => None,
    }
}

fn tool_vertebra_arg(args: &Value) -> String {
    if let Some(value) = args.get("vertebra").filter(|value| py_truthy(value)) {
        return py_str(value);
    }
    if let Some(value) = args
        .get("candidate")
        .and_then(|candidate| candidate.get("vertebra"))
        .filter(|value| py_truthy(value))
    {
        return py_str(value);
    }
    String::new()
}

#[derive(Debug, Default)]
struct ToolCallGuard {
    last_signature: Option<String>,
    locate_vertebrae: usize,
    render_bone_enhanced: usize,
    render_frame: usize,
    render_template: usize,
    render_vertebra: usize,
    grid_landmarks: usize,
    fit_template: usize,
    adjust_candidate: usize,
    fit_by_vertebra: HashMap<String, usize>,
}

/// Runtime state for one job (or one frame of a batch tracking job).
pub struct AgentToolbox {
    pub job: Arc<AgentJob>,
    pub config: AgentConfig,
    pub workdir: PathBuf,
    pub root: PathBuf,
    pub data_root: PathBuf,
    pub subject_name: String,
    pub entry: Series,
    pub series_name: String,
    pub image_path: PathBuf,
    pub frame_name: String,
    pub repeat: Option<String>,
    pub width: i32,
    pub height: i32,
    pub task: String,
    pub target_vertebra: Option<String>,
    pub allowed_write_vertebrae: Option<HashSet<String>>,
    pub allowed: HashSet<String>,
    pub drafts: Vec<Value>,
    pub missing: Vec<Value>,
    pub history_before: BTreeMap<PathBuf, Option<Vec<u8>>>,
    pub wrote: bool,
    pub latest_preview: Option<Vec<u8>>,
    pub last_write_summary: String,
    render_counter: usize,
    written_vertebrae: HashSet<String>,
    candidate_cache: HashMap<String, Value>,
    /// Levels returned by a full-frame locate_vertebrae call (batch tasks).
    locate_full_levels: Option<HashSet<String>>,
    target_levels: Vec<String>,
    call_guard: ToolCallGuard,
}

impl AgentToolbox {
    pub fn new(
        manager_data_root: &Path,
        job: Arc<AgentJob>,
        config: AgentConfig,
        workdir: PathBuf,
        frame_name: Option<&str>,
        allowed_vertebrae: Option<HashSet<String>>,
    ) -> Result<Self, String> {
        fs::create_dir_all(&workdir)
            .map_err(|err| format!("无法创建临时目录 {}：{err}", workdir.display()))?;
        let root = match &job.subject_root {
            Some(path) => resolve_path(path),
            None => {
                mcp_data::resolve_subject(job.subject.as_str(), Some(manager_data_root))
                    .map_err(|err| err.to_string())?
            }
        };
        let data_root = root
            .parent()
            .map(|path| path.to_path_buf())
            .unwrap_or_else(|| manager_data_root.to_path_buf());
        let subject_name = root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let entry = series::resolve_series(&root, &job.series)?;
        let series_name = entry.name.clone();
        let selected_frame = frame_name.unwrap_or(job.frame.as_str());
        let image_path = series::resolve_frame(&entry, selected_frame)?;
        let frame_name_owned = image_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let repeat = job.repeat.clone();
        let (width, height) = image::image_dimensions(&image_path)
            .map_err(|err| format!("cannot open image {}: {err}", image_path.display()))?;
        let width = width as i32;
        let height = height as i32;
        let task = if job.task == "track_frames" {
            "annotate_frame".to_string()
        } else {
            job.task.clone()
        };
        let target_vertebra = if job.task != "track_frames" {
            job.vertebra.clone()
        } else {
            None
        };
        let mut allowed: HashSet<String> = HashSet::new();
        if task == "adjust_annotation" {
            for name in [
                "get_annotation_guide",
                "get_frame_context",
                "list_templates",
                "render_template",
                "render_bone_enhanced",
                "render_vertebra",
                "fit_template",
                "adjust_candidate",
                "save_draft",
            ] {
                allowed.insert(name.to_string());
            }
        } else if task == "review" {
            for name in super::tools::tool_names() {
                if is_review_tool(name) {
                    allowed.insert(name.to_string());
                }
            }
        } else {
            for name in super::tools::tool_names() {
                if is_read_only_tool(name) || is_write_tool(name) {
                    allowed.insert(name.to_string());
                }
            }
        }
        if task == "annotate_vertebra" {
            allowed.remove("get_qc_issues");
            allowed.remove("save_drafts");
            allowed.remove("propose_chain_from_seeds");
        } else if task == "annotate_frame" {
            allowed.remove("get_qc_issues");
        }
        if repeat.is_some() {
            allowed.remove("track_from_previous");
            allowed.remove("get_qc_issues");
        }
        let allowed_write_vertebrae = if task == "adjust_annotation" {
            target_vertebra
                .as_ref()
                .map(|level| HashSet::from([level.clone()]))
                .or_else(|| allowed_vertebrae.clone())
        } else {
            allowed_vertebrae.clone()
        };
        let target_levels: Vec<String> = if task == "adjust_annotation" {
            target_vertebra
                .as_ref()
                .map(|level| vec![level.clone()])
                .unwrap_or_default()
        } else if task == "review" {
            Vec::new()
        } else if let Some(allowed) = &allowed_vertebrae {
            VERTEBRAE
                .iter()
                .filter(|level| allowed.contains(**level))
                .map(|level| (*level).to_string())
                .collect()
        } else if task == "annotate_vertebra" {
            target_vertebra
                .as_ref()
                .map(|level| vec![level.clone()])
                .unwrap_or_default()
        } else if task == "annotate_frame" {
            let session = Session::new(&root).map_err(|err| err.to_string())?;
            let mut template_levels: Vec<String> = VERTEBRAE
                .iter()
                .filter(|level| session.template(level).is_some())
                .map(|level| (*level).to_string())
                .collect();
            if template_levels.is_empty() {
                template_levels =
                    VERTEBRAE.iter().map(|level| (*level).to_string()).collect();
            }
            // Only target levels that have no measurement or missing record
            // in the active scope yet. In blind/repeat scope this reads the
            // repeat annotation file exclusively (never the primary frame).
            let annotation = match repeat.as_deref() {
                Some(repeat_id) => session
                    .store
                    .load_repeat(&image_path, repeat_id, width, height)
                    .map_err(|err| err.to_string())?,
                None => session.load_frame_for(&image_path, width, height),
            };
            let recorded: HashSet<String> = annotation
                .vertebrae
                .keys()
                .chain(annotation.missing.keys())
                .cloned()
                .collect();
            template_levels
                .into_iter()
                .filter(|level| !recorded.contains(level))
                .collect()
        } else {
            Vec::new()
        };
        let mut candidate_cache: HashMap<String, Value> = HashMap::new();
        if task == "adjust_annotation" {
            let target = target_vertebra.clone().ok_or_else(|| {
                "adjust_annotation requires a valid target vertebra".to_string()
            })?;
            let candidate = adjust_annotation_seed_candidate(
                &root,
                &image_path,
                repeat.as_deref(),
                &target,
            )?;
            candidate_cache.insert(target, candidate);
        }
        Ok(Self {
            job,
            config,
            workdir,
            root,
            data_root,
            subject_name,
            entry,
            series_name,
            image_path,
            frame_name: frame_name_owned,
            repeat,
            width,
            height,
            task,
            target_vertebra,
            allowed_write_vertebrae,
            allowed,
            drafts: Vec::new(),
            missing: Vec::new(),
            history_before: BTreeMap::new(),
            wrote: false,
            latest_preview: None,
            last_write_summary: String::new(),
            render_counter: 0,
            written_vertebrae: HashSet::new(),
            candidate_cache,
            locate_full_levels: None,
            target_levels,
            call_guard: ToolCallGuard::default(),
        })
    }

    /// Tool schemas exposed to the model, preserving Python definition order.
    pub fn tool_schemas(&self) -> Vec<Value> {
        tool_defs()
            .iter()
            .filter(|(name, _)| self.allowed.contains(*name))
            .map(|(_, schema)| schema.clone())
            .collect()
    }

    fn render_path(&mut self, suffix: &str) -> PathBuf {
        self.render_counter += 1;
        self.workdir
            .join(format!("render_{}.{}", self.render_counter, suffix))
    }

    /// Absolute annotation file path this job would write.
    pub fn write_target_path(&self) -> Result<PathBuf, String> {
        let session = Session::new(&self.root).map_err(|err| err.to_string())?;
        match &self.repeat {
            Some(repeat) => session
                .store
                .repeat_path(&self.image_path, repeat)
                .map_err(|err| err.to_string()),
            None => Ok(session.store.frame_path(&self.image_path)),
        }
    }

    fn check_write_scope(&self, vertebra: &str) -> Result<(), String> {
        if self.task == "review" {
            return Err("review task is read-only".to_string());
        }
        if !VERTEBRAE.contains(&vertebra) {
            return Err(format!("unknown vertebra: {vertebra}"));
        }
        if self.task == "adjust_annotation" {
            let Some(target) = self.target_vertebra.as_deref() else {
                return Err("adjust_annotation 缺少目标椎体".to_string());
            };
            if vertebra != target {
                return Err(format!(
                    "adjust_annotation 仅允许调整当前选中的 AI 草稿 {target}，拒绝写入 {vertebra}"
                ));
            }
        }
        if self.task == "annotate_vertebra" {
            if let Some(target) = self.target_vertebra.as_deref() {
                if vertebra != target {
                    return Err(format!(
                        "this task only allows {target}; refusing to write {vertebra}"
                    ));
                }
            }
        }
        if let Some(allowed) = &self.allowed_write_vertebrae {
            if !allowed.contains(vertebra) {
                return Err(format!(
                    "{vertebra} is not a pending target level for {}",
                    self.frame_name
                ));
            }
        }
        Ok(())
    }

    fn remember_candidates(&mut self, result: &Value) {
        let Some(items) = result.get("candidates").and_then(Value::as_array) else {
            return;
        };
        for item in items {
            let Some(map) = item
                .as_object()
                .and_then(|map| {
                    map.get("candidate")
                        .and_then(Value::as_object)
                        .or(Some(map))
                })
            else {
                continue;
            };
            let level = match map.get("vertebra") {
                Some(value) if py_truthy(value) => py_str(value),
                _ => continue,
            };
            if !VERTEBRAE.contains(&level.as_str()) {
                continue;
            }
            let mut cached = Map::new();
            cached.insert("vertebra".to_string(), Value::String(level.clone()));
            for key in [
                "cx",
                "cy",
                "lam",
                "phi_deg",
                "sign",
                "template_version",
                "template_source",
            ] {
                if let Some(value) = map.get(key).filter(|value| !value.is_null()) {
                    cached.insert(key.to_string(), value.clone());
                }
            }
            let complete = ["cx", "cy", "lam", "phi_deg"]
                .iter()
                .all(|key| cached.contains_key(*key));
            if complete {
                self.candidate_cache.insert(level, Value::Object(cached));
            }
        }
    }

    pub fn required_levels(&self) -> &[String] {
        &self.target_levels
    }

    /// Levels required for this task that have not yet been saved or marked missing.
    pub fn pending_remaining(&self) -> Vec<String> {
        self.target_levels
            .iter()
            .filter(|level| !self.written_vertebrae.contains(*level))
            .cloned()
            .collect()
    }

    pub fn write_complete(&self) -> bool {
        if self.task == "review" {
            return false;
        }
        !self.target_levels.is_empty()
            && self
                .target_levels
                .iter()
                .all(|level| self.written_vertebrae.contains(level))
    }

    /// Human-readable final summary for an automatically-completed write turn.
    pub fn completion_summary(&self) -> String {
        let ordered_levels = |items: &[Value]| -> Vec<String> {
            let mut levels: Vec<String> = Vec::new();
            for item in items {
                let level = item.get("vertebra").map(py_str).unwrap_or_default();
                if !level.is_empty() && !levels.contains(&level) {
                    levels.push(level);
                }
            }
            levels.sort_by_key(|level| {
                VERTEBRAE
                    .iter()
                    .position(|candidate| candidate == level)
                    .unwrap_or(usize::MAX)
            });
            levels
        };
        let drafts = ordered_levels(&self.drafts);
        let missing = ordered_levels(&self.missing);
        let mut parts: Vec<String> = Vec::new();
        if !drafts.is_empty() {
            parts.push(format!("已保存 {} 草稿", drafts.join("、")));
        }
        if !missing.is_empty() {
            parts.push(format!("已标记 {} 缺失", missing.join("、")));
        }
        if parts.is_empty() {
            if self.last_write_summary.is_empty() {
                "已完成写入".to_string()
            } else {
                self.last_write_summary.clone()
            }
        } else {
            parts.join("；")
        }
    }

    /// Enrich template summary items with initial scale hints relative to this frame.
    fn enrich_templates(&self, value: &mut Value) {
        let Some(templates) = value.get_mut("templates").and_then(Value::as_object_mut) else {
            return;
        };
        for items in templates.values_mut() {
            let Some(items) = items.as_array_mut() else { continue };
            for item in items {
                let Some(map) = item.as_object_mut() else { continue };
                let source_size = map
                    .get("source_image_size")
                    .and_then(Value::as_array)
                    .cloned();
                let Some(source_size) = source_size else { continue };
                if source_size.len() != 2 {
                    continue;
                }
                let (Some(sw), Some(sh)) = (source_size[0].as_f64(), source_size[1].as_f64())
                else {
                    continue;
                };
                if sw <= 0.0 || sh <= 0.0 {
                    continue;
                }
                let width_ratio = self.width as f64 / sw;
                let height_ratio = self.height as f64 / sh;
                let hint = (width_ratio + height_ratio) / 2.0;
                let same_size = sw.round() as i32 == self.width
                    && sh.round() as i32 == self.height;
                map.insert(
                    "matches_current_frame_size".to_string(),
                    Value::Bool(same_size),
                );
                map.insert(
                    "initial_lam_hint".to_string(),
                    json!(crate::json_util::round_n(hint, 4)),
                );
            }
        }
    }

    /// Take the latest rendered preview image (if any) for the job snapshot.
    pub fn take_latest_preview(&mut self) -> Option<Vec<u8>> {
        self.latest_preview.take()
    }

    fn same_frame_vertebra(left: &Value, right: &Value) -> bool {
        left.get("frame") == right.get("frame")
            && left.get("vertebra") == right.get("vertebra")
    }

    fn upsert_draft(&mut self, entry: Value) {
        self.missing
            .retain(|item| !Self::same_frame_vertebra(item, &entry));
        self.drafts
            .retain(|item| !Self::same_frame_vertebra(item, &entry));
        self.drafts.push(entry);
    }

    fn upsert_missing(&mut self, entry: Value) {
        self.drafts
            .retain(|item| !Self::same_frame_vertebra(item, &entry));
        self.missing
            .retain(|item| !Self::same_frame_vertebra(item, &entry));
        self.missing.push(entry);
    }

    // -- read / render tools -------------------------------------------------

    fn tool_get_annotation_guide(
        &mut self,
        _args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        Ok((Value::String(get_annotation_guide()), Vec::new()))
    }

    fn repeat_annotation(&self) -> Result<FrameAnnotation, String> {
        let session = Session::new(&self.root).map_err(|err| err.to_string())?;
        let repeat = self
            .repeat
            .as_deref()
            .ok_or_else(|| "repeat scope missing".to_string())?;
        session
            .store
            .load_repeat(&self.image_path, repeat, self.width, self.height)
            .map_err(|err| err.to_string())
    }

    fn tool_get_frame_context(
        &mut self,
        _args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        if self.repeat.is_none() {
            let mut context = mcp_data::get_frame_context(
                self.subject_name.as_str(),
                &self.series_name,
                &self.frame_name,
                Some(self.data_root.as_path()),
                10,
                true,
                None,
            )?;
            self.enrich_templates(&mut context);
            return Ok((context, Vec::new()));
        }
        // Repeat scope: only repeat files may be inspected; primary annotations
        // are never read. Annotation tasks treat the repeat as blind.
        let annotation = self.repeat_annotation()?;
        let list_result = mcp_data::list_templates(
            self.subject_name.as_str(),
            None,
            Some(self.data_root.as_path()),
        )?;
        let templates = list_result
            .get("templates")
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new()));
        let image_size = Value::Array(vec![
            Value::from(self.width),
            Value::from(self.height),
        ]);
        let required: Vec<Value> = VERTEBRAE
            .iter()
            .map(|level| Value::String((*level).to_string()))
            .collect();
        let mut map = Map::new();
        map.insert("subject".to_string(), Value::String(self.subject_name.clone()));
        map.insert("series".to_string(), Value::String(self.series_name.clone()));
        map.insert("frame".to_string(), Value::String(self.frame_name.clone()));
        map.insert("image_size".to_string(), image_size);
        map.insert(
            "blind_repeat".to_string(),
            Value::String(self.repeat.clone().unwrap_or_default()),
        );
        map.insert(
            "required_vertebrae".to_string(),
            Value::Array(required.clone()),
        );
        if self.task == "annotate_vertebra" || self.task == "annotate_frame" {
            map.insert("frame_status".to_string(), Value::String("hidden".to_string()));
            map.insert("existing_hidden".to_string(), Value::Bool(true));
            map.insert("unrecorded".to_string(), Value::Array(required));
            map.insert("annotations".to_string(), Value::Object(Map::new()));
            map.insert("missing".to_string(), Value::Object(Map::new()));
            map.insert("previous_annotated_frames".to_string(), Value::Array(Vec::new()));
            map.insert("next_annotated_frames".to_string(), Value::Array(Vec::new()));
            let mut wrapper = Value::Object(Map::from_iter([(
                "templates".to_string(),
                templates,
            )]));
            self.enrich_templates(&mut wrapper);
            if let Some(enriched) = wrapper.get("templates").cloned() {
                map.insert("templates".to_string(), enriched);
            }
            return Ok((Value::Object(map), Vec::new()));
        }
        let mut recorded: HashSet<String> = HashSet::new();
        for key in annotation.vertebrae.keys() {
            recorded.insert(key.clone());
        }
        for key in annotation.missing.keys() {
            recorded.insert(key.clone());
        }
        let unrecorded: Vec<Value> = VERTEBRAE
            .iter()
            .filter(|level| !recorded.contains(**level))
            .map(|level| Value::String((*level).to_string()))
            .collect();
        let mut annotations = Map::new();
        for (level, measurement) in &annotation.vertebrae {
            annotations.insert(level.clone(), mcp_data::measurement_summary(measurement));
        }
        let mut missing = Map::new();
        for (level, record) in &annotation.missing {
            missing.insert(level.clone(), record.to_value());
        }
        map.insert(
            "frame_status".to_string(),
            Value::String(frame_status(&annotation).to_string()),
        );
        map.insert("unrecorded".to_string(), Value::Array(unrecorded));
        map.insert("annotations".to_string(), Value::Object(annotations));
        map.insert("missing".to_string(), Value::Object(missing));
        map.insert("previous_annotated_frames".to_string(), Value::Array(Vec::new()));
        map.insert("next_annotated_frames".to_string(), Value::Array(Vec::new()));
        let mut wrapper = Value::Object(Map::from_iter([(
            "templates".to_string(),
            templates,
        )]));
        self.enrich_templates(&mut wrapper);
        if let Some(enriched) = wrapper.get("templates").cloned() {
            map.insert("templates".to_string(), enriched);
        }
        Ok((Value::Object(map), Vec::new()))
    }

    fn tool_list_templates(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let vertebra = match get_arg(args, "vertebra") {
            None => None,
            Some(value) => {
                let text = py_str(value);
                if !VERTEBRAE.contains(&text.as_str()) {
                    return Err(format!("unknown vertebra: {text}"));
                }
                if text.is_empty() {
                    None
                } else {
                    Some(text)
                }
            }
        };
        let mut result = mcp_data::list_templates(
            self.subject_name.as_str(),
            vertebra.as_deref(),
            Some(self.data_root.as_path()),
        )?;
        self.enrich_templates(&mut result);
        Ok((result, Vec::new()))
    }

    fn tool_get_qc_issues(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        if self.repeat.is_some() {
            return Err("get_qc_issues is not available in blind/repeat scope".to_string());
        }
        let limit = clamp_int(args.get("limit"), 1, 100, 100);
        let result = mcp_data::get_qc_issues(
            self.subject_name.as_str(),
            Some(self.data_root.as_path()),
            limit,
            None,
            None,
        )?;
        Ok((result, Vec::new()))
    }

    fn tool_locate_vertebrae(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let vertebrae = match get_arg(args, "vertebrae") {
            None => None,
            Some(Value::Array(items)) => {
                let mut out = Vec::new();
                for item in items {
                    let level = py_str(item);
                    if !VERTEBRAE.contains(&level.as_str()) {
                        return Err("vertebrae must be a list of L1..S1".to_string());
                    }
                    out.push(level);
                }
                if out.is_empty() {
                    None
                } else {
                    Some(out)
                }
            }
            Some(_) => return Err("vertebrae must be a list of L1..S1".to_string()),
        };
        let options = LocateOptions {
            vertebrae,
            include_alternatives: arg_bool(args, "include_alternatives", false),
            max_alternatives: 5,
        };
        let full_frame = options.vertebrae.is_none();
        let path = self.render_path("png");
        let result = locate_vertebrae(
            &self.subject_name,
            &self.series_name,
            &self.frame_name,
            Some(self.data_root.as_path()),
            &options,
            Some(path.as_path()),
        )?;
        self.remember_candidates(&result);
        if full_frame {
            let mut levels = HashSet::new();
            if let Some(items) = result.get("candidates").and_then(Value::as_array) {
                for item in items {
                    if let Some(level) = item.get("vertebra").and_then(Value::as_str) {
                        levels.insert(level.to_string());
                    }
                }
            }
            self.locate_full_levels = Some(levels);
        }
        self.image_result(result, &path)
    }

    fn tool_render_bone_enhanced(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let spine_mask = arg_bool(args, "spine_mask", true);
        let grid = arg_bool(args, "grid", false);
        let max_size = match get_arg(args, "max_size") {
            None => None,
            Some(_) => Some(clamp_int(args.get("max_size"), 300, 1200, 900) as u32),
        };
        let path = self.render_path("png");
        let options = BoneEnhanceOptions {
            spine_mask,
            grid,
            max_size,
        };
        let meta = render_bone_enhanced(
            &self.subject_name,
            &self.series_name,
            &self.frame_name,
            Some(self.data_root.as_path()),
            &path,
            &options,
        )?;
        self.image_result(meta, &path)
    }

    fn tool_render_template(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let vertebra = arg_truthy_str(args, "vertebra", "");
        if !VERTEBRAE.contains(&vertebra.as_str()) {
            return Err(format!("unknown vertebra: {vertebra}"));
        }
        let version = arg_opt_i32(args, "version")?;
        let source = arg_opt_string(args, "source");
        let path = self.render_path("png");
        let meta = render_template(
            &self.subject_name,
            &vertebra,
            &TemplateRenderOptions {
                version,
                source: source.as_deref(),
                data_root: Some(self.data_root.as_path()),
                output_path: Some(path.as_path()),
            },
        )?;
        self.image_result(meta, &path)
    }

    fn tool_render_frame(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let path = self.render_path("png");
        let show_existing = arg_bool(args, "show_existing", true) && self.repeat.is_none();
        let candidates = match args.get("candidates") {
            None | Some(Value::Null) => None,
            Some(value @ Value::Array(_)) | Some(value @ Value::Object(_)) => {
                Some(value.clone())
            }
            Some(_) => return Err("candidates must be a list or object".to_string()),
        };
        let max_size = clamp_int(args.get("max_size"), 300, 1200, 640) as u32;
        let temporal_window = arg_opt_i64(args, "temporal_window")?;
        let invert = arg_opt_bool(args, "invert");
        let crop_bbox = get_arg(args, "crop_bbox").cloned();
        let zoom = arg_opt_f64(args, "zoom")?;
        let grid_step = arg_opt_f64(args, "grid_step")?;
        let title = arg_truthy_str(args, "title", "");
        let meta = render_frame(
            &self.subject_name,
            &self.series_name,
            &self.frame_name,
            &RenderFrameOptions {
                candidates,
                data_root: Some(self.data_root.as_path()),
                show_existing,
                grid: arg_bool(args, "grid", true),
                enhance: arg_bool(args, "enhance", true),
                denoise: arg_bool(args, "denoise", true),
                temporal_window,
                invert,
                crop_bbox,
                zoom,
                max_size,
                grid_step,
                output_path: Some(path.as_path()),
                title: &title,
                auto_crop: arg_bool(args, "auto_crop", false),
                repeat: self.repeat.as_deref(),
            },
        )?;
        self.image_result(meta, &path)
    }

    fn tool_render_vertebra(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let candidate_arg = match args.get("candidate") {
            Some(value) if value.is_object() => Some(value.clone()),
            _ => None,
        };
        let mut vertebra = arg_truthy_str(args, "vertebra", "");
        if vertebra.is_empty() {
            if let Some(value) = candidate_arg
                .as_ref()
                .and_then(|candidate| candidate.get("vertebra"))
                .filter(|value| py_truthy(value))
            {
                vertebra = py_str(value);
            }
        }
        if !VERTEBRAE.contains(&vertebra.as_str()) {
            return Err(format!(
                "unknown vertebra: {}; pass vertebra (L1..S1) or candidate.vertebra",
                py_repr_string(&vertebra)
            ));
        }
        if self.task == "adjust_annotation" {
            if let Some(target) = self.target_vertebra.as_deref() {
                if vertebra != target {
                    return Err(format!(
                        "adjust_annotation 仅允许查看并调整当前目标层 {target}，拒绝查看 {vertebra}"
                    ));
                }
            }
        }
        let mut candidate_owned = candidate_arg;
        if candidate_owned.is_none() {
            if let Some(cached) = self.candidate_cache.get(&vertebra) {
                candidate_owned = Some(cached.clone());
            }
        }
        let path = self.render_path("png");
        let show_existing = arg_bool(args, "show_existing", true) && self.repeat.is_none();
        let template_version = arg_opt_i32(args, "template_version")?;
        let template_source = arg_opt_string(args, "template_source");
        let zoom = arg_float(args, "zoom", 3.0)?;
        let grid_step = arg_float(args, "grid_step", 25.0)?;
        let temporal_window = arg_opt_i64(args, "temporal_window")?;
        let meta = render_vertebra(
            &self.subject_name,
            &self.series_name,
            &self.frame_name,
            &vertebra,
            &RenderVertebraOptions {
                candidate: candidate_owned,
                template_version,
                template_source: template_source.as_deref(),
                zoom,
                grid_step,
                show_existing,
                focus_endplate: arg_bool(args, "focus_endplate", false),
                max_size: clamp_int(args.get("max_size"), 300, 1200, 512) as u32,
                grid: true,
                enhance: true,
                denoise: arg_bool(args, "denoise", true),
                temporal_window,
                invert: arg_opt_bool(args, "invert"),
                output_path: Some(path.as_path()),
                data_root: Some(self.data_root.as_path()),
                repeat: self.repeat.as_deref(),
            },
        )?;
        self.image_result(meta, &path)
    }

    fn tool_render_grid(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let path = self.render_path("png");
        let rows = clamp_int(args.get("rows"), 1, 12, 4) as u32;
        let cols = clamp_int(args.get("cols"), 1, 12, 4) as u32;
        let max_size = clamp_int(args.get("max_size"), 300, 1200, 640) as u32;
        let temporal_window = arg_opt_i64(args, "temporal_window")?;
        let title = arg_truthy_str(args, "title", "");
        let bbox = get_arg(args, "bbox").cloned();
        let meta = render_grid(
            &self.subject_name,
            &self.series_name,
            &self.frame_name,
            &GridOptions {
                bbox,
                rows,
                cols,
                max_size,
                enhance: true,
                denoise: arg_bool(args, "denoise", true),
                temporal_window,
                invert: arg_opt_bool(args, "invert"),
                output_path: Some(path.as_path()),
                title: &title,
                data_root: Some(self.data_root.as_path()),
            },
        )?;
        self.image_result(meta, &path)
    }

    fn tool_render_landmarks(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let landmarks = match get_arg(args, "landmarks") {
            Some(Value::Array(items)) if !items.is_empty() => items.clone(),
            _ => return Err("landmarks must be a non-empty list".to_string()),
        };
        let path = self.render_path("png");
        let max_size = clamp_int(args.get("max_size"), 300, 1200, 640) as u32;
        let bbox = get_arg(args, "bbox").cloned();
        let zoom = arg_opt_f64(args, "zoom")?;
        let grid_step = arg_opt_f64(args, "grid_step")?;
        let temporal_window = arg_opt_i64(args, "temporal_window")?;
        let meta = render_landmarks(
            &self.subject_name,
            &self.series_name,
            &self.frame_name,
            &landmarks,
            &LandmarksOptions {
                bbox,
                zoom,
                grid: arg_bool(args, "grid", true),
                grid_step,
                max_size,
                temporal_window,
                denoise: arg_bool(args, "denoise", true),
                output_path: Some(path.as_path()),
                data_root: Some(self.data_root.as_path()),
            },
        )?;
        self.image_result(meta, &path)
    }

    fn image_result(
        &mut self,
        meta: Value,
        path: &Path,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let data = take_render_preview(path)?;
        self.latest_preview = Some(data.clone());
        Ok((compact_meta(&meta), vec![data]))
    }

    fn tool_adjust_candidate(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let candidate = get_arg(args, "candidate")
            .filter(|value| value.is_object())
            .ok_or_else(|| "candidate must be an object".to_string())?;
        let mut candidate_owned = candidate.clone();
        let vertebra = candidate
            .get("vertebra")
            .filter(|value| py_truthy(value))
            .map(py_str);
        if let Some(vertebra) = vertebra.as_deref() {
            self.check_locate_provenance(vertebra, "调整未定位层")?;
        }
        if self.task == "adjust_annotation" {
            if let Some(level) = vertebra.as_deref() {
                if let Some(cached) = self.candidate_cache.get(level).cloned() {
                    if let (Some(map), Some(cached_map)) = (
                        candidate_owned.as_object_mut(),
                        cached.as_object(),
                    ) {
                        for key in ["sign", "template_version", "template_source"] {
                            let missing = map
                                .get(key)
                                .map(|value| value.is_null())
                                .unwrap_or(true);
                            if missing {
                                if let Some(value) = cached_map.get(key) {
                                    map.insert(key.to_string(), value.clone());
                                }
                            }
                        }
                    }
                }
            }
        }
        let dx = arg_float_truthy(args, "dx", 0.0)?;
        let dy = arg_float_truthy(args, "dy", 0.0)?;
        let scale_factor = arg_float_truthy(args, "scale_factor", 1.0)?;
        let rotate_deg = arg_float_truthy(args, "rotate_deg", 0.0)?;
        let result =
            adjust_candidate(&candidate_owned, dx, dy, scale_factor, rotate_deg)?;
        if self.task == "adjust_annotation" {
            if let Some(level) = vertebra.as_deref() {
                let complete = ["cx", "cy", "lam", "phi_deg"].iter().all(|key| {
                    result
                        .get(*key)
                        .map(|value| !value.is_null())
                        .unwrap_or(false)
                });
                if complete {
                    let mut cached = Map::new();
                    cached.insert(
                        "vertebra".to_string(),
                        Value::String(level.to_string()),
                    );
                    for key in [
                        "cx",
                        "cy",
                        "lam",
                        "phi_deg",
                        "sign",
                        "template_version",
                        "template_source",
                    ] {
                        if let Some(value) =
                            result.get(key).filter(|value| !value.is_null())
                        {
                            cached.insert(key.to_string(), value.clone());
                        }
                    }
                    self.candidate_cache
                        .insert(level.to_string(), Value::Object(cached));
                }
            }
        }
        Ok((result, Vec::new()))
    }

    fn tool_fit_template(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let mut vertebra = arg_truthy_str(args, "vertebra", "");
        if vertebra.is_empty() {
            if let Some(value) = args
                .get("candidate")
                .and_then(|candidate| candidate.get("vertebra"))
                .filter(|value| py_truthy(value))
            {
                vertebra = py_str(value);
            }
        }
        if !VERTEBRAE.contains(&vertebra.as_str()) {
            return Err(format!("unknown vertebra: {vertebra}"));
        }
        self.check_locate_provenance(&vertebra, "从头拟合")?;
        let candidate_owned = match args.get("candidate").filter(|value| value.is_object()) {
            Some(value) => Some(value.clone()),
            None => self.candidate_cache.get(&vertebra).cloned(),
        };
        let cx = arg_opt_f64(args, "cx")?;
        let cy = arg_opt_f64(args, "cy")?;
        let lam = arg_opt_f64(args, "lam")?;
        let phi_deg = arg_opt_f64(args, "phi_deg")?;
        let sign = arg_opt_i32(args, "sign")?;
        let template_version = arg_opt_i32(args, "template_version")?;
        let template_source = arg_opt_string(args, "template_source");
        let defaults = FitOptions::default();
        let options = FitOptions {
            search_radius: arg_opt_f64(args, "search_radius")?
                .unwrap_or(defaults.search_radius),
            scale_range: arg_opt_f64(args, "scale_range")?.unwrap_or(defaults.scale_range),
            angle_range_deg: arg_opt_f64(args, "angle_range_deg")?
                .unwrap_or(defaults.angle_range_deg),
            max_candidates: arg_opt_i64(args, "max_candidates")?
                .map(|value| value.max(1) as usize)
                .unwrap_or(defaults.max_candidates),
            temporal_window: arg_opt_i64(args, "temporal_window")?
                .unwrap_or(defaults.temporal_window),
            denoise: arg_bool(args, "denoise", defaults.denoise),
            invert: arg_opt_bool(args, "invert"),
        };
        let result = fit_template(
            self.subject_name.as_str(),
            &self.series_name,
            &self.frame_name,
            &vertebra,
            candidate_owned.as_ref(),
            cx,
            cy,
            lam,
            phi_deg,
            sign,
            template_version,
            template_source.as_deref(),
            &options,
            Some(self.data_root.as_path()),
        )?;
        self.remember_candidates(&result);
        Ok((result, Vec::new()))
    }

    fn tool_propose_chain_from_seed(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let vertebra = arg_truthy_str(args, "vertebra", "");
        if vertebra.is_empty() {
            return Err("缺少椎体参数：请提供 vertebra（L1..S1）".to_string());
        }
        if !VERTEBRAE.contains(&vertebra.as_str()) {
            return Err(format!("unknown vertebra: {vertebra}"));
        }
        let candidate = get_arg(args, "candidate")
            .filter(|value| value.is_object())
            .cloned();
        let cx = arg_opt_f64(args, "cx")?;
        let cy = arg_opt_f64(args, "cy")?;
        let lam = arg_opt_f64(args, "lam")?;
        let phi = arg_opt_f64(args, "phi_deg")?;
        let sign = arg_opt_i32(args, "sign")?;
        let template_version = arg_opt_i32(args, "template_version")?;
        let template_source = arg_opt_string(args, "template_source");
        let result = propose_chain_from_seed(
            self.subject_name.as_str(),
            &self.series_name,
            &self.frame_name,
            &vertebra,
            candidate.as_ref(),
            cx,
            cy,
            lam,
            phi,
            sign,
            template_version,
            template_source.as_deref(),
            Some(self.data_root.as_path()),
        )?;
        self.remember_candidates(&result);
        Ok((result, Vec::new()))
    }

    fn tool_propose_chain_from_seeds(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let seeds = match get_arg(args, "seeds") {
            Some(Value::Array(items)) if items.len() >= 2 => items.clone(),
            _ => return Err("seeds must be a list of at least 2 candidates".to_string()),
        };
        let template_version = arg_opt_i32(args, "template_version")?;
        let template_source = arg_opt_string(args, "template_source");
        let result = propose_chain_from_seeds(
            self.subject_name.as_str(),
            &self.series_name,
            &self.frame_name,
            &seeds,
            template_version,
            template_source.as_deref(),
            Some(self.data_root.as_path()),
        )?;
        self.remember_candidates(&result);
        Ok((result, Vec::new()))
    }

    fn tool_track_from_previous(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        if self.repeat.is_some() {
            return Err("track_from_previous is not available in blind/repeat scope".to_string());
        }
        let vertebrae = match get_arg(args, "vertebrae") {
            None => None,
            Some(Value::Array(items)) => {
                let mut out = Vec::new();
                for item in items {
                    let level = py_str(item);
                    if !VERTEBRAE.contains(&level.as_str()) {
                        return Err("vertebrae must be a list of L1..S1".to_string());
                    }
                    out.push(level);
                }
                Some(out)
            }
            Some(_) => return Err("vertebrae must be a list of L1..S1".to_string()),
        };
        let max_lookback = clamp_int(args.get("max_lookback"), 1, 60, 30);
        let result = track_from_previous(
            &self.subject_name,
            &self.series_name,
            &self.frame_name,
            vertebrae.as_deref(),
            Some(self.data_root.as_path()),
            max_lookback,
            None,
        )?;
        self.remember_candidates(&result);
        Ok((result, Vec::new()))
    }

    // -- write tools ---------------------------------------------------------

    fn check_locate_provenance(&self, vertebra: &str, action: &str) -> Result<(), String> {
        if self.job.task == "adjust_annotation" {
            let target = self.target_vertebra.as_deref().unwrap_or("");
            if vertebra == target && self.candidate_cache.contains_key(vertebra) {
                return Ok(());
            }
            return Err(format!(
                "adjust_annotation 仅允许调整当前选中的 AI 草稿 {target}，拒绝处理未授权层 {vertebra}（{action}）"
            ));
        }
        if !matches!(self.job.task.as_str(), "annotate_frame" | "track_frames") {
            return Ok(());
        }
        let Some(levels) = &self.locate_full_levels else {
            return Ok(());
        };
        if levels.contains(vertebra) || self.candidate_cache.contains_key(vertebra) {
            return Ok(());
        }
        Err(format!(
            "locate_vertebrae 未在当前帧定位到 {vertebra}（可能视野外或证据不足）；不要{action}该层，请直接 mark_missing 或留待人工处理。"
        ))
    }

    fn clean_candidate(&self, raw: &Value) -> Result<Value, String> {
        let map = raw
            .as_object()
            .ok_or_else(|| "candidate must be an object".to_string())?;
        let mut candidate = Map::new();
        for key in [
            "vertebra",
            "cx",
            "cy",
            "lam",
            "phi_deg",
            "sign",
            "template_version",
            "template_source",
            "bbox",
            "quad",
            "endplate_points",
            "endplate_angle_deg",
        ] {
            if let Some(value) = map.get(key).filter(|value| !value.is_null()) {
                candidate.insert(key.to_string(), value.clone());
            }
        }
        let vertebra = match candidate.get("vertebra") {
            Some(value) if py_truthy(value) => py_str(value),
            _ => String::new(),
        };
        self.check_write_scope(&vertebra)?;
        candidate.remove("overwrite_confirmed");
        Ok(Value::Object(candidate))
    }

    fn manual_draft_conflict(
        annotation: &FrameAnnotation,
        vertebra: &str,
    ) -> Option<String> {
        let mut messages = Vec::new();
        if let Some(measurement) = annotation.vertebrae.get(vertebra) {
            if measurement.review_state == "draft"
                && !measurement.source.to_lowercase().starts_with("llm")
            {
                let source = if measurement.source.is_empty() {
                    "unknown".to_string()
                } else {
                    measurement.source.clone()
                };
                messages.push(format!(
                    "{vertebra}: existing non-LLM measurement draft (source={source})"
                ));
            }
        }
        if let Some(record) = annotation.missing.get(vertebra) {
            if record.review_state == "draft"
                && !record.source.to_lowercase().starts_with("llm")
            {
                let source = if record.source.is_empty() {
                    "unknown".to_string()
                } else {
                    record.source.clone()
                };
                messages.push(format!(
                    "{vertebra}: existing non-LLM missing draft (source={source})"
                ));
            }
        }
        messages.into_iter().next()
    }

    fn load_annotation_for_write(&self) -> Result<FrameAnnotation, String> {
        let mut session = Session::new(&self.root).map_err(|err| err.to_string())?;
        match &self.repeat {
            Some(repeat) => session
                .open_repeat(&self.image_path, repeat, self.width, self.height)
                .map_err(|err| err.to_string()),
            None => Ok(session.open_image(&self.image_path, self.width, self.height)),
        }
    }

    fn save_candidates(&mut self, raw_candidates: &[Value]) -> Result<Value, String> {
        if raw_candidates.is_empty() {
            return Err("candidates must not be empty".to_string());
        }
        if raw_candidates.len() > 6 {
            return Err("at most 6 candidates per call".to_string());
        }
        let mut candidates = Vec::with_capacity(raw_candidates.len());
        for raw in raw_candidates {
            candidates.push(self.clean_candidate(raw)?);
        }
        for candidate in &candidates {
            let level = candidate
                .get("vertebra")
                .map(py_str)
                .unwrap_or_default();
            self.check_locate_provenance(&level, "保存凭空候选：")?;
        }
        for candidate in &candidates {
            let vertebra = candidate
                .get("vertebra")
                .map(py_str)
                .unwrap_or_default();
            if self.written_vertebrae.contains(&vertebra) {
                return Err(format!(
                    "{vertebra} was already saved or marked missing in this run; do not write the same vertebra twice"
                ));
            }
        }
        let annotation = self.load_annotation_for_write()?;
        if self.task == "adjust_annotation" {
            for candidate in &candidates {
                let level = candidate
                    .get("vertebra")
                    .map(py_str)
                    .unwrap_or_default();
                validate_adjust_measurement(&annotation, &level)?;
            }
        }
        let mut kept: Vec<Value> = Vec::new();
        let mut skipped: Vec<Value> = Vec::new();
        let mut manual_messages: Vec<String> = Vec::new();
        for candidate in &candidates {
            let level = candidate
                .get("vertebra")
                .map(py_str)
                .unwrap_or_default();
            if let Some(message) = Self::manual_draft_conflict(&annotation, &level) {
                manual_messages.push(message.clone());
                let mut entry = Map::new();
                entry.insert("vertebra".to_string(), Value::String(level));
                entry.insert("reason".to_string(), Value::String(message));
                skipped.push(Value::Object(entry));
            } else {
                kept.push(candidate.clone());
            }
        }
        if kept.is_empty() {
            return Err(format!(
                "refusing to overwrite manual draft(s): {}; the agent may only replace its own llm drafts",
                manual_messages.join(", ")
            ));
        }
        if !manual_messages.is_empty() {
            self.job.add_warning(&format!(
                "人工草稿未覆盖：{}",
                manual_messages.join("; ")
            ));
        }
        let options = SaveDraftOptions {
            source: "llm",
            overwrite_confirmed: false,
            data_root: Some(self.data_root.as_path()),
            repeat: self.repeat.as_deref(),
        };
        let mut result = mcp_drafts::save_drafts(
            &self.subject_name,
            &self.series_name,
            &self.frame_name,
            &kept,
            &options,
        )?;
        if !skipped.is_empty() {
            if let Some(map) = result.as_object_mut() {
                map.insert("skipped".to_string(), Value::Array(skipped));
            }
        }
        let rows: Vec<Value> = result
            .get("results")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut saved_levels: Vec<String> = Vec::new();
        for row in &rows {
            let level = row.get("vertebra").map(py_str).unwrap_or_default();
            let mut entry = Map::new();
            entry.insert("vertebra".to_string(), Value::String(level.clone()));
            let frame_value = row
                .get("frame")
                .filter(|value| py_truthy(value))
                .map(py_str)
                .unwrap_or_else(|| self.frame_name.clone());
            entry.insert("frame".to_string(), Value::String(frame_value));
            let series_value = row
                .get("series")
                .filter(|value| py_truthy(value))
                .map(py_str)
                .unwrap_or_else(|| self.series_name.clone());
            entry.insert("series".to_string(), Value::String(series_value));
            for key in ["angle_deg", "lam", "cx", "cy", "phi_deg"] {
                entry.insert(
                    key.to_string(),
                    row.get(key).cloned().unwrap_or(Value::Null),
                );
            }
            for (key, default) in [
                ("review_state", "draft"),
                ("source", "llm"),
            ] {
                let value = match row.get(key) {
                    Some(value) => value.clone(),
                    None => Value::String(default.to_string()),
                };
                entry.insert(key.to_string(), value);
            }
            for key in ["template_version", "template_source", "edge_score", "input_mode"] {
                entry.insert(
                    key.to_string(),
                    row.get(key).cloned().unwrap_or(Value::Null),
                );
            }
            self.upsert_draft(Value::Object(entry));
            self.written_vertebrae.insert(level.clone());
            saved_levels.push(level);
        }
        self.last_write_summary = format!("已保存 {} 草稿", saved_levels.join("、"));
        self.wrote = true;
        Ok(result)
    }

    fn tool_save_draft(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let result = self.save_candidates(std::slice::from_ref(args))?;
        let saved = result
            .get("results")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .cloned()
            .unwrap_or(Value::Null);
        let frame_value = result
            .get("frame_status")
            .cloned()
            .unwrap_or(Value::Null);
        let mut map = Map::new();
        map.insert("ok".to_string(), Value::Bool(true));
        map.insert("saved".to_string(), Value::Bool(true));
        map.insert("result".to_string(), saved);
        map.insert("frame_status".to_string(), frame_value);
        Ok((Value::Object(map), Vec::new()))
    }

    fn tool_save_drafts(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let raw = match args.get("candidates") {
            Some(Value::Array(items)) => items.clone(),
            _ => return Err("candidates must be a list".to_string()),
        };
        let candidates: Vec<Value> = raw
            .into_iter()
            .filter(|item| item.is_object())
            .collect();
        let result = self.save_candidates(&candidates)?;
        let mut map = Map::new();
        map.insert("ok".to_string(), Value::Bool(true));
        map.insert(
            "saved".to_string(),
            result
                .get("saved")
                .cloned()
                .unwrap_or_else(|| Value::from(0)),
        );
        map.insert(
            "results".to_string(),
            result
                .get("results")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        );
        map.insert(
            "frame_status".to_string(),
            result.get("frame_status").cloned().unwrap_or(Value::Null),
        );
        if let Some(skipped) = result.get("skipped").filter(|value| py_truthy(value)) {
            map.insert("skipped".to_string(), skipped.clone());
        }
        Ok((Value::Object(map), Vec::new()))
    }

    fn tool_mark_missing(
        &mut self,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        let vertebra = arg_truthy_str(args, "vertebra", "");
        self.check_write_scope(&vertebra)?;
        if self.written_vertebrae.contains(&vertebra) {
            return Err(format!(
                "{vertebra} was already saved or marked missing in this run; do not write the same vertebra twice"
            ));
        }
        let reason = arg_truthy_str(args, "reason", "occluded");
        let note_full = arg_truthy_str(args, "note", "");
        let note: String = note_full.chars().take(240).collect();
        if !mcp_drafts::MISSING_REASONS.contains(&reason.as_str()) {
            return Err(format!("unknown missing reason: {reason}"));
        }
        let annotation = self.load_annotation_for_write()?;
        if let Some(message) = Self::manual_draft_conflict(&annotation, &vertebra) {
            return Err(format!(
                "refusing to overwrite manual draft: {message}; the agent may only replace its own llm drafts"
            ));
        }
        let options = MarkMissingOptions {
            reason: &reason,
            note: &note,
            overwrite_confirmed: false,
            source: "llm",
            data_root: Some(self.data_root.as_path()),
            repeat: self.repeat.as_deref(),
        };
        let result = mcp_drafts::mark_missing(
            &self.subject_name,
            &self.series_name,
            &self.frame_name,
            &vertebra,
            &options,
        )?;
        let mut entry = Map::new();
        let pick = |key: &str, default: Value| {
            result.get(key).cloned().unwrap_or(default)
        };
        let result_vertebra = pick("vertebra", Value::String(vertebra.clone()));
        let result_reason = pick("reason", Value::String(reason.clone()));
        let result_note = pick("note", Value::String(note.clone()));
        let result_review = pick("review_state", Value::String("draft".to_string()));
        let result_source = pick("source", Value::String("llm".to_string()));
        entry.insert("vertebra".to_string(), result_vertebra);
        entry.insert("frame".to_string(), Value::String(self.frame_name.clone()));
        entry.insert("reason".to_string(), result_reason);
        entry.insert("note".to_string(), result_note);
        entry.insert("review_state".to_string(), result_review);
        entry.insert("source".to_string(), result_source);
        self.upsert_missing(Value::Object(entry));
        self.written_vertebrae.insert(vertebra.clone());
        self.last_write_summary = format!("已标记 {vertebra} 缺失");
        self.wrote = true;
        Ok((result, Vec::new()))
    }

    /// Reject adjacent identical calls and enforce per-task observation
    /// budgets. Only calls that pass the guard are dispatched and counted;
    /// rejected calls neither execute side effects nor consume budget.
    fn guard_tool_call(&mut self, name: &str, args: &Value) -> Result<(), String> {
        let signature = format!("{name}:{}", canonical_json(args));
        if self.call_guard.last_signature.as_deref() == Some(signature.as_str()) {
            return Err(REPEAT_CALL_ERROR.to_string());
        }
        if let Some(budget) = observation_budget(&self.job.task) {
            let fit_vertebra = if name == "fit_template" {
                tool_vertebra_arg(args)
            } else {
                String::new()
            };
            match name {
                "locate_vertebrae" => {
                    if self.call_guard.locate_vertebrae >= budget.locate_vertebrae {
                        return Err(observation_limit_error(&format!(
                            "locate_vertebrae 最多 {} 次",
                            budget.locate_vertebrae
                        )));
                    }
                }
                "render_bone_enhanced" => {
                    if self.call_guard.render_bone_enhanced >= budget.render_bone_enhanced {
                        return Err(observation_limit_error(&format!(
                            "render_bone_enhanced 最多 {} 次",
                            budget.render_bone_enhanced
                        )));
                    }
                }
                "render_frame" => {
                    if self.call_guard.render_frame >= budget.render_frame {
                        return Err(observation_limit_error(&format!(
                            "render_frame 最多 {} 次",
                            budget.render_frame
                        )));
                    }
                }
                "render_template" => {
                    if self.call_guard.render_template >= budget.render_template {
                        return Err(observation_limit_error(&format!(
                            "render_template 最多 {} 次",
                            budget.render_template
                        )));
                    }
                }
                "render_vertebra" => {
                    if self.call_guard.render_vertebra >= budget.render_vertebra {
                        return Err(observation_limit_error(&format!(
                            "render_vertebra 最多 {} 次",
                            budget.render_vertebra
                        )));
                    }
                }
                "render_grid" | "render_landmarks" => {
                    if self.call_guard.grid_landmarks >= budget.grid_landmarks {
                        return Err(observation_limit_error(&format!(
                            "render_grid 与 render_landmarks 合计最多 {} 次",
                            budget.grid_landmarks
                        )));
                    }
                }
                "fit_template" => {
                    if self.call_guard.fit_template >= budget.fit_template {
                        return Err(observation_limit_error(&format!(
                            "fit_template 最多 {} 次",
                            budget.fit_template
                        )));
                    }
                    if let Some(per) = budget.fit_template_per_vertebra {
                        if !fit_vertebra.is_empty() {
                            let used = *self
                                .call_guard
                                .fit_by_vertebra
                                .get(&fit_vertebra)
                                .unwrap_or(&0);
                            if used >= per {
                                return Err(observation_limit_error(&format!(
                                    "fit_template 对 {fit_vertebra} 最多 {per} 次（总计最多 {} 次）",
                                    budget.fit_template
                                )));
                            }
                        }
                    }
                }
                "adjust_candidate" => {
                    if let Some(cap) = budget.adjust_candidate {
                        if self.call_guard.adjust_candidate >= cap {
                            return Err(observation_limit_error(&format!(
                                "adjust_candidate 最多 {cap} 次"
                            )));
                        }
                    }
                }
                _ => {}
            }
            match name {
                "locate_vertebrae" => self.call_guard.locate_vertebrae += 1,
                "render_bone_enhanced" => self.call_guard.render_bone_enhanced += 1,
                "render_frame" => self.call_guard.render_frame += 1,
                "render_template" => self.call_guard.render_template += 1,
                "render_vertebra" => self.call_guard.render_vertebra += 1,
                "render_grid" | "render_landmarks" => {
                    self.call_guard.grid_landmarks += 1
                }
                "fit_template" => {
                    self.call_guard.fit_template += 1;
                    if !fit_vertebra.is_empty() {
                        *self
                            .call_guard
                            .fit_by_vertebra
                            .entry(fit_vertebra)
                            .or_insert(0) += 1;
                    }
                }
                "adjust_candidate" => {
                    if budget.adjust_candidate.is_some() {
                        self.call_guard.adjust_candidate += 1;
                    }
                }
                _ => {}
            }
        }
        self.call_guard.last_signature = Some(signature);
        Ok(())
    }

    /// Execute one whitelisted tool call.
    pub fn execute(
        &mut self,
        name: &str,
        args: &Value,
    ) -> Result<(Value, Vec<Vec<u8>>), String> {
        if !self.allowed.contains(name) || !is_known_tool(name) {
            return Err(format!("tool not available: {name}"));
        }
        if !args.is_object() {
            return Err("tool arguments must be an object".to_string());
        }
        self.guard_tool_call(name, args)?;
        match name {
            "get_annotation_guide" => self.tool_get_annotation_guide(args),
            "get_frame_context" => self.tool_get_frame_context(args),
            "list_templates" => self.tool_list_templates(args),
            "get_qc_issues" => self.tool_get_qc_issues(args),
            "locate_vertebrae" => self.tool_locate_vertebrae(args),
            "render_template" => self.tool_render_template(args),
            "render_frame" => self.tool_render_frame(args),
            "render_bone_enhanced" => self.tool_render_bone_enhanced(args),
            "render_vertebra" => self.tool_render_vertebra(args),
            "render_grid" => self.tool_render_grid(args),
            "render_landmarks" => self.tool_render_landmarks(args),
            "adjust_candidate" => self.tool_adjust_candidate(args),
            "fit_template" => self.tool_fit_template(args),
            "propose_chain_from_seed" => self.tool_propose_chain_from_seed(args),
            "propose_chain_from_seeds" => self.tool_propose_chain_from_seeds(args),
            "track_from_previous" => self.tool_track_from_previous(args),
            "save_draft" => self.tool_save_draft(args),
            "save_drafts" => self.tool_save_drafts(args),
            "mark_missing" => self.tool_mark_missing(args),
            other => Err(format!("tool not available: {other}")),
        }
    }
}

fn is_known_tool(name: &str) -> bool {
    tool_defs().iter().any(|(tool_name, _)| *tool_name == name)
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
        let mut img = image::GrayImage::new(160, 120);
        for y in 0..120u32 {
            for x in 0..160u32 {
                let v = (110.0
                    + 30.0 * ((x as f32) / 7.0).sin() * ((y as f32) / 5.0).cos())
                    .clamp(0.0, 255.0) as u8;
                img.put_pixel(x, y, image::Luma([v]));
            }
        }
        img.save(path).unwrap();
    }

    struct Fixture {
        _temp: tempfile::TempDir,
        data_root: PathBuf,
        subject_root: PathBuf,
        image_path: PathBuf,
    }

    fn make_fixture() -> Fixture {
        let temp = tempdir().unwrap();
        let data_root = temp.path().join("data");
        let subject_root = data_root.join("0001");
        let series_dir = subject_root.join("高剂量X线");
        for name in ["R01.jpg", "R02.jpg", "R03.jpg"] {
            make_image(&series_dir.join(name));
        }
        let mut session = Session::new(&subject_root).unwrap();
        for vertebra in ["L1", "L2"] {
            let mut template = Template::build(
                vertebra,
                &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
                &[0, 1],
                "高剂量X线/R01.jpg",
                1,
                1.0,
            )
            .unwrap();
            session.save_template(&mut template).unwrap();
        }
        let image_path = series_dir.join("R01.jpg");
        Fixture {
            _temp: temp,
            data_root,
            subject_root,
            image_path,
        }
    }

    fn make_job(
        fixture: &Fixture,
        task: &str,
        vertebra: Option<&str>,
        repeat: Option<&str>,
    ) -> Arc<AgentJob> {
        Arc::new(
            AgentJob::new(
                "agent_test",
                "0001",
                "高剂量X线",
                "R01.jpg",
                repeat,
                task,
                vertebra,
                1000.0,
                12,
            )
            .with_subject_root(Some(fixture.subject_root.clone()))
            .with_frame_count(1),
        )
    }

    fn make_toolbox(
        fixture: &Fixture,
        job: Arc<AgentJob>,
        allowed_vertebrae: Option<HashSet<String>>,
    ) -> AgentToolbox {
        let workdir = fixture.data_root.join("work").join("tb");
        let config = AgentConfig::default();
        AgentToolbox::new(
            &fixture.data_root,
            job,
            config,
            workdir,
            None,
            allowed_vertebrae,
        )
        .unwrap()
    }

    fn draft_args() -> Value {
        json!({
            "vertebra": "L1",
            "cx": 70,
            "cy": 50,
            "lam": 0.8,
            "phi_deg": 0,
            "template_version": 1,
        })
    }

    #[test]
    fn tool_schemas_and_policy_follow_task_and_repeat_scope() {
        let fixture = make_fixture();
        let mut review = make_toolbox(&fixture, make_job(&fixture, "review", None, None), None);
        let names: Vec<String> = review
            .tool_schemas()
            .iter()
            .map(|schema| schema["function"]["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "get_annotation_guide",
                "get_frame_context",
                "list_templates",
                "get_qc_issues"
            ]
        );
        assert_eq!(
            review.execute("save_draft", &draft_args()).unwrap_err(),
            "tool not available: save_draft"
        );
        assert_eq!(
            review.execute("unknown", &json!({})).unwrap_err(),
            "tool not available: unknown"
        );
        assert_eq!(
            review.execute("get_frame_context", &json!([])).unwrap_err(),
            "tool arguments must be an object"
        );

        let repeat = make_toolbox(
            &fixture,
            make_job(&fixture, "review", None, Some("R2")),
            None,
        );
        let repeat_names: Vec<String> = repeat
            .tool_schemas()
            .iter()
            .map(|schema| schema["function"]["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            repeat_names,
            vec!["get_annotation_guide", "get_frame_context", "list_templates"]
        );

        let annotate = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        assert_eq!(annotate.tool_schemas().len(), 16);
        let annotate_names: Vec<String> = annotate
            .tool_schemas()
            .iter()
            .map(|schema| schema["function"]["name"].as_str().unwrap().to_string())
            .collect();
        for name in ["locate_vertebrae", "render_bone_enhanced"] {
            assert!(annotate_names.contains(&name.to_string()), "missing {name}");
        }
        let repeat_annotate = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), Some("R2")),
            None,
        );
        let names: Vec<String> = repeat_annotate
            .tool_schemas()
            .iter()
            .filter_map(|schema| {
                schema["function"]["name"].as_str().map(str::to_string)
            })
            .collect();
        assert!(!names.contains(&"track_from_previous".to_string()));
        assert!(!names.contains(&"get_qc_issues".to_string()));
        assert!(names.contains(&"save_draft".to_string()));
    }

    #[test]
    fn blind_context_hides_primary_annotations_in_repeat_scope() {
        let fixture = make_fixture();
        // Put a confirmed primary L1 annotation.
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut measurement = Measurement::from_template(
            &template,
            &Transform {
                cx: 66.0,
                cy: 46.0,
                lam: 0.9,
                phi_deg: 0.0,
            },
        );
        measurement.vertebra = "L1".to_string();
        measurement.review_state = "confirmed".to_string();
        measurement.source = "human".to_string();
        session.open_image(&fixture.image_path, 160, 120);
        session.add_measurement(measurement).unwrap();

        // Primary context includes the annotation.
        let mut primary = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        let (primary_ctx, _) = primary
            .execute("get_frame_context", &json!({}))
            .unwrap();
        assert!(primary_ctx["annotations"].get("L1").is_some());

        // Repeated blind context hides it completely.
        let mut blind = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), Some("R2")),
            None,
        );
        let (ctx, _) = blind.execute("get_frame_context", &json!({})).unwrap();
        assert_eq!(ctx["existing_hidden"], true);
        assert_eq!(ctx["frame_status"], "hidden");
        assert_eq!(ctx["annotations"], json!({}));
        assert_eq!(ctx["blind_repeat"], "R2");
        assert_eq!(ctx["unrecorded"], json!(VERTEBRAE));
        assert!(ctx["templates"]["L1"].is_array());
        assert!(!ctx.to_string().contains("66"));
    }

    #[test]
    fn render_controls_and_preview_bytes_are_tracked() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let (result, images) = toolbox
            .execute(
                "render_vertebra",
                &json!({
                    "vertebra": "L1",
                    "candidate": {
                        "vertebra": "L1",
                        "cx": 70,
                        "cy": 50,
                        "lam": 0.8,
                        "phi_deg": 0,
                    },
                }),
            )
            .unwrap();
        assert_eq!(images.len(), 1);
        assert!(images[0].starts_with(b"\x89PNG"));
        assert!(result.get("path").is_none());
        assert!(result.get("contour").is_none());
        assert_eq!(result["vertebra"], "L1");
        assert_eq!(result["candidate"]["input_mode"], "transform");
        assert_eq!(toolbox.take_latest_preview().unwrap(), images[0]);
        assert!(toolbox.take_latest_preview().is_none());
        assert_eq!(toolbox.render_counter, 1);
        assert!(!fixture
            .data_root
            .join("work")
            .join("tb")
            .join("render_1.png")
            .exists());

        // Candidate cache allows rendering by vertebra without re-sending.
        let chain = toolbox
            .execute(
                "propose_chain_from_seed",
                &json!({
                    "vertebra": "L1",
                    "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0,
                }),
            )
            .unwrap();
        assert_eq!(chain.0["found"], true);
        let cached = toolbox.candidate_cache.get("L1").cloned().unwrap();
        assert!(cached.get("cx").is_some());

        // Non-preview tools return no images.
        let (grid, grid_images) = toolbox
            .execute("render_grid", &json!({"rows": 2, "cols": 2}))
            .unwrap_or_else(|err| panic!("render_grid failed: {err}"));
        assert_eq!(grid_images.len(), 1);
        assert_eq!(grid["rows"], 2);

        let (guide, no_images) = toolbox
            .execute("get_annotation_guide", &json!({}))
            .unwrap();
        assert!(guide.as_str().unwrap().contains("标注指南"));
        assert!(no_images.is_empty());
    }

    #[test]
    fn fit_template_tool_returns_candidate_and_caches_it_without_writing() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        let target = toolbox.write_target_path().unwrap();
        let (result, images) = toolbox
            .execute(
                "fit_template",
                &json!({
                    "vertebra": "L1",
                    "candidate": {
                        "vertebra": "L1",
                        "cx": 72, "cy": 52, "lam": 0.82, "phi_deg": 1.0,
                        "template_version": 1
                    },
                    "search_radius": 8,
                    "max_candidates": 3
                }),
            )
            .unwrap();
        assert!(images.is_empty());
        assert_eq!(result["ok"], true);
        assert_eq!(result["vertebra"], "L1");
        assert_eq!(result["candidate"]["vertebra"], "L1");
        assert_eq!(result["candidate"]["input_mode"], "fit");
        assert!(result["candidate"]["cx"].as_f64().unwrap().is_finite());
        assert!(result["candidates"].as_array().unwrap().len() >= 1);
        assert!(result["candidates"].as_array().unwrap().len() <= 3);
        assert!(result["score"].as_f64().unwrap() >= 0.0);
        assert_eq!(result["initial"]["cx"], 72.0);
        assert!(toolbox.candidate_cache.contains_key("L1"));
        assert!(!target.exists(), "fit_template must not write annotations");
        // The cached candidate can be rendered without re-sending it.
        let (rendered, _) = toolbox
            .execute(
                "render_vertebra",
                &json!({"vertebra": "L1", "show_existing": false}),
            )
            .unwrap();
        assert_eq!(rendered["candidate"]["vertebra"], "L1");
        let fit_cx = result["candidate"]["cx"].as_f64().unwrap();
        let rendered_cx = rendered["candidate"]["cx"].as_f64().unwrap();
        assert!(
            (rendered_cx - fit_cx).abs() < 1.0,
            "cached fit candidate should be used: fit={fit_cx} rendered={rendered_cx}"
        );
    }

    #[test]
    fn render_argument_validation_matches_python_messages() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        assert_eq!(
            toolbox
                .execute("render_template", &json!({"vertebra": "XX"}))
                .unwrap_err(),
            "unknown vertebra: XX"
        );
        assert_eq!(
            toolbox
                .execute("render_vertebra", &json!({"vertebra": "XX"}))
                .unwrap_err(),
            "unknown vertebra: 'XX'; pass vertebra (L1..S1) or candidate.vertebra"
        );
        assert_eq!(
            toolbox
                .execute("render_frame", &json!({"candidates": "bad"}))
                .unwrap_err(),
            "candidates must be a list or object"
        );
        assert_eq!(
            toolbox
                .execute("render_landmarks", &json!({"landmarks": []}))
                .unwrap_err(),
            "landmarks must be a non-empty list"
        );
        assert_eq!(
            toolbox
                .execute("list_templates", &json!({"vertebra": "XX"}))
                .unwrap_err(),
            "unknown vertebra: XX"
        );
        assert_eq!(
            toolbox
                .execute("adjust_candidate", &json!({"candidate": "x"}))
                .unwrap_err(),
            "candidate must be an object"
        );
        assert_eq!(
            toolbox
                .execute("fit_template", &json!({"vertebra": "XX"}))
                .unwrap_err(),
            "unknown vertebra: XX"
        );
        let missing_initial = toolbox
            .execute("fit_template", &json!({"vertebra": "L1"}))
            .unwrap_err();
        assert!(missing_initial.contains("provide candidate or explicit"), "{missing_initial}");
        assert_eq!(
            toolbox
                .execute("propose_chain_from_seeds", &json!({"seeds": [{"vertebra":"L1"}]}))
                .unwrap_err(),
            "seeds must be a list of at least 2 candidates"
        );
        assert_eq!(
            toolbox
                .execute("track_from_previous", &json!({"vertebrae": ["XX"]}))
                .unwrap_err(),
            "vertebrae must be a list of L1..S1"
        );
        assert_eq!(
            toolbox
                .execute("mark_missing", &json!({"vertebra": "L1", "reason": "weird"}))
                .unwrap_err(),
            "unknown missing reason: weird"
        );
        assert_eq!(
            toolbox
                .execute("locate_vertebrae", &json!({"vertebrae": ["XX"]}))
                .unwrap_err(),
            "vertebrae must be a list of L1..S1"
        );
    }

    #[test]
    fn save_draft_writes_llm_draft_and_rejects_duplicates_and_manual_drafts() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        let (tool_result, images) = toolbox
            .execute("save_draft", &draft_args())
            .unwrap();
        assert!(images.is_empty());
        assert_eq!(tool_result["ok"], true);
        assert_eq!(tool_result["saved"], true);
        assert_eq!(tool_result["result"]["vertebra"], "L1");
        assert_eq!(tool_result["result"]["review_state"], "draft");
        assert_eq!(tool_result["result"]["source"], "llm");
        assert_eq!(tool_result["result"]["frame"], "R01.jpg");
        assert_eq!(toolbox.drafts.len(), 1);
        assert_eq!(toolbox.drafts[0]["vertebra"], "L1");
        assert_eq!(toolbox.wrote, true);
        assert_eq!(toolbox.last_write_summary, "已保存 L1 草稿");
        assert!(toolbox.write_complete());
        // Annotation file now exists with draft.
        let target = toolbox.write_target_path().unwrap();
        assert!(target.exists());
        let store = SubjectStore::new(&fixture.subject_root).unwrap();
        let saved = store.load_frame(&fixture.image_path, 160, 120);
        assert_eq!(saved.vertebrae["L1"].review_state, "draft");
        assert_eq!(saved.vertebrae["L1"].source, "llm");
        // Same vertebra twice in same run refused (interleave a read so the
        // adjacent-identical-call guard does not mask the duplicate-write rule).
        toolbox.execute("get_frame_context", &json!({})).unwrap();
        let err = toolbox.execute("save_draft", &draft_args()).unwrap_err();
        assert!(err.contains("already saved or marked missing in this run"), "{err}");

        // Another task: manual human draft is never overwritten and is skipped.
        let fixture2 = make_fixture();
        let mut session = Session::new(&fixture2.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut human = Measurement::from_template(
            &template,
            &Transform {
                cx: 60.0,
                cy: 45.0,
                lam: 0.8,
                phi_deg: 0.0,
            },
        );
        human.vertebra = "L1".to_string();
        human.review_state = "draft".to_string();
        human.source = "human".to_string();
        session.open_image(&fixture2.image_path, 160, 120);
        session.add_measurement(human).unwrap();
        let mut toolbox = make_toolbox(
            &fixture2,
            make_job(&fixture2, "annotate_frame", None, None),
            None,
        );
        let mut two = draft_args();
        two["vertebra"] = json!("L1");
        // All manual -> error.
        let err = toolbox.execute("save_draft", &two).unwrap_err();
        assert!(err.contains("refusing to overwrite manual draft(s)"), "{err}");
        assert!(err.contains("existing non-LLM measurement draft") || err.contains("existing non-LLM"));
        // Batch with one clean L2 + one manual L1 saves L2 and warns.
        let (batch, _) = toolbox
            .execute(
                "save_drafts",
                &json!({
                    "candidates": [
                        draft_args(),
                        {
                            "vertebra": "L2",
                            "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0,
                            "template_version": 1
                        }
                    ]
                }),
            )
            .unwrap();
        assert_eq!(batch["ok"], true);
        assert_eq!(batch["saved"], 1);
        assert_eq!(batch["skipped"].as_array().unwrap().len(), 1);
        assert!(toolbox
            .job
            .warnings()
            .iter()
            .any(|warning| warning.contains("人工草稿未覆盖")));
        let saved = SubjectStore::new(&fixture2.subject_root)
            .unwrap()
            .load_frame(&fixture2.image_path, 160, 120);
        assert_eq!(saved.vertebrae["L1"].source, "human");
        assert_eq!(saved.vertebrae["L1"].centroid, [60.0, 45.0]);
        assert_eq!(saved.vertebrae["L2"].source, "llm");
    }

    #[test]
    fn confirmed_records_are_rejected_and_target_scope_enforced() {
        let fixture = make_fixture();
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut confirmed = Measurement::from_template(
            &template,
            &Transform {
                cx: 68.0,
                cy: 48.0,
                lam: 0.9,
                phi_deg: 1.0,
            },
        );
        confirmed.vertebra = "L1".to_string();
        confirmed.review_state = "confirmed".to_string();
        confirmed.source = "human".to_string();
        session.open_image(&fixture.image_path, 160, 120);
        session.add_measurement(confirmed).unwrap();

        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        let err = toolbox.execute("save_draft", &draft_args()).unwrap_err();
        assert!(err.contains("confirmed"), "{err}");
        // Target scope refuses L2 before even reaching draft write.
        let mut l2 = draft_args();
        l2["vertebra"] = json!("L2");
        let err = toolbox.execute("save_draft", &l2).unwrap_err();
        assert!(err.contains("this task only allows L1"), "{err}");
        // Review task refuses writes (not even available).
        let mut review = make_toolbox(
            &fixture,
            make_job(&fixture, "review", None, None),
            None,
        );
        assert_eq!(
            review.execute("mark_missing", &json!({"vertebra": "L1"})).unwrap_err(),
            "tool not available: mark_missing"
        );

        // Allowed pending vertebrae subset enforced.
        let fixture2 = make_fixture();
        let mut allowed = HashSet::new();
        allowed.insert("L1".to_string());
        let mut pending = make_toolbox(
            &fixture2,
            make_job(&fixture2, "track_frames", None, None),
            Some(allowed),
        );
        let err = pending.execute("save_draft", &l2).unwrap_err();
        assert!(err.contains("L2 is not a pending target level for R01.jpg"), "{err}");
        let (saved, _) = pending.execute("save_draft", &draft_args()).unwrap();
        assert_eq!(saved["ok"], true);
        assert!(pending.write_complete());
    }

    #[test]
    fn mark_missing_writes_draft_and_repeat_writes_stay_isolated() {
        let fixture = make_fixture();
        // Primary confirmed L1.
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut primary = Measurement::from_template(
            &template,
            &Transform {
                cx: 66.0,
                cy: 46.0,
                lam: 0.9,
                phi_deg: 0.0,
            },
        );
        primary.vertebra = "L1".to_string();
        primary.review_state = "confirmed".to_string();
        primary.source = "human".to_string();
        session.open_image(&fixture.image_path, 160, 120);
        session.add_measurement(primary).unwrap();

        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let (missing, _) = toolbox
            .execute(
                "mark_missing",
                &json!({"vertebra": "L2", "reason": "occluded", "note": "重叠"}),
            )
            .unwrap();
        assert_eq!(missing["ok"], true);
        assert_eq!(missing["review_state"], "draft");
        assert_eq!(missing["source"], "llm");
        assert_eq!(missing["reason"], "occluded");
        assert_eq!(toolbox.missing.len(), 1);
        assert_eq!(toolbox.missing[0]["note"], "重叠");
        assert_eq!(toolbox.last_write_summary, "已标记 L2 缺失");
        assert!(toolbox.wrote);

        // Repeat job is blind and writes only repeat-scoped draft.
        let mut blind = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), Some("R2")),
            None,
        );
        let (saved, _) = blind.execute("save_draft", &draft_args()).unwrap();
        assert_eq!(saved["ok"], true);
        let repeat_target = blind.write_target_path().unwrap();
        assert!(repeat_target.exists());
        let repeat_frame = SubjectStore::new(&fixture.subject_root)
            .unwrap()
            .load_repeat(&fixture.image_path, "R2", 160, 120)
            .unwrap();
        assert_eq!(repeat_frame.vertebrae["L1"].review_state, "draft");
        assert_eq!(repeat_frame.vertebrae["L1"].source, "llm");
        // Primary annotation untouched.
        let primary_frame = SubjectStore::new(&fixture.subject_root)
            .unwrap()
            .load_frame(&fixture.image_path, 160, 120);
        assert_eq!(primary_frame.vertebrae["L1"].review_state, "confirmed");
        assert_eq!(primary_frame.vertebrae["L1"].source, "human");

        // mark_missing with existing confirmed repeat record is rejected.
        let mut repeat_confirmed = Session::new(&fixture.subject_root).unwrap();
        let mut missing_record = MissingRecord::new("L1");
        missing_record.review_state = "confirmed".to_string();
        missing_record.source = "human".to_string();
        repeat_confirmed
            .open_repeat(&fixture.image_path, "R3", 160, 120)
            .unwrap();
        repeat_confirmed.mark_missing(missing_record).unwrap();
        let mut blind2 = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), Some("R3")),
            None,
        );
        let err = blind2
            .execute("mark_missing", &json!({"vertebra": "L1"}))
            .unwrap_err();
        assert!(err.contains("confirmed"), "{err}");
        // Blind get_qc_issues is unavailable.
        let err = blind2.execute("get_qc_issues", &json!({})).unwrap_err();
        assert_eq!(err, "tool not available: get_qc_issues");
        // Repeat track_from_previous is excluded from schema/dispatch.
        let err = blind2
            .execute("track_from_previous", &json!({}))
            .unwrap_err();
        assert_eq!(err, "tool not available: track_from_previous");
    }

    #[test]
    fn adjust_and_batch_validation_edges() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let (adjusted, _) = toolbox
            .execute(
                "adjust_candidate",
                &json!({
                    "candidate": {
                        "vertebra": "L1",
                        "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0
                    },
                    "dx": 2.0, "dy": -1.0, "scale_factor": 1.1, "rotate_deg": 3.0
                }),
            )
            .unwrap();
        assert_eq!(adjusted["cx"], 72.0);
        assert_eq!(adjusted["cy"], 49.0);
        assert_eq!(adjusted["lam"], 0.88);
        assert_eq!(adjusted["phi_deg"], 3.0);

        assert_eq!(
            toolbox
                .execute("save_drafts", &json!({"candidates": "bad"}))
                .unwrap_err(),
            "candidates must be a list"
        );
        assert_eq!(
            toolbox
                .execute("save_drafts", &json!({"candidates": []}))
                .unwrap_err(),
            "candidates must not be empty"
        );
        let too_many: Vec<Value> = (0..7).map(|_| draft_args()).collect();
        let err = toolbox
            .execute("save_drafts", &json!({"candidates": too_many}))
            .unwrap_err();
        assert_eq!(err, "at most 6 candidates per call");

        let (templates, _) = toolbox
            .execute("list_templates", &json!({"vertebra": "L1"}))
            .unwrap();
        assert!(templates["templates"]["L1"].is_array());
        let (ctx, _) = toolbox.execute("get_frame_context", &json!({})).unwrap();
        assert_eq!(ctx["subject"], "0001");
        assert_eq!(ctx["frame"], "R01.jpg");
        let (track, _) = toolbox
            .execute("track_from_previous", &json!({"vertebrae": ["L1"]}))
            .unwrap();
        assert_eq!(track["found"], false);
    }
    #[test]
    fn templates_expose_source_size_scale_hints_and_frame_completion() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let (listed, _) = toolbox.execute("list_templates", &json!({})).unwrap();
        let item = &listed["templates"]["L1"][0];
        assert_eq!(item["source_image_size"], json!([160, 120]));
        assert_eq!(item["template_coordinate_frame"], "source_image");
        assert_eq!(item["matches_current_frame_size"], true);
        let hint = item["initial_lam_hint"].as_f64().unwrap();
        assert!((hint - 1.0).abs() < 1e-6, "{hint}");
        let (context, _) = toolbox.execute("get_frame_context", &json!({})).unwrap();
        assert_eq!(context["templates"]["L1"][0]["source_image_size"], json!([160, 120]));
        assert_eq!(context["templates"]["L1"][0]["matches_current_frame_size"], true);
        assert_eq!(toolbox.required_levels(), ["L1", "L2"]);
        assert_eq!(toolbox.pending_remaining(), ["L1", "L2"]);
        assert!(!toolbox.write_complete());
        let l2 = json!({
            "vertebra": "L2", "cx": 70, "cy": 50, "lam": 0.8,
            "phi_deg": 0, "template_version": 1
        });
        let (saved, _) = toolbox
            .execute("save_drafts", &json!({"candidates": [draft_args(), l2]}))
            .unwrap();
        assert_eq!(saved["saved"], 2);
        assert!(toolbox.pending_remaining().is_empty());
        assert!(toolbox.write_complete());
        assert_eq!(toolbox.completion_summary(), "已保存 L1、L2 草稿");
    }

    fn confirmed_measurement(template: &Template, vertebra: &str) -> Measurement {
        let mut measurement = Measurement::from_template(
            template,
            &Transform {
                cx: 66.0,
                cy: 46.0,
                lam: 0.9,
                phi_deg: 0.0,
            },
        );
        measurement.vertebra = vertebra.to_string();
        measurement.review_state = "confirmed".to_string();
        measurement.source = "human".to_string();
        measurement
    }

    #[test]
    fn annotate_frame_targets_only_unrecorded_levels_and_keeps_explicit_targets() {
        let fixture = make_fixture();
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        session.open_image(&fixture.image_path, 160, 120);
        session
            .add_measurement(confirmed_measurement(&template, "L1"))
            .unwrap();

        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        assert_eq!(toolbox.required_levels(), ["L2"]);
        assert_eq!(toolbox.pending_remaining(), ["L2"]);
        assert!(!toolbox.write_complete());
        let l2 = json!({
            "vertebra": "L2", "cx": 70, "cy": 50, "lam": 0.8,
            "phi_deg": 0, "template_version": 1
        });
        let (saved, _) = toolbox.execute("save_draft", &l2).unwrap();
        assert_eq!(saved["ok"], true);
        assert!(toolbox.pending_remaining().is_empty());
        assert!(toolbox.write_complete());

        // Explicit annotate_vertebra still targets its requested level and
        // surfaces the confirmed overwrite conflict.
        let mut explicit = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        assert_eq!(explicit.required_levels(), ["L1"]);
        assert_eq!(explicit.pending_remaining(), ["L1"]);
        let err = explicit.execute("save_draft", &draft_args()).unwrap_err();
        assert!(err.contains("confirmed"), "{err}");
    }

    #[test]
    fn annotate_frame_with_all_levels_recorded_has_no_targets() {
        let fixture = make_fixture();
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let l1 = session.template("L1").unwrap().clone();
        session.open_image(&fixture.image_path, 160, 120);
        session
            .add_measurement(confirmed_measurement(&l1, "L1"))
            .unwrap();
        let mut missing = MissingRecord::new("L2");
        missing.review_state = "confirmed".to_string();
        missing.source = "human".to_string();
        session.mark_missing(missing).unwrap();

        let toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        assert!(toolbox.required_levels().is_empty());
        assert!(toolbox.pending_remaining().is_empty());
    }

    #[test]
    fn annotate_frame_repeat_targets_read_repeat_records_only() {
        let fixture = make_fixture();
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let l1 = session.template("L1").unwrap().clone();
        session.open_image(&fixture.image_path, 160, 120);
        session
            .add_measurement(confirmed_measurement(&l1, "L1"))
            .unwrap();
        let mut primary_missing = MissingRecord::new("L2");
        primary_missing.review_state = "confirmed".to_string();
        primary_missing.source = "human".to_string();
        session.mark_missing(primary_missing).unwrap();

        // Primary frame is fully recorded, but the blind repeat is empty so
        // both templated levels are still pending in repeat scope.
        let repeat_job = make_job(&fixture, "annotate_frame", None, Some("R2"));
        let repeat = make_toolbox(&fixture, repeat_job, None);
        assert_eq!(repeat.required_levels(), ["L1", "L2"]);
        assert_eq!(repeat.pending_remaining(), ["L1", "L2"]);
        let repeat_path = SubjectStore::new(&fixture.subject_root)
            .unwrap()
            .repeat_path(&fixture.image_path, "R2")
            .unwrap();
        assert!(
            !repeat_path.exists(),
            "constructing the toolbox must not create repeat files"
        );

        // Recording L2 in the repeat leaves L1 pending, even though L1 is
        // confirmed on the primary frame (no primary leak into targets).
        let mut repeat_session = Session::new(&fixture.subject_root).unwrap();
        let l2 = repeat_session.template("L2").unwrap().clone();
        repeat_session
            .open_repeat(&fixture.image_path, "R2", 160, 120)
            .unwrap();
        repeat_session
            .add_measurement(confirmed_measurement(&l2, "L2"))
            .unwrap();
        let repeat_after = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, Some("R2")),
            None,
        );
        assert_eq!(repeat_after.required_levels(), ["L1"]);
        assert_eq!(repeat_after.pending_remaining(), ["L1"]);
    }

    fn add_template(fixture: &Fixture, vertebra: &str) {
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let mut template = Template::build(
            vertebra,
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            "高剂量X线/R01.jpg",
            1,
            1.0,
        )
        .unwrap();
        session.save_template(&mut template).unwrap();
    }

    fn vertebra_render_args(vertebra: &str, cx: f64) -> Value {
        json!({
            "vertebra": vertebra,
            "candidate": {
                "vertebra": vertebra,
                "cx": cx,
                "cy": 50.0,
                "lam": 0.8,
                "phi_deg": 0.0,
                "template_version": 1
            },
            "show_existing": false
        })
    }

    fn quick_fit_args(vertebra: &str, cx: f64) -> Value {
        json!({
            "vertebra": vertebra,
            "cx": cx,
            "cy": 50.0,
            "lam": 0.8,
            "phi_deg": 0.0,
            "template_version": 1,
            "search_radius": 1.0,
            "scale_range": 0.0,
            "angle_range_deg": 0.0,
            "max_candidates": 1,
            "denoise": false
        })
    }

    fn adjust_args(dx: f64) -> Value {
        json!({
            "candidate": {
                "vertebra": "L1",
                "cx": 70.0,
                "cy": 50.0,
                "lam": 0.8,
                "phi_deg": 0.0
            },
            "dx": dx
        })
    }

    #[test]
    fn adjacent_identical_tool_calls_are_rejected_without_rerunning() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let target = toolbox.write_target_path().unwrap();
        let (_, images) = toolbox
            .execute("render_frame", &json!({"title": "same"}))
            .unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!(toolbox.render_counter, 1);
        let _ = toolbox.take_latest_preview();

        let err = toolbox
            .execute("render_frame", &json!({"title": "same"}))
            .unwrap_err();
        assert_eq!(err, REPEAT_CALL_ERROR);
        assert!(err.contains("重复调用"));
        assert!(err.contains("save_draft / mark_missing"));
        assert_eq!(toolbox.render_counter, 1, "rejected call must not render");
        assert!(toolbox.take_latest_preview().is_none());
        assert!(!fixture
            .data_root
            .join("work")
            .join("tb")
            .join("render_2.png")
            .exists());
        assert!(!target.exists(), "guard must never write annotations");

        // Object key order is normalized before signature comparison.
        let first_render = vertebra_render_args("L1", 70.0);
        toolbox
            .execute("render_vertebra", &first_render)
            .unwrap();
        let mut reordered = Map::new();
        for key in ["show_existing", "candidate", "vertebra"] {
            if let Some(value) = first_render.get(key) {
                reordered.insert(key.to_string(), value.clone());
            }
        }
        let err = toolbox
            .execute("render_vertebra", &Value::Object(reordered))
            .unwrap_err();
        assert_eq!(err, REPEAT_CALL_ERROR);

        // Different parameters for the same tool are allowed.
        let (rendered, _) = toolbox
            .execute("render_vertebra", &vertebra_render_args("L2", 70.0))
            .unwrap();
        assert_eq!(rendered["vertebra"], "L2");

        // Rejected duplicates do not consume budget: render_frame budget is 2
        // for annotate_frame, first call above used 1 and duplicate used none.
        toolbox
            .execute("render_grid", &json!({"rows": 2, "cols": 2}))
            .unwrap();
        toolbox
            .execute("render_frame", &json!({"title": "other"}))
            .unwrap();
        let err = toolbox
            .execute("render_frame", &json!({"title": "third"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_frame 最多 2 次）"), "{err}");
    }

    #[test]
    fn annotate_vertebra_observation_budgets_are_enforced() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        let target = toolbox.write_target_path().unwrap();

        toolbox
            .execute("render_frame", &json!({"title": "a"}))
            .unwrap();
        let before = toolbox.render_counter;
        let err = toolbox
            .execute("render_frame", &json!({"title": "b"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_frame 最多 1 次）"), "{err}");
        assert!(err.contains("save_draft / mark_missing"), "{err}");
        assert_eq!(toolbox.render_counter, before);

        toolbox
            .execute("render_template", &json!({"vertebra": "L1"}))
            .unwrap();
        let before = toolbox.render_counter;
        let err = toolbox
            .execute("render_template", &json!({"vertebra": "L2"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_template 最多 1 次）"), "{err}");
        assert_eq!(toolbox.render_counter, before);

        for cx in [70.0, 71.0, 72.0] {
            toolbox
                .execute("render_vertebra", &vertebra_render_args("L1", cx))
                .unwrap();
        }
        let err = toolbox
            .execute("render_vertebra", &vertebra_render_args("L1", 73.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_vertebra 最多 3 次）"), "{err}");

        toolbox
            .execute("render_grid", &json!({"rows": 2, "cols": 2}))
            .unwrap();
        let err = toolbox
            .execute(
                "render_landmarks",
                &json!({"landmarks": [{"label": "L1", "x": 20, "y": 20}]}),
            )
            .unwrap_err();
        assert!(
            err.contains("render_grid 与 render_landmarks 合计最多 1 次"),
            "{err}"
        );

        toolbox
            .execute("fit_template", &quick_fit_args("L1", 70.0))
            .unwrap();
        toolbox
            .execute("fit_template", &quick_fit_args("L1", 71.0))
            .unwrap();
        let err = toolbox
            .execute("fit_template", &quick_fit_args("L1", 72.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（fit_template 最多 2 次）"), "{err}");

        toolbox.execute("adjust_candidate", &adjust_args(1.0)).unwrap();
        toolbox.execute("adjust_candidate", &adjust_args(2.0)).unwrap();
        let err = toolbox
            .execute("adjust_candidate", &adjust_args(3.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（adjust_candidate 最多 2 次）"), "{err}");

        // Context/read tools and writes are not observation-budget limited.
        toolbox
            .execute("get_frame_context", &json!({}))
            .unwrap();
        toolbox
            .execute("list_templates", &json!({"vertebra": "L1"}))
            .unwrap();
        toolbox
            .execute("get_annotation_guide", &json!({}))
            .unwrap();
        assert!(!target.exists());
        let (saved, _) = toolbox.execute("save_draft", &draft_args()).unwrap();
        assert_eq!(saved["ok"], true);
        assert!(target.exists());
    }

    #[test]
    fn annotate_frame_observation_budgets_include_fit_per_vertebra_and_total() {
        let fixture = make_fixture();
        add_template(&fixture, "L3");
        add_template(&fixture, "L4");
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let target = toolbox.write_target_path().unwrap();

        toolbox
            .execute("render_frame", &json!({"title": "a"}))
            .unwrap();
        toolbox
            .execute("render_frame", &json!({"title": "b"}))
            .unwrap();
        let err = toolbox
            .execute("render_frame", &json!({"title": "c"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_frame 最多 2 次）"), "{err}");

        toolbox
            .execute("render_template", &json!({"vertebra": "L1"}))
            .unwrap();
        let err = toolbox
            .execute("render_template", &json!({"vertebra": "L2"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_template 最多 1 次）"), "{err}");

        for cx in [70.0, 71.0, 72.0, 73.0] {
            toolbox
                .execute("render_vertebra", &vertebra_render_args("L1", cx))
                .unwrap();
        }
        let err = toolbox
            .execute("render_vertebra", &vertebra_render_args("L1", 74.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_vertebra 最多 4 次）"), "{err}");

        toolbox
            .execute(
                "render_landmarks",
                &json!({"landmarks": [{"label": "L1", "x": 20, "y": 20}]}),
            )
            .unwrap();
        let err = toolbox
            .execute("render_grid", &json!({"rows": 2, "cols": 2}))
            .unwrap_err();
        assert!(
            err.contains("render_grid 与 render_landmarks 合计最多 1 次"),
            "{err}"
        );

        // Same vertebra at most twice.
        toolbox
            .execute("fit_template", &quick_fit_args("L1", 70.0))
            .unwrap();
        toolbox
            .execute("fit_template", &quick_fit_args("L1", 71.0))
            .unwrap();
        let err = toolbox
            .execute("fit_template", &quick_fit_args("L1", 72.0))
            .unwrap_err();
        assert!(
            err.contains("fit_template 对 L1 最多 2 次"),
            "{err}"
        );

        // Total 8: remaining 6 fits over L2/L3/L4 fill the budget.
        for level in ["L2", "L3", "L4"] {
            toolbox
                .execute("fit_template", &quick_fit_args(level, 70.0))
                .unwrap();
            toolbox
                .execute("fit_template", &quick_fit_args(level, 71.0))
                .unwrap();
        }
        let err = toolbox
            .execute("fit_template", &quick_fit_args("L2", 72.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（fit_template 最多 8 次）"), "{err}");

        for dx in 1..=6 {
            toolbox
                .execute("adjust_candidate", &adjust_args(dx as f64))
                .unwrap();
        }
        let err = toolbox
            .execute("adjust_candidate", &adjust_args(7.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（adjust_candidate 最多 6 次）"), "{err}");
        assert!(!target.exists(), "observation tools must not write annotations");
    }

    #[test]
    fn track_frames_and_review_observation_budgets_are_enforced() {
        let fixture = make_fixture();
        let mut track = make_toolbox(
            &fixture,
            make_job(&fixture, "track_frames", None, None),
            None,
        );
        track
            .execute("render_frame", &json!({"title": "a"}))
            .unwrap();
        let err = track
            .execute("render_frame", &json!({"title": "b"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_frame 最多 1 次）"), "{err}");

        track
            .execute("render_template", &json!({"vertebra": "L1"}))
            .unwrap();
        let err = track
            .execute("render_template", &json!({"vertebra": "L2"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_template 最多 1 次）"), "{err}");

        for cx in [70.0, 71.0] {
            track
                .execute("render_vertebra", &vertebra_render_args("L1", cx))
                .unwrap();
        }
        let err = track
            .execute("render_vertebra", &vertebra_render_args("L1", 72.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_vertebra 最多 2 次）"), "{err}");

        track
            .execute("render_grid", &json!({"rows": 2, "cols": 2}))
            .unwrap();
        let err = track
            .execute(
                "render_landmarks",
                &json!({"landmarks": [{"label": "L1", "x": 20, "y": 20}]}),
            )
            .unwrap_err();
        assert!(
            err.contains("render_grid 与 render_landmarks 合计最多 1 次"),
            "{err}"
        );

        for level in ["L1", "L2"] {
            track
                .execute("fit_template", &quick_fit_args(level, 70.0))
                .unwrap();
            track
                .execute("fit_template", &quick_fit_args(level, 71.0))
                .unwrap();
        }
        let err = track
            .execute("fit_template", &quick_fit_args("L1", 72.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（fit_template 最多 4 次）"), "{err}");

        // Review budgets apply when a render tool is somehow exposed to the
        // review task (the normal schema only exposes review read tools).
        let mut review = make_toolbox(
            &fixture,
            make_job(&fixture, "review", None, None),
            None,
        );
        for name in [
            "render_frame",
            "render_template",
            "render_vertebra",
            "render_grid",
            "render_landmarks",
        ] {
            review.allowed.insert(name.to_string());
        }
        review
            .execute("render_frame", &json!({"title": "a"}))
            .unwrap();
        let err = review
            .execute("render_frame", &json!({"title": "b"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_frame 最多 1 次）"), "{err}");

        review
            .execute("render_template", &json!({"vertebra": "L1"}))
            .unwrap();
        let err = review
            .execute("render_template", &json!({"vertebra": "L2"}))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_template 最多 1 次）"), "{err}");

        for cx in [70.0, 71.0] {
            review
                .execute("render_vertebra", &vertebra_render_args("L1", cx))
                .unwrap();
        }
        let err = review
            .execute("render_vertebra", &vertebra_render_args("L1", 72.0))
            .unwrap_err();
        assert!(err.contains("已达到观察上限（render_vertebra 最多 2 次）"), "{err}");

        review
            .execute("render_grid", &json!({"rows": 2, "cols": 2}))
            .unwrap();
        let err = review
            .execute(
                "render_landmarks",
                &json!({"landmarks": [{"label": "L1", "x": 20, "y": 20}]}),
            )
            .unwrap_err();
        assert!(
            err.contains("render_grid 与 render_landmarks 合计最多 1 次"),
            "{err}"
        );
    }

    fn octagon_contour(cx: f64, cy: f64, hw: f64, hh: f64) -> Vec<[f64; 2]> {
        let chamfer = 0.35;
        vec![
            [cx - hw * (1.0 - chamfer), cy - hh],
            [cx + hw * (1.0 - chamfer), cy - hh],
            [cx + hw, cy - hh * (1.0 - chamfer)],
            [cx + hw, cy + hh * (1.0 - chamfer)],
            [cx + hw * (1.0 - chamfer), cy + hh],
            [cx - hw * (1.0 - chamfer), cy + hh],
            [cx - hw, cy + hh * (1.0 - chamfer)],
            [cx - hw, cy - hh * (1.0 - chamfer)],
        ]
    }

    fn point_in_poly(x: f64, y: f64, points: &[[f64; 2]]) -> bool {
        let mut inside = false;
        let n = points.len();
        let mut j = n - 1;
        for i in 0..n {
            let pi = points[i];
            let pj = points[j];
            let intersect = ((pi[1] > y) != (pj[1] > y))
                && (x < (pj[0] - pi[0]) * (y - pi[1]) / (pj[1] - pi[1]) + pi[0]);
            if intersect {
                inside = !inside;
            }
            j = i;
        }
        inside
    }

    fn make_locate_fixture() -> Fixture {
        let temp = tempdir().unwrap();
        let data_root = temp.path().join("data");
        let subject_root = data_root.join("S01");
        let series_dir = subject_root.join("高剂量X线");
        fs::create_dir_all(&series_dir).unwrap();
        let contours: Vec<(String, Vec<[f64; 2]>)> = [("L1", 150.0), ("L2", 300.0), ("L3", 450.0)]
            .into_iter()
            .map(|(level, cy)| {
                (level.to_string(), octagon_contour(200.0, cy, 28.0, 18.0))
            })
            .collect();
        let mut img = image::GrayImage::new(400, 600);
        for y in 0..600u32 {
            for x in 0..400u32 {
                let dx = (x as f64 + 0.5 - 200.0) / 130.0;
                let dy = (y as f64 + 0.5 - 300.0) / 250.0;
                let mut value = if dx * dx + dy * dy <= 1.0 { 100u8 } else { 0u8 };
                for (_, contour) in &contours {
                    if point_in_poly(x as f64 + 0.5, y as f64 + 0.5, contour) {
                        value = 230;
                    }
                }
                img.put_pixel(x, y, image::Luma([value]));
            }
        }
        let image_path = series_dir.join("R01.png");
        img.save(&image_path).unwrap();
        let store = SubjectStore::new(&subject_root).unwrap();
        let mut templates = std::collections::BTreeMap::new();
        for (level, contour) in &contours {
            let template = Template::build(
                level,
                contour,
                &[0, 1],
                "高剂量X线/R01.png",
                -1,
                2.0,
            )
            .unwrap();
            templates.insert(level.clone(), template);
        }
        store.save_templates(&templates, None).unwrap();
        Fixture {
            _temp: temp,
            data_root,
            subject_root,
            image_path,
        }
    }

    #[test]
    fn locate_vertebrae_caches_candidates_and_saves_returned_results() {
        let fixture = make_locate_fixture();
        // make_job uses R01.jpg; the locate fixture stores R01.png, so build
        // the job explicitly for this frame.
        let job = Arc::new(
            AgentJob::new(
                "agent_locate",
                "S01",
                "高剂量X线",
                "R01.png",
                None,
                "annotate_frame",
                None,
                1000.0,
                12,
            )
            .with_subject_root(Some(fixture.subject_root.clone()))
            .with_frame_count(1),
        );
        let workdir = fixture.data_root.join("work").join("locate");
        let mut toolbox = AgentToolbox::new(
            &fixture.data_root,
            job,
            AgentConfig::default(),
            workdir,
            None,
            None,
        )
        .unwrap();
        let (result, images) = toolbox
            .execute(
                "locate_vertebrae",
                &json!({"include_alternatives": true}),
            )
            .unwrap();
        assert_eq!(images.len(), 1);
        assert!(images[0].starts_with(b"\x89PNG"));
        assert_eq!(result["ok"], true);
        assert!(result.get("path").is_none());
        let candidates = result["candidates"].as_array().unwrap().clone();
        assert_eq!(candidates.len(), 3, "result: {result}");
        for level in ["L1", "L2", "L3"] {
            assert!(toolbox.candidate_cache.contains_key(level), "cache {level}");
        }
        assert!(result["candidates"][0].get("score").is_some());
        assert!(result["candidates"][0].get("confidence").is_some());
        assert!(result["candidates"][0].get("source").is_some());
        assert_eq!(toolbox.take_latest_preview().unwrap(), images[0]);

        // Second locate in the same task is rejected by the observation budget.
        let err = toolbox
            .execute("locate_vertebrae", &json!({"vertebrae": ["L1"]}))
            .unwrap_err();
        assert!(
            err.contains("已达到观察上限（locate_vertebrae 最多 1 次）"),
            "{err}"
        );

        // Cached locate candidates can be rendered by vertebra without resending.
        let (rendered, _) = toolbox
            .execute(
                "render_vertebra",
                &json!({"vertebra": "L1", "show_existing": false}),
            )
            .unwrap();
        let locate_cx = candidates[0]["cx"].as_f64().unwrap();
        let rendered_cx = rendered["candidate"]["cx"].as_f64().unwrap();
        assert!(
            (rendered_cx - locate_cx).abs() < 1e-3,
            "cached locate candidate should be used: locate={locate_cx} rendered={rendered_cx}"
        );

        // Returned candidates (with extra score/confidence/source metadata) can
        // be saved directly via both save_draft and save_drafts.
        let (single, _) = toolbox
            .execute("save_draft", &candidates[0])
            .unwrap();
        assert_eq!(single["ok"], true);
        assert_eq!(single["result"]["review_state"], "draft");
        assert_eq!(single["result"]["source"], "llm");
        let (batch, _) = toolbox
            .execute(
                "save_drafts",
                &json!({"candidates": [candidates[1], candidates[2]]}),
            )
            .unwrap();
        assert_eq!(batch["ok"], true);
        assert_eq!(batch["saved"], 2);
        for row in batch["results"].as_array().unwrap() {
            assert_eq!(row["review_state"], "draft");
            assert_eq!(row["source"], "llm");
            assert!((row["cx"].as_f64().unwrap() - 200.0).abs() < 15.0);
            assert!(row.get("phi_deg").is_some(), "saved draft row should keep phi_deg: {row}");
        }
        let saved = SubjectStore::new(&fixture.subject_root)
            .unwrap()
            .load_frame(&fixture.image_path, 400, 600);
        for level in ["L1", "L2", "L3"] {
            assert_eq!(saved.vertebrae[level].review_state, "draft");
            assert_eq!(saved.vertebrae[level].source, "llm");
        }
        assert!(toolbox.write_complete());
    }

    #[test]
    fn levels_missing_from_full_frame_locate_cannot_be_fitted_or_saved_from_scratch() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        toolbox
            .locate_full_levels
            .get_or_insert_with(HashSet::new)
            .insert("L1".to_string());
        // L2 was not returned by the full-frame locate and has no cached
        // candidate, so inventing a rough placement via fit is blocked.
        let err = toolbox
            .execute("fit_template", &quick_fit_args("L2", 70.0))
            .unwrap_err();
        assert!(err.contains("locate_vertebrae 未在当前帧定位到 L2"), "{err}");
        // Directly saving an invented L2 candidate is blocked as well.
        let draft = json!({
            "vertebra": "L2", "cx": 70, "cy": 50, "lam": 0.8,
            "phi_deg": 0, "template_version": 1
        });
        let err = toolbox.execute("save_draft", &draft).unwrap_err();
        assert!(err.contains("locate_vertebrae 未在当前帧定位到 L2"), "{err}");
    }

    #[test]
    fn render_bone_enhanced_returns_preview_and_enforces_budget() {
        let fixture = make_fixture();
        let mut toolbox = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_frame", None, None),
            None,
        );
        let (result, images) = toolbox
            .execute("render_bone_enhanced", &json!({}))
            .unwrap();
        assert_eq!(images.len(), 1);
        assert!(images[0].starts_with(b"\x89PNG"));
        assert_eq!(result["ok"], true);
        assert_eq!(result["width"], 160);
        assert_eq!(result["height"], 120);
        assert_eq!(result["options"]["spine_mask"], true);
        assert_eq!(result["options"]["grid"], false);
        assert!(result["options"]["max_size"].is_null());
        assert!(result.get("path").is_none());
        assert_eq!(toolbox.take_latest_preview().unwrap(), images[0]);
        assert_eq!(toolbox.render_counter, 1);

        let err = toolbox
            .execute("render_bone_enhanced", &json!({"grid": true}))
            .unwrap_err();
        assert!(
            err.contains("已达到观察上限（render_bone_enhanced 最多 1 次）"),
            "{err}"
        );

        // Optional max_size is clamped to the schema range and passed through.
        let mut second = make_toolbox(
            &fixture,
            make_job(&fixture, "annotate_vertebra", Some("L1"), None),
            None,
        );
        let (clamped, _) = second
            .execute(
                "render_bone_enhanced",
                &json!({"spine_mask": false, "grid": true, "max_size": 50}),
            )
            .unwrap();
        assert_eq!(clamped["options"]["spine_mask"], false);
        assert_eq!(clamped["options"]["grid"], true);
        assert_eq!(clamped["options"]["max_size"], 300);
    }

    fn seed_adjust_measurement(
        fixture: &Fixture,
        level: &str,
        cx: f64,
        cy: f64,
        lam: f64,
        phi_deg: f64,
        review_state: &str,
        source: &str,
    ) {
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let template = session.template(level).unwrap().clone();
        let mut measurement = Measurement::from_template(
            &template,
            &Transform {
                cx,
                cy,
                lam,
                phi_deg,
            },
        );
        measurement.vertebra = level.to_string();
        measurement.review_state = review_state.to_string();
        measurement.source = source.to_string();
        session.open_image(&fixture.image_path, 160, 120);
        session.add_measurement(measurement).unwrap();
    }

    fn make_adjust_job(fixture: &Fixture, vertebra: &str, repeat: Option<&str>) -> Arc<AgentJob> {
        Arc::new(
            AgentJob::new(
                "agent_adjust",
                "0001",
                "高剂量X线",
                "R01.jpg",
                repeat,
                "adjust_annotation",
                Some(vertebra),
                1000.0,
                8,
            )
            .with_subject_root(Some(fixture.subject_root.clone()))
            .with_frame_count(1)
            .with_instruction(Some("稍微向右下移动".to_string())),
        )
    }

    #[test]
    fn adjust_toolbox_exposes_only_local_tools_and_enforces_target_scope() {
        let fixture = make_fixture();
        seed_adjust_measurement(&fixture, "L1", 70.0, 50.0, 0.8, 0.0, "draft", "llm");
        seed_adjust_measurement(&fixture, "L2", 60.0, 90.0, 0.8, 0.0, "draft", "llm");
        let job = make_adjust_job(&fixture, "L1", None);
        let mut toolbox = make_toolbox(&fixture, job, None);
        let names: Vec<String> = toolbox
            .tool_schemas()
            .iter()
            .map(|schema| schema["function"]["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "get_annotation_guide",
                "get_frame_context",
                "list_templates",
                "render_template",
                "render_bone_enhanced",
                "render_vertebra",
                "adjust_candidate",
                "fit_template",
                "save_draft",
            ]
        );
        for forbidden in [
            "locate_vertebrae",
            "render_frame",
            "render_grid",
            "render_landmarks",
            "propose_chain_from_seed",
            "propose_chain_from_seeds",
            "track_from_previous",
            "get_qc_issues",
            "save_drafts",
            "mark_missing",
        ] {
            assert!(!names.contains(&forbidden.to_string()), "leaked {forbidden}");
            assert!(
                toolbox.execute(forbidden, &json!({})).is_err(),
                "{forbidden} must be rejected"
            );
        }
        let cached = toolbox.candidate_cache.get("L1").cloned().unwrap();
        assert_eq!(cached["cx"], 70.0);
        assert_eq!(cached["cy"], 50.0);
        assert_eq!(cached["template_version"], 1);
        assert_eq!(cached["template_source"], "高剂量X线/R01.jpg");
        assert_eq!(toolbox.required_levels(), ["L1"]);

        // render_vertebra without candidate uses the seeded selected candidate.
        let (rendered, images) = toolbox
            .execute("render_vertebra", &json!({"vertebra": "L1"}))
            .unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!(rendered["candidate"]["cx"], 70.0);
        let err = toolbox
            .execute("render_vertebra", &json!({"vertebra": "L2"}))
            .unwrap_err();
        assert!(err.contains("adjust_annotation 仅允许查看并调整当前目标层 L1"), "{err}");

        // fit_template works on the target without locate_vertebrae.
        let (fitted, fit_images) = toolbox
            .execute("fit_template", &json!({"vertebra": "L1", "max_candidates": 2}))
            .unwrap();
        assert!(fit_images.is_empty());
        assert_eq!(fitted["vertebra"], "L1");
        assert_eq!(fitted["candidate"]["vertebra"], "L1");
        assert_eq!(fitted["candidate"]["template_version"], 1);
        assert!(toolbox.candidate_cache.contains_key("L1"));

        // adjust_candidate merges template fields from the seeded candidate.
        let (adjusted, _) = toolbox
            .execute(
                "adjust_candidate",
                &json!({
                    "candidate": {"vertebra": "L1", "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0},
                    "dx": 5,
                    "dy": 3,
                    "rotate_deg": 2,
                }),
            )
            .unwrap();
        assert_eq!(adjusted["cx"], 75.0);
        assert_eq!(adjusted["cy"], 53.0);
        assert_eq!(adjusted["phi_deg"], 2.0);
        assert_eq!(adjusted["template_version"], 1);
        assert_eq!(adjusted["template_source"], "高剂量X线/R01.jpg");
        assert_eq!(toolbox.candidate_cache.get("L1").unwrap()["cx"], 75.0);

        let err = toolbox
            .execute(
                "adjust_candidate",
                &json!({"candidate": {"vertebra": "L2", "cx": 60, "cy": 90, "lam": 0.8, "phi_deg": 0}, "dx": 1}),
            )
            .unwrap_err();
        assert!(err.contains("adjust_annotation 仅允许调整当前选中的 AI 草稿 L1"), "{err}");
        let err = toolbox
            .execute("fit_template", &json!({"vertebra": "L2"}))
            .unwrap_err();
        assert!(err.contains("adjust_annotation 仅允许调整当前选中的 AI 草稿 L1"), "{err}");
        let err = toolbox
            .execute(
                "save_draft",
                &json!({"vertebra": "L2", "cx": 60, "cy": 90, "lam": 0.8, "phi_deg": 0, "template_version": 1}),
            )
            .unwrap_err();
        assert!(err.contains("adjust_annotation 仅允许调整当前选中的 AI 草稿 L1"), "{err}");

        let saved_candidate = json!({
            "vertebra": "L1", "cx": 75, "cy": 53, "lam": 0.8, "phi_deg": 2,
            "sign": 1, "template_version": 1, "template_source": "高剂量X线/R01.jpg"
        });
        let (saved, _) = toolbox.execute("save_draft", &saved_candidate).unwrap();
        assert_eq!(saved["saved"], true);
        assert_eq!(saved["result"]["vertebra"], "L1");
        assert_eq!(saved["result"]["review_state"], "draft");
        assert_eq!(saved["result"]["source"], "llm");
        assert_eq!(saved["result"]["cx"], 75.0);
        assert_eq!(toolbox.required_levels(), ["L1"]);
        assert!(toolbox.pending_remaining().is_empty());
        assert!(toolbox.write_complete());
        // Duplicate write of the same level is rejected.
        let mut again = saved_candidate.clone();
        again["cx"] = json!(76);
        let err = toolbox.execute("save_draft", &again).unwrap_err();
        assert!(err.contains("already saved or marked missing"), "{err}");

        // Other levels were never modified.
        let saved_frame = SubjectStore::new(&fixture.subject_root)
            .unwrap()
            .load_frame(&fixture.image_path, 160, 120);
        assert_eq!(saved_frame.vertebrae["L2"].centroid[0], 60.0);
        assert_eq!(saved_frame.vertebrae["L2"].centroid[1], 90.0);
    }

    #[test]
    fn adjust_seed_candidate_converts_measurement_without_transform() {
        let fixture = make_fixture();
        let mut session = Session::new(&fixture.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut measurement = Measurement::from_template(
            &template,
            &Transform {
                cx: 82.0,
                cy: 44.0,
                lam: 0.75,
                phi_deg: 12.0,
            },
        );
        measurement.vertebra = "L1".to_string();
        measurement.review_state = "draft".to_string();
        measurement.source = "llm".to_string();
        let expected_phi = 12.0;
        let expected_lam = measurement.transform.as_ref().unwrap().lam;
        measurement.transform = None;
        measurement.angle_deg = crate::geometry::wrap_deg(
            template.endplate.angle_deg + expected_phi,
        );
        measurement.area_px2 = template.area_px2 * expected_lam * expected_lam;
        measurement.centroid = [82.0, 44.0];
        session.open_image(&fixture.image_path, 160, 120);
        session.add_measurement(measurement).unwrap();

        let candidate = adjust_annotation_seed_candidate(
            &fixture.subject_root,
            &fixture.image_path,
            None,
            "L1",
        )
        .unwrap();
        assert_eq!(candidate["vertebra"], "L1");
        assert!((candidate["cx"].as_f64().unwrap() - 82.0).abs() < 1e-6);
        assert!((candidate["cy"].as_f64().unwrap() - 44.0).abs() < 1e-6);
        assert!((candidate["lam"].as_f64().unwrap() - expected_lam).abs() < 1e-6);
        assert!((candidate["phi_deg"].as_f64().unwrap() - expected_phi).abs() < 1e-6);
        assert_eq!(candidate["sign"], template.endplate.sign);
        assert_eq!(candidate["template_version"], template.version);
        assert_eq!(candidate["template_source"], template.source_image);
    }

}
