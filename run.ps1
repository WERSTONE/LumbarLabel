$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$env:PYTHONPATH = Join-Path $root "src"
$env:PYTHONNOUSERSITE = "1"
$python = "D:\Anaconda3\envs\lumbarlabel\python.exe"
if (-not (Test-Path $python)) { $python = "python" }
& $python -m lumbarlabel @args
