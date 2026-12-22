# Архив Unity 3D-аватара и инструкция по восстановлению

## Статус

Unity 3D-аватар **временно выведен** из активной разработки, пользовательского
интерфейса, сборки, поставки и обязательных зависимостей Iris до окончательного
прояснения вопросов лицензирования (Unity Runtime / Industry Customer, условия
распространения VRM и сторонних материалов).

Активные режимы отображения в Iris 0.10.0:

- **Iris Pixel** (`2d`) — нативная 2D-реализация без зависимости от Unity.
- **Bloom** (`bloom`) — нативный маскот в `apps/iris-tiny`.
- **Без аватара** (`none`) — отключение отображения аватара.

Отказ от Unity не затрагивает идентичность персонажа Iris, его иллюстрации,
брендинг и совместимый протокол внешних аватаров (`/ws/avatar` v1/v2 в
`apps/iris-core/src/avatar.rs` и `apps/protocol/`).

## Что сохранено в Git (публичный репозиторий)

| Путь | Содержимое |
| --- | --- |
| `archive/unity/avatar-unity/` | Исходный проект Unity (`Assets/`, `Packages/`, `ProjectSettings/`, `scripts/`, `README.md`, сцены, C#-код, `IRIS.vrm.meta` со стабильным GUID) |
| `archive/unity/build-support/avatar-private/build-unity.yml` | Шаблон GitHub Actions workflow для закрытой сборки Unity Player |
| `archive/unity/scripts/prepare_avatar_history.py` | Одноразовый инструмент аудита/фильтрации истории приватных ассетов |
| `Docs/archive/avatar-behavior.md` | Описание поведения и движений 3D-аватара |
| `Docs/archive/avatar-distribution.md` | Схема раздельной сборки публичного приложения и закрытого 3D Player |
| `Docs/archive/avatar-distribution-result-2026-10-24.md` | Отчёт об очистке веток от частных ресурсов |
| `Docs/archive/mixamo-distribution.md` | Заметка по условиям использования Mixamo |
| `Docs/archive/unity-source.md`, `Docs/archive/unity_avatar_runtime_v0.4.md` | Ранние архивные заметки |

Последний коммит с активной Unity-интеграцией в оболочке Tauri, React UI и
скриптах сборки: **`c3b6dfc8`** (ветка `codex/iris-rust-migration`).

## Замороженные версии инструментов и протокола

- **Unity Editor:** `2022.3.62f3` (модуль `Windows Build Support (Mono)`)
- **UniVRM:** `1.0`
- **uLipSync:** `3.1.5`
- **Animation Rigging:** `1.2.1`
- **Avatar Protocol:** `/ws/avatar` v1 и v2

## Локальные / приватные ресурсы (вне Git)

Частные и лицензионно ограниченные ресурсы **не хранятся** в публичном
репозитории и не должны попадать в индекс Git:

- VRM-модель `IRIS.vrm` (Kado / 柾木門).
- Анимации Mixamo (`Assets/NeuroAsistAvatar/Animations/*.fbx`) и производные
  данные (`Assets/NeuroAsistAvatar/Motion/Generated/Performances.asset*`).
- Скомпилированный Unity Player (`Builds/NeuroAsistAvatar/`).

Источники восстановления приватных ресурсов:

- Закрытый репозиторий `Gogowski/NeuroAsist-avatar-private`.
- Локальная исходная рабочая копия `D:/NeroPizda/NeuroAsist/apps/avatar-unity/`
  (проверена 2026-12-22 без изменений по SHA-256 против
  `Docs/distribution-components.json`):
  - `iris-vrm`: **1 / 1** совпадений (`IRIS.vrm`).
  - `mixamo`: **21 / 21** совпадений (19 `.fbx` + `Performances.asset` +
    `Performances.asset.meta`).
  - Готовый Player: `Builds/NeuroAsistAvatar/NeuroAsistAvatar.exe` (666 624 байт).
- Локальный архив проверенного релиза Player:
  `D:/NeroPizda/iris-private-release-player-20261204-45c5173b`
  (`public-renderer-source.json`, `public-renderer.zip`, `source`,
  `verified-player`).

## Пошаговое восстановление

1. **Возврат проекта в рабочее дерево (в отдельной ветке / checkout):**
   ```powershell
   git mv archive/unity/avatar-unity apps/avatar-unity
   ```
   При необходимости вернуть шаблон workflow и скрипт:
   ```powershell
   git mv archive/unity/build-support/avatar-private/build-unity.yml build-support/avatar-private/build-unity.yml
   git mv archive/unity/scripts/prepare_avatar_history.py scripts/prepare_avatar_history.py
   ```
2. **Импорт приватных ассетов в изолированный checkout** (не перезаписывает
   существующие файлы):
   ```powershell
   python scripts/avatar_assets.py check-public
   python scripts/avatar_assets.py record-source --output build/avatar-source.json
   python scripts/avatar_assets.py import-private --private D:\path\NeuroAsist-avatar-private
   ```
3. **Сборка Windows Player:**
   ```powershell
   $env:NEUROASIST_UNITY_EDITOR = 'C:\Program Files\Unity\Hub\Editor\2022.3.62f3\Editor\Unity.exe'
   .\apps\avatar-unity\scripts\build-windows.ps1
   python scripts/avatar_assets.py package-player `
     --player apps/avatar-unity/Builds/NeuroAsistAvatar `
     --source-record build/avatar-source.json `
     --archive build/iris-avatar-windows.zip
   ```
4. **Интеграция с оболочкой и UI:**
   - Либо восстановить удалённую Unity-интеграцию в Tauri/React/build-скриптах из
     коммита `c3b6dfc8` (с помощью `git show c3b6dfc8:<path>`).
   - Либо подключить внешний 3D-рендерер через сохранённый протокол
     `/ws/avatar` v1/v2 (`apps/iris-core/src/avatar.rs` и `apps/protocol/`).
5. **Проверка публичной границы перед любым коммитом:**
   ```powershell
   python scripts/avatar_assets.py check-public
   ```

## Условия перед возвратом в публичную поставку

- Подтверждение лицензионного статуса Unity Editor / Runtime и правила
  Industry Customer (см. `unity-packages` в `Docs/distribution-components.json`).
- Подтверждение условий распространения `IRIS.vrm` и всех встроенных анимаций
  Mixamo.
- Проверка отсутствия исходных `.vrm`, `.fbx`, `.unity`, `.asset` в итоговом
  артефакте (`scripts/avatar_assets.py check-player` / `check_release_artifact.py`).
