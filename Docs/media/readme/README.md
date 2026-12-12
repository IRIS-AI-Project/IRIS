# Материалы главного README

Баннеры, карточки и скруглённые снимки интерфейса для [`README.md`](../../../README.md) и [`README.en.md`](../../../README.en.md) собираются локально генератором `render_unified.py` в светлой и тёмной темах для русской (`.ru.`) и английской (`.en.`) версий.

## Снимки интерфейса (`screens/`)

Снимки сняты в окне `1135 × 760` логических px (WebView2 100%, тема графитовая) в отдельном профиле с подготовленными примерами разговоров, памяти и состояния. Галерея включает снимки интерфейса из прежних сборок. Публичная сборка Iris 0.9.1 использует 2D-аватар.

| Файл | Раздел |
| :--- | :--- |
| [overview.png](screens/overview.png) | Обзор |
| [dialogue.png](screens/dialogue.png) | Диалог с 3D-аватаром и субтитрами ответа в прежней сборке |
| [chat-welcome.png](screens/chat-welcome.png) | Экран перед началом разговора |
| [memory.png](screens/memory.png) | Память на SQLite и ChromaDB |
| [opinions.png](screens/opinions.png) | Взгляды Iris |
| [plans.png](screens/plans.png) | Планы и напоминания |
| [history.png](screens/history.png) | История диалогов |
| [state.png](screens/state.png) | Состояние, настроение и отношения |
| [skills.png](screens/skills.png) | Навыки и подключаемые возможности |
| [voice-settings.png](screens/voice-settings.png) | Настройки голоса |
| [usage.png](screens/usage.png) | Расходы и запросы |
| [search.png](screens/search.png) | Поиск Ctrl+K |
| [game-mode.png](screens/game-mode.png) | Игровой режим в прежней сборке |
| [coding.png](screens/coding.png) | Coding Agent |

## Иллюстрации и анимации

- Постеры и маскоты Ирис взяты из лендинга проекта и [`apps/web/public/brand/README.md`](../../../apps/web/public/brand/README.md); использованы локальные шрифты `Days One Regular` и `Geologica Variable` из `THIRD_PARTY_ASSETS.md`.
- Анимированные карточки (`stage-overview`, `card-voice`, `card-memory`, `card-tools`, `card-plugins`, `card-screens`, `footer`) закодированы в Animated WebP с полными ключевыми кадрами (`kmin=1, kmax=1`).
- Портреты и маскот в футере: `bad1and`, `Gogowski` и `Claude` (см. [`THIRD_PARTY_ASSETS.md`](../../../THIRD_PARTY_ASSETS.md)).
