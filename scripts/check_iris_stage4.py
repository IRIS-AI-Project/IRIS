#!/usr/bin/env python3
"""Stage 4 isolated integration verification and Windows resource benchmark.

Safety invariants:
- Never touches %LOCALAPPDATA%\\NeuroAsist or installed Iris.
- Never opens a real microphone or plays through real speakers (never calls /voice/start).
- Never calls paid external APIs (uses a local stub HTTP server).
- Never kills foreign msedgewebview2.exe processes (matches isolated WEBVIEW2_USER_DATA_FOLDER only).

Methodology:
- Strict process sampling at both t0 and t1 using time.perf_counter().
- Private Bytes = memory_info().private (PrivateUsage).
- Private Working Set = memory_full_info().uss (NO fallback to wset; errors mark sample invalid).
- CPU % is reported normalized to BOTH 1 logical core and total logical CPUs.
- Distinguishes iris-model.exe roles (stt/vad/turn/accent/tts) and conhost.exe console hosts.
- Bloom visibility and 252x252 bounds are explicitly asserted on a non-fullscreen monitor.
- Visual FPS is measured in a separate BitBlt pass AFTER CPU sampling so GDI capture does not skew CPU.
"""

from __future__ import annotations

import asyncio
import ctypes
import hashlib
import http.server
import json
import os
import socket
import struct
import subprocess
import tempfile
import threading
import time
import wave
from pathlib import Path
from typing import Any, Callable

import httpx
import psutil
import websockets

ROOT = Path(__file__).resolve().parent.parent
PREVIEW_DIR = ROOT / "artifacts" / "iris-stage4-preview"
MODELS_DIR = Path("D:/irisss/Iris-models")
FIXTURES_DIR = ROOT / "tests" / "fixtures" / "live_audio"
WM_CLOSE = 0x0010
WM_APP = 0x8000
TINY_PANEL_COMMAND = WM_APP + 3       # 0x8003
TINY_BLOOM_TEST_EVENT = WM_APP + 40   # 0x8028
TINY_ATTACH_AVATAR = WM_APP + 50      # 0x8032
TINY_CMD_LIE = 16
TINY_CMD_STAND = 17
TINY_TEST_BUSY = 11
SPI_GETCLIENTAREAANIMATION = 0x1042

LOGICAL_CPUS = os.cpu_count() or 1
user32 = ctypes.windll.user32
gdi32 = ctypes.windll.gdi32


class RECT(ctypes.Structure):
    _fields_ = [
        ("left", ctypes.c_long),
        ("top", ctypes.c_long),
        ("right", ctypes.c_long),
        ("bottom", ctypes.c_long),
    ]


class POINT(ctypes.Structure):
    _fields_ = [("x", ctypes.c_long), ("y", ctypes.c_long)]


class MONITORINFO(ctypes.Structure):
    _fields_ = [
        ("cbSize", ctypes.c_ulong),
        ("rcMonitor", RECT),
        ("rcWork", RECT),
        ("dwFlags", ctypes.c_ulong),
    ]


class BITMAPINFOHEADER(ctypes.Structure):
    _fields_ = [
        ("biSize", ctypes.c_uint32),
        ("biWidth", ctypes.c_int32),
        ("biHeight", ctypes.c_int32),
        ("biPlanes", ctypes.c_uint16),
        ("biBitCount", ctypes.c_uint16),
        ("biCompression", ctypes.c_uint32),
        ("biSizeImage", ctypes.c_uint32),
        ("biXPelsPerMeter", ctypes.c_int32),
        ("biYPelsPerMeter", ctypes.c_int32),
        ("biClrUsed", ctypes.c_uint32),
        ("biClrImportant", ctypes.c_uint32),
    ]


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def animations_enabled() -> bool:
    anim = ctypes.c_int(0)
    user32.SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, ctypes.byref(anim), 0)
    return bool(anim.value)


def find_non_fullscreen_bloom_pos() -> tuple[list[int] | None, list[dict[str, Any]]]:
    """Enumerate monitors and choose a Bloom position on a monitor not covered by a fullscreen foreground window."""
    monitors: list[dict[str, Any]] = []

    @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p, ctypes.POINTER(RECT), ctypes.c_void_p)
    def cb(hmon: int, _hdc: int, _lprect: Any, _lp: int) -> bool:
        mi = MONITORINFO()
        mi.cbSize = ctypes.sizeof(MONITORINFO)
        if user32.GetMonitorInfoW(hmon, ctypes.byref(mi)):
            monitors.append({
                "mon": [mi.rcMonitor.left, mi.rcMonitor.top, mi.rcMonitor.right, mi.rcMonitor.bottom],
                "work": [mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom],
                "primary": bool(mi.dwFlags & 1),
            })
        return True

    user32.EnumDisplayMonitors(None, None, cb, 0)

    fg = user32.GetForegroundWindow()
    shell = user32.GetShellWindow()
    fg_rect: list[int] | None = None
    if fg and fg != shell:
        client = RECT()
        origin = POINT()
        if user32.GetClientRect(fg, ctypes.byref(client)) and user32.ClientToScreen(fg, ctypes.byref(origin)):
            fg_rect = [origin.x, origin.y, origin.x + client.right, origin.y + client.bottom]

    chosen: list[int] | None = None
    for m in monitors:
        ml, mt, mr, mb = m["mon"]
        covered = False
        if fg_rect is not None:
            fl, ft, fr, fb = fg_rect
            covered = (fl <= ml + 2 and ft <= mt + 2 and fr >= mr - 2 and fb >= mb - 2)
        m["fullscreen_covered"] = covered
        if not covered and chosen is None:
            _wl, _wt, wr, wb = m["work"]
            chosen = [wr - 200, wb - 184]
    return chosen, monitors


