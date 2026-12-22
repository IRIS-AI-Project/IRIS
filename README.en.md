<a id="top"></a>

**Local test build 0.10.0-rc.1.** Windows 10/11 x64 with WebView2 runs the Rust core on CPU without Python, PyTorch, Unity or developer tools. Check SHA256SUMS.txt and run the unsigned installer in a disposable VM. Text chat requires a provider key for replies. Voice and E5 downloads are optional. Choose Iris Pixel, Bloom or no avatar. Back up the entire test profile before upgrading. Live audio, GPU, upgrade and removal still need qualification. Download links and measurements below refer to the published 0.9.1 release.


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
  <a href="https://github.com/IRIS-AI-Project/IRIS/releases/tag/v0.9.1"><img src="https://img.shields.io/badge/release-0.9.1-695b86?style=flat-square&labelColor=202024" alt="Published release 0.9.1"></a>
  <a href="https://github.com/IRIS-AI-Project/IRIS/stargazers"><img src="https://img.shields.io/github/stars/IRIS-AI-Project/IRIS?style=flat-square&label=stars&color=c0a2f5&labelColor=202024" alt="GitHub stars"></a>
  <a href="https://github.com/IRIS-AI-Project/IRIS/commits/v0.9.1"><img src="https://img.shields.io/github/last-commit/IRIS-AI-Project/IRIS/v0.9.1?style=flat-square&label=updated&color=695b86&labelColor=202024" alt="Last commit"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-2c2b35?style=flat-square&labelColor=202024" alt="Apache 2.0"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-2c2b35?style=flat-square&labelColor=202024" alt="Windows 10 / 11 x64">

  <br><br>

<a href="https://iris-ai-project.github.io/iris-site/"><img src="Docs/media/guide/nav/site.en.png" width="84" alt="Website"></a>
  <a href="#voice"><img src="Docs/media/guide/nav/voice.en.png" width="65" alt="Voice"></a>
  <a href="#capabilities"><img src="Docs/media/guide/nav/skills.en.png" width="64" alt="Skills"></a>
  <a href="#screens"><img src="Docs/media/guide/nav/screens.en.png" width="82" alt="Screens"></a>
  <a href="#stack"><img src="Docs/media/guide/nav/stack.en.png" width="114" alt="Architecture"></a>
  <a href="#start"><img src="Docs/media/guide/nav/start.en.png" width="134" alt="Getting started"></a>
  <a href="#stats"><img src="Docs/media/guide/nav/stats.en.png" width="64" alt="Stats"></a>
</div>

<br>

Iris is a Windows assistant you can talk to or type to. She remembers details from past conversations and can remind you about upcoming plans. Replies require an internet connection and your own DeepSeek API key. Speech recognition and synthesis run on your PC.

The Windows installer includes a [2D desktop avatar](Docs/avatar-2d.md). The Unity 3D avatar shown in some screenshots is temporarily unavailable in 0.9.1. Game Mode can unload speech models to free up memory while you play. [What’s new in 0.9.1](CHANGELOG.md)

<a id="overview"></a>

<div align="center">
  <a href="Docs/media/readme/screens/dialogue.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/stage-overview.en.dark.webp">
      <img src="Docs/media/readme/stage-overview.en.light.webp" width="900" alt="Dialogue and context in one window: overview, dialogue, and usage">
    </picture>
  </a>
  <br>
  <sub>Screenshots use the Russian interface in a <code>1135 × 760</code> window with prepared example chats and memory records.</sub>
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

Switch between voice and text in the same conversation. If you interrupt, Iris stops speaking to listen. In a [group conversation](Docs/live-conversation.md), she may ask “Was that for me?” You can adjust her speaking rate and teach her how to pronounce names.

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

Press **Ctrl+K** to find a past message, reminder, or setting. Open **Memory** to review what Iris remembers and trace a fact back to the conversation. **State** shows changes in mood and rapport. [How memory works](Docs/chroma-memory.md)

<div align="center">
  <a href="Docs/media/readme/screens/coding.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-tools.en.dark.webp">
      <img src="Docs/media/readme/card-tools.en.light.webp" width="900" alt="Files, games & code">
    </picture>
  </a>
</div>

