//! Built-in, opt-in visual annotation agent runtime (Rust port of
//! ``lumbarlabel.core.agent``).
//!
//! Current stage contains the foundational modules: configuration, prompts,
//! tool schemas/policy, and thread-safe job state. Provider, toolbox, job
//! manager, and tracking preview modules will be added in the next stage and
//! re-exported here following Python ``agent/__init__.py``.

pub mod actions;
pub mod config;
pub mod jobs;
pub mod manager;
pub mod preview;
pub mod prompts;
pub mod provider;
pub mod toolbox;
pub mod tools;

pub use config::{
    clamp_int, config_to_public, default_config_path,
    default_config_path_with_env, env_bool, load_config, load_config_from,
    load_config_with_env, normalize_base_url, read_config_file,
    redact_secrets, save_config, save_config_from, save_config_with_env,
    AgentConfig, EnvMap, ProviderError, DEFAULT_BASE_URL, DEFAULT_MAX_STEPS,
    DEFAULT_TIMEOUT_S, DEFAULT_TRACK_FRAMES, MAX_JOBS, MAX_TRACK_FRAMES,
};
pub use actions::build_action_data;
pub use jobs::{now_secs, AgentEvent, AgentJob};
pub use manager::{
    AgentManager, AgentManagerError, HistoryCallback, HistorySnapshot,
    ProviderFactory,
};
pub use preview::{
    pending_levels_for_frame, preview_track_frames, take_render_preview,
};
pub use prompts::{
    safe_error, serialize_tool_result, task_prompt, SYSTEM_PROMPT,
};
pub use provider::{
    chat_url, models_url, normalize_message, test_provider_connection,
    test_vision_tool_calling, AgentProvider, ChatFuture, OpenAICompatibleProvider,
};
pub use toolbox::AgentToolbox;
pub use tools::{
    all_tool_schemas, candidate_props, compact_meta, is_read_only_tool,
    is_review_tool, is_write_tool, tool, tool_def, tool_defs,
    tool_event_detail, tool_names, tool_title, READ_ONLY_TOOLS, REVIEW_TOOLS,
    STRIP_META_KEYS, TOOL_TITLES, WRITE_TOOLS,
};
