@echo off
setlocal
set "PYTHONPATH=%~dp0src;%PYTHONPATH%"
set "PYTHONNOUSERSITE=1"
set "PY=D:\Anaconda3\envs\lumbarlabel\python.exe"
if not exist "%PY%" set "PY=python"
"%PY%" -m lumbarlabel %*
