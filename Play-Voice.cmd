@echo off
setlocal EnableExtensions DisableDelayedExpansion
if exist "%~dp0.env" for /f "usebackq eol=# tokens=1,* delims==" %%A in ("%~dp0.env") do (
  if /i "%%A"=="VODKA_SRC_DIR" if not defined VODKA_SRC_DIR set "VODKA_SRC_DIR=%%~B"
  if /i "%%A"=="VICTORY_SRC_DIR" if not defined VICTORY_SRC_DIR set "VICTORY_SRC_DIR=%%~B"
)
if defined VODKA_SRC_DIR goto vodka
if not defined VICTORY_SRC_DIR (
  echo Set VODKA_SRC_DIR or VICTORY_SRC_DIR in .env next to Play-Voice.cmd. 1>&2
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
rem Prepare fingerprints before starting the game. Never rescan archives in XApu.
set "OPUS_INDEX=%~dp0target\release\opus-index.exe"
if exist "%~dp0opus-index.exe" set "OPUS_INDEX=%~dp0opus-index.exe"
if not exist "%OPUS_INDEX%" (
  echo Missing opus-index.exe. Run sh start.sh or restore the portable bundle. 1>&2
  exit /b 2
)
pushd "%~dp0" || exit /b 2
"%OPUS_INDEX%" --ensure-global
set "INDEX_RESULT=%errorlevel%"
popd
if not "%INDEX_RESULT%"=="0" (
  echo Voice Studio: cannot verify global speech index. Check .env and game archives. 1>&2
  exit /b 2
)
if not exist "%VICTORY_VOICE_DIR%\global-v1.bin" (
  echo Global index not found in VICTORY_VOICE_DIR. Check the cache directory. 1>&2
  exit /b 2
)
rem Saved F1 and .env choices beat --set-default. The runtime switches override them.
rem The title's own Series S FidelityFX accepts 720p input at the quality scale.
set "VOICE_GRAPHICS=--set VICTORY_DLSS=0 --set VICTORY_DLSS_MODE=quality --set VICTORY_FSR_PATH=1 --set VICTORY_PC_FSR=0"
set "VOICE_FG=--set VICTORY_FRAMEGEN=0 --set VICTORY_FRAMEGEN_X=0 --set VICTORY_FSR_FRAMEGEN=0 --set VICTORY_FORCE_MFG_RTX40=0 --set VICTORY_MFG_UNLOCKER=0"
set "VOICE_LOAD=--set VICTORY_LIST_LAZY=1 --set VICTORY_FRAME_INTERVAL_US=33333 --set VICTORY_COMMIT_GROWTH=0"
if /i "%~1"=="--check" (
  echo Voice Studio: "%VICTORY_VOICE_DIR%"
  echo %VOICE_GRAPHICS% %VOICE_FG% %VOICE_LOAD%
)
rem The launcher estimates up to 48 GiB for play. The system commit headroom decides.
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -Command "$ErrorActionPreference='Stop'; $m=Get-CimInstance Win32_PerfRawData_PerfOS_Memory; $room=$m.CommitLimit-$m.CommittedBytes; 'Free commit: {0:N1} GiB (need 48 GiB)' -f ($room/1GB); if ($room -lt 48GB) { exit 3 }"
if errorlevel 1 (
  echo Voice Studio: insufficient or unknown Windows commit headroom. 1>&2
  exit /b 3
)
if /i "%~1"=="--check" exit /b 0
set "VICTORY_STUDIO_BUILD=1"
call "%ENGINE_DIR%\Play-Optimized.cmd" --set "VICTORY_VOICE_DIR=%VICTORY_VOICE_DIR%" %VOICE_GRAPHICS% %VOICE_FG% %VOICE_LOAD% %*
exit /b %errorlevel%

:vodka
pushd "%~dp0" || exit /b 2
set "OPUS_INDEX=%~dp0target\release\opus-index.exe"
if exist "%~dp0opus-index.exe" set "OPUS_INDEX=%~dp0opus-index.exe"
if not exist "%OPUS_INDEX%" (
  echo Missing opus-index.exe. Run sh start.sh or restore the portable bundle. 1>&2
  popd
  exit /b 2
)
"%OPUS_INDEX%" --vodka %*
set "VOICE_RESULT=%errorlevel%"
popd
exit /b %VOICE_RESULT%
