#!/bin/sh
# Git Bash or WSL with Windows interop. The Windows application owns the server.
set -eu

usage() {
    cat <<'HELP'
Voice Studio · VODKA и VIctory

  sh start.sh [--team | --local] [--no-open] [аргументы студии]

  --team      Командный режим (по умолчанию)
  --local     Только на этом компьютере
  --index-voices  Импорт готовых слепков оригиналов в галерею без запуска модели
  --story-cast    Подбор эталонов по миссиям и голосам
  --acting        Сравнение подач и настроек на отдельных русских пробах
  --import-foreign Импорт чужого пака RPF в проект
  --chase         Поиск и расшифровка реплик свободного режима
  --ambient       Карта фоновых реплик audio.rpf
  --dedup         Совпадения звука, текстов и голосов, расчёт стоимости без синтеза
  --radio-lab     Три интонации рации, проверка склеек и слепое сравнение
  --ambient-trace Проверка пакетов Opus для выбранных реплик
  --chase-index   Расширенный индекс журнала пропусков
  --install-chase-index   Подключение индекса с резервной копией
  --no-open   Браузер не открывается
  --ensure-global   Проверка индекса реплик и сборка при изменениях
  --global          Повторная сборка индекса реплик
  --qwen-night   Сравнение двух серий Qwen на CPU с выходом
  --compare-qwen Пересчёт оценок Qwen с выходом
  --leads report Пересчёт оценок Люсии и Джейсона без синтеза
  --prologue verify   Проверка активной озвучки пролога
  --prologue restore  Проверка возврата прежней озвучки (--activate для записи)
  -h, --help  Справка без сборки и запуска

Если программа отсутствует или устарела, понадобятся Windows Cargo и Node.js 24 с npm.
В WSL скрипт работает из копии проекта на диске Windows.
HELP
}

mode=team
open=yes
# Wrapper flags are consumed wherever they occur, every other argument is preserved.
for arg do
    shift
    case "$arg" in
        -h|--help) usage; exit 0 ;;
        --local) mode=local ;;
        --team) mode=team ;;
        --no-open) open=no ;;
        *) set -- "$@" "$arg" ;;
    esac
done

CDPATH='' cd -P -- "$(dirname -- "$0")"
case "${1-}" in
    --radio-lab)
        shift
        exec cargo.exe run --release --locked -p voice-project --example radio_lab -- "$@" ;;
    --dedup)
        shift
        cargo.exe build --release --locked -p opus-index --bin opus-index
        cargo.exe build --release --locked -p voice-analysis --example voice_prints
        cargo.exe build --release --locked -p voice-project --example police_text
        exec cargo.exe run --release --locked -p voice-project --example dub_groups -- --scan "$@" ;;
    --global|--ensure-global|--ambient|--ambient-trace|--chase-index|--install-chase-index)
        cargo.exe build --release --locked --bin opus-index --target-dir target
        exec ./target/release/opus-index.exe "$@" ;;
esac
exe=./target/release/voice-studio.exe
build=no
if [ ! -f "$exe" ] || [ ! -f ./target/release/voice-pack.exe ] || [ ! -f ./target/release/opus-index.exe ]; then
    build=yes
else
    newer=$(find apps/studio crates mods Cargo.toml Cargo.lock \
        -type d \( -name target -o -name node_modules -o -name dist -o -name test-results -o -name playwright-report \) -prune -o \
        -type f -newer "$exe" -print -quit)
    if [ -n "$newer" ]; then
        build=yes
    fi
fi

if [ "$build" = yes ]; then
    if ! command -v cargo.exe >/dev/null 2>&1; then
        echo 'Сборка требует cargo.exe в PATH. В WSL нужен доступ к программам Windows.' >&2
        exit 1
    fi
    # A running Windows editor pins its EXE. The read-only scanner and stream
    # publisher can build separately. The importer takes studio.lock for writes.
    if [ "${1-}" = --import-foreign ] || { [ "${1-}" = --acting ] && { [ "${3-}" = stream-export ] || [ "${3-}" = retake ]; }; }; then
        cargo.exe build --release --locked --bin voice-studio --target-dir target/import-cli
        exe=./target/import-cli/release/voice-studio.exe
        if [ "${3-}" = retake ] && [ -f target/release/workers/qwen-batch.exe ]; then
            mkdir -p target/import-cli/release/workers
            cp -u target/release/workers/qwen-batch.exe target/import-cli/release/workers/
        fi
    else
        cargo.exe build --release --locked --bin voice-studio --bin voice-pack --bin opus-index --target-dir target
    fi
    if [ ! -f "$exe" ]; then
        echo "После сборки не найден $exe. Стоит сверить целевую платформу Cargo." >&2
        exit 1
    fi
fi

case "${1-}" in
    --version|--models|--index-voices|--story-cast|--acting|--import-foreign|--chase|--prologue|--leads|--qwen-night|--compare-qwen|--compare-set|--compare-continuation|--check-words)
        exec "$exe" "$@" ;;
esac
if [ "$open" = no ]; then
    set -- "$@" --no-open
fi
if [ "$mode" = team ]; then
    set -- --team "$@"
else
    set -- --local "$@"
fi
exec "$exe" "$@"
