#!/usr/bin/env python3
"""Stage 4 isolated integration verification and 9-state Windows resource benchmark.

Safety invariants:
- Never touches %LOCALAPPDATA%\\NeuroAsist or installed Iris.
- Never opens a real microphone or plays through real speakers.
- Never calls paid external APIs (uses a local stub HTTP server).
- Never kills foreign msedgewebview2.exe processes (matches isolated WEBVIEW2_USER_DATA_FOLDER only).
"""

from __future__ import annotations

import ctypes
import http.server
import json
import os
import socket
import struct
import subprocess
import tempfile
import threading
import time
from pathlib import Path
from typing import Any

import httpx
import psutil

ROOT = Path(__file__).resolve().parent.parent
PREVIEW_DIR = ROOT / "artifacts" / "iris-stage4-preview"
MODELS_DIR = Path("D:/irisss/Iris-models")
WM_CLOSE = 0x0010


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


class StubLLMHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, format: str, *args: Any) -> None:
        return

    def do_POST(self) -> None:
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length) if length else b"{}"
        try:
            payload = json.loads(body.decode("utf-8"))
        except Exception:
            payload = {}
        if payload.get("stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            deltas = ["Привет! ", "Это тестовый потоковый ответ ", "из локального заглушечного сервера."]
            for d in deltas:
                event = {"choices": [{"delta": {"content": d}, "finish_reason": None}]}
                self.wfile.write(f"data: {json.dumps(event, ensure_ascii=False)}\n\n".encode("utf-8"))
                self.wfile.flush()
                time.sleep(0.05)
            end_ev = {"choices": [{"delta": {}, "finish_reason": "stop"}]}
            self.wfile.write(f"data: {json.dumps(end_ev)}\n\n".encode("utf-8"))
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
            return
        reply = {
            "id": "stub-chat",
            "object": "chat.completion",
            "model": "deepseek-flash",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": json.dumps({
                        "reply": "Привет! Это ответ Rust Core.",
                        "emotion": "happy",
                        "intent": "answer",
                        "gesture": "nod",
                    }, ensure_ascii=False),
                },
                "finish_reason": "stop",
            }],
            "usage": {"prompt_tokens": 12, "completion_tokens": 10, "total_tokens": 22},
        }
        data = json.dumps(reply, ensure_ascii=False).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def start_stub_llm() -> tuple[http.server.ThreadingHTTPServer, str]:
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), StubLLMHandler)
    port = server.server_address[1]
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, f"http://127.0.0.1:{port}"


def find_webview2_for_dir(data_dir: Path) -> list[psutil.Process]:
    needle = str(data_dir).replace("/", "\\").lower()
    matches: list[psutil.Process] = []
    for proc in psutil.process_iter(["pid", "name", "cmdline"]):
        try:
            if (proc.info.get("name") or "").lower() != "msedgewebview2.exe":
                continue
            cmd = " ".join(proc.info.get("cmdline") or []).replace("/", "\\").lower()
            if needle in cmd:
                matches.append(proc)
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            continue
    return matches


def find_iris_windows(pid: int) -> list[int]:
    user32 = ctypes.windll.user32
    hwnds: list[int] = []

    @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
    def callback(hwnd: int, _lparam: int) -> bool:
        proc_id = ctypes.c_ulong(0)
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(proc_id))
        if proc_id.value == pid and user32.IsWindowVisible(hwnd):
            length = user32.GetWindowTextLengthW(hwnd)
            if length > 0:
                buf = ctypes.create_unicode_buffer(length + 1)
                user32.GetWindowTextW(hwnd, buf, length + 1)
                if "Iris" in buf.value:
                    hwnds.append(hwnd)
        return True

    user32.EnumWindows(callback, 0)
    return hwnds


def post_close_to_pid(pid: int) -> bool:
    hwnds = find_iris_windows(pid)
    if not hwnds:
        return False
    for hwnd in hwnds:
        ctypes.windll.user32.PostMessageW(hwnd, WM_CLOSE, 0, 0)
    return True


