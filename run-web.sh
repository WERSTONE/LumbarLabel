#!/usr/bin/env bash
# Run LumbarLabel as a local browser app (Rust API + built frontend or Vite dev server).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PORT="${LUMBARLABEL_PORT:-8765}"
DATA_ROOT="${LUMBARLABEL_DATA_ROOT:-}"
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
    -h|--help)
      echo "Usage: ./run-web.sh [--dev] [--build] [--port N] [--data-root DIR] [--no-browser]"
      exit 0 ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
done

export PATH="$HOME/.cargo/bin:$PATH"
if ! command -v cargo >/dev/null 2>&1; then
  echo "cargo not found. Install Rust stable from https://rustup.rs/." >&2
  exit 1
fi
echo "[run-web] Building Rust API and MCP server (cargo build -p lumbarlabel-api -p lumbarlabel-mcp)..."
if ! cargo build --manifest-path "$ROOT/backend/Cargo.toml" -p lumbarlabel-api -p lumbarlabel-mcp; then
  echo "cargo build failed. Run: cargo build --manifest-path backend/Cargo.toml -p lumbarlabel-api -p lumbarlabel-mcp" >&2
  exit 1
fi
API_BIN="$ROOT/backend/target/debug/lumbarlabel-api"
if [ ! -x "$API_BIN" ] && [ -x "$ROOT/backend/target/debug/lumbarlabel-api.exe" ]; then
  API_BIN="$ROOT/backend/target/debug/lumbarlabel-api.exe"
fi
if [ ! -x "$API_BIN" ]; then
  echo "Rust API binary not found after build under backend/target/debug. Run: cargo build --manifest-path backend/Cargo.toml -p lumbarlabel-api -p lumbarlabel-mcp" >&2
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
  "$API_BIN" --host 127.0.0.1 --port "$PORT" "${DATA_ARGS[@]}" \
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
exec "$API_BIN" --host 127.0.0.1 --port "$PORT" "${DATA_ARGS[@]}" --static "$ROOT/frontend/dist"
