#!/usr/bin/env bash
# Build the Rust API and MCP binaries in release mode and copy them into
# src-tauri/bin so `tauri build` can bundle them as Tauri resources.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

if ! command -v cargo >/dev/null 2>&1; then
  echo "cargo not found. Install Rust stable from https://rustup.rs/." >&2
  exit 1
fi

echo "[build-rust-binaries] Building release Rust API and MCP binaries..."
cargo build --release --manifest-path "$ROOT/backend/Cargo.toml" -p lumbarlabel-api -p lumbarlabel-mcp || {
  echo "cargo build failed." >&2
  exit 1
}

OUT_DIR="$ROOT/src-tauri/bin"
mkdir -p "$OUT_DIR"
for name in lumbarlabel-api lumbarlabel-mcp; do
  if [ -f "$ROOT/backend/target/release/$name" ]; then
    src="$ROOT/backend/target/release/$name"
  elif [ -f "$ROOT/backend/target/release/$name.exe" ]; then
    src="$ROOT/backend/target/release/$name.exe"
  else
    echo "Built binary not found for $name under backend/target/release" >&2
    exit 1
  fi
  dest="$OUT_DIR/$(basename "$src")"
  cp "$src" "$dest"
  chmod +x "$dest"
  echo "[build-rust-binaries] Copied $dest"
done
