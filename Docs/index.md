<p>
  <img align="right" src="media/guide/float.png" height="84" alt="">
  <a href="../README.md"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="../apps/web/public/brand/iris-wordmark-dark.svg">
    <img src="../apps/web/public/brand/iris-wordmark-light.svg" width="144" alt="Iris">
  </picture></a>
</p>

<a id="документация-iris"></a>

# <picture><source media="(prefers-color-scheme: dark)" srcset="media/guide/nav/title-docs.dark.png"><img src="media/guide/nav/title-docs.light.png" width="358" alt="Документация Iris"></picture>

<a href="https://github.com/IRIS-AI-Project/IRIS/releases/download/v0.9.1/Iris_0.9.1_x64-setup.exe"><img src="media/guide/nav/windows.png" width="202" alt="Скачать Ирис для Windows x64"></a>
<a href="../CHANGELOG.md"><img src="media/guide/nav/news-091.png" width="116" alt="Что нового в 0.9.1"></a>

Установщик 0.9.1 не подписан. Перед запуском [сверьте SHA-256](user-guide.md#как-проверить-установщик) с [файлом из релиза](https://github.com/IRIS-AI-Project/IRIS/releases/tag/v0.9.1).

## С чего начать

| Задача | Куда перейти |
| --- | --- |
| Установить Ирис и начать разговор | [Системные требования](system-requirements.md) · [Первый запуск](user-guide.md#первый-запуск) |
| Настроить аватар | [Ирис на рабочем столе](avatar-2d.md) · [Что с 3D](avatar-2d.md#почему-на-некоторых-снимках-ирис-выглядит-иначе) |
| Освободить память на время игры | [Настроить игровой режим](user-guide.md#игровой-режим-в-windows) |
| Узнать, где хранятся данные | [Конфиденциальность](../PRIVACY.md) · [Резервные копии](operations.md#резервные-копии) |
| Разобраться с ошибкой | [Диагностика](operations.md#диагностика) · [Частые проблемы](operations.md#если-что-то-не-работает) |
| Запустить проект из исходников | [Окружение](dependencies.md) · [Запуск](operations.md#запуск-из-исходников) · [Участие в разработке](../CONTRIBUTING.md) |

Для ответов Ирис нужны интернет и ключ API. Распознавание речи и озвучивание работают на компьютере. [Какие данные уходят в сеть](../PRIVACY.md)

## Устройство Iris

### Разговор и память

- [Голосовой разговор](live-conversation.md) — как Ирис определяет конец реплики и реагирует на перебивание.
- [Характер и настроение](character-voice.md) — что влияет на тон разговора и где посмотреть [взгляды Ирис](iris-opinions.md).
- [Настройка голоса](tts-quality.md) · [Расходы и запросы](character-voice.md#язык-и-расход-токенов)
- [Память](chroma-memory.md) — как посмотреть, исправить и удалить факты.
- [Поиск и новости](awareness.md) — когда Ирис проверяет ответ и где найти источники.
- [Навыки](conversation-skills.md) — как Ирис выбирает инструменты. [Как добавить свой навык](skill-development.md)
- [Coding Agent](coding-agent.md) — задачи в Docker и проверка изменений перед применением.

### Разработка

[Архитектура](architecture.md) · [Миграция ядра на Rust](iris-rust-migration.md) · [HTTP и WebSocket API](api.md) · [Оболочка Windows](../apps/desktop/README.md) · [IrisTiny и Bloom](../apps/iris-tiny/README.md) · [Legacy Python](../apps/backend/README.md) · [Архив](../archive/README.md)

[Дизайн-система](../design.md) · [Раскрывающиеся блоки](disclosures.md) · [Оформление документации](documentation.md)

## Выпуск и сопровождение

- [Статус проекта](MILESTONES.md) и [история изменений](../CHANGELOG.md)
- [Нумерация версий](versioning.md) и [заметки для окна «Что нового»](changelog-authoring.md)
- [Порядок выпуска](release-runbook.md) · [Проверки](release-checklist.md) · [Карточка сборки](release-evidence.md)
- [Восстановление архива Unity](../archive/unity/RESTORE.md) · [Схема раздельной сборки (архив)](archive/avatar-distribution.md) и [материалы Mixamo (архив)](archive/mixamo-distribution.md)
- [Безопасность](../SECURITY.md) и [сторонние компоненты](../THIRD_PARTY_ASSETS.md)

## Измерения и история

Результаты зависят от компьютера, модели и условий теста. В каждом отчёте указана своя конфигурация.

- [Задержка ответа](voice-latency.md) · [Сравнение распознавания речи](stt-comparison.md) · [Качество озвучивания](tts-quality.md) · [Качество памяти](memory-quality.md)
- [Эксперимент Qwen3-TTS (архив)](archive/qwen-tts-quality-gate.md) · [Live Voice](milestone-9-live-voice.md) · [Три этапа разработки](feature-implementation-plan.md)
- [Подготовка установщика](preinstaller-readiness.md) · [Второй этап](release-stage-2-plan.md) · [Результаты](release-stage-2-result.md) · [Зависимости](security-dependencies-2026-10-20.md) · [Черновик кандидата](release-candidate-next.md)
- [Переход к отдельной сборке Unity (архив)](archive/avatar-distribution-result-2026-10-24.md) · [Архив](archive/README.md)

---

<a href="../README.md"><img src="media/guide/nav/readme-3ddda.png" width="111" alt="На главную"></a>
<a href="../README.en.md"><img src="media/guide/nav/readme-1bd46.png" width="143" alt="English README"></a>