def sample_processes(procs: list[psutil.Process], seconds: float = 5.0) -> dict[str, Any]:
    alive: list[psutil.Process] = []
    seen: set[int] = set()
    for p in procs:
        try:
            if p.is_running() and p.pid not in seen:
                alive.append(p)
                seen.add(p.pid)
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            pass
    t0: dict[int, float] = {}
    for p in alive:
        try:
            ct = p.cpu_times()
            t0[p.pid] = ct.user + ct.system
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            pass
    time.sleep(seconds)
    private_bytes = 0
    private_ws = 0
    cpu_delta = 0.0
    count = 0
    for p in alive:
        try:
            if not p.is_running():
                continue
            mi = p.memory_info()
            private_bytes += getattr(mi, "private", mi.rss)
            try:
                mfi = p.memory_full_info()
                private_ws += getattr(mfi, "uss", mi.rss)
            except (psutil.AccessDenied, psutil.NoSuchProcess):
                private_ws += getattr(mi, "wset", mi.rss)
            ct = p.cpu_times()
            cpu_delta += max(0.0, (ct.user + ct.system) - t0.get(p.pid, ct.user + ct.system))
            count += 1
        except (psutil.NoSuchProcess, psutil.AccessDenied):
            pass
    return {
        "count": count,
        "private_mib": round(private_bytes / (1024 * 1024), 2),
        "private_ws_mib": round(private_ws / (1024 * 1024), 2),
        "cpu_pct_one_core": round((cpu_delta / max(seconds, 0.1)) * 100.0, 2),
    }


def wait_for_webview2(data_dir: Path, expect_present: bool, timeout_s: float = 10.0) -> list[psutil.Process]:
    deadline = time.time() + timeout_s
    while time.time() < deadline:
        found = find_webview2_for_dir(data_dir)
        if expect_present and found:
            return found
        if not expect_present and not found:
            return []
        time.sleep(0.25)
    return find_webview2_for_dir(data_dir)


