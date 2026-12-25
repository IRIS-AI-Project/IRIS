"""Smoke-test the built Windows shell, Core and Tiny with disposable profiles.

Build each Rust binary in debug mode first, with tauri/custom-protocol for
the shell after building apps/web. No voice hardware or cloud API is needed.
"""
import csv
import ctypes
from ctypes import wintypes as w
import hashlib
import json
import msvcrt
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import time
import uuid

ROOT = Path(__file__).resolve().parents[1]
DESKTOP = ROOT / "apps/desktop/src-tauri/target/debug/neuroasist-desktop.exe"
CORE = ROOT / "apps/iris-core/target/debug/iris-core.exe"
TINY = ROOT / "apps/iris-tiny/target/debug/IrisTiny.exe"
user = ctypes.WinDLL("user32", use_last_error=True)
enum_callback = ctypes.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
user.GetWindowThreadProcessId.argtypes = [w.HWND, ctypes.POINTER(w.DWORD)]
user.GetWindowLongW.argtypes = [w.HWND, ctypes.c_int]
user.GetWindowTextW.argtypes = [w.HWND, w.LPWSTR, ctypes.c_int]
user.GetClassNameW.argtypes = [w.HWND, w.LPWSTR, ctypes.c_int]
user.IsWindowVisible.argtypes = [w.HWND]
user.PostMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]


def running(name):
    result = subprocess.check_output(["tasklist.exe", "/FI", f"IMAGENAME eq {name}", "/FO", "CSV", "/NH"],
                                     creationflags=subprocess.CREATE_NO_WINDOW)
    return {int(row[1]) for row in csv.reader(result.decode(errors="replace").splitlines())
            if len(row) >= 2 and row[0].lower() == name.lower()}


def windows(pid):
    found = {}

    @enum_callback
    def collect(hwnd, _):
        owner = w.DWORD()
        user.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if not user.IsWindowVisible(hwnd):
            return True
        text = ctypes.create_unicode_buffer(128)
        if owner.value == pid:
            user.GetWindowTextW(hwnd, text, len(text))
            if text.value == "Iris":
                topmost = user.GetWindowLongW(hwnd, -20) & 8
                found["pixel" if topmost else "main"] = hwnd
        else:
            user.GetClassNameW(hwnd, text, len(text))
            if text.value == "IrisTiny.Bloom":
                found["bloom"] = hwnd
        return True

    user.EnumWindows(collect, 0)
    return found


def open_programs_from_pipe():
    """Probe the isolated default channel and open the UI without running a program."""
    base = Path(os.environ["LOCALAPPDATA"])
    if not base.name.startswith("iris-tray-") or os.environ.get("IRIS_TEST_PROFILE") != str(base):
        raise SystemExit("Expected a disposable tray test profile.")
    profile = base / "NeuroAsist"
    key = f"{os.environ['USERNAME']}|{profile}"
    key = key.translate(str.maketrans("ABCDEFGHIJKLMNOPQRSTUVWXYZ", "abcdefghijklmnopqrstuvwxyz"))
    suffix = hashlib.sha256(key.encode()).hexdigest()[:16]
    pipe = rf"\\.\pipe\IrisCore.v1.{suffix}"
    with open(pipe, "r+b", buffering=0) as stream:
        def send(**params):
            data = json.dumps(params).encode()
            stream.write(struct.pack("<I", len(data)) + data)

        def receive():
            length, = struct.unpack("<I", stream.read(4))
            assert 0 < length <= 1024 * 1024
            return json.loads(stream.read(length))

        send(type="hello", protocol_version=1, client="iris-test", pid=os.getpid())
        assert receive()["type"] == "hello_ack"
        # Tiny, this test and one idle server instance must all be present.
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        handle = w.HANDLE(msvcrt.get_osfhandle(stream.fileno()))
        count = w.DWORD()
        for _ in range(20):
            if not kernel.GetNamedPipeHandleStateW(handle, None, ctypes.byref(count), None, None, None, 0):
                raise ctypes.WinError(ctypes.get_last_error())
            if count.value >= 3:
                break
            time.sleep(.15)
        assert count.value >= 3, "Bloom did not connect to Core"
        send(type="toggle_mute", muted=True)
        assert receive()["muted"]
        send(type="snapshot")
        assert receive()["muted"]
        send(type="open_programs")
        send(type="snapshot")
        assert receive()["type"] == "snapshot"
        print("PASS Bloom IPC, microphone mute and Programs request", flush=True)


