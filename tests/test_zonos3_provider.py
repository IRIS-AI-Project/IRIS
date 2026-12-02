from __future__ import annotations

import asyncio
import base64
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
from pathlib import Path
import threading
from types import SimpleNamespace
import wave

import pytest

from fastapi import FastAPI
from fastapi.testclient import TestClient

from apps.backend.app.api.routes.settings import router as settings_router
from apps.backend.app.core.config import Settings
from apps.backend.app.runtime.settings import RuntimeSettings, RuntimeSettingsStore
from apps.backend.app.voice.providers import AudioChunk, TTSProvider, TTSRequest, TTSResult
from apps.backend.app.voice.service import VoiceService
from apps.backend.app.voice.style import VoiceStyle
from apps.backend.app.voice.zonos3_provider import (
    DEFAULT_ZONOS3_EMBEDDING_NAME,
    DEFAULT_ZONOS3_LANGUAGE,
    DEFAULT_ZONOS3_SEED,
    ZONOS3_MODEL_NAME,
    ZONOS3_SAMPLE_RATE,
    ZONOS3_TEST_VOICE_ID,
    RoutingTTSProvider,
    Zonos3TTSProvider,
    _compute_utterance_gain,
    _trim_leading_silence_f32,
    _trim_trailing_silence_f32,
    resolve_zonos3_assets,
)


def _make_pcm16_wav(sample_rate: int = ZONOS3_SAMPLE_RATE, samples: int = 4410) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wav:
        wav.setnchannels(1)
        wav.setsampwidth(2)
        wav.setframerate(sample_rate)
        wav.writeframes(b"\x10\x00" * samples)
    return buf.getvalue()


def _create_dummy_zonos3_dir(root: Path) -> Path:
    (root / "bin").mkdir(parents=True, exist_ok=True)
    (root / "gguf").mkdir(parents=True, exist_ok=True)
    (root / "voices").mkdir(parents=True, exist_ok=True)
    (root / "bin" / "zonos3-server.exe").write_bytes(b"exe")
    (root / "gguf" / "backbone-ptq.gguf").write_bytes(b"backbone")
    (root / "gguf" / "zac-keep2.gguf").write_bytes(b"zac")
    (root / "voices" / DEFAULT_ZONOS3_EMBEDDING_NAME).write_bytes(b"NPY_EMBEDDING_BYTES")
    return root


def test_resolve_zonos3_assets_and_readiness(tmp_path: Path) -> None:
    model_dir = tmp_path / "zonos3-mini"
    assets = resolve_zonos3_assets(model_dir)
    assert assets.is_ready is False

    _create_dummy_zonos3_dir(model_dir)
    ready_assets = resolve_zonos3_assets(model_dir)
    assert ready_assets.is_ready is True
    assert ready_assets.server_executable == model_dir / "bin" / "zonos3-server.exe"
    assert ready_assets.backbone_path == model_dir / "gguf" / "backbone-ptq.gguf"
    assert ready_assets.zac_path == model_dir / "gguf" / "zac-keep2.gguf"
    assert ready_assets.speaker_embedding_path == model_dir / "voices" / DEFAULT_ZONOS3_EMBEDDING_NAME


def test_zonos3_provider_posts_expected_settings_and_returns_wav(
    tmp_path: Path, monkeypatch
) -> None:
    model_dir = _create_dummy_zonos3_dir(tmp_path / "zonos3-mini")
    wav_payload = _make_pcm16_wav()
    captured_requests: list[dict] = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args) -> None:  # noqa: A003
            return

        def do_GET(self) -> None:
            if self.path == "/v2/health":
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b'{"status":"ok"}')
                return
            self.send_response(404)
            self.end_headers()

        def do_POST(self) -> None:
            if self.path == "/v2/generate":
                length = int(self.headers.get("Content-Length", "0"))
                body = json.loads(self.rfile.read(length).decode("utf-8"))
                captured_requests.append(body)
                self.send_response(200)
                self.send_header("Content-Type", "audio/wav")
                self.send_header("X-Seed", str(body.get("seed")))
                self.end_headers()
                self.wfile.write(wav_payload)
                return
            self.send_response(404)
            self.end_headers()

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server_thread = threading.Thread(target=server.serve_forever, daemon=True)
    server_thread.start()

    spawned_commands: list[list[str]] = []
    terminated = {"called": False}

    class FakeProcess:
        def __init__(self) -> None:
            self.returncode = None

        def poll(self):
            return self.returncode

        def terminate(self) -> None:
            terminated["called"] = True
            self.returncode = 0

        def wait(self, timeout: float = 5.0) -> int:
            return 0

        def kill(self) -> None:
            self.returncode = -9

    monkeypatch.setattr(
        "apps.backend.app.voice.zonos3_provider._find_free_loopback_port",
        lambda: server.server_address[1],
    )

    def fake_popen(cmd, **_kwargs):
        spawned_commands.append(list(cmd))
        return FakeProcess()

    monkeypatch.setattr("apps.backend.app.voice.zonos3_provider.subprocess.Popen", fake_popen)

    provider = Zonos3TTSProvider(model_dir=model_dir)
    try:
        out_path = tmp_path / "out" / "sample.wav"
        result = asyncio.run(provider.synthesize("Привет, тест!", ZONOS3_TEST_VOICE_ID, out_path))
        assert result.provider == "zonos3"
        assert result.voice == ZONOS3_TEST_VOICE_ID
        assert out_path.is_file()
        with wave.open(str(out_path), "rb") as w:
            assert w.getframerate() == ZONOS3_SAMPLE_RATE
            assert w.getnchannels() == 1
            assert w.getsampwidth() == 2

        assert len(spawned_commands) == 1
        assert len(captured_requests) == 1
        req = captured_requests[0]
        assert req["text"] == "Привет, тест!"
        assert req["language"] == DEFAULT_ZONOS3_LANGUAGE
        assert req["seed"] == DEFAULT_ZONOS3_SEED
        assert req["speaker_mode"] == "embedding"
        assert req["stream"] is False
        assert req["format"] == "wav"
        assert base64.b64decode(req["speaker_embedding_base64"]) == b"NPY_EMBEDDING_BYTES"

        # Second call reuses the already-running process
        asyncio.run(provider.synthesize("Вторая фраза", ZONOS3_TEST_VOICE_ID, tmp_path / "out2.wav"))
        assert len(spawned_commands) == 1
        assert len(captured_requests) == 2

        asyncio.run(provider.close())
        assert terminated["called"] is True
    finally:
        server.shutdown()
        server.server_close()


