<p>
  <img align="right" src="media/guide/step.png" height="84" alt="">
  <a href="../README.md"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="../apps/web/public/brand/iris-wordmark-dark.svg">
    <img src="../apps/web/public/brand/iris-wordmark-light.svg" width="144" alt="Iris">
  </picture></a>
</p>

[Документация](index.md) / [Выпуск](index.md#выпуск-и-сопровождение) / Версии

# Версии приложения

[Ирис 0.9.1](https://github.com/IRIS-AI-Project/IRIS/releases/tag/v0.9.1) вышла 13 декабря 2026 года.
Установщик для Windows x64 включает 2D-аватар. 3D-аватар на Unity в этой версии недоступен.

<a href="#где-указан-номер"><img src="media/guide/nav/section-16e4b.png" width="153" alt="Где указан номер"></a>
<a href="#как-сменить-версию"><img src="media/guide/nav/section-0f9c5.png" width="174" alt="Как сменить версию"></a>
<a href="#каналы"><img src="media/guide/nav/section-0c111.png" width="84" alt="Каналы"></a>

## Где указан номер

Ирис берёт номер версии из файла [`VERSION`](../VERSION) в корне проекта.
В файле пишем `0.9.1`, а в теге Git добавляем префикс `v` — `v0.9.1`.
Название ветки на версию приложения не влияет.

| Компонент | Где проверить версию |
| --- | --- |
| npm | `package.json` и `package-lock.json` в корне, в `apps/web` и `apps/desktop`. В каждом lock-файле проверьте и корневую запись пакета. |
| Десктопное приложение | Пакет `neuroasist-desktop` в `Cargo.toml` и `Cargo.lock` |
| Установщик | Поле `version` в `tauri.conf.json` |
| Ядро | При запуске FastAPI читает `VERSION`. Номер виден в OpenAPI и в ответе `/status`. |
| Проект Unity | Поле `bundleVersion` в `ProjectSettings.asset` |
| README | Значки версии в [русской](../README.md) и [английской](../README.en.md) версиях |

## Как сменить версию

Для правок документации менять `VERSION` не нужно. Если готовите новый выпуск приложения, начните с этого файла.

1. Запишите в `VERSION` новый номер без `v`.
2. В корне проекта откройте PowerShell и обновите три пакета npm.

   ```powershell
   $irisVersion = (Get-Content -Raw VERSION).Trim()
   npm version $irisVersion --no-git-tag-version
   npm --prefix apps/web version $irisVersion --no-git-tag-version
   npm --prefix apps/desktop version $irisVersion --no-git-tag-version
   ```

3. Обновите номер в Cargo, Tauri и Unity. В каталоге `apps/desktop/src-tauri` выполните `cargo check`, чтобы обновить запись приложения в `Cargo.lock`.
4. Сверьте обе версии README, действующие инструкции и [историю обновлений](changelog-authoring.md).
5. Из корня проекта запустите проверку документации и пройдите [проверки изменений](operations.md#проверки-изменений).

   ```powershell
   .\.venv\Scripts\python.exe scripts/check_docs.py
   ```

6. Для кандидата создайте аннотированный тег `v<version>`. Сверьте номер в теге, установщике и манифесте. Публикация описана в [порядке выпуска](release-runbook.md).

### Что оставить без изменений

Не заменяйте номер сразу во всех файлах. В lock-файлах он может совпасть с версией зависимости.
У протоколов Character, Avatar и Voice, миграций SQLite, моделей и механизма извлечения памяти свои версии. Их меняют отдельно и проверяют на совместимость.

В архивных планах, старых таблицах, тестовых данных для миграций и [манифесте 0.4.1](version-manifest-v0.4.1.json) сохраните исходные номера.

## Каналы

| Формат | Когда использовать |
| --- | --- |
| `X.Y.Z` | Стабильный выпуск после проверок |
| `X.Y.Z-rc.N` | Кандидат для тестирования перед выпуском |
| `X.Y.Z-dev.N` | Локальная или ночная сборка |

Версии инструментов для сборки указаны в [описании окружения](dependencies.md#инструменты).

---

<a href="release-runbook.md"><img src="media/guide/nav/release-runbook-0a49a.png" width="169" alt="← Порядок выпуска"></a>
<a href="index.md"><img src="media/guide/nav/index-adda7.png" width="118" alt="Все разделы"></a>
<a href="release-checklist.md"><img src="media/guide/nav/release-checklist-12d3a.png" width="235" alt="Проверки перед выпуском →"></a>
