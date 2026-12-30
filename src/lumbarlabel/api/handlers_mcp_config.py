"""MCP client configuration endpoint payload builder."""
from __future__ import annotations

from typing import Any

from ..core.mcp_config import build_mcp_config
from .common import ApiError, _query_value
from .state import ApiState


def _mcp_config_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    client = _query_value(query, "client", default="claude")
    try:
        return build_mcp_config(state.data_root, client)
    except ValueError as exc:
        raise ApiError(400, "invalid client", str(exc)) from exc
