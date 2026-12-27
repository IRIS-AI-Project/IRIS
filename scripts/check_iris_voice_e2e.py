#!/usr/bin/env python3
"""End-to-end verification of the Iris packaged voice pipeline using local audio fixtures.

Tests the REAL packaged iris-core.exe + iris-model.exe + Iris.exe against existing local
models (e.g. D:\\irisss\\Iris-models) and a loopback OpenAI-compatible SSE stub server.
Never uses paid APIs, real microphone, real speakers, user profile, or modifies weights.

For a core-only timing run, pass APP_DIR MODELS_DIR --latency [natural|short|patient].
All timestamps except STT compute and total duration are relative to the fixture's
last audible frame. Responses use a fixed local word stream, one word per 60 ms.
Estimated speech times assume a gapless local player starting at WAV arrival.
"""
from __future__ import annotations

import asyncio
import http.server
import io
import json
import math
import os
import socket
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
import wave
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
APP_DIR = Path(
    sys.argv[1]
    if len(sys.argv) > 1
    else ROOT / "artifacts" / "Iris-0.10.0-rc.3-voice-e2e" / "Iris-0.10.0-rc.3-app"
)
MODELS_DIR = Path(sys.argv[2] if len(sys.argv) > 2 else r"D:\irisss\Iris-models")
CORE_EXE = APP_DIR / "core" / "iris-core.exe"
IRIS_EXE = APP_DIR / "Iris.exe"
FIXTURES_DIR = ROOT / "tests" / "fixtures" / "live_audio"
OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))
TOKEN = "iris-voice-e2e-token"


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def read_wav_pcm16(path: Path) -> tuple[bytes, int]:
    with wave.open(str(path), "rb") as w:
        assert w.getnchannels() == 1, f"{path}: expected mono"
        assert w.getsampwidth() == 2, f"{path}: expected 16-bit PCM"
        return w.readframes(w.getnframes()), w.getframerate()


def linear_resample_pcm16(pcm: bytes, src_rate: int, dst_rate: int) -> bytes:
    if src_rate == dst_rate:
        return pcm
    n_in = len(pcm) // 2
    samples = struct.unpack(f"<{n_in}h", pcm)
    n_out = max(1, int(round(n_in * dst_rate / src_rate)))
    step = src_rate / dst_rate
    out = bytearray(n_out * 2)
    for i in range(n_out):
        pos = i * step
        idx = int(pos)
        frac = pos - idx
        s0 = samples[min(idx, n_in - 1)]
        s1 = samples[min(idx + 1, n_in - 1)]
        val = int(round(s0 + (s1 - s0) * frac))
        val = max(-32768, min(32767, val))
        struct.pack_into("<h", out, i * 2, val)
    return bytes(out)


def verify_wav_bytes(data: bytes, *, measure_speech: bool = False) -> dict[str, Any]:
    with wave.open(io.BytesIO(data), "rb") as w:
        ch = w.getnchannels()
        sw = w.getsampwidth()
        sr = w.getframerate()
        nframes = w.getnframes()
        raw = w.readframes(nframes)
    assert ch == 1, f"Expected mono WAV, got {ch}"
    assert sw == 2, f"Expected 16-bit WAV, got {sw * 8}-bit"
    assert sr == 44100, f"Expected 44100 Hz WAV, got {sr}"
    duration = nframes / sr
    samples = struct.unpack(f"<{nframes}h", raw)
    rms = math.sqrt(sum((s / 32768.0) ** 2 for s in samples) / max(1, nframes))
    info = {"sample_rate": sr, "channels": ch, "duration_s": round(duration, 3), "rms": round(rms, 4), "bytes": len(data)}
    if measure_speech:
        start = next(i for i, sample in enumerate(samples) if abs(sample) >= 328)
        tail = next(i for i, sample in enumerate(reversed(samples)) if abs(sample) >= 328)
        info.update(lead_ms=round(start * 1000 / sr), tail_ms=round(tail * 1000 / sr))
    return info


