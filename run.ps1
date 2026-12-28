$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$env:PYTHONPATH = Join-Path $root "src"
$env:PYTHONNOUSERSITE = "1"
$python = Join-Path $root ".venv\Scripts\python.exe"
if (Test-Path $python) {
    & $python -m lumbarlabel @args
    exit $LASTEXITCODE
}
if (-not (Get-Command uv -ErrorAction SilentlyContinue)) {
    throw ".venv not found and uv is not installed. Run: uv sync"
}
Push-Location $root
try {
    & uv run python -m lumbarlabel @args
    $code = $LASTEXITCODE
} finally {
    Pop-Location
}
exit $code
