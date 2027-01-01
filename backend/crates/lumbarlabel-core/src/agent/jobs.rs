//! In-memory job state and event log for the annotation agent.
//!
//! Mirrors ``src/lumbarlabel/core/agent/jobs.py`` with thread-safe interior
//! state so the job can be shared across the manager worker, HTTP handlers and
//! provider cancellation without a global lock.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Number, Value};
use tokio_util::sync::CancellationToken;

use crate::json_util::{json_f64, py_int, py_truthy};

const MAX_EVENTS: usize = 120;
/// Number of recent preview snapshots retained for timeline thumbnails.
const MAX_PREVIEW_HISTORY: usize = 32;

/// Current Unix timestamp in seconds as ``f64`` (matches Python ``time.time()``).
pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentEvent {
    pub seq: u64,
    /// Revision of the last status/detail update (used for incremental polling).
    pub updated_seq: u64,
    pub kind: String,
    pub name: String,
    pub title: String,
    pub detail: String,
    pub status: String,
    pub time: f64,
    /// Structured action payload used by the frontend process timeline and
    /// canvas ghost overlay. `None` for legacy/status-only events.
    pub data: Option<Value>,
}

impl AgentEvent {
    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("seq".to_string(), Value::Number(Number::from(self.seq)));
        map.insert(
            "updated_seq".to_string(),
            Value::Number(Number::from(self.updated_seq)),
        );
        map.insert("kind".to_string(), Value::String(self.kind.clone()));
        map.insert("name".to_string(), Value::String(self.name.clone()));
        map.insert("title".to_string(), Value::String(self.title.clone()));
        map.insert("detail".to_string(), Value::String(self.detail.clone()));
        map.insert("status".to_string(), Value::String(self.status.clone()));
        map.insert("time".to_string(), json_f64(self.time));
        if let Some(data) = &self.data {
            map.insert("data".to_string(), data.clone());
        }
        Value::Object(map)
    }
}

fn default_result() -> Map<String, Value> {
    let mut usage = Map::new();
    for key in ["prompt_tokens", "completion_tokens", "total_tokens"] {
        usage.insert(key.to_string(), Value::Number(Number::from(0)));
    }
    let mut result = Map::new();
    result.insert("drafts".to_string(), Value::Array(Vec::new()));
    result.insert("missing".to_string(), Value::Array(Vec::new()));
    result.insert("warnings".to_string(), Value::Array(Vec::new()));
    result.insert("message".to_string(), Value::String(String::new()));
    result.insert("usage".to_string(), Value::Object(usage));
    result.insert("history_recorded".to_string(), Value::Bool(false));
    result.insert("history_label".to_string(), Value::Null);
    result.insert("frames".to_string(), Value::Array(Vec::new()));
    result.insert("model_rounds".to_string(), Value::Array(Vec::new()));
    result
}

#[derive(Debug)]
struct JobState {
    status: String,
    started_at: Option<f64>,
    finished_at: Option<f64>,
    step: i32,
    events: VecDeque<AgentEvent>,
    result: Map<String, Value>,
    error: Option<String>,
    cancel_requested: bool,
    paused: bool,
    /// True while a pause request has been recorded but the worker has not
    /// yet reached and entered `wait_while_paused`.
    pause_pending: bool,
    step_limit_reached: bool,
    preview_bytes: Option<Vec<u8>>,
    /// Recent preview snapshots keyed by preview_version so the process
    /// timeline can show the exact image each visual step saw.
    preview_history: VecDeque<(u64, Vec<u8>)>,
    preview_version: u64,
    seq: u64,
}

#[derive(Debug)]
pub struct AgentJob {
    pub id: String,
    pub subject: String,
    pub series: String,
    pub frame: String,
    pub repeat: Option<String>,
    pub task: String,
    pub vertebra: Option<String>,
    /// Optional user instruction for local annotation adjustment tasks.
    pub instruction: Option<String>,
    pub created_at: f64,
    pub max_steps: i32,
    pub frame_count: usize,
    pub subject_root: Option<PathBuf>,
    pub request_payload: Value,
    pub retry_of: Option<String>,
    pub target_frames: Vec<String>,
    state: Mutex<JobState>,
    cancel_token: CancellationToken,
}

