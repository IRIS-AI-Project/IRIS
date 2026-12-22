#!/usr/bin/env python3
"""Interactive live voice harness for packaged Iris.exe.

Starts a local loopback OpenAI-compatible SSE stub LLM on 127.0.0.1 (zero paid
APIs, zero external network), creates an isolated temporary profile pointing
to the local read-only models directory, launches the packaged Iris.exe, and
logs incoming STT transcripts and WebView2 process count transitions.

Never saves user audio recordings or touches %LOCALAPPDATA%\\NeuroAsist.
"""
from __future__ import annotations

import argparse
import http.server
import json
import os
import shutil
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
from datetime import datetime
from pathlib import Path
from typing import Any


LONG_TRIGGERS = ("длинн", "перебиван", "истори", "расскажи")


def now_ts() -> str:
    return datetime.now().strftime("%H:%M:%S.%f")[:-3]


def build_reply_chunks(user_text: str) -> tuple[list[str], float]:
    lowered = user_text.lower()
    if any(tok in lowered for tok in LONG_TRIGGERS):
        return (
            [
                "Хорошо, начинаю длинный ответ для проверки эхоподавления и перебивания. ",
                "Сначала просто послушай мой голос и убедись, что система не срабатывает сама на себя. ",
                "Сейчас я продолжаю говорить спокойно и ровно, чтобы у тебя было достаточно времени. ",
                "Теперь попробуй перебить меня любой короткой фразой прямо посреди этого предложения. ",
                "Если всё настроено верно, воспроизведение остановится почти мгновенно и начнётся новый ход. ",
                "А если ты дослушал до конца, значит, поток синтеза речи прошёл без единого обрыва.",
            ],
            0.35,
        )
    cleaned = " ".join(user_text.strip().split())
    if not cleaned:
        return (["Я слышу тебя, но фраза получилась пустой. Попробуй сказать ещё раз."], 0.04)
    return (
        [
            f"Отлично, я услышала тебя: «{cleaned}». ",
            "Голосовой тракт и воспроизведение работают.",
        ],
        0.04,
    )