def check(engine, placement, visible=True):
    if any(running(name) for name in ("Iris.exe", DESKTOP.name, TINY.name, CORE.name)):
        raise RuntimeError("Another Iris instance is running. No windows were changed.")
    with tempfile.TemporaryDirectory(prefix="iris-tray-", ignore_cleanup_errors=True) as temp:
        profile = Path(temp) / "NeuroAsist" if engine == "bloom" else Path(temp)
        profile.mkdir(exist_ok=True)
        settings = dict(avatar_engine=engine, avatar_placement=placement, avatar_in_app_visible=visible,
                        avatar_overlay_visible=visible and placement != "in_app", fast_startup_enabled=True,
                        voice_tts_enabled=False, voice_preparation_mode="ask", avatar_overlay_always_on_top=True)
        path = profile / "settings.json"
        path.write_text(json.dumps(dict(schema_version=1, settings=settings)), encoding="utf-8")
        env = dict(os.environ, NEUROASIST_APP_DATA_DIR=temp, LOCALAPPDATA=temp, APPDATA=temp,
                   NEUROASIST_RUST_CORE_EXECUTABLE=str(CORE), IRIS_TINY_EXECUTABLE=str(TINY),
                   NEUROASIST_BACKEND="rust", WEBVIEW2_USER_DATA_FOLDER=str(profile / "webview2"),
                   IRIS_IPC_PIPE_NAME=r"\\.\pipe\iris-tray-" + uuid.uuid4().hex)
        env.pop("NEUROASIST_CORE_EXECUTABLE", None)
        if engine == "bloom":
            env.pop("NEUROASIST_APP_DATA_DIR")
            env.pop("IRIS_IPC_PIPE_NAME")
            env["IRIS_TEST_PROFILE"] = temp
        proc = subprocess.Popen([DESKTOP], env=env, creationflags=subprocess.CREATE_NO_WINDOW)

        def wait(expected):
            deadline = time.monotonic() + 16
            while time.monotonic() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError(f"Shell exited with {proc.returncode}")
                current = windows(proc.pid)
                if set(current) == expected:
                    return current
                time.sleep(.15)
            raise AssertionError((engine, placement, expected, windows(proc.pid)))

        try:
            avatar = {"bloom"} if engine == "bloom" else {"pixel"} if engine == "2d" and visible else set()
            opened = {"main"} | (avatar if placement != "in_app" else set())
            initial = wait(opened)
            time.sleep(2)
            core = running(CORE.name)
            assert len(core) == 1, core
            assert user.PostMessageW(initial["main"], 0x0010, 0, 0)  # WM_CLOSE
            in_tray = wait(avatar)
            time.sleep(1)
            assert set(windows(proc.pid)) == avatar
            if placement != "in_app" and avatar:
                key = next(iter(avatar))
                assert initial[key] == in_tray[key], "The avatar window was recreated"
            command = [sys.executable, __file__, "--programs-probe"] if engine == "bloom" else [DESKTOP]
            subprocess.run(command, check=True, timeout=10, env=env, creationflags=subprocess.CREATE_NO_WINDOW)
            wait(opened)
            time.sleep(1)
            assert set(windows(proc.pid)) == opened
            assert running(CORE.name) == core
            saved = json.loads(path.read_text(encoding="utf-8"))["settings"]
            if engine == "bloom":
                assert saved["voice_muted"]
            for key in ("avatar_engine", "avatar_placement", "avatar_overlay_visible", "avatar_in_app_visible"):
                assert saved[key] == settings[key], key
            print(f"PASS {engine} {placement} visible={visible}", flush=True)
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=10)
            time.sleep(1)


if __name__ == "__main__":
    if sys.argv[1:] == ["--programs-probe"]:
        open_programs_from_pipe()
        raise SystemExit
    for executable in (DESKTOP, CORE, TINY):
        if not executable.is_file():
            raise SystemExit(f"Build {executable} first")
    check("2d", "in_app")
    check("2d", "desktop_overlay")
    check("bloom", "desktop_overlay")
    check("2d", "in_app", False)
    check("none", "desktop_overlay")