Attach a document, spreadsheet, presentation, PDF, or image up to **10 MB**. [The entire file goes to DeepSeek](PRIVACY.md#вложения-в-диалоге) as soon as you attach it, before you send your question.

The experimental [Coding Agent](Docs/coding-agent.md) runs tasks in Docker. You can review the changes before applying them to your project.

<div align="center">
  <a href="Docs/media/readme/screens/skills.png">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="Docs/media/readme/card-plugins.en.dark.webp">
      <img src="Docs/media/readme/card-plugins.en.light.webp" width="900" alt="Skills & plugins">
    </picture>
  </a>
</div>

In **Skills**, you can turn [web search](Docs/awareness.md), reminders, and text editing on or off individually. For example, select a paragraph in your editor and ask Iris to shorten it. [Developing a skill](Docs/skill-development.md)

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

Tauri starts the backend on a local port and reads API keys from Windows Credential Manager. Chat history, memory, and settings are stored in `%LOCALAPPDATA%\NeuroAsist` ([architecture](Docs/architecture.md) · [privacy](PRIVACY.md) · [security](SECURITY.md)).

<details>
<summary>Repository structure</summary>

| Directory | Contents |
| :--- | :--- |
| `apps/desktop` | Windows shell built on Tauri 2 (launches Rust Core and avatar hosts) |
| `apps/web` | React 19 / TypeScript / Vite interface (including Iris Pixel 2D) |
| `apps/iris-core` | Primary native Rust core (dialogue, memory, voice, API, SQLite v22) |
| `apps/iris-model` | Isolated model workers (ONNX Runtime: GigaAM, Silero VAD, Smart Turn, RUAccent, TeraTTSv2, E5) |
| `apps/iris-ipc` | Shared local IPC transport (Windows Named Pipe) |
| `apps/iris-tiny` | Native Win32 Bloom mascot and quick-actions panel |
| `apps/protocol` | Character and external avatar protocol contracts |
| `apps/backend` | Legacy Python backend (retained for parity checks, diagnostics, and rollback) |
| `archive/` | Temporarily archived and concluded components (`archive/unity/`, `archive/experiments/qwen3-tts/`) |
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

For everyday use, download the [Windows installer](https://github.com/IRIS-AI-Project/IRIS/releases/tag/v0.9.1). It is unsigned. [Verify its SHA-256 checksum](Docs/user-guide.md#как-проверить-установщик) before running it.

### Running from source

These commands check out the 0.9.1 release tag. The branch with the same name points to a different commit.

In a CPU test, the backend with speech models loaded used about **3.1 GiB of RAM**. The models take up **1.93 GiB** on disk.

Running from source requires **Git**, **Python 3.12**, **Node.js 24 / npm 11**, stable Rust (`rust-toolchain.toml`), Microsoft C++ Build Tools (**Desktop development with C++**), and WebView2 Runtime ([Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) · [system requirements](Docs/system-requirements.md)).

```powershell
git clone --no-checkout https://github.com/IRIS-AI-Project/IRIS.git Iris
cd Iris
git switch --detach refs/tags/v0.9.1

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
<summary>Optional: CUDA STT, archived Unity, Docker, browser dev mode, and checks</summary>

- **CUDA for GigaAM ONNX** ([verification & rollback](Docs/dependencies.md#gigaam-onnx-и-локальное-ускорение-stt)):
  ```powershell
  .\.venv\Scripts\python.exe -m pip uninstall -y onnxruntime
  .\.venv\Scripts\python.exe -m pip install -r requirements/stt-cuda.txt
  .\.venv\Scripts\python.exe scripts/check_python_dependencies.py --stt-cuda
  ```
- **Unity avatar (archived):** temporarily removed from the active build pending licensing clarification. Sources, workflow template, and restore guide are preserved in [`archive/unity/RESTORE.md`](archive/unity/RESTORE.md).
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

<a href="https://iris-ai-project.github.io/iris-site/"><img src="Docs/media/guide/nav/site.en.png" width="84" alt="Website"></a>
  <a href="Docs/index.md"><img src="Docs/media/guide/nav/docs.en.png" width="134" alt="Documentation"></a>
  <a href="design.md"><img src="Docs/media/guide/nav/design.en.png" width="75" alt="Design"></a>
  <a href="CHANGELOG.md"><img src="Docs/media/guide/nav/news.en.png" width="102" alt="Changelog"></a>
  <a href="CONTRIBUTING.md"><img src="Docs/media/guide/nav/contribute.en.png" width="116" alt="Contributing"></a>
  <a href="THIRD_PARTY_ASSETS.md"><img src="Docs/media/guide/nav/credits.en.png" width="78" alt="Credits"></a>
  <a href="#top"><img src="Docs/media/guide/nav/top.en.png" width="121" alt="Back to top ↑"></a>
</div>