class _FakeSubProvider(TTSProvider):
    output_format = "wav"
    sample_rate = 44_100
    file_extension = ".wav"

    def __init__(self, provider_name: str, model_name: str, speakers: list[str]) -> None:
        self._name = provider_name
        self._model_name = model_name
        self.available_speakers = speakers
        self.calls: list[str] = []
        self.closed = False

    @property
    def name(self) -> str:
        return self._name

    @property
    def metadata(self) -> dict[str, object]:
        return {"provider": self.name, "model": self._model_name, "device": "cpu"}

    def resolve_voice(self, language: str, requested_voice: str | None = None) -> str:
        if requested_voice in self.available_speakers:
            return requested_voice
        return self.available_speakers[0]

    async def close(self) -> None:
        self.closed = True

    async def stream(self, request: TTSRequest):
        self.calls.append(request.voice)
        yield AudioChunk(_make_pcm16_wav(), "wav", 0, is_final=True, metadata={"voice": request.voice})

    async def synthesize(
        self,
        text: str,
        voice: str,
        output_path: Path,
        style: VoiceStyle | str = VoiceStyle.AUTO,
    ) -> TTSResult:
        self.calls.append(voice)
        output_path.parent.mkdir(parents=True, exist_ok=True)
        output_path.write_bytes(_make_pcm16_wav())
        return TTSResult(
            audio_path=output_path,
            duration_ms=5,
            provider=self.name,
            voice=voice,
            chunks_count=1,
            audio_duration_seconds=0.1,
        )


def test_routing_provider_dispatches_and_reports_metadata(tmp_path: Path) -> None:
    tera = _FakeSubProvider("teratts", "TeraSpace/TeraTTSv2", ["ru_f1", "ru_f2"])
    zonos = _FakeSubProvider("zonos3", ZONOS3_MODEL_NAME, [ZONOS3_TEST_VOICE_ID])
    router = RoutingTTSProvider(tera, {ZONOS3_TEST_VOICE_ID: zonos})

    assert router.name == "teratts"
    assert router.available_speakers == ["ru_f1", "ru_f2", ZONOS3_TEST_VOICE_ID]
    assert router.resolve_voice("ru", "ru_f2") == "ru_f2"
    assert router.resolve_voice("ru", ZONOS3_TEST_VOICE_ID) == ZONOS3_TEST_VOICE_ID
    assert router.metadata_for_voice("ru_f1")["provider"] == "teratts"
    assert router.metadata_for_voice(ZONOS3_TEST_VOICE_ID) == {
        "provider": "zonos3",
        "model": ZONOS3_MODEL_NAME,
        "device": "cpu",
    }

    r1 = asyncio.run(router.synthesize("Привет", "ru_f1", tmp_path / "t.wav"))
    r2 = asyncio.run(router.synthesize("Привет", ZONOS3_TEST_VOICE_ID, tmp_path / "z.wav"))
    assert r1.provider == "teratts"
    assert r2.provider == "zonos3"
    assert tera.calls == ["ru_f1"]
    assert zonos.calls == [ZONOS3_TEST_VOICE_ID]

    asyncio.run(router.close())
    assert tera.closed is True
    assert zonos.closed is True


def test_voice_service_exposes_zonos3_test_voice_when_assets_ready(tmp_path: Path) -> None:
    model_dir = _create_dummy_zonos3_dir(tmp_path / "zonos3-mini")
    settings = Settings(
        _env_file=None,
        voice_tts_provider="teratts",
        voice_audio_dir=str(tmp_path / "audio"),
        voice_zonos3_model_dir=str(model_dir),
    )
    service = VoiceService(settings)
    assert ZONOS3_TEST_VOICE_ID in service.available_tts_voices()
    assert service.resolve_tts_voice("ru", ZONOS3_TEST_VOICE_ID) == ZONOS3_TEST_VOICE_ID


def test_settings_routes_update_tts_provider_metadata_for_zonos3_voice(tmp_path: Path) -> None:
    tera = _FakeSubProvider("teratts", "TeraSpace/TeraTTSv2", ["ru_f1", "ru_f2"])
    zonos = _FakeSubProvider("zonos3", ZONOS3_MODEL_NAME, [ZONOS3_TEST_VOICE_ID])
    routing = RoutingTTSProvider(tera, {ZONOS3_TEST_VOICE_ID: zonos})

    app = FastAPI()
    app.include_router(settings_router)
    app.state.settings = Settings(
        voice_tts_provider="teratts",
        voice_tts_default_voice="ru_f1",
        app_data_dir=str(tmp_path / "appdata"),
    )
    app.state.runtime_settings = RuntimeSettings(voice_tts_voice="ru_f1")
    app.state.runtime_settings_store = RuntimeSettingsStore(tmp_path / "appdata" / "settings.json")

    class StubVoiceService:
        tts_provider = routing

        @staticmethod
        def available_tts_voices() -> list[str]:
            return routing.available_speakers

    app.state.voice_service = StubVoiceService()
    app.state.voice_input_session_manager = SimpleNamespace(
        vad_status={"configured_provider": "silero", "active_provider": "silero", "ready": True, "fallback": False}
    )
    app.state.event_bus = SimpleNamespace(publish=lambda *a, **kw: None)
    app.state.stt_provider = None
    app.state.llm_client = None
    app.state.model_manager = None

    client = TestClient(app)
    res_initial = client.get("/settings/public")
    assert res_initial.status_code == 200
    body_initial = res_initial.json()
    assert body_initial["voice_tts_voice"] == "ru_f1"
    assert body_initial["voice_tts_provider"] == "teratts"
    assert body_initial["voice_tts_model"] == "TeraSpace/TeraTTSv2"
    assert ZONOS3_TEST_VOICE_ID in body_initial["available_tts_voices"]

    res_patch = client.patch("/settings/runtime", json={"voice_tts_voice": ZONOS3_TEST_VOICE_ID})
    assert res_patch.status_code == 200
    body_patched = res_patch.json()
    assert body_patched["voice_tts_voice"] == ZONOS3_TEST_VOICE_ID
    assert body_patched["voice_tts_provider"] == "zonos3"
    assert body_patched["voice_tts_model"] == ZONOS3_MODEL_NAME


