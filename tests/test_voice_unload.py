from __future__ import annotations

import asyncio
import sys
import threading
from pathlib import Path
from types import SimpleNamespace

import pytest

from apps.backend.app.conversation.turn import SmartTurnDetector
from apps.backend.app.voice.gigaam_onnx import GigaAMOnnxSTTProvider
from apps.backend.app.voice.providers import (
    FallbackSTTProvider,
    FasterWhisperSTTProvider,
    GigaAMSTTProvider,
    Qwen3ASRProvider,
    STTProvider,
    STTResult,
)
from apps.backend.app.voice.teratts_provider import TeraTTSProvider
from apps.backend.app.voice.runtime import NativeVoiceWork


def test_faster_whisper_unload_releases_and_lazily_reloads_model(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    load_count = 0

    class FakeWhisperModel:
        def __init__(self, _model_name: str, *, device: str, compute_type: str) -> None:
            nonlocal load_count
            load_count += 1
            self.device = device
            self.compute_type = compute_type

        def transcribe(self, *_args, **_kwargs):
            return [SimpleNamespace(text="готово")], SimpleNamespace(language="ru")

    monkeypatch.setitem(
        sys.modules,
        "faster_whisper",
        SimpleNamespace(WhisperModel=FakeWhisperModel),
    )
    audio_path = tmp_path / "input.wav"
    audio_path.write_bytes(b"fake")
    provider = FasterWhisperSTTProvider("small", "cpu", "int8")

    async def verify() -> None:
        await provider.preload()
        assert provider._model is not None
        await provider.unload()
        assert provider._model is None
        result = await provider.transcribe(audio_path, "ru")
        assert result.text == "готово"

    asyncio.run(verify())
    assert load_count == 2


def test_qwen_unload_waits_for_native_inference_and_then_releases_model(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    inference_started = threading.Event()
    finish_inference = threading.Event()
    load_count = 0

    class FakeModel:
        def transcribe(self, **_kwargs):
            inference_started.set()
            assert finish_inference.wait(timeout=5)
            return [SimpleNamespace(language="Russian", text="готово")]

    class FakeQwen:
        @staticmethod
        def from_pretrained(_model_name: str, **_kwargs):
            nonlocal load_count
            load_count += 1
            return FakeModel()

    fake_torch = SimpleNamespace(
        cuda=SimpleNamespace(is_available=lambda: False),
        float32=object(),
        bfloat16=object(),
    )
    monkeypatch.setitem(sys.modules, "torch", fake_torch)
    monkeypatch.setitem(sys.modules, "qwen_asr", SimpleNamespace(Qwen3ASRModel=FakeQwen))
    audio_path = tmp_path / "input.wav"
    audio_path.write_bytes(b"fake")
    provider = Qwen3ASRProvider("Qwen/Qwen3-ASR-0.6B", "cpu")

    async def verify() -> None:
        inference = asyncio.create_task(provider.transcribe(audio_path, "ru"))
        assert await asyncio.to_thread(inference_started.wait, 2)
        unload = asyncio.create_task(provider.unload())
        await asyncio.sleep(0.03)
        assert not unload.done()
        finish_inference.set()
        result = await inference
        await unload
        assert result.text == "готово"
        assert provider._model is None
        await provider.preload()

    asyncio.run(verify())
    assert load_count == 2


def test_fallback_stt_unload_visits_each_provider_once() -> None:
    class CountingSTT(STTProvider):
        def __init__(self) -> None:
            self.unload_count = 0

        async def transcribe(self, _audio_path: Path, language: str) -> STTResult:
            return STTResult("", language, 0, "fake")

        async def unload(self) -> None:
            self.unload_count += 1

    primary = CountingSTT()
    fallback = FallbackSTTProvider(primary, primary)

    asyncio.run(fallback.unload())

    assert primary.unload_count == 1


def test_teratts_unload_is_reusable_and_close_is_terminal() -> None:
    loads = 0

    def load_model(**_kwargs):
        nonlocal loads
        loads += 1
        return SimpleNamespace()

    provider = TeraTTSProvider(model_loader=load_model, warmup=False)

    async def verify() -> None:
        await provider.preload()
        await provider.unload()
        assert provider._model is None
        await provider.preload()
        assert provider._model is not None
        await provider.close()
        assert provider._model is None
        with pytest.raises(RuntimeError, match="closed"):
            await provider.preload()

    asyncio.run(verify())
    assert loads == 2


def test_gigaam_unload_releases_model_and_warmup_state(monkeypatch: pytest.MonkeyPatch) -> None:
    loads = 0

    def load_model(_model_name: str, **_kwargs):
        nonlocal loads
        loads += 1
        return SimpleNamespace(transcribe=lambda _path: SimpleNamespace(text="готово"))

    monkeypatch.setitem(sys.modules, "gigaam", SimpleNamespace(load_model=load_model))
    provider = GigaAMSTTProvider("v3_rnnt", "cpu")

    async def verify() -> None:
        await provider.preload()
        assert provider._warmed_up
        await provider.unload()
        assert provider._model is None
        assert not provider._warmed_up
        await provider.preload()

    asyncio.run(verify())
    assert loads == 2


def test_gigaam_onnx_unload_releases_session() -> None:
    provider = GigaAMOnnxSTTProvider.__new__(GigaAMOnnxSTTProvider)
    provider._lock = threading.Lock()
    provider._native_work = NativeVoiceWork()
    provider._model = object()
    provider._selected_device = "cpu"
    provider._warmed_up = True
    provider._warmup_duration_ms = 25
    provider._dll_directories = []

    asyncio.run(provider.unload())

    assert provider._model is None
    assert provider._selected_device is None
    assert provider._warmed_up is False
    assert provider._warmup_duration_ms is None


def test_smart_turn_unload_waits_for_native_inference() -> None:
    import numpy as np

    detector = SmartTurnDetector.__new__(SmartTurnDetector)
    detector._model_path = None
    detector._timeout = 5
    detector._inference_lock = threading.Lock()
    detector.error = None
    inference_started = threading.Event()
    finish_inference = threading.Event()

    class FakeSession:
        def run(self, *_args, **_kwargs):
            inference_started.set()
            assert finish_inference.wait(timeout=5)
            return [np.array([0.8], dtype=np.float32)]

    detector._session = FakeSession()
    detector._feature_extractor = lambda audio: audio[:80]

    async def verify() -> None:
        analysis = asyncio.create_task(detector.analyze(b"\x00\x00", 16000))
        assert await asyncio.to_thread(inference_started.wait, 2)
        unload = asyncio.create_task(detector.unload())
        await asyncio.sleep(0.03)
        assert not unload.done()
        finish_inference.set()
        result = await analysis
        await unload
        assert result.provider == "smart-turn-v3.2"
        assert detector.ready is False
        assert "unloaded" in detector.error

    asyncio.run(verify())


def test_manual_voice_cycle_keeps_operations_exclusive_and_waits_for_readiness(monkeypatch, tmp_path):
    import time
    from fastapi.testclient import TestClient
    from apps.backend import main as backend_main
    from apps.backend.app.core.config import Settings
    from apps.backend.app.model_manager import service as models

    settings = Settings(
        deepseek_api_key="test-key",
        app_data_dir=str(tmp_path / "profile"),
        sqlite_path=str(tmp_path / "voice.sqlite3"),
        log_to_file=False,
        voice_stt_provider="mock",
        voice_tts_provider="mock",
        voice_vad_provider="silero",
        voice_preload_stt_model=True,
        voice_preload_tts_model=True,
    )
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    monkeypatch.setattr(backend_main, "configure_torch_threads", lambda *_args: {})
    monkeypatch.setattr(models, "require_managed_model", lambda *_args: None)

    class Detector:
        ready = True

        def __init__(self, _path):
            pass

        async def unload(self):
            pass

    monkeypatch.setattr(backend_main, "SmartTurnDetector", Detector)
    vad_objects = []

    def make_vad(_path):
        model = backend_main.VadProvider()
        model.ready = True
        vad_objects.append(model)
        return model

    monkeypatch.setattr(backend_main, "SileroVadProvider", make_vad)
    app = backend_main.create_app()
    voice = app.state.voice_service
    restore_started = threading.Event()
    release_restore = threading.Event()
    restore_attempts = 0
    releases = 0

    async def controlled_tts(_selected_voice):
        nonlocal restore_attempts
        restore_attempts += 1
        if restore_attempts == 2:
            restore_started.set()
            assert await asyncio.to_thread(release_restore.wait, 5)
            raise RuntimeError("controlled restore failure")

    async def track_release():
        nonlocal releases
        releases += 1
        assert app.state.voice_input_session_manager._vad is not vad_objects[-1]

    monkeypatch.setattr(voice, "preload_tts_voice", controlled_tts)
    monkeypatch.setattr(voice.stt_provider, "unload", track_release)

    with TestClient(app) as client:
        def wait_for(phase):
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                state = client.get("/readiness?include_models=false").json()
                if state["voice_preparation"]["phase"] == phase:
                    return state
                time.sleep(0.01)
            pytest.fail(f"{phase} never reached: {state}")

        client.post("/voice/preparation/start").raise_for_status()
        assert wait_for("ready")["live_ready"]
        client.portal.call(setattr, app.state.voice_input_session_manager, "_sessions", {"active": object()})
        try:
            assert client.post("/voice/unload").status_code == 409
        finally:
            client.portal.call(app.state.voice_input_session_manager._sessions.clear)
        assert client.post("/voice/unload").json()["phase"] == "unloaded"
        assert client.post("/voice/unload").json()["phase"] == "unloaded"
        assert releases == 1
        assert client.post("/voice/preview").status_code == 503
        assert client.post("/voice/preparation/start").json()["phase"] == "loading"
        try:
            assert restore_started.wait(5)
            assert client.post("/voice/preparation/start").json()["phase"] == "loading"
            assert client.post("/voice/unload").status_code == 409
            assert not wait_for("loading")["live_ready"]
        finally:
            release_restore.set()
        failure = wait_for("failed")
        assert "controlled restore failure" in failure["voice_preparation"]["error"]
        assert not failure["live_ready"]
        assert client.post("/voice/preparation/start").json()["phase"] == "loading"
        assert wait_for("ready")["live_ready"]
        assert client.post("/voice/unload").json()["phase"] == "unloaded"
        assert releases == 2
        assert restore_attempts == 3
