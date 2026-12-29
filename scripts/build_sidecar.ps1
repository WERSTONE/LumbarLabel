<#
.SYNOPSIS
  Build and verify the standalone LumbarLabel Python API sidecar with PyInstaller.

.DESCRIPTION
  Thin Windows/PowerShell wrapper around scripts/build_sidecar.py. Produces
  src-tauri\bin\lumbarlabel-api.exe by default and verifies it by launching on
  a temporary loopback port with a temporary data root.

.PARAMETER OutDir
  Output directory for the executable. Defaults to <repo>\src-tauri\bin.

.PARAMETER Name
  Executable base name. Defaults to "lumbarlabel-api".

.PARAMETER DataRoot
  Data root passed during the post-build health verification.

.PARAMETER SkipVerify
  Build only; do not launch/health-check the produced executable.

.PARAMETER KeepWork
  Keep the PyInstaller intermediate build directory.
#>
param(
    [string]$OutDir = "",
    [string]$Name = "lumbarlabel-api",
    [string]$DataRoot = "",
    [switch]$SkipVerify,
    [switch]$KeepWork
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not (Get-Command uv -ErrorAction SilentlyContinue)) {
    throw "uv not found on PATH. Install uv (https://docs.astral.sh/uv/) and run 'uv sync --dev' in the repo root."
}
$pyArgs = @("run", "python", "scripts/build_sidecar.py", "--name", $Name)
if ($OutDir) { $pyArgs += @("--out-dir", $OutDir) }
if ($DataRoot) { $pyArgs += @("--data-root", $DataRoot) }
if ($SkipVerify) { $pyArgs += "--skip-verify" }
if ($KeepWork) { $pyArgs += "--keep-work" }

Push-Location $root
try {
    & uv @pyArgs
    if ($LASTEXITCODE -ne 0) { throw "Sidecar build failed with exit code $LASTEXITCODE" }
} finally {
    Pop-Location
}