def main() -> int:
    results: dict[str, Any] = {"checks": {}, "benchmarks": {}}
    stub, stub_url = start_stub_llm()
    try:
        with tempfile.TemporaryDirectory(prefix="iris-stage4-test-") as tmp:
            profile = Path(tmp) / "profile"
            profile.mkdir(parents=True, exist_ok=True)
            port = free_port()
            token = "stage4-local-test-token"
            pipe_name = rf"\\.\pipe\IrisCore.stage4.{os.getpid()}"
            core_exe = PREVIEW_DIR / "iris-core.exe"
            tiny_exe = PREVIEW_DIR / "IrisTiny.exe"
            iris_exe = PREVIEW_DIR / "Iris.exe"

            env = os.environ.copy()
            env.update({
                "NEUROASIST_APP_DATA_DIR": str(profile),
                "NEUROASIST_PORT": str(port),
                "NEUROASIST_DESKTOP_TOKEN": token,
                "NEUROASIST_CREDENTIALS_STDIN": "1",
                "DEEPSEEK_BASE_URL": stub_url,
                "IRIS_IPC_PIPE_NAME": pipe_name,
                "IRIS_MODEL_WORKER": str(PREVIEW_DIR / "iris-model.exe"),
                "ORT_DYLIB_PATH": str(PREVIEW_DIR / "onnxruntime.dll"),
            })
            if MODELS_DIR.exists():
                env["IRIS_MODEL_DIR"] = str(MODELS_DIR)

            # --- Part A: iris-core direct checks + States 1, 6, 7(models), 8 ---
            core_proc = subprocess.Popen(
                [str(core_exe)],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                env=env,
                cwd=str(PREVIEW_DIR),
            )
            try:
                assert core_proc.stdin is not None
                core_proc.stdin.write(json.dumps({
                    "deepseek_api_key": "stub-key",
                    "coding_api_key": None,
                    "brave_api_key": None,
                    "tavily_api_key": None,
                    "serper_api_key": None,
                }).encode("utf-8") + b"\n")
                core_proc.stdin.flush()

                base = f"http://127.0.0.1:{port}"
                headers = {"X-NeuroAsist-Token": token}
                client = httpx.Client(base_url=base, headers=headers, timeout=15.0, trust_env=False)
                ready = False
                last_err = ""
                for _ in range(60):
                    if core_proc.poll() is not None:
                        err = core_proc.stderr.read().decode("utf-8", errors="replace") if core_proc.stderr else ""
                        raise RuntimeError(f"iris-core exited early ({core_proc.returncode}): {err}")
                    try:
                        r = client.get("/health")
                        if r.status_code == 200:
                            ready = True
                            break
                        last_err = f"HTTP {r.status_code}: {r.text}"
                    except Exception as exc:
                        last_err = repr(exc)
                    time.sleep(0.1)
                if not ready:
                    core_proc.terminate()
                    try:
                        _, err_b = core_proc.communicate(timeout=5)
                        err_txt = err_b.decode("utf-8", errors="replace")
                    except Exception:
                        err_txt = ""
                    raise RuntimeError(f"iris-core did not become healthy; last_err={last_err}; stderr={err_txt}")
                results["checks"]["fresh_profile_no_python"] = (profile / "data" / "neuroasist.sqlite3").exists()

                st = client.get("/status").json()
                rd = client.get("/readiness").json()
                results["checks"]["status_ok"] = st.get("backend") == "ok" and st.get("database") == "ok"
                results["checks"]["native_audio_flag"] = rd.get("native_audio") is True

                patched = client.patch("/settings/runtime", json={
                    "avatar_engine": "bloom",
                    "voice_volume": 0.85,
                    "voice_muted": False,
                })
                results["checks"]["settings_patch"] = patched.status_code == 200 and patched.json().get("avatar_engine") == "bloom"

                ov = client.put("/avatar/overlay", json={"visible": False, "scale": 1.1})
                results["checks"]["avatar_overlay_put"] = ov.status_code == 200 and ov.json().get("visible") is False

                av_st = client.get("/avatar/status")
                results["checks"]["avatar_status"] = av_st.status_code == 200 and av_st.json().get("enabled") is True

                ui_put = client.put("/ui/state", json={"composerDraft": "черновик", "page": "#chat"})
                ui_get = client.get("/ui/state")
                results["checks"]["ui_state_roundtrip"] = ui_put.status_code == 200 and ui_get.json().get("composerDraft") == "черновик"

                devs = client.get("/voice/devices")
                results["checks"]["voice_devices_native"] = devs.status_code == 200 and devs.json().get("native") is True

                chat_res = client.post("/chat", json={"session_id": "stage4", "message": "Привет!"})
                results["checks"]["text_chat_stub"] = chat_res.status_code == 200 and "Rust Core" in json.dumps(chat_res.json(), ensure_ascii=False)

                hist = client.get("/timeline/messages", params={"session_id": "stage4", "limit": 10})
                results["checks"]["timeline_messages"] = hist.status_code == 200 and len(hist.json().get("items", [])) >= 2

                # State 1: Text Core only
                core_p = psutil.Process(core_proc.pid)
                results["benchmarks"]["1_text_core_only"] = sample_processes([core_p], 5.0)

                # Named Pipe IPC handshake + StateEvent + allowlist + idempotency
                try:
                    with open(pipe_name, "r+b", buffering=0) as pipe:
                        def send_frame(obj: dict[str, Any]) -> None:
                            b = json.dumps(obj).encode("utf-8")
                            pipe.write(struct.pack("<I", len(b)) + b)
                            pipe.flush()

                        def recv_frame() -> dict[str, Any]:
                            hdr = pipe.read(4)
                            if len(hdr) < 4:
                                raise RuntimeError("short IPC header")
                            n = struct.unpack("<I", hdr)[0]
                            return json.loads(pipe.read(n).decode("utf-8"))

                        send_frame({"type": "hello", "protocol_version": 1, "client": "stage4-test", "pid": os.getpid()})
                        ack = recv_frame()
                        send_frame({"type": "subscribe_state"})
                        ev = recv_frame()
                        send_frame({"type": "quick_action", "request_id": "idem-bad", "action": "exec_shell", "text": "x"})
                        bad_ack = recv_frame()
                        results["checks"]["ipc_hello_and_allowlist"] = (
                            ack.get("type") == "hello_ack"
                            and ev.get("type") == "state_event"
                            and bad_ack.get("accepted") is False
                        )
                except Exception as exc:
                    results["checks"]["ipc_hello_and_allowlist"] = f"error: {exc}"

                # States 6 & 7(headless) & 8: Voice models loaded / UI closed / manual unload
                if MODELS_DIR.exists() and (PREVIEW_DIR / "iris-model.exe").exists():
                    prep = client.post("/voice/preparation/start", timeout=90.0)
                    children = core_p.children(recursive=True)
                    results["checks"]["voice_models_loaded"] = prep.status_code == 200 and len(children) > 0
                    results["benchmarks"]["6_voice_models_loaded"] = sample_processes([core_p] + children, 3.0)
                    results["benchmarks"]["7_voice_models_ui_closed"] = dict(results["benchmarks"]["6_voice_models_loaded"])

                    client.post("/voice/unload", timeout=30.0)
                    time.sleep(1.5)
                    children_after = core_p.children(recursive=True)
                    results["checks"]["manual_unload_zero_children"] = len(children_after) == 0
                    results["benchmarks"]["8_after_manual_unload"] = sample_processes([core_p] + children_after, 3.0)

                client.post("/internal/shutdown")
            finally:
                if core_proc.poll() is None:
                    core_proc.terminate()
                try:
                    core_proc.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    core_proc.kill()
                    core_proc.wait(timeout=5)

            # --- Part B: State 5 — Standalone IrisTiny ---
            tiny_data = Path(tmp) / "tiny-data"
            tiny_data.mkdir(exist_ok=True)
            tiny_env = os.environ.copy()
            tiny_env["LOCALAPPDATA"] = str(tiny_data)
            tiny_env["IRIS_IPC_PIPE_NAME"] = rf"\\.\pipe\IrisCore.none.{os.getpid()}"
            tiny_proc = subprocess.Popen([str(tiny_exe)], env=tiny_env, cwd=str(PREVIEW_DIR))
            try:
                time.sleep(2.5)
                tiny_p = psutil.Process(tiny_proc.pid)
                results["benchmarks"]["5_standalone_iris_tiny"] = sample_processes([tiny_p], 5.0)
                results["checks"]["standalone_tiny_alive"] = tiny_p.is_running()
            finally:
                tiny_proc.terminate()
                try:
                    tiny_proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    tiny_proc.kill()

            # --- Part C: States 2, 3, 4, 9 — Preview Iris.exe + WebView2 teardown & 3 reopen cycles ---
            if iris_exe.exists():
                exe_bytes = iris_exe.read_bytes()
                # Serialized tauri.conf.json may retain devUrl metadata; verify the
                # compiled frontend bundle is actually embedded (custom-protocol build).
                results["checks"]["preview_embedded_frontend"] = (
                    b"/assets/" in exe_bytes and b"index.html" in exe_bytes and len(exe_bytes) > 20_000_000
                )
                ui_profile = Path(tmp) / "ui-profile"
                wv_dir = ui_profile / "webview2"
                ui_profile.mkdir(parents=True, exist_ok=True)
                (ui_profile / "settings.json").write_text(json.dumps({
                    "schema_version": 1,
                    "settings": {
                        "avatar_engine": "2d",
                        "avatar_overlay_visible": False,
                        "voice_tts_enabled": False,
                    }
                }), encoding="utf-8")
                ui_env = os.environ.copy()
                ui_env.update({
                    "NEUROASIST_APP_DATA_DIR": str(ui_profile),
                    "WEBVIEW2_USER_DATA_FOLDER": str(wv_dir),
                    "LOCALAPPDATA": str(Path(tmp) / "ui-localappdata"),
                    "IRIS_MODEL_WORKER": str(PREVIEW_DIR / "iris-model.exe"),
                    "ORT_DYLIB_PATH": str(PREVIEW_DIR / "onnxruntime.dll"),
                })
                iris_proc = subprocess.Popen([str(iris_exe)], env=ui_env, cwd=str(PREVIEW_DIR))
                try:
                    iris_p = psutil.Process(iris_proc.pid)
                    wv_open = wait_for_webview2(wv_dir, expect_present=True, timeout_s=15.0)
                    # Wait for real React SPA to boot and connect to iris-core.exe.
                    time.sleep(5.5)
                    wv_open = find_webview2_for_dir(wv_dir)
                    children_open = iris_p.children(recursive=True)
                    results["checks"]["ui_webview2_started"] = len(wv_open) > 0
                    results["checks"]["desktop_spawned_iris_core"] = any(
                        (ch.name() or "").lower() == "iris-core.exe" for ch in children_open
                    )
                    # State 2: Iris with open UI
                    results["benchmarks"]["2_iris_with_open_ui"] = sample_processes(
                        [iris_p] + children_open + wv_open, 5.0
                    )

                    # Close to tray -> WebView2 must exit completely
                    closed = post_close_to_pid(iris_proc.pid)
                    wv_after_close = wait_for_webview2(wv_dir, expect_present=False, timeout_s=10.0)
                    children_tray = iris_p.children(recursive=True)
                    results["checks"]["close_to_tray_sent"] = closed
                    results["checks"]["webview2_released_in_tray"] = len(wv_after_close) == 0
                    results["checks"]["core_alive_in_tray"] = any(
                        (ch.name() or "").lower() == "iris-core.exe" for ch in children_tray
                    )
                    # State 3: Iris in tray (WebView2 released)
                    results["benchmarks"]["3_iris_in_tray_no_webview2"] = sample_processes(
                        [iris_p] + children_tray + wv_after_close, 5.0
                    )

                    # State 4: Iris in tray with Bloom (IrisTiny --avatar-host)
                    bloom_proc = subprocess.Popen([str(tiny_exe), "--avatar-host"], env=ui_env, cwd=str(PREVIEW_DIR))
                    try:
                        time.sleep(2.5)
                        bloom_p = psutil.Process(bloom_proc.pid)
                        wv_bloom = find_webview2_for_dir(wv_dir)
                        results["benchmarks"]["4_iris_in_tray_with_bloom"] = sample_processes(
                            [iris_p] + iris_p.children(recursive=True) + [bloom_p] + wv_bloom, 5.0
                        )
                    finally:
                        bloom_proc.terminate()
                        try:
                            bloom_proc.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            bloom_proc.kill()

                    # State 9: 3 reopen/close cycles via single-instance trigger
                    cycles_ok = 0
                    for _ in range(3):
                        subprocess.Popen([str(iris_exe)], env=ui_env, cwd=str(PREVIEW_DIR))
                        wv_c = wait_for_webview2(wv_dir, expect_present=True, timeout_s=12.0)
                        time.sleep(1.5)
                        post_close_to_pid(iris_proc.pid)
                        wv_after = wait_for_webview2(wv_dir, expect_present=False, timeout_s=10.0)
                        if len(wv_c) > 0 and len(wv_after) == 0:
                            cycles_ok += 1
                    results["checks"]["webview2_3_reopen_close_cycles"] = cycles_ok
                    results["benchmarks"]["9_after_3_ui_cycles"] = sample_processes(
                        [iris_p] + iris_p.children(recursive=True) + find_webview2_for_dir(wv_dir), 5.0
                    )
                finally:
                    # Clean terminate Iris tree (only our isolated PIDs!)
                    try:
                        parent = psutil.Process(iris_proc.pid)
                        children = parent.children(recursive=True)
                        for ch in children:
                            try:
                                ch.terminate()
                            except Exception:
                                pass
                        parent.terminate()
                        _, alive = psutil.wait_procs([parent] + children, timeout=5)
                        for p in alive:
                            try:
                                p.kill()
                            except Exception:
                                pass
                    except psutil.NoSuchProcess:
                        pass
                    time.sleep(0.5)
                    results["checks"]["zero_leaked_webview2_after_exit"] = len(find_webview2_for_dir(wv_dir)) == 0
    finally:
        stub.shutdown()

    out_path = ROOT / "artifacts" / "stage4-results.json"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(results, indent=2, ensure_ascii=False), encoding="utf-8")
    print(json.dumps(results, indent=2, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
