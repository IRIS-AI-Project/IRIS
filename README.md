<a id="top"></a>

<div align="right">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/lang-pill-ru.ru.dark.png">
    <img src="Docs/media/readme/lang-pill-ru.ru.light.png" height="32" alt="Русский">
  </picture>
  <a href="README.en.md">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/lang-pill-en.ru.dark.png">
      <img src="Docs/media/readme/lang-pill-en.ru.light.png" height="32" alt="English">
    </picture>
  </a>
</div>

<div align="center">
  <a href="https://iris-ai-project.github.io/iris-site/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/hero.ru.dark.png">
      <img src="Docs/media/readme/hero.ru.light.png" width="900" alt="Ирис — собеседница на компьютере">
    </picture>
  </a>

  <br><br>

  <a href="https://github.com/IRIS-AI-Project/IRIS/releases/download/v0.9.1/Iris_0.9.1_x64-setup.exe"><img src="Docs/media/readme/download.ru.svg" width="300" alt="Скачать Iris для Windows (x64)"></a>
  <br>
  <a href="https://github.com/IRIS-AI-Project/IRIS/releases/tag/v0.9.1">О релизе и проверке SHA-256</a>
  <br>
  <br>

  <a href="https://iris-ai-project.github.io/iris-site/"><img src="https://img.shields.io/badge/%D0%A1%D0%B0%D0%B9%D1%82-iris--site-c0a2f5?style=flat-square&labelColor=202024" alt="Сайт проекта"></a>
  <a href="VERSION"><img src="https://img.shields.io/badge/version-0.9.1-695b86?style=flat-square&label=%D0%B2%D0%B5%D1%80%D1%81%D0%B8%D1%8F&labelColor=202024" alt="Версия 0.9.1"></a>
  <a href="https://github.com/IRIS-AI-Project/IRIS/stargazers"><img src="https://img.shields.io/github/stars/IRIS-AI-Project/IRIS?style=flat-square&label=%D0%B7%D0%B2%D1%91%D0%B7%D0%B4%D1%8B&color=c0a2f5&labelColor=202024" alt="Звёзды на GitHub"></a>
  <a href="https://github.com/IRIS-AI-Project/IRIS/commits/v0.9.1"><img src="https://img.shields.io/github/last-commit/IRIS-AI-Project/IRIS/v0.9.1?style=flat-square&label=%D0%BE%D0%B1%D0%BD%D0%BE%D0%B2%D0%BB%D1%91%D0%BD&color=695b86&labelColor=202024" alt="Последний коммит"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/%D0%BB%D0%B8%D1%86%D0%B5%D0%BD%D0%B7%D0%B8%D1%8F-Apache--2.0-2c2b35?style=flat-square&labelColor=202024" alt="Apache 2.0"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-2c2b35?style=flat-square&labelColor=202024" alt="Windows 10 / 11 x64">

  <br><br>

  [Сайт](https://iris-ai-project.github.io/iris-site/) · [Разговор](#voice) · [Память и плагины](#capabilities) · [Экраны](#screens) · [Устройство](#stack) · [Запуск](#start) · [Статистика](#stats)
</div>

<br>

Ирис — голосовой и текстовый помощник для Windows с долгосрочной памятью и аватаром. Распознавание и озвучивание речи работают локально на вашем компьютере. За ответы отвечает внешний сервис модели, поэтому для общения нужны интернет и свой API-ключ. Iris 0.9.1 пока в предварительной версии. В публичной сборке предусмотрен только 2D-аватар. Сейчас приложение можно запустить из исходников ([статус выпуска](Docs/MILESTONES.md)).

<a id="overview"></a>

<div align="center">
  <a href="Docs/media/readme/screens/dialogue.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/stage-overview.ru.dark.webp">
      <img src="Docs/media/readme/stage-overview.ru.light.webp" width="900" alt="Диалог и контекст в одном окне: обзор, диалог и расходы">
    </picture>
  </a>
  <br>
  <sub>Снимки сделаны в окне <code>1135 × 760</code> с подготовленными разговорами и записями памяти. На некоторых снимках показан 3D-аватар из прежней сборки.</sub>
</div>

<a id="voice"></a>

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-voice.ru.dark.png">
    <img src="Docs/media/readme/sec-voice.ru.light.png" width="900" alt="Разговор и голос">
  </picture>
</div>

<div align="center">
  <a href="Docs/media/readme/screens/dialogue.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-voice.ru.dark.webp">
      <img src="Docs/media/readme/card-voice.ru.light.webp" width="900" alt="Голосом или текстом">
    </picture>
  </a>
</div>

Говорите голосом или пишите текстом — переключаться можно прямо в ходе беседы. Ирис сама определяет конец фразы, замолкает, если её перебить, и позволяет настроить темп и словарь произношений. В компании нескольких человек она понимает, когда обращаются к ней, при сомнении спрашивает *«Это мне?»* и не смешивает чужие слова с вашими фактами. 2D-аватар можно показать в диалоге или на рабочем столе. На рабочем столе доступны виды «По пояс» и «Целиком» ([о голосовом разговоре](Docs/live-conversation.md) · [настройка аватара](Docs/user-guide.md)).

<a id="capabilities"></a>

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-capabilities.ru.dark.png">
    <img src="Docs/media/readme/sec-capabilities.ru.light.png" width="900" alt="Память и возможности">
  </picture>
</div>

<div align="center">
  <a href="Docs/media/readme/screens/memory.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-memory.ru.dark.webp">
      <img src="Docs/media/readme/card-memory.ru.light.webp" width="900" alt="Память и настроение">
    </picture>
  </a>
</div>

Долгосрочная память хранится локально в SQLite и индексируется через **ChromaDB** — Ирис ищет нужные факты по смыслу, а у каждой записи есть ссылка на то самое сообщение из разговора. Вместе с памятью работает динамическое состояние: настроение и отношение меняются по ходу общения, а все заметки и события можно посмотреть или сбросить в разделе **«Состояние»**. Рядом лежат планы, напоминания и **«Взгляды Iris»**, а поиск по **Ctrl+K** ищет сразу по истории, памяти, планам и настройкам ([как устроена память](Docs/chroma-memory.md) · [руководство](Docs/user-guide.md)).

<div align="center">
  <a href="Docs/media/readme/screens/coding.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-tools.ru.dark.webp">
      <img src="Docs/media/readme/card-tools.ru.light.webp" width="900" alt="Файлы, игры и код">
    </picture>
  </a>
</div>

К разговору прикрепляются документы, таблицы, презентации, сканы PDF и изображения до **10 МБ** — сами файлы хранятся временно, а ответы и ссылки остаются в истории. На время игр игровой режим выгружает речевые модели из памяти, а экспериментальный **Coding Agent** можно подключить в разделе «Навыки». Он работает с кодом в отдельном Docker-контейнере и показывает diff до переноса правок ([Coding Agent](Docs/coding-agent.md)).

<div align="center">
  <a href="Docs/media/readme/screens/skills.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-plugins.ru.dark.webp">
      <img src="Docs/media/readme/card-plugins.ru.light.webp" width="900" alt="Навыки и плагины">
    </picture>
  </a>
</div>

В разделе **Навыки** уже работают веб-поиск, напоминания и быстрая правка выделенного текста — их можно включать и отключать по одному. Со временем набор плагинов будет пополняться, а дальше в Ирис появится маркетплейс, где каждый сможет написать собственный плагин под свои задачи и подключить готовые решения ([разработка навыков](Docs/skill-development.md) · [поиск и навыки](Docs/awareness.md)).

<a id="screens"></a>

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-screens.ru.dark.png">
    <img src="Docs/media/readme/sec-screens.ru.light.png" width="900" alt="Экраны">
  </picture>
  <a href="Docs/media/readme/screens/overview.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-screens.ru.dark.webp">
      <img src="Docs/media/readme/card-screens.ru.light.webp" width="900" alt="Обзор, Начало диалога, История и Расходы">
    </picture>
  </a>
</div>

<details>
<summary>Открыть все 14 экранов в полном размере</summary>

<br>

<p align="center">
  <a href="Docs/media/readme/screens/overview.png"><img src="Docs/media/readme/screens/overview.png" width="49%" alt="Обзор"></a>
  <a href="Docs/media/readme/screens/dialogue.png"><img src="Docs/media/readme/screens/dialogue.png" width="49%" alt="Диалог"></a>
</p>
<p align="center">
  <a href="Docs/media/readme/screens/chat-welcome.png"><img src="Docs/media/readme/screens/chat-welcome.png" width="49%" alt="Начало диалога"></a>
  <a href="Docs/media/readme/screens/memory.png"><img src="Docs/media/readme/screens/memory.png" width="49%" alt="Память"></a>
</p>
<p align="center">
  <a href="Docs/media/readme/screens/opinions.png"><img src="Docs/media/readme/screens/opinions.png" width="49%" alt="Взгляды Iris"></a>
  <a href="Docs/media/readme/screens/plans.png"><img src="Docs/media/readme/screens/plans.png" width="49%" alt="Планы"></a>
</p>
<p align="center">
  <a href="Docs/media/readme/screens/history.png"><img src="Docs/media/readme/screens/history.png" width="49%" alt="История"></a>
  <a href="Docs/media/readme/screens/state.png"><img src="Docs/media/readme/screens/state.png" width="49%" alt="Состояние"></a>
</p>
<p align="center">
  <a href="Docs/media/readme/screens/skills.png"><img src="Docs/media/readme/screens/skills.png" width="49%" alt="Навыки"></a>
  <a href="Docs/media/readme/screens/voice-settings.png"><img src="Docs/media/readme/screens/voice-settings.png" width="49%" alt="Настройки голоса"></a>
</p>
<p align="center">
  <a href="Docs/media/readme/screens/usage.png"><img src="Docs/media/readme/screens/usage.png" width="49%" alt="Расходы и запросы"></a>
  <a href="Docs/media/readme/screens/search.png"><img src="Docs/media/readme/screens/search.png" width="49%" alt="Поиск Ctrl+K"></a>
</p>
<p align="center">
  <a href="Docs/media/readme/screens/game-mode.png"><img src="Docs/media/readme/screens/game-mode.png" width="49%" alt="Игровой режим"></a>
  <a href="Docs/media/readme/screens/coding.png"><img src="Docs/media/readme/screens/coding.png" width="49%" alt="Coding Agent"></a>
</p>

</details>

<a id="stack"></a>

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-stack.ru.dark.png">
    <img src="Docs/media/readme/sec-stack.ru.light.png" width="900" alt="Стек и устройство">
  </picture>
  <a href="Docs/architecture.md">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-stack.ru.dark.png">
      <img src="Docs/media/readme/card-stack.ru.light.png" width="900" alt="Стек и устройство Iris">
    </picture>
  </a>
</div>

Tauri поднимает ядро на свободном порту `127.0.0.1` с временным токеном и передаёт ключи из Windows Credential Manager напрямую по `stdin`, без хранения секретов в `.env`. Переписка, память и настройки лежат в `%LOCALAPPDATA%\NeuroAsist`, запись с микрофона не пишется на диск, а резервные копии создаются и восстанавливаются в настройках ([архитектура](Docs/architecture.md) · [приватность](PRIVACY.md) · [безопасность](SECURITY.md)).

<details>
<summary>Каталоги репозитория</summary>

| Каталог | Содержание |
| :--- | :--- |
| `apps/desktop` | Оболочка Windows на Tauri |
| `apps/web` | Интерфейс на React и ресурсы 2D-аватара |
| `apps/backend` | Локальное ядро: диалог, речь, память и API |
| `apps/avatar-unity` | 3D-аватар на Unity для закрытых сборок |
| `apps/protocol` | Контракты персонажа и аватара |
| `Docs`, `scripts`, `tests` | Документация, утилиты и тесты |

</details>

<a id="posters"></a>

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-posters.ru.dark.png">
    <img src="Docs/media/readme/sec-posters.ru.light.png" width="900" alt="Постеры">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/posters-gallery.dark.png">
    <img src="Docs/media/readme/posters-gallery.light.png" width="900" alt="Постеры Iris">
  </picture>
</div>

<a id="start"></a>
<a id="запуск"></a>
<a id="системные-требования"></a>

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-start.ru.dark.png">
    <img src="Docs/media/readme/sec-start.ru.light.png" width="900" alt="Запуск">
  </picture>
  <a href="Docs/system-requirements.md">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-requirements.ru.dark.png">
      <img src="Docs/media/readme/card-requirements.ru.light.png" width="900" alt="Системные требования Iris">
    </picture>
  </a>
</div>

<br>

> <sub>Рекомендуемые требования — это конфигурация, на которой ведётся основная разработка и проходят локальные тесты.</sub>

В CPU-прогоне речевые модели заняли около **3,1 ГиБ ОЗУ** и **1,93 ГиБ** на диске; для ответов модели также нужны интернет и API-ключ. Для сборки из исходников понадобятся **Git**, **Python 3.12**, **Node.js 24 / npm 11**, stable Rust (`rust-toolchain.toml`), Microsoft C++ Build Tools (**Desktop development with C++**) и WebView2 Runtime ([требования Tauri](https://v2.tauri.app/start/prerequisites/) · [системные требования](Docs/system-requirements.md)).

```powershell
git clone -b v0.9.1 https://github.com/IRIS-AI-Project/IRIS.git Iris
cd Iris

py -3.12 -m venv .venv
.\.venv\Scripts\python.exe -m pip install --upgrade pip
.\.venv\Scripts\python.exe -m pip install -r requirements/torch-cpu.txt
.\.venv\Scripts\python.exe -m pip install -r requirements.txt

npm ci
npm ci --prefix apps/web
npm ci --prefix apps/desktop

if (-not (Test-Path .env)) { Copy-Item .env.example .env }
npm --prefix apps/desktop run dev
```

После запуска сохраните ключ диалоговой модели в **Настройки → Подключения → API-ключи**. Начать можно сразу текстом, а голос подключить позже. Для полного выхода нажмите **Выйти** в меню значка в трее ([диагностика](Docs/operations.md#диагностика)).

<details>
<summary>Дополнительно: CUDA STT, сборка Unity-аватара, Docker, браузерный режим и тесты</summary>

- **CUDA для GigaAM ONNX** ([проверка и откат](Docs/dependencies.md#gigaam-onnx-и-локальное-ускорение-stt)):
  ```powershell
  .\.venv\Scripts\python.exe -m pip uninstall -y onnxruntime
  .\.venv\Scripts\python.exe -m pip install -r requirements/stt-cuda.txt
  .\.venv\Scripts\python.exe scripts/check_python_dependencies.py --stt-cuda
  ```
- **Unity-аватар для закрытых сборок** (Unity 2022.3.62f3 + Windows Build Support Mono, [инструкция](apps/avatar-unity/README.md)):
  ```powershell
  $env:NEUROASIST_UNITY_EDITOR = 'C:\Program Files\Unity\Hub\Editor\2022.3.62f3\Editor\Unity.exe'
  npm --prefix apps/desktop run build:avatar
  ```
- **Docker для Coding Agent** ([инструкция](Docs/coding-agent.md)):
  ```powershell
  docker build -t neuroasist-coding:1.0.0 -f apps/backend/docker/coding.Dockerfile apps/backend/docker
  ```
- **Режим браузера** (`http://127.0.0.1:5173`, без доступа к Credential Manager):
  ```powershell
  .\.venv\Scripts\python.exe -m uvicorn main:app --host 127.0.0.1 --port 8000 --ws websockets-sansio --reload
  npm --prefix apps/web run dev
  ```
- **Проверки из корня репозитория**:
  ```powershell
  .\.venv\Scripts\python.exe -m pytest -q
  npm --prefix apps/web test
  npm --prefix apps/web run build
  npm --prefix apps/desktop run check
  .\.venv\Scripts\python.exe scripts/check_docs.py
  ```

</details>

<a id="stats"></a>

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-stats.ru.dark.png">
    <img src="Docs/media/readme/sec-stats.ru.light.png" width="900" alt="Статистика">
  </picture>

  <a href="https://www.star-history.com/#IRIS-AI-Project/IRIS&Date">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=IRIS-AI-Project/IRIS&type=Date&theme=dark">
      <img src="https://api.star-history.com/svg?repos=IRIS-AI-Project/IRIS&type=Date" width="840" alt="График звёзд репозитория IRIS-AI-Project/IRIS">
    </picture>
  </a>

  <br><br>

  <img src="https://img.shields.io/github/languages/code-size/IRIS-AI-Project/IRIS?style=flat-square&label=%D1%80%D0%B0%D0%B7%D0%BC%D0%B5%D1%80%20%D0%BA%D0%BE%D0%B4%D0%B0&color=c0a2f5&labelColor=202024" alt="Размер кода">
  <img src="https://img.shields.io/github/languages/top/IRIS-AI-Project/IRIS?style=flat-square&label=%D0%BE%D1%81%D0%BD%D0%BE%D0%B2%D0%BD%D0%BE%D0%B9%20%D1%8F%D0%B7%D1%8B%D0%BA&color=695b86&labelColor=202024" alt="Основной язык">
  <img src="https://img.shields.io/github/commit-activity/m/IRIS-AI-Project/IRIS?style=flat-square&label=%D0%BA%D0%BE%D0%BC%D0%BC%D0%B8%D1%82%D1%8B%20%2F%20%D0%BC%D0%B5%D1%81&color=c0a2f5&labelColor=202024" alt="Коммиты в месяц">
  <img src="https://img.shields.io/github/issues/IRIS-AI-Project/IRIS?style=flat-square&label=%D0%BE%D1%82%D0%BA%D1%80%D1%8B%D1%82%D1%8B%D0%B5%20issues&color=695b86&labelColor=202024" alt="Открытые issues">
</div>

<br>

<div align="center">
  <a href="Docs/index.md">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/footer.ru.dark.webp">
      <img src="Docs/media/readme/footer.ru.light.webp" width="900" alt="IRIS Project — bad1and, Gogowski и Claude">
    </picture>
  </a>

  <br>

  [Сайт](https://iris-ai-project.github.io/iris-site/) · [Документация](Docs/index.md) · [Дизайн](design.md) · [История изменений](CHANGELOG.md) · [Участие](CONTRIBUTING.md) · [Сторонние материалы](THIRD_PARTY_ASSETS.md) · [Наверх ↑](#top)
</div>
