# Карта Voice Studio

Команды выполняются из корня репозитория. [Cargo.toml](../Cargo.toml) задаёт общие версии, профили сборки и список пакетов. Cargo использует один `Cargo.lock` и один каталог `target`. Путь к пользовательским данным по-прежнему определяется локальным `.env` рядом со `start.sh`.

Обычный запуск выполняется через `sh start.sh`. В рабочей области несколько исполняемых файлов, поэтому при прямом запуске через Cargo нужно указать пакет. Например, `cargo run --locked -p voice-studio -- --version` показывает версию студии.

[Повторы и смета дубляжа](dedup.md) описывает локальную сверку звука, текста и голосов, очередь пропусков и расчёт расходов на рацию.

## Приложение

[apps/studio](../apps/studio) содержит один исполняемый файл voice-studio. [src](../apps/studio/src) связывает сервер и библиотеки, проверяет права участников и сохраняет результаты работы. [web](../apps/studio/web/README.md) содержит React и тесты интерфейса. [build.rs](../apps/studio/build.rs) запускает Vite и встраивает результат в программу. Эти части перемещаются вместе.

## Библиотеки и утилиты

| Пакет | Назначение |
| --- | --- |
| [voice-core](../crates/voice-core/src) | Пути, чтение и выравнивание WAV, извлечение и проверка AWC и RPF, обмен пакетами VVP |
| [voice-analysis](../crates/voice-analysis/src) | Слепки WeSpeaker, эмоции, ритм, интонация, сравнение слов и монтаж звука |
| [voice-project](../crates/voice-project/src) | Каталог реплик, главы, версии профилей персонажей, дубли, рецепты монтажа, история и рейтинг |
| [voice-providers](../crates/voice-providers/src) | ElevenLabs, OpenRouter, Fish Audio и Yandex SpeechKit, хранение ключей и учёт расходов |
| [voice-engine](../crates/voice-engine/src) | Выбор модели, запуск Qwen3-TTS, VoxCPM2, ZONOS3 и однократное выполнение подтверждённых запросов |
| [voice-jobs](../crates/voice-jobs/src) | Приоритеты, отмена, журнал очереди и восстановление после перезапуска |
| [voice-live](../crates/voice-live/src) | Протокол VOICE1, публикация и возврат дублей, журнал игры и библиотека опубликованных записей |
| [voice-pipeline](../crates/voice-pipeline/src) | Порядок реплик главы, подбор вариантов, проверка речи и рекомендация лучшего дубля |
| [voice-speech](../crates/voice-speech/src) | Общий клиент GigaAM, нормализация слов, запуск ZONOS3 |
| [voice-mods](../mods/README.md) | Форматы установки для форков и исходники интеграции VIctory |
| [voice-pack](../crates/voice-pack/src/main.rs) | Распаковка VVP на компьютере игрока |
| [opus-index](../crates/opus-index/src/main.rs) | Индексы пакетов Opus, [распознавание пропусков](live.md) и проверка декодирования |
| [panel](../crates/panel/src/main.rs) | Выборка голосов и подготовка набора для сравнения |
| [zonos100](../crates/zonos100/src/main.rs) | Серии дублей ZONOS3 |
| [gigaam-worker](../crates/gigaam-worker/src) | Распознавание речи и сравнение тембра через PyO3 |
| [qwen-batch](../crates/qwen-batch/src/main.rs) | Одна реплика или серия Qwen3-TTS |
| [vox-batch](../crates/vox-batch/src/main.rs) | Сравнение образцов VoxCPM2 |

## Работа без веб-сервера

Чтобы прочитать проект, корневую папку данных передают в [catalog::load_project](../crates/voice-project/src/catalog.rs). [ranking::rank](../crates/voice-project/src/ranking.rs) рассчитывает балл по уже сохранённым признакам дубля. Эти операции обходятся без моделей и платных запросов.

Для нового анализа [voice-analysis](../crates/voice-analysis/src/lib.rs) принимает пути к WAV и локальным обработчикам. Библиотека не запрашивает внешние сервисы. Вызовы провайдеров собраны в [voice-providers](../crates/voice-providers/src/lib.rs). Студия отвечает за проверку роли пользователя, подтверждение платного запроса и добавление результата в проект. При создании отдельного клиента эти проверки нужно выполнить до отправки.

## Синтез и очередь

Обычная запись и обработка фрагментов используют один [интерфейс синтеза](../crates/voice-engine/src/lib.rs). Для облачного запроса студия проверяет права владельца и подтверждение. Заказ связан с текстом и голосом. После первой отправки он больше не действует, в том числе при потере ответа.

Монтаж и фрагменты получают высокий приоритет, отдельные записи и сборки пакетов — обычный, [главы](delivery.md#серия-по-главе) и анализ — фоновый. Владелец меняет приоритет ожидающего задания в **Очереди**. При равном приоритете первым выполняется самое старое задание. Смена приоритета не прерывает текущую работу.

Файл `queue-v1.json` в папке данных содержит идентификаторы, время, приоритет и признак восстановления. После перезапуска автоматически продолжается только ожидавший локальный пересчёт оценок. Для остальных незавершённых заданий студия показывает предупреждение. При временной ошибке проверки свободного места допускается до трёх попыток до начала работы. Повторной отправки провайдеру нет. Команды `--leads` и `--prologue` выполняются без доступа к очереди сервера.

## Сборка и тесты

Обычный запуск и тесты не требуют сборки трёх программ на PyO3. Например, для работы с архивом можно собрать только распаковщик, без Node.js, Python и веб-интерфейса.

```sh
cargo build --locked --release -p voice-pack
cargo test --locked -p voice-core
cargo test --locked -p voice-project -p voice-analysis -p voice-providers
cargo test --locked -p voice-engine -p voice-jobs -p voice-live -p voice-pipeline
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