def test_zonos3_stream_live_emits_progressive_wav_chunks_from_pcm_stream(
    tmp_path: Path, monkeypatch
) -> None:
    import numpy as np

    model_dir = _create_dummy_zonos3_dir(tmp_path / "zonos3-mini")
    captured_requests: list[dict] = []

    class StreamingHandler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args) -> None:  # noqa: A003
            return

        def do_GET(self) -> None:
            if self.path == "/v2/health":
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b'{"status":"ok"}')
                return
            self.send_response(404)
            self.end_headers()

        def do_POST(self) -> None:
            if self.path == "/v2/generate":
                length = int(self.headers.get("Content-Length", "0"))
                body = json.loads(self.rfile.read(length).decode("utf-8"))
                captured_requests.append(body)
                self.send_response(200)
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("X-Seed", str(body.get("seed")))
                self.end_headers()
                # Stream two ~0.5s float32 PCM bursts split across an odd byte offset
                samples = np.full(int(ZONOS3_SAMPLE_RATE * 0.5), 0.25, dtype="<f4").tobytes()
                self.wfile.write(samples[:10003])
                self.wfile.flush()
                self.wfile.write(samples[10003:])
                self.wfile.flush()
                samples2 = np.full(int(ZONOS3_SAMPLE_RATE * 0.5), -0.10, dtype="<f4").tobytes()
                self.wfile.write(samples2)
                self.wfile.flush()
                return
            self.send_response(404)
            self.end_headers()

    server = ThreadingHTTPServer(("127.0.0.1", 0), StreamingHandler)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    class FakeProcess:
        returncode = None

        def poll(self):
            return self.returncode

        def terminate(self) -> None:
            self.returncode = 0

        def wait(self, timeout: float = 5.0) -> int:
            return 0

        def kill(self) -> None:
            self.returncode = -9

    monkeypatch.setattr(
        "apps.backend.app.voice.zonos3_provider._find_free_loopback_port",
        lambda: server.server_address[1],
    )
    monkeypatch.setattr(
        "apps.backend.app.voice.zonos3_provider.subprocess.Popen",
        lambda *a, **kw: FakeProcess(),
    )

    provider = Zonos3TTSProvider(model_dir=model_dir)
    try:
        async def collect():
            return [
                chunk
                async for chunk in provider.stream_live(
                    TTSRequest(
                        text="Привет! Проверяем нативный поток.", language="ru",
                        voice=ZONOS3_TEST_VOICE_ID, pause_after_ms=0,
                    )
                )
            ]

        chunks = asyncio.run(collect())
        assert len(chunks) >= 2
        assert chunks[-1].is_final is True
        assert captured_requests[0]["stream"] is True
        assert captured_requests[0]["format"] == "pcm"
        assert captured_requests[0]["stream_decode"] == "prefix"
        assert captured_requests[0]["stream_codebooks"] == 10

        blocks = []
        for index, chunk in enumerate(chunks):
            assert chunk.sequence == index
            assert chunk.format == "wav"
            with wave.open(io.BytesIO(chunk.data), "rb") as w:
                assert w.getframerate() == ZONOS3_SAMPLE_RATE
                assert w.getnchannels() == 1
                assert w.getsampwidth() == 2
                blocks.append(w.readframes(w.getnframes()))
        pcm = np.frombuffer(b"".join(blocks), dtype="<i2")
        assert len(pcm) == int(ZONOS3_SAMPLE_RATE * 0.5) * 2
        # Changing speech levels must use the same gain across all PCM blocks.
        assert pcm[4_000] / abs(pcm[30_000]) == pytest.approx(2.5, abs=0.01)
    finally:
        asyncio.run(provider.close())
        server.shutdown()
        server.server_close()


@pytest.mark.anyio
@pytest.mark.parametrize("send_audio", [False, True])
async def test_zonos3_cancel_closes_socket_before_headers_or_during_pcm(
    tmp_path: Path, monkeypatch, send_audio: bool,
) -> None:
    import numpy as np

    request_received = threading.Event()
    disconnected = threading.Event()
    audio = np.full(ZONOS3_SAMPLE_RATE, 0.1, dtype="<f4").tobytes()

    class Handler(BaseHTTPRequestHandler):
        def do_POST(self) -> None:
            self.rfile.read(int(self.headers["Content-Length"]))
            if send_audio:
                self.send_response(200)
                self.end_headers()
                self.wfile.write(audio)
                self.wfile.flush()
            request_received.set()
            # A close-delimited response hands off the socket from HTTPConnection.
            self.connection.settimeout(3)
            try:
                if self.rfile.read(1) == b"":
                    disconnected.set()
            except ConnectionResetError:
                disconnected.set()
            except TimeoutError:
                pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    provider = Zonos3TTSProvider(model_dir=_create_dummy_zonos3_dir(tmp_path))
    monkeypatch.setattr(
        provider, "_ensure_server_sync", lambda: (server.server_port, "AA==", "speaker.npy"),
    )
    stream = provider.stream_live(TTSRequest(text="Проверка отмены.", language="ru", voice=ZONOS3_TEST_VOICE_ID))
    first = asyncio.create_task(anext(stream))
    try:
        assert await asyncio.to_thread(request_received.wait, 2)
        if send_audio:
            assert not (await asyncio.wait_for(first, 2)).is_final
        else:
            first.cancel()
            with pytest.raises(asyncio.CancelledError):
                await first
        await stream.aclose()
        assert await asyncio.to_thread(disconnected.wait, 2)
    finally:
        if not first.done():
            first.cancel()
            with pytest.raises(asyncio.CancelledError):
                await first
        await stream.aclose()
        server.shutdown()
        server.server_close()


