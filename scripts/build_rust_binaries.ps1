# Build the Rust API and MCP binaries in release mode and copy them into
# src-tauri/bin so `tauri build` can bundle them as Tauri resources.
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "Rust/Cargo not found on PATH. Install Rust stable from https://rustup.rs/."
}

Write-Host "[build-rust-binaries] Building release Rust API and MCP binaries..."
& cargo build --release --manifest-path (Join-Path $root "backend\Cargo.toml") -p lumbarlabel-api -p lumbarlabel-mcp
if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed with exit code $LASTEXITCODE"
}

$outDir = Join-Path $root "src-tauri\bin"
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$releaseDir = Join-Path $root "backend\target\release"
foreach ($name in @("lumbarlabel-api", "lumbarlabel-mcp")) {
    $src = Join-Path $releaseDir "$name.exe"
    if (-not (Test-Path $src)) { $src = Join-Path $releaseDir $name }
    if (-not (Test-Path $src)) {
        throw "Built binary not found: $src"
    }
    $dest = Join-Path $outDir (Split-Path -Leaf $src)
    Copy-Item -Path $src -Destination $dest -Force
    Write-Host "[build-rust-binaries] Copied $dest"
}
