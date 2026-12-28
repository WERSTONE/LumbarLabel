<#
.SYNOPSIS
  Build the standalone LumbarLabel Python API sidecar executable with PyInstaller.

.DESCRIPTION
  Uses `uv run pyinstaller` in the repository root to freeze
  `lumbarlabel.api` (plus `lumbarlabel.core`, Pillow and numpy) into a single
  self-contained executable at `src-tauri\bin\lumbarlabel-api.exe` by default.
  The resulting exe does not require Python on the target machine.

  After building, the script verifies the exe by spawning it on a temporary
  loopback port with a temporary data root, polling `/api/health` for HTTP 200,
  then killing the whole process tree and cleaning up the temp directory.
  Use -SkipVerify to skip this check.

.PARAMETER OutDir
  Output directory for the exe. Defaults to `<repo>\src-tauri\bin`.

.PARAMETER Name
  Executable base name. Defaults to `lumbarlabel-api`.

.PARAMETER DataRoot
  Data root passed during the post-build health verification. Defaults to a
  fresh temporary directory (no real subject data is touched).

.PARAMETER SkipVerify
  Build only; do not launch/health-check the produced executable.

.PARAMETER KeepWork
  Keep PyInstaller build/spec work files (by default they remain under
  `src-tauri\target\pyinstaller\`, which is git-ignored anyway).

.EXAMPLE
  .\scripts\build_sidecar.ps1

.EXAMPLE
  .\scripts\build_sidecar.ps1 -SkipVerify

.EXAMPLE
  .\scripts\build_sidecar.ps1 -DataRoot D:/lumber/data/raw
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
if (-not $OutDir) { $OutDir = Join-Path $root "src-tauri\bin" }
$OutDir = [System.IO.Path]::GetFullPath($OutDir)

if (-not (Get-Command uv -ErrorAction SilentlyContinue)) {
    throw "uv not found on PATH. Install uv (https://docs.astral.sh/uv/) and run 'uv sync' in the repo root."
}

$srcPath = Join-Path $root "src"
if (-not (Test-Path (Join-Path $srcPath "lumbarlabel\api\server.py"))) {
    throw "src\lumbarlabel\api\server.py not found under $root"
}

$pyiRoot = Join-Path $root "src-tauri\target\pyinstaller"
$buildDir = Join-Path $pyiRoot "build"
$specDir = Join-Path $pyiRoot "spec"
$launcher = Join-Path $specDir "lumbarlabel_api_launcher.py"

New-Item -ItemType Directory -Force -Path $OutDir, $buildDir, $specDir | Out-Null

# PyInstaller entry script (source package uses relative imports, so
# `__main__.py` cannot be used directly as a script entry point).
$launcherContent = @'
from lumbarlabel.api.server import main

if __name__ == "__main__":
    raise SystemExit(main())
'@
Set-Content -Path $launcher -Value $launcherContent -Encoding ASCII

$exeName = if ($env:OS -eq "Windows_NT") { "$Name.exe" } else { $Name }
$exePath = Join-Path $OutDir $exeName

Write-Host "[build_sidecar] Repo root : $root"
Write-Host "[build_sidecar] Output    : $exePath"

$pyiArgs = @(
    "--noconfirm",
    "--clean",
    "--onefile",
    "--name", $Name,
    "--distpath", $OutDir,
    "--workpath", $buildDir,
    "--specpath", $specDir,
    "--paths", $srcPath,
    "--collect-submodules", "lumbarlabel.api",
    "--collect-submodules", "lumbarlabel.core",
    "--hidden-import", "PIL.Image",
    "--hidden-import", "PIL.ImageDraw",
    "--hidden-import", "PIL.ImageEnhance",
    "--hidden-import", "PIL.ImageFilter",
    "--hidden-import", "PIL.ImageFont",
    "--exclude-module", "PySide6",
    "--exclude-module", "PyQt5",
    "--exclude-module", "PyQt6",
    "--exclude-module", "tkinter",
    "--exclude-module", "mcp",
    "--exclude-module", "pytest",
    "--exclude-module", "matplotlib",
    $launcher
)

Push-Location $root
try {
    Write-Host "[build_sidecar] Running: uv run pyinstaller ..."
    & uv run pyinstaller @pyiArgs
    if ($LASTEXITCODE -ne 0) {
        throw "PyInstaller failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

if (-not (Test-Path $exePath)) {
    throw "Expected sidecar executable was not produced: $exePath"
}
$exeSizeMb = [math]::Round((Get-Item $exePath).Length / 1MB, 2)
Write-Host "[build_sidecar] Built $exePath ($exeSizeMb MB)"

if (-not $KeepWork) {
    # Keep the launcher (tiny) but drop PyInstaller intermediate build dir to save space.
    Remove-Item -Recurse -Force $buildDir -ErrorAction SilentlyContinue
}

function Test-LoopbackPortOpen {
    param([int]$Port)
    $client = New-Object System.Net.Sockets.TcpClient
    try {
        $task = $client.ConnectAsync("127.0.0.1", $Port)
        if ($task.Wait(300) -and $client.Connected) { return $true }
        return $false
    } catch {
        return $false
    } finally {
        $client.Dispose()
    }
}

if ($SkipVerify) {
    Write-Host "[build_sidecar] -SkipVerify set; skipping health verification."
    exit 0
}

# Verification: start the frozen exe on a free loopback port and hit /api/health.
$verifyDir = Join-Path ([System.IO.Path]::GetTempPath()) ("lumbarlabel-sidecar-verify-" + [guid]::NewGuid().ToString("N"))
$verifyDataDir = Join-Path $verifyDir "data-root"
New-Item -ItemType Directory -Force -Path $verifyDataDir | Out-Null
if ($DataRoot) {
    $effectiveDataRoot = $DataRoot
} else {
    $effectiveDataRoot = $verifyDataDir
}

$listener = New-Object System.Net.Sockets.TcpListener([System.Net.IPAddress]::Loopback, 0)
$listener.Start()
$port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port
$listener.Stop()

$outLog = Join-Path $verifyDir "sidecar-$port.out.log"
$errLog = Join-Path $verifyDir "sidecar-$port.err.log"
$argLine = "--host 127.0.0.1 --port $port --data-root `"$effectiveDataRoot`""

Write-Host "[build_sidecar] Verifying sidecar on http://127.0.0.1:$port (data-root=$effectiveDataRoot)"
$proc = $null
$verified = $false
try {
    $proc = Start-Process -FilePath $exePath -ArgumentList $argLine -WorkingDirectory $verifyDir `
        -RedirectStandardOutput $outLog -RedirectStandardError $errLog -WindowStyle Hidden -PassThru

    $deadline = (Get-Date).AddSeconds(45)
    $healthBody = $null
    while ((Get-Date) -lt $deadline) {
        if ($proc.HasExited) {
            $errText = ""
            if (Test-Path $errLog) { $errText = (Get-Content $errLog -Raw -ErrorAction SilentlyContinue) }
            throw "Sidecar exited early with code $($proc.ExitCode). stderr: $errText"
        }
        try {
            $resp = Invoke-WebRequest -UseBasicParsing -Uri "http://127.0.0.1:$port/api/health" -TimeoutSec 2
            if ($resp.StatusCode -eq 200) {
                $parsed = $resp.Content | ConvertFrom-Json
                if ($parsed.ok -eq $true) {
                    $healthBody = $resp.Content
                    break
                }
            }
        } catch {
            Start-Sleep -Milliseconds 300
        }
    }

    if (-not $healthBody) {
        $outText = ""
        $errText = ""
        if (Test-Path $outLog) { $outText = (Get-Content $outLog -Raw -ErrorAction SilentlyContinue) }
        if (Test-Path $errLog) { $errText = (Get-Content $errLog -Raw -ErrorAction SilentlyContinue) }
        throw "Sidecar health check did not return 200 within 45s. stdout: $outText stderr: $errText"
    }

    Write-Host "[build_sidecar] Health 200 OK: $healthBody"
    $verified = $true
} finally {
    if ($proc -and -not $proc.HasExited) {
        if ($env:OS -eq "Windows_NT") {
            # Kill the PyInstaller onefile bootloader and its child process tree.
            & taskkill.exe /PID $proc.Id /T /F 2>$null | Out-Null
        } else {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        }
        try { [void]$proc.WaitForExit(5000) } catch { }
    }
    # Ensure the temporary API port is closed before deleting temp files.
    for ($i = 0; $i -lt 10; $i++) {
        if (-not (Test-LoopbackPortOpen -Port $port)) { break }
        Start-Sleep -Milliseconds 200
    }
    $portStillOpen = Test-LoopbackPortOpen -Port $port
    Remove-Item -Recurse -Force $verifyDir -ErrorAction SilentlyContinue
}

if (-not $verified) { throw "Sidecar verification failed." }
if ($portStillOpen) {
    Write-Warning "[build_sidecar] Port $port still accepts connections after cleanup; check for a lingering lumbarlabel-api process."
}
Write-Host "[build_sidecar] Sidecar verified and temporary server stopped."