def test_live_session_manager_uses_native_streaming_for_zonos3_and_preserves_teratts() -> None:
    from apps.backend.app.voice.live import VoiceSessionManager

    class FakeTeraProvider(TTSProvider):
        name = "teratts"
        output_format = "wav"
        sample_rate = 24_000
        available_speakers = ["ru_f1"]

        def __init__(self) -> None:
            self.stream_texts: list[str] = []

        async def stream(self, request: TTSRequest):
            self.stream_texts.append(request.text)
            yield AudioChunk(_make_pcm16_wav(sample_rate=24_000, samples=7200), "wav", 0, is_final=True)

    class FakeZonosProvider(TTSProvider):
        name = "zonos3"
        output_format = "wav"
        sample_rate = ZONOS3_SAMPLE_RATE
        available_speakers = [ZONOS3_TEST_VOICE_ID]

        def __init__(self) -> None:
            self.stream_live_requests: list[TTSRequest] = []

        def supports_native_streaming(self, voice: str | None = None) -> bool:
            return True

        def sample_rate_for_voice(self, voice: str | None = None) -> int:
            return ZONOS3_SAMPLE_RATE

        def live_streaming_profile(self, voice: str | None = None) -> dict[str, object]:
            return {
                "provider": "zonos3",
                "native_streaming": True,
                "sample_rate": ZONOS3_SAMPLE_RATE,
                "first_segment_chars": 180,
                "next_segment_chars": 240,
                "max_segment_chars": 320,
                "max_segment_words": 52,
                "cohesive_min_chars": 110,
                "idle_flush_ms": 2500,
                "tts_concurrency": 1,
                "preserve_uniform_tempo": True,
                "enforce_chunk_min_duration": False,
            }

        async def stream(self, request: TTSRequest):
            raise AssertionError("Native streaming ZONOS3 should call stream_live in live mode")
            yield  # pragma: no cover

        async def stream_live(self, request: TTSRequest):
            self.stream_live_requests.append(request)
            yield AudioChunk(_make_pcm16_wav(samples=9700), "wav", 0, is_final=False)
            await asyncio.sleep(0)
            yield AudioChunk(_make_pcm16_wav(samples=11000), "wav", 1, is_final=True)

    class FakeWebSocket:
        def __init__(self) -> None:
            self.events: list[dict] = []
            self.audio: list[bytes] = []

        async def send_json(self, payload: dict) -> None:
            self.events.append(payload)

        async def send_bytes(self, data: bytes) -> None:
            self.audio.append(data)

        async def close(self, code: int = 1000) -> None:
            return None

    tera = FakeTeraProvider()
    zonos = FakeZonosProvider()
    routing = RoutingTTSProvider(tera, {ZONOS3_TEST_VOICE_ID: zonos})

    assert routing.supports_native_streaming("ru_f1") is False
    assert routing.supports_native_streaming(ZONOS3_TEST_VOICE_ID) is True
    assert routing.sample_rate_for_voice("ru_f1") == 24_000
    assert routing.sample_rate_for_voice(ZONOS3_TEST_VOICE_ID) == ZONOS3_SAMPLE_RATE

    async def exercise() -> None:
        manager = VoiceSessionManager(routing)
        ws = FakeWebSocket()
        await manager.register("sess-1", ws)

        reply = "Да, мы настоящие профессионалы. А другие пусть завидуют! Это цельная фраза."
        manager.enqueue_reply(
            session_id="sess-1",
            reply=reply,
            language="ru",
            voice=ZONOS3_TEST_VOICE_ID,
            only_if_idle=True,
        )
        task = manager._active["sess-1"].task
        assert task is not None
        await task

        zonos_segments = [ev for ev in ws.events if ev.get("type") == "tts.segment.started"]
        assert len(zonos.stream_live_requests) == 1
        assert zonos.stream_live_requests[0].text == reply
        assert zonos.stream_live_requests[0].tempo == 1.0
        assert len(zonos_segments) == 2
        assert all(ev["provider"] == "zonos3" for ev in zonos_segments)
        assert all(ev["stream_mode"] == "native" for ev in zonos_segments)
        assert all(ev["sample_rate"] == ZONOS3_SAMPLE_RATE for ev in zonos_segments)

        # Inline <voice/> directive on short clause must not force a ZONOS3 restart
        ws.events.clear()
        ws.audio.clear()
        zonos.stream_live_requests.clear()
        directive_reply = 'Короткая первая фраза. <voice emotion="happy"/> Вторая короткая фраза.'
        manager.enqueue_reply(
            session_id="sess-1",
            reply=directive_reply,
            language="ru",
            voice=ZONOS3_TEST_VOICE_ID,
            only_if_idle=True,
        )
        task_dir = manager._active["sess-1"].task
        assert task_dir is not None
        await task_dir
        assert len(zonos.stream_live_requests) == 1
        assert zonos.stream_live_requests[0].text == "Короткая первая фраза. Вторая короткая фраза."

        # Now verify TeraTTSv2 keeps its exact chunking + single-part buffered behavior
        ws.events.clear()
        ws.audio.clear()
        manager.enqueue_reply(
            session_id="sess-1",
            reply=reply,
            language="ru",
            voice="ru_f1",
            only_if_idle=True,
        )
        task2 = manager._active["sess-1"].task
        assert task2 is not None
        await task2

        tera_segments = [ev for ev in ws.events if ev.get("type") == "tts.segment.started"]
        assert len(tera.stream_texts) >= 2
        assert all(ev["provider"] == "teratts" for ev in tera_segments)
        assert all("stream_mode" not in ev for ev in tera_segments)
        assert all(ev["sample_rate"] == 24_000 for ev in tera_segments)

    asyncio.run(exercise())


