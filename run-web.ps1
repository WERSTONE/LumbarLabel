<#
.SYNOPSIS
  Run LumbarLabel as a local web app (Python API + React/TS frontend).

.DESCRIPTION
  Default mode builds frontend/dist if needed (or with -Build) and serves it from the
  Python API server at http://127.0.0.1:<Port>/.
  -Dev starts the API server in the background and runs the Vite dev server
  (http://localhost:5173/) in the foreground.

  The Python API binds 127.0.0.1 only. Ctrl+C stops the foreground process; in -Dev
  mode the background API server is stopped in a finally block.

.PARAMETER Port
  API port used by the Python server (default 8765). In -Dev mode it is also passed
  to the Vite proxy via LUMBARLABEL_API_PORT.

.PARAMETER DataRoot
  Subject data root. Defaults to $env:LUMBARLABEL_DATA_ROOT, then the saved/default directory.

.PARAMETER Python
  Python executable. Defaults to $env:LUMBARLABEL_PYTHON, repo .venv (created with
  `uv sync`), then python on PATH. If .venv is missing, `uv sync` is run automatically.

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
    [string]$Python = "",
    [switch]$Dev,
    [switch]$Build,
    [switch]$NoBrowser
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$frontend = Join-Path $root "frontend"
$dist = Join-Path $frontend "dist"

$env:PYTHONPATH = Join-Path $root "src"
$env:PYTHONNOUSERSITE = "1"

function Resolve-Python {
    param([string]$Requested)
    if ($Requested) {
        if (-not (Test-Path $Requested)) { throw "Python not found: $Requested" }
        return $Requested
    }
    if ($env:LUMBARLABEL_PYTHON) {
        if (-not (Test-Path $env:LUMBARLABEL_PYTHON)) {
            throw "LUMBARLABEL_PYTHON not found: $($env:LUMBARLABEL_PYTHON)"
        }
        return $env:LUMBARLABEL_PYTHON
    }
    $venvPython = Join-Path $root ".venv\Scripts\python.exe"
    if (-not (Test-Path $venvPython)) {
        $uv = Get-Command uv -ErrorAction SilentlyContinue
        if (-not $uv) {
            throw "Python .venv not found and uv is not installed. Install uv (https://docs.astral.sh/uv/) and run: uv sync"
        }
        Write-Host "[run-web] Syncing Python environment (uv sync)..."
        Push-Location $root
        try {
            & uv sync
            if ($LASTEXITCODE -ne 0) { throw "uv sync failed with exit code $LASTEXITCODE" }
        } finally {
            Pop-Location
        }
    }
    if (Test-Path $venvPython) { return $venvPython }
    $cmd = Get-Command python -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    throw "Python not found. Run `uv sync` in the repository root, or set LUMBARLABEL_PYTHON / pass -Python."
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

$py = Resolve-Python $Python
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
    $apiArgLine = "-m lumbarlabel.api --host 127.0.0.1 --port $Port $dataArg"
    Write-Host "[run-web] Starting API server in background on http://127.0.0.1:$Port (PID log: $apiOut)"
    $apiProc = Start-Process -FilePath $py -ArgumentList $apiArgLine -WorkingDirectory $root `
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
$dataLabel = if ($data) { $data } else { "默认/已保存目录" }
Write-Host "[run-web] Data root: $dataLabel"
Write-Host "[run-web] Press Ctrl+C to stop."
if ($data) {
    & $py -m lumbarlabel.api --host 127.0.0.1 --port $Port --data-root $data --static $dist
} else {
    & $py -m lumbarlabel.api --host 127.0.0.1 --port $Port --static $dist
}
exit $LASTEXITCODE