def child_model_pids(core_pid: int) -> list[int]:
    cmd = (
        f"Get-CimInstance Win32_Process -Filter \"Name='iris-model.exe' AND ParentProcessId={core_pid}\" "
        "| Select-Object -ExpandProperty ProcessId"
    )
    res = subprocess.run(["pwsh", "-NoProfile", "-Command", cmd], capture_output=True, text=True, timeout=15)
    return [int(line.strip()) for line in res.stdout.splitlines() if line.strip().isdigit()]


def list_named_pids(name: str) -> list[int]:
    cmd = f"Get-Process -Name '{name}' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id"
    res = subprocess.run(["pwsh", "-NoProfile", "-Command", cmd], capture_output=True, text=True, timeout=15)
    return [int(line.strip()) for line in res.stdout.splitlines() if line.strip().isdigit()]


class StubState:
    slow_mode: bool = False
    latency_reply: str = ""
    requests: list[str] = []


STUB = StubState()


class StubLLMHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, format: str, *args: Any) -> None:
        return

    def do_POST(self) -> None:
        length = int(self.headers.get("Content-Length", "0"))
        raw = self.rfile.read(length)
        payload = json.loads(raw.decode("utf-8"))
        msgs = payload.get("messages", [])
        last_user = next((m.get("content", "") for m in reversed(msgs) if m.get("role") == "user"), "")
        if isinstance(last_user, str):
            STUB.requests.append(last_user)
        stream = bool(payload.get("stream"))
        if not stream:
            body = json.dumps({
                "id": "stub-1",
                "object": "chat.completion",
                "choices": [{
                    "index": 0,
                    "finish_reason": "stop",
                    "message": {
                        "role": "assistant",
                        "content": json.dumps({"reply": "Привет! Всё отлично работает.", "emotion": "calm", "intent": "casual_chat"}, ensure_ascii=False),
                    },
                }],
                "usage": {"prompt_tokens": 10, "completion_tokens": 8, "total_tokens": 18},
            }).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return

        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream; charset=utf-8")
        self.send_header("Cache-Control", "no-cache")
        self.end_headers()

        if STUB.latency_reply:
            chunks = [word + " " for word in STUB.latency_reply.split()]
            delay = 0.06
        elif STUB.slow_mode:
            chunks = [
                "Первое предложение для проверки перебивания! ",
                "Второе длинное предложение которое должно быть отменено. ",
                "Третье предложение никогда не должно завершиться. ",
                "Четвёртое предложение для надёжного теста отмены.",
            ]
            delay = 0.7
        else:
            chunks = [
                "Привет! ",
                "Я отлично тебя слышу.",
            ]
            delay = 0.03

        try:
            for ch in chunks:
                ev = {
                    "id": "stub-sse",
                    "object": "chat.completion.chunk",
                    "choices": [{"index": 0, "delta": {"content": ch}, "finish_reason": None}],
                }
                self.wfile.write(f"data: {json.dumps(ev, ensure_ascii=False)}\n\n".encode("utf-8"))
                self.wfile.flush()
                time.sleep(delay)
            done_ev = {
                "id": "stub-sse",
                "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 12, "completion_tokens": 10, "total_tokens": 22},
            }
            self.wfile.write(f"data: {json.dumps(done_ev)}\n\n".encode("utf-8"))
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError, OSError):
            pass


