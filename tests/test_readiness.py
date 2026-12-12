import asyncio

import pytest
from fastapi.testclient import TestClient
from types import SimpleNamespace

from apps.backend import main as backend_main
from apps.backend.app.core.config import Settings
from apps.backend.app.runtime.settings import RuntimeSettings, RuntimeSettingsStore


class FailingTtsService:
    def __init__(self, settings: Settings) -> None:
        self.tts_provider = SimpleNamespace(name=settings.voice_tts_provider)

    def available_tts_voices(self) -> list[str]:
        return ["ru_f1"]

    async def preload_tts(self) -> None:
        raise RuntimeError("test tts failure")

    def clear_tts_audio(self) -> int:
        return 0


def test_safe_mode_skips_all_voice_model_initialization_and_finishes_readiness(monkeypatch, tmp_path):
    from unittest.mock import Mock
    from apps.backend.app.model_manager import service as model_service
    monkeypatch.setenv("NEUROASIST_SAFE_MODE", "1")
    settings = Settings(_env_file=None, deepseek_api_key="test-key", app_data_dir=str(tmp_path),
        sqlite_path=str(tmp_path / "safe.sqlite3"), log_to_file=False, avatar_enabled=False,
        voice_preload_stt_model=True, voice_preload_tts_model=True,
        voice_stt_provider="mock", voice_tts_provider="mock", voice_vad_provider="silero",
        semantic_retrieval_enabled=True, semantic_retrieval_eval_passed=True, semantic_embedding_provider="e5")
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    configure_torch = Mock(side_effect=AssertionError("Safe Mode must not initialize Torch"))
    require_model = Mock(side_effect=AssertionError("Safe Mode must not load VAD/Smart Turn"))
    load_embedding = Mock(side_effect=AssertionError("Safe Mode must not load embedding weights"))
    monkeypatch.setattr(backend_main, "configure_torch_threads", configure_torch)
    monkeypatch.setattr(model_service, "require_managed_model", require_model)
    monkeypatch.setattr(backend_main, "LocalE5EmbeddingProvider", load_embedding)
    app = backend_main.create_app()
    with TestClient(app) as client:
        assert client.post("/voice/preparation/start").json()["phase"] == "disabled"
        assert app.state.voice_preparation.task is None
        readiness = client.get("/readiness").json()
        assert readiness["stt"] == "disabled" and readiness["tts"] == "disabled"
        assert readiness["vad"] == "fallback"
        assert client.get("/health").json()["status"] == "ok"
    configure_torch.assert_not_called()
    require_model.assert_not_called()
    load_embedding.assert_not_called()


def test_readiness_keeps_text_available_when_voice_is_disabled(monkeypatch, tmp_path) -> None:
    settings = Settings(
        deepseek_api_key="test-key",
        app_data_dir=str(tmp_path / "app-data"),
        sqlite_path=str(tmp_path / "readiness.sqlite3"),
        log_to_file=False,
        avatar_enabled=False,
        voice_preload_stt_model=False,
        voice_preload_tts_model=False,
        voice_tts_enabled=False,
        voice_stt_provider="mock",
        voice_tts_provider="mock",
        voice_vad_provider="energy",
    )
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)

    with TestClient(backend_main.create_app()) as client:
        readiness = client.get("/readiness").json()
        health = client.get("/health").json()

    assert health == {"status": "ok"}
    assert readiness["text_chat"] == "ready"
    assert readiness["stt"] == "disabled"
    assert readiness["tts"] == "disabled"
    assert readiness["live_ready"] is False


