import asyncio
import sys
import weakref
from pathlib import Path
from types import SimpleNamespace

from fastapi.testclient import TestClient

from apps.backend import main as backend_main
from apps.backend.app.core.config import Settings
from apps.backend.app.memory.service import MemoryService
from apps.backend.app.runtime.game_mode import GameModeController
from apps.backend.app.runtime.settings import RuntimeSettings, RuntimeSettingsStore
from apps.backend.app.semantic.embedding import LocalE5EmbeddingProvider
from apps.backend.app.semantic.sync_worker import SemanticSyncWorker
from apps.backend.app.storage.timeline import TimelineStore
from apps.backend.app.voice.live import VoiceSessionManager
from apps.backend.app.voice.providers import MockTTSProvider


def _settings(tmp_path: Path, **overrides) -> Settings:
    values = {
        "_env_file": None,
        "desktop_auth_token": "game-mode-test-token",
        "deepseek_api_key": "test-key",
        "app_data_dir": str(tmp_path / "app-data"),
        "sqlite_path": str(tmp_path / "data.sqlite3"),
        "log_to_file": False,
        "avatar_enabled": False,
        "voice_preload_stt_model": False,
        "voice_preload_tts_model": False,
        "voice_tts_enabled": False,
        "voice_stt_provider": "mock",
        "voice_tts_provider": "mock",
        "voice_vad_provider": "energy",
        "semantic_vector_backend": "sqlite",
    }
    values.update(overrides)
    return Settings(**values)


def test_controller_applies_latest_profile_after_in_progress_transition() -> None:
    async def scenario() -> None:
        calls: list[tuple[str, str | None]] = []
        targets: list[str | None] = []
        voice_started = asyncio.Event()
        release_voice = asyncio.Event()

        async def apply(profile: str | None) -> None:
            calls.append(("start", profile))
            if profile == "voice":
                voice_started.set()
                await release_voice.wait()
            calls.append(("finish", profile))

        controller = GameModeController(apply, targets.append)
        assert controller.request("voice") == {"settled": False, "error": None}
        await asyncio.wait_for(voice_started.wait(), timeout=2)

        assert controller.request("all") == {"settled": False, "error": None}
        release_voice.set()
        await asyncio.wait_for(controller.wait(), timeout=2)

        assert controller.applied == "all"
        assert calls == [
            ("start", "voice"),
            ("finish", "voice"),
            ("start", "all"),
            ("finish", "all"),
        ]

        assert controller.request(None) == {"settled": False, "error": None}
        await asyncio.wait_for(controller.wait(), timeout=2)
        assert controller.target is None
        assert controller.applied is None
        assert targets == ["voice", "all", None]

    asyncio.run(scenario())


def test_desktop_game_mode_endpoint_requires_token_and_transitions_profiles(monkeypatch, tmp_path) -> None:
    settings = _settings(tmp_path)
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    app = backend_main.create_app()

    with TestClient(app) as unauthenticated:
        assert unauthenticated.put("/internal/game-mode", json={"profile": "voice"}).status_code == 401

    with TestClient(app, headers={"X-NeuroAsist-Token": settings.desktop_auth_token}) as client:
        assert client.put("/internal/game-mode", json={"profile": "invalid"}).status_code == 422

        accepted = client.put("/internal/game-mode", json={"profile": "voice"})
        assert accepted.status_code == 200
        assert set(accepted.json()) == {"settled", "error"}
        assert isinstance(accepted.json()["settled"], bool)
        assert accepted.json()["error"] is None
        client.portal.call(client.app.state.game_mode.wait)
        assert client.app.state.game_mode.applied == "voice"
        assert client.get("/readiness").json()["game_mode_voice_paused"] is True
        assert client.get("/readiness").json()["text_chat"] == "ready"

        client.put("/internal/game-mode", json={"profile": "all"}).raise_for_status()
        client.portal.call(client.app.state.game_mode.wait)
        memory = client.app.state.memory_service
        assert memory.semantic_enabled is False
        assert memory.explain_retrieval("память")["fallback_state"] == "fts_only"

        client.put("/internal/game-mode", json={"profile": "voice"}).raise_for_status()
        client.portal.call(client.app.state.game_mode.wait)
        assert memory.semantic_enabled is True
        assert client.get("/readiness").json()["game_mode_voice_paused"] is True

        client.put("/internal/game-mode", json={"profile": None}).raise_for_status()
        client.portal.call(client.app.state.game_mode.wait)
        assert client.app.state.game_mode.applied is None
        assert client.get("/readiness").json()["game_mode_voice_paused"] is False


