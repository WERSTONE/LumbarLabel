<#
.SYNOPSIS
  Build and verify the standalone LumbarLabel MCP server with PyInstaller.

.DESCRIPTION
  Thin Windows/PowerShell wrapper around scripts/build_mcp_server.py. Produces
  src-tauri\bin\lumbarlabel-mcp.exe by default and verifies it by launching the
  executable and completing an MCP initialize handshake over stdio.

.PARAMETER OutDir
  Output directory for the executable. Defaults to <repo>\src-tauri\bin.

.PARAMETER Name
  Executable base name. Defaults to "lumbarlabel-mcp".

.PARAMETER DataRoot
  Data root passed during the post-build MCP verification.

.PARAMETER SkipVerify
  Build only; do not launch/verify the produced executable.

.PARAMETER KeepWork
  Keep the PyInstaller intermediate build directory.
#>
param(
    [string]$OutDir = "",
    [string]$Name = "lumbarlabel-mcp",
    [string]$DataRoot = "",
    [switch]$SkipVerify,
    [switch]$KeepWork
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not (Get-Command uv -ErrorAction SilentlyContinue)) {
    throw "uv not found on PATH. Install uv (https://docs.astral.sh/uv/) and run 'uv sync --dev' in the repo root."
}
$pyArgs = @("run", "python", "scripts/build_mcp_server.py", "--name", $Name)
if ($OutDir) { $pyArgs += @("--out-dir", $OutDir) }
if ($DataRoot) { $pyArgs += @("--data-root", $DataRoot) }
if ($SkipVerify) { $pyArgs += "--skip-verify" }
if ($KeepWork) { $pyArgs += "--keep-work" }

Push-Location $root
try {
    & uv @pyArgs
    if ($LASTEXITCODE -ne 0) { throw "MCP server build failed with exit code $LASTEXITCODE" }
} finally {
    Pop-Location
}