class CoreHarness:
    def __init__(self, models_dir: Path, stub_port: int):
        self.tmp = tempfile.TemporaryDirectory(prefix="iris-voice-e2e-")
        self.profile = Path(self.tmp.name) / "profile"
        self.profile.mkdir(parents=True)
        (self.profile / "models-location.json").write_text(
            json.dumps({"directory": str(models_dir)}, ensure_ascii=False),
            encoding="utf-8",
        )
        (self.profile / "settings.json").write_text(
            json.dumps({"schema_version": 1, "settings": {"voice_tts_enabled": True, "voice_preparation_mode": "ask", "memory_enabled": False}}, ensure_ascii=False),
            encoding="utf-8",
        )
        self.port = free_port()
        self.base = f"http://127.0.0.1:{self.port}"
        env = os.environ.copy()
        env.update({
            "NEUROASIST_APP_DATA_DIR": str(self.profile),
            "NEUROASIST_PORT": str(self.port),
            "NEUROASIST_DESKTOP_TOKEN": TOKEN,
            "NEUROASIST_CREDENTIALS_STDIN": "0",
            "NEUROASIST_MANAGED_MODELS": "1",
            "DEEPSEEK_BASE_URL": f"http://127.0.0.1:{stub_port}/v1",
            "DEEPSEEK_API_KEY": "",
        })
        for k in ("IRIS_MODEL_DIR", "IRIS_STT_DEVICE", "IRIS_TTS_DEVICE", "ORT_GPU_DYLIB_PATH"):
            env.pop(k, None)
        self.proc = subprocess.Popen(
            [str(CORE_EXE)],
            cwd=str(CORE_EXE.parent),
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self._wait_health()

    def req(self, method: str, path: str, body: dict | None = None, timeout: float = 20.0):
        data = json.dumps(body).encode("utf-8") if body is not None else None
        headers = {"X-NeuroAsist-Token": TOKEN}
        if data is not None:
            headers["Content-Type"] = "application/json"
        r = urllib.request.Request(f"{self.base}{path}", data=data, method=method, headers=headers)
        try:
            with OPENER.open(r, timeout=timeout) as resp:
                return resp.status, json.loads(resp.read().decode("utf-8"))
        except urllib.error.HTTPError as e:
            raw = e.read().decode("utf-8", errors="replace")
            try:
                return e.code, json.loads(raw)
            except Exception:
                return e.code, {"detail": raw}

    def _wait_health(self):
        for _ in range(100):
            try:
                st, _ = self.req("GET", "/health", timeout=2.0)
                if st == 200:
                    return
            except Exception:
                time.sleep(0.1)
        raise RuntimeError("iris-core did not become healthy")

    def prepare_voice(self, timeout: float = 60.0) -> dict:
        st, _ = self.req("POST", "/voice/preparation/start")
        assert st == 200
        deadline = time.time() + timeout
        last = None
        while time.time() < deadline:
            st, rd = self.req("GET", "/readiness?include_models=false")
            assert st == 200
            last = rd
            if rd.get("voice_preparation", {}).get("phase") == "ready" and rd.get("live_ready") and rd.get("tts") == "ready":
                return rd
            if rd.get("voice_preparation", {}).get("phase") == "failed":
                raise AssertionError(f"Voice preparation failed: {rd}")
            time.sleep(0.25)
        raise AssertionError(f"Timed out waiting for voice ready: {last}")

    def close(self):
        try:
            self.req("POST", "/internal/shutdown", timeout=3.0)
        except Exception:
            pass
        try:
            self.proc.wait(timeout=5)
        except Exception:
            self.proc.kill()
            self.proc.wait(timeout=3)
        self.tmp.cleanup()


async def run_voice_turn(
    port: int,
    session_id: str,
    fixture_name: str,
    stream_rate: int,
    expect_words: list[str],
    cancel_after_first_delta: bool = False,
    realtime: bool = False,
) -> dict[str, Any]:
    import websockets

    raw_pcm, wav_rate = read_wav_pcm16(FIXTURES_DIR / fixture_name)
    pcm = linear_resample_pcm16(raw_pcm, wav_rate, stream_rate)
    silence = bytes(stream_rate * (3 if realtime else 2) * 2)
    stream_bytes = pcm + silence
    frame_bytes = max(2, int(stream_rate * 0.020) * 2)  # 20 ms chunks
    if frame_bytes % 2 != 0:
        frame_bytes += 1

    out_uri = f"ws://127.0.0.1:{port}/ws/voice/{session_id}?version=1&token={TOKEN}"
    in_uri = f"ws://127.0.0.1:{port}/ws/voice-input/{session_id}?version=3&token={TOKEN}"

    input_events: list[dict] = []
    output_events: list[str] = []
    wav_infos: list[dict] = []
    utterance_started: dict | None = None
    transcript: str | None = None
    first_delta_cancelled = False
    timings: dict[str, int] = {}
    if realtime:
        # Compare runs against the same end of audible fixture speech, independent
        # of VAD thresholds and trailing WAV padding. Resolution is one frame.
        speech_end = max(
            i + frame_bytes for i in range(0, len(pcm), frame_bytes)
            if any(abs(s) >= 328 for s, in struct.iter_unpack("<h", pcm[i:i + frame_bytes]))
        ) / (2 * stream_rate)

    async with websockets.connect(out_uri, proxy=None, max_size=8 * 1024 * 1024) as ws_out:
        async with websockets.connect(in_uri, proxy=None) as ws_in:
            await ws_in.send(json.dumps({
                "type": "voice.input.start",
                "protocol_version": 3,
                "sample_rate": stream_rate,
                "channels": 1,
                "format": "pcm_s16le",
                "language": "ru",
                "capture_profile": "live",
            }))
            ready = json.loads(await asyncio.wait_for(ws_in.recv(), timeout=10.0))
            assert ready["type"] == "voice.input.ready", ready
            assert ready["source_sample_rate"] == stream_rate, ready
            assert ready["canonical_sample_rate"] == 16000, ready
            assert ready["resampled"] == (stream_rate != 16000), ready

            done = asyncio.Event()
            t_start = time.monotonic()

            def stamp(stage: str) -> None:
                if realtime:
                    timings.setdefault(stage, round((time.monotonic() - t_start - speech_end) * 1000))

            async def recv_in():
                nonlocal transcript
                while not done.is_set():
                    try:
                        raw = await asyncio.wait_for(ws_in.recv(), timeout=0.5)
                    except asyncio.TimeoutError:
                        continue
                    except websockets.ConnectionClosed:
                        break
                    msg = json.loads(raw)
                    input_events.append(msg)
                    if msg.get("type") == "voice.input.transcript":
                        stamp("transcript_ms")
                        if realtime:
                            timings["stt_compute_ms"] = msg["stt_ms"]
                        transcript = msg.get("transcript")

            async def recv_out():
                nonlocal utterance_started, first_delta_cancelled
                queued_until_ms = 0
                while not done.is_set():
                    try:
                        raw = await asyncio.wait_for(ws_out.recv(), timeout=0.5)
                    except asyncio.TimeoutError:
                        continue
                    except websockets.ConnectionClosed:
                        break
                    if isinstance(raw, bytes):
                        stamp("first_wav_ms")
                        arrived = time.monotonic()
                        output_events.append("binary_wav")
                        info = verify_wav_bytes(raw, measure_speech=realtime)
                        if realtime:
                            ready_ms = round((arrived - t_start - speech_end) * 1000)
                            play_ms = max(ready_ms, queued_until_ms)
                            timings.setdefault("estimated_onset_ms", play_ms + info["lead_ms"])
                            queued_until_ms = play_ms + round(info["duration_s"] * 1000)
                            timings["estimated_end_ms"] = queued_until_ms - info["tail_ms"]
                        wav_infos.append(info)
                    else:
                        msg = json.loads(raw)
                        etype = msg.get("type", "")
                        if etype == "voice.text.delta" and msg.get("delta"):
                            stamp("first_text_ms")
                        output_events.append(etype)
                        if etype == "voice.utterance.started":
                            utterance_started = msg
                        elif etype == "voice.text.delta" and cancel_after_first_delta and not first_delta_cancelled:
                            first_delta_cancelled = True
                            await ws_out.send(json.dumps({
                                "type": "voice.cancel",
                                "utterance_id": msg.get("utterance_id"),
                            }))
                        elif etype in ("voice.utterance.finished", "voice.utterance.cancelled"):
                            if etype == "voice.utterance.finished":
                                await ws_out.send(json.dumps({"type": "playback.started", "utterance_id": msg.get("utterance_id")}))
                                await ws_out.send(json.dumps({"type": "playback.finished", "utterance_id": msg.get("utterance_id")}))
                            done.set()
                            break
                        elif etype == "voice.error":
                            done.set()
                            raise AssertionError(f"Received voice.error: {msg}")

            ti = asyncio.create_task(recv_in())
            to = asyncio.create_task(recv_out())
            try:
                for i in range(0, len(stream_bytes), frame_bytes):
                    if realtime:
                        if done.is_set():
                            break
                        deadline = t_start + (i + frame_bytes) / (stream_rate * 2)
                        await asyncio.sleep(max(0, deadline - time.monotonic()))
                    await ws_in.send(stream_bytes[i:i + frame_bytes])
                    if not realtime:
                        await asyncio.sleep(0.008)
                try:
                    await asyncio.wait_for(done.wait(), timeout=20.0)
                except asyncio.TimeoutError:
                    print(f"  [TIMEOUT] stub_requests={STUB.requests}", flush=True)
                    raise
                await ws_in.send(json.dumps({"type": "voice.input.stop"}))
            finally:
                done.set()
                ti.cancel()
                to.cancel()
                await asyncio.gather(ti, to, return_exceptions=True)

    total_ms = round((time.monotonic() - t_start) * 1000)
    in_types = [e.get("type") for e in input_events]
    assert transcript, f"No transcript received for {fixture_name}@{stream_rate}Hz; in_types={in_types}"
    t_lower = transcript.lower()
    for word in expect_words:
        assert word.lower() in t_lower, f"Expected '{word}' in transcript '{transcript}' ({fixture_name}@{stream_rate}Hz)"

    if cancel_after_first_delta:
        assert "voice.utterance.cancelled" in output_events, output_events
    else:
        assert utterance_started and utterance_started.get("audio_enabled") is True, utterance_started
        assert "voice.utterance.started" in output_events, output_events
        assert "voice.metadata" in output_events, output_events
        assert "voice.text.delta" in output_events, output_events
        assert "tts.segment.started" in output_events, output_events
        assert "binary_wav" in output_events, output_events
        assert "tts.segment.finished" in output_events, output_events
        assert "voice.text.completed" in output_events, output_events
        assert "voice.utterance.finished" in output_events, output_events
        # Strict ordering check: started -> tts.segment.started -> binary_wav -> finished -> utterance.finished
        idx_u_start = output_events.index("voice.utterance.started")
        idx_seg_start = output_events.index("tts.segment.started")
        idx_wav = output_events.index("binary_wav")
        idx_seg_end = output_events.index("tts.segment.finished")
        idx_u_end = output_events.index("voice.utterance.finished")
        assert idx_u_start < idx_seg_start < idx_wav < idx_seg_end < idx_u_end, output_events
        assert wav_infos and wav_infos[0]["duration_s"] > 0.3, wav_infos
        assert wav_infos[0]["rms"] > 0.01, wav_infos

    return {
        "fixture": fixture_name,
        "stream_rate": stream_rate,
        "resampled": ready["resampled"],
        "vad_active": ready["vad"]["active_provider"],
        "transcript": transcript,
        "input_events": in_types,
        "output_events_count": len(output_events),
        "wav_segments": wav_infos,
        "total_ms": total_ms,
        **timings,
    }


def check_desktop_launch() -> dict[str, Any]:
    before_iris = set(list_named_pids("Iris"))
    before_core = set(list_named_pids("iris-core"))
    with tempfile.TemporaryDirectory(prefix="iris-vs-desk-e2e-") as tmp:
        profile = Path(tmp) / "profile"
        wv2 = Path(tmp) / "wv2"
        profile.mkdir()
        wv2.mkdir()
        (profile / "models-location.json").write_text(
            json.dumps({"directory": str(MODELS_DIR)}, ensure_ascii=False), encoding="utf-8"
        )
        (profile / "settings.json").write_text(
            json.dumps({"schema_version": 1, "settings": {"avatar_engine": "none"}}, ensure_ascii=False), encoding="utf-8"
        )
        env = os.environ.copy()
        env.update({
            "NEUROASIST_APP_DATA_DIR": str(profile),
            "WEBVIEW2_USER_DATA_FOLDER": str(wv2),
            "IRIS_IPC_PIPE_NAME": f"iris-voice-e2e-{os.getpid()}",
        })
        proc = subprocess.Popen([str(IRIS_EXE)], cwd=str(IRIS_EXE.parent), env=env)
        try:
            core_pid = None
            for _ in range(50):
                assert proc.poll() is None, f"Iris.exe exited early: {proc.returncode}"
                new_cores = set(list_named_pids("iris-core")) - before_core
                if new_cores:
                    core_pid = sorted(new_cores)[0]
                    break
                time.sleep(0.2)
            assert core_pid is not None, "Iris.exe did not spawn iris-core.exe"
            time.sleep(1.5)
            assert proc.poll() is None
            return {"status": "passed", "core_pid": core_pid}
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except Exception:
                    proc.kill()
            for pid in set(list_named_pids("iris-core")) - before_core:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
            for pid in set(list_named_pids("Iris")) - before_iris:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)


