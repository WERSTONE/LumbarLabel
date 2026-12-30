<#
.SYNOPSIS
  Run LumbarLabel as a local web app (Rust API + React/TS frontend).

.DESCRIPTION
  Default mode builds frontend/dist if needed (or with -Build) and serves it from the
  Rust API server at http://127.0.0.1:<Port>/.
  -Dev starts the API server in the background and runs the Vite dev server
  (http://localhost:5173/) in the foreground.

  The Rust API binds 127.0.0.1 only. Ctrl+C stops the foreground process; in -Dev
  mode the background API server is stopped in a finally block.

.PARAMETER Port
  API port used by the Rust server (default 8765). In -Dev mode it is also passed
  to the Vite proxy via LUMBARLABEL_API_PORT.

.PARAMETER DataRoot
  Subject data root. Defaults to $env:LUMBARLABEL_DATA_ROOT, then the saved/default directory.

.PARAMETER Dev
  Run Vite dev server alongside the API instead of serving frontend/dist.

.PARAMETER Build
  Force `npm --prefix frontend run build` before serving static files.

.PARAMETER NoBrowser
  Do not open the default browser.

.EXAMPLE
  .\run-web.ps1
  Build if needed and serve API + static frontend at http://127.0.0.1:8765/.

.EXAMPLE
  .\run-web.ps1 -Dev
  Start API on 127.0.0.1:8765 and Vite on http://localhost:5173/.

.EXAMPLE
  .\run-web.ps1 -Build -DataRoot D:/data/objects -NoBrowser
#>
param(
    [int]$Port = 8765,
    [string]$DataRoot = "",
    [switch]$Dev,
    [switch]$Build,
    [switch]$NoBrowser
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$frontend = Join-Path $root "frontend"
$dist = Join-Path $frontend "dist"

function Ensure-Cargo {
    $cargo = Get-Command cargo -ErrorAction SilentlyContinue
    if (-not $cargo) {
        throw "Rust/Cargo not found on PATH. Install Rust stable from https://rustup.rs/."
    }
    return $cargo.Source
}

function Build-RustApi {
    $cargo = Ensure-Cargo
    Write-Host "[run-web] Building Rust API and MCP server (cargo build -p lumbarlabel-api -p lumbarlabel-mcp)..."
    & $cargo build --manifest-path (Join-Path $root "backend\Cargo.toml") -p lumbarlabel-api -p lumbarlabel-mcp
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE. Run: cargo build --manifest-path backend/Cargo.toml -p lumbarlabel-api -p lumbarlabel-mcp"
    }
    $candidates = @(
        (Join-Path $root "backend\target\debug\lumbarlabel-api.exe"),
        (Join-Path $root "backend\target\debug\lumbarlabel-api")
    )
    foreach ($candidate in $candidates) {
        if (Test-Path $candidate) { return $candidate }
    }
    throw "Rust API binary not found after build under backend\target\debug."
}

function Resolve-DataRoot {
    if ($DataRoot) { return $DataRoot }
    if ($env:LUMBARLABEL_DATA_ROOT) { return $env:LUMBARLABEL_DATA_ROOT }
    return ""
}

function Open-BrowserUrl {
    param([string]$Url)
    if ($NoBrowser) { return }
    try {
        if ($env:OS -eq "Windows_NT") {
            Start-Process $Url | Out-Null
        } elseif ($IsMacOS) {
            & open $Url
        } else {
            & xdg-open $Url
        }
    } catch {
        Write-Host "[run-web] Could not open browser automatically: $($_.Exception.Message)"
    }
}

function Ensure-Npm {
    if (-not (Get-Command npm -ErrorAction SilentlyContinue)) {
        throw "npm not found. Install Node.js 20+ to build or run the frontend."
    }
}

function Ensure-FrontendDeps {
    if (-not (Test-Path (Join-Path $frontend "package.json"))) {
        throw "frontend/package.json not found. The React/TS frontend is required."
    }
    Ensure-Npm
    if (-not (Test-Path (Join-Path $frontend "node_modules"))) {
        Write-Host "[run-web] Installing frontend dependencies (npm --prefix frontend install)..."
        & npm --prefix $frontend install
        if ($LASTEXITCODE -ne 0) { throw "npm install failed with exit code $LASTEXITCODE" }
    }
}

function Build-Frontend {
    Ensure-FrontendDeps
    Write-Host "[run-web] Building frontend (npm --prefix frontend run build)..."
    & npm --prefix $frontend run build
    if ($LASTEXITCODE -ne 0) { throw "frontend build failed with exit code $LASTEXITCODE" }
}

$apiExe = Build-RustApi
$data = Resolve-DataRoot

if ($Dev) {
    Ensure-FrontendDeps
    $env:LUMBARLABEL_API_PORT = "$Port"
    $stamp = Get-Date -Format "yyyyMMdd-HHmmss"
    $tempDir = if ($env:TEMP) { $env:TEMP } else { Split-Path -Parent $root }
    $apiOut = Join-Path $tempDir "lumbarlabel-api-$Port-$stamp.out.log"
    $apiErr = Join-Path $tempDir "lumbarlabel-api-$Port-$stamp.err.log"

    # Start-Process joins ArgumentList with spaces; quote the only free-form path.
    $dataArg = if ($data) { "--data-root `"$data`"" } else { "" }
    $apiArgLine = "--host 127.0.0.1 --port $Port $dataArg"
    Write-Host "[run-web] Starting API server in background on http://127.0.0.1:$Port (PID log: $apiOut)"
    $apiProc = Start-Process -FilePath $apiExe -ArgumentList $apiArgLine -WorkingDirectory $root `
        -RedirectStandardOutput $apiOut -RedirectStandardError $apiErr -WindowStyle Hidden -PassThru
    try {
        Open-BrowserUrl "http://localhost:5173/"
        Write-Host "[run-web] Starting Vite dev server at http://localhost:5173/ (Ctrl+C to stop both)"
        & npm --prefix $frontend run dev
        if ($LASTEXITCODE -ne 0) { throw "Vite dev server exited with code $LASTEXITCODE" }
    } finally {
        if ($apiProc -and -not $apiProc.HasExited) {
            Write-Host "[run-web] Stopping API server (PID $($apiProc.Id))..."
            Stop-Process -Id $apiProc.Id -Force -ErrorAction SilentlyContinue
        }
    }
    exit 0
}

if ($Build -or -not (Test-Path (Join-Path $dist "index.html"))) {
    Build-Frontend
}
if (-not (Test-Path (Join-Path $dist "index.html"))) {
    throw "frontend/dist/index.html not found after build. Check the frontend build output."
}

$url = "http://127.0.0.1:$Port/"
Open-BrowserUrl $url
Write-Host "[run-web] API + static frontend: $url"
$dataLabel = if ($data) { $data } else { "default/saved directory" }
Write-Host "[run-web] Data root: $dataLabel"
Write-Host "[run-web] Press Ctrl+C to stop."
if ($data) {
    & $apiExe --host 127.0.0.1 --port $Port --data-root $data --static $dist
} else {
    & $apiExe --host 127.0.0.1 --port $Port --static $dist
}
exit $LASTEXITCODE
