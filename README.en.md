<a id="top"></a>

<div align="right">
  <a href="README.md">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/lang-pill-ru.en.dark.png">
      <img src="Docs/media/readme/lang-pill-ru.en.light.png" height="32" alt="Русский">
    </picture>
  </a>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/lang-pill-en.en.dark.png">
    <img src="Docs/media/readme/lang-pill-en.en.light.png" height="32" alt="English">
  </picture>
</div>

<div align="center">
  <a href="https://iris-ai-project.github.io/iris-site/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/hero.en.dark.png">
      <img src="Docs/media/readme/hero.en.light.png" width="900" alt="Iris — a companion on your desktop">
    </picture>
  </a>

  <br><br>

  <a href="https://github.com/IRIS-AI-Project/IRIS/releases/download/v0.9.1/Iris_0.9.1_x64-setup.exe"><img src="Docs/media/readme/download.en.svg" width="300" alt="Download Iris for Windows (x64)"></a>
  <br>
  <a href="https://github.com/IRIS-AI-Project/IRIS/releases/tag/v0.9.1">Release notes and SHA-256</a>
  <br>
  <br>

  <a href="https://iris-ai-project.github.io/iris-site/"><img src="https://img.shields.io/badge/site-iris--site-c0a2f5?style=flat-square&labelColor=202024" alt="Project website"></a>
  <a href="VERSION"><img src="https://img.shields.io/badge/version-0.9.1-695b86?style=flat-square&labelColor=202024" alt="Version 0.9.1"></a>
  <a href="https://github.com/IRIS-AI-Project/IRIS/stargazers"><img src="https://img.shields.io/github/stars/IRIS-AI-Project/IRIS?style=flat-square&label=stars&color=c0a2f5&labelColor=202024" alt="GitHub stars"></a>
  <a href="https://github.com/IRIS-AI-Project/IRIS/commits/v0.9.1"><img src="https://img.shields.io/github/last-commit/IRIS-AI-Project/IRIS/v0.9.1?style=flat-square&label=updated&color=695b86&labelColor=202024" alt="Last commit"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-2c2b35?style=flat-square&labelColor=202024" alt="Apache 2.0"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-2c2b35?style=flat-square&labelColor=202024" alt="Windows 10 / 11 x64">

  <br><br>

  [Website](https://iris-ai-project.github.io/iris-site/) · [Voice](#voice) · [Memory & plugins](#capabilities) · [Screens](#screens) · [Architecture](#stack) · [Getting started](#start) · [Stats](#stats)
</div>

<br>

Iris is a voice and text assistant for Windows with persistent memory and an avatar. Speech recognition and synthesis run locally. Replies come from an external model service, so conversations require internet access and your own API key. Iris 0.9.1 is still in preview. The public build includes only the 2D avatar. You can run Iris from source ([release status](Docs/MILESTONES.md)).

<a id="overview"></a>

<div align="center">
  <a href="Docs/media/readme/screens/dialogue.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/stage-overview.en.dark.webp">
      <img src="Docs/media/readme/stage-overview.en.light.webp" width="900" alt="Dialogue and context in one window: overview, dialogue, and usage">
    </picture>
  </a>
  <br>
  <sub>Screenshots use the Russian interface in a <code>1135 × 760</code> window with prepared example chats and memory records. Some screenshots show the 3D avatar from an earlier build.</sub>
</div>

<a id="voice"></a>

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-voice.en.dark.png">
    <img src="Docs/media/readme/sec-voice.en.light.png" width="900" alt="Voice & conversation">
  </picture>
</div>

<div align="center">
  <a href="Docs/media/readme/screens/dialogue.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-voice.en.dark.webp">
      <img src="Docs/media/readme/card-voice.en.light.webp" width="900" alt="Voice or text">
    </picture>
  </a>
</div>

Speak out loud or type — you can switch mid-conversation whenever you want. Iris detects the end of your turn, stops speaking if you interrupt, and lets you tune pacing and pronunciation rules. When multiple people are talking, she tells whether you're addressing her, asks *"Was that to me?"* when unsure, and keeps outside chatter out of your facts. You can show the 2D avatar in the conversation or on your desktop. The desktop avatar supports waist-up and full-body views ([voice conversation](Docs/live-conversation.md) · [avatar setup](Docs/user-guide.md)).

<a id="capabilities"></a>

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-capabilities.en.dark.png">
    <img src="Docs/media/readme/sec-capabilities.en.light.png" width="900" alt="Memory & capabilities">
  </picture>
</div>

<div align="center">
  <a href="Docs/media/readme/screens/memory.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-memory.en.dark.webp">
      <img src="Docs/media/readme/card-memory.en.light.webp" width="900" alt="Memory & mood">
    </picture>
  </a>
</div>

Long-term memory is stored locally in SQLite and indexed with **ChromaDB** — Iris retrieves facts by meaning and links each entry back to the exact message it came from. Alongside memory, her dynamic state tracks mood and relationship changes over the course of a conversation, which you can inspect or reset in **State**. Plans, desktop reminders, and **Iris's Views** live right beside memory, while **Ctrl+K** searches across history, memory, plans, and settings ([how memory works](Docs/chroma-memory.md) · [user guide](Docs/user-guide.md)).

<div align="center">
  <a href="Docs/media/readme/screens/coding.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-tools.en.dark.webp">
      <img src="Docs/media/readme/card-tools.en.light.webp" width="900" alt="Files, games & code">
    </picture>
  </a>
</div>

Attach documents, spreadsheets, presentations, scanned PDFs, and images up to **10 MB** directly to a conversation — uploaded files are temporary while answers and source links stay in history. Game Mode unloads speech models from memory while you play, and you can enable the experimental **Coding Agent** in Skills. It runs in an isolated Docker container and shows you a diff before touching any files ([Coding Agent](Docs/coding-agent.md)).

<div align="center">
  <a href="Docs/media/readme/screens/skills.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-plugins.en.dark.webp">
      <img src="Docs/media/readme/card-plugins.en.light.webp" width="900" alt="Skills & plugins">
    </picture>
  </a>
</div>

In **Skills**, Iris already supports web search, reminders, and quick edits on selected text — each one can be toggled individually. More built-in plugins will roll out in upcoming releases, followed by a plugin marketplace where anyone can write custom plugins for their own workflows ([skill development](Docs/skill-development.md) · [search & skills](Docs/awareness.md)).

<a id="screens"></a>

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-screens.en.dark.png">
    <img src="Docs/media/readme/sec-screens.en.light.png" width="900" alt="Screens">
  </picture>
  <a href="Docs/media/readme/screens/overview.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-screens.en.dark.webp">
      <img src="Docs/media/readme/card-screens.en.light.webp" width="900" alt="Overview, Start dialogue, History, and Usage">
    </picture>
  </a>
</div>

<details>
<summary>Open all 14 screens in full size</summary>

<br>

<p align="center">
  <a href="Docs/media/readme/screens/overview.png"><img src="Docs/media/readme/screens/overview.png" width="49%" alt="Overview"></a>
  <a href="Docs/media/readme/screens/dialogue.png"><img src="Docs/media/readme/screens/dialogue.png" width="49%" alt="Dialogue"></a>
</p>
<p align="center">
  <a href="Docs/media/readme/screens/chat-welcome.png"><img src="Docs/media/readme/screens/chat-welcome.png" width="49%" alt="Start dialogue"></a>
  <a href="Docs/media/readme/screens/memory.png"><img src="Docs/media/readme/screens/memory.png" width="49%" alt="Memory"></a>
</p>
<p align="center">
  <a href="Docs/media/readme/screens/opinions.png"><img src="Docs/media/readme/screens/opinions.png" width="49%" alt="Iris's Views"></a>
  <a href="Docs/media/readme/screens/plans.png"><img src="Docs/media/readme/screens/plans.png" width="49%" alt="Plans"></a>
</p>
<p align="center">
  <a href="Docs/media/readme/screens/history.png"><img src="Docs/media/readme/screens/history.png" width="49%" alt="History"></a>
  <a href="Docs/media/readme/screens/state.png"><img src="Docs/media/readme/screens/state.png" width="49%" alt="State"></a>
</p>
<p align="center">
  <a href="Docs/media/readme/screens/skills.png"><img src="Docs/media/readme/screens/skills.png" width="49%" alt="Skills"></a>
  <a href="Docs/media/readme/screens/voice-settings.png"><img src="Docs/media/readme/screens/voice-settings.png" width="49%" alt="Voice settings"></a>
</p>
<p align="center">
  <a href="Docs/media/readme/screens/usage.png"><img src="Docs/media/readme/screens/usage.png" width="49%" alt="Usage and requests"></a>
  <a href="Docs/media/readme/screens/search.png"><img src="Docs/media/readme/screens/search.png" width="49%" alt="Ctrl+K Search"></a>
</p>
<p align="center">
  <a href="Docs/media/readme/screens/game-mode.png"><img src="Docs/media/readme/screens/game-mode.png" width="49%" alt="Game Mode"></a>
  <a href="Docs/media/readme/screens/coding.png"><img src="Docs/media/readme/screens/coding.png" width="49%" alt="Coding Agent"></a>
</p>

</details>

<a id="stack"></a>

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-stack.en.dark.png">
    <img src="Docs/media/readme/sec-stack.en.light.png" width="900" alt="Stack & architecture">
  </picture>
  <a href="Docs/architecture.md">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-stack.en.dark.png">
      <img src="Docs/media/readme/card-stack.en.light.png" width="900" alt="Iris stack and architecture">
    </picture>
  </a>
</div>

Tauri launches the local backend on an open `127.0.0.1` port with an ephemeral token and passes secrets from Windows Credential Manager straight over `stdin` instead of writing keys to `.env`. Chat history, memory, and settings live under `%LOCALAPPDATA%\NeuroAsist`, microphone audio is never saved to disk, and encrypted/ZIP backups can be created and restored in settings ([architecture](Docs/architecture.md) · [privacy](PRIVACY.md) · [security](SECURITY.md)).

<details>
<summary>Repository structure</summary>

| Directory | Contents |
| :--- | :--- |
| `apps/desktop` | Windows shell built on Tauri |
| `apps/web` | React interface and 2D avatar assets |
| `apps/backend` | Local core: dialogue, speech, memory, and API |
| `apps/avatar-unity` | Unity 3D avatar for internal builds |
| `apps/protocol` | Character and avatar contracts |
| `Docs`, `scripts`, `tests` | Documentation, utilities, and test suites |

</details>

<a id="posters"></a>

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-posters.en.dark.png">
    <img src="Docs/media/readme/sec-posters.en.light.png" width="900" alt="Posters">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/posters-gallery.dark.png">
    <img src="Docs/media/readme/posters-gallery.light.png" width="900" alt="Iris posters">
  </picture>
</div>

<a id="start"></a>
<a id="getting-started"></a>
<a id="system-requirements"></a>

<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-start.en.dark.png">
    <img src="Docs/media/readme/sec-start.en.light.png" width="900" alt="Getting started">
  </picture>
  <a href="Docs/system-requirements.md">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-requirements.en.dark.png">
      <img src="Docs/media/readme/card-requirements.en.light.png" width="900" alt="Iris system requirements">
    </picture>
  </a>
</div>

<br>

> <sub>The recommended specs reflect the reference machine used for day-to-day development and local testing.</sub>

In an isolated CPU run, the local speech models used around **3.1 GiB of RAM** and **1.93 GiB** of disk space; replies from the dialogue model also need internet access and an API key. Running from source requires **Git**, **Python 3.12**, **Node.js 24 / npm 11**, stable Rust (`rust-toolchain.toml`), Microsoft C++ Build Tools (**Desktop development with C++**), and WebView2 Runtime ([Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) · [system requirements](Docs/system-requirements.md)).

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

Once launched, add your dialogue model key under **Settings → Connections → API Keys**. You can start typing right away and turn on voice later. To quit completely, choose **Quit** from the system tray menu ([diagnostics](Docs/operations.md#диагностика)).

<details>
<summary>Optional: CUDA STT, Unity avatar build, Docker, browser dev mode, and checks</summary>

- **CUDA for GigaAM ONNX** ([verification & rollback](Docs/dependencies.md#gigaam-onnx-и-локальное-ускорение-stt)):
  ```powershell
  .\.venv\Scripts\python.exe -m pip uninstall -y onnxruntime
  .\.venv\Scripts\python.exe -m pip install -r requirements/stt-cuda.txt
  .\.venv\Scripts\python.exe scripts/check_python_dependencies.py --stt-cuda
  ```
- **Unity avatar for internal builds** (Unity 2022.3.62f3 + Windows Build Support Mono, [guide](apps/avatar-unity/README.md)):
  ```powershell
  $env:NEUROASIST_UNITY_EDITOR = 'C:\Program Files\Unity\Hub\Editor\2022.3.62f3\Editor\Unity.exe'
  npm --prefix apps/desktop run build:avatar
  ```
- **Docker for Coding Agent** ([guide](Docs/coding-agent.md)):
  ```powershell
  docker build -t neuroasist-coding:1.0.0 -f apps/backend/docker/coding.Dockerfile apps/backend/docker
  ```
- **Browser dev mode** (`http://127.0.0.1:5173`, without Windows Credential Manager):
  ```powershell
  .\.venv\Scripts\python.exe -m uvicorn main:app --host 127.0.0.1 --port 8000 --ws websockets-sansio --reload
  npm --prefix apps/web run dev
  ```
- **Checks from the repository root**:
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
    <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/sec-stats.en.dark.png">
    <img src="Docs/media/readme/sec-stats.en.light.png" width="900" alt="Project stats">
  </picture>

  <a href="https://www.star-history.com/#IRIS-AI-Project/IRIS&Date">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=IRIS-AI-Project/IRIS&type=Date&theme=dark">
      <img src="https://api.star-history.com/svg?repos=IRIS-AI-Project/IRIS&type=Date" width="840" alt="Star History Chart for IRIS-AI-Project/IRIS">
    </picture>
  </a>

  <br><br>

  <img src="https://img.shields.io/github/languages/code-size/IRIS-AI-Project/IRIS?style=flat-square&label=code%20size&color=c0a2f5&labelColor=202024" alt="Code size">
  <img src="https://img.shields.io/github/languages/top/IRIS-AI-Project/IRIS?style=flat-square&label=top%20language&color=695b86&labelColor=202024" alt="Top language">
  <img src="https://img.shields.io/github/commit-activity/m/IRIS-AI-Project/IRIS?style=flat-square&label=commits%20%2F%20month&color=c0a2f5&labelColor=202024" alt="Commits per month">
  <img src="https://img.shields.io/github/issues/IRIS-AI-Project/IRIS?style=flat-square&label=open%20issues&color=695b86&labelColor=202024" alt="Open issues">
</div>

<br>

<div align="center">
  <a href="Docs/index.md">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/footer.en.dark.webp">
      <img src="Docs/media/readme/footer.en.light.webp" width="900" alt="IRIS Project — bad1and, Gogowski & Claude">
    </picture>
  </a>

  <br>

  [Website](https://iris-ai-project.github.io/iris-site/) · [Documentation](Docs/index.md) · [Design](design.md) · [Changelog](CHANGELOG.md) · [Contributing](CONTRIBUTING.md) · [Third-party assets](THIRD_PARTY_ASSETS.md) · [Back to top ↑](#top)
</div>