def check_latency(core: CoreHarness, pause: str) -> None:
    """Replay fixtures at wall-clock speed. Measure WAV arrival, not device playback."""
    assert pause in ("short", "natural", "patient")
    key = "live_conversation_pause_tolerance"
    status, settings = core.req("PATCH", "/settings/runtime", {key: pause})
    assert status == 200 and settings[key] == pause
    core.prepare_voice()
    samples = {"first_wav_ms": [], "estimated_onset_ms": [], "estimated_end_ms": []}
    # Include short sentences that already streamed promptly, soft boundaries
    # and a long unpunctuated opening. Keep this order identical across builds.
    for fixture, word, reply in [
        ("complete_question_ru", "думаешь", "Я тебя слышу, расскажи подробнее о том, что случилось сегодня."),
        ("quiet_ending_ru", "слышишь", "Да, слышу! Всё в порядке."),
        ("short_pause_continuation_ru", "работу", "Вот это новость, ты ведь давно хотел её закончить!"),
        ("complete_statement_ru", "работу", "Поздравляю! Как всё прошло?"),
        ("complete_question_ru", "думаешь", "Мне кажется здесь стоит немного подробнее обсудить с тобой саму идею и её реализацию."),
    ]:
        STUB.latency_reply = reply
        status, session = core.req("POST", "/conversation/session")
        assert status == 200
        result = asyncio.run(run_voice_turn(
            core.port, session["session_id"], fixture + ".wav", 16000, [word], realtime=True,
        ))
        assert result["input_events"].count("voice.input.transcript") == 1
        assert result["transcript_ms"] >= 0
        for field, values in samples.items():
            values.append(result[field])
        print(json.dumps({k: v for k, v in result.items()
                          if k in ("fixture", "vad_active") or k.endswith("_ms")}, ensure_ascii=False), flush=True)
    print(json.dumps({"pause": pause, "rate": settings["voice_playback_rate"],
                      **{f"median_{key}": statistics.median(values) for key, values in samples.items()}}))