@pytest.mark.parametrize("semantic_state", ["disabled", "missing_model", "ready", "failed"])
def test_storage_maintenance_reports_only_actual_index_failures(monkeypatch, tmp_path, semantic_state):
    monkeypatch.delenv("NEUROASIST_SAFE_MODE", raising=False)
    settings = Settings(_env_file=None, app_data_dir=str(tmp_path),
                        sqlite_path=str(tmp_path / "data/neuroasist.sqlite3"),
                        log_to_file=False, avatar_enabled=False, voice_stt_provider="mock",
                        voice_tts_provider="mock", voice_preload_stt_model=False,
                        voice_preload_tts_model=False, voice_vad_provider="energy",
                        semantic_retrieval_enabled=semantic_state != "disabled",
                        semantic_retrieval_eval_passed=True,
                        semantic_embedding_provider="e5" if semantic_state == "missing_model" else "hash",
                        semantic_e5_model_path=str(tmp_path / "missing-e5"),
                        semantic_vector_backend="chroma")
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    if semantic_state == "failed":
        def fail_rebuild(self, namespace):
            raise RuntimeError("test semantic rebuild failure")
        monkeypatch.setattr(backend_main.ChromaVectorIndex, "rebuild_sync", fail_rebuild)
    events = []
    original = backend_main.EventBus.publish
    def capture(bus, event_type, level, message, metadata):
        events.append((event_type, level, message))
        return original(bus, event_type, level, message, metadata)
    monkeypatch.setattr(backend_main.EventBus, "publish", capture)
    with TestClient(backend_main.create_app()) as client:
        async def wait_for_storage():
            await asyncio.wait_for(client.app.state.storage_maintenance_ready.wait(), timeout=10)
        client.portal.call(wait_for_storage)
        assert client.get("/health").json() == {"status": "ok"}
    assert not any("Deferred storage maintenance failed" in message for _, _, message in events)
    assert [level for kind, level, _ in events if kind == "memory.index_reconciled"] == ["info"]
    semantic_warnings = [level for kind, level, _ in events if kind == "memory.semantic_index_unavailable"]
    assert semantic_warnings == (["warning"] if semantic_state == "failed" else [])


def test_readiness_degrades_voice_without_blocking_text(monkeypatch, tmp_path) -> None:
    settings = Settings(
        deepseek_api_key="test-key",
        app_data_dir=str(tmp_path / "app-data"),
        sqlite_path=str(tmp_path / "readiness.sqlite3"),
        log_to_file=False,
        avatar_enabled=False,
        voice_preload_stt_model=False,
        voice_preload_tts_model=True,
        voice_tts_enabled=True,
        voice_stt_provider="mock",
        voice_tts_provider="mock",
        voice_vad_provider="energy",
    )
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    monkeypatch.setattr(backend_main, "VoiceService", FailingTtsService)

    with TestClient(backend_main.create_app()) as client:
        async def wait_for_voice():
            await asyncio.wait_for(asyncio.shield(client.app.state.voice_preparation.task), timeout=10)
        client.portal.call(wait_for_voice)
        readiness = client.get("/readiness").json()

    assert readiness["text_chat"] == "ready"
    assert readiness["tts"] == "failed"
    assert readiness["live_ready"] is False
    assert any(error.startswith("tts:") for error in readiness["errors"])


def test_managed_vad_is_verified_and_becomes_ready(monkeypatch, tmp_path) -> None:
    from pathlib import Path
    from apps.backend.app.voice.input import VadProvider
    verified = []
    settings = Settings(_env_file=None, app_data_dir=str(tmp_path), sqlite_path=str(tmp_path / "data/neuroasist.sqlite3"),
                        log_to_file=False, avatar_enabled=False, voice_stt_provider="mock", voice_tts_provider="mock",
                        voice_preload_stt_model=False, voice_preload_tts_model=False, voice_vad_provider="silero")
    class ReadyVad(VadProvider):
        name = "silero"
        ready = True
        error = None
        def __init__(self, path):
            assert isinstance(path, Path)
    def verify(model_id, path):
        assert isinstance(path, Path)
        verified.append(model_id)
    monkeypatch.setenv("NEUROASIST_MANAGED_MODELS", "1")
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    monkeypatch.setattr(backend_main, "SileroVadProvider", ReadyVad)
    monkeypatch.setattr("apps.backend.app.model_manager.service.require_managed_model", verify)
    with TestClient(backend_main.create_app()) as client:
        async def wait_for_voice():
            await asyncio.wait_for(asyncio.shield(client.app.state.voice_preparation.task), timeout=10)
        client.portal.call(wait_for_voice)
        readiness = client.get("/readiness").json()
    assert readiness["vad"] == "ready"
    assert "silero-vad" in verified