def find_class_windows(pid: int, class_name: str) -> list[dict[str, Any]]:
    found: list[dict[str, Any]] = []

    @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
    def cb(hwnd: int, _lparam: int) -> bool:
        proc_id = ctypes.c_ulong(0)
        tid = user32.GetWindowThreadProcessId(hwnd, ctypes.byref(proc_id))
        if proc_id.value == pid:
            buf = ctypes.create_unicode_buffer(256)
            user32.GetClassNameW(hwnd, buf, 256)
            if buf.value == class_name:
                rect = RECT()
                user32.GetWindowRect(hwnd, ctypes.byref(rect))
                w = rect.right - rect.left
                h = rect.bottom - rect.top
                found.append({
                    "hwnd": int(hwnd),
                    "visible": bool(user32.IsWindowVisible(hwnd)),
                    "rect": [rect.left, rect.top, rect.right, rect.bottom],
                    "size": [w, h],
                    "tid": int(tid),
                })
        return True

    user32.EnumWindows(cb, 0)
    return found


def sample_visual_fps(rect: list[int], seconds: float = 4.0) -> dict[str, Any]:
    """Measure actual visual frame updates of a visible Bloom window via BitBlt (run separately from CPU sampling)."""
    x, y, r, b = rect
    w = max(1, r - x)
    h = max(1, b - y)
    hdc_scr = user32.GetDC(0)
    hdc_mem = gdi32.CreateCompatibleDC(hdc_scr)
    hbmp = gdi32.CreateCompatibleBitmap(hdc_scr, w, h)
    old = gdi32.SelectObject(hdc_mem, hbmp)
    bmi = BITMAPINFOHEADER()
    bmi.biSize = ctypes.sizeof(BITMAPINFOHEADER)
    bmi.biWidth = w
    bmi.biHeight = -h
    bmi.biPlanes = 1
    bmi.biBitCount = 32
    buf = ctypes.create_string_buffer(w * h * 4)
    prev: bytes | None = None
    changes = 0
    polls = 0
    t0 = time.perf_counter()
    try:
        while time.perf_counter() - t0 < seconds:
            gdi32.BitBlt(hdc_mem, 0, 0, w, h, hdc_scr, x, y, 0x00CC0020)
            gdi32.GetDIBits(hdc_mem, hbmp, 0, h, buf, ctypes.byref(bmi), 0)
            dig = hashlib.blake2b(buf.raw, digest_size=8).digest()
            if prev is not None and dig != prev:
                changes += 1
            prev = dig
            polls += 1
            time.sleep(0.004)
    finally:
        gdi32.SelectObject(hdc_mem, old)
        gdi32.DeleteObject(hbmp)
        gdi32.DeleteDC(hdc_mem)
        user32.ReleaseDC(0, hdc_scr)
    elapsed = time.perf_counter() - t0
    return {
        "fps": round(changes / max(elapsed, 0.001), 2),
        "frame_changes": changes,
        "polls": polls,
        "elapsed_s": round(elapsed, 3),
        "capture_size": [w, h],
    }


def read_pcm16_wav(path: Path) -> bytes:
    with wave.open(str(path), "rb") as wf:
        if (wf.getframerate(), wf.getsampwidth(), wf.getnchannels()) != (16000, 2, 1):
            raise RuntimeError(f"Unexpected WAV format for {path}")
        return wf.readframes(wf.getnframes())


def process_role(p: psutil.Process) -> tuple[str, str]:
    name = p.name()
    lname = name.lower()
    if lname == "iris-model.exe":
        cmd = p.cmdline()
        if len(cmd) > 1:
            return name, f"model:{cmd[1]}"
    return name, lname


def snapshot_processes(procs: list[psutil.Process]) -> tuple[dict[int, dict[str, Any]], list[str]]:
    snap: dict[int, dict[str, Any]] = {}
    errors: list[str] = []
    seen: set[int] = set()
    for p in procs:
        if p.pid in seen:
            continue
        seen.add(p.pid)
        try:
            name, role = process_role(p)
            mi = p.memory_info()
            priv = getattr(mi, "private", None)
            if priv is None:
                errors.append(f"pid {p.pid} ({role}): private bytes unavailable")
                continue
            mfi = p.memory_full_info()
            uss = getattr(mfi, "uss", None)
            if uss is None:
                errors.append(f"pid {p.pid} ({role}): private working set (uss) unavailable")
                continue
            ct = p.cpu_times()
            snap[p.pid] = {
                "pid": p.pid,
                "name": name,
                "role": role,
                "private_bytes": int(priv),
                "private_ws_bytes": int(uss),
                "threads": int(p.num_threads()),
                "cpu_total_s": float(ct.user + ct.system),
            }
        except (psutil.NoSuchProcess, psutil.AccessDenied) as exc:
            errors.append(f"pid {p.pid}: {type(exc).__name__}: {exc}")
    return snap, errors


