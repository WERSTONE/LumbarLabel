#!/usr/bin/env bash
# Run LumbarLabel Tauri desktop app in development mode (Linux / Git Bash).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DATA_ROOT=""
PYTHON_PATH=""
NO_INSTALL=0
while [ $# -gt 0 ]; do
  case "$1" in
    --data-root) DATA_ROOT="${2:?missing path}"; shift 2 ;;
    --python) PYTHON_PATH="${2:?missing path}"; shift 2 ;;
    --no-install) NO_INSTALL=1; shift ;;
    -h|--help)
      echo "Usage: ./run-tauri.sh [--data-root DIR] [--python PATH] [--no-install]"
      exit 0 ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
done

if [ -n "$PYTHON_PATH" ]; then export LUMBARLABEL_PYTHON="$PYTHON_PATH"; fi
if [ -n "$DATA_ROOT" ]; then export LUMBARLABEL_DATA_ROOT="$DATA_ROOT"; fi
if [ ! -d "$ROOT/frontend/node_modules" ]; then
  if [ "$NO_INSTALL" = "1" ]; then
    echo "frontend/node_modules is missing; run npm --prefix frontend install" >&2
    exit 1
  fi
  npm --prefix "$ROOT/frontend" install
fi
if [ ! -x "$ROOT/.venv/bin/python" ] && [ ! -x "$ROOT/.venv/Scripts/python.exe" ]; then
  (cd "$ROOT" && uv sync --dev)
fi
export LUMBARLABEL_REPO_ROOT="$ROOT"
export PYTHONPATH="$ROOT/src${PYTHONPATH:+:$PYTHONPATH}"
if [ -z "${LUMBARLABEL_PYTHON:-}" ]; then
  if [ -x "$ROOT/.venv/bin/python" ]; then
    export LUMBARLABEL_PYTHON="$ROOT/.venv/bin/python"
  elif [ -x "$ROOT/.venv/Scripts/python.exe" ]; then
    export LUMBARLABEL_PYTHON="$ROOT/.venv/Scripts/python.exe"
  fi
fi
export PATH="$HOME/.cargo/bin:$PATH"
if ! command -v cargo >/dev/null 2>&1; then
  echo "cargo not found. Install Rust stable from https://rustup.rs/." >&2
  exit 1
fi
TAURI_BIN="$ROOT/frontend/node_modules/.bin/tauri"
if [ ! -x "$TAURI_BIN" ]; then
  echo "Tauri CLI not found in frontend/node_modules. Run npm --prefix frontend install." >&2
  exit 1
fi
cd "$ROOT/src-tauri"
exec "$TAURI_BIN" dev
