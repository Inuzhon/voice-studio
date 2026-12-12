@echo off
setlocal
cd /d "%~dp0"
if exist "target\release\voice-studio.exe" (
  tasklist /FI "IMAGENAME eq voice-studio.exe" /NH | findstr /I /L "voice-studio.exe" >nul && goto run
  where cargo.exe >nul 2>nul || goto run
)
cargo build --release --locked --bin voice-studio --bin voice-pack --bin opus-index --target-dir target
if errorlevel 1 goto failed
:run
set "STUDIO_MODE="
if "%~1"=="" set "STUDIO_MODE=--team"
if /i "%~1"=="--no-open" if "%~2"=="" set "STUDIO_MODE=--team"
"target\release\voice-studio.exe" %STUDIO_MODE% %*
if errorlevel 1 goto failed
exit /b 0
:failed
echo Voice Studio could not start.
pause
exit /b 1
