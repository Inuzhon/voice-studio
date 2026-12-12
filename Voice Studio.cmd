@echo off
setlocal
cd /d "%~dp0"
if not exist "target\release\voice-studio.exe" (
  cargo build --release --locked
  if errorlevel 1 goto failed
)
"target\release\voice-studio.exe" %*
if errorlevel 1 goto failed
exit /b 0
:failed
echo Voice Studio could not start.
pause
exit /b 1
