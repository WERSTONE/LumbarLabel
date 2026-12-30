<#
.SYNOPSIS
  Run the LumbarLabel Tauri v2 desktop shell in development mode.

.DESCRIPTION
  Checks for npm and Cargo, builds the Rust API and MCP binaries, installs
  frontend/node_modules if missing (unless -NoInstall), sets LUMBARLABEL_REPO_ROOT,
  LUMBARLABEL_API_SIDECAR (debug Rust API binary) and optional LUMBARLABEL_DATA_ROOT,
  then runs the Tauri CLI `dev` from src-tauri.

  Tauri CLI resolution order:
    1. Local npm CLI at frontend/node_modules/.bin/tauri(.cmd) (if @tauri-apps/cli is installed)
    2. cargo tauri (requires: cargo install tauri-cli --version "^2")

  The Tauri CLI runs `npm --prefix frontend run dev` and starts the Rust app,
  which spawns its own Rust API sidecar on a free loopback port (preferring 8765)
  with a fresh per-launch token; it never reuses an existing server.

.PARAMETER DataRoot
  Sets LUMBARLABEL_DATA_ROOT for the sidecar (default: saved data directory, otherwise Documents/LumbarLabel).

.PARAMETER NoInstall
  Do not run `npm --prefix frontend install` when frontend/node_modules is missing.

.EXAMPLE
  .\run-tauri.ps1

.EXAMPLE
  .\run-tauri.ps1 -DataRoot D:/data/objects
#>
param(
    [string]$DataRoot = "",
    [switch]$NoInstall
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$frontend = Join-Path $root "frontend"
$tauriDir = Join-Path $root "src-tauri"

if (-not (Test-Path (Join-Path $frontend "package.json"))) {
    throw "frontend/package.json not found. The React/TS frontend must exist before running Tauri."
}
if (-not (Test-Path (Join-Path $tauriDir "tauri.conf.json"))) {
    throw "src-tauri/tauri.conf.json not found. Run this script from the repository checkout."
}

if (-not (Get-Command npm -ErrorAction SilentlyContinue)) {
    throw "npm not found. Install Node.js 20+ first. See docs/tauri_setup.md."
}
$cargo = Get-Command cargo -ErrorAction SilentlyContinue
if (-not $cargo) {
    throw "Rust/Cargo not found on PATH. Install Rust stable (rustup) + MSVC Build Tools + WebView2, then reopen the terminal. See docs/tauri_setup.md."
}

if (-not $NoInstall -and -not (Test-Path (Join-Path $frontend "node_modules"))) {
    Write-Host "[run-tauri] Installing frontend dependencies (npm --prefix frontend install)..."
    & npm --prefix $frontend install
    if ($LASTEXITCODE -ne 0) { throw "npm install failed with exit code $LASTEXITCODE" }
}
if (-not (Test-Path (Join-Path $frontend "node_modules"))) {
    throw "frontend/node_modules is missing. Run: npm --prefix frontend install"
}

Write-Host "[run-tauri] Building Rust API and MCP binaries (cargo build)..."
& cargo build --manifest-path (Join-Path $root "backend\Cargo.toml") -p lumbarlabel-api -p lumbarlabel-mcp
if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed with exit code $LASTEXITCODE. Run: cargo build --manifest-path backend/Cargo.toml -p lumbarlabel-api -p lumbarlabel-mcp"
}
$apiExe = Join-Path $root "backend\target\debug\lumbarlabel-api.exe"
if (-not (Test-Path $apiExe)) {
    $apiExe = Join-Path $root "backend\target\debug\lumbarlabel-api"
}
if (-not (Test-Path $apiExe)) {
    throw "Rust API binary not found after build under backend\target\debug. Run: cargo build --manifest-path backend/Cargo.toml -p lumbarlabel-api"
}

$env:LUMBARLABEL_REPO_ROOT = $root
$env:LUMBARLABEL_API_SIDECAR = $apiExe
if ($DataRoot) { $env:LUMBARLABEL_DATA_ROOT = $DataRoot }

$localTauriCmd = Join-Path $frontend "node_modules\.bin\tauri.cmd"
$localTauriSh = Join-Path $frontend "node_modules\.bin\tauri"
$hasCargoTauri = $false
if (Get-Command cargo-tauri -ErrorAction SilentlyContinue) {
    $hasCargoTauri = $true
} else {
    # Fallback: cargo-tauri in the default cargo bin directory even if not on PATH.
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
    if (Test-Path (Join-Path $cargoHome "bin\cargo-tauri.exe")) { $hasCargoTauri = $true }
}

$exitCode = 0
Push-Location $tauriDir
try {
    if ((Test-Path $localTauriCmd) -or (Test-Path $localTauriSh)) {
        if (Test-Path $localTauriCmd) { $cli = $localTauriCmd } else { $cli = $localTauriSh }
        Write-Host "[run-tauri] Using local Tauri CLI: $cli"
        & $cli dev
        $exitCode = $LASTEXITCODE
    } elseif ($hasCargoTauri) {
        Write-Host "[run-tauri] Using cargo tauri CLI"
        & cargo tauri dev
        $exitCode = $LASTEXITCODE
    } else {
        throw "Tauri CLI not found. Install it with: cargo install tauri-cli --version `"^2`"`nOr add @tauri-apps/cli to frontend devDependencies and run: npm --prefix frontend install`nSee docs/tauri_setup.md."
    }
} finally {
    Pop-Location
}

if ($exitCode -ne 0) { exit $exitCode }
