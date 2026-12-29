#!/usr/bin/env bash
# Run LumbarLabel as a local browser app (Python API + built frontend or Vite dev server).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PORT="${LUMBARLABEL_PORT:-8765}"
DATA_ROOT="${LUMBARLABEL_DATA_ROOT:-}"
PYTHON_PATH="${LUMBARLABEL_PYTHON:-}"
DEV=0
BUILD=0
NO_BROWSER=0
while [ $# -gt 0 ]; do
  case "$1" in
    --dev) DEV=1; shift ;;
    --build) BUILD=1; shift ;;
    --no-browser) NO_BROWSER=1; shift ;;
    --port) PORT="${2:?missing port}"; shift 2 ;;
    --data-root) DATA_ROOT="${2:?missing path}"; shift 2 ;;
    --python) PYTHON_PATH="${2:?missing path}"; shift 2 ;;
    -h|--help)
      echo "Usage: ./run-web.sh [--dev] [--build] [--port N] [--data-root DIR] [--python PATH] [--no-browser]"
      exit 0 ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
done
if [ ! -x "$ROOT/.venv/bin/python" ] && [ ! -x "$ROOT/.venv/Scripts/python.exe" ]; then
  if command -v uv >/dev/null 2>&1; then
    echo "[run-web] Syncing Python environment (uv sync)..."
    (cd "$ROOT" && uv sync --dev)
  fi
fi
export PYTHONPATH="$ROOT/src${PYTHONPATH:+:$PYTHONPATH}"
export PYTHONNOUSERSITE=1
if [ -z "$PYTHON_PATH" ]; then
  if [ -x "$ROOT/.venv/bin/python" ]; then
    PYTHON_PATH="$ROOT/.venv/bin/python"
  elif [ -x "$ROOT/.venv/Scripts/python.exe" ]; then
    PYTHON_PATH="$ROOT/.venv/Scripts/python.exe"
  elif command -v python3 >/dev/null 2>&1; then
    PYTHON_PATH="$(command -v python3)"
  else
    PYTHON_PATH="$(command -v python || true)"
  fi
fi
if [ -z "$PYTHON_PATH" ]; then
  echo "Python not found. Run uv sync --dev in the repository root." >&2
  exit 1
fi
if [ ! -d "$ROOT/frontend/node_modules" ]; then
  npm --prefix "$ROOT/frontend" install
fi

open_browser() {
  if [ "$NO_BROWSER" = "1" ]; then return; fi
  if command -v open >/dev/null 2>&1; then open "$1" >/dev/null 2>&1 || true
  elif command -v xdg-open >/dev/null 2>&1; then xdg-open "$1" >/dev/null 2>&1 || true
  fi
}

DATA_ARGS=()
if [ -n "$DATA_ROOT" ]; then
  DATA_ARGS=(--data-root "$DATA_ROOT")
fi

if [ "$DEV" = "1" ]; then
  export LUMBARLABEL_API_PORT="$PORT"
  LOG_DIR="$(mktemp -d "${TMPDIR:-/tmp}/lumbarlabel-web.XXXXXX")"
  "$PYTHON_PATH" -m lumbarlabel.api --host 127.0.0.1 --port "$PORT" "${DATA_ARGS[@]}" \
    >"$LOG_DIR/api.out.log" 2>"$LOG_DIR/api.err.log" &
  API_PID=$!
  cleanup() {
    kill "$API_PID" >/dev/null 2>&1 || true
    wait "$API_PID" >/dev/null 2>&1 || true
    rm -rf "$LOG_DIR"
  }
  trap cleanup EXIT INT TERM
  echo "[run-web] API server started on http://127.0.0.1:$PORT (logs: $LOG_DIR)"
  open_browser "http://localhost:5173/"
  cd "$ROOT"
  npm --prefix frontend run dev
  exit 0
fi

if [ "$BUILD" = "1" ] || [ ! -f "$ROOT/frontend/dist/index.html" ]; then
  npm --prefix "$ROOT/frontend" run build
fi
open_browser "http://127.0.0.1:$PORT/"
echo "[run-web] Serving LumbarLabel at http://127.0.0.1:$PORT/ (Ctrl+C to stop)"
exec "$PYTHON_PATH" -m lumbarlabel.api --host 127.0.0.1 --port "$PORT" "${DATA_ARGS[@]}" --static "$ROOT/frontend/dist"
