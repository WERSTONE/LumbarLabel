@echo off
setlocal
set "PYTHONPATH=%~dp0src;%PYTHONPATH%"
set "PYTHONNOUSERSITE=1"
set "PY=%~dp0.venv\Scripts\python.exe"
if exist "%PY%" (
  "%PY%" -m lumbarlabel %*
  exit /b %ERRORLEVEL%
)
where uv >nul 2>nul
if errorlevel 1 (
  echo .venv not found and uv is not installed. Run: uv sync
  exit /b 1
)
pushd "%~dp0"
uv run python -m lumbarlabel %*
set "CODE=%ERRORLEVEL%"
popd
exit /b %CODE%