def make_handler(log_lock: threading.Lock):
    class LiveStubLLMHandler(http.server.BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:
            return

        def do_POST(self) -> None:
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length)
            try:
                payload = json.loads(raw.decode("utf-8"))
            except Exception:
                self.send_response(400)
                self.end_headers()
                return

            msgs = payload.get("messages", [])
            last_user = next(
                (m.get("content", "") for m in reversed(msgs) if m.get("role") == "user"),
                "",
            )
            if not isinstance(last_user, str):
                last_user = str(last_user)
            stream = bool(payload.get("stream"))

            with log_lock:
                print(
                    f"[{now_ts()}] [STUB LLM] stream={stream} user_text={last_user!r}",
                    flush=True,
                )

            if not stream:
                reply_text = " ".join(build_reply_chunks(last_user)[0])
                body = json.dumps(
                    {
                        "id": "live-stub-1",
                        "object": "chat.completion",
                        "choices": [
                            {
                                "index": 0,
                                "finish_reason": "stop",
                                "message": {
                                    "role": "assistant",
                                    "content": json.dumps(
                                        {
                                            "reply": reply_text,
                                            "emotion": "warm",
                                            "intent": "casual_chat",
                                        },
                                        ensure_ascii=False,
                                    ),
                                },
                            }
                        ],
                        "usage": {"prompt_tokens": 10, "completion_tokens": 12, "total_tokens": 22},
                    }
                ).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return

            chunks, delay = build_reply_chunks(last_user)
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream; charset=utf-8")
            self.send_header("Cache-Control", "no-cache")
            self.end_headers()
            try:
                for ch in chunks:
                    ev = {
                        "id": "live-stub-sse",
                        "object": "chat.completion.chunk",
                        "choices": [
                            {"index": 0, "delta": {"content": ch}, "finish_reason": None}
                        ],
                    }
                    self.wfile.write(f"data: {json.dumps(ev, ensure_ascii=False)}\n\n".encode("utf-8"))
                    self.wfile.flush()
                    if delay > 0:
                        time.sleep(delay)
                done_ev = {
                    "id": "live-stub-sse",
                    "object": "chat.completion.chunk",
                    "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                }
                self.wfile.write(f"data: {json.dumps(done_ev)}\n\n".encode("utf-8"))
                self.wfile.write(b"data: [DONE]\n\n")
                self.wfile.flush()
            except (BrokenPipeError, ConnectionResetError, OSError):
                with log_lock:
                    print(f"[{now_ts()}] [STUB LLM] client disconnected mid-stream (barge-in/cancel)", flush=True)

    return LiveStubLLMHandler


class ThreadingHTTPServer(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True


def count_webview_processes(profile: Path) -> int:
    marker = str(profile).replace("'", "''")
    try:
        res = subprocess.run(
            [
                "pwsh",
                "-NoProfile",
                "-Command",
                f"(Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe'\" | Where-Object {{ $_.CommandLine -like '*{marker}*' }} | Measure-Object).Count",
            ],
            capture_output=True,
            text=True,
            timeout=10,
        )
        return int(res.stdout.strip() or "0")
    except Exception:
        return -1


def poll_webview_loop(stop_event: threading.Event, log_lock: threading.Lock, profile: Path) -> None:
    last_count: int | None = None
    while not stop_event.is_set():
        count = count_webview_processes(profile)
        if count != last_count and count >= 0:
            prev = last_count
            last_count = count
            with log_lock:
                if prev is not None and prev > 0 and count == 0:
                    print(f"[{now_ts()}] [WEBVIEW2] Iris UI closed to tray (0 Iris WebView2 processes active)", flush=True)
                else:
                    print(f"[{now_ts()}] [WEBVIEW2] Iris msedgewebview2.exe count={count}", flush=True)
        stop_event.wait(2.0)


def create_temp_profile(models_dir: Path) -> Path:
    profile = Path(tempfile.mkdtemp(prefix="iris-live-voice-test-"))
    (profile / "data").mkdir(parents=True, exist_ok=True)
    (profile / "models-location.json").write_text(
        json.dumps({"directory": str(models_dir)}, ensure_ascii=False), encoding="utf-8"
    )
    settings = {
        "schema_version": 1,
        "settings": {
            "voice_tts_enabled": True,
            "voice_language": "ru",
            "voice_preparation_mode": "auto",
            "interface_locale": "ru",
            "live_conversation_enabled": True,
        },
    }
    (profile / "settings.json").write_text(
        json.dumps(settings, ensure_ascii=False, indent=2), encoding="utf-8"
    )
    return profile


def main() -> int:
    parser = argparse.ArgumentParser(description="Live interactive voice harness for packaged Iris.exe")
    parser.add_argument("--app-dir", required=True, help="Directory containing packaged Iris.exe")
    parser.add_argument("--models-dir", default=r"D:\irisss\Iris-models", help="Read-only local models directory")
    parser.add_argument("--poll-core", action="store_true", help="Monitor msedgewebview2.exe count transitions")
    parser.add_argument("--keep-logs", action="store_true", help="Keep isolated temp profile directory after exit")
    args = parser.parse_args()

    app_dir = Path(args.app_dir).resolve()
    iris_exe = app_dir / "Iris.exe"
    if not iris_exe.is_file():
        print(f"ERROR: Iris.exe not found at {iris_exe}", file=sys.stderr)
        return 2

    models_dir = Path(args.models_dir)
    if not models_dir.is_dir():
        print(f"ERROR: Models directory not found at {models_dir}", file=sys.stderr)
        return 2

    log_lock = threading.Lock()
    server = ThreadingHTTPServer(("127.0.0.1", 0), make_handler(log_lock))
    port = server.server_address[1]
    server_thread = threading.Thread(target=server.serve_forever, daemon=True)
    server_thread.start()

    profile = create_temp_profile(models_dir)
    stop_event = threading.Event()
    if args.poll_core:
        threading.Thread(target=poll_webview_loop, args=(stop_event, log_lock, profile), daemon=True).start()

    env = os.environ.copy()
    env["NEUROASIST_APP_DATA_DIR"] = str(profile)
    env["DEEPSEEK_BASE_URL"] = f"http://127.0.0.1:{port}/v1"

    print(f"[{now_ts()}] [HARNESS] Stub LLM: http://127.0.0.1:{port}/v1 (local loopback, no paid APIs)", flush=True)
    print(f"[{now_ts()}] [HARNESS] Temp profile: {profile} (models: {models_dir})", flush=True)
    print(f"[{now_ts()}] [HARNESS] Launching: {iris_exe}", flush=True)
    print(
        "Checklist:\n"
        "  1. Click 'Начать' and say a short Russian phrase -> verify transcript + audible reply.\n"
        "  2. Say 'Расскажи длинную историю' -> stay silent first (AEC), then interrupt mid-sentence (barge-in).\n"
        "  3. Close window to tray -> speak a phrase while in tray -> verify audible reply.\n"
        "  4. Reopen window from tray -> verify active mic state and messages spoken in tray.\n"
        "  5. Toggle mic off/on and exit via tray or Ctrl+C.",
        flush=True,
    )

    proc = subprocess.Popen([str(iris_exe)], cwd=str(app_dir), env=env)
    try:
        return proc.wait()
    except KeyboardInterrupt:
        print(f"\n[{now_ts()}] [HARNESS] Stopping Iris.exe...", flush=True)
        proc.terminate()
        try:
            proc.wait(timeout=8)
        except subprocess.TimeoutExpired:
            proc.kill()
        return 0
    finally:
        stop_event.set()
        server.shutdown()
        server.server_close()
        if not args.keep_logs:
            shutil.rmtree(profile, ignore_errors=True)
            print(f"[{now_ts()}] [HARNESS] Removed temp profile {profile}", flush=True)


if __name__ == "__main__":
    raise SystemExit(main())