impl AgentJob {
    /// Construct a queued job matching the Python ``AgentJob`` constructor
    /// order (id, subject, series, frame, repeat, task, vertebra, created_at,
    /// max_steps). Optional fields can be set via the ``with_*`` builders.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: impl Into<String>,
        subject: impl Into<String>,
        series: impl Into<String>,
        frame: impl Into<String>,
        repeat: Option<&str>,
        task: impl Into<String>,
        vertebra: Option<&str>,
        created_at: f64,
        max_steps: i32,
    ) -> Self {
        Self {
            id: id.into(),
            subject: subject.into(),
            series: series.into(),
            frame: frame.into(),
            repeat: repeat.map(str::to_string),
            task: task.into(),
            vertebra: vertebra.map(str::to_string),
            instruction: None,
            created_at,
            max_steps,
            frame_count: 1,
            subject_root: None,
            request_payload: Value::Object(Map::new()),
            retry_of: None,
            target_frames: Vec::new(),
            state: Mutex::new(JobState {
                status: "queued".to_string(),
                started_at: None,
                finished_at: None,
                step: 0,
                events: VecDeque::new(),
                result: default_result(),
                error: None,
                cancel_requested: false,
                paused: false,
                pause_pending: false,
                step_limit_reached: false,
                preview_bytes: None,
                preview_history: VecDeque::new(),
                preview_version: 0,
                seq: 0,
            }),
            cancel_token: CancellationToken::new(),
        }
    }

    pub fn with_frame_count(mut self, frame_count: usize) -> Self {
        self.frame_count = frame_count;
        self
    }

    pub fn with_target_frames(mut self, frames: Vec<String>) -> Self {
        self.target_frames = frames;
        self
    }

    pub fn with_subject_root(mut self, root: Option<PathBuf>) -> Self {
        self.subject_root = root;
        self
    }

    pub fn with_request_payload(mut self, payload: Value) -> Self {
        self.request_payload = payload;
        self
    }

    pub fn with_retry_of(mut self, retry_of: Option<String>) -> Self {
        self.retry_of = retry_of;
        self
    }

    pub fn with_instruction(mut self, instruction: Option<String>) -> Self {
        self.instruction = instruction;
        self
    }

    pub fn with_status(self, status: &str) -> Self {
        self.set_status(status);
        self
    }

    pub fn with_finished_at(self, finished_at: Option<f64>) -> Self {
        self.set_finished_at(finished_at);
        self
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, JobState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    // -- cancellation --------------------------------------------------------

    /// Cloneable cancellation token for the provider/network layer.
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel_token.clone()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel_token.is_cancelled()
    }

    pub fn cancel_requested(&self) -> bool {
        let state = self.lock_state();
        state.cancel_requested || self.cancel_token.is_cancelled()
    }

    /// Mirror ``AgentManager.cancel_job``: request cancellation for a queued or
    /// running job, immediately terminating a queued job. Terminal jobs are an
    /// idempotent no-op. Returns whether the job was active.
    pub fn cancel(&self, now: f64) -> bool {
        let mut state = self.lock_state();
        if state.status != "queued" && state.status != "running" {
            return false;
        }
        state.cancel_requested = true;
        state.paused = false;
        state.pause_pending = false;
        self.cancel_token.cancel();
        if state.status == "queued" {
            state.status = "cancelled".to_string();
            state.finished_at = Some(now);
            state.error = Some("已取消".to_string());
        }
        true
    }

    // -- lifecycle -----------------------------------------------------------

    pub fn status(&self) -> String {
        self.lock_state().status.clone()
    }

    pub fn is_active(&self) -> bool {
        let state = self.lock_state();
        state.status == "queued" || state.status == "running"
    }

    pub fn is_paused(&self) -> bool {
        self.lock_state().paused
    }

    /// True when a pause has been requested but the worker has not yet
    /// reached the pause boundary and entered its waiting loop.
    pub fn is_pause_pending(&self) -> bool {
        self.lock_state().pause_pending
    }

    /// Request a cooperative pause for an active job. The worker stops at the
    /// next provider/tool boundary; human edits remain possible meanwhile.
    pub fn pause(&self) -> bool {
        let mut state = self.lock_state();
        if (state.status != "queued" && state.status != "running")
            || state.cancel_requested
            || self.cancel_token.is_cancelled()
        {
            return false;
        }
        if !state.paused {
            state.paused = true;
            state.pause_pending = true;
        }
        true
    }

    /// Mark that the worker has reached the pause boundary and is actually
    /// waiting (or about to wait) while paused. Idempotent and ignored when
    /// the job is no longer paused.
    pub fn mark_pause_settled(&self) -> bool {
        let mut state = self.lock_state();
        if state.paused && !state.cancel_requested && !self.cancel_token.is_cancelled() {
            let changed = state.pause_pending;
            state.pause_pending = false;
            return changed;
        }
        false
    }

    pub fn resume(&self) -> bool {
        let mut state = self.lock_state();
        if (state.status != "queued" && state.status != "running")
            || state.cancel_requested
        {
            return false;
        }
        state.paused = false;
        state.pause_pending = false;
        true
    }

    pub fn set_status(&self, status: &str) {
        self.lock_state().status = status.to_string();
    }

    pub fn started_at(&self) -> Option<f64> {
        self.lock_state().started_at
    }

    pub fn finished_at(&self) -> Option<f64> {
        self.lock_state().finished_at
    }

    pub fn set_started_at(&self, value: Option<f64>) {
        self.lock_state().started_at = value;
    }

    pub fn set_finished_at(&self, value: Option<f64>) {
        self.lock_state().finished_at = value;
    }

    pub fn error(&self) -> Option<String> {
        self.lock_state().error.clone()
    }

    pub fn set_error(&self, error: Option<&str>) {
        self.lock_state().error = error.map(str::to_string);
    }

    /// Transition a queued job to running. If cancellation was already
    /// requested, mark it cancelled instead and return false (mirrors Python
    /// ``_run_job``).
    pub fn mark_running(&self, now: f64) -> bool {
        let mut state = self.lock_state();
        if self.cancel_token.is_cancelled() || state.cancel_requested {
            state.cancel_requested = true;
            state.paused = false;
            state.pause_pending = false;
            state.status = "cancelled".to_string();
            state.finished_at = Some(now);
            state.error = Some("已取消".to_string());
            return false;
        }
        state.status = "running".to_string();
        state.started_at = Some(now);
        true
    }

    /// Finalize the job status, finish timestamp and user-safe error.
    pub fn finish(&self, status: &str, error: Option<&str>, now: f64) {
        let mut state = self.lock_state();
        state.status = status.to_string();
        state.finished_at = Some(now);
        state.error = error.map(str::to_string);
        state.paused = false;
        state.pause_pending = false;
    }

    pub fn step(&self) -> i32 {
        self.lock_state().step
    }

    pub fn set_step(&self, step: i32) {
        self.lock_state().step = step;
    }

    pub fn increment_step(&self) -> i32 {
        let mut state = self.lock_state();
        state.step += 1;
        state.step
    }

    pub fn step_limit_reached(&self) -> bool {
        self.lock_state().step_limit_reached
    }

    pub fn set_step_limit_reached(&self, reached: bool) {
        self.lock_state().step_limit_reached = reached;
    }

    // -- events --------------------------------------------------------------

    pub fn add_event(&self, kind: &str, title: &str) -> AgentEvent {
        self.add_event_with(kind, title, "", "", "done")
    }

    /// Append an event (matching Python ``add_event(kind, title, *, name,
    /// detail, status)``). Returns the stored event so callers can later update
    /// it with ``update_event(event.seq, ...)``.
    pub fn add_event_with(
        &self,
        kind: &str,
        title: &str,
        name: &str,
        detail: &str,
        status: &str,
    ) -> AgentEvent {
        self.add_event_full(kind, title, name, detail, status, None)
    }

    pub fn add_event_full(
        &self,
        kind: &str,
        title: &str,
        name: &str,
        detail: &str,
        status: &str,
        data: Option<Value>,
    ) -> AgentEvent {
        let mut state = self.lock_state();
        state.seq += 1;
        let event = AgentEvent {
            seq: state.seq,
            updated_seq: state.seq,
            kind: kind.to_string(),
            name: name.to_string(),
            title: title.to_string(),
            detail: detail.to_string(),
            status: status.to_string(),
            time: now_secs(),
            data,
        };
        state.events.push_back(event.clone());
        while state.events.len() > MAX_EVENTS {
            state.events.pop_front();
        }
        event
    }

    pub fn update_event(
        &self,
        seq: u64,
        status: Option<&str>,
        detail: Option<&str>,
    ) {
        self.update_event_with_data(seq, status, detail, None);
    }

    pub fn update_event_with_data(
        &self,
        seq: u64,
        status: Option<&str>,
        detail: Option<&str>,
        data: Option<Value>,
    ) {
        let mut state = self.lock_state();
        let Some(position) = state
            .events
            .iter()
            .rposition(|event| event.seq == seq)
        else {
            return;
        };
        let revision = state.seq.saturating_add(1);
        state.seq = revision;
        let event = &mut state.events[position];
        if let Some(status) = status {
            event.status = status.to_string();
        }
        if let Some(detail) = detail {
            event.detail = detail.to_string();
        }
        if let Some(data) = data {
            event.data = Some(data);
        }
        event.updated_seq = revision;
    }

    pub fn seq(&self) -> u64 {
        self.lock_state().seq
    }

    pub fn events(&self) -> Vec<AgentEvent> {
        self.lock_state().events.iter().cloned().collect()
    }

    pub fn event_count(&self) -> usize {
        self.lock_state().events.len()
    }

    // -- result --------------------------------------------------------------

    pub fn update_result<F: FnOnce(&mut Map<String, Value>)>(&self, updater: F) {
        let mut state = self.lock_state();
        updater(&mut state.result);
    }

    /// Normalized clone of the result payload.
    pub fn result_value(&self) -> Value {
        let state = self.lock_state();
        normalize_result(&state.result)
    }

    pub fn add_warning(&self, message: &str) {
        let text = message.trim();
        if text.is_empty() {
            return;
        }
        let mut state = self.lock_state();
        let entry = state
            .result
            .entry("warnings".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(items) = entry {
            let value = Value::String(text.to_string());
            if !items.contains(&value) {
                items.push(value);
            }
        }
    }

    pub fn add_usage(&self, usage: &Value) {
        let prompt = usage
            .get("prompt_tokens")
            .and_then(|value| py_int(value).ok())
            .unwrap_or(0);
        let completion = usage
            .get("completion_tokens")
            .and_then(|value| py_int(value).ok())
            .unwrap_or(0);
        let total = usage
            .get("total_tokens")
            .and_then(|value| py_int(value).ok())
            .unwrap_or(0);
        self.add_usage_counts(prompt, completion, total);
    }

    pub fn add_usage_counts(
        &self,
        prompt_tokens: i64,
        completion_tokens: i64,
        total_tokens: i64,
    ) {
        let mut state = self.lock_state();
        let entry = state
            .result
            .entry("usage".to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(usage) = entry {
            let current = |key: &str| -> i64 {
                usage
                    .get(key)
                    .and_then(|value| py_int(value).ok())
                    .unwrap_or(0)
            };
            let prompt = current("prompt_tokens") + prompt_tokens;
            let completion = current("completion_tokens") + completion_tokens;
            let total = current("total_tokens") + total_tokens;
            usage.insert(
                "prompt_tokens".to_string(),
                Value::Number(Number::from(prompt)),
            );
            usage.insert(
                "completion_tokens".to_string(),
                Value::Number(Number::from(completion)),
            );
            usage.insert(
                "total_tokens".to_string(),
                Value::Number(Number::from(total)),
            );
        }
    }

    /// Cumulative total token usage for budget checks. Uses the reported
    /// `total_tokens` when present, otherwise falls back to prompt+completion.
    pub fn total_tokens_used(&self) -> i64 {
        let state = self.lock_state();
        let usage = state
            .result
            .get("usage")
            .and_then(Value::as_object);
        let read = |key: &str| -> i64 {
            usage
                .and_then(|map| map.get(key))
                .and_then(|value| py_int(value).ok())
                .unwrap_or(0)
        };
        let total = read("total_tokens");
        if total > 0 {
            total
        } else {
            read("prompt_tokens") + read("completion_tokens")
        }
    }

    pub fn set_drafts(&self, drafts: Vec<Value>) {
        self.update_result(|result| {
            result.insert("drafts".to_string(), Value::Array(drafts));
        });
    }

    pub fn set_missing(&self, missing: Vec<Value>) {
        self.update_result(|result| {
            result.insert("missing".to_string(), Value::Array(missing));
        });
    }

    pub fn set_frames(&self, frames: Vec<Value>) {
        self.update_result(|result| {
            result.insert("frames".to_string(), Value::Array(frames));
        });
    }

    pub fn set_message(&self, message: &str) {
        self.update_result(|result| {
            result.insert(
                "message".to_string(),
                Value::String(message.to_string()),
            );
        });
    }

    pub fn set_history(&self, recorded: bool, label: Option<&str>) {
        self.update_result(|result| {
            result.insert(
                "history_recorded".to_string(),
                Value::Bool(recorded),
            );
            result.insert(
                "history_label".to_string(),
                label
                    .map(|value| Value::String(value.to_string()))
                    .unwrap_or(Value::Null),
            );
        });
    }

    pub fn warnings(&self) -> Vec<String> {
        let state = self.lock_state();
        match state.result.get("warnings") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        }
    }

    // -- preview -------------------------------------------------------------

    /// Store the latest preview image bytes and bump ``preview_version``.
    /// Empty/``None`` data is ignored, matching Python ``set_preview``.
    pub fn set_preview(&self, data: Option<Vec<u8>>) {
        let Some(bytes) = data else {
            return;
        };
        if bytes.is_empty() {
            return;
        }
        let mut state = self.lock_state();
        let version = state.preview_version + 1;
        state.preview_bytes = Some(bytes.clone());
        state.preview_version = version;
        state.preview_history.push_back((version, bytes));
        while state.preview_history.len() > MAX_PREVIEW_HISTORY {
            state.preview_history.pop_front();
        }
    }

    pub fn preview_bytes(&self) -> Option<Vec<u8>> {
        self.lock_state().preview_bytes.clone()
    }

    /// Fetch a specific preview snapshot by version, or the latest when
    /// `version` is None. Returns None when that version is unavailable.
    pub fn preview_bytes_version(&self, version: Option<u64>) -> Option<Vec<u8>> {
        let state = self.lock_state();
        match version {
            None => state.preview_bytes.clone(),
            Some(version) => state
                .preview_history
                .iter()
                .find(|(entry_version, _)| *entry_version == version)
                .map(|(_, bytes)| bytes.clone()),
        }
    }

    pub fn preview_version(&self) -> u64 {
        self.lock_state().preview_version
    }

    pub fn has_preview(&self) -> bool {
        let state = self.lock_state();
        state
            .preview_bytes
            .as_ref()
            .map(|bytes| !bytes.is_empty())
            .unwrap_or(false)
    }

    // -- snapshot ------------------------------------------------------------

    /// Snapshot JSON matching Python ``AgentJob.snapshot(after=0)`` and the
    /// frontend ``AgentJobSnapshot`` shape. Only events with ``seq > after``
    /// are included.
    pub fn snapshot(&self, after: u64) -> Value {
        let state = self.lock_state();
        let events: Vec<Value> = state
            .events
            .iter()
            .filter(|event| event.seq > after || event.updated_seq > after)
            .map(AgentEvent::to_value)
            .collect();
        let progress = if matches!(
            state.status.as_str(),
            "completed" | "failed" | "cancelled"
        ) {
            1.0
        } else {
            let max_steps = self.max_steps.max(1) as f64;
            (0.05f64).max(((state.step as f64) / max_steps).min(0.95f64))
        };
        let mut payload = Map::new();
        payload.insert("id".to_string(), Value::String(self.id.clone()));
        payload.insert(
            "subject".to_string(),
            Value::String(self.subject.clone()),
        );
        payload.insert(
            "series".to_string(),
            Value::String(self.series.clone()),
        );
        payload.insert("frame".to_string(), Value::String(self.frame.clone()));
        payload.insert(
            "repeat".to_string(),
            self.repeat
                .as_ref()
                .map(|value| Value::String(value.clone()))
                .unwrap_or(Value::Null),
        );
        payload.insert("task".to_string(), Value::String(self.task.clone()));
        payload.insert(
            "vertebra".to_string(),
            self.vertebra
                .as_ref()
                .map(|value| Value::String(value.clone()))
                .unwrap_or(Value::Null),
        );
        payload.insert(
            "instruction".to_string(),
            self.instruction
                .as_ref()
                .map(|value| Value::String(value.clone()))
                .unwrap_or(Value::Null),
        );
        payload.insert(
            "frame_count".to_string(),
            Value::Number(Number::from(self.frame_count as u64)),
        );
        payload.insert(
            "retry_of".to_string(),
            self.retry_of
                .as_ref()
                .map(|value| Value::String(value.clone()))
                .unwrap_or(Value::Null),
        );
        payload.insert(
            "target_frames".to_string(),
            Value::Array(
                self.target_frames
                    .iter()
                    .map(|frame| Value::String(frame.clone()))
                    .collect(),
            ),
        );
        payload.insert(
            "status".to_string(),
            Value::String(state.status.clone()),
        );
        payload.insert(
            "created_at".to_string(),
            json_f64(self.created_at),
        );
        payload.insert(
            "started_at".to_string(),
            state
                .started_at
                .map(json_f64)
                .unwrap_or(Value::Null),
        );
        payload.insert(
            "finished_at".to_string(),
            state
                .finished_at
                .map(json_f64)
                .unwrap_or(Value::Null),
        );
        payload.insert(
            "step".to_string(),
            Value::Number(Number::from(state.step)),
        );
        payload.insert(
            "max_steps".to_string(),
            Value::Number(Number::from(self.max_steps)),
        );
        payload.insert(
            "step_limit_reached".to_string(),
            Value::Bool(state.step_limit_reached),
        );
        payload.insert(
            "cancel_requested".to_string(),
            Value::Bool(
                state.cancel_requested || self.cancel_token.is_cancelled(),
            ),
        );
        payload.insert("paused".to_string(), Value::Bool(state.paused));
        payload.insert(
            "pause_pending".to_string(),
            Value::Bool(state.pause_pending),
        );
        payload.insert("progress".to_string(), json_f64(progress));
        payload.insert("events".to_string(), Value::Array(events));
        payload.insert(
            "next_seq".to_string(),
            Value::Number(Number::from(state.seq)),
        );
        payload.insert(
            "result".to_string(),
            normalize_result(&state.result),
        );
        payload.insert(
            "error".to_string(),
            state
                .error
                .as_ref()
                .map(|value| Value::String(value.clone()))
                .unwrap_or(Value::Null),
        );
        payload.insert(
            "preview_version".to_string(),
            Value::Number(Number::from(state.preview_version)),
        );
        let has_preview = state
            .preview_bytes
            .as_ref()
            .map(|bytes| !bytes.is_empty())
            .unwrap_or(false);
        payload.insert("has_preview".to_string(), Value::Bool(has_preview));
        Value::Object(payload)
    }

    pub fn to_value(&self) -> Value {
        self.snapshot(0)
    }
}

