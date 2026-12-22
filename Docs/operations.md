<p>
  <img align="right" src="media/guide/held.png" height="84" alt="">
  <a href="../README.md"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="../apps/web/public/brand/iris-wordmark-dark.svg">
    <img src="../apps/web/public/brand/iris-wordmark-light.svg" width="144" alt="Iris">
  </picture></a>
</p>

[Документация](index.md) / [Начало](index.md#с-чего-начать) / Диагностика

<a id="запуск-сборка-и-диагностика"></a>

# <picture><source media="(prefers-color-scheme: dark)" srcset="media/guide/nav/title-ops.dark.png"><img src="media/guide/nav/title-ops.light.png" width="572" alt="Запуск, сборка и диагностика"></picture>

<a href="#запуск-из-исходников"><img src="media/guide/nav/section-74e70.png" width="77" alt="Запуск"></a>
<a href="#диагностика"><img src="media/guide/nav/section-f4354.png" width="120" alt="Диагностика"></a>
<a href="#резервные-копии"><img src="media/guide/nav/section-6e19f.png" width="132" alt="Копии данных"></a>
<a href="#если-что-то-не-работает"><img src="media/guide/nav/section-6817b.png" width="157" alt="Частые проблемы"></a>

Команды рассчитаны на PowerShell в корне проекта под Windows 10 или 11.
Для установки готовой версии откройте [руководство пользователя](user-guide.md).

Версии инструментов и установка пакетов — в [зависимостях](dependencies.md).
Аппаратные ориентиры и их обоснование — в [системных требованиях](system-requirements.md).

## Запуск из исходников

После подготовки окружения и копирования `.env.example` в `.env`:

```powershell
npm --prefix apps/desktop run dev
```

Tauri запускает Vite и `python -m apps.backend.desktop_entry`, выбирает
случайный локальный порт и токен. Ключи вводятся в
**Настройки → Подключения → API-ключи**. Для полного выхода используйте **Выйти**
(**Quit** в английском интерфейсе) в области уведомлений Windows или `Ctrl+C`
в терминале запуска. Закрытие главного окна тоже запускает штатное завершение
ядра и подключённого рендерера аватара; сворачивание окна оставляет приложение работающим.

Безопасный режим запускает ядро без Unity и предварительной загрузки речевых
моделей. Он полезен, когда неисправность необязательной подсистемы мешает запуску.

### Раздельный запуск

Два окна PowerShell:

```powershell
.\.venv\Scripts\python.exe -m uvicorn main:app --host 127.0.0.1 --port 8000 --ws websockets-sansio --reload
```

```powershell
npm --prefix apps/web run dev
```

Интерфейс: `http://127.0.0.1:5173`; OpenAPI: `http://127.0.0.1:8000/docs`.
Этот режим подходит для разработки UI и ядра, но не получает ключи из
Credential Manager. Для запросов к пользовательским моделям запускайте Tauri.
Его сервер разработки использует отдельный порт `1420`.
`--ws websockets-sansio` выбирает тот же WebSocket-движок, что управляемое
ядро, и исключает старый legacy-путь Uvicorn/websockets.

### Rust Core для текстового режима

Соберите ядро из рабочего дерева миграции и укажите отдельную копию профиля
со стандартным путём `data/neuroasist.sqlite3` и схемой v22. Остановите
оба ядра перед копированием. Профиль более ранней версии сначала откройте
в Python Core этой ветки, чтобы применить существующие миграции на копии.

```powershell
cargo build --release --locked --manifest-path apps/iris-core/Cargo.toml
$env:NEUROASIST_APP_DATA_DIR = 'D:\IrisQA\profile-copy'
.\.venv\Scripts\python.exe -m apps.backend.desktop_entry --maintenance-snapshot
$env:NEUROASIST_RUST_CORE_EXECUTABLE = (Resolve-Path 'apps/iris-core/target/release/iris-core.exe').Path
npm --prefix apps/desktop run dev
```

Команда снимка выводит имя ZIP для отката. Оболочка использует прежний
канал Credential Manager → stdin и прежний токен доступа на loopback.
Rust читает несекретные переопределения провайдера и лимитов из окружения
запуска. Для пробы с отдельным провайдером задайте `DEEPSEEK_BASE_URL` и
`DEEPSEEK_MODEL` в PowerShell. Настройки профиля читаются из `settings.json`.
Для переключения обратно завершите Iris, удалите переменную
`NEUROASIST_RUST_CORE_EXECUTABLE` из окружения и запустите оболочку с тем
же каталогом копии. Python читает новые текстовые записи напрямую.

Python этой ветки, Rust и остановленное обслуживание удерживают
`.core-writer.sqlite3` до завершения работы. Rust также удерживает
SQLite базы монопольно. Ранее выпущенный Python-бинарник использует
другой механизм запуска, поэтому открывайте Rust на отдельной копии и
завершайте прежнюю версию перед переносом данных между ядрами.

Если требуется отменить изменения после снимка, остановите ядро и
выполните `python -m apps.backend.desktop_entry --maintenance-restore <имя ZIP>`
для той же копии профиля, подставив интерпретатор из `.venv`. Штатное
восстановление создаёт снимок прежних файлов и сбрасывает привязки
аудиоустройств и Coding-проекта. Незавершённое восстановление требуется
закончить через Python до запуска Rust.

Воспроизводимая проверка на копии исторической фикстуры и локальном
провайдере запускается командой
`..venvScriptspython.exe scripts/check_iris_rust_core.py --rust-binary apps/iris-core/target/release/iris-core.exe`.

## Где находятся данные

При управляемом запуске Tauri задаёт `%LOCALAPPDATA%\NeuroAsist`:

```text
%LOCALAPPDATA%\NeuroAsist\
├── data\neuroasist.sqlite3   история, память, задания и состояние персонажа
├── data\chroma\             перестраиваемый поисковый индекс памяти
├── data\audio\              временные файлы синтезированной речи
├── settings.json            несекретные настройки
├── backups\                 ZIP-снимки данных
├── logs\app.log             журнал ядра
├── models\                  управляемые и локальные модели
├── stt-terms.json            словарь распознавания
└── tts-pronunciations.json   словарь произношения
```

`NEUROASIST_APP_DATA_DIR` меняет корневой каталог. В браузерной разработке
относительные `SQLITE_PATH` и `VOICE_AUDIO_DIR` разрешаются от корня репозитория.

Ключи диалога, Coding Agent и поисковых сервисов — отдельные записи Windows
Credential Manager. Tauri передаёт их ядру через анонимный stdin-канал.
`.env` и унаследованное окружение не принимаются как источники секретов.
Ключи не записываются в `settings.json` или резервные копии.

## Диагностика

| Где смотреть | Что проверять |
| :--- | :--- |
| Настройки → Диагностика → Журнал событий (режим разработчика) | Последние ошибки и идентификаторы операций |
| `GET /status` | Версия, доступность базы и наличие ключа LLM |
| `GET /readiness` | Отдельная готовность текста, STT, TTS и живого разговора |
| `GET /diagnostics` | Каталоги данных и состояние моделей |
| `GET /debug/llm/usage` | Токены, кэш, повторные попытки и задержки |
| `logs\app.log` в каталоге данных | Журнал управляемого ядра |

В отчёт включайте версию, шаги воспроизведения, идентификаторы событий и
короткий фрагмент журнала. До отправки проверьте его на личные данные.
Не прикладывайте ключи, полную базу разговоров или записи микрофона.

Если локальный запрос возвращает неожиданный `503`, проверяйте сам HTTP-ответ
с обходом системного прокси. Открытый TCP-порт ещё не доказывает готовность ядра.

## Резервные копии

Откройте **Настройки → Память и данные → Резервные копии**. Здесь можно создать копию, экспортировать или импортировать ZIP, восстановить данные или удалить архив.
При создании новой копии удаляются снимки старше `BACKUP_RETENTION_DAYS`.

Новая копия содержит манифест версии и SHA-256, согласованную SQLite,
несекретные настройки и словари `stt-terms.json` / `tts-pronunciations.json`.
Ключи, веса, журналы, аудиокэш, Chroma и рабочие файлы Coding Agent не входят
в архив. Импорт прежних ZIP с базой и настройками поддерживается.

Импорт проверяет состав, пути, контрольные суммы и целостность SQLite.
Восстановление требует подтверждения: оболочка останавливает ядро и аватар,
проверяет и мигрирует копию в staging, сохраняет прежние файлы и заменяет данные.
После запуска индекс строится из SQLite. Устройства и проекты нужно проверить
повторно; незавершённые Coding-задания отменяются. При сбое операции журнал
восстановления возвращает предыдущие файлы до запуска сервисов.

Если база повреждена и обычный интерфейс не открывается, кнопка
**Восстановить из копии** доступна на стартовом экране после ошибки запуска.
Повреждённый оригинал сохраняется в `recovery-snapshots`; пустая база вместо него
не создаётся. До миграции здоровой базы сохраняется проверенный снимок
в `data/migration-backups`. Автоматическая проверка не заменяет desktop-приёмку.

## Проверки изменений

Для документации:

```powershell
.\.venv\Scripts\python.exe scripts/check_docs.py
```

Для изменений, затрагивающих несколько подсистем:

```powershell
.\.venv\Scripts\python.exe -m pytest -q
npm --prefix apps/web test
npm --prefix apps/web run build
npm --prefix apps/desktop run check
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml
```

Дополнительные проверки окружения:

```powershell
.\.venv\Scripts\python.exe scripts/check_python_dependencies.py
.\.venv\Scripts\python.exe -m pip check
npm --prefix apps/web audit --omit=dev --audit-level=high
npm --prefix apps/desktop audit --omit=dev --audit-level=high
```

Для GPU-профиля STT используйте `check_python_dependencies.py --stt-cuda`;
оговорка о `pip check` описана в [зависимостях](dependencies.md#gigaam-onnx-и-локальное-ускорение-stt).

### Жизненный цикл ядра

```powershell
.\scripts\smoke_desktop_core.ps1
.\scripts\benchmark-startup.ps1 -Scenario both
```

Первый сценарий использует временные данные и тестовые речевые провайдеры:
проверяет авторизацию и корректную остановку. Второй измеряет готовность
текста и голоса при первом и повторном запуске. Сохраните JSON для сравнения.

### Синтетический длительный прогон

```powershell
.\.venv\Scripts\python.exe scripts/live_conversation_soak.py --duration 300 --cycles 120
.\.venv\Scripts\python.exe scripts/live_conversation_soak.py --release --output artifacts/live-soak.json
```

`--release` запускает одночасовой профиль с ограничением роста RSS;
`--full` — расширенный четырёхчасовой. Это проверка состояний и отмены задач
без микрофона. Для приёмки конкретной сборки дополнительно проверьте живой
разговор с аватаром, который входит в её состав. Проверку с Unity-аватаром проводят отдельно,
если 3D-аватар включён в эту сборку.

## Необязательные компоненты

Образ Coding Agent:

```powershell
docker build -t neuroasist-coding:1.0.0 -f apps/backend/docker/coding.Dockerfile apps/backend/docker
```

Docker Desktop должен работать. Отсутствие среды делает агент недоступным;
команды не переносятся на хост. Подробнее — [Coding Agent](coding-agent.md).

Сборка 3D-аватара на Unity:

3D-аватар на Unity не входит в публичный установщик 0.9.1. Для его отдельной
сборки нужен доступ к подготовленным ресурсам Unity; порядок разделения и
получения пакета описан в [схеме поставки аватара (архив)](archive/avatar-distribution.md).
В новом клоне готового Player нет. Если у вас есть доступ к этим ресурсам,
установите Unity 2022.3.62f3 с модулем Windows Build Support (Mono). Публичная
версия 0.9.1 работает без Unity; текстовый и голосовой режимы остаются доступны.

```powershell
$env:NEUROASIST_UNITY_EDITOR = 'C:\Program Files\Unity\Hub\Editor\2022.3.62f3\Editor\Unity.exe'
npm --prefix apps/desktop run build:avatar
```

Сначала закройте Unity Editor и работающий аватар. Результат:
`apps\avatar-unity\Builds\NeuroAsistAvatar\NeuroAsistAvatar.exe`.

## Сборка кандидата

Команда ниже собирает установщик для локальной проверки в публичном профиле 2D.
Сборка кандидата по тегу и закрытый профиль 3D с проверенным Unity Player
описаны в [порядке выпуска](release-runbook.md).

```powershell
.\scripts\build-desktop-release.ps1 -AvatarProfile 2D -RequireCleanWorktree -ArtifactDirectory artifacts
```

Сценарий создаёт отдельную `build\release-venv`, устанавливает CPU-профиль,
собирает ядро PyInstaller, проверяет версию упакованного ядра с токеном и ресурсы на
частные данные и удалённые зависимости, собирает NSIS и создаёт SHA-256-манифест.
Ресурсы передаются в Tauri через отдельный файл конфигурации.
Рабочая developer `.venv` не является источником пакетов установщика.

`-SkipDependencyInstall` разрешён при повторе с неизменными профилями
зависимостей. `-ReuseCore` — только для повторения этапа Tauri/NSIS из того же
набора исходников, зависимостей и версии. После их изменения соберите ядро заново.

Отдельная проверка готового ядра:

```powershell
$coreExecutable = 'C:\path\to\neuroasist-core.exe'
.\scripts\smoke_packaged_runtime.ps1 -Executable $coreExecutable
```

Замените путь на фактически собранный файл. Публикация требует
[порядка выпуска](release-runbook.md) и закрытых [условий](release-checklist.md).

## Если что-то не работает

| Симптом | Следующий шаг |
| :--- | :--- |
| Нет текстового ответа | Проверить `/status`, наличие ключа и события LLM |
| Голос не готов | Проверить `/readiness`, модели, разрешение микрофона и устройства |
| В конкретном приложении нет звука | Проверить его устройство вывода и громкость в микшере Windows |
| Фоновый исполнитель остановился | Найти `backend.worker_failed` и причину повторного запуска |
| Не видно Ирис на рабочем столе | Проверьте видимость и монитор в **Настройки → Общение → Аватар**. [Аватар в 0.9.1](avatar-2d.md) |
| Не запускается Unity в отдельной 3D-сборке | Запустить безопасный режим, проверить состояние аватара и журнал сборки |
| Настройки не сохраняются | Проверить доступ к файлу; прежнее опубликованное состояние остаётся действующим |
| Ошибка SQLite | Завершить Iris, сохранить базу и резервные копии, исследовать отдельную копию |

---

<a href="dependencies.md"><img src="media/guide/nav/dependencies-1594b.png" width="110" alt="Окружение"></a>
<a href="release-runbook.md"><img src="media/guide/nav/release-runbook-a3141.png" width="80" alt="Выпуск"></a>
<a href="../SECURITY.md"><img src="media/guide/nav/security-3677e.png" width="125" alt="Безопасность"></a>

### Папка моделей

Перед загрузкой Iris показывает путь установки. В разделе **Настройки → Подключения → Локальные модели** можно выбрать другую папку через системный диалог: приложение создаёт в ней `Iris-models`. На время смены расположения разговор и ядро останавливаются. Прежние файлы остаются на месте; автоматического переноса и удаления нет. Выбор хранится в `models-location.json` пользовательского профиля и не включается в ZIP резервной копии. Если диск недоступен или места недостаточно, Iris сообщает об ошибке загрузки и не переключается на системный диск.

Сообщение о неготовых голосовых моделях появляется в общих уведомлениях с кнопкой «Открыть модели». Закрытое уведомление не появляется заново при каждом опросе готовности.

---

<a href="index.md"><img src="media/guide/nav/index-adda7.png" width="118" alt="Все разделы"></a>
<a href="../CHANGELOG.md"><img src="media/guide/nav/changelog-0de73.png" width="170" alt="История изменений"></a>