def sample_process_tree(
    collect_procs: Callable[[], list[psutil.Process]],
    seconds: float = 10.0,
    during_wait: Callable[[float], None] | None = None,
) -> dict[str, Any]:
    """Sample a dynamic process tree strictly at t0 and t1 with zero silent fallbacks."""
    t0 = time.perf_counter()
    s0, e0 = snapshot_processes(collect_procs())
    if during_wait is not None:
        during_wait(seconds)
    else:
        time.sleep(seconds)
    t1 = time.perf_counter()
    s1, e1 = snapshot_processes(collect_procs())

    elapsed = t1 - t0
    errors = e0 + e1
    pids0 = set(s0.keys())
    pids1 = set(s1.keys())
    spawned_pids = sorted(pids1 - pids0)
    exited_pids = sorted(pids0 - pids1)
    common_pids = sorted(pids0 & pids1)
    cpu_incomplete_pids = sorted(pids0 ^ pids1)

    per_process: list[dict[str, Any]] = []
    tot_priv = 0
    tot_uss = 0
    tot_cpu_delta = 0.0
    app_count = 0
    app_priv = 0
    app_uss = 0
    conhost_count = 0
    conhost_priv = 0
    conhost_uss = 0

    for pid in sorted(pids1):
        cur = s1[pid]
        priv = cur["private_bytes"]
        uss = cur["private_ws_bytes"]
        tot_priv += priv
        tot_uss += uss
        is_conhost = cur["role"] == "conhost.exe"
        if is_conhost:
            conhost_count += 1
            conhost_priv += priv
            conhost_uss += uss
        else:
            app_count += 1
            app_priv += priv
            app_uss += uss
        cpu_delta: float | None = None
        cpu_pct_1core: float | None = None
        if pid in s0:
            cpu_delta = max(0.0, cur["cpu_total_s"] - s0[pid]["cpu_total_s"])
            tot_cpu_delta += cpu_delta
            cpu_pct_1core = round((cpu_delta / max(elapsed, 0.001)) * 100.0, 2)
        per_process.append({
            "pid": pid,
            "name": cur["name"],
            "role": cur["role"],
            "private_mib": round(priv / (1024 * 1024), 2),
            "private_ws_mib": round(uss / (1024 * 1024), 2),
            "threads": cur["threads"],
            "cpu_s": round(cpu_delta, 4) if cpu_delta is not None else None,
            "cpu_pct_one_core": cpu_pct_1core,
        })

    valid = (len(errors) == 0) and (len(cpu_incomplete_pids) == 0) and (len(common_pids) > 0)
    return {
        "valid": valid,
        "count": len(pids1),
        "app_count": app_count,
        "conhost_count": conhost_count,
        "private_mib": round(tot_priv / (1024 * 1024), 2),
        "private_ws_mib": round(tot_uss / (1024 * 1024), 2),
        "app_only_private_mib": round(app_priv / (1024 * 1024), 2),
        "app_only_private_ws_mib": round(app_uss / (1024 * 1024), 2),
        "conhost_private_mib": round(conhost_priv / (1024 * 1024), 2),
        "conhost_private_ws_mib": round(conhost_uss / (1024 * 1024), 2),
        "window_s": round(elapsed, 3),
        "logical_cpus": LOGICAL_CPUS,
        "cpu_s": round(tot_cpu_delta, 4),
        "cpu_pct_one_core": round((tot_cpu_delta / max(elapsed, 0.001)) * 100.0, 2),
        "cpu_pct_total": round((tot_cpu_delta / max(elapsed * LOGICAL_CPUS, 0.001)) * 100.0, 2),
        "cpu_incomplete_pids": cpu_incomplete_pids,
        "spawned_pids": spawned_pids,
        "exited_pids": exited_pids,
        "errors": errors,
        "per_process": per_process,
    }


