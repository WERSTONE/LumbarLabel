"""Built-in, opt-in visual annotation agent runtime.

The runtime executes the same core operations as the MCP server, but is invoked
from the desktop UI through the local API sidecar.  Safety rules are enforced
here, not by the model prompt:

* all writes are ``review_state="draft"`` and ``source="llm"``;
* confirmed records are never overwritten or deleted;
* review jobs only receive read-only tools;
* render previews never leak primary annotations in repeat/blind scope;
* a job's writes are grouped into a single in-memory undo entry by the API.

Implementation is split by responsibility under this package (configuration,
provider client, tool schemas/execution, job state, prompts, job manager);
all existing module-level names remain importable from ``lumbarlabel.core.agent``.
"""
from __future__ import annotations

import logging

from .config import (
    DEFAULT_BASE_URL,
    DEFAULT_MAX_STEPS,
    DEFAULT_TIMEOUT_S,
    DEFAULT_TRACK_FRAMES,
    MAX_JOBS,
    MAX_TRACK_FRAMES,
    AgentConfig,
    ProviderError,
    _clamp_int,
    _env_bool,
    _normalize_base_url,
    _read_config_file,
    config_to_public,
    default_config_path,
    load_config,
    redact_secrets,
    save_config,
)
from .jobs import AgentJob
from .manager import AgentManager, _TASKS, _track_steps_per_frame
from .preview import _pending_levels_for_frame, preview_track_frames
from .prompts import _SYSTEM_PROMPT, _safe_error, _serialize_tool_result, _task_prompt
from .provider import (
    OpenAICompatibleProvider,
    _auth_headers,
    _chat_url,
    _http_json,
    _models_url,
    _normalize_message,
    test_provider_connection,
    test_vision_tool_calling,
)
from .toolbox import AgentToolbox, _DEFAULT_HANDLERS
from .tools import (
    _CANDIDATE_PROPS,
    _READ_ONLY_TOOLS,
    _REVIEW_TOOLS,
    _STRIP_META_KEYS,
    _TOOL_DEFS,
    _TOOL_TITLES,
    _WRITE_TOOLS,
    _compact_meta,
    _tool,
    _tool_event_detail,
)

logger = logging.getLogger("lumbarlabel.agent")

__all__ = [
    "AgentConfig",
    "AgentManager",
    "AgentJob",
    "AgentToolbox",
    "ProviderError",
    "OpenAICompatibleProvider",
    "config_to_public",
    "default_config_path",
    "load_config",
    "preview_track_frames",
    "redact_secrets",
    "save_config",
    "test_provider_connection",
    "test_vision_tool_calling",
]
