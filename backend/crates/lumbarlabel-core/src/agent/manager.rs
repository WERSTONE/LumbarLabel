//! Agent job lifecycle, conversation loop and history integration.
//!
//! Mirrors ``src/lumbarlabel/core/agent/manager.py`` using tokio tasks,
//! `CancellationToken` and thread-safe job state.  The manager is cheap to
//! clone and safe to share as ``Arc<AgentManager>`` in axum handlers.

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::actions::{attach_action_timing, build_action_data};
use super::config::{
    clamp_int, config_to_public, load_config_with_env, normalize_base_url,
    save_config_with_env, AgentConfig, EnvMap, ProviderError,
    DEFAULT_TRACK_FRAMES, MAX_JOBS, MAX_TRACK_FRAMES,
};
use super::jobs::{now_secs, AgentJob};
use super::preview::{pending_levels_for_frame, preview_track_frames};
use super::prompts::{
    safe_error, serialize_tool_result, task_prompt, SYSTEM_PROMPT,
};
use super::provider::{
    test_provider_connection, test_vision_tool_calling, AgentProvider,
    OpenAICompatibleProvider,
};
use super::toolbox::{adjust_annotation_seed_candidate, AgentToolbox};
use super::tools::{
    is_write_tool, tool_event_detail, tool_title,
};
use crate::json_util::{py_int, py_str, py_truthy};
use crate::mcp_data;
use crate::paths::{expand_user, resolve_path};
use crate::series;
use crate::store::normalize_repeat_id_json;

const TASKS: [&str; 5] = [
    "annotate_vertebra",
    "annotate_frame",
    "review",
    "track_frames",
    "adjust_annotation",
];

const MAX_CONTEXT_RENDER_MESSAGES: usize = 2;
const MAX_INCOMPLETE_NUDGES: usize = 2;
const DEFAULT_MAX_TOKENS: i64 = 500_000;
const MIN_MAX_TOKENS: i64 = 10_000;
const MAX_NO_WRITE_ROUNDS_ANNOTATE: usize = 12;
const MAX_NO_WRITE_ROUNDS_GENERAL: usize = 16;
const BUDGET_STOP_MESSAGE: &str = "已达到 token 预算上限，已停止继续调用模型";
const STALL_STOP_MESSAGE: &str = "连续多轮未产生有效写入，已停止任务";

fn elapsed_ms(start: std::time::Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn usage_token(usage: &Value, key: &str) -> i64 {
    usage
        .get(key)
        .filter(|value| py_truthy(value))
        .and_then(|value| py_int(value).ok())
        .unwrap_or(0)
}

fn value_char_count(value: &Value) -> usize {
    match value {
        Value::Null => 0,
        Value::String(text) => text.chars().count(),
        Value::Array(items) => items.iter().map(value_char_count).sum(),
        other if py_truthy(other) => py_str(other).chars().count(),
        _ => 0,
    }
}

/// Remove provider-only metadata/nonstandard reasoning fields from an
/// assistant message so they never re-enter the next API request. Returns
/// `(finish_reason, reasoning_chars)` for diagnostics.
fn extract_assistant_meta(assistant: &mut Value) -> (Value, i64) {
    let mut finish_reason = Value::Null;
    let mut reasoning_chars = 0i64;
    if let Some(map) = assistant.as_object_mut() {
        if let Some(meta) = map.remove("_meta") {
            if let Some(meta_map) = meta.as_object() {
                if let Some(value) = meta_map.get("finish_reason") {
                    if !value.is_null() {
                        finish_reason = value.clone();
                    }
                }
                if let Some(value) = meta_map.get("reasoning_chars") {
                    reasoning_chars = py_int(value).unwrap_or(0).max(0);
                }
            }
        }
        for key in ["reasoning_content", "reasoning"] {
            if let Some(value) = map.remove(key) {
                if reasoning_chars == 0 {
                    let count = value_char_count(&value) as i64;
                    if count > 0 {
                        reasoning_chars = count;
                    }
                }
            }
        }
    }
    (finish_reason, reasoning_chars)
}

fn model_round_entry(
    duration_ms: u64,
    usage: &Value,
    finish_reason: Value,
    assistant_chars: usize,
    assistant_preview: &str,
    reasoning_chars: i64,
    tool_count: usize,
) -> Value {
    json!({
        "duration_ms": duration_ms,
        "prompt_tokens": usage_token(usage, "prompt_tokens"),
        "completion_tokens": usage_token(usage, "completion_tokens"),
        "total_tokens": usage_token(usage, "total_tokens"),
        "finish_reason": finish_reason,
        "assistant_chars": assistant_chars,
        "assistant_preview": assistant_preview,
        "reasoning_chars": reasoning_chars,
        "tool_count": tool_count,
    })
}

fn record_model_round(job: &AgentJob, entry: Value) {
    job.update_result(|result| {
        let items = result
            .entry("model_rounds".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if !items.is_array() {
            *items = Value::Array(Vec::new());
        }
        if let Value::Array(items) = items {
            let mut entry = entry;
            if let Some(map) = entry.as_object_mut() {
                map.insert("round".to_string(), json!(items.len() + 1));
            }
            items.push(entry);
        }
    });
}

fn resolve_max_tokens(raw: Option<&str>) -> i64 {
    match raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<i64>().ok())
    {
        Some(value) if value > 0 => value.max(MIN_MAX_TOKENS),
        _ => DEFAULT_MAX_TOKENS,
    }
}

fn encode_agent_image(bytes: &[u8]) -> (Vec<u8>, &'static str) {
    // Rendered PNGs of X-ray frames are large; convert to JPEG for the model
    // request when that is smaller (the on-disk preview remains PNG).
    if let Ok(img) = image::load_from_memory(bytes) {
        let rgb = img.to_rgb8();
        let mut encoded = Vec::new();
        let mut encoder =
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 82);
        if encoder.encode_image(&rgb).is_ok() && encoded.len() < bytes.len() {
            return (encoded, "image/jpeg");
        }
    }
    (bytes.to_vec(), "image/png")
}

fn is_render_image_message(message: &Value) -> bool {
    if message.get("role").and_then(Value::as_str) != Some("user") {
        return false;
    }
    let Some(parts) = message.get("content").and_then(Value::as_array) else {
        return false;
    };
    parts.iter().any(|part| {
        part.get("type").and_then(Value::as_str) == Some("image_url")
    })
}

fn prune_render_images(messages: &mut [Value], keep_latest: usize) {
    let indices: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| {
            if is_render_image_message(message) {
                Some(index)
            } else {
                None
            }
        })
        .collect();
    let prune_count = indices.len().saturating_sub(keep_latest);
    for index in indices.into_iter().take(prune_count) {
        messages[index] = json!({
            "role": "user",
            "content": "[Earlier rendered image omitted to save context. Re-render if needed.]",
        });
    }
}

fn record_incomplete_levels(job: &AgentJob, frame_label: &str, remaining: &[String]) {
    if remaining.is_empty() {
        return;
    }
    let prefix = if frame_label.is_empty() {
        String::new()
    } else {
        format!("{frame_label}：")
    };
    job.add_warning(&format!(
        "{prefix}未处理节段：{}",
        remaining.join("、")
    ));
    job.update_result(|result| {
        let entry = result
            .entry("incomplete_levels".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(items) = entry {
            for level in remaining {
                let value = Value::String(level.clone());
                if !items.contains(&value) {
                    items.push(value);
                }
            }
        }
    });
}

/// Snapshot of affected annotation files before agent writes:
/// `(path, previous bytes or None if the file did not exist)`.
pub type HistorySnapshot = Vec<(PathBuf, Option<Vec<u8>>)>;

/// Callback invoked once after an agent job wrote drafts.  The callback is run
/// while the mutation lock is held; it should record an undo entry with the
/// supplied before-snapshot.
pub type HistoryCallback =
    Arc<dyn Fn(&Path, &str, &[(PathBuf, Option<Vec<u8>>)]) + Send + Sync>;

/// Factory returning a provider bound to a job cancellation token.
pub type ProviderFactory =
    Arc<dyn Fn(&AgentConfig, CancellationToken) -> Arc<dyn AgentProvider> + Send + Sync>;

/// Public manager error with HTTP-friendly classification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentManagerError {
    /// 400: invalid input, disabled/unconfigured agent, unknown task, etc.
    InvalidInput(String),
    /// 409: conflicting active job or retry of a still-running job.
    Conflict(String),
    /// 404: referenced job not found.
    NotFound(String),
    /// 500: unexpected internal failure.
    Internal(String),
}

impl AgentManagerError {
    pub fn message(&self) -> &str {
        match self {
            Self::InvalidInput(message)
            | Self::Conflict(message)
            | Self::NotFound(message)
            | Self::Internal(message) => message,
        }
    }

    /// Suggested HTTP status code for the API handler layer.
    pub fn status_code(&self) -> u16 {
        match self {
            Self::InvalidInput(_) => 400,
            Self::Conflict(_) => 409,
            Self::NotFound(_) => 404,
            Self::Internal(_) => 500,
        }
    }
}

impl fmt::Display for AgentManagerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for AgentManagerError {}

#[derive(Default)]
struct JobsState {
    jobs: HashMap<String, Arc<AgentJob>>,
    tasks: HashMap<String, JoinHandle<()>>,
}

struct ManagerInner {
    data_root: RwLock<PathBuf>,
    config_path: RwLock<Option<PathBuf>>,
    env: RwLock<Option<EnvMap>>,
    mutation_lock: RwLock<Arc<Mutex<()>>>,
    history_callback: RwLock<Option<HistoryCallback>>,
    provider_factory: RwLock<ProviderFactory>,
    jobs: Mutex<JobsState>,
}

/// Job manager shared by the HTTP API and tests.
#[derive(Clone)]
pub struct AgentManager {
    inner: Arc<ManagerInner>,
}

impl fmt::Debug for AgentManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentManager")
            .field("data_root", &self.data_root())
            .field("config_path", &self.config_path())
            .field("jobs", &self.job_count())
            .finish()
    }
}

fn default_provider_factory() -> ProviderFactory {
    Arc::new(|config: &AgentConfig, cancel: CancellationToken| -> Arc<dyn AgentProvider> {
        let _ = cancel;
        Arc::new(OpenAICompatibleProvider::new(config.clone()))
    })
}

fn track_steps_per_frame(config: &AgentConfig) -> i64 {
    config.max_steps.clamp(2, 5)
}

impl AgentManager {
    /// Create a manager rooted at `data_root`.  Uses the process environment
    /// and default config path unless overridden with the builder methods.
    pub fn new(data_root: impl AsRef<Path>) -> Self {
        let root = resolve_path(&expand_user(data_root.as_ref()));
        Self {
            inner: Arc::new(ManagerInner {
                data_root: RwLock::new(root),
                config_path: RwLock::new(None),
                env: RwLock::new(None),
                mutation_lock: RwLock::new(Arc::new(Mutex::new(()))),
                history_callback: RwLock::new(None),
                provider_factory: RwLock::new(default_provider_factory()),
                jobs: Mutex::new(JobsState::default()),
            }),
        }
    }

    pub fn with_config_path(self, path: impl Into<PathBuf>) -> Self {
        *self
            .inner
            .config_path
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(path.into());
        self
    }

    pub fn with_env(self, env: EnvMap) -> Self {
        *self
            .inner
            .env
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(env);
        self
    }

    pub fn with_mutation_lock(self, lock: Arc<Mutex<()>>) -> Self {
        *self
            .inner
            .mutation_lock
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = lock;
        self
    }