def test_zonos3_sends_timbre_and_loudness_conditioning_and_preserves_single_live_job(
    tmp_path: Path,
    monkeypatch,
) -> None:
    import numpy as np
    from apps.backend.app.voice.live import VoiceSessionManager

    model_dir = _create_dummy_zonos3_dir(tmp_path / "zonos3-mini")
    captured_requests: list[dict[str, object]] = []

    class _FakeWebSocket:
        def __init__(self) -> None:
            self.events: list[dict] = []
            self.audio: list[bytes] = []

        async def send_json(self, payload: dict) -> None:
            self.events.append(payload)

        async def send_bytes(self, data: bytes) -> None:
            self.audio.append(data)

        async def close(self, code: int = 1000) -> None:
            return None

    class FakeHttpResponse:
        status = 200
        headers = {"X-Seed": str(DEFAULT_ZONOS3_SEED), "X-Decoder": "prefix"}

        def __init__(self, body: bytes) -> None:
            self._stream = io.BytesIO(body)

        def getheader(self, name: str, default=None):
            return self.headers.get(name, default)

        def read(self) -> bytes:
            return self._stream.read()

        def read1(self, n: int = -1) -> bytes:
            return self._stream.read(n)

        def __enter__(self):
            return self

        def __exit__(self, exc_type, exc, tb) -> None:
            return None

        def close(self) -> None:
            self._stream.close()

    class FakeHttpConnection:
        debuglevel = 0

        def __init__(self, host: str, port: int, timeout: float = 120.0) -> None:
            self._payload = b""

        def request(self, method: str, path: str, body: bytes = b"", headers=None) -> None:
            captured_requests.append(json.loads(body.decode("utf-8")))

        def getresponse(self) -> FakeHttpResponse:
            # Build 2.4s realistic speech-like audio with a quiet inter-word valley around 0.55s
            sr = ZONOS3_SAMPLE_RATE
            t1 = np.linspace(0.0, 0.50, int(sr * 0.50), endpoint=False, dtype=np.float32)
            word1 = 0.20 * np.sin(2.0 * np.pi * 220.0 * t1)
            pause = np.zeros(int(sr * 0.14), dtype=np.float32)
            t2 = np.linspace(0.0, 1.80, int(sr * 1.80), endpoint=False, dtype=np.float32)
            word2 = 0.22 * np.sin(2.0 * np.pi * 260.0 * t2)
            tail_sil = np.zeros(int(sr * 0.35), dtype=np.float32)
            pcm = np.concatenate([word1, pause, word2, tail_sil]).astype("<f4")
            return FakeHttpResponse(pcm.tobytes())

        def close(self) -> None:
            pass

    monkeypatch.setattr(
        "apps.backend.app.voice.zonos3_provider.http.client.HTTPConnection",
        FakeHttpConnection,
    )
    provider = Zonos3TTSProvider(model_dir=model_dir)
    provider._port = 59124
    provider._process = type("FakeProc", (), {"poll": lambda self: None})()

    async def exercise() -> None:
        chunks = [
            chunk
            async for chunk in provider.stream_live(
                TTSRequest(text="Проверяем плавный поток.", language="ru", voice=ZONOS3_TEST_VOICE_ID)
            )
        ]
        assert len(chunks) >= 2
        assert len(captured_requests) == 1
        req = captured_requests[0]
        assert req["condition_values"] == {"loudness": -19.0, "fmax": 17000.0}
        assert req["speaker_cfg_scale"] == 1.4
        assert req["temperature"] == 0.75
        assert req["top_p"] == 0.69
        assert req["silence_prefill_frames"] == 2
        # Cut landed at the quiet inter-word valley without leaving tiny sliver tails
        durs = [chunk.metadata["audio_duration_seconds"] for chunk in chunks]
        assert durs[0] >= 0.45
        assert all(d >= 0.30 for d in durs)
        # The requested pause includes quiet audio already present at the end.
        assert sum(durs) < 2.65

        # Live VoiceSessionManager with > 22 words must keep a cohesive 170-char multi-sentence
        # reply in ONE native streaming TTS job instead of legacy 14/18-word re-splitting.
        recorded_texts: list[str] = []

        class RecordingZonosProvider(Zonos3TTSProvider):
            async def stream_live(self, request: TTSRequest):
                recorded_texts.append(request.text)
                wav_buf = io.BytesIO()
                with wave.open(wav_buf, "wb") as w:
                    w.setnchannels(1)
                    w.setsampwidth(2)
                    w.setframerate(ZONOS3_SAMPLE_RATE)
                    w.writeframes(b"\x01\x00" * int(ZONOS3_SAMPLE_RATE * 0.6))
                yield AudioChunk(
                    wav_buf.getvalue(),
                    "wav",
                    0,
                    is_final=True,
                    metadata={"provider": "zonos3", "stream_mode": "native", "sample_rate": ZONOS3_SAMPLE_RATE},
                )

        manager = VoiceSessionManager(RecordingZonosProvider(model_dir=model_dir), safe_segment_words=14)
        ws = _FakeWebSocket()
        await manager.register("sess-cohesive", ws)
        long_reply = (
            "Когда мы говорим довольно длинную живую реплику из нескольких связанных частей, "
            "она обязательно должна идти единым ровным потоком без пролагов резких склеек и перепадов тембра голоса."
        )
        assert len(long_reply.split()) > 24
        manager.enqueue_reply(
            session_id="sess-cohesive",
            reply=long_reply,
            language="ru",
            voice=ZONOS3_TEST_VOICE_ID,
            only_if_idle=True,
        )
        task = manager._active["sess-cohesive"].task
        assert task is not None
        await task
        assert recorded_texts == [long_reply]

    asyncio.run(exercise())


def test_zonos3_leading_silence_trim_preserves_preroll_and_trims_prefill_zeros() -> None:
    import numpy as np

    sr = ZONOS3_SAMPLE_RATE
    t = np.linspace(0.0, 0.30, int(sr * 0.30), endpoint=False, dtype=np.float32)
    tone = 0.20 * np.sin(2.0 * np.pi * 220.0 * t)

    trimmed_active, found = _trim_leading_silence_f32(tone, sr, keep_lead_ms=55)
    assert found is True
    assert len(trimmed_active) == len(tone)

    prefill_zeros = np.zeros(int(sr * 0.22), dtype=np.float32)
    trimmed_prefill, found_prefill = _trim_leading_silence_f32(
        np.concatenate([prefill_zeros, tone]),
        sr,
        keep_lead_ms=55,
    )
    assert found_prefill is True
    expected_lead = int(round(sr * 0.055))
    assert len(trimmed_prefill) == expected_lead + len(tone)
    assert float(np.max(np.abs(trimmed_prefill[:expected_lead]))) < 0.004

    only_zeros = np.zeros(int(sr * 0.30), dtype=np.float32)
    trimmed_zeros, found_zeros = _trim_leading_silence_f32(only_zeros, sr, keep_lead_ms=55)
    assert found_zeros is False
    assert len(trimmed_zeros) == expected_lead