fn normalize_result(result: &Map<String, Value>) -> Value {
    let mut out = result.clone();
    for key in ["drafts", "missing", "frames", "model_rounds"] {
        let items = match out.get(key) {
            Some(Value::Array(items)) => items.clone(),
            _ => Vec::new(),
        };
        out.insert(key.to_string(), Value::Array(items));
    }
    let warnings = match out.get("warnings") {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    out.insert("warnings".to_string(), Value::Array(warnings));
    let usage = match out.get("usage") {
        Some(Value::Object(usage)) => Value::Object(usage.clone()),
        _ => Value::Object(Map::new()),
    };
    out.insert("usage".to_string(), usage);
    // Keep the Python default keys present even if a caller replaced result.
    out.entry("message".to_string())
        .or_insert_with(|| Value::String(String::new()));
    out.entry("history_recorded".to_string())
        .or_insert(Value::Bool(false));
    out.entry("history_label".to_string()).or_insert(Value::Null);
    Value::Object(out)
}

/// Convenience helper used by manager code to compute track-frame progress
/// values without duplicating Python's tristate logic.
pub fn progress_for(status: &str, step: i32, max_steps: i32) -> f64 {
    if matches!(status, "completed" | "failed" | "cancelled") {
        1.0
    } else {
        let max_steps = max_steps.max(1) as f64;
        (0.05f64).max(((step as f64) / max_steps).min(0.95f64))
    }
}

/// Python-truthy helper re-exported for callers handling raw request payloads.
pub fn truthy(value: &Value) -> bool {
    py_truthy(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_job() -> AgentJob {
        AgentJob::new(
            "agent_1",
            "0001",
            "高剂量X线",
            "R01.jpg",
            None,
            "annotate_vertebra",
            Some("L1"),
            1000.0,
            12,
        )
    }

    #[test]
    fn new_job_snapshot_has_frontend_keys_and_defaults() {
        let job = make_job().with_frame_count(2).with_target_frames(vec![
            "R02.jpg".to_string(),
            "R03.jpg".to_string(),
        ]);
        let snapshot = job.to_value();
        for key in [
            "id",
            "subject",
            "series",
            "frame",
            "repeat",
            "task",
            "vertebra",
            "instruction",
            "frame_count",
            "retry_of",
            "target_frames",
            "status",
            "created_at",
            "started_at",
            "finished_at",
            "step",
            "max_steps",
            "step_limit_reached",
            "cancel_requested",
            "paused",
            "pause_pending",
            "progress",
            "events",
            "next_seq",
            "result",
            "error",
            "preview_version",
            "has_preview",
        ] {
            assert!(snapshot.get(key).is_some(), "missing snapshot key {key}");
        }
        assert_eq!(snapshot["id"], "agent_1");
        assert_eq!(snapshot["repeat"], Value::Null);
        assert_eq!(snapshot["vertebra"], "L1");
        assert_eq!(snapshot["instruction"], Value::Null);
        let with_instruction = job.with_instruction(Some("向右移动".to_string()));
        assert_eq!(with_instruction.to_value()["instruction"], "向右移动");
        assert_eq!(snapshot["status"], "queued");
        assert_eq!(snapshot["frame_count"], 2);
        assert_eq!(snapshot["target_frames"], json!(["R02.jpg", "R03.jpg"]));
        assert_eq!(snapshot["step"], 0);
        assert_eq!(snapshot["max_steps"], 12);
        assert_eq!(snapshot["step_limit_reached"], false);
        assert_eq!(snapshot["cancel_requested"], false);
        assert_eq!(snapshot["paused"], false);
        assert_eq!(snapshot["pause_pending"], false);
        assert_eq!(snapshot["progress"], json!(0.05));
        assert_eq!(snapshot["events"], json!([]));
        assert_eq!(snapshot["next_seq"], 0);
        assert_eq!(snapshot["error"], Value::Null);
        assert_eq!(snapshot["preview_version"], 0);
        assert_eq!(snapshot["has_preview"], false);
        let result = &snapshot["result"];
        assert_eq!(result["drafts"], json!([]));
        assert_eq!(result["missing"], json!([]));
        assert_eq!(result["warnings"], json!([]));
        assert_eq!(result["message"], "");
        assert_eq!(result["usage"]["prompt_tokens"], 0);
        assert_eq!(result["usage"]["completion_tokens"], 0);
        assert_eq!(result["usage"]["total_tokens"], 0);
        assert_eq!(result["history_recorded"], false);
        assert_eq!(result["history_label"], Value::Null);
        assert_eq!(result["frames"], json!([]));
    }

    #[test]
    fn events_append_update_filter_and_cap() {
        let job = make_job();
        let first = job.add_event_with("tool", "渲染候选", "render_vertebra", "", "running");
        assert_eq!(first.seq, 1);
        assert_eq!(first.kind, "tool");
        assert_eq!(first.status, "running");
        job.update_event(first.seq, Some("done"), Some("L1"));
        let events = job.events();
        assert_eq!(events[0].status, "done");
        assert_eq!(events[0].detail, "L1");
        // Updating an event advances the revision counter so incremental
        // clients polling with after=1 receive the updated event again.
        assert_eq!(events[0].updated_seq, 2);
        let updated_snap = job.snapshot(1);
        assert_eq!(updated_snap["next_seq"], 2);
        let updated_events = updated_snap["events"].as_array().unwrap();
        assert_eq!(updated_events.len(), 1);
        assert_eq!(updated_events[0]["seq"], 1);
        assert_eq!(updated_events[0]["status"], "done");

        let second = job.add_event("status", "开始");
        assert_eq!(second.seq, 3);
        let snap = job.snapshot(2);
        assert_eq!(snap["next_seq"], 3);
        let filtered = snap["events"].as_array().unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0]["seq"], 3);
        assert_eq!(filtered[0]["kind"], "status");
        assert_eq!(filtered[0]["title"], "开始");
        assert_eq!(filtered[0]["name"], "");
        assert_eq!(filtered[0]["detail"], "");
        assert_eq!(filtered[0]["status"], "done");
        assert!(filtered[0]["time"].as_f64().unwrap() > 0.0);
        let all = job.snapshot(0);
        assert_eq!(all["events"].as_array().unwrap().len(), 2);

        for index in 0..130 {
            job.add_event("tool", &format!("e{index}"));
        }
        let events = job.events();
        assert_eq!(events.len(), 120);
        assert_eq!(events.first().unwrap().seq, 14);
        assert_eq!(events.last().unwrap().seq, 133);
        assert_eq!(job.seq(), 133);
    }

    #[test]
    fn warnings_dedupe_and_result_mutation() {
        let job = make_job();
        job.add_warning("  已达到最大步骤上限  ");
        job.add_warning("已达到最大步骤上限");
        job.add_warning("   ");
        job.add_warning("其他警告");
        assert_eq!(
            job.warnings(),
            vec!["已达到最大步骤上限".to_string(), "其他警告".to_string()]
        );
        job.set_drafts(vec![json!({"vertebra":"L1","frame":"R01.jpg"})]);
        job.set_missing(vec![json!({"vertebra":"L2"})]);
        job.set_frames(vec![json!({"frame":"R02.jpg"})]);
        job.set_message("完成");
        job.set_history(true, Some("Agent：L1 草稿"));
        let snap = job.to_value();
        assert_eq!(snap["result"]["drafts"][0]["vertebra"], "L1");
        assert_eq!(snap["result"]["missing"][0]["vertebra"], "L2");
        assert_eq!(snap["result"]["frames"][0]["frame"], "R02.jpg");
        assert_eq!(snap["result"]["message"], "完成");
        assert_eq!(snap["result"]["history_recorded"], true);
        assert_eq!(snap["result"]["history_label"], "Agent：L1 草稿");
    }

    #[test]
    fn usage_and_preview_updates() {
        let job = make_job();
        job.set_preview(None);
        job.set_preview(Some(Vec::new()));
        assert_eq!(job.preview_version(), 0);
        assert!(!job.has_preview());
        assert!(job.preview_bytes().is_none());

        job.set_preview(Some(vec![1, 2, 3]));
        assert_eq!(job.preview_version(), 1);
        assert!(job.has_preview());
        assert_eq!(job.preview_bytes(), Some(vec![1, 2, 3]));

        job.set_preview(Some(vec![4, 5]));
        assert_eq!(job.preview_version(), 2);
        assert_eq!(job.preview_bytes(), Some(vec![4, 5]));
        let snap = job.to_value();
        assert_eq!(snap["preview_version"], 2);
        assert_eq!(snap["has_preview"], true);

        job.add_usage(&json!({"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}));
        job.add_usage_counts(1, 2, 3);
        let snap = job.to_value();
        assert_eq!(snap["result"]["usage"]["prompt_tokens"], 11);
        assert_eq!(snap["result"]["usage"]["completion_tokens"], 7);
        assert_eq!(snap["result"]["usage"]["total_tokens"], 18);
    }

    #[test]
    fn lifecycle_progress_step_and_cancel_semantics() {
        let job = make_job();
        assert!(job.mark_running(1001.0));
        assert_eq!(job.status(), "running");
        assert_eq!(job.started_at(), Some(1001.0));
        assert_eq!(job.increment_step(), 1);
        assert_eq!(job.step(), 1);
        let snap = job.to_value();
        assert_eq!(snap["progress"], json!(1.0 / 12.0));
        assert_eq!(snap["status"], "running");

        // Running cancellation is a request; terminal state is set by finish.
        assert!(job.cancel(1002.0));
        assert!(job.cancel_requested());
        assert!(job.is_cancelled());
        assert_eq!(job.status(), "running");
        job.finish("cancelled", Some("已取消"), 1003.0);
        assert_eq!(job.status(), "cancelled");
        assert_eq!(job.finished_at(), Some(1003.0));
        assert_eq!(job.error().as_deref(), Some("已取消"));
        let snap = job.to_value();
        assert_eq!(snap["progress"], json!(1.0));
        assert_eq!(snap["cancel_requested"], true);
        // Terminal cancel is an idempotent no-op.
        assert!(!job.cancel(1004.0));
        assert_eq!(job.finished_at(), Some(1003.0));
    }

    #[test]
    fn queued_cancel_sets_cancelled_and_mark_running_refuses() {
        let job = make_job();
        assert!(job.cancel(2000.0));
        assert_eq!(job.status(), "cancelled");
        assert_eq!(job.finished_at(), Some(2000.0));
        assert_eq!(job.error().as_deref(), Some("已取消"));
        assert!(job.cancel_requested());
        let snap = job.to_value();
        assert_eq!(snap["status"], "cancelled");
        assert_eq!(snap["error"], "已取消");
        assert_eq!(snap["progress"], json!(1.0));
        assert!(!job.mark_running(2001.0));
        assert_eq!(job.status(), "cancelled");
    }

    #[test]
    fn failed_or_completed_job_progress_and_step_limit() {
        let job = make_job();
        job.set_step(12);
        job.set_step_limit_reached(true);
        job.finish("completed", None, 3000.0);
        let snap = job.to_value();
        assert_eq!(snap["progress"], json!(1.0));
        assert_eq!(snap["step_limit_reached"], true);
        assert_eq!(snap["finished_at"], json!(3000.0));
        assert_eq!(progress_for("running", 6, 12), 0.5);
        assert_eq!(progress_for("queued", 0, 0), 0.05);
        assert_eq!(progress_for("failed", 0, 12), 1.0);
    }

    #[test]
    fn cancel_token_wakes_cancelled_future() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let job = std::sync::Arc::new(make_job());
            let token = job.cancel_token();
            let waiter = {
                let token = token.clone();
                tokio::spawn(async move {
                    token.cancelled().await;
                    true
                })
            };
            tokio::task::yield_now().await;
            assert!(job.cancel(4000.0));
            assert!(token.is_cancelled());
            assert!(waiter.await.unwrap());
        });
    }
    #[test]
    fn pause_resume_and_event_data_are_snapshotted() {
        let job = make_job();
        assert!(!job.is_paused());
        assert!(!job.is_pause_pending());
        assert!(job.pause());
        assert!(job.is_paused());
        assert!(job.is_pause_pending());
        assert_eq!(job.to_value()["paused"], true);
        assert_eq!(job.to_value()["pause_pending"], true);
        // Repeating pause while already pending keeps the pending flag set.
        assert!(job.pause());
        assert!(job.is_pause_pending());
        // Worker reaches the boundary: paused stays true, pending clears.
        assert!(job.mark_pause_settled());
        assert!(job.is_paused());
        assert!(!job.is_pause_pending());
        assert_eq!(job.to_value()["paused"], true);
        assert_eq!(job.to_value()["pause_pending"], false);
        // Repeating pause on a settled paused job stays settled.
        assert!(job.pause());
        assert!(!job.is_pause_pending());
        assert!(job.resume());
        assert!(!job.is_paused());
        assert!(!job.is_pause_pending());
        assert_eq!(job.to_value()["paused"], false);
        assert_eq!(job.to_value()["pause_pending"], false);

        let event = job.add_event_with("tool", "拟合模板", "fit_template", "L3", "running");
        assert!(event.data.is_none());
        let data = json!({"action": "fit", "transform": {"cx": 1, "cy": 2, "lam": 0.5, "phi_deg": 0}});
        job.update_event_with_data(event.seq, Some("done"), Some("L3"), Some(data.clone()));
        let snap = job.snapshot(0);
        let stored = &snap["events"][0];
        assert_eq!(stored["data"], data);
        assert_eq!(stored["status"], "done");
        // `after` polling picks up the revision.
        let latest_seq = job.seq();
        assert_eq!(latest_seq, event.seq + 1);
        let incremental = job.snapshot(latest_seq);
        assert_eq!(incremental["events"], json!([]));
        let before_update = job.snapshot(event.seq);
        assert_eq!(before_update["events"][0]["status"], "done");

        // Pausing/cancelling only active jobs; cancelling clears pause state.
        assert!(job.pause());
        assert!(job.is_pause_pending());
        job.cancel(now_secs());
        // queued cancellation makes status cancelled and clears paused.
        assert_eq!(job.status(), "cancelled");
        assert!(!job.is_paused());
        assert!(!job.is_pause_pending());
        assert_eq!(job.to_value()["pause_pending"], false);
        assert!(!job.pause());
        assert!(!job.resume());
    }

    #[test]
    fn preview_history_keeps_recent_versions() {
        let job = make_job();
        let total = MAX_PREVIEW_HISTORY + 8;
        for i in 1..=total {
            job.set_preview(Some(vec![i as u8]));
        }
        assert_eq!(job.preview_version(), total as u64);
        assert_eq!(job.preview_bytes(), Some(vec![total as u8]));
        assert_eq!(
            job.preview_bytes_version(Some(total as u64)),
            Some(vec![total as u8])
        );
        let oldest_kept = total - MAX_PREVIEW_HISTORY + 1;
        assert_eq!(
            job.preview_bytes_version(Some(oldest_kept as u64)),
            Some(vec![oldest_kept as u8])
        );
        assert_eq!(
            job.preview_bytes_version(Some((oldest_kept - 1) as u64)),
            None
        );
        assert_eq!(job.preview_bytes_version(Some(1)), None);
        assert_eq!(job.preview_bytes_version(None), Some(vec![total as u8]));
        assert_eq!(MAX_PREVIEW_HISTORY, 32);
    }

}
