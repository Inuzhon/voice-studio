@echo off
setlocal EnableExtensions DisableDelayedExpansion
if exist "%~dp0.env" for /f "usebackq eol=# tokens=1,* delims==" %%A in ("%~dp0.env") do (
  if /i "%%A"=="VICTORY_SRC_DIR" if not defined VICTORY_SRC_DIR set "VICTORY_SRC_DIR=%%~B"
)
if not defined VICTORY_SRC_DIR (
  echo Set VICTORY_SRC_DIR in .env next to Play-Voice.cmd. See .env.example. 1>&2
  exit /b 2
)
pushd "%~dp0" || exit /b 2
for %%D in ("%VICTORY_SRC_DIR%") do set "ENGINE_DIR=%%~fD"
popd
if not exist "%ENGINE_DIR%\Load-LocalEnv.cmd" (
  echo Check VICTORY_SRC_DIR in .env. 1>&2
  exit /b 2
)
call "%ENGINE_DIR%\Load-LocalEnv.cmd"
if not defined VICTORY_BENCH_CACHE_ROOT (
  echo Missing VICTORY_BENCH_CACHE_ROOT in the engine .env 1>&2
  exit /b 2
)
pushd "%ENGINE_DIR%" || exit /b 2
for %%D in ("%VICTORY_BENCH_CACHE_ROOT%") do set "VICTORY_VOICE_DIR=%%~fD\voice-studio\live"
popd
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
call "%ENGINE_DIR%\Play-Optimized.cmd" --set "VICTORY_VOICE_DIR=%VICTORY_VOICE_DIR%" --set-default VICTORY_LIST_LAZY=1 %*
exit /b %errorlevel%