@pytest.mark.parametrize("existing_tail_ms", [0, 50, 120, 380])
def test_zonos3_trailing_pause_counts_existing_silence(existing_tail_ms: int) -> None:
    import numpy as np

    rate = 44_100
    speech = np.full(rate, 0.12, dtype=np.float32)
    source = np.pad(speech, (0, rate * existing_tail_ms // 1000))
    result = _trim_trailing_silence_f32(source, rate, max_tail_ms=120, min_tail_ms=120)

    np.testing.assert_array_equal(result[:rate], speech)
    assert len(result) == rate + rate * 120 // 1000
    assert np.count_nonzero(result[rate:]) == 0


@pytest.mark.parametrize(("text", "frames"), [
    ("Да.", 24),
    ("Серьёзно?", 28),
    ("Всё в поря́дке.", 36),
    ("Да. А что?", None),
    ("Это уже довольно длинная фраза.", None),
    ("Iris.", None),
])
def test_zonos3_limits_frames_only_for_short_russian_phrases(tmp_path, text, frames) -> None:
    provider = Zonos3TTSProvider(model_dir=tmp_path)
    payload = provider._build_generate_payload(
        text=text, emb_b64="AA==", emb_name="speaker.npy", stream=True, fmt="pcm",
    )
    assert payload.get("max_tokens") == frames


def test_zonos3_early_utterance_gain_damps_soft_onset_overshoot() -> None:
    import numpy as np

    sr = ZONOS3_SAMPLE_RATE
    # A soft 80ms onset should not push the gain to the ceiling.
    soft = np.full(int(sr * 0.08), 0.045, dtype=np.float32)
    early_gain = _compute_utterance_gain(soft, sr)
    assert 1.0 <= early_gain <= 1.15

    # Target-level speech stays near unity.
    steady = np.full(int(sr * 0.25), 0.095, dtype=np.float32)
    settled_gain = _compute_utterance_gain(steady, sr)
    assert 0.96 <= settled_gain <= 1.04


def test_zonos3_stream_live_trims_lead_silence_and_flushes_under_low_runway(
    tmp_path: Path,
    monkeypatch,
) -> None:
    import numpy as np

    model_dir = _create_dummy_zonos3_dir(tmp_path / "zonos3-mini")
    sr = ZONOS3_SAMPLE_RATE
    prefill = np.zeros(int(sr * 0.20), dtype=np.float32)
    t1 = np.linspace(0.0, 0.56, int(sr * 0.56), endpoint=False, dtype=np.float32)
    word1 = 0.20 * np.sin(2.0 * np.pi * 220.0 * t1)
    burst0 = np.concatenate([prefill, word1]).astype("<f4").tobytes()

    t2 = np.linspace(0.0, 0.72, int(sr * 0.72), endpoint=False, dtype=np.float32)
    word2 = 0.22 * np.sin(2.0 * np.pi * 250.0 * t2)
    burst1 = word2.astype("<f4").tobytes()

    bursts = [burst0, burst1]
    fake_clock = {"t": 10.0}

    def fake_perf_counter() -> float:
        return fake_clock["t"]

    class BurstResponse:
        status = 200
        reason = "OK"

        def __init__(self) -> None:
            self._idx = 0
            self._pos = 0

        def getheader(self, name: str, default=None):
            return default

        def close(self) -> None:
            pass

        def read1(self, size: int = 65536) -> bytes:
            if self._idx >= len(bursts):
                return b""
            if self._pos == 0 and self._idx == 1:
                # Simulate burst 1 arriving 0.36s after c0 was emitted -> low runway triggers prompt flush
                fake_clock["t"] += 0.36
            cur = bursts[self._idx]
            slice_bytes = cur[self._pos:self._pos + size]
            self._pos += len(slice_bytes)
            if self._pos >= len(cur):
                self._idx += 1
                self._pos = 0
            return slice_bytes

    class BurstHttpConnection:
        debuglevel = 0

        def __init__(self, host: str, port: int, timeout: float = 120.0) -> None:
            pass

        def request(self, method: str, path: str, body: bytes = b"", headers=None) -> None:
            pass

        def getresponse(self) -> BurstResponse:
            return BurstResponse()

        def close(self) -> None:
            pass

    monkeypatch.setattr("apps.backend.app.voice.zonos3_provider.time.perf_counter", fake_perf_counter)
    monkeypatch.setattr(
        "apps.backend.app.voice.zonos3_provider.http.client.HTTPConnection",
        BurstHttpConnection,
    )

    provider = Zonos3TTSProvider(model_dir=model_dir)
    provider._port = 59125
    provider._process = type("FakeProc", (), {"poll": lambda self: None})()

    async def exercise() -> None:
        chunks = [
            chunk
            async for chunk in provider.stream_live(
                TTSRequest(
                    text="Тестируем старт.", language="ru",
                    voice=ZONOS3_TEST_VOICE_ID, pause_after_ms=0,
                )
            )
        ]
        assert len(chunks) >= 2
        # Verify c0 trimmed the 200ms prefill down to ~55ms safe preroll
        with wave.open(io.BytesIO(chunks[0].data), "rb") as w0:
            f0 = np.frombuffer(w0.readframes(w0.getnframes()), dtype="<i2").astype(np.float32) / 32768.0
        step = int(round(sr * 0.010))
        lead_ms = next(
            (i * 10.0 for i in range(len(f0) // step) if float(np.max(np.abs(f0[i * step:(i + 1) * step]))) >= 0.004),
            999.0,
        )
        assert 40.0 <= lead_ms <= 70.0
        # Total speech duration keeps ~55ms preroll + 560ms + 720ms (does not keep 200ms dead zeros)
        total_dur = sum(chunk.metadata["audio_duration_seconds"] for chunk in chunks)
        assert 1.25 <= total_dur <= 1.40

    asyncio.run(exercise())


def test_routing_provider_preload_for_voice_targets_selected_route(tmp_path: Path) -> None:
    tera = _FakeSubProvider("teratts", "TeraSpace/TeraTTSv2", ["ru_f1"])
    zonos = _FakeSubProvider("zonos3", ZONOS3_MODEL_NAME, [ZONOS3_TEST_VOICE_ID])
    tera.preload_calls = 0
    zonos.preload_calls = 0

    async def tera_preload() -> None:
        tera.preload_calls += 1

    async def zonos_preload() -> None:
        zonos.preload_calls += 1

    tera.preload = tera_preload
    zonos.preload = zonos_preload
    router = RoutingTTSProvider(tera, {ZONOS3_TEST_VOICE_ID: zonos})

    async def exercise() -> None:
        await router.preload()
        assert tera.preload_calls == 1
        assert zonos.preload_calls == 0

        await router.preload_for_voice(ZONOS3_TEST_VOICE_ID)
        assert tera.preload_calls == 1
        assert zonos.preload_calls == 1

        service = VoiceService(Settings(voice_tts_provider="mock", voice_audio_dir=str(tmp_path / "audio")))
        service._tts_provider = router
        await service.preload_tts_voice(ZONOS3_TEST_VOICE_ID)
        assert zonos.preload_calls == 2

    asyncio.run(exercise())


def test_settings_patch_triggers_background_preload_on_zonos3_switch(tmp_path: Path) -> None:
    from types import SimpleNamespace
    from fastapi import FastAPI
    from apps.backend.app.voice.preparation import VoicePreparation

    tera = _FakeSubProvider("teratts", "TeraSpace/TeraTTSv2", ["ru_f1"])
    zonos = _FakeSubProvider("zonos3", ZONOS3_MODEL_NAME, [ZONOS3_TEST_VOICE_ID])
    routing = RoutingTTSProvider(tera, {ZONOS3_TEST_VOICE_ID: zonos})
    preloaded_voices: list[str | None] = []

    app = FastAPI()
    app.include_router(settings_router)
    app.state.settings = Settings(
        voice_tts_provider="teratts",
        voice_tts_default_voice="ru_f1",
        voice_preload_tts_model=True,
        voice_tts_enabled=True,
        app_data_dir=str(tmp_path / "appdata"),
    )
    app.state.runtime_settings = RuntimeSettings(voice_tts_voice="ru_f1", voice_preparation_mode="startup")
    app.state.runtime_settings_store = RuntimeSettingsStore(tmp_path / "appdata" / "settings.json")

    class PreloadStubVoiceService:
        tts_provider = routing

        @staticmethod
        def available_tts_voices() -> list[str]:
            return routing.available_speakers

        @staticmethod
        async def preload_tts_voice(voice: str | None = None) -> None:
            preloaded_voices.append(voice)

    app.state.voice_service = PreloadStubVoiceService()
    app.state.voice_input_session_manager = SimpleNamespace(
        vad_status={"configured_provider": "silero", "active_provider": "silero", "ready": True, "fallback": False}
    )
    app.state.event_bus = SimpleNamespace(publish=lambda *a, **kw: None)
    app.state.stt_provider = None
    app.state.llm_client = None
    app.state.model_manager = None

    async def warm_voice() -> bool:
        await app.state.voice_service.preload_tts_voice(app.state.runtime_settings.voice_tts_voice)
        return True

    preparation = VoicePreparation(
        {"tts": warm_voice},
        lambda: app.state.runtime_settings.voice_preparation_mode,
        fast_startup=True,
        disabled=False,
    )
    app.state.sync_voice_preparation = lambda: preparation.preferences_changed(voice_changed=True)
    with TestClient(app) as client:
        res = client.patch("/settings/runtime", json={"voice_tts_voice": ZONOS3_TEST_VOICE_ID})
        assert res.status_code == 200
        # Give the AnyIO portal loop one turn to run the background preload task
        client.get("/settings/public")
        assert preparation.task is not None
        assert ZONOS3_TEST_VOICE_ID in preloaded_voices



def test_zonos3_provider_disables_server_text_normalization_and_expands_russian_text(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import asyncio
    import re
    import numpy as np
    from apps.backend.app.voice.providers import waveform_to_wav_bytes

    exe_path = tmp_path / "zonos3-server.exe"
    backbone_path = tmp_path / "backbone.gguf"
    zac_path = tmp_path / "zac.gguf"
    emb_path = tmp_path / "voice.json"
    for path in (exe_path, backbone_path, zac_path):
        path.write_bytes(b"stub")
    emb_path.write_text('{"embedding": [0.0]}', encoding="utf-8")

    provider = Zonos3TTSProvider(
        model_dir=tmp_path,
        server_executable=exe_path,
        backbone_path=backbone_path,
        zac_path=zac_path,
        speaker_embedding_path=emb_path,
    )

    captured_payloads: list[dict[str, object]] = []
    wav_bytes = waveform_to_wav_bytes(np.zeros(22050, dtype=np.float32), 44100)

    monkeypatch.setattr(provider, "_ensure_server_sync", lambda: (49123, "ZW1i", "voice"))
    monkeypatch.setattr(
        provider,
        "_request_wav_sync",
        lambda _port, payload: (captured_payloads.append(payload) or wav_bytes, {}),
    )

    asyncio.run(
        provider.synthesize(
            "<ru>Сегодня 6 ноября, баланс $50 и сумма 2 + 2 = 4.</ru>",
            ZONOS3_TEST_VOICE_ID,
            tmp_path / "out.wav",
        )
    )

    assert len(captured_payloads) == 1
    payload = captured_payloads[0]
    assert payload["text_normalization"] is False
    spoken_text = str(payload["text"])
    assert "<ru>" not in spoken_text and "</ru>" not in spoken_text
    assert not re.search(r"[0-9$+]", spoken_text), f"Unexpanded digit or symbol in: {spoken_text!r}"
    assert "шестое ноября" in spoken_text.lower()


def test_routing_provider_forwards_pronunciations_to_zonos3_and_preserves_teratts(
    tmp_path: Path,
) -> None:
    from apps.backend.app.voice.teratts_normalizer import normalize_for_teratts
    from apps.backend.app.voice.teratts_provider import TeraTTSProvider

    exe_path = tmp_path / "zonos3-server.exe"
    backbone_path = tmp_path / "backbone.gguf"
    zac_path = tmp_path / "zac.gguf"
    emb_path = tmp_path / "voice.json"
    for path in (exe_path, backbone_path, zac_path):
        path.write_bytes(b"stub")
    emb_path.write_text('{"embedding": [0.0]}', encoding="utf-8")

    teratts = TeraTTSProvider(warmup=False)
    zonos = Zonos3TTSProvider(
        model_dir=tmp_path,
        server_executable=exe_path,
        backbone_path=backbone_path,
        zac_path=zac_path,
        speaker_embedding_path=emb_path,
    )
    routing = RoutingTTSProvider(teratts, {ZONOS3_TEST_VOICE_ID: zonos})

    overrides = {"замок": "за́мок", "API": "э́й пи а́й"}
    routing.set_pronunciations(overrides)

    assert teratts._pronunciations == overrides
    assert zonos._pronunciations == overrides

    tera_text = normalize_for_teratts("Замок открыл API", teratts._pronunciations)
    assert tera_text.startswith("<ru>") and "+" in tera_text

    zonos_text = zonos._prepare_text("Замок открыл API на 6 ноября.")
    assert "<ru>" not in zonos_text
    assert "+" not in zonos_text
    assert "за́мок" in zonos_text.lower()
    assert "э́й пи а́й" in zonos_text.lower()
    assert "шестое ноября" in zonos_text.lower()


def test_live_session_manager_emits_part_grouping_for_zonos3_and_preserves_teratts() -> None:
    import asyncio
    import json
    import numpy as np
    from apps.backend.app.voice.live import VoiceSessionManager
    from apps.backend.app.voice.providers import AudioChunk, TTSProvider, TTSRequest, TTSResult, waveform_to_wav_bytes

    wav_chunk = waveform_to_wav_bytes(np.zeros(22050, dtype=np.float32), 44100)

    class _FakeTeraProvider(TTSProvider):
        name = "teratts_v2"
        sample_rate = 16000

        def supports_native_streaming(self, voice: str | None = None) -> bool:
            return False

        def synthesize(self, text: str, voice: str, output_path: Path, style: object = "auto") -> TTSResult:
            raise NotImplementedError

        async def stream(self, request: TTSRequest):
            async for chunk in self.stream_live(request):
                yield chunk

        async def stream_live(self, request: TTSRequest):
            yield AudioChunk(
                data=wav_chunk,
                format="wav",
                sequence=0,
                is_final=True,
                metadata={"text": request.text, "duration_seconds": 0.2},
            )

    class _FakeZonosProvider(TTSProvider):
        name = "zonos3_mini"
        sample_rate = 44100

        def supports_native_streaming(self, voice: str | None = None) -> bool:
            return True

        def live_streaming_profile(self, voice: str | None = None) -> dict[str, object]:
            return {
                "provider": self.name,
                "native_streaming": True,
                "sample_rate": 44100,
                "cohesive_min_chars": 220,
                "first_segment_chars": 320,
                "next_segment_chars": 380,
                "max_segment_chars": 520,
                "max_segment_words": 85,
                "idle_flush_ms": 2500,
                "tts_concurrency": 1,
                "preserve_uniform_tempo": True,
                "enforce_chunk_min_duration": False,
            }

        def synthesize(self, text: str, voice: str, output_path: Path, style: object = "auto") -> TTSResult:
            raise NotImplementedError

        async def stream(self, request: TTSRequest):
            async for chunk in self.stream_live(request):
                yield chunk

        async def stream_live(self, request: TTSRequest):
            yield AudioChunk(
                data=wav_chunk,
                format="wav",
                sequence=0,
                is_final=False,
                metadata={"text": request.text, "duration_seconds": 0.48},
            )
            yield AudioChunk(
                data=wav_chunk,
                format="wav",
                sequence=1,
                is_final=True,
                metadata={"text": request.text, "duration_seconds": 0.72},
            )

    class _DummyWebSocket:
        def __init__(self) -> None:
            self.events: list[dict[str, object]] = []
            self.finished_event = asyncio.Event()

        async def send_json(self, payload: dict[str, object]) -> None:
            self.events.append(payload)
            if payload.get("type") in {"voice.utterance.finished", "voice.error"}:
                self.finished_event.set()

        async def send_bytes(self, data: bytes) -> None:
            return None

    async def run() -> tuple[list[dict[str, object]], list[dict[str, object]]]:
        routing = RoutingTTSProvider(_FakeTeraProvider(), {ZONOS3_TEST_VOICE_ID: _FakeZonosProvider()})
        manager = VoiceSessionManager(tts_provider=routing)

        ws_zonos = _DummyWebSocket()
        await manager.register("s-zonos", ws_zonos)
        manager.enqueue_reply(
            session_id="s-zonos",
            reply="Первое длинное предложение ответа с проверкой прогрессивного стриминга.",
            language="ru",
            voice=ZONOS3_TEST_VOICE_ID,
        )
        await asyncio.wait_for(ws_zonos.finished_event.wait(), timeout=5.0)

        ws_tera = _DummyWebSocket()
        await manager.register("s-tera", ws_tera)
        manager.enqueue_reply(
            session_id="s-tera",
            reply="Первое предложение ответа.",
            language="ru",
            voice="ru_f1",
        )
        await asyncio.wait_for(ws_tera.finished_event.wait(), timeout=5.0)
        return ws_zonos.events, ws_tera.events

    zonos_events, tera_events = asyncio.run(run())

    zonos_started = [e for e in zonos_events if e.get("type") == "tts.segment.started"]
    zonos_finished = [e for e in zonos_events if e.get("type") == "tts.segment.finished"]
    assert len(zonos_started) == 2
    assert zonos_started[0]["part_id"] == zonos_started[1]["part_id"]
    assert zonos_started[0]["part_chunk_index"] == 0
    assert zonos_started[0]["part_final"] is False
    assert zonos_started[1]["part_chunk_index"] == 1
    assert zonos_started[1]["part_final"] is True
    assert zonos_started[0]["spoken_text_length"] == len(str(zonos_started[0]["text"]))
    assert [e.get("part_final") for e in zonos_finished] == [False, True]
    assert zonos_finished[0]["part_id"] == zonos_started[0]["part_id"]

    tera_started = [e for e in tera_events if e.get("type") == "tts.segment.started"]
    tera_finished = [e for e in tera_events if e.get("type") == "tts.segment.finished"]
    assert len(tera_started) >= 1
    for event in (*tera_started, *tera_finished):
        assert "part_id" not in event
        assert "part_chunk_index" not in event
        assert "part_final" not in event
        assert "spoken_text_length" not in event
