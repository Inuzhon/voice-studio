@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "ENGINE_DIR=%~dp0..\victory-src"
call "%ENGINE_DIR%\Load-LocalEnv.cmd"
if not defined VICTORY_BENCH_CACHE_ROOT (
  echo Missing VICTORY_BENCH_CACHE_ROOT in the engine .env 1>&2
  exit /b 2
)
for %%D in ("%VICTORY_BENCH_CACHE_ROOT%") do set "VICTORY_VOICE_DIR=%%~fD\voice-studio\live"
if not exist "%ENGINE_DIR%\target\voice\victory.exe" (
  echo Build the voice profile first. See docs\live.md. 1>&2
  exit /b 2
)
if not exist "%VICTORY_VOICE_DIR%\current.json" (
  echo No live catalogue yet. Track a line in Voice Studio first. 1>&2
  exit /b 2
)
if /i "%~1"=="--check" (
  echo Voice Studio: "%VICTORY_VOICE_DIR%"
  exit /b 0
)
set "VICTORY_STUDIO_BUILD=1"
call "%ENGINE_DIR%\Play-Optimized.cmd" %*
exit /b %errorlevel%