    /// Shared mutation lock used to serialize writes and history callbacks.
    pub fn mutation_lock(&self) -> Arc<Mutex<()>> {
        self.inner
            .mutation_lock
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn with_history_callback(self, callback: HistoryCallback) -> Self {
        *self
            .inner
            .history_callback
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(callback);
        self
    }

    pub fn with_provider_factory(self, factory: ProviderFactory) -> Self {
        *self
            .inner
            .provider_factory
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = factory;
        self
    }

    pub fn set_provider_factory(&self, factory: ProviderFactory) {
        *self
            .inner
            .provider_factory
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = factory;
    }

    pub fn set_history_callback(&self, callback: Option<HistoryCallback>) {
        *self
            .inner
            .history_callback
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = callback;
    }

    // -- data root / config --------------------------------------------------

    pub fn data_root(&self) -> PathBuf {
        self.inner
            .data_root
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Switch the active data root, cancelling any active jobs (mirrors
    /// Python `ApiState.set_data_root` manager interaction).
    pub fn set_data_root(&self, value: impl AsRef<Path>) -> PathBuf {
        self.cancel_active_jobs();
        let root = resolve_path(&expand_user(value.as_ref()));
        *self
            .inner
            .data_root
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = root.clone();
        root
    }

    pub fn config_path(&self) -> Option<PathBuf> {
        self.inner
            .config_path
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn env_map(&self) -> Option<EnvMap> {
        self.inner
            .env
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn max_tokens_budget(&self) -> i64 {
        let raw = match self.env_map() {
            Some(map) => map.get("LUMBARLABEL_AGENT_MAX_TOKENS").cloned(),
            None => std::env::var("LUMBARLABEL_AGENT_MAX_TOKENS").ok(),
        };
        resolve_max_tokens(raw.as_deref())
    }

    fn history_callback(&self) -> Option<HistoryCallback> {
        self.inner
            .history_callback
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn provider_factory(&self) -> ProviderFactory {
        self.inner
            .provider_factory
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Load the current configuration (never exposes the raw API key publicly
    /// except to trusted internal provider construction).
    pub fn config(&self) -> AgentConfig {
        let path = self.config_path();
        let env = self.env_map();
        load_config_with_env(path.as_deref(), env.as_ref())
    }

    pub fn public_config(&self) -> Value {
        config_to_public(&self.config())
    }

    /// Validate and persist configuration updates, returning the public view.
    pub fn update_config(&self, updates: &Value) -> Result<Value, String> {
        let path = self.config_path();
        let env = self.env_map();
        let saved = save_config_with_env(updates, path.as_deref(), env.as_ref())?;
        Ok(config_to_public(&saved))
    }

    /// Probe the `/models` endpoint with optional overrides.
    pub async fn test_connection(&self, overrides: &Value) -> Value {
        let config = self.config();
        test_provider_connection(&config, Some(overrides)).await
    }

    /// Probe image input + tool calling with optional endpoint overrides
    /// (same cross-endpoint key isolation as Python
    /// `_agent_test_capabilities_payload`).
    pub async fn test_capabilities(&self, overrides: &Value) -> Result<Value, String> {
        let base = self.config();
        let mut base_url = base.base_url.clone();
        let mut base_url_changed = false;
        if let Some(raw) = overrides
            .get("base_url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            let normalized = normalize_base_url(raw)?;
            base_url_changed =
                normalized.trim_end_matches('/') != base.base_url.trim().trim_end_matches('/');
            base_url = normalized;
        }
        let model = overrides
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| base.model.clone());
        let api_key = if let Some(raw) = overrides
            .get("api_key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            raw.to_string()
        } else if base_url_changed {
            String::new()
        } else {
            base.api_key.clone()
        };
        let config = AgentConfig {
            enabled: base.enabled,
            provider: base.provider,
            base_url,
            model,
            api_key,
            api_key_source: base.api_key_source,
            max_steps: base.max_steps,
            timeout_s: base.timeout_s,
        };
        Ok(test_vision_tool_calling(&config).await)
    }

    // -- preflight -----------------------------------------------------------

    /// Read-only batch tracking preflight for a primary annotation frame.
    pub fn track_preflight(
        &self,
        subject: &str,
        series_name: &str,
        frame: &str,
        frame_count: Option<i64>,
        repeat: Option<&str>,
    ) -> Result<Value, AgentManagerError> {
        if repeat.map(|value| !value.trim().is_empty()).unwrap_or(false) {
            return Err(AgentManagerError::InvalidInput(
                "blind repeat scope does not support batch tracking preflight".to_string(),
            ));
        }
        let value = frame_count.map(|count| json!(count));
        let data_root = self.data_root();
        preview_track_frames(
            subject,
            series_name,
            frame,
            value.as_ref(),
            Some(data_root.as_path()),
        )
        .map_err(AgentManagerError::InvalidInput)
    }

    // -- jobs ----------------------------------------------------------------

    fn job_count(&self) -> usize {
        self.inner
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .jobs
            .len()
    }

    fn jobs_snapshot(&self) -> Vec<Arc<AgentJob>> {
        self.inner
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .jobs
            .values()
            .cloned()
            .collect()
    }

    fn find_job(&self, job_id: &str) -> Option<Arc<AgentJob>> {
        self.inner
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .jobs
            .get(job_id)
            .cloned()
    }

    /// Snapshot of an active (queued/running) job for the given subject,
    /// optionally restricted to a resolved subject root.
    pub fn active_job_for_subject(
        &self,
        subject: &str,
        root: Option<&Path>,
    ) -> Option<Value> {
        let target_root = root.map(resolve_path);
        for job in self.jobs_snapshot() {
            if job.subject != subject {
                continue;
            }
            if !matches!(job.status().as_str(), "queued" | "running") {
                continue;
            }
            if let (Some(target), Some(existing)) = (&target_root, &job.subject_root) {
                if resolve_path(existing) != resolve_path(target) {
                    continue;
                }
            }
            return Some(job.snapshot(0));
        }
        None
    }

    /// Request cancellation for every queued/running job.
    pub fn cancel_active_jobs(&self) {
        let now = now_secs();
        for job in self.jobs_snapshot() {
            let _ = job.cancel(now);
        }
    }

    /// Start a new job and spawn its worker.  Returns the initial snapshot.
    pub fn start_job(
        &self,
        payload: &Value,
        retry_of: Option<&str>,
    ) -> Result<Value, AgentManagerError> {
        let config = self.config();
        if !config.enabled {
            return Err(AgentManagerError::InvalidInput(
                "AI 助手未启用，请先在设置中启用".to_string(),
            ));
        }
        if config.base_url.trim().is_empty() || config.model.trim().is_empty() {
            return Err(AgentManagerError::InvalidInput(
                "AI 助手尚未配置模型和服务地址".to_string(),
            ));
        }
        let subject = payload_str(payload, "subject");
        let series_name = payload_str(payload, "series");
        let frame = payload_str(payload, "frame");
        let task = payload_str(payload, "task");
        if !TASKS.contains(&task.as_str()) {
            return Err(AgentManagerError::InvalidInput(format!(
                "unknown agent task: '{}'",
                task
            )));
        }
        let vertebra = if task == "annotate_vertebra" || task == "adjust_annotation" {
            let raw = payload.get("vertebra");
            let level = match raw {
                Some(value) if py_truthy(value) => py_str(value),
                _ => String::new(),
            };
            if !crate::models::VERTEBRAE.contains(&level.as_str()) {
                let message = if task == "adjust_annotation" {
                    "adjust_annotation 需要合法的 vertebra（L1..S1）".to_string()
                } else {
                    "annotate_vertebra requires a valid vertebra".to_string()
                };
                return Err(AgentManagerError::InvalidInput(message));
            }
            Some(level)
        } else {
            None
        };
        let instruction = if task == "adjust_annotation" {
            let raw = match payload.get("instruction") {
                Some(Value::String(text)) => text.clone(),
                Some(Value::Null) | None => String::new(),
                Some(_) => {
                    return Err(AgentManagerError::InvalidInput(
                        "instruction 必须是字符串".to_string(),
                    ))
                }
            };
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                return Err(AgentManagerError::InvalidInput(
                    "adjust_annotation 需要非空的 instruction（请描述如何局部微调该标注）"
                        .to_string(),
                ));
            }
            let count = trimmed.chars().count();
            if count > 500 {
                return Err(AgentManagerError::InvalidInput(format!(
                    "instruction 过长（{count} 字符），最多 500 字符"
                )));
            }
            Some(trimmed)
        } else {
            None
        };
        let data_root = self.data_root();
        let root = mcp_data::resolve_subject(subject.as_str(), Some(data_root.as_path()))
            .map_err(|err| AgentManagerError::InvalidInput(err.to_string()))?;
        let root = resolve_path(&root);
        let entry = series::resolve_series(&root, &series_name)
            .map_err(AgentManagerError::InvalidInput)?;
        let image_path = series::resolve_frame(&entry, &frame)
            .map_err(AgentManagerError::InvalidInput)?;
        let repeat_id = normalize_repeat_id_json(payload.get("repeat"), "repeat")
            .map_err(|err| AgentManagerError::InvalidInput(err.to_string()))?;
        if task == "adjust_annotation" {
            let target = vertebra.as_deref().unwrap_or_default();
            adjust_annotation_seed_candidate(
                &root,
                &image_path,
                repeat_id.as_deref(),
                target,
            )
            .map_err(AgentManagerError::InvalidInput)?;
        }
        let mut target_frames: Vec<String> = Vec::new();
        let mut frame_count: usize = 1;
        let mut max_steps = config.max_steps;
        let mut stored_frame_count = payload.get("frame_count").cloned().unwrap_or(Value::Null);
        if task == "review" {
            max_steps = config.max_steps.min(4);
        }
        if task == "adjust_annotation" {
            max_steps = config.max_steps.min(8);
        }
        if task == "track_frames" {
            if repeat_id.is_some() {
                return Err(AgentManagerError::InvalidInput(
                    "盲标副本内不支持批量跟踪".to_string(),
                ));
            }
            let requested = clamp_int(
                payload.get("frame_count"),
                1,
                MAX_TRACK_FRAMES,
                DEFAULT_TRACK_FRAMES,
            );
            stored_frame_count = json!(requested);
            let index = entry
                .images
                .iter()
                .position(|candidate| candidate == &image_path)
                .ok_or_else(|| {
                    AgentManagerError::InvalidInput(format!(
                        "frame not found in {}",
                        entry.name
                    ))
                })?;
            let start = index + 1;
            let end = (start + requested as usize).min(entry.images.len());
            if start >= entry.images.len() {
                return Err(AgentManagerError::InvalidInput(
                    "当前帧之后没有可跟踪的帧".to_string(),
                ));
            }
            for path in &entry.images[start..end] {
                let name = path
                    .file_name()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_default();
                target_frames.push(name);
            }
            if target_frames.is_empty() {
                return Err(AgentManagerError::InvalidInput(
                    "当前帧之后没有可跟踪的帧".to_string(),
                ));
            }
            frame_count = target_frames.len();
            max_steps = track_steps_per_frame(&config) * frame_count as i64;
        }
        let created_at = now_secs();
        let millis = (created_at * 1000.0) as i64;
        let token = uuid::Uuid::new_v4().simple().to_string();
        let job_id = format!("agent_{millis}_{}", &token[..6]);
        let subject_name = root
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        let frame_name = image_path
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        let request_payload = json!({
            "subject": subject_name,
            "series": entry.name,
            "frame": frame_name,
            "task": task,
            "vertebra": vertebra,
            "instruction": instruction,
            "repeat": repeat_id,
            "frame_count": stored_frame_count,
        });
        let job = Arc::new(
            AgentJob::new(
                job_id.clone(),
                subject_name,
                entry.name.clone(),
                frame_name,
                repeat_id.as_deref(),
                task,
                vertebra.as_deref(),
                created_at,
                max_steps as i32,
            )
            .with_frame_count(frame_count)
            .with_target_frames(target_frames)
            .with_subject_root(Some(root.clone()))
            .with_request_payload(request_payload)
            .with_instruction(instruction)
            .with_retry_of(retry_of.map(str::to_string)),
        );
        let manager = self.clone();
        let job_for_task = job.clone();
        let config_for_task = config.clone();
        let mut state = self
            .inner
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for existing in state.jobs.values() {
            if existing.subject != root_subject_name(&root)
                || !matches!(existing.status().as_str(), "queued" | "running")
            {
                continue;
            }
            if let Some(existing_root) = &existing.subject_root {
                if resolve_path(existing_root) != root {
                    continue;
                }
            }
            return Err(AgentManagerError::Conflict(
                "该对象已有 AI 助手任务正在运行".to_string(),
            ));
        }
        state.jobs.insert(job_id.clone(), job.clone());
        prune_jobs_locked(&mut state);
        let handle = match tokio::runtime::Handle::try_current() {
            Ok(runtime) => runtime.spawn(async move {
                manager.run_job(job_for_task, config_for_task).await;
            }),
            Err(_) => {
                state.jobs.remove(&job_id);
                return Err(AgentManagerError::Internal(
                    "当前没有异步运行时，无法启动任务".to_string(),
                ));
            }
        };
        state.tasks.insert(job_id, handle);
        let snapshot = job.snapshot(0);
        Ok(snapshot)
    }

    /// Retry a terminal job using its stored request payload.
    pub fn retry_job(
        &self,
        job_id: &str,
    ) -> Result<Option<Value>, AgentManagerError> {
        let Some(job) = self.find_job(job_id) else {
            return Ok(None);
        };
        if matches!(job.status().as_str(), "queued" | "running") {
            return Err(AgentManagerError::Conflict(
                "该任务仍在运行，无法重试".to_string(),
            ));
        }
        let payload = match &job.request_payload {
            Value::Object(map) if !map.is_empty() => job.request_payload.clone(),
            _ => {
                let vertebra = job
                    .vertebra
                    .as_ref()
                    .map(|value| Value::String(value.clone()))
                    .unwrap_or(Value::Null);
                let repeat = job
                    .repeat
                    .as_ref()
                    .map(|value| Value::String(value.clone()))
                    .unwrap_or(Value::Null);
                json!({
                    "subject": job.subject,
                    "series": job.series,
                    "frame": job.frame,
                    "task": job.task,
                    "vertebra": vertebra,
                    "instruction": job.instruction,
                    "repeat": repeat,
                    "frame_count": job.frame_count,
                })
            }
        };
        Ok(Some(self.start_job(&payload, Some(job_id))?))
    }

    pub fn list_jobs(&self, subject: Option<&str>, limit: i64) -> Vec<Value> {
        let limit = limit.clamp(1, 50) as usize;
        let subject_filter = subject.filter(|value| !value.is_empty());
        let mut jobs: Vec<Arc<AgentJob>> = self
            .jobs_snapshot()
            .into_iter()
            .filter(|job| {
                subject_filter
                    .map(|subject| job.subject == subject)
                    .unwrap_or(true)
            })
            .collect();
        jobs.sort_by(|left, right| {
            right
                .created_at
                .partial_cmp(&left.created_at)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        jobs.into_iter()
            .take(limit)
            .map(|job| job.snapshot(0))
            .collect()
    }

    pub fn get_job(&self, job_id: &str, after: i64) -> Option<Value> {
        let job = self.find_job(job_id)?;
        Some(job.snapshot(after.max(0) as u64))
    }

    pub fn get_preview(&self, job_id: &str) -> Option<Vec<u8>> {
        self.get_preview_version(job_id, None)
    }

    pub fn get_preview_version(
        &self,
        job_id: &str,
        version: Option<u64>,
    ) -> Option<Vec<u8>> {
        let job = self.find_job(job_id)?;
        job.preview_bytes_version(version)
    }

    pub fn cancel_job(&self, job_id: &str) -> Option<Value> {
        let job = self.find_job(job_id)?;
        let _ = job.cancel(now_secs());
        Some(job.snapshot(0))
    }

    pub fn pause_job(&self, job_id: &str) -> Option<Value> {
        let job = self.find_job(job_id)?;
        let _ = job.pause();
        Some(job.snapshot(0))
    }

    pub fn resume_job(&self, job_id: &str) -> Option<Value> {
        let job = self.find_job(job_id)?;
        let _ = job.resume();
        Some(job.snapshot(0))
    }

    /// Cancel all jobs and await their worker tasks (up to 2 seconds).
    pub async fn shutdown(&self) {
        self.cancel_active_jobs();
        let handles: Vec<JoinHandle<()>> = {
            let mut state = self
                .inner
                .jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.tasks.drain().map(|(_, handle)| handle).collect()
        };
        let wait = async {
            for handle in handles {
                let _ = handle.await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(2), wait).await;
    }

    // -- runner --------------------------------------------------------------

    fn capture_write_history(
        toolbox: &mut AgentToolbox,
    ) -> Result<(), String> {
        let path = toolbox.write_target_path()?;
        if toolbox.history_before.contains_key(&path) {
            return Ok(());
        }
        let before = match std::fs::read(&path) {
            Ok(data) => Some(data),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.to_string()),
        };
        toolbox.history_before.insert(path, before);
        Ok(())
    }

    async fn wait_while_paused(&self, job: &AgentJob) {
        let mut announced = false;
        let cancel_token = job.cancel_token();
        while job.is_paused() && !job.cancel_requested() {
            if !announced {
                job.add_event_with("status", "已暂停", "", "等待继续或取消", "done");
                announced = true;
            }
            // The "已暂停" event is emitted before clearing pause_pending so
            // clients that observe the settled state always see the event.
            job.mark_pause_settled();
            tokio::select! {
                _ = cancel_token.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_millis(40)) => {}
            }
        }
        if announced && !job.cancel_requested() {
            job.add_event_with("status", "继续运行", "", "", "done");
        }
    }

    async fn run_conversation(
        &self,
        provider: &dyn AgentProvider,
        job: &Arc<AgentJob>,
        config: &AgentConfig,
        toolbox: &mut AgentToolbox,
        messages: &mut Vec<Value>,
        max_steps: i32,
        frame_label: &str,
        max_tokens: i64,
    ) -> Result<ConversationOutcome, ProviderError> {
        let tools = toolbox.tool_schemas();
        let mut final_message = String::new();
        let mut exhausted = false;
        let mut failed_signatures: HashMap<String, i32> = HashMap::new();
        let mut nudges = 0usize;
        let mut last_assistant_note = String::new();
        let steps = max_steps.max(2);
        let mut loop_exhausted = true;
        let mut no_write_rounds = 0usize;
        let max_no_write_rounds = if job.task == "annotate_vertebra"
            || job.task == "adjust_annotation"
        {
            MAX_NO_WRITE_ROUNDS_ANNOTATE
        } else {
            MAX_NO_WRITE_ROUNDS_GENERAL
        };
        for step in 1..=steps {
            self.wait_while_paused(job).await;
            if job.cancel_requested() {
                return Ok(ConversationOutcome {
                    final_message,
                    status: "cancelled",
                    exhausted,
                    stop_reason: None,
                });
            }
            if job.total_tokens_used() >= max_tokens {
                job.add_warning(&format!(
                    "已达到单任务 token 预算上限（{max_tokens} tokens），任务提前结束，仅保留已完成写入"
                ));
                let remaining = toolbox.pending_remaining();
                if !remaining.is_empty() {
                    record_incomplete_levels(job, frame_label, &remaining);
                }
                return Ok(ConversationOutcome {
                    final_message: BUDGET_STOP_MESSAGE.to_string(),
                    status: "partial",
                    exhausted: true,
                    stop_reason: Some(StopReason::Budget),
                });
            }
            job.increment_step();
            prune_render_images(messages, MAX_CONTEXT_RENDER_MESSAGES);
            let model_started = std::time::Instant::now();
            let outcome = provider
                .chat(
                    messages.clone(),
                    tools.clone(),
                    config.timeout_s as f64,
                    job.cancel_token(),
                )
                .await;
            let model_ms = elapsed_ms(model_started);
            let (mut assistant, usage) = match outcome {
                Ok(value) => value,
                Err(error) => {
                    if job.cancel_requested() {
                        return Err(ProviderError::new("已取消"));
                    }
                    record_model_round(
                        job,
                        model_round_entry(
                            model_ms,
                            &Value::Null,
                            Value::String("error".to_string()),
                            0,
                            "",
                            0,
                            0,
                        ),
                    );
                    return Err(error);
                }
            };
            job.add_usage(&usage);
            let (finish_reason, reasoning_chars) = extract_assistant_meta(&mut assistant);
            let content_text = match assistant.get("content") {
                Some(content) if py_truthy(content) => py_str(content),
                _ => String::new(),
            };
            let assistant_chars = content_text.chars().count();
            let assistant_preview: String =
                content_text.chars().take(200).collect();
            let tool_calls: Vec<Value> = assistant
                .get("tool_calls")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            record_model_round(
                job,
                model_round_entry(
                    model_ms,
                    &usage,
                    finish_reason,
                    assistant_chars,
                    &assistant_preview,
                    reasoning_chars,
                    tool_calls.len(),
                ),
            );
            if job.cancel_requested() {
                return Ok(ConversationOutcome {
                    final_message,
                    status: "cancelled",
                    exhausted,
                    stop_reason: None,
                });
            }
            self.wait_while_paused(job).await;
            if job.cancel_requested() {
                return Ok(ConversationOutcome {
                    final_message,
                    status: "cancelled",
                    exhausted,
                    stop_reason: None,
                });
            }
            messages.push(assistant.clone());
            if tool_calls.is_empty() {
                if !content_text.trim().is_empty() {
                    last_assistant_note =
                        content_text.trim().chars().take(240).collect();
                }
                let remaining = toolbox.pending_remaining();
                if job.task == "annotate_frame"
                    && !remaining.is_empty()
                    && step < steps
                    && nudges < MAX_INCOMPLETE_NUDGES
                {
                    nudges += 1;
                    job.add_event_with(
                        "status",
                        "继续处理未完成节段",
                        "",
                        &remaining.join("、"),
                        "done",
                    );
                    messages.push(json!({
                        "role": "user",
                        "content": format!(
                            "尚未处理以下必需节段：{}。请继续完成这些节段的草稿保存或 mark_missing（不要重复已写入的节段）；若确实无法判断可标记缺失。全部完成后无需额外总结，运行时自动生成摘要。",
                            remaining.join("、")
                        ),
                    }));
                    continue;
                }
                if !remaining.is_empty() {
                    record_incomplete_levels(job, frame_label, &remaining);
                }
                final_message = match assistant.get("content") {
                    Some(value) if py_truthy(value) => {
                        py_str(value).trim().to_string()
                    }
                    _ => String::new(),
                };
                if !remaining.is_empty() && final_message.is_empty() {
                    final_message = format!("未处理节段：{}", remaining.join("、"));
                }
                loop_exhausted = false;
                break;
            }
            let writes_before_round =
                toolbox.drafts.len() + toolbox.missing.len();
            for call in &tool_calls {
                self.wait_while_paused(job).await;
                if job.cancel_requested() {
                    return Ok(ConversationOutcome {
                        final_message,
                        status: "cancelled",
                        exhausted,
                        stop_reason: None,
                    });
                }
                let call_map = call.as_object();
                let function = call_map
                    .and_then(|map| map.get("function"))
                    .and_then(Value::as_object);
                let name = match function.and_then(|map| map.get("name")) {
                    Some(value) if py_truthy(value) => py_str(value),
                    _ => String::new(),
                };
                let raw_args = function
                    .and_then(|map| map.get("arguments"))
                    .cloned()
                    .unwrap_or_else(|| Value::String("{}".to_string()));
                let parsed_args: Option<Value> = match &raw_args {
                    Value::String(text) => serde_json::from_str::<Value>(text).ok(),
                    other => Some(other.clone()),
                };
                let title = tool_title(&name)
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        if name.is_empty() {
                            "工具调用".to_string()
                        } else {
                            name.clone()
                        }
                    });
                let event = job.add_event_with("tool", &title, &name, "", "running");
                let event_seq = event.seq;
                let args = match parsed_args {
                    Some(Value::Object(map)) => Value::Object(map),
                    _ => {
                        let message = "invalid tool arguments JSON";
                        let error_preview = None;
                        let action_data = build_action_data(
                            &name,
                            &json!({}),
                            None,
                            Some(message),
                            &toolbox.frame_name,
                            &toolbox.series_name,
                            error_preview,
                            step,
                        );
                        let action_data = attach_action_timing(
                            action_data,
                            Some(model_ms),
                            Some(0),
                        );
                        job.update_event_with_data(
                            event_seq,
                            Some("error"),
                            Some(message),
                            Some(action_data),
                        );
                        let raw_text = match &raw_args {
                            Value::String(text) => text.clone(),
                            other => other.to_string(),
                        };
                        let _ = &raw_text;
                        let signature = format!("{name}:invalid-json");
                        let counter = failed_signatures.entry(signature).or_insert(0);
                        *counter += 1;
                        if *counter >= 3 {
                            let prefix = if frame_label.is_empty() {
                                String::new()
                            } else {
                                format!("{frame_label}：")
                            };
                            job.add_warning(&format!(
                                "{prefix}模型重复调用无效工具参数 {name}，已停止该任务"
                            ));
                            return Ok(ConversationOutcome {
                                final_message: format!("工具调用失败：{message}"),
                                status: "completed",
                                exhausted,
                                stop_reason: None,
                            });
                        }
                        let content = serde_json::to_string(&json!({"error": message}))
                            .unwrap_or_else(|_| "{\"error\":\"invalid tool arguments JSON\"}".to_string());
                        messages.push(json!({
                            "role": "tool",
                            "tool_call_id": call_id(call),
                            "name": name,
                            "content": content,
                        }));
                        continue;
                    }
                };
                let mut detail = tool_event_detail(&name, &args);
                if !frame_label.is_empty() {
                    detail = if detail.is_empty() {
                        frame_label.to_string()
                    } else {
                        format!("{frame_label} · {detail}")
                    };
                }
                if !detail.is_empty() {
                    job.update_event(event_seq, None, Some(&detail));
                }
                let tool_started = std::time::Instant::now();
                let execution = if is_write_tool(&name) {
                    let lock = self.mutation_lock();
                    let guard = lock
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let result = Self::capture_write_history(toolbox)
                        .and_then(|_| toolbox.execute(&name, &args));
                    drop(guard);
                    result
                } else {
                    toolbox.execute(&name, &args)
                };
                let tool_ms = elapsed_ms(tool_started);
                match execution {
                    Ok((result, images)) => {
                        let preview_version = if let Some(preview) = toolbox.take_latest_preview() {
                            job.set_preview(Some(preview));
                            Some(job.preview_version())
                        } else {
                            None
                        };
                        let action_data = build_action_data(
                            &name,
                            &args,
                            Some(&result),
                            None,
                            &toolbox.frame_name,
                            &toolbox.series_name,
                            preview_version,
                            step,
                        );
                        let action_data = attach_action_timing(
                            action_data,
                            Some(model_ms),
                            Some(tool_ms),
                        );
                        job.update_event_with_data(
                            event_seq,
                            Some("done"),
                            None,
                            Some(action_data),
                        );
                        let text_result = serialize_tool_result(&result);
                        messages.push(json!({
                            "role": "tool",
                            "tool_call_id": call_id(call),
                            "name": name,
                            "content": text_result,
                        }));
                        if !images.is_empty() {
                            let mut parts = vec![json!({
                                "type": "text",
                                "text": format!(
                                    "Rendered image from {name}. Inspect visible evidence before acting."
                                ),
                            })];
                            for image_bytes in images.iter().take(2) {
                                let (payload, mime) = encode_agent_image(image_bytes);
                                let encoded = base64::engine::general_purpose::STANDARD
                                    .encode(&payload);
                                parts.push(json!({
                                    "type": "image_url",
                                    "image_url": {
                                        "url": format!("data:{mime};base64,{encoded}"),
                                        "detail": "low",
                                    },
                                }));
                            }
                            messages.push(json!({"role": "user", "content": parts}));
                            prune_render_images(messages, MAX_CONTEXT_RENDER_MESSAGES);
                        }
                    }
                    Err(error_message) => {
                        let message = safe_error(&error_message, &[config.api_key.as_str()]);
                        let action_data = build_action_data(
                            &name,
                            &args,
                            None,
                            Some(&message),
                            &toolbox.frame_name,
                            &toolbox.series_name,
                            None,
                            step,
                        );
                        let action_data = attach_action_timing(
                            action_data,
                            Some(model_ms),
                            Some(tool_ms),
                        );
                        job.update_event_with_data(
                            event_seq,
                            Some("error"),
                            Some(&message),
                            Some(action_data),
                        );
                        let lowered = message.to_lowercase();
                        if lowered.contains("confirmed") || message.contains("已确认") {
                            job.add_warning(&format!("已确认记录未覆盖：{message}"));
                        } else if lowered.contains("manual draft")
                            || message.contains("人工草稿")
                        {
                            job.add_warning(&format!("人工草稿未覆盖：{message}"));
                        }
                        let signature = format!(
                            "{}:{}",
                            name,
                            canonical_json(&args)
                        );
                        let counter = failed_signatures.entry(signature).or_insert(0);
                        *counter += 1;
                        if *counter >= 3 {
                            let prefix = if frame_label.is_empty() {
                                String::new()
                            } else {
                                format!("{frame_label}：")
                            };
                            job.add_warning(&format!(
                                "{prefix}模型重复调用无效工具 {name}，已停止该任务"
                            ));
                            return Ok(ConversationOutcome {
                                final_message: format!("工具调用失败：{message}"),
                                status: "completed",
                                exhausted,
                                stop_reason: None,
                            });
                        }
                        let content = serde_json::to_string(&json!({"error": message}))
                            .unwrap_or_else(|_| "{\"error\":\"tool failed\"}".to_string());
                        messages.push(json!({
                            "role": "tool",
                            "tool_call_id": call_id(call),
                            "name": name,
                            "content": content,
                        }));
                    }
                }
            }
            if toolbox.write_complete() {
                let summary = toolbox.completion_summary();
                if !last_assistant_note.is_empty() {
                    job.update_result(|result| {
                        result.insert(
                            "model_note".to_string(),
                            Value::String(last_assistant_note.clone()),
                        );
                    });
                    return Ok(ConversationOutcome {
                        final_message: format!(
                            "{summary}；{}",
                            last_assistant_note
                        ),
                        status: "completed",
                        exhausted,
                        stop_reason: None,
                    });
                }
                return Ok(ConversationOutcome {
                    final_message: summary,
                    status: "completed",
                    exhausted,
                    stop_reason: None,
                });
            }
            let writes_after_round =
                toolbox.drafts.len() + toolbox.missing.len();
            if writes_after_round > writes_before_round {
                no_write_rounds = 0;
            } else {
                no_write_rounds += 1;
                if no_write_rounds > max_no_write_rounds {
                    let prefix = if frame_label.is_empty() {
                        String::new()
                    } else {
                        format!("{frame_label}：")
                    };
                    job.add_warning(&format!(
                        "{prefix}连续 {no_write_rounds} 轮模型调用未产生任何写入，已停止该任务"
                    ));
                    let remaining = toolbox.pending_remaining();
                    if !remaining.is_empty() {
                        record_incomplete_levels(job, frame_label, &remaining);
                    }
                    return Ok(ConversationOutcome {
                        final_message: STALL_STOP_MESSAGE.to_string(),
                        status: "partial",
                        exhausted: true,
                        stop_reason: Some(StopReason::Stalled),
                    });
                }
            }
        }
        if loop_exhausted {
            exhausted = true;
            job.set_step_limit_reached(true);
            if final_message.is_empty() {
                final_message = "已达到最大步骤上限".to_string();
            }
            let prefix = if frame_label.is_empty() {
                String::new()
            } else {
                format!("{frame_label}：")
            };
            job.add_warning(&format!(
                "{prefix}已达到最大步骤上限，结果可能不完整"
            ));
            let remaining = toolbox.pending_remaining();
            if !remaining.is_empty() {
                record_incomplete_levels(job, frame_label, &remaining);
            }
        }
        Ok(ConversationOutcome {
            final_message,
            status: "completed",
            exhausted,
            stop_reason: None,
        })
    }

    async fn run_job(self, job: Arc<AgentJob>, config: AgentConfig) {
        let tempdir = match tempfile::Builder::new()
            .prefix("lumbarlabel_agent_")
            .tempdir()
        {
            Ok(dir) => dir,
            Err(error) => {
                let message = safe_error(
                    &format!("无法创建临时目录：{error}"),
                    &[config.api_key.as_str()],
                );
                job.finish("failed", Some(&message), now_secs());
                return;
            }
        };
        let workdir_path = tempdir.path().to_path_buf();
        let mut toolboxes: Vec<AgentToolbox> = Vec::new();
        let mut frame_summaries: Vec<Value> = Vec::new();
        let mut track_stop_message: Option<String> = None;
        let mut status = "completed".to_string();
        let mut error: Option<String> = None;
        if !job.mark_running(now_secs()) {
            return;
        }
        let outcome: Result<(), RunFailure> = async {
            let factory = self.provider_factory();
            let provider = factory(&config, job.cancel_token());
            let data_root = self.data_root();
            let max_tokens = self.max_tokens_budget();
            if job.task == "track_frames" {
                let frames = job.target_frames.clone();
                let frames_len = frames.len();
                let bound_root = job
                    .subject_root
                    .as_ref()
                    .map(|path| resolve_path(path))
                    .unwrap_or_else(|| data_root.clone());
                let root_name = bound_root
                    .file_name()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let parent = bound_root.parent().map(|path| path.to_path_buf());
                let per_frame_steps = track_steps_per_frame(&config);
                for frame_name in frames {
                    self.wait_while_paused(&job).await;
                    if job.cancel_requested() {
                        status = "cancelled".to_string();
                        error = Some("已取消".to_string());
                        break;
                    }
                    let (pending, _skip_reason) = pending_levels_for_frame(
                        &root_name,
                        &job.series,
                        &frame_name,
                        parent.as_deref(),
                    )
                    .map_err(RunFailure::Other)?;
                    if pending.is_empty() {
                        job.add_event_with(
                            "status",
                            &format!("跳过 {frame_name}"),
                            "",
                            "无待标注模板/已记录",
                            "done",
                        );
                        frame_summaries.push(json!({
                            "frame": frame_name,
                            "pending": [],
                            "drafts": 0,
                            "missing": 0,
                            "skipped": true,
                        }));
                        let summaries = frame_summaries.clone();
                        job.update_result(|result| {
                            result.insert(
                                "frames".to_string(),
                                Value::Array(summaries),
                            );
                        });
                        continue;
                    }
                    let pending_set: HashSet<String> =
                        pending.iter().cloned().collect();
                    let toolbox = AgentToolbox::new(
                        data_root.as_path(),
                        job.clone(),
                        config.clone(),
                        workdir_path.clone(),
                        Some(&frame_name),
                        Some(pending_set),
                    )
                    .map_err(RunFailure::Other)?;
                    toolboxes.push(toolbox);
                    let index = toolboxes.len() - 1;
                    let mut messages = vec![
                        json!({"role": "system", "content": SYSTEM_PROMPT}),
                        json!({
                            "role": "user",
                            "content": task_prompt(
                                &job,
                                Some(&frame_name),
                                Some(&pending),
                            ),
                        }),
                    ];
                    let conversation = {
                        let toolbox = &mut toolboxes[index];
                        self.run_conversation(
                            provider.as_ref(),
                            &job,
                            &config,
                            toolbox,
                            &mut messages,
                            per_frame_steps as i32,
                            &frame_name,
                            max_tokens,
                        )
                        .await
                    };
                    let conversation = conversation.map_err(RunFailure::Provider)?;
                    if conversation.stop_reason.is_some() {
                        track_stop_message = Some(conversation.final_message.clone());
                    }
                    let drafts_count = toolboxes[index].drafts.len();
                    let missing_count = toolboxes[index].missing.len();
                    let remaining = toolboxes[index].pending_remaining();
                    if !remaining.is_empty() {
                        record_incomplete_levels(&job, &frame_name, &remaining);
                    }
                    frame_summaries.push(json!({
                        "frame": frame_name,
                        "pending": pending,
                        "drafts": drafts_count,
                        "missing": missing_count,
                        "unhandled": remaining,
                        "skipped": false,
                    }));
                    let summaries = frame_summaries.clone();
                    job.update_result(|result| {
                        result.insert(
                            "frames".to_string(),
                            Value::Array(summaries),
                        );
                    });
                    if conversation.status == "cancelled" {
                        status = "cancelled".to_string();
                        error = Some("已取消".to_string());
                        break;
                    }
                    if conversation.status == "partial" {
                        status = "partial".to_string();
                    }
                    if conversation.exhausted {
                        break;
                    }
                }
                if status == "completed" || status == "partial" {
                    let total_drafts: usize =
                        toolboxes.iter().map(|tb| tb.drafts.len()).sum();
                    let total_missing: usize =
                        toolboxes.iter().map(|tb| tb.missing.len()).sum();
                    let processed = frame_summaries.len();
                    let incomplete_levels: Vec<String> = toolboxes
                        .iter()
                        .flat_map(|toolbox| toolbox.pending_remaining())
                        .collect();
                    let mut message = format!(
                        "已处理 {processed}/{frames_len} 帧：草稿 {total_drafts}"
                    );
                    if total_missing > 0 {
                        message.push_str(&format!(" · 缺失 {total_missing}"));
                    }
                    if !incomplete_levels.is_empty() {
                        message.push_str(&format!(
                            " · 未处理 {} 节段",
                            incomplete_levels.len()
                        ));
                    }
                    let drafts: Vec<Value> = toolboxes
                        .iter()
                        .flat_map(|tb| tb.drafts.iter().cloned())
                        .collect();
                    let missing: Vec<Value> = toolboxes
                        .iter()
                        .flat_map(|tb| tb.missing.iter().cloned())
                        .collect();
                    job.set_drafts(drafts);
                    job.set_missing(missing);
                    if let Some(stop_message) = track_stop_message.as_deref() {
                        job.set_message(stop_message);
                    } else {
                        job.set_message(&message);
                    }
                }
            } else {
                let toolbox = AgentToolbox::new(
                    data_root.as_path(),
                    job.clone(),
                    config.clone(),
                    workdir_path.clone(),
                    None,
                    None,
                )
                .map_err(RunFailure::Other)?;
                toolboxes.push(toolbox);
                let index = toolboxes.len() - 1;
                if job.task == "annotate_frame"
                    && toolboxes[index].required_levels().is_empty()
                {
                    // Every templated level is already recorded (or the repeat
                    // scope has its own complete record): nothing for the model
                    // to annotate, so complete without an unnecessary request.
                    job.add_event_with(
                        "status",
                        "跳过当前帧",
                        "",
                        "当前帧所有可用节段均已记录",
                        "done",
                    );
                    job.set_drafts(Vec::new());
                    job.set_missing(Vec::new());
                    job.set_message("当前帧无待处理节段");
                } else {
                    let required_levels = toolboxes[index].required_levels().to_vec();
                    let pending_arg = if job.task == "annotate_frame"
                        && !required_levels.is_empty()
                    {
                        Some(required_levels.as_slice())
                    } else {
                        None
                    };
                    let mut messages = vec![
                        json!({"role": "system", "content": SYSTEM_PROMPT}),
                        json!({
                            "role": "user",
                            "content": task_prompt(&job, None, pending_arg),
                        }),
                    ];
                    let conversation = {
                        let toolbox = &mut toolboxes[index];
                        self.run_conversation(
                            provider.as_ref(),
                            &job,
                            &config,
                            toolbox,
                            &mut messages,
                            job.max_steps,
                            "",
                            max_tokens,
                        )
                        .await
                    };
                    let conversation = conversation.map_err(RunFailure::Provider)?;
                    let stop_reason = conversation.stop_reason;
                    let mut final_message = conversation.final_message;
                    if conversation.status == "cancelled" {
                        status = "cancelled".to_string();
                        error = Some("已取消".to_string());
                    } else if conversation.status == "partial" {
                        status = "partial".to_string();
                    } else if final_message.is_empty() {
                        final_message =
                            if !toolboxes[index].drafts.is_empty()
                                || !toolboxes[index].missing.is_empty()
                            {
                                "已生成草稿".to_string()
                            } else {
                                "未执行任何写入".to_string()
                            };
                    }
                    if job.task != "review"
                        && conversation.status != "cancelled"
                        && stop_reason.is_none()
                        && toolboxes[index].drafts.is_empty()
                        && toolboxes[index].missing.is_empty()
                    {
                        let remaining = toolboxes[index].pending_remaining();
                        if !remaining.is_empty() {
                            let model_text = final_message.trim().to_string();
                            let claims_success = model_text.contains("已保存")
                                || model_text.contains("已完成")
                                || model_text.contains("已标记");
                            if !model_text.is_empty()
                                && !claims_success
                                && !model_text.contains("未执行任何写入")
                            {
                                job.update_result(|result| {
                                    result.insert(
                                        "model_note".to_string(),
                                        Value::String(model_text.clone()),
                                    );
                                });
                            }
                            final_message = format!(
                                "未执行任何写入；未处理节段：{}",
                                remaining.join("、")
                            );
                        }
                    }
                    job.set_drafts(toolboxes[index].drafts.clone());
                    job.set_missing(toolboxes[index].missing.clone());
                    job.set_message(&final_message);
                }
            }
            Ok(())
        }
        .await;
        if let Err(failure) = outcome {
            if job.cancel_requested() {
                status = "cancelled".to_string();
                error = Some("已取消".to_string());
            } else {
                status = "failed".to_string();
                let secret = config.api_key.as_str();
                error = Some(match failure {
                    RunFailure::Provider(exc) => safe_error(&exc, &[secret]),
                    RunFailure::Other(message) => safe_error(&message, &[secret]),
                });
            }
        }

        // Finally semantics: merge partial toolboxes into the result and
        // record one grouped undo entry for all writes in this job.
        let mut history_before: std::collections::BTreeMap<PathBuf, Option<Vec<u8>>> =
            std::collections::BTreeMap::new();
        let mut drafts_all: Vec<Value> = Vec::new();
        let mut missing_all: Vec<Value> = Vec::new();
        let mut wrote_any = false;
        let mut root_ref: Option<PathBuf> = None;
        for toolbox in &toolboxes {
            root_ref = Some(toolbox.root.clone());
            for (path, data) in &toolbox.history_before {
                history_before
                    .entry(path.clone())
                    .or_insert_with(|| data.clone());
            }
            drafts_all.extend(toolbox.drafts.iter().cloned());
            missing_all.extend(toolbox.missing.iter().cloned());
            wrote_any = wrote_any || toolbox.wrote;
        }
        let drafts_written = drafts_all.len();
        let missing_written = missing_all.len();
        if !toolboxes.is_empty() {
            job.set_drafts(drafts_all);
            job.set_missing(missing_all);
            if job.task != "track_frames" && job.task != "review" {
                if let Some(toolbox) = toolboxes.first() {
                    let remaining = toolbox.pending_remaining();
                    if !remaining.is_empty() {
                        record_incomplete_levels(&job, "", &remaining);
                    }
                }
            }
            if job.task == "track_frames" {
                let summaries = frame_summaries.clone();
                job.update_result(|result| {
                    result.insert(
                        "frames".to_string(),
                        Value::Array(summaries),
                    );
                });
            }
        }
        if (status == "failed" || status == "cancelled")
            && (drafts_written > 0 || missing_written > 0)
        {
            let partial_message = format!(
                "已写入草稿 {}、缺失记录 {}；后续模型请求{}",
                drafts_written,
                missing_written,
                if status == "cancelled" { "已取消" } else { "失败" }
            );
            job.set_message(&partial_message);
            job.add_warning("模型请求未正常完成，但已写入的草稿/缺失记录已保留，可在复核队列中查看");
        }
        if wrote_any && !history_before.is_empty() {
            if let Some(root) = root_ref {
                let label = if job.task == "track_frames" {
                    "Agent：批量跟踪草稿".to_string()
                } else if job.task == "annotate_vertebra" {
                    match job.vertebra.as_deref().filter(|value| !value.is_empty()) {
                        Some(vertebra) => format!("Agent：{vertebra} 草稿"),
                        None => "Agent：草稿".to_string(),
                    }
                } else if job.task == "adjust_annotation" {
                    match job.vertebra.as_deref().filter(|value| !value.is_empty()) {
                        Some(vertebra) => format!("Agent：调整 {vertebra} 草稿"),
                        None => "Agent：调整草稿".to_string(),
                    }
                } else {
                    "Agent：草稿".to_string()
                };
                let snapshots: HistorySnapshot = history_before
                    .iter()
                    .map(|(path, data)| (path.clone(), data.clone()))
                    .collect();
                if let Some(callback) = self.history_callback() {
                    let lock = self.mutation_lock();
                    let guard = lock
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let result = std::panic::catch_unwind(
                        std::panic::AssertUnwindSafe(|| {
                            callback(&root, &label, &snapshots)
                        }),
                    );
                    drop(guard);
                    match result {
                        Ok(()) => job.set_history(true, Some(&label)),
                        Err(payload) => {
                            let message = panic_payload_message(payload);
                            job.add_warning(&format!(
                                "无法记录撤销历史：{}",
                                safe_error(
                                    &message,
                                    &[config.api_key.as_str()]
                                )
                            ));
                            job.set_history(false, None);
                        }
                    }
                } else {
                    job.set_history(false, None);
                }
            } else {
                job.set_history(false, None);
            }
        }
        job.finish(status.as_str(), error.as_deref(), now_secs());
        drop(tempdir);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopReason {
    Budget,
    Stalled,
}

struct ConversationOutcome {
    final_message: String,
    status: &'static str,
    exhausted: bool,
    stop_reason: Option<StopReason>,
}

enum RunFailure {
    Provider(ProviderError),
    Other(String),
}

fn call_id(call: &Value) -> String {
    match call.get("id") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => py_str(other),
    }
}

fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    format!(
                        "{}: {}",
                        serde_json::to_string(key).unwrap_or_default(),
                        canonical_json(&map[key])
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Value::Array(items) => {
            let parts: Vec<String> =
                items.iter().map(canonical_json).collect();
            format!("[{}]", parts.join(", "))
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn payload_str(payload: &Value, key: &str) -> String {
    match payload.get(key) {
        Some(value) if py_truthy(value) => py_str(value),
        _ => String::new(),
    }
}

fn root_subject_name(root: &Path) -> String {
    root.file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn panic_payload_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "history callback panicked".to_string()
    }
}

fn prune_jobs_locked(state: &mut JobsState) {
    if state.jobs.len() as i64 <= MAX_JOBS {
        return;
    }
    let mut finished: Vec<(f64, String)> = state
        .jobs
        .values()
        .filter(|job| {
            !matches!(job.status().as_str(), "queued" | "running")
        })
        .map(|job| {
            let order = job.finished_at().unwrap_or(job.created_at);
            (order, job.id.clone())
        })
        .collect();
    finished.sort_by(|left, right| {
        left.0
            .partial_cmp(&right.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    while (state.jobs.len() as i64) > MAX_JOBS {
        let Some((_, victim)) = finished.first().cloned() else {
            break;
        };
        finished.remove(0);
        state.jobs.remove(&victim);
        state.tasks.remove(&victim);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::config::{save_config_from, EnvMap};
    use crate::models::{Measurement, MissingRecord, Template, Transform, VERTEBRAE};
    use crate::paths::resolve_path;
    use crate::session::Session;
    use crate::store::SubjectStore;
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tempfile::tempdir;
    use tokio::sync::Semaphore;

    #[derive(Clone)]
    enum Turn {
        Message(Value, Value),
        Error(String),
    }

    fn tool_call(id: &str, name: &str, args: Value) -> Turn {
        Turn::Message(
            json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": id,
                    "type": "function",
                    "function": {"name": name, "arguments": args.to_string()},
                }],
            }),
            json!({"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}),
        )
    }

    fn final_turn(text: &str) -> Turn {
        Turn::Message(
            json!({"role": "assistant", "content": text}),
            json!({"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}),
        )
    }

    struct ScriptedProvider {
        turns: Mutex<std::collections::VecDeque<Turn>>,
        pub calls: Mutex<Vec<Vec<Value>>>,
        pub tool_names: Mutex<Vec<Vec<String>>>,
        entered: Option<Arc<Semaphore>>,
        release: Option<Arc<Semaphore>>,
        block_call: Option<usize>,
        call_count: AtomicUsize,
    }

    impl ScriptedProvider {
        fn new(turns: Vec<Turn>) -> Arc<Self> {
            Arc::new(Self {
                turns: Mutex::new(turns.into()),
                calls: Mutex::new(Vec::new()),
                tool_names: Mutex::new(Vec::new()),
                entered: None,
                release: None,
                block_call: None,
                call_count: AtomicUsize::new(0),
            })
        }

        fn gated(
            turns: Vec<Turn>,
            block_call: usize,
            entered: Arc<Semaphore>,
            release: Arc<Semaphore>,
        ) -> Arc<Self> {
            Arc::new(Self {
                turns: Mutex::new(turns.into()),
                calls: Mutex::new(Vec::new()),
                tool_names: Mutex::new(Vec::new()),
                entered: Some(entered),
                release: Some(release),
                block_call: Some(block_call),
                call_count: AtomicUsize::new(0),
            })
        }
    }

    impl AgentProvider for ScriptedProvider {
        fn chat<'a>(
            &'a self,
            messages: Vec<Value>,
            tools: Vec<Value>,
            _timeout: f64,
            cancel: CancellationToken,
        ) -> super::super::provider::ChatFuture<'a> {
            Box::pin(async move {
                let call_index =
                    self.call_count.fetch_add(1, Ordering::SeqCst) + 1;
                if self.block_call == Some(call_index) {
                    if let Some(entered) = &self.entered {
                        entered.add_permits(1);
                    }
                    if let Some(release) = &self.release {
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => {
                                return Err(ProviderError::new("已取消"));
                            }
                            _ = release.acquire() => {}
                        }
                    }
                }
                self.calls.lock().unwrap().push(messages);
                let names: Vec<String> = tools
                    .iter()
                    .filter_map(|tool| {
                        tool.get("function")
                            .and_then(|f| f.get("name"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .collect();
                self.tool_names.lock().unwrap().push(names);
                let turn = self
                    .turns
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| final_turn("已完成"));
                match turn {
                    Turn::Message(message, usage) => Ok((message, usage)),
                    Turn::Error(message) => Err(ProviderError::new(message)),
                }
            })
        }
    }

    struct Env {
        _temp: tempfile::TempDir,
        subject_root: PathBuf,
        image_path: PathBuf,
        config_path: PathBuf,
        manager: AgentManager,
        history_calls: Arc<Mutex<Vec<(PathBuf, String, HistorySnapshot)>>>,
    }

    fn make_image(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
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

    fn make_job(turns: Vec<Turn>) -> Arc<ScriptedProvider> {
        ScriptedProvider::new(turns)
    }

    fn fixture_with_provider(
        provider_factory: ProviderFactory,
    ) -> Env {
        fixture_with_env_and_provider(provider_factory, EnvMap::new())
    }

    fn fixture_with_env_and_provider(
        provider_factory: ProviderFactory,
        env_map: EnvMap,
    ) -> Env {
        let temp = tempdir().unwrap();
        let data_root = temp.path().join("data");
        let subject_root = data_root.join("0001");
        let series_dir = subject_root.join("高剂量X线");
        for name in ["R01.jpg", "R02.jpg", "R03.jpg", "R04.jpg"] {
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
        let config_path = temp.path().join("config").join("agent.json");
        let history_calls = Arc::new(Mutex::new(Vec::new()));
        let history_clone = history_calls.clone();
        let callback: HistoryCallback = Arc::new(move |root, label, before| {
            history_clone.lock().unwrap().push((
                root.to_path_buf(),
                label.to_string(),
                before.to_vec(),
            ));
        });
        let manager = AgentManager::new(&data_root)
            .with_config_path(&config_path)
            .with_env(env_map)
            .with_history_callback(callback)
            .with_provider_factory(provider_factory);
        let saved = save_config_from(
            &json!({
                "enabled": true,
                "base_url": "http://127.0.0.1:9/v1",
                "model": "fake-vision",
                "api_key": "test-secret-key",
                "max_steps": 6,
                "timeout_s": 90,
            }),
            &config_path,
            &EnvMap::new(),
        )
        .unwrap();
        assert!(saved.enabled);
        Env {
            _temp: temp,
            subject_root,
            image_path,
            config_path,
            manager,
            history_calls,
        }
    }

    fn factory_for(provider: Arc<ScriptedProvider>) -> ProviderFactory {
        Arc::new(move |_config: &AgentConfig, _cancel: CancellationToken| {
            provider.clone() as Arc<dyn AgentProvider>
        })
    }

    fn fixture(provider: Arc<ScriptedProvider>) -> Env {
        fixture_with_provider(factory_for(provider))
    }

    fn fixture_with_env(
        provider: Arc<ScriptedProvider>,
        env_map: EnvMap,
    ) -> Env {
        fixture_with_env_and_provider(factory_for(provider), env_map)
    }

    async fn wait_job(manager: &AgentManager, job_id: &str) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            let job = manager.get_job(job_id, 0).unwrap();
            let status = job["status"].as_str().unwrap_or("");
            if status != "queued" && status != "running" {
                return job;
            }
            if tokio::time::Instant::now() >= deadline {
                panic!("job did not finish: {job}");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn start(manager: &AgentManager, payload: Value) -> Value {
        manager.start_job(&payload, None).unwrap()
    }

    fn review_payload() -> Value {
        json!({
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R01.jpg",
            "task": "review",
        })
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
    fn manager_is_send_sync_and_default_config_is_safe() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<AgentManager>();
        let temp = tempdir().unwrap();
        let manager = AgentManager::new(temp.path().join("data"))
            .with_config_path(temp.path().join("agent.json"))
            .with_env(EnvMap::new());
        let public = manager.public_config();
        assert_eq!(public["enabled"], false);
        assert_eq!(public["configured"], false);
        assert!(public.get("api_key").is_none());
        assert!(manager.config().api_key.is_empty());
        let err = manager.start_job(&review_payload(), None).unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("AI 助手未启用"));
    }

    #[tokio::test]
    async fn config_update_test_connection_and_capabilities_interface() {
        let provider = make_job(vec![final_turn("ok")]);
        let env = fixture_with_provider(factory_for(provider));
        let manager = &env.manager;
        let public = manager.public_config();
        assert_eq!(public["enabled"], true);
        assert_eq!(public["has_api_key"], true);
        assert_eq!(public["configured"], true);
        assert!(!public.to_string().contains("test-secret-key"));

        let updated = manager
            .update_config(&json!({"enabled": true, "max_steps": 4}))
            .unwrap();
        assert_eq!(updated["max_steps"], 4);
        let bad = manager
            .update_config(&json!({"base_url": "ftp://example.com"}))
            .unwrap_err();
        assert!(bad.contains("Base URL"));

        // Connection test against closed port returns ok=false with
        // localized message (no secret leak).
        let result = manager.test_connection(&json!({})).await;
        assert_eq!(result["ok"], false);
        assert!(!result.to_string().contains("test-secret-key"));

        // Capabilities with invalid base URL returns Err (API maps 400).
        let err = manager
            .test_capabilities(&json!({"base_url": "ftp://bad"}))
            .await
            .unwrap_err();
        assert!(err.contains("Base URL"));

        // Cross-endpoint key isolation is visible through overrides arriving
        // at test_connection; we verify invalid override validation here and
        // detailed network behavior in provider tests.
        let caps = manager
            .test_capabilities(&json!({
                "base_url": "http://127.0.0.1:9/v1",
                "model": "m"
            }))
            .await
            .unwrap();
        assert_eq!(caps["ok"], false);
        assert_eq!(caps["tool_calling"], false);
        assert_eq!(caps["vision"], false);
        assert!(!caps.to_string().contains("test-secret-key"));
    }

    #[tokio::test]
    async fn annotate_job_writes_draft_preview_and_history() {
        let provider = make_job(vec![
            tool_call(
                "c1",
                "render_vertebra",
                json!({
                    "vertebra": "L1",
                    "candidate": {
                        "vertebra": "L1",
                        "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0
                    }
                }),
            ),
            tool_call("c2", "save_draft", draft_args()),
            final_turn("已保存 L1 草稿"),
        ]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "annotate_vertebra",
                "vertebra": "L1",
            }),
        );
        assert_eq!(job["status"], "queued");
        assert_eq!(job["subject"], "0001");
        assert_eq!(job["vertebra"], "L1");
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        assert_eq!(done["result"]["message"], "已保存 L1 草稿");
        assert_eq!(done["result"]["drafts"].as_array().unwrap().len(), 1);
        assert_eq!(done["result"]["drafts"][0]["vertebra"], "L1");
        assert_eq!(done["result"]["drafts"][0]["review_state"], "draft");
        assert_eq!(done["result"]["drafts"][0]["source"], "llm");
        assert_eq!(done["result"]["history_recorded"], true);
        assert_eq!(done["result"]["history_label"], "Agent：L1 草稿");
        assert_eq!(done["result"]["usage"]["prompt_tokens"], 20);
        assert_eq!(done["result"]["usage"]["completion_tokens"], 10);
        assert_eq!(done["result"]["usage"]["total_tokens"], 30);
        assert_eq!(done["has_preview"], true);
        assert_eq!(done["preview_version"], 1);
        let names: Vec<&str> = done["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["render_vertebra", "save_draft"]);
        // Preview bytes served by manager.
        let preview = manager
            .get_preview(job["id"].as_str().unwrap())
            .expect("preview bytes");
        assert!(preview.starts_with(b"\x89PNG"));
        // Rendered image attached in the next provider turn.
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        let second = &calls[1];
        assert!(second.iter().any(|message| {
            message
                .get("content")
                .and_then(Value::as_array)
                .map(|parts| {
                    parts.iter().any(|part| part["type"] == "image_url")
                })
                .unwrap_or(false)
        }));
        // Tool schemas exposed include save_draft for annotation tasks.
        assert!(provider.tool_names.lock().unwrap()[0]
            .contains(&"save_draft".to_string()));

        // History callback captured before=None for the new frame annotation.
        let calls = env.history_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, resolve_path(&env.subject_root));
        assert_eq!(calls[0].1, "Agent：L1 草稿");
        assert_eq!(calls[0].2.len(), 1);
        assert!(calls[0].2[0].1.is_none());
        // Draft persisted on disk.
        let saved = SubjectStore::new(&env.subject_root)
            .unwrap()
            .load_frame(&env.image_path, 160, 120);
        assert_eq!(saved.vertebrae["L1"].review_state, "draft");
        assert_eq!(saved.vertebrae["L1"].source, "llm");
    }

    #[tokio::test]
    async fn review_job_is_read_only_and_rejects_write_tools() {
        let provider = make_job(vec![
            tool_call("c1", "get_frame_context", json!({})),
            tool_call("c2", "save_draft", draft_args()),
            final_turn("未发现明显异常。"),
        ]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let job = start(manager, review_payload());
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed");
        assert_eq!(done["result"]["message"], "未发现明显异常。");
        assert_eq!(done["result"]["drafts"], json!([]));
        assert_eq!(done["result"]["history_recorded"], false);
        assert!(provider
            .tool_names
            .lock()
            .unwrap()
            .iter()
            .all(|names| !names.contains(&"save_draft".to_string())));
        let error_events: Vec<&Value> = done["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["status"] == "error")
            .collect();
        assert_eq!(error_events.len(), 1);
        assert!(error_events[0]["detail"]
            .as_str()
            .unwrap()
            .contains("not available"));
        assert!(env.history_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn confirmed_record_is_never_overwritten_and_warns() {
        let provider = make_job(vec![
            tool_call("c1", "save_draft", draft_args()),
            final_turn("L1 已确认，跳过。"),
        ]);
        let env = fixture(provider);
        let manager = &env.manager;
        let mut session = Session::new(&env.subject_root).unwrap();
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
        let original = confirmed.to_value();
        session.open_image(&env.image_path, 160, 120);
        session.add_measurement(confirmed).unwrap();
        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "annotate_vertebra",
                "vertebra": "L1",
            }),
        );
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed");
        assert_eq!(done["result"]["drafts"], json!([]));
        assert_eq!(done["result"]["history_recorded"], false);
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("已确认记录未覆盖")));
        let saved = SubjectStore::new(&env.subject_root)
            .unwrap()
            .load_frame(&env.image_path, 160, 120);
        assert_eq!(saved.vertebrae["L1"].review_state, "confirmed");
        assert_eq!(saved.vertebrae["L1"].source, "human");
        let orig_centroid = original["centroid"].as_array().unwrap();
        assert_eq!(
            saved.vertebrae["L1"].centroid[0],
            orig_centroid[0].as_f64().unwrap()
        );
        assert_eq!(
            saved.vertebrae["L1"].centroid[1],
            orig_centroid[1].as_f64().unwrap()
        );
    }

    #[tokio::test]
    async fn repeat_job_is_blind_and_writes_repeat_scope_only() {
        let provider = make_job(vec![
            tool_call("c1", "get_frame_context", json!({})),
            tool_call("c2", "save_draft", draft_args()),
            final_turn("已保存盲标草稿"),
        ]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let mut session = Session::new(&env.subject_root).unwrap();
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
        session.open_image(&env.image_path, 160, 120);
        session.add_measurement(primary).unwrap();

        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "annotate_vertebra",
                "vertebra": "L1",
                "repeat": "R2",
            }),
        );
        assert_eq!(job["repeat"], "R2");
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        let drafts = done["result"]["drafts"].as_array().unwrap();
        assert_eq!(drafts.len(), 1);
        // Model saw hidden repeat context only.
        let calls = provider.calls.lock().unwrap();
        let tool_message = calls[1].last().unwrap();
        let content = tool_message["content"].as_str().unwrap();
        assert!(content.contains("\"existing_hidden\":true"), "{content}");
        assert!(content.contains("\"annotations\":{}"), "{content}");
        assert!(!content.contains("66"), "{content}");
        // Repeat file has draft, primary remains confirmed.
        let store = SubjectStore::new(&env.subject_root).unwrap();
        let repeat_frame = store
            .load_repeat(&env.image_path, "R2", 160, 120)
            .unwrap();
        assert_eq!(repeat_frame.vertebrae["L1"].review_state, "draft");
        assert_eq!(repeat_frame.vertebrae["L1"].source, "llm");
        let primary_frame = store.load_frame(&env.image_path, 160, 120);
        assert_eq!(primary_frame.vertebrae["L1"].review_state, "confirmed");
        assert_eq!(primary_frame.vertebrae["L1"].source, "human");
        // History snapshot points at repeat file, not primary.
        let history = env.history_calls.lock().unwrap();
        assert_eq!(history.len(), 1);
        let target = history[0].2[0].0.clone();
        assert!(target
            .to_string_lossy()
            .contains("repeats"));
    }

    #[tokio::test]
    async fn cancel_job_and_queued_cancel_and_shutdown() {
        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let provider = ScriptedProvider::gated(
            vec![final_turn("不应到达")],
            1,
            entered.clone(),
            release.clone(),
        );
        let env = fixture(provider);
        let manager = &env.manager;
        // Queued cancel: current_thread test runtime won't poll spawned task
        // before we cancel.
        let queued = start(manager, review_payload());
        assert_eq!(queued["status"], "queued");
        let cancelled = manager.cancel_job(queued["id"].as_str().unwrap()).unwrap();
        assert_eq!(cancelled["status"], "cancelled");
        assert_eq!(cancelled["error"], "已取消");
        assert_eq!(cancelled["cancel_requested"], true);
        let done = wait_job(manager, queued["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "cancelled");
        assert_eq!(done["error"], "已取消");

        // Running cancel wakes the provider through its cancellation token.
        let job = start(manager, review_payload());
        tokio::time::timeout(Duration::from_secs(2), entered.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        let snap = manager.cancel_job(job["id"].as_str().unwrap()).unwrap();
        assert!(snap["cancel_requested"].as_bool().unwrap());
        release.add_permits(1);
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "cancelled");
        assert_eq!(done["error"], "已取消");
        // Terminal cancel is a no-op.
        let again = manager.cancel_job(job["id"].as_str().unwrap()).unwrap();
        assert_eq!(again["status"], "cancelled");

        // cancel_active_jobs / shutdown cancel an active gated job.
        let entered2 = Arc::new(Semaphore::new(0));
        let release2 = Arc::new(Semaphore::new(0));
        let provider2 = ScriptedProvider::gated(
            vec![final_turn("late")],
            1,
            entered2.clone(),
            release2.clone(),
        );
        manager.set_provider_factory(factory_for(provider2));
        let job2 = start(manager, review_payload());
        tokio::time::timeout(Duration::from_secs(2), entered2.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        manager.shutdown().await;
        let done2 = wait_job(manager, job2["id"].as_str().unwrap()).await;
        assert_eq!(done2["status"], "cancelled");
        assert_eq!(done2["error"], "已取消");
    }

    #[tokio::test]
    async fn retry_failed_and_cancelled_jobs_sets_retry_of() {
        let failing = make_job(vec![Turn::Error("模型服务认证失败".to_string())]);
        let env = fixture(failing);
        let manager = &env.manager;
        let job = start(manager, review_payload());
        let failed = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(failed["status"], "failed");
        assert!(failed["error"].as_str().unwrap().contains("认证失败"));
        assert_eq!(failed["retry_of"], Value::Null);

        let retry_provider = make_job(vec![final_turn("重试完成")]);
        manager.set_provider_factory(factory_for(retry_provider));
        let retried = manager
            .retry_job(job["id"].as_str().unwrap())
            .unwrap()
            .unwrap();
        assert_ne!(retried["id"], job["id"]);
        assert_eq!(retried["retry_of"], job["id"]);
        assert_eq!(retried["task"], "review");
        assert_eq!(retried["subject"], "0001");
        let finished = wait_job(manager, retried["id"].as_str().unwrap()).await;
        assert_eq!(finished["status"], "completed");
        assert_eq!(finished["retry_of"], job["id"]);
        assert_eq!(finished["result"]["message"], "重试完成");
        assert_eq!(
            manager
                .get_job(job["id"].as_str().unwrap(), 0)
                .unwrap()["status"],
            "failed"
        );

        // Missing job.
        assert!(manager.retry_job("does-not-exist").unwrap().is_none());

        // Busy job rejects retry.
        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let gated = ScriptedProvider::gated(
            vec![final_turn("busy done")],
            1,
            entered.clone(),
            release.clone(),
        );
        manager.set_provider_factory(factory_for(gated));
        let busy_job = start(manager, review_payload());
        tokio::time::timeout(Duration::from_secs(2), entered.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        let err = manager
            .retry_job(busy_job["id"].as_str().unwrap())
            .unwrap_err();
        assert_eq!(err.status_code(), 409);
        assert!(err.message().contains("仍在运行"));
        release.add_permits(1);
        wait_job(manager, busy_job["id"].as_str().unwrap()).await;

        // Disabled config rejects retry with 400.
        manager
            .update_config(&json!({"enabled": false}))
            .unwrap();
        let err = manager
            .retry_job(job["id"].as_str().unwrap())
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("未启用"));
    }

    #[tokio::test]
    async fn second_active_job_for_same_subject_is_rejected() {
        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let gated = ScriptedProvider::gated(
            vec![final_turn("done")],
            1,
            entered.clone(),
            release.clone(),
        );
        let env = fixture(gated);
        let manager = &env.manager;
        let job = start(manager, review_payload());
        tokio::time::timeout(Duration::from_secs(2), entered.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        let err = manager.start_job(&review_payload(), None).unwrap_err();
        assert_eq!(err.status_code(), 409);
        assert!(err.message().contains("已有 AI 助手任务正在运行"));
        let active = manager
            .active_job_for_subject("0001", Some(&env.subject_root))
            .unwrap();
        assert_eq!(active["id"], job["id"]);
        assert!(manager
            .active_job_for_subject("9999", None)
            .is_none());
        release.add_permits(1);
        wait_job(manager, job["id"].as_str().unwrap()).await;
        assert!(manager
            .active_job_for_subject("0001", Some(&env.subject_root))
            .is_none());
    }

    #[tokio::test]
    async fn step_limit_flag_only_when_exhausted_and_review_caps_at_four() {
        let normal = make_job(vec![
            tool_call("c1", "get_frame_context", json!({})),
            final_turn("复核完成"),
        ]);
        let env = fixture(normal);
        let manager = &env.manager;
        manager
            .update_config(&json!({"max_steps": 2}))
            .unwrap();
        let job = start(manager, review_payload());
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed");
        assert_eq!(done["step"], 2);
        assert_eq!(done["max_steps"], 2);
        assert_eq!(done["step_limit_reached"], false);
        assert!(!done["result"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("达到最大步骤上限")));

        let exhausted = make_job(vec![
            tool_call("e1", "get_frame_context", json!({})),
            tool_call("e2", "get_frame_context", json!({})),
        ]);
        manager.set_provider_factory(factory_for(exhausted));
        let job2 = start(manager, review_payload());
        let done2 = wait_job(manager, job2["id"].as_str().unwrap()).await;
        assert_eq!(done2["status"], "completed");
        assert_eq!(done2["step"], 2);
        assert_eq!(done2["step_limit_reached"], true);
        assert!(done2["result"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("达到最大步骤上限")));

        // Review task uses min(config.max_steps, 4).
        manager
            .update_config(&json!({"max_steps": 12}))
            .unwrap();
        let normal2 = make_job(vec![
            tool_call("a1", "get_frame_context", json!({})),
            final_turn("ok"),
        ]);
        manager.set_provider_factory(factory_for(normal2));
        let job3 = start(manager, review_payload());
        let done3 = wait_job(manager, job3["id"].as_str().unwrap()).await;
        assert_eq!(done3["max_steps"], 4);
    }

    #[tokio::test]
    async fn duplicate_invalid_tool_calls_stop_after_three_failures() {
        let provider = make_job(vec![
            tool_call("c1", "get_qc_issues", json!({})),
            tool_call("c2", "get_qc_issues", json!({})),
            tool_call("c3", "get_qc_issues", json!({})),
        ]);
        let env = fixture(provider);
        let manager = &env.manager;
        // Add a confirmed annotation so get_qc_issues may not fail; instead use
        // a review repeat? Force a tool failure with save_draft in review is
        // "tool not available" but review tool schemas omit it; provider can
        // still call it. Use annotate_vertebra L1 and invalid tool args JSON.
        manager.set_provider_factory(Arc::new(move |_cfg, _cancel| {
            ScriptedProvider::new(vec![
                Turn::Message(
                    json!({
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [{
                            "id": "x1",
                            "type": "function",
                            "function": {"name": "get_frame_context", "arguments": "not json"}
                        }]
                    }),
                    json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}),
                ),
                Turn::Message(
                    json!({
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [{
                            "id": "x2",
                            "type": "function",
                            "function": {"name": "get_frame_context", "arguments": "not json"}
                        }]
                    }),
                    json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}),
                ),
                Turn::Message(
                    json!({
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [{
                            "id": "x3",
                            "type": "function",
                            "function": {"name": "get_frame_context", "arguments": "not json"}
                        }]
                    }),
                    json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}),
                ),
            ]) as Arc<dyn AgentProvider>
        }));
        let job = start(manager, review_payload());
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed");
        // The third identical invalid-JSON tool call trips the repeat-failure fuse.
        assert_eq!(done["step"], 3);
        assert_eq!(done["result"]["message"], "工具调用失败：invalid tool arguments JSON");
        assert!(done["result"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("重复调用无效工具参数")));
    }

    #[tokio::test]
    async fn track_frames_batches_drafts_and_groups_history() {
        let provider = make_job(vec![
            tool_call("f1a", "track_from_previous", json!({"vertebrae": ["L1"]})),
            tool_call("f1b", "save_draft", draft_args()),
            final_turn("R02 已处理"),
            tool_call("f2a", "track_from_previous", json!({"vertebrae": ["L1"]})),
            tool_call("f2b", "save_draft", draft_args()),
            final_turn("R03 已处理"),
        ]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        // Confirmed anchor on R01.
        let mut session = Session::new(&env.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut anchor = Measurement::from_template(
            &template,
            &Transform {
                cx: 70.0,
                cy: 50.0,
                lam: 0.8,
                phi_deg: 0.0,
            },
        );
        anchor.vertebra = "L1".to_string();
        anchor.review_state = "confirmed".to_string();
        anchor.source = "human".to_string();
        session.open_image(&env.image_path, 160, 120);
        session.add_measurement(anchor).unwrap();

        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "track_frames",
                "frame_count": 2,
            }),
        );
        assert_eq!(job["frame_count"], 2);
        assert_eq!(job["target_frames"], json!(["R02.jpg", "R03.jpg"]));
        assert_eq!(job["max_steps"], 10);
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        let frames = done["result"]["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0]["frame"], "R02.jpg");
        assert_eq!(frames[0]["pending"], json!(["L1", "L2"]));
        assert_eq!(frames[0]["drafts"], 1);
        assert_eq!(frames[0]["skipped"], false);
        assert_eq!(frames[0]["unhandled"], json!(["L2"]));
        let drafts = done["result"]["drafts"].as_array().unwrap();
        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts[0]["frame"], "R02.jpg");
        assert_eq!(drafts[1]["frame"], "R03.jpg");
        assert_eq!(
            done["result"]["message"],
            "已处理 2/2 帧：草稿 2 · 未处理 2 节段"
        );
        assert!(done["result"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("未处理节段")));
        assert_eq!(done["result"]["history_recorded"], true);
        assert_eq!(done["result"]["history_label"], "Agent：批量跟踪草稿");
        // Every provider call mentions R02 or R03, never anchor R01 task.
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 6);
        for call in calls.iter() {
            let text = serde_json::to_string(call).unwrap();
            assert!(text.contains("R02.jpg") || text.contains("R03.jpg"));
        }
        // Both frame drafts exist; anchor untouched.
        let store = SubjectStore::new(&env.subject_root).unwrap();
        let r02 = store
            .load_frame(&env.subject_root.join("高剂量X线").join("R02.jpg"), 160, 120);
        let r03 = store
            .load_frame(&env.subject_root.join("高剂量X线").join("R03.jpg"), 160, 120);
        assert_eq!(r02.vertebrae["L1"].review_state, "draft");
        assert_eq!(r03.vertebrae["L1"].review_state, "draft");
        let r01 = store.load_frame(&env.image_path, 160, 120);
        assert_eq!(r01.vertebrae["L1"].review_state, "confirmed");
        // Grouped history entry includes both frames' annotation files.
        let history = env.history_calls.lock().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].1, "Agent：批量跟踪草稿");
        assert_eq!(history[0].2.len(), 2);
        assert!(history[0].2.iter().all(|(_, before)| before.is_none()));
    }

    #[tokio::test]
    async fn track_frames_skips_fully_recorded_frames_without_model_calls() {
        let provider = make_job(vec![final_turn("R03 已处理")]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        // R02: L1 + L2 recorded (confirmed), no pending templated levels left
        // (remaining levels are untemplated -> no_template).
        let mut session = Session::new(&env.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let series_dir = env.subject_root.join("高剂量X线");
        let r02 = series_dir.join("R02.jpg");
        session.open_image(&r02, 160, 120);
        for level in ["L1", "L2"] {
            let mut m = Measurement::from_template(
                &template,
                &Transform {
                    cx: 70.0,
                    cy: 50.0,
                    lam: 0.8,
                    phi_deg: 0.0,
                },
            );
            m.vertebra = level.to_string();
            m.review_state = "confirmed".to_string();
            m.source = "human".to_string();
            session.add_measurement(m).unwrap();
        }
        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "track_frames",
                "frame_count": 2,
            }),
        );
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        // Only R03 reached the provider (one final turn).
        assert_eq!(provider.calls.lock().unwrap().len(), 1);
        let calls = provider.calls.lock().unwrap();
        assert!(serde_json::to_string(&calls[0]).unwrap().contains("R03.jpg"));
        let frames = done["result"]["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0]["frame"], "R02.jpg");
        assert_eq!(frames[0]["skipped"], true);
        assert_eq!(frames[0]["pending"], json!([]));
        assert_eq!(frames[0]["drafts"], 0);
        assert_eq!(frames[1]["skipped"], false);
        assert_eq!(frames[1]["unhandled"], json!(["L1", "L2"]));
        assert!(done["events"].as_array().unwrap().iter().any(|event| {
            event["kind"] == "status" && event["title"] == "跳过 R02.jpg"
        }));
        assert_eq!(
            done["result"]["message"],
            "已处理 2/2 帧：草稿 0 · 未处理 2 节段"
        );
        // R02 records untouched.
        let saved = SubjectStore::new(&env.subject_root).unwrap().load_frame(&r02, 160, 120);
        assert_eq!(saved.vertebrae["L1"].review_state, "confirmed");
    }

    #[tokio::test]
    async fn track_frames_cancel_mid_batch_keeps_first_frame_and_groups_history() {
        // Frame 1: track + save_draft + final (3 calls). Call 4 starts frame 2
        // and blocks until cancelled.
        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let provider = ScriptedProvider::gated(
            vec![
                tool_call("f1a", "track_from_previous", json!({"vertebrae": ["L1"]})),
                tool_call("f1b", "save_draft", draft_args()),
                final_turn("R02 已处理"),
                final_turn("R03 不应完成"),
            ],
            4,
            entered.clone(),
            release.clone(),
        );
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let mut session = Session::new(&env.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut anchor = Measurement::from_template(
            &template,
            &Transform {
                cx: 70.0,
                cy: 50.0,
                lam: 0.8,
                phi_deg: 0.0,
            },
        );
        anchor.vertebra = "L1".to_string();
        anchor.review_state = "confirmed".to_string();
        anchor.source = "human".to_string();
        session.open_image(&env.image_path, 160, 120);
        session.add_measurement(anchor).unwrap();

        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "track_frames",
                "frame_count": 2,
            }),
        );
        tokio::time::timeout(Duration::from_secs(3), entered.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        let cancel = manager.cancel_job(job["id"].as_str().unwrap()).unwrap();
        assert_eq!(cancel["status"], "running");
        assert_eq!(cancel["error"], Value::Null);
        release.add_permits(1);
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "cancelled", "{done}");
        assert_eq!(done["error"], "已取消");
        let drafts = done["result"]["drafts"].as_array().unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0]["frame"], "R02.jpg");
        assert_eq!(done["result"]["history_recorded"], true);
        assert_eq!(done["result"]["history_label"], "Agent：批量跟踪草稿");
        let frames = done["result"]["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["frame"], "R02.jpg");
        assert_eq!(frames[0]["drafts"], 1);
        let store = SubjectStore::new(&env.subject_root).unwrap();
        let r02 = store.load_frame(&env.subject_root.join("高剂量X线").join("R02.jpg"), 160, 120);
        let r03 = store.load_frame(&env.subject_root.join("高剂量X线").join("R03.jpg"), 160, 120);
        assert_eq!(r02.vertebrae["L1"].review_state, "draft");
        assert!(r03.vertebrae.is_empty());
        let history = env.history_calls.lock().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].2.len(), 1);
        // Ensure provider only got 4 calls (second frame aborted).
        assert_eq!(provider.calls.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn track_frames_rejects_repeat_and_end_of_series() {
        let provider = make_job(vec![]);
        let env = fixture(provider);
        let manager = &env.manager;
        let repeat_err = manager
            .start_job(
                &json!({
                    "subject": "0001",
                    "series": "高剂量X线",
                    "frame": "R01.jpg",
                    "task": "track_frames",
                    "frame_count": 1,
                    "repeat": "R2",
                }),
                None,
            )
            .unwrap_err();
        assert_eq!(repeat_err.status_code(), 400);
        assert!(repeat_err.message().contains("盲标副本内不支持批量跟踪"));
        let end_err = manager
            .start_job(
                &json!({
                    "subject": "0001",
                    "series": "高剂量X线",
                    "frame": "R04.jpg",
                    "task": "track_frames",
                    "frame_count": 2,
                }),
                None,
            )
            .unwrap_err();
        assert_eq!(end_err.status_code(), 400);
        assert!(end_err.message().contains("没有可跟踪的帧"));
        let preflight_err = manager
            .track_preflight("0001", "高剂量X线", "R01.jpg", Some(2), Some("R2"))
            .unwrap_err();
        assert!(preflight_err.message().contains("repeat"));
        let preflight = manager
            .track_preflight("0001", "高剂量X线", "R01.jpg", Some(2), None)
            .unwrap();
        assert_eq!(preflight["frame_count"], 2);
    }

    #[tokio::test]
    async fn list_get_after_preview_prune_and_cleanup() {
        let provider = make_job(vec![final_turn("done")]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let mut ids = Vec::new();
        for _ in 0..3 {
            let job = start(manager, review_payload());
            ids.push(job["id"].as_str().unwrap().to_string());
            let done = wait_job(manager, job["id"].as_str().unwrap()).await;
            assert_eq!(done["status"], "completed");
        }
        let list = manager.list_jobs(Some("0001"), 20);
        assert_eq!(list.len(), 3);
        assert!(list.iter().all(|job| job["subject"] == "0001"));
        assert_eq!(list[0]["id"], ids[2]);
        let other = manager.list_jobs(Some("nope"), 20);
        assert!(other.is_empty());
        let limited = manager.list_jobs(None, 2);
        assert_eq!(limited.len(), 2);

        let after = manager.get_job(&ids[2], 0).unwrap()["next_seq"].as_u64().unwrap();
        let page = manager.get_job(&ids[2], after as i64).unwrap();
        assert_eq!(page["events"], json!([]));
        assert!(manager.get_job("missing", 0).is_none());
        assert!(manager.get_preview("missing").is_none());

        // Prune old finished jobs above MAX_JOBS (24).
        for _ in 0..(MAX_JOBS + 2 - 3) {
            let job = start(manager, review_payload());
            wait_job(manager, job["id"].as_str().unwrap()).await;
        }
        let all_jobs = manager.list_jobs(None, 50);
        assert!(all_jobs.len() as i64 <= MAX_JOBS, "jobs={}", all_jobs.len());
        // Oldest job was pruned.
        assert!(manager.get_job(&ids[0], 0).is_none());
        assert_eq!(provider.calls.lock().unwrap().len(), (MAX_JOBS + 2) as usize);
    }

    #[tokio::test]
    async fn history_callback_panic_is_reported_as_warning() {
        let provider = make_job(vec![
            tool_call("c1", "save_draft", draft_args()),
            final_turn("done"),
        ]);
        let env = fixture_with_provider(factory_for(provider));
        env.manager.set_history_callback(Some(Arc::new(
            |_root: &Path, _label: &str, _before: &[(PathBuf, Option<Vec<u8>>)]| {
                panic!("history boom");
            },
        )));
        let job = start(
            &env.manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "annotate_vertebra",
                "vertebra": "L1",
            }),
        );
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed");
        assert_eq!(done["result"]["history_recorded"], false);
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("无法记录撤销历史")));
    }

    #[tokio::test]
    async fn config_path_update_and_data_root_switch_surface() {
        let provider = make_job(vec![]);
        let env = fixture(provider);
        let manager = &env.manager;
        assert_eq!(manager.config_path(), Some(env.config_path.clone()));
        let new_root = env._temp.path().join("other-root");
        std::fs::create_dir_all(&new_root).unwrap();
        let switched = manager.set_data_root(&new_root);
        assert_eq!(switched, resolve_path(&new_root));
        assert_eq!(manager.data_root(), resolve_path(&new_root));
        // Missing subject errors cleanly as 400.
        let err = manager.start_job(&review_payload(), None).unwrap_err();
        assert_eq!(err.status_code(), 400);
        // Public config doesn't expose secret; updates persist to temp file.
        let cfg = manager
            .update_config(&json!({"model": "new-model"}))
            .unwrap();
        assert_eq!(cfg["model"], "new-model");
        assert!(cfg.get("api_key").is_none());
        let raw: Value = serde_json::from_str(
            &std::fs::read_to_string(&env.config_path).unwrap(),
        )
        .unwrap();
        assert_eq!(raw["model"], "new-model");
        assert_eq!(raw["api_key"], "test-secret-key");
        let _ = MissingRecord::new("L1");
        let _ = VERTEBRAE;
        let _ = HashMap::<String, String>::new();
    }
    #[tokio::test]
    async fn render_messages_are_pruned_and_images_are_compact() {
        let render = |id: &str, show_existing: bool| {
            tool_call(
                id,
                "render_vertebra",
                json!({
                    "vertebra": "L1",
                    "show_existing": show_existing,
                    "candidate": {
                        "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0,
                        "template_version": 1
                    },
                }),
            )
        };
        let provider = make_job(vec![
            render("r1", false),
            render("r2", true),
            render("r3", false),
            final_turn("完成"),
        ]);
        let env = fixture(provider.clone());
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_vertebra", "vertebra": "L1"
            }),
        );
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        let last = &calls[3];
        let image_messages: Vec<&Value> = last
            .iter()
            .filter(|message| is_render_image_message(message))
            .collect();
        assert!(
            image_messages.len() <= MAX_CONTEXT_RENDER_MESSAGES,
            "too many image messages: {}",
            image_messages.len()
        );
        assert!(image_messages.len() >= 1);
        for message in &image_messages {
            for part in message["content"].as_array().unwrap() {
                if part["type"] == "image_url" {
                    assert_eq!(part["image_url"]["detail"], "low");
                    let url = part["image_url"]["url"].as_str().unwrap();
                    assert!(
                        url.starts_with("data:image/jpeg;base64,")
                            || url.starts_with("data:image/png;base64,"),
                        "{url}"
                    );
                }
            }
        }
        assert!(last.iter().any(|message| {
            message.get("content").and_then(Value::as_str).is_some_and(|text| {
                text.contains("Earlier rendered image omitted")
            })
        }));
    }

    #[tokio::test]
    async fn annotate_frame_nudges_unfinished_levels_and_auto_completes() {
        let mut l2 = draft_args();
        l2["vertebra"] = json!("L2");
        let provider = make_job(vec![
            final_turn("提前结束"),
            tool_call("s1", "save_drafts", json!({"candidates": [draft_args(), l2]})),
        ]);
        let env = fixture(provider.clone());
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_frame"
            }),
        );
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        let nudge_text = calls[1]
            .iter()
            .filter_map(|message| message.get("content").and_then(Value::as_str))
            .any(|text| text.contains("尚未处理以下必需节段：L1、L2"));
        assert!(nudge_text, "missing nudge in second request");
        assert_eq!(done["result"]["drafts"].as_array().unwrap().len(), 2);
        assert_eq!(done["result"]["message"], "已保存 L1、L2 草稿；提前结束");
        assert_eq!(done["result"]["model_note"], "提前结束");
        assert!(done["result"].get("incomplete_levels").is_none());
    }

    #[tokio::test]
    async fn partial_failure_after_write_keeps_partial_summary() {
        let provider = make_job(vec![
            tool_call("s1", "save_draft", draft_args()),
            Turn::Error("模型断开".to_string()),
        ]);
        let env = fixture(provider.clone());
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_frame"
            }),
        );
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "failed", "{done}");
        assert_eq!(done["result"]["drafts"].as_array().unwrap().len(), 1);
        assert!(done["result"]["message"]
            .as_str()
            .unwrap()
            .contains("后续模型请求失败"));
        assert!(done["result"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("已保留")));
    }

    #[tokio::test]
    async fn pause_holds_between_steps_and_resume_completes_with_action_data() {
        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let provider = ScriptedProvider::gated(
            vec![
                tool_call(
                    "r",
                    "render_vertebra",
                    json!({
                        "vertebra": "L1",
                        "candidate": {
                            "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0,
                            "template_version": 1
                        }
                    }),
                ),
                tool_call("s", "save_draft", draft_args()),
            ],
            1,
            entered.clone(),
            release.clone(),
        );
        let env = fixture(provider.clone());
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_vertebra", "vertebra": "L1"
            }),
        );
        let id = job["id"].as_str().unwrap().to_string();
        tokio::time::timeout(Duration::from_secs(2), entered.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        let paused = env.manager.pause_job(&id).unwrap();
        assert_eq!(paused["paused"], true);
        // The provider request is still in flight, so the worker has not yet
        // reached the pause boundary.
        assert_eq!(paused["pause_pending"], true);
        assert_eq!(paused["status"], "running");
        release.add_permits(1);
        tokio::time::sleep(Duration::from_millis(80)).await;
        let mid = env.manager.get_job(&id, 0).unwrap();
        assert_eq!(mid["status"], "running", "{mid}");
        assert_eq!(mid["paused"], true);
        assert_eq!(mid["pause_pending"], false);
        assert!(
            mid["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event["kind"] == "status" && event["title"] == "已暂停"),
            "missing paused status event: {mid}"
        );
        assert!(
            mid["events"]
                .as_array()
                .unwrap()
                .iter()
                .all(|event| event["kind"] != "tool"),
            "no tool should run while paused: {mid}"
        );
        let resumed = env.manager.resume_job(&id).unwrap();
        assert_eq!(resumed["paused"], false);
        assert_eq!(resumed["pause_pending"], false);
        let done = wait_job(&env.manager, &id).await;
        assert_eq!(done["status"], "completed", "{done}");
        let tool_events: Vec<&Value> = done["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["kind"] == "tool")
            .collect();
        assert_eq!(tool_events.len(), 2);
        assert_eq!(tool_events[0]["name"], "render_vertebra");
        assert_eq!(tool_events[0]["data"]["action"], "observe_vertebra");
        assert_eq!(tool_events[0]["data"]["transform"]["cx"], 70.0);
        assert_eq!(tool_events[0]["data"]["preview_version"], 1);
        assert_eq!(tool_events[0]["data"]["round"], 1);
        assert_eq!(tool_events[1]["name"], "save_draft");
        assert_eq!(tool_events[1]["data"]["action"], "save_draft");
        assert_eq!(tool_events[1]["data"]["candidates"][0]["vertebra"], "L1");
        assert_eq!(tool_events[1]["data"]["round"], 2);
        assert!(env
            .manager
            .get_preview_version(&id, Some(1))
            .unwrap()
            .starts_with(b"\x89PNG"));
        assert!(env.manager.get_preview_version(&id, Some(99)).is_none());
    }

    #[tokio::test]
    async fn cancel_while_paused_finishes_cancelled_without_running_tools() {
        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let provider = ScriptedProvider::gated(
            vec![tool_call(
                "r",
                "render_vertebra",
                json!({
                    "vertebra": "L1",
                    "candidate": {
                        "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0,
                        "template_version": 1
                    }
                }),
            )],
            1,
            entered.clone(),
            release.clone(),
        );
        let env = fixture(provider);
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_vertebra", "vertebra": "L1"
            }),
        );
        let id = job["id"].as_str().unwrap().to_string();
        tokio::time::timeout(Duration::from_secs(2), entered.acquire())
            .await
            .unwrap()
            .unwrap()
            .forget();
        let paused = env.manager.pause_job(&id).unwrap();
        assert_eq!(paused["paused"], true);
        assert_eq!(paused["pause_pending"], true);
        release.add_permits(1);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let waiting = env.manager.get_job(&id, 0).unwrap();
        assert_eq!(waiting["paused"], true);
        assert_eq!(waiting["pause_pending"], false);
        let cancelled = env.manager.cancel_job(&id).unwrap();
        assert_eq!(cancelled["status"], "running");
        assert_eq!(cancelled["cancel_requested"], true);
        assert_eq!(cancelled["paused"], false);
        assert_eq!(cancelled["pause_pending"], false);
        let done = wait_job(&env.manager, &id).await;
        assert_eq!(done["status"], "cancelled", "{done}");
        assert_eq!(done["paused"], false);
        assert_eq!(done["pause_pending"], false);
        assert!(done["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["kind"] != "tool"));
    }

    #[tokio::test]
    async fn annotate_without_writes_does_not_echo_model_success_claim() {
        let provider = make_job(vec![
            tool_call("c1", "save_draft", draft_args()),
            final_turn("已完成：保存 L1 草稿"),
        ]);
        let env = fixture(provider);
        let manager = &env.manager;
        let job = start(
            manager,
            json!({
                "subject": "0001",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "annotate_vertebra",
                "vertebra": "L2",
            }),
        );
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        assert_eq!(done["result"]["drafts"], json!([]));
        assert_eq!(done["result"]["missing"], json!([]));
        let message = done["result"]["message"].as_str().unwrap();
        assert!(message.contains("未执行任何写入"), "{message}");
        assert!(message.contains("L2"), "{message}");
        assert!(
            done["result"].get("model_note").is_none(),
            "misleading success claim must not be stored as model_note: {done}"
        );
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("未处理节段：L2")));
    }

    #[tokio::test]
    async fn annotate_frame_excludes_recorded_levels_from_targets_and_warnings() {
        let mut l2 = draft_args();
        l2["vertebra"] = json!("L2");
        let provider = make_job(vec![
            tool_call("s1", "save_draft", l2),
            final_turn("不应到达"),
        ]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let mut session = Session::new(&env.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut confirmed = Measurement::from_template(
            &template,
            &Transform {
                cx: 66.0,
                cy: 46.0,
                lam: 0.9,
                phi_deg: 0.0,
            },
        );
        confirmed.vertebra = "L1".to_string();
        confirmed.review_state = "confirmed".to_string();
        confirmed.source = "human".to_string();
        session.open_image(&env.image_path, 160, 120);
        session.add_measurement(confirmed).unwrap();

        let job = start(
            manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_frame"
            }),
        );
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        // Only L2 was required, so saving it auto-completed after one model call.
        assert_eq!(provider.calls.lock().unwrap().len(), 1);
        let calls = provider.calls.lock().unwrap();
        let user_prompt = calls[0][1]["content"].as_str().unwrap();
        assert!(user_prompt.contains("Required levels: L2."), "{user_prompt}");
        assert!(!user_prompt.contains("L1"), "{user_prompt}");
        assert_eq!(done["result"]["drafts"].as_array().unwrap().len(), 1);
        assert_eq!(done["result"]["drafts"][0]["vertebra"], "L2");
        assert_eq!(done["result"]["message"], "已保存 L2 草稿");
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings
            .iter()
            .all(|warning| !warning.as_str().unwrap().contains("未处理节段")));
        assert!(done["result"].get("incomplete_levels").is_none());
        // Confirmed L1 remains untouched.
        let saved = SubjectStore::new(&env.subject_root)
            .unwrap()
            .load_frame(&env.image_path, 160, 120);
        assert_eq!(saved.vertebrae["L1"].review_state, "confirmed");
        assert_eq!(saved.vertebrae["L1"].source, "human");
        assert_eq!(saved.vertebrae["L2"].review_state, "draft");
    }

    #[tokio::test]
    async fn annotate_frame_with_all_levels_recorded_completes_without_model_call() {
        let provider = make_job(vec![final_turn("不应到达")]);
        let env = fixture(provider.clone());
        let manager = &env.manager;
        let mut session = Session::new(&env.subject_root).unwrap();
        let template = session.template("L1").unwrap().clone();
        let mut confirmed = Measurement::from_template(
            &template,
            &Transform {
                cx: 66.0,
                cy: 46.0,
                lam: 0.9,
                phi_deg: 0.0,
            },
        );
        confirmed.vertebra = "L1".to_string();
        confirmed.review_state = "confirmed".to_string();
        confirmed.source = "human".to_string();
        session.open_image(&env.image_path, 160, 120);
        session.add_measurement(confirmed).unwrap();
        let mut missing = MissingRecord::new("L2");
        missing.review_state = "confirmed".to_string();
        missing.source = "human".to_string();
        session.mark_missing(missing).unwrap();

        let job = start(
            manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_frame"
            }),
        );
        let done = wait_job(manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        assert!(provider.calls.lock().unwrap().is_empty());
        assert_eq!(done["result"]["message"], "当前帧无待处理节段");
        assert_eq!(done["result"]["drafts"], json!([]));
        assert_eq!(done["result"]["missing"], json!([]));
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(done["result"].get("incomplete_levels").is_none());
        assert!(done["events"].as_array().unwrap().iter().any(|event| {
            event["kind"] == "status" && event["title"] == "跳过当前帧"
        }));
        let saved = SubjectStore::new(&env.subject_root)
            .unwrap()
            .load_frame(&env.image_path, 160, 120);
        assert_eq!(saved.vertebrae["L1"].review_state, "confirmed");
        assert_eq!(saved.missing["L2"].review_state, "confirmed");
    }

    #[tokio::test]
    async fn model_rounds_capture_diagnostics_and_events_capture_timing() {
        let long_content = "a".repeat(260);
        let provider = make_job(vec![
            Turn::Message(
                json!({
                    "role": "assistant",
                    "content": long_content,
                    "reasoning_content": "hidden reasoning text",
                    "_meta": {"finish_reason": "tool_calls", "reasoning_chars": 42},
                    "tool_calls": [{
                        "id": "c1",
                        "type": "function",
                        "function": {"name": "get_frame_context", "arguments": "{}"}
                    }]
                }),
                json!({"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18}),
            ),
            final_turn("done"),
        ]);
        let env = fixture(provider.clone());
        let job = start(&env.manager, review_payload());
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        let rounds = done["result"]["model_rounds"].as_array().unwrap();
        assert_eq!(rounds.len(), 2, "{rounds:?}");
        assert_eq!(rounds[0]["round"], 1);
        assert!(rounds[0]["duration_ms"].as_u64().is_some());
        assert_eq!(rounds[0]["prompt_tokens"], 11);
        assert_eq!(rounds[0]["completion_tokens"], 7);
        assert_eq!(rounds[0]["total_tokens"], 18);
        assert_eq!(rounds[0]["finish_reason"], "tool_calls");
        assert_eq!(rounds[0]["assistant_chars"], 260);
        assert_eq!(
            rounds[0]["assistant_preview"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            200
        );
        assert_eq!(rounds[0]["reasoning_chars"], 42);
        assert_eq!(rounds[0]["tool_count"], 1);
        assert!(!rounds[0].to_string().contains("hidden reasoning text"));
        assert_eq!(rounds[1]["round"], 2);
        assert_eq!(rounds[1]["prompt_tokens"], 10);
        assert_eq!(rounds[1]["completion_tokens"], 5);
        assert_eq!(rounds[1]["total_tokens"], 15);
        assert_eq!(rounds[1]["finish_reason"], Value::Null);
        assert_eq!(rounds[1]["assistant_chars"], 4);
        assert_eq!(rounds[1]["assistant_preview"], "done");
        assert_eq!(rounds[1]["reasoning_chars"], 0);
        assert_eq!(rounds[1]["tool_count"], 0);

        // Internal metadata and nonstandard reasoning fields are stripped
        // before the assistant message enters the next API request.
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for message in &calls[1] {
            assert!(message.get("_meta").is_none(), "{message}");
            assert!(message.get("reasoning_content").is_none(), "{message}");
            assert!(message.get("reasoning").is_none(), "{message}");
        }
        drop(calls);

        let events = done["events"].as_array().unwrap();
        let tool_event = events
            .iter()
            .find(|event| event["kind"] == "tool" && event["name"] == "get_frame_context")
            .expect("tool event");
        assert_eq!(tool_event["data"]["round"], 1);
        assert!(tool_event["data"]["model_ms"].as_u64().is_some(), "{tool_event}");
        assert!(tool_event["data"]["tool_ms"].as_u64().is_some(), "{tool_event}");
        assert!(tool_event["seq"].as_u64().is_some());
        assert!(tool_event["updated_seq"].as_u64().is_some());
    }

    #[tokio::test]
    async fn model_rounds_record_provider_error_entries() {
        let provider = make_job(vec![Turn::Error("模型断开".to_string())]);
        let env = fixture(provider);
        let job = start(&env.manager, review_payload());
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "failed", "{done}");
        let rounds = done["result"]["model_rounds"].as_array().unwrap();
        assert_eq!(rounds.len(), 1, "{rounds:?}");
        assert_eq!(rounds[0]["round"], 1);
        assert_eq!(rounds[0]["finish_reason"], "error");
        assert!(rounds[0]["duration_ms"].as_u64().is_some());
        assert_eq!(rounds[0]["tool_count"], 0);
        assert_eq!(rounds[0]["total_tokens"], 0);
        assert_eq!(rounds[0]["assistant_chars"], 0);
        assert_eq!(rounds[0]["assistant_preview"], "");
        assert_eq!(rounds[0]["reasoning_chars"], 0);
    }

    #[test]
    fn token_budget_resolution_uses_default_minimum_and_env_override() {
        assert_eq!(resolve_max_tokens(None), 500_000);
        assert_eq!(resolve_max_tokens(Some("")), 500_000);
        assert_eq!(resolve_max_tokens(Some("not-a-number")), 500_000);
        assert_eq!(resolve_max_tokens(Some("0")), 500_000);
        assert_eq!(resolve_max_tokens(Some("-100")), 500_000);
        assert_eq!(resolve_max_tokens(Some("500")), 10_000);
        assert_eq!(resolve_max_tokens(Some(" 25000 ")), 25_000);
        assert_eq!(
            resolve_max_tokens(Some("999999999999999999999999999")),
            500_000
        );
    }

    #[tokio::test]
    async fn token_budget_stops_before_next_model_call_and_keeps_writes() {
        let mut env_map = EnvMap::new();
        env_map.insert(
            "LUMBARLABEL_AGENT_MAX_TOKENS".to_string(),
            "10000".to_string(),
        );
        let provider = make_job(vec![
            Turn::Message(
                json!({
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "s1",
                        "type": "function",
                        "function": {"name": "save_draft", "arguments": draft_args().to_string()}
                    }]
                }),
                json!({"prompt_tokens": 8000, "completion_tokens": 4000, "total_tokens": 12000}),
            ),
            final_turn("不应到达"),
        ]);
        let env = fixture_with_env(provider.clone(), env_map);
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_frame"
            }),
        );
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "partial", "{done}");
        assert_eq!(provider.calls.lock().unwrap().len(), 1);
        assert_eq!(done["step_limit_reached"], false);
        assert_eq!(done["result"]["message"], BUDGET_STOP_MESSAGE);
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|warning| {
            warning
                .as_str()
                .unwrap()
                .contains("已达到单任务 token 预算上限（10000 tokens）")
        }));
        assert!(warnings
            .iter()
            .any(|warning| warning.as_str().unwrap().contains("仅保留已完成写入")));
        assert_eq!(done["result"]["drafts"].as_array().unwrap().len(), 1);
        assert_eq!(done["result"]["drafts"][0]["vertebra"], "L1");
        assert_eq!(done["result"]["usage"]["total_tokens"], 12000);
        let rounds = done["result"]["model_rounds"].as_array().unwrap();
        assert_eq!(rounds.len(), 1);
        assert_eq!(rounds[0]["finish_reason"], Value::Null);
    }

    #[tokio::test]
    async fn repeated_no_write_rounds_stop_along_task_with_summary() {
        let turns: Vec<Turn> = (0..15)
            .map(|index| {
                // Alternate read tools so the toolbox adjacent-duplicate guard
                // is not what ends the run; this test exercises the manager's
                // no-write round limit.
                let name = if index % 2 == 0 {
                    "get_frame_context"
                } else {
                    "get_annotation_guide"
                };
                tool_call(&format!("c{index}"), name, json!({}))
            })
            .collect();
        let provider = make_job(turns);
        let env = fixture(provider.clone());
        env.manager
            .update_config(&json!({"max_steps": 30}))
            .unwrap();
        let job = start(
            &env.manager,
            json!({
                "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
                "task": "annotate_vertebra", "vertebra": "L1"
            }),
        );
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "partial", "{done}");
        assert_eq!(done["step_limit_reached"], false);
        assert_eq!(provider.calls.lock().unwrap().len(), 13);
        assert_eq!(done["result"]["message"], STALL_STOP_MESSAGE);
        let warnings = done["result"]["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|warning| {
            let text = warning.as_str().unwrap();
            text.contains("连续 13 轮模型调用未产生任何写入") && text.contains("已停止该任务")
        }));
        assert_eq!(
            done["result"]["model_rounds"].as_array().unwrap().len(),
            13
        );
    }


    fn seed_measurement_for(
        env: &Env,
        level: &str,
        transform: &Transform,
        review_state: &str,
        source: &str,
        repeat: Option<&str>,
    ) {
        let mut session = Session::new(&env.subject_root).unwrap();
        let template = session.template(level).unwrap().clone();
        let mut measurement = Measurement::from_template(&template, transform);
        measurement.vertebra = level.to_string();
        measurement.review_state = review_state.to_string();
        measurement.source = source.to_string();
        match repeat {
            Some(repeat_id) => {
                session
                    .open_repeat(&env.image_path, repeat_id, 160, 120)
                    .unwrap();
            }
            None => {
                session.open_image(&env.image_path, 160, 120);
            }
        }
        session.add_measurement(measurement).unwrap();
    }

    fn adjust_payload(vertebra: &str, instruction: &str) -> Value {
        json!({
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R01.jpg",
            "task": "adjust_annotation",
            "vertebra": vertebra,
            "instruction": instruction,
        })
    }

    #[tokio::test]
    async fn adjust_annotation_updates_only_target_draft_and_records_history() {
        let provider = make_job(vec![
            tool_call("r1", "render_vertebra", json!({"vertebra": "L1"})),
            tool_call(
                "a1",
                "adjust_candidate",
                json!({
                    "candidate": {
                        "vertebra": "L1", "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0,
                        "sign": 1, "template_version": 1,
                        "template_source": "高剂量X线/R01.jpg"
                    },
                    "dx": 6, "dy": 4, "scale_factor": 1.0, "rotate_deg": 2.0
                }),
            ),
            tool_call(
                "s1",
                "save_draft",
                json!({
                    "vertebra": "L1", "cx": 76, "cy": 54, "lam": 0.8, "phi_deg": 2,
                    "sign": 1, "template_version": 1,
                    "template_source": "高剂量X线/R01.jpg"
                }),
            ),
        ]);
        let env = fixture(provider.clone());
        seed_measurement_for(
            &env,
            "L1",
            &Transform { cx: 70.0, cy: 50.0, lam: 0.8, phi_deg: 0.0 },
            "draft",
            "llm",
            None,
        );
        seed_measurement_for(
            &env,
            "L2",
            &Transform { cx: 60.0, cy: 90.0, lam: 0.8, phi_deg: 0.0 },
            "draft",
            "llm",
            None,
        );
        let instruction = "稍微向右下移动，贴合终板";
        let job = start(&env.manager, adjust_payload("L1", instruction));
        assert_eq!(job["task"], "adjust_annotation");
        assert_eq!(job["vertebra"], "L1");
        assert_eq!(job["instruction"], instruction);
        assert_eq!(job["max_steps"], 6);
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");
        assert_eq!(done["instruction"], instruction);
        assert_eq!(done["result"]["drafts"].as_array().unwrap().len(), 1);
        let draft = &done["result"]["drafts"][0];
        assert_eq!(draft["vertebra"], "L1");
        assert_eq!(draft["review_state"], "draft");
        assert_eq!(draft["source"], "llm");
        assert_eq!(draft["cx"], 76.0);
        assert_eq!(draft["cy"], 54.0);
        assert_eq!(draft["phi_deg"], 2.0);
        assert_eq!(draft["template_version"], 1);
        assert_eq!(draft["template_source"], "高剂量X线/R01.jpg");
        assert_eq!(done["result"]["history_recorded"], true);
        assert_eq!(done["result"]["history_label"], "Agent：调整 L1 草稿");

        // Prompt and tool schemas follow the adjust_annotation contract.
        let calls = provider.calls.lock().unwrap();
        assert!(!calls.is_empty());
        let prompt = calls[0][1]["content"].as_str().unwrap();
        assert!(
            prompt.contains("locally adjust ONLY the existing AI draft annotation for L1"),
            "{prompt}"
        );
        assert!(prompt.contains(instruction), "{prompt}");
        assert!(prompt.contains("Keep its vertebra label L1 unchanged"), "{prompt}");
        assert!(prompt.contains("preserve template_version/template_source"), "{prompt}");
        assert!(prompt.contains("save_draft exactly once for L1"), "{prompt}");
        let tools = provider.tool_names.lock().unwrap()[0].clone();
        for expected in [
            "get_frame_context",
            "list_templates",
            "render_template",
            "render_bone_enhanced",
            "render_vertebra",
            "fit_template",
            "adjust_candidate",
            "save_draft",
        ] {
            assert!(tools.contains(&expected.to_string()), "missing {expected}: {tools:?}");
        }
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
            assert!(!tools.contains(&forbidden.to_string()), "leaked {forbidden}: {tools:?}");
        }

        // Saved geometry changed only for L1; L2 is untouched.
        let saved = SubjectStore::new(&env.subject_root)
            .unwrap()
            .load_frame(&env.image_path, 160, 120);
        let l1 = saved.vertebrae["L1"].transform.as_ref().unwrap();
        assert!((l1.cx - 76.0).abs() < 1e-6);
        assert!((l1.cy - 54.0).abs() < 1e-6);
        assert!((l1.phi_deg - 2.0).abs() < 1e-6);
        assert_eq!(saved.vertebrae["L1"].review_state, "draft");
        assert_eq!(saved.vertebrae["L1"].source, "llm");
        let l2 = saved.vertebrae["L2"].transform.as_ref().unwrap();
        assert!((l2.cx - 60.0).abs() < 1e-6);
        assert!((l2.cy - 90.0).abs() < 1e-6);
        assert!((l2.phi_deg - 0.0).abs() < 1e-6);

        // History captured the pre-write geometry so undo can restore it.
        let history = env.history_calls.lock().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].1, "Agent：调整 L1 草稿");
        assert_eq!(history[0].2.len(), 1);
        let before_bytes = history[0].2[0].1.as_ref().expect("before snapshot");
        let before_value: Value = serde_json::from_slice(before_bytes).unwrap();
        let before_frame = crate::models::FrameAnnotation::from_value(&before_value).unwrap();
        let before_l1 = before_frame.vertebrae["L1"].transform.as_ref().unwrap();
        assert!((before_l1.cx - 70.0).abs() < 1e-6);
        assert!((before_l1.cy - 50.0).abs() < 1e-6);

        // Tool events expose before/transform/delta with template provenance.
        let tool_events: Vec<&Value> = done["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["kind"] == "tool")
            .collect();
        let names: Vec<&str> = tool_events
            .iter()
            .map(|event| event["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["render_vertebra", "adjust_candidate", "save_draft"]);
        let render_data = &tool_events[0]["data"];
        assert_eq!(render_data["action"], "observe_vertebra");
        assert_eq!(render_data["transform"]["cx"], 70.0);
        assert_eq!(render_data["transform"]["template_version"], 1);
        assert_eq!(render_data["transform"]["template_source"], "高剂量X线/R01.jpg");
        let adjust_data = &tool_events[1]["data"];
        assert_eq!(adjust_data["action"], "transform");
        assert_eq!(adjust_data["vertebra"], "L1");
        assert_eq!(adjust_data["before"]["cx"], 70.0);
        assert_eq!(adjust_data["transform"]["cx"], 76.0);
        assert_eq!(adjust_data["transform"]["cy"], 54.0);
        assert_eq!(adjust_data["transform"]["lam"], 0.8);
        assert_eq!(adjust_data["transform"]["phi_deg"], 2.0);
        assert_eq!(adjust_data["transform"]["template_version"], 1);
        assert_eq!(adjust_data["transform"]["template_source"], "高剂量X线/R01.jpg");
        assert_eq!(adjust_data["delta"]["dx"], 6.0);
        assert_eq!(adjust_data["delta"]["dy"], 4.0);
        assert_eq!(adjust_data["delta"]["rotate_deg"], 2.0);
        let save_data = &tool_events[2]["data"];
        assert_eq!(save_data["action"], "save_draft");
        assert_eq!(save_data["transform"]["cx"], 76.0);
        assert_eq!(save_data["transform"]["template_version"], 1);
        assert_eq!(save_data["transform"]["template_source"], "高剂量X线/R01.jpg");
    }

    #[tokio::test]
    async fn adjust_annotation_rejects_invalid_targets_and_inputs() {
        let env = fixture(make_job(vec![]));
        let manager = &env.manager;

        // Invalid vertebra.
        let err = manager
            .start_job(&adjust_payload("L9", "向右移动"), None)
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("vertebra"), "{err}");

        // Seed a valid AI draft, then test instruction validation.
        seed_measurement_for(
            &env,
            "L1",
            &Transform { cx: 70.0, cy: 50.0, lam: 0.8, phi_deg: 0.0 },
            "draft",
            "llm",
            None,
        );
        let missing_instruction = json!({
            "subject": "0001", "series": "高剂量X线", "frame": "R01.jpg",
            "task": "adjust_annotation", "vertebra": "L1",
        });
        let err = manager.start_job(&missing_instruction, None).unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("instruction"), "{err}");
        let blank = adjust_payload("L1", "   \n\t ");
        let err = manager.start_job(&blank, None).unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("instruction"), "{err}");
        let long = adjust_payload("L1", &"a".repeat(501));
        let err = manager.start_job(&long, None).unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("instruction") && err.message().contains("500"), "{err}");

        // Confirmed records cannot be adjusted.
        seed_measurement_for(
            &env,
            "L1",
            &Transform { cx: 70.0, cy: 50.0, lam: 0.8, phi_deg: 0.0 },
            "confirmed",
            "human",
            None,
        );
        let err = manager
            .start_job(&adjust_payload("L1", "向右移动"), None)
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("已确认") && err.message().contains("不能"), "{err}");

        // Human drafts cannot be overwritten by AI.
        seed_measurement_for(
            &env,
            "L1",
            &Transform { cx: 70.0, cy: 50.0, lam: 0.8, phi_deg: 0.0 },
            "draft",
            "human",
            None,
        );
        let err = manager
            .start_job(&adjust_payload("L1", "向右移动"), None)
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("人工草稿"), "{err}");

        // Missing records are not adjustable.
        {
            let mut session = Session::new(&env.subject_root).unwrap();
            session.open_image(&env.image_path, 160, 120);
            session.remove_measurement("L1").unwrap();
            let mut missing = MissingRecord::new("L1");
            missing.review_state = "draft".to_string();
            missing.source = "llm".to_string();
            session.mark_missing(missing).unwrap();
        }
        let err = manager
            .start_job(&adjust_payload("L1", "向右移动"), None)
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("缺失") || err.message().contains("仅支持微调"), "{err}");

        // Non-existent target.
        let empty_env = fixture(make_job(vec![]));
        let err = empty_env
            .manager
            .start_job(&adjust_payload("L1", "向右移动"), None)
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(
            err.message().contains("仅支持微调") || err.message().contains("没有已有"),
            "{err}"
        );
        // Repeat scope must not read or accept a primary-only annotation.
        let repeat_env = fixture(make_job(vec![]));
        seed_measurement_for(
            &repeat_env,
            "L1",
            &Transform { cx: 70.0, cy: 50.0, lam: 0.8, phi_deg: 0.0 },
            "draft",
            "llm",
            None,
        );
        let mut repeat_payload = adjust_payload("L1", "向右移动");
        repeat_payload["repeat"] = json!("R2");
        let err = repeat_env
            .manager
            .start_job(&repeat_payload, None)
            .unwrap_err();
        assert_eq!(err.status_code(), 400);
        assert!(err.message().contains("仅支持微调"), "{err}");

        // None of the rejected starts created a job.
        assert!(manager.list_jobs(None, 50).is_empty());
        assert!(empty_env.manager.list_jobs(None, 50).is_empty());
        assert!(repeat_env.manager.list_jobs(None, 50).is_empty());
    }

    #[tokio::test]
    async fn adjust_annotation_repeat_scope_reads_and_writes_repeat_only() {
        let provider = make_job(vec![
            tool_call("ctx", "get_frame_context", json!({})),
            tool_call(
                "a1",
                "adjust_candidate",
                json!({
                    "candidate": {
                        "vertebra": "L1", "cx": 72, "cy": 52, "lam": 0.8, "phi_deg": 0,
                        "sign": 1, "template_version": 1,
                        "template_source": "高剂量X线/R01.jpg"
                    },
                    "dx": 4, "dy": 0
                }),
            ),
            tool_call(
                "s1",
                "save_draft",
                json!({
                    "vertebra": "L1", "cx": 76, "cy": 52, "lam": 0.8, "phi_deg": 0,
                    "sign": 1, "template_version": 1,
                    "template_source": "高剂量X线/R01.jpg"
                }),
            ),
        ]);
        let env = fixture(provider.clone());
        seed_measurement_for(
            &env,
            "L1",
            &Transform { cx: 66.0, cy: 46.0, lam: 0.9, phi_deg: 0.0 },
            "confirmed",
            "human",
            None,
        );
        seed_measurement_for(
            &env,
            "L1",
            &Transform { cx: 72.0, cy: 52.0, lam: 0.8, phi_deg: 0.0 },
            "draft",
            "llm",
            Some("R2"),
        );
        let mut payload = adjust_payload("L1", "向右移动");
        payload["repeat"] = json!("R2");
        let job = start(&env.manager, payload);
        assert_eq!(job["repeat"], "R2");
        let done = wait_job(&env.manager, job["id"].as_str().unwrap()).await;
        assert_eq!(done["status"], "completed", "{done}");

        let calls = provider.calls.lock().unwrap();
        let prompt = calls[0][1]["content"].as_str().unwrap();
        assert!(prompt.contains("Scope: blind repeat 'R2'"), "{prompt}");
        // The context tool result must reflect the repeat annotation only.
        let context_tool = calls[1]
            .iter()
            .rev()
            .find(|message| message["role"] == "tool" && message["name"] == "get_frame_context")
            .expect("context tool message");
        let context_text = context_tool["content"].as_str().unwrap();
        assert!(context_text.contains("\"blind_repeat\":\"R2\""), "{context_text}");
        assert!(context_text.contains("72"), "{context_text}");
        assert!(!context_text.contains("\"cx\":66"), "{context_text}");

        let store = SubjectStore::new(&env.subject_root).unwrap();
        let repeat_frame = store.load_repeat(&env.image_path, "R2", 160, 120).unwrap();
        let repeat_l1 = repeat_frame.vertebrae["L1"].transform.as_ref().unwrap();
        assert!((repeat_l1.cx - 76.0).abs() < 1e-6);
        assert_eq!(repeat_frame.vertebrae["L1"].review_state, "draft");
        assert_eq!(repeat_frame.vertebrae["L1"].source, "llm");
        let primary = store.load_frame(&env.image_path, 160, 120);
        let primary_l1 = primary.vertebrae["L1"].transform.as_ref().unwrap();
        assert!((primary_l1.cx - 66.0).abs() < 1e-6);
        assert_eq!(primary.vertebrae["L1"].review_state, "confirmed");
        assert_eq!(primary.vertebrae["L1"].source, "human");

        let history = env.history_calls.lock().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].1, "Agent：调整 L1 草稿");
        assert!(history[0].2[0].0.to_string_lossy().contains("repeats"));
    }

}
