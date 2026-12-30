#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
if ! command -v uv >/dev/null 2>&1; then
  echo "uv not found on PATH. Install uv (https://docs.astral.sh/uv/) and run 'uv sync --dev'." >&2
  exit 1
fi
exec uv run python scripts/build_mcp_server.py "$@"