def main() -> int:
    assert CORE_EXE.is_file(), f"Missing {CORE_EXE}"
    latency = sys.argv[3:4] == ["--latency"]
    if not latency:
        assert IRIS_EXE.is_file(), f"Missing {IRIS_EXE}"
    assert MODELS_DIR.is_dir(), f"Missing {MODELS_DIR}"

    stub_port = free_port()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", stub_port), StubLLMHandler)
    server_thread = threading.Thread(target=server.serve_forever, daemon=True)
    server_thread.start()

    results: dict[str, Any] = {}
    core = CoreHarness(MODELS_DIR, stub_port)
    try:
        if latency:
            check_latency(core, sys.argv[4] if len(sys.argv) > 4 else "natural")
            return 0
        print("[1/8] Preparing real local voice models...")
        rd = core.prepare_voice()
        assert rd["live_ready"] and rd["tts"] == "ready"
        st, sess = core.req("POST", "/conversation/session")
        assert st == 200
        session_id = sess["session_id"]

        print("[2/8] Full 48 kHz voice turn (complete_question_ru.wav -> STT -> LLM -> TTS WAV)...")
        results["1_turn_48khz"] = asyncio.run(run_voice_turn(
            core.port, session_id, "complete_question_ru.wav", 48000, ["ирис", "думаешь"]
        ))
        st, diag = core.req("GET", "/debug/voice/diagnostics")
        assert st == 200
        assert diag["diagnostics"]["transcripts"] >= 1
        assert diag["diagnostics"]["tts_segments_sent"] >= 1
        assert diag["diagnostics"]["playback_started"] >= 1
        assert diag["diagnostics"]["playback_finished"] >= 1
        assert diag["diagnostics"]["tts_errors"] == 0, diag
        assert diag["diagnostics"]["errors"] == 0, diag
        results["1_diagnostics"] = diag["diagnostics"]
        st, msgs = core.req("GET", f"/timeline/messages?session_id={session_id}&limit=10")
        assert st == 200 and len(msgs.get("items", [])) >= 2, msgs

        print("[3/8] 44.1 kHz (quiet_ending_ru.wav) & 16 kHz (short_pause_continuation_ru.wav)...")
        results["2_turn_44k1"] = asyncio.run(run_voice_turn(
            core.port, session_id, "quiet_ending_ru.wav", 44100, ["слышишь"]
        ))
        results["3_turn_16k"] = asyncio.run(run_voice_turn(
            core.port, session_id, "short_pause_continuation_ru.wav", 16000, ["работу"]
        ))

        print("[4/8] Barge-in / mid-utterance cancellation...")
        STUB.slow_mode = True
        try:
            results["4_barge_in_cancel"] = asyncio.run(run_voice_turn(
                core.port, session_id, "complete_statement_ru.wav", 48000, ["работу"], cancel_after_first_delta=True
            ))
        finally:
            STUB.slow_mode = False

        print("[5/8] Rapid mic re-enable / reconnect (no 503)...")
        results["5_reconnect_48khz"] = asyncio.run(run_voice_turn(
            core.port, session_id, "complete_question_ru.wav", 48000, ["ирис"]
        ))

        print("[6/8] Finish dialog & start new session...")
        st, new_sess = core.req("POST", "/conversation/session/reset", {"boundary_reason": "manual_reset"})
        assert st == 200 and new_sess["session_id"] != session_id
        results["6_new_dialog_48khz"] = asyncio.run(run_voice_turn(
            core.port, new_sess["session_id"], "complete_question_ru.wav", 48000, ["ирис"]
        ))

        print("[7/8] Unload models -> restore -> full 48 kHz voice turn...")
        st, un = core.req("POST", "/voice/unload")
        assert st == 200 and un["phase"] == "unloaded"
        time.sleep(0.5)
        assert len(child_model_pids(core.proc.pid)) == 0, "Model workers lingered after unload"
        core.prepare_voice()
        results["7_after_unload_restore"] = asyncio.run(run_voice_turn(
            core.port, new_sess["session_id"], "complete_question_ru.wav", 48000, ["ирис"]
        ))

        print("[8/8] Audio device enumeration, switching, and Iris.exe launch sanity...")
        st, devs = core.req("GET", "/voice/devices")
        assert st == 200 and devs.get("native") is True
        test_in = devs["inputs"][0]["device_id"] if devs.get("inputs") else ""
        test_out = devs["outputs"][0]["device_id"] if devs.get("outputs") else ""
        st, patched = core.req("PATCH", "/settings/runtime", {
            "voice_input_device_id": test_in,
            "voice_output_device_id": test_out,
        })
        assert st == 200
        assert patched["voice_input_device_id"] == test_in
        assert patched["voice_output_device_id"] == test_out
        st, vstate = core.req("GET", "/voice/state")
        assert st == 200 and vstate["input_device_id"] == test_in and vstate["output_device_id"] == test_out
        # Reset back to system default
        core.req("PATCH", "/settings/runtime", {"voice_input_device_id": "", "voice_output_device_id": ""})
        results["8_devices"] = {"inputs": len(devs.get("inputs", [])), "outputs": len(devs.get("outputs", []))}
        results["9_desktop_launch"] = check_desktop_launch()
    finally:
        core.close()
        server.shutdown()

    print(json.dumps({"ok": True, "app_dir": str(APP_DIR), "results": results}, indent=2, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
