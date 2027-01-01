@echo off
setlocal
set "PY=d:\Temp\Projects\Wingsuit\.venv\Scripts\python.exe"
set "SRV=d:\Temp\Projects\Wingsuit\scripts\whisper_local_server.py"
if not exist "%PY%" (
  echo [whisper-local] Python venv not found at %PY%
  exit /b 1
)
"%PY%" -B "%SRV%"
