#!/usr/bin/env bash
# Run LumbarLabel Tauri desktop app in development mode (Linux / Git Bash).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DATA_ROOT=""
NO_INSTALL=0
while [ $# -gt 0 ]; do
  case "$1" in
    --data-root) DATA_ROOT="${2:?missing path}"; shift 2 ;;
    --no-install) NO_INSTALL=1; shift ;;
    -h|--help)
      echo "Usage: ./run-tauri.sh [--data-root DIR] [--no-install]"
      exit 0 ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
done

if [ -n "$DATA_ROOT" ]; then export LUMBARLABEL_DATA_ROOT="$DATA_ROOT"; fi
if [ ! -d "$ROOT/frontend/node_modules" ]; then
  if [ "$NO_INSTALL" = "1" ]; then
    echo "frontend/node_modules is missing; run npm --prefix frontend install" >&2
    exit 1
  fi
  npm --prefix "$ROOT/frontend" install
fi
export PATH="$HOME/.cargo/bin:$PATH"
if ! command -v cargo >/dev/null 2>&1; then
  echo "cargo not found. Install Rust stable from https://rustup.rs/." >&2
  exit 1
fi
echo "[run-tauri] Building Rust API and MCP binaries (cargo build)..."
if ! cargo build --manifest-path "$ROOT/backend/Cargo.toml" -p lumbarlabel-api -p lumbarlabel-mcp; then
  echo "cargo build failed. Run: cargo build --manifest-path backend/Cargo.toml -p lumbarlabel-api -p lumbarlabel-mcp" >&2
  exit 1
fi
API_EXE="$ROOT/backend/target/debug/lumbarlabel-api"
if [ ! -x "$API_EXE" ] && [ -x "$ROOT/backend/target/debug/lumbarlabel-api.exe" ]; then
  API_EXE="$ROOT/backend/target/debug/lumbarlabel-api.exe"
fi
if [ ! -x "$API_EXE" ]; then
  echo "Rust API binary not found after build under backend/target/debug. Run: cargo build --manifest-path backend/Cargo.toml -p lumbarlabel-api" >&2
  exit 1
fi
export LUMBARLABEL_REPO_ROOT="$ROOT"
export LUMBARLABEL_API_SIDECAR="$API_EXE"
TAURI_BIN="$ROOT/frontend/node_modules/.bin/tauri"
if [ ! -x "$TAURI_BIN" ]; then
  echo "Tauri CLI not found in frontend/node_modules. Run npm --prefix frontend install." >&2
  exit 1
fi
cd "$ROOT/src-tauri"
exec "$TAURI_BIN" dev