@pytest.mark.parametrize("mode", ["background", "startup"])
def test_desktop_prepares_voice_at_the_selected_time_and_stops_before_the_next_model(monkeypatch, tmp_path, mode):
    settings = Settings(
        _env_file=None, desktop_auth_token="desktop-test", app_data_dir=str(tmp_path),
        sqlite_path=str(tmp_path / "data.sqlite3"), log_to_file=False, avatar_enabled=False,
        voice_stt_provider="mock", voice_tts_provider="mock", voice_vad_provider="energy",
    )
    RuntimeSettingsStore(settings.app_data_path / "settings.json").save(RuntimeSettings(voice_preparation_mode=mode))
    runtime_started = asyncio.Event()
    release_runtime = asyncio.Event()
    calls = []

    async def hold_runtime(function, *args, **kwargs):
        if function is backend_main.configure_torch_threads:
            calls.append("runtime")
            runtime_started.set()
            await release_runtime.wait()
            return {}
        if getattr(function, "__name__", "") == "run_storage_migrations" and mode == "startup":
            await asyncio.wait_for(runtime_started.wait(), timeout=5)
        return await original_to_thread(function, *args, **kwargs)

    original_to_thread = asyncio.to_thread
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    monkeypatch.setattr(asyncio, "to_thread", hold_runtime)
    monkeypatch.setattr(backend_main, "SmartTurnDetector", lambda *_: SimpleNamespace(ready=True))
    monkeypatch.setattr("apps.backend.app.model_manager.service.require_managed_model", lambda *_: None)
    app = backend_main.create_app()
    with TestClient(app, headers={"X-NeuroAsist-Token": "desktop-test"}) as client:
        initial = client.get("/readiness", params={"include_models": False}).json()
        assert "models" not in initial
        assert initial["fast_startup_enabled"]
        assert initial["text_chat"] == "ready"
        if mode == "background":
            assert initial["voice_preparation"]["phase"] == "waiting"
            assert calls == []
        else:
            assert initial["voice_preparation"]["phase"] == "loading"
            assert calls == ["runtime"]
        assert client.post("/voice/preparation/interface").json()["phase"] == "loading"
        async def wait_for_runtime():
            await asyncio.wait_for(runtime_started.wait(), timeout=5)

        client.portal.call(wait_for_runtime)
        assert client.post("/voice/preparation/stop").json()["phase"] == "stopping"

        async def settle(release=False):
            if release:
                release_runtime.set()
            await asyncio.wait_for(asyncio.shield(app.state.voice_preparation.task), timeout=5)

        client.portal.call(settle, True)
        paused = client.get("/readiness").json()["voice_preparation"]
        assert paused["phase"] == "paused"
        assert paused["completed"] == 1
        assert client.post("/voice/preparation/interface").json()["phase"] == "paused"
        assert client.post("/voice/preparation/start").json()["phase"] == "loading"
        client.portal.call(settle)
        assert client.get("/readiness").json()["voice_preparation"]["phase"] == "ready"
        assert app.state.voice_reply_ready(app.state.runtime_settings.voice_tts_voice)
        assert not app.state.voice_reply_ready("another-voice")
        assert calls == ["runtime"]


def test_voice_policy_is_persisted_and_only_matching_triggers_start(monkeypatch, tmp_path):
    settings = Settings(
        _env_file=None, app_data_dir=str(tmp_path), sqlite_path=str(tmp_path / "data.sqlite3"),
        log_to_file=False, avatar_enabled=False, voice_stt_provider="mock",
        voice_tts_provider="mock", voice_vad_provider="energy",
    )
    store = RuntimeSettingsStore(settings.app_data_path / "settings.json")
    store.save(RuntimeSettings(voice_preparation_mode="ask"))
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    monkeypatch.setattr(backend_main, "configure_torch_threads", lambda *_: {})
    monkeypatch.setattr(backend_main, "SmartTurnDetector", lambda *_: SimpleNamespace(ready=True))
    monkeypatch.setattr("apps.backend.app.model_manager.service.require_managed_model", lambda *_: None)
    with TestClient(backend_main.create_app()) as client:
        assert client.post("/voice/preparation/interface").json()["phase"] == "waiting"
        assert client.post("/voice/preparation/dialog").json()["phase"] == "waiting"
        assert not client.app.state.voice_reply_ready(client.app.state.runtime_settings.voice_tts_voice)
        response = client.patch("/settings/runtime", json={
            "fast_startup_enabled": False, "voice_preparation_mode": "dialog",
        })
        assert response.status_code == 200
        assert response.json()["fast_startup_enabled"] is False
        assert client.get("/readiness").json()["fast_startup_enabled"] is True
        assert client.post("/voice/preparation/interface").json()["phase"] == "waiting"
        assert client.post("/voice/preparation/dialog").json()["phase"] in {"loading", "ready"}
    restored = store.load(RuntimeSettings())
    assert restored.fast_startup_enabled is False
    assert restored.voice_preparation_mode == "dialog"
