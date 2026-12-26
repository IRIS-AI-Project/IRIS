# Iris Desktop Shell

> [!NOTE]
> Iris 0.10.0 uses the native Rust Core ([`apps/iris-core`](../iris-core/)) by default and supports three active avatar modes: **Iris Pixel** (`2d`), **Bloom** (`bloom`, via [`apps/iris-tiny`](../iris-tiny/README.md)), and **No avatar** (`none`). The Unity 3D project is temporarily archived in [`archive/unity/`](../../archive/unity/RESTORE.md). Set `NEUROASIST_BACKEND=python` to run the legacy Python backend for parity checks or rollback.

The desktop shell is a Tauri 2 application around the React UI and Rust core. It starts the core on a randomly selected loopback port, injects an ephemeral token into the WebView before React starts, and terminates its managed child processes on exit.

## Development

Run all commands from the repository root. First prepare Python, Node.js,
Rust, Microsoft C++ Build Tools and WebView2 using
[the dependency guide](../../Docs/dependencies.md). The CPU profile is the
default; [hardware requirements](../../Docs/system-requirements.md) distinguish
estimated minimums from the reference computer. Install the root npm package
as well (`npm ci`).

```powershell
npm ci --prefix apps/desktop
npm ci --prefix apps/web
```

Build the native binaries and start the development shell from the repository root.

```powershell
cargo build --release --manifest-path apps/iris-core/Cargo.toml --locked
cargo build --release --manifest-path apps/iris-model/Cargo.toml --locked
cargo build --release --manifest-path apps/iris-tiny/Cargo.toml --locked
npm --prefix apps/desktop run dev
```

The shell starts Vite and the selected backend. Rust is the default. Set `NEUROASIST_RUST_CORE_EXECUTABLE` or `IRIS_TINY_EXECUTABLE` to an absolute path to test a specific build.

In a debug shell, the native worker and its ONNX files can come from the matching `apps/iris-model/target` build or `artifacts/iris-model-runtime`. If the runtime or frontends are missing, the shell also checks the checkout’s `.venv/Lib/site-packages` for the CPU runtime, GigaAM frontend and Silero VAD. Explicit environment paths take priority. Release builds use the packaged runtime.

Unity 3D is archived. See the [restore guide](../../archive/unity/RESTORE.md) for historical material.

## Keyboard shortcuts

Open **Keyboard shortcuts** in **Settings** to view and change bindings. These in-app defaults work while Iris is focused:

| Action | Default shortcut |
| --- | --- |
| Search | Ctrl+K |
| Open settings | Ctrl+, |
| Open chat / history / memory / plans | Ctrl+Shift+1 / 2 / 3 / 4 |
| Collapse or expand the sidebar | Ctrl+Shift+B |
| Focus the chat composer | Ctrl+Shift+L |
| Mute or unmute the microphone during a live conversation | Ctrl+Shift+M |
| Mute or unmute Iris's voice | Ctrl+Shift+S |
| Stop Iris's speech | Ctrl+Shift+X |

The shortcuts use physical key positions, so they behave the same with Russian and English keyboard layouts. Holding a shortcut does not repeat its action. Standard editing and window shortcuts are protected; `Ctrl+Alt` combinations require `Shift` to avoid interfering with AltGr. Enter / Shift+Enter in the composer and Esc in dialogs cannot be reassigned.

System-wide **Show Iris window** and **Show / hide avatar** shortcuts have no default binding. Assign them on the same settings page. The tray menu can perform both actions without a shortcut. When recording a binding, Esc cancels it; leaving settings also discards the recording without saving. See the [user guide](../../Docs/user-guide.md#сочетания-клавиш) for shortcut conflict and reset behavior.

## Avatar and tray

Closing the main window leaves Iris running. An enabled Pixel inside the conversation moves to a temporary desktop window until Iris is reopened. An existing desktop Pixel or Bloom keeps its window. Hidden and disabled avatars stay hidden. Use **Quit** in the tray to stop Iris.

Pixel uses the conversation bridge in the hidden main view. With Bloom or no visible avatar, the shell can release the main WebView after receiving the composer draft. Unsaved settings can keep it alive. The draft stays in process memory and belongs to its original conversation.

## Programs on Windows

Use the tray, **Ctrl+K → Программы**, the [Tiny wheel](../iris-tiny/README.md), or `--programs`. The last option requests navigation only. Launch targets come from local shortcuts without arguments. Package search and changes use WinGet. Every launch, installation and removal requires a native confirmation with the exact path or package ID. Safe Mode disables these operations.

## Safe Mode and recovery

Start the desktop binary with `--safe-mode` to skip avatars and backend model preloads. A crashed core is reported to the WebView. The `restart_core` command supports recovery from the UI.

## Windows release build

The release script builds the native core, model worker, Tiny and the Tauri shell. Prepare the pinned runtime files required by [stage_native_runtime.py](../../scripts/stage_native_runtime.py) first. Use a fresh artifact directory.

```powershell
.\scripts\build-desktop-release.ps1 -AppOnly -ArtifactDirectory artifacts/local-review
```

Omit `-AppOnly` to also build the installer. See the [Rust review and test instructions](../../Docs/iris-rust-review.md) and [release checklist](../../Docs/release-checklist.md).