def test_initial_game_profile_suspends_startup_voice_preparation(monkeypatch, tmp_path) -> None:
    settings = _settings(tmp_path, voice_preload_stt_model=True, voice_preload_tts_model=True, voice_tts_enabled=True)
    RuntimeSettingsStore(settings.app_data_path / "settings.json").save(
        RuntimeSettings(voice_preparation_mode="startup")
    )
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    monkeypatch.setenv("NEUROASIST_INITIAL_GAME_PROFILE", "voice")
    configure_runtime = []
    monkeypatch.setattr(backend_main, "configure_torch_threads", lambda *_args, **_kwargs: configure_runtime.append(True))

    with TestClient(backend_main.create_app(), headers={"X-NeuroAsist-Token": settings.desktop_auth_token}) as client:
        readiness = client.get("/readiness").json()
        assert client.app.state.game_mode.applied == "voice"
        assert readiness["game_mode_voice_paused"] is True
        assert readiness["voice_preparation"]["phase"] == "suspended"
        assert configure_runtime == []


def test_tts_profile_keeps_recognition_ready_and_restores_synthesis(monkeypatch, tmp_path) -> None:
    settings = _settings(tmp_path, voice_preload_stt_model=True, voice_preload_tts_model=True, voice_tts_enabled=True)
    RuntimeSettingsStore(settings.app_data_path / "settings.json").save(
        RuntimeSettings(voice_preparation_mode="startup")
    )
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    monkeypatch.setattr(backend_main, "configure_torch_threads", lambda *_args: None)
    app = backend_main.create_app()
    preparation = app.state.voice_preparation
    service = app.state.voice_service
    operations: list[tuple[str, str]] = []

    def record(model: str, action: str):
        async def run() -> bool:
            operations.append((model, action))
            return True
        return run

    monkeypatch.setitem(preparation.steps, "smart_turn", record("smart_turn", "load"))
    for model, provider in (("stt", service.stt_provider), ("tts", service.tts_provider)):
        monkeypatch.setattr(provider, "preload", record(model, "load"))
        monkeypatch.setattr(provider, "unload", record(model, "unload"))

    async def wait_for_preparation() -> None:
        if preparation.task is not None:
            await preparation.task

    with TestClient(app, headers={"X-NeuroAsist-Token": settings.desktop_auth_token}) as client:
        client.portal.call(wait_for_preparation)
        assert client.get("/readiness?include_models=false").json()["live_ready"] is True

        def transition(profile: str | None) -> dict:
            client.put("/internal/game-mode", json={"profile": profile}).raise_for_status()
            client.portal.call(app.state.game_mode.wait)
            client.portal.call(wait_for_preparation)
            return client.get("/readiness?include_models=false").json()

        paused = transition("tts")
        assert paused["tts_paused"] is True
        assert paused["tts"] == "deferred"
        assert paused["stt"] == "ready"
        assert paused["live_ready"] is True
        assert paused["game_mode_voice_paused"] is False
        assert operations == [("smart_turn", "load"), ("stt", "load"), ("tts", "load"), ("tts", "unload")]
        assert client.post("/voice/preview").status_code == 503
        assert client.post("/avatar/test/speak", json={"text": "test"}).status_code == 503

        assert transition("all")["game_mode_voice_paused"] is True
        assert transition("tts")["live_ready"] is True
        assert operations.count(("tts", "unload")) == 1
        assert operations.count(("tts", "load")) == 1
        assert operations.count(("stt", "unload")) == 1

        resumed = transition(None)
        assert resumed["tts_paused"] is False
        assert resumed["tts"] == "ready"
        assert resumed["live_ready"] is True
        assert operations.count(("tts", "load")) == 2
        assert client.post("/voice/preview").status_code == 200


def test_safe_mode_ignores_initial_game_profile(monkeypatch, tmp_path) -> None:
    settings = _settings(tmp_path)
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    monkeypatch.setenv("NEUROASIST_SAFE_MODE", "1")
    monkeypatch.setenv("NEUROASIST_INITIAL_GAME_PROFILE", "all")

    with TestClient(backend_main.create_app(), headers={"X-NeuroAsist-Token": settings.desktop_auth_token}) as client:
        readiness = client.get("/readiness").json()
        assert client.app.state.game_mode.target is None
        assert client.app.state.game_mode.applied is None
        assert readiness["game_mode_voice_paused"] is False
        assert readiness["voice_preparation"]["phase"] == "disabled"


