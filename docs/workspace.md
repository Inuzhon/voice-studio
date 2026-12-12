# Карта Voice Studio

Команды выполняются из корня репозитория. [Cargo.toml](../Cargo.toml) задаёт общие версии, профили сборки и список пакетов. Cargo использует один `Cargo.lock` и один каталог `target`. Путь к пользовательским данным по-прежнему определяется локальным `.env` рядом со `start.sh`.

Обычный запуск выполняется через `sh start.sh`. В рабочей области несколько исполняемых файлов, поэтому при прямом запуске через Cargo нужно указать пакет. Например, `cargo run --locked -p voice-studio -- --version` показывает версию студии.

## Приложение

[apps/studio](../apps/studio) содержит один исполняемый файл voice-studio. [src](../apps/studio/src) отвечает за каталог реплик, очередь записи, монтаж, сервер и обмен с игрой. [web](../apps/studio/web/README.md) содержит React и тесты интерфейса. [build.rs](../apps/studio/build.rs) запускает Vite и встраивает результат в программу. Эти части перемещаются вместе.

## Библиотеки и утилиты

| Пакет | Назначение |
| --- | --- |
| [voice-core](../crates/voice-core/src) | Пути, извлечение и проверка AWC и RPF, обмен пакетами VVP |
| [voice-speech](../crates/voice-speech/src) | Общий клиент GigaAM, нормализация слов, запуск ZONOS3 |
| [voice-mods](../mods/README.md) | Форматы установки для форков и исходники интеграции VIctory |
| [voice-pack](../crates/voice-pack/src/main.rs) | Распаковка VVP на компьютере игрока |
| [opus-index](../crates/opus-index/src/main.rs) | Индекс пакетов Opus и проверка декодирования |
| [panel](../crates/panel/src/main.rs) | Выборка голосов и подготовка набора для сравнения |
| [zonos100](../crates/zonos100/src/main.rs) | Серии дублей ZONOS3 |
| [gigaam-worker](../crates/gigaam-worker/src) | Распознавание речи и сравнение тембра через PyO3 |
| [qwen-batch](../crates/qwen-batch/src/main.rs) | Одна реплика или серия Qwen3-TTS |
| [vox-batch](../crates/vox-batch/src/main.rs) | Сравнение образцов VoxCPM2 |

Обычный запуск и тесты не требуют сборки трёх программ на PyO3. Например, для работы с архивом можно собрать только распаковщик, без Node.js, Python и веб-интерфейса.

```sh
cargo build --locked --release -p voice-pack
cargo test --locked -p voice-core
cargo test --locked -p voice-mods
sh start.sh --local
```

Зависимости для полной проверки перечислены в [инструкции по выпуску](releases.md).

```sh
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
npm test --prefix apps/studio/web
npm run build --prefix apps/studio/web
npm run test:e2e --prefix apps/studio/web
```

[Подготовка ZIP](../scripts/Release.cs) и [обработчик эмоций](../scripts/Emotion.cs) остаются отдельными программами .NET. Сверка исходников движка в mods/victory/engine выполняется [отдельной командой](../mods/victory/engine/README.md). Их компилирует сам VIctory.
