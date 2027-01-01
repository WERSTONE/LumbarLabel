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
#[path = "manager_tests.rs"]
mod tests;