def probe_workers_init_and_inference(env: dict[str, str]) -> dict[str, Any]:
    """Spawn each of the 5 voice workers individually to measure after_init and verify 1 full inference."""
    wav_bytes = read_pcm16_wav(FIXTURES_DIR / "complete_question_ru.wav")
    test_text = "Я открыла замок и вошла в старинный замок. Всё готово, тестируем квазинейронный ассистент Ирис!"
    worker_exe = str(PREVIEW_DIR / "iris-model.exe")
    specs = [
        ("stt", 4),
        ("vad", 1),
        ("turn", 2),
        ("accent", 1),
        ("tts", 4),
    ]
    report: dict[str, Any] = {}
    accented_text = ""

    def call_worker(proc: subprocess.Popen[bytes], data: bytes = b"", **meta: Any) -> tuple[dict[str, Any], bytes]:
        assert proc.stdin is not None and proc.stdout is not None
        header = json.dumps(dict(meta, id=1), ensure_ascii=False).encode("utf-8")
        proc.stdin.write(struct.pack("<II", len(header), len(data)) + header + data)
        proc.stdin.flush()
        blocks: list[bytes] = []
        while True:
            hdr = proc.stdout.read(8)
            if len(hdr) < 8:
                raise RuntimeError("Unexpected EOF from iris-model worker")
            h_len, b_len = struct.unpack("<II", hdr)
            resp = json.loads(proc.stdout.read(h_len).decode("utf-8"))
            if "error" in resp:
                raise RuntimeError(f"Worker error: {resp['error']}")
            blocks.append(proc.stdout.read(b_len))
            if not resp.get("more"):
                return resp, b"".join(blocks)

    for kind, threads in specs:
        wenv = env.copy()
        wenv["OMP_NUM_THREADS"] = str(threads)
        wenv["RAYON_NUM_THREADS"] = "1"
        t_start = time.perf_counter()
        proc = subprocess.Popen(
            [worker_exe, kind, str(MODELS_DIR), str(threads)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=wenv,
            cwd=str(PREVIEW_DIR),
        )
        try:
            call_worker(proc, op="load")
            load_ms = round((time.perf_counter() - t_start) * 1000.0, 1)
            wp = psutil.Process(proc.pid)
            init_snap, init_err = snapshot_processes([wp])
            init_info = init_snap.get(wp.pid)
            if init_err or init_info is None:
                raise RuntimeError(f"Failed to snapshot {kind} after init: {init_err}")

            t_inf = time.perf_counter()
            if kind == "vad":
                meta, _ = call_worker(proc, wav_bytes, reset=True)
                scores = meta.get("scores", [])
                ok = len(scores) > 0 and max(scores) > 0.5
                detail = {"chunks": len(scores), "max_score": round(max(scores), 4) if scores else 0.0}
            elif kind == "turn":
                meta, _ = call_worker(proc, wav_bytes)
                prob = float(meta.get("probability", -1.0))
                ok = 0.0 <= prob <= 1.0
                detail = {"probability": round(prob, 4), "complete": bool(meta.get("complete"))}
            elif kind == "stt":
                meta, _ = call_worker(proc, wav_bytes)
                txt = str(meta.get("text", "")).strip()
                ok = len(txt) > 0
                detail = {"text": txt}
            elif kind == "accent":
                meta, _ = call_worker(proc, text=test_text)
                accented_text = str(meta.get("model_text", ""))
                ok = "<ru>" in accented_text and "+" in accented_text
                detail = {"model_text": accented_text}
            else:  # tts
                meta, audio = call_worker(proc, model_text=accented_text, delivery=True)
                ok = len(audio) > 44100
                detail = {"pcm_bytes": len(audio), "duration_s": round(len(audio) / (44100 * 2), 2)}
            inf_ms = round((time.perf_counter() - t_inf) * 1000.0, 1)

            inf_snap, inf_err = snapshot_processes([wp])
            inf_info = inf_snap.get(wp.pid)
            if inf_err or inf_info is None:
                raise RuntimeError(f"Failed to snapshot {kind} after inference: {inf_err}")

            report[kind] = {
                "threads_arg": threads,
                "load_ms": load_ms,
                "inference_ms": inf_ms,
                "inference_ok": ok,
                "inference_detail": detail,
                "after_init": {
                    "private_mib": round(init_info["private_bytes"] / (1024 * 1024), 2),
                    "private_ws_mib": round(init_info["private_ws_bytes"] / (1024 * 1024), 2),
                    "threads": init_info["threads"],
                },
                "after_direct_inference": {
                    "private_mib": round(inf_info["private_bytes"] / (1024 * 1024), 2),
                    "private_ws_mib": round(inf_info["private_ws_bytes"] / (1024 * 1024), 2),
                    "threads": inf_info["threads"],
                },
            }
        finally:
            if proc.stdin and not proc.stdin.closed:
                proc.stdin.close()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
    return report


async def run_local_voice_dialogue(
    port: int,
    token: str,
    session_id: str,
) -> dict[str, Any]:
    """Stream local WAV fixtures through /ws/voice-input/{session_id}?version=3 (no mic/speakers)."""
    uri = f"ws://127.0.0.1:{port}/ws/voice-input/{session_id}?version=3&token={token}"
    transcripts: list[str] = []
    ready_received = False

    fixtures = [
        FIXTURES_DIR / "complete_question_ru.wav",
        FIXTURES_DIR / "short_pause_continuation_ru.wav",
    ]

    async with websockets.connect(uri, open_timeout=10, close_timeout=5, proxy=None) as ws:
        await ws.send(json.dumps({"type": "voice.input.start"}))
        ready_msg = json.loads(await asyncio.wait_for(ws.recv(), timeout=10.0))
        ready_received = ready_msg.get("type") == "voice.input.ready"

        async def receiver() -> None:
            while True:
                try:
                    raw = await asyncio.wait_for(ws.recv(), timeout=1.0)
                except asyncio.TimeoutError:
                    continue
                except websockets.ConnectionClosed:
                    break
                if isinstance(raw, str):
                    msg = json.loads(raw)
                    if msg.get("type") == "voice.input.transcript":
                        transcripts.append(str(msg.get("transcript", "")))

        recv_task = asyncio.create_task(receiver())
        try:
            for wav_path in fixtures:
                pcm = read_pcm16_wav(wav_path) + bytes(64000)  # +2.0 s silence for Smart Turn / end-of-turn
                chunk_size = 1600  # 50 ms at 16 kHz PCM16 mono
                for i in range(0, len(pcm), chunk_size):
                    await ws.send(pcm[i:i + chunk_size])
                    await asyncio.sleep(0.015)
            # Allow final STT/LLM/TTS turn to complete on server side
            deadline = time.time() + 15.0
            while not transcripts and time.time() < deadline:
                await asyncio.sleep(0.2)
            await ws.send(json.dumps({"type": "voice.input.stop"}))
        finally:
            recv_task.cancel()
            try:
                await recv_task
            except asyncio.CancelledError:
                pass

    return {
        "ready_received": ready_received,
        "transcripts": transcripts,
    }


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
            deltas = [
                "Я открыла замок и вошла в старинный замок. ",
                "Всё готово, тестируем квазинейронный ассистент Ирис!",
            ]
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
        user32.PostMessageW(hwnd, WM_CLOSE, 0, 0)
    return True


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


def terminate_tree(pid: int) -> None:
    try:
        parent = psutil.Process(pid)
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


def main() -> int:
    bloom_pos, monitors = find_non_fullscreen_bloom_pos()
    anim_on = animations_enabled()
    results: dict[str, Any] = {
        "environment": {
            "logical_cpus": LOGICAL_CPUS,
            "animations_enabled": anim_on,
            "reduced_motion": not anim_on,
            "monitors": monitors,
            "chosen_bloom_position": bloom_pos,
        },
        "checks": {},
        "voice_workers": {},
        "voice_dialogue": {},
        "bloom_details": {},
        "benchmarks": {},
    }
    if bloom_pos is None:
        raise RuntimeError("No non-fullscreen monitor available for visible Bloom measurement")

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

            # --- Part A0: Direct per-worker after_init + 1 genuine inference verification ---
            if MODELS_DIR.exists() and (PREVIEW_DIR / "iris-model.exe").exists():
                worker_report = probe_workers_init_and_inference(env)
                results["voice_workers"] = worker_report
                results["checks"]["voice_direct_inference_all_5"] = all(
                    worker_report.get(k, {}).get("inference_ok") is True
                    for k in ("stt", "vad", "turn", "accent", "tts")
                )

            # --- Part A: iris-core direct checks + States 1, 6 (before/warmup/dialogue), 8 ---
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
                client = httpx.Client(base_url=base, headers=headers, timeout=30.0, trust_env=False)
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
                    raise RuntimeError(f"iris-core did not become healthy; last_err={last_err}")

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

                core_p = psutil.Process(core_proc.pid)
                core_tree = lambda: [core_p] + core_p.children(recursive=True)

                # State 1: Text Core only (before any voice models loaded)
                models_before = {m["id"]: m["status"] for m in client.get("/models").json().get("models", [])}
                results["checks"]["voice_before_load_clean"] = (
                    len(core_p.children(recursive=True)) == 0
                    and all(models_before.get(k) == "unloaded" for k in ("stt", "vad", "turn", "accent", "tts", "e5"))
                )
                results["benchmarks"]["1_text_core_only"] = sample_process_tree(core_tree, 10.0)

                # Named Pipe IPC handshake + StateEvent + allowlist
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

                # Voice Stage C & D: enable TTS, warm all 5 voice models, run full local dialogue, unload
                if MODELS_DIR.exists() and (PREVIEW_DIR / "iris-model.exe").exists():
                    # Check default behavior first (with voice_tts_enabled=false) to document root cause
                    prep_default = client.post("/voice/preparation/start", timeout=120.0).json()
                    models_default = {m["id"]: m["status"] for m in client.get("/models").json().get("models", [])}
                    results["benchmarks"]["6a_voice_default_tts_off"] = sample_process_tree(core_tree, 5.0)
                    results["voice_dialogue"]["default_tts_off_prep"] = prep_default
                    results["voice_dialogue"]["default_tts_off_models"] = models_default

                    # Now enable voice_tts_enabled=true so RUAccent + TeraTTSv2 load alongside STT/VAD/Turn
                    tts_on = client.patch("/settings/runtime", json={"voice_tts_enabled": True})
                    assert tts_on.status_code == 200 and tts_on.json().get("voice_tts_enabled") is True
                    prep_full = client.post("/voice/preparation/start", timeout=180.0).json()
                    models_full = {m["id"]: m["status"] for m in client.get("/models").json().get("models", [])}
                    rd_full = client.get("/readiness").json().get("voice_preparation", {})
                    results["checks"]["voice_all_5_models_ready"] = (
                        rd_full.get("phase") == "ready"
                        and rd_full.get("completed") == 5
                        and rd_full.get("total") == 5
                        and all(models_full.get(k) == "ready" for k in ("stt", "vad", "turn", "accent", "tts"))
                        and models_full.get("e5") == "unloaded"
                    )
                    results["voice_dialogue"]["full_prep"] = prep_full
                    results["voice_dialogue"]["full_models"] = models_full
                    results["benchmarks"]["6_voice_models_after_warmup"] = sample_process_tree(core_tree, 10.0)

                    # Full local voice dialogue over WS on local WAV fixtures (no mic, no speakers, no paid API)
                    sess = client.post("/conversation/session").json()
                    session_id = str(sess["session_id"])
                    dlg = asyncio.run(run_local_voice_dialogue(port, token, session_id))
                    # Run /voice/preview to exercise RUAccent + TeraTTSv2 on iris-core's live workers (returns WAV, no speakers)
                    t_prev = time.perf_counter()
                    prev_resp = client.post("/voice/preview", timeout=60.0)
                    prev_ms = round((time.perf_counter() - t_prev) * 1000.0, 1)
                    preview_wav_ok = (
                        prev_resp.status_code == 200
                        and "audio/wav" in prev_resp.headers.get("content-type", "")
                        and len(prev_resp.content) > 44100
                    )
                    # Check if WS turn also produced latency samples
                    lat_resp = client.get("/debug/voice/latency").json()
                    latency_samples = lat_resp.get("items", []) if isinstance(lat_resp, dict) else []
                    vstate = client.get("/voice/state").json()
                    dlg_timeline = client.get("/timeline/messages", params={"session_id": session_id, "limit": 10}).json()
                    time.sleep(2.0)  # settle transient buffers before steady-state post-dialogue sample
                    results["voice_dialogue"]["session_id"] = session_id
                    results["voice_dialogue"]["ws"] = dlg
                    results["voice_dialogue"]["timeline_count"] = len(dlg_timeline.get("items", []))
                    results["voice_dialogue"]["latency_samples"] = latency_samples
                    results["voice_dialogue"]["voice_preview"] = {
                        "ok": preview_wav_ok,
                        "status_code": prev_resp.status_code,
                        "wav_bytes": len(prev_resp.content),
                        "duration_s": round(max(0, len(prev_resp.content) - 44) / (44100 * 2), 2),
                        "elapsed_ms": prev_ms,
                    }
                    results["voice_dialogue"]["voice_state_after"] = vstate
                    results["checks"]["voice_full_dialogue_ok"] = (
                        dlg["ready_received"]
                        and len(dlg["transcripts"]) > 0
                        and preview_wav_ok
                    )
                    results["checks"]["voice_no_wasapi_opened"] = vstate.get("active") is False
                    results["benchmarks"]["6b_voice_models_after_dialogue"] = sample_process_tree(core_tree, 10.0)

                    # Headless reference for State 7 (exact measurement of core + 5 warmed voice models without UI)
                    results["benchmarks"]["7_voice_models_ui_closed_headless"] = results["benchmarks"]["6b_voice_models_after_dialogue"]

                    # Manual unload -> zero children
                    client.post("/voice/unload", timeout=30.0)
                    deadline = time.time() + 5.0
                    while core_p.children(recursive=True) and time.time() < deadline:
                        time.sleep(0.2)
                    children_after = core_p.children(recursive=True)
                    results["checks"]["manual_unload_zero_children"] = len(children_after) == 0
                    results["benchmarks"]["8_after_manual_unload"] = sample_process_tree(core_tree, 5.0)

                client.post("/internal/shutdown")
            finally:
                terminate_tree(core_proc.pid)

            # --- Part B: IrisTiny & Bloom (tray-only vs visible awake / sleep / active animation) ---
            # 5a: Default empty LOCALAPPDATA (bloom_desktop=false) — explains old 2.31 MiB / 0.00% result
            tiny_tray_data = Path(tmp) / "tiny-tray-data"
            tiny_tray_data.mkdir(exist_ok=True)
            tiny_tray_env = os.environ.copy()
            tiny_tray_env["LOCALAPPDATA"] = str(tiny_tray_data)
            tiny_tray_env["IRIS_IPC_PIPE_NAME"] = rf"\\.\pipe\IrisCore.none.{os.getpid()}"
            tiny_tray_proc = subprocess.Popen([str(tiny_exe)], env=tiny_tray_env, cwd=str(PREVIEW_DIR))
            try:
                time.sleep(2.5)
                tp = psutil.Process(tiny_tray_proc.pid)
                bl_tray = find_class_windows(tiny_tray_proc.pid, "IrisTiny.Bloom")
                results["bloom_details"]["5a_tray_only_windows"] = bl_tray
                results["benchmarks"]["5a_standalone_iris_tiny_tray_only"] = sample_process_tree(lambda: [tp], 5.0)
                results["checks"]["standalone_tiny_alive"] = tp.is_running()
            finally:
                terminate_tree(tiny_tray_proc.pid)

            # 5b/5c/5d: Visible active Bloom on non-fullscreen monitor
            tiny_bloom_data = Path(tmp) / "tiny-bloom-data"
            cfg_dir = tiny_bloom_data / "IrisTiny"
            cfg_dir.mkdir(parents=True, exist_ok=True)
            (cfg_dir / "settings.json").write_text(json.dumps({
                "bloom_desktop": True,
                "avatar_position": bloom_pos,
                "bloom_music": False,
                "bloom_voice": False,
            }), encoding="utf-8")
            tiny_bloom_env = os.environ.copy()
            tiny_bloom_env["LOCALAPPDATA"] = str(tiny_bloom_data)
            tiny_bloom_env["IRIS_IPC_PIPE_NAME"] = rf"\\.\pipe\IrisCore.none.{os.getpid()}"
            tiny_bloom_proc = subprocess.Popen([str(tiny_exe)], env=tiny_bloom_env, cwd=str(PREVIEW_DIR))
            try:
                time.sleep(3.0)
                bp = psutil.Process(tiny_bloom_proc.pid)
                av_wins = find_class_windows(tiny_bloom_proc.pid, "IrisTiny.Avatar")
                bl_wins = find_class_windows(tiny_bloom_proc.pid, "IrisTiny.Bloom")
                if not av_wins or not bl_wins or not bl_wins[0]["visible"] or bl_wins[0]["size"] != [252, 252]:
                    raise RuntimeError(f"Bloom window is not genuinely visible at 252x252: avatar={av_wins} bloom={bl_wins}")
                av_hwnd = av_wins[0]["hwnd"]
                bl_rect = bl_wins[0]["rect"]
                results["checks"]["bloom_visible_and_252x252"] = True

                # 5b: Awake (10 s CPU, then separate 4 s FPS)
                b_awake = sample_process_tree(lambda: [bp], 10.0)
                fps_awake = sample_visual_fps(bl_rect, 4.0)
                b_awake["visual_fps"] = fps_awake["fps"]
                results["benchmarks"]["5b_bloom_awake"] = b_awake
                results["bloom_details"]["5b_awake"] = {"window": bl_wins[0], "fps": fps_awake}

                # 5c: Sleep (LIE -> wait 5 s, verify visible, 10 s CPU, then separate 4 s FPS)
                user32.PostMessageW(av_hwnd, TINY_PANEL_COMMAND, TINY_CMD_LIE, 0)
                time.sleep(5.0)
                bl_sleep = find_class_windows(tiny_bloom_proc.pid, "IrisTiny.Bloom")
                assert bl_sleep and bl_sleep[0]["visible"] and bl_sleep[0]["size"] == [252, 252]
                b_sleep = sample_process_tree(lambda: [bp], 10.0)
                fps_sleep = sample_visual_fps(bl_sleep[0]["rect"], 4.0)
                b_sleep["visual_fps"] = fps_sleep["fps"]
                results["benchmarks"]["5c_bloom_sleep"] = b_sleep
                results["bloom_details"]["5c_sleep"] = {"window": bl_sleep[0], "fps": fps_sleep}

                # 5d: Active animation (STAND + periodic Busy every 2.5 s)
                user32.PostMessageW(av_hwnd, TINY_PANEL_COMMAND, TINY_CMD_STAND, 0)
                time.sleep(0.2)
                def pulse_busy(duration_s: float) -> None:
                    end = time.perf_counter() + duration_s
                    while time.perf_counter() < end:
                        user32.PostMessageW(av_hwnd, TINY_BLOOM_TEST_EVENT, TINY_TEST_BUSY, 0)
                        time.sleep(min(2.5, max(0.0, end - time.perf_counter())))
                b_active = sample_process_tree(lambda: [bp], 10.0, during_wait=pulse_busy)
                user32.PostMessageW(av_hwnd, TINY_BLOOM_TEST_EVENT, TINY_TEST_BUSY, 0)
                bl_active = find_class_windows(tiny_bloom_proc.pid, "IrisTiny.Bloom")
                fps_active = sample_visual_fps(bl_active[0]["rect"], 4.0)
                b_active["visual_fps"] = fps_active["fps"]
                results["benchmarks"]["5d_bloom_active_animation"] = b_active
                results["bloom_details"]["5d_active"] = {"window": bl_active[0], "fps": fps_active}
            finally:
                terminate_tree(tiny_bloom_proc.pid)

            # --- Part C: States 2, 3, 4, 9 — Preview Iris.exe + WebView2 teardown & 3 reopen cycles ---
            if iris_exe.exists():
                exe_bytes = iris_exe.read_bytes()
                results["checks"]["preview_embedded_frontend"] = (
                    b"/assets/" in exe_bytes and b"index.html" in exe_bytes and len(exe_bytes) > 20_000_000
                )
                ui_profile = Path(tmp) / "ui-profile"
                wv_dir = ui_profile / "webview2"
                ui_local = Path(tmp) / "ui-localappdata"
                (ui_local / "IrisTiny").mkdir(parents=True, exist_ok=True)
                (ui_local / "IrisTiny" / "settings.json").write_text(json.dumps({
                    "bloom_desktop": False,
                    "avatar_position": bloom_pos,
                    "bloom_music": False,
                    "bloom_voice": False,
                }), encoding="utf-8")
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
                    "LOCALAPPDATA": str(ui_local),
                    "IRIS_MODEL_WORKER": str(PREVIEW_DIR / "iris-model.exe"),
                    "ORT_DYLIB_PATH": str(PREVIEW_DIR / "onnxruntime.dll"),
                })
                iris_proc = subprocess.Popen([str(iris_exe)], env=ui_env, cwd=str(PREVIEW_DIR))
                try:
                    iris_p = psutil.Process(iris_proc.pid)
                    wv_open = wait_for_webview2(wv_dir, expect_present=True, timeout_s=15.0)
                    time.sleep(8.0)
                    wv_open = find_webview2_for_dir(wv_dir)
                    children_open = iris_p.children(recursive=True)
                    results["checks"]["ui_webview2_started"] = len(wv_open) > 0
                    results["checks"]["desktop_spawned_iris_core"] = any(
                        (ch.name() or "").lower() == "iris-core.exe" for ch in children_open
                    )

                    # State 2: Iris with open UI
                    results["benchmarks"]["2_iris_with_open_ui"] = sample_process_tree(
                        lambda: [iris_p] + iris_p.children(recursive=True) + find_webview2_for_dir(wv_dir),
                        5.0,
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
                    results["benchmarks"]["3_iris_in_tray_no_webview2"] = sample_process_tree(
                        lambda: [iris_p] + iris_p.children(recursive=True) + find_webview2_for_dir(wv_dir),
                        5.0,
                    )

                    # State 4: Iris in tray with Bloom (IrisTiny --avatar-host)
                    bloom_proc = subprocess.Popen([str(tiny_exe), "--avatar-host"], env=ui_env, cwd=str(PREVIEW_DIR))
                    try:
                        time.sleep(2.5)
                        bloom_p = psutil.Process(bloom_proc.pid)
                        av_host_wins = find_class_windows(bloom_proc.pid, "IrisTiny.Avatar")
                        bl_before_attach = find_class_windows(bloom_proc.pid, "IrisTiny.Bloom")
                        results["bloom_details"]["4_avatar_host_visible_before_attach"] = bool(
                            bl_before_attach and bl_before_attach[0]["visible"]
                        )
                        # Send ATTACH_AVATAR (same message Tauri/second instance sends to show Bloom)
                        if av_host_wins:
                            user32.PostMessageW(av_host_wins[0]["hwnd"], TINY_ATTACH_AVATAR, 0, 0)
                            time.sleep(2.0)
                        bl_host = find_class_windows(bloom_proc.pid, "IrisTiny.Bloom")
                        host_visible = bool(bl_host and bl_host[0]["visible"] and bl_host[0]["size"] == [252, 252])
                        results["checks"]["tray_bloom_visible_and_252x252"] = host_visible
                        results["bloom_details"]["4_tray_bloom_window"] = bl_host[0] if bl_host else None
                        if not host_visible:
                            raise RuntimeError(f"Tray Bloom host not visible at 252x252: {bl_host}")
                        results["benchmarks"]["4_iris_in_tray_with_bloom"] = sample_process_tree(
                            lambda: [iris_p] + iris_p.children(recursive=True) + [bloom_p] + find_webview2_for_dir(wv_dir),
                            10.0,
                        )
                    finally:
                        terminate_tree(bloom_proc.pid)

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
                    results["benchmarks"]["9_after_3_ui_cycles"] = sample_process_tree(
                        lambda: [iris_p] + iris_p.children(recursive=True) + find_webview2_for_dir(wv_dir),
                        5.0,
                    )
                finally:
                    terminate_tree(iris_proc.pid)
                    time.sleep(0.5)
                    results["checks"]["zero_leaked_webview2_after_exit"] = len(find_webview2_for_dir(wv_dir)) == 0

            # Note composite estimate for State 7 (tray shell overhead + headless voice models)
            if "1_text_core_only" in results["benchmarks"] and "3_iris_in_tray_no_webview2" in results["benchmarks"] and "6b_voice_models_after_dialogue" in results["benchmarks"]:
                tray_overhead_priv = round(
                    results["benchmarks"]["3_iris_in_tray_no_webview2"]["private_mib"]
                    - results["benchmarks"]["1_text_core_only"]["private_mib"],
                    2,
                )
                tray_overhead_ws = round(
                    results["benchmarks"]["3_iris_in_tray_no_webview2"]["private_ws_mib"]
                    - results["benchmarks"]["1_text_core_only"]["private_ws_mib"],
                    2,
                )
                results["benchmarks"]["7_estimated_tray_plus_voice"] = {
                    "note": "Composite: measured headless core+5 voice models + measured tray shell overhead (State 3 - State 1). Tauri generates an internal random desktop token so external probe cannot call /voice/preparation/start on Tauri-owned core directly.",
                    "tray_overhead_private_mib": tray_overhead_priv,
                    "tray_overhead_private_ws_mib": tray_overhead_ws,
                    "private_mib": round(results["benchmarks"]["6b_voice_models_after_dialogue"]["private_mib"] + tray_overhead_priv, 2),
                    "private_ws_mib": round(results["benchmarks"]["6b_voice_models_after_dialogue"]["private_ws_mib"] + tray_overhead_ws, 2),
                    "valid": True,
                }

            results["checks"]["all_samples_valid"] = all(
                v.get("valid") is True
                for k, v in results["benchmarks"].items()
                if isinstance(v, dict) and "valid" in v
            )
    finally:
        stub.shutdown()

    out_path = ROOT / "artifacts" / "stage4-results.json"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(results, indent=2, ensure_ascii=False), encoding="utf-8")
    print(json.dumps(results, indent=2, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