def test_semantic_queue_is_preserved_while_game_mode_pauses_vector_search(tmp_path) -> None:
    store = TimelineStore(tmp_path / "memory.sqlite3")
    store.init_db()

    class FakeVectorIndex:
        available = True

        def upsert_sync(self, *_args) -> None:
            raise AssertionError("paused sync must not write vectors")

        def delete_sync(self, *_args) -> None:
            raise AssertionError("paused sync must not delete vectors")

    memory = MemoryService(
        store,
        RuntimeSettings(memory_mode="automatic"),
        vector_index=FakeVectorIndex(),
        semantic_enabled=True,
    )
    source, _ = store.append_message(role="user", content="Исходное сообщение", input_mode="text")
    memory.create_manual({
        "scope": "user_profile",
        "kind": "preference",
        "subject": "user",
        "predicate": "response_style",
        "value_text": "Коротко и по делу",
        "source_message_ids": [source.id],
    })

    memory.set_semantic_paused(True)
    assert asyncio.run(SemanticSyncWorker(memory).run_once()) is False
    queued_job = store.claim_memory_index_job()
    assert queued_job is not None
    assert queued_job["status"] == "running"
    assert memory.explain_retrieval("коротко")["fallback_state"] == "fts_only"


def test_local_embedding_does_not_load_on_paused_start_and_reloads_after_release(monkeypatch, tmp_path) -> None:
    loaded_models = []

    class Model:
        def __init__(self, *_args, **_kwargs) -> None:
            loaded_models.append(weakref.ref(self))

        def get_sentence_embedding_dimension(self) -> int:
            return 3

        def encode(self, text: str, **_kwargs) -> list[float]:
            assert text == "query: test"
            return [0, 0, 1]

    monkeypatch.setitem(sys.modules, "sentence_transformers", SimpleNamespace(SentenceTransformer=Model))
    provider = LocalE5EmbeddingProvider(tmp_path, preload=False)
    assert loaded_models == []
    assert provider.embed_query("test") == [0, 0, 1]
    assert provider.dimension == 3
    provider.unload()
    assert loaded_models[0]() is None
    assert provider.embed_query("test") == [0, 0, 1]
    assert len(loaded_models) == 2


def test_game_mode_audio_pause_preserves_typed_stream_terminal_events() -> None:
    async def scenario() -> None:
        generation_paused = asyncio.Event()
        continue_generation = asyncio.Event()
        synthesis_started = asyncio.Event()

        class CountingTTS(MockTTSProvider):
            def __init__(self) -> None:
                self.requests: list[str] = []

            async def stream(self, request):
                self.requests.append(request.text)
                synthesis_started.set()
                async for chunk in super().stream(request):
                    yield chunk

        class TypedStreamingAgent:
            def classify_intent(self, _transcript: str) -> str:
                return "casual_chat"

            async def stream_user_message(self, *_args, **_kwargs):
                yield "Первый ответ достаточно длинный, чтобы началось потоковое озвучивание."
                generation_paused.set()
                await continue_generation.wait()
                yield "Второй текстовый фрагмент должен завершиться без нового синтеза."

        class Connection:
            def __init__(self) -> None:
                self.events: list[dict[str, object]] = []
                self.segments: list[tuple[dict, bytes, dict]] = []

            async def json(self, payload: dict[str, object]) -> None:
                self.events.append(payload)

            async def segment(self, started: dict, audio: bytes, finished: dict) -> None:
                self.segments.append((started, audio, finished))

        provider = CountingTTS()
        connection = Connection()
        manager = VoiceSessionManager(provider)
        manager._connections["typed"] = connection
        task = await manager.start(
            session_id="typed",
            utterance_id="typed-reply",
            transcript="Расскажи коротко.",
            language="ru",
            voice="ru_f1",
            agent=TypedStreamingAgent(),
            input_mode="text",
        )

        await asyncio.wait_for(generation_paused.wait(), timeout=2)
        await asyncio.wait_for(synthesis_started.wait(), timeout=2)
        manager.set_game_mode_paused(True)
        await manager.pause_audio()
        requests_at_pause = list(provider.requests)
        assert len(requests_at_pause) == 1

        continue_generation.set()
        await asyncio.wait_for(task, timeout=2)

        event_types = [str(event["type"]) for event in connection.events]
        assert "voice.text.completed" in event_types
        assert event_types[-1] == "voice.utterance.finished"
        assert "voice.error" not in event_types
        completed = next(event for event in connection.events if event["type"] == "voice.text.completed")
        assert "Второй текстовый фрагмент" in completed["reply"]
        assert provider.requests == requests_at_pause

    asyncio.run(scenario())
