import asyncio
from datetime import datetime, timedelta, UTC
from threading import Event

import pytest
from fastapi.testclient import TestClient

from apps.backend import main as backend_main
from apps.backend.app.agents.character.agent import CharacterAgent
from apps.backend.app.api.routes import chat
from apps.backend.app.core.config import Settings
from apps.backend.app.skills.connection import EDITOR_TITLE, NOT_SUPPORTED, REMINDERS_TITLE, unavailable_reply
from apps.backend.app.storage.timeline import TimelineHistoryAdapter
from tests.test_conversation_skills import CALL, QUESTION, answer, command, response
from tests.test_search_recovery import Environment, History, Lookup, ReplayLLM
from tests.test_text_editor import Provider


REMINDER = "напомни завтра вечером отправить файл"
EDITOR = "Сделай выделенный текст короче"
SMALLTALK = "Мне показалось, или ты хотела о чём-то рассказать?"


@pytest.fixture
def iris(monkeypatch, tmp_path):
    settings = Settings(
        _env_file=None, desktop_auth_token="desktop-test", deepseek_api_key="test-key",
        app_data_dir=str(tmp_path), sqlite_path=str(tmp_path / "iris.sqlite"),
        avatar_enabled=False, log_to_file=False, timeline_v2_enabled=True,
        voice_preload_stt_model=False, voice_preload_tts_model=False,
        voice_stt_provider="mock", voice_tts_provider="mock", voice_tts_enabled=False,
    )
    monkeypatch.setenv("NEUROASIST_SAFE_MODE", "1")
    monkeypatch.setattr(backend_main, "get_settings", lambda: settings)
    replies = []
    conversation = ReplayLLM(replies)
    monkeypatch.setattr(chat, "DeepSeekProvider", lambda _: conversation)
    editor = Provider({"source": "selection", "instruction": "Сократи текст", "example": ""})

    def create():
        app = backend_main.create_app()
        app.state.text_editor.provider_factory = lambda: editor
        return app, TestClient(app, headers={"X-NeuroAsist-Token": "desktop-test"})

    return create, conversation, editor, replies


def test_real_chat_routes_keep_skill_state_and_user_data_across_restart(iris):
    create, dialogue, editor, replies = iris
    app, client = create()
    with client:
        sid = client.post("/conversation/session").json()["session_id"]

        def send(message, route="/chat"):
            result = client.post(route, json={"session_id": sid, "message": message})
            assert result.status_code == 200, result.text
            return result.json()

        assert send(REMINDER)["reply"] == "Во сколько тебе напомнить?"
        replies.append(command({"name": "create_reminder", "arguments": {"title": "Отправить файл"}}, False))
        assert "Отправить файл" in send("В 19:00 мск")["reply"]
        saved, = client.get("/reminders").json()["items"]

        assert send(EDITOR)["reply"] == unavailable_reply(EDITOR_TITLE)
        assert not editor.calls
        assert client.patch("/skills/text-editor", json={"enabled": True, "quick_actions": ["translate"]}).status_code == 200
        for route in ("/chat", "/chat/live"):
            result = send(EDITOR, route)
            assert result["editor_intent"]["source"] == "selection"
            assert result["editor_revision"] == 1
        assert len(editor.calls) == 2
        assert client.patch("/skills/text-editor", json={"enabled": False}).status_code == 200
        assert client.patch("/skills/reminders", json={"enabled": False}).json() == {"enabled": False}
        calls = len(dialogue.calls)
        assert send(REMINDER)["reply"] == unavailable_reply(REMINDERS_TITLE)
        assert send(EDITOR)["reply"] == unavailable_reply(EDITOR_TITLE)
        assert len(dialogue.calls) == calls
        assert len(editor.calls) == 2
        assert client.get("/reminders").json()["items"] == [saved]
        assert not app.state.reminder_service.connection.enabled

    app, client = create()
    with client:
        sid = client.post("/conversation/session").json()["session_id"]
        catalog = client.get("/skills").json()
        assert catalog["reminders_installed"] and not catalog["reminders"]
        assert not catalog["text_editor"]["enabled"]
        assert catalog["text_editor"]["quick_actions"] == ["translate"]
        assert send(REMINDER)["reply"] == unavailable_reply(REMINDERS_TITLE)
        assert send(EDITOR)["reply"] == unavailable_reply(EDITOR_TITLE)
        for _ in range(3):
            assert client.patch("/skills/reminders", json={"enabled": True}).json()["enabled"]
            assert send(REMINDER)["reply"] == "Во сколько тебе напомнить?"
            assert not client.patch("/skills/reminders", json={"enabled": False}).json()["enabled"]
            assert send(REMINDER)["reply"] == unavailable_reply(REMINDERS_TITLE)
        editor_state = client.patch("/skills/text-editor", json={"enabled": True}).json()
        assert editor_state["revision"] == 3 and editor_state["quick_actions"] == ["translate"]
        assert send(EDITOR)["editor_revision"] == 3
        assert len(editor.calls) == 3
        assert client.get("/reminders").json()["items"] == [saved]


def test_due_delivery_pauses_and_restarts_from_outbox(iris):
    create, *_ = iris
    app, client = create()
    service = app.state.reminder_service
    clock = datetime(2026, 12, 2, 8, tzinfo=UTC)
    service.now = lambda: clock
    with client:
        due = clock + timedelta(minutes=5)
        item = client.post("/reminders", json={"title": "Отправить файл", "due_at": due.isoformat()}).json()
        assert client.patch("/skills/reminders", json={"enabled": False}).status_code == 200
        clock = due
        assert client.get("/reminders?due_only=true").json() == {"items": []}
        assert client.post(f"/reminders/{item['id']}/ack", json={"delivery_token": item["delivery_token"]}).status_code == 409
        assert client.patch(f"/reminders/{item['id']}", json={"status": "cancelled"}).status_code == 409
        assert client.post("/reminders", json={"title": "Ещё один", "due_at": (due + timedelta(hours=1)).isoformat()}).status_code == 409
        assert not any(event.type == "reminder.due" for event in app.state.event_bus.get_recent_events())

    app, client = create()
    service = app.state.reminder_service
    service.now = lambda: clock
    emitted = []
    delivered = Event()

    def publish(event_type, *args):
        if event_type == "reminder.due":
            emitted.append(args[-1])
            delivered.set()

    service.publish = publish
    with client:
        assert client.get("/reminders?due_only=true").json() == {"items": []}
        assert not delivered.is_set()
        for _ in range(3):
            assert client.patch("/skills/reminders", json={"enabled": True}).status_code == 200
        assert delivered.wait(2)
        assert client.get("/reminders?due_only=true").json() == {"items": [item]}
        token = {"delivery_token": item["delivery_token"]}
        assert client.post(f"/reminders/{item['id']}/ack", json=token).json()["acknowledged"]
        assert client.get("/reminders?due_only=true").json() == {"items": []}
        assert emitted == [item]


def test_external_search_selection_is_persisted_separately_from_deepseek(iris):
    create, *_ = iris
    app, client = create()
    with client:
        catalog = client.get("/skills").json()
        assert catalog["web_search"] is True
        assert catalog["external_web_search"] == {"provider": "off", "tavily_configured": False}
        assert client.patch("/skills/external-web-search", json={"provider": "deepseek"}).status_code == 422
        response = client.patch("/skills/external-web-search", json={"provider": "tavily"})
        assert response.json() == {"provider": "tavily", "tavily_configured": False}
        assert app.state.situational_coordinator.search_service.selected_provider() == "tavily"
        assert client.get("/skills").json()["web_search"] is True

    app, client = create()
    with client:
        assert client.get("/skills").json()["external_web_search"]["provider"] == "tavily"
        assert client.patch("/skills/external-web-search", json={"provider": "off"}).json()["provider"] == "off"
        assert app.state.situational_coordinator.search_service.selected_provider() == "off"
        assert client.get("/skills").json()["web_search"] is True


@pytest.mark.parametrize("live", [False, True])
def test_disabled_registry_entries_leave_no_model_context_and_search_still_runs(iris, live):
    create, *_ = iris
    app, _ = create()
    reminder = app.state.reminder_service
    editor = app.state.text_editor
    llm = ReplayLLM([response("Я здесь.", live), command(CALL, live), response("Нашла информацию.", live)])
    lookup = Lookup()
    agent = CharacterAgent(llm, History(), 12, reminder_service=reminder, editor_connection=editor.connection,
                           situational_coordinator=Environment(lookup))

    async def exercise():
        await reminder.connection.set_enabled(False)
        assert await answer(agent, REMINDER, live) == unavailable_reply(REMINDERS_TITLE)
        assert await answer(agent, EDITOR, live) == unavailable_reply(EDITOR_TITLE)
        assert not llm.calls
        assert await answer(agent, SMALLTALK, live) == "Я здесь."
        assert "Нашла информацию" in await answer(agent, QUESTION, live)
        assert len(lookup.calls) == 1
        assert all(
            name not in message.content
            for name in ("create_reminder", "Напоминания", "text_editor", "Редактор текста")
            for messages in llm.calls for message in messages if message.role == "system"
        )
        agent_without_reminders = CharacterAgent(ReplayLLM([]), History(), 12)
        assert await answer(agent_without_reminders, REMINDER, live) == NOT_SUPPORTED

    asyncio.run(exercise())


@pytest.mark.parametrize("live", [False, True])
def test_tool_returned_after_disconnect_cannot_create_a_reminder(iris, live):
    create, *_ = iris
    app, _ = create()
    store = app.state.timeline_store
    store.init_db()
    reminder = app.state.reminder_service
    text = "Напомни завтра в 19:00 отправить файл"
    source, _ = store.append_message(role="user", content=text, input_mode="text", session_id="s")
    tool_reply = command({"name": "create_reminder", "arguments": {"title": "Отправить файл"}}, live)

    async def exercise():
        started, proceed = asyncio.Event(), asyncio.Event()

        class PausedModel(ReplayLLM):
            async def generate(self, messages):
                result = await super().generate(messages)
                started.set()
                await proceed.wait()
                return result

        llm = PausedModel([tool_reply])
        agent = CharacterAgent(llm, History(), 12, reminder_service=reminder)

        async def turn():
            if live:
                return "".join([part async for part in agent.stream_user_message(
                    "s", text, source_message=source, persist_reply=False,
                )])
            return (await agent.handle_user_message("s", text, source_message=source, persist_reply=False))["reply"]

        task = asyncio.create_task(turn())
        await asyncio.wait_for(started.wait(), 2)
        assert any("create_reminder" in message.content for message in llm.calls[0])
        await reminder.connection.set_enabled(False)
        proceed.set()
        assert await task == unavailable_reply(REMINDERS_TITLE)
        assert len(llm.calls) == 1
        assert reminder.list() == []

    asyncio.run(exercise())


@pytest.mark.parametrize("live", [False, True])
@pytest.mark.parametrize("enable_after_retry", [False, True])
def test_reminder_retry_continues_after_enabling_and_saves_the_clarified_request(iris, live, enable_after_retry):
    create, *_ = iris
    app, _ = create()
    store = app.state.timeline_store
    store.init_db()
    reminder = app.state.reminder_service
    now = datetime.now(UTC)
    reminder.now = lambda: now
    llm = ReplayLLM([])
    history = TimelineHistoryAdapter(store)

    async def turn(text):
        source, _ = store.append_message(role="user", content=text, input_mode="voice" if live else "text", session_id="s")
        # Voice and chat both get a fresh agent for a new user turn.
        agent = CharacterAgent(llm, history, 12, reminder_service=reminder)
        if live:
            return "".join([part async for part in agent.stream_user_message(
                "s", text, source_message=source, persist_reply=True,
            )])
        return (await agent.handle_user_message("s", text, source_message=source, persist_reply=True))["reply"]

    async def exercise():
        disabled = unavailable_reply(REMINDERS_TITLE)
        await reminder.connection.set_enabled(False)
        assert await turn("можешь поставить напоминание через три минуты там просто") == disabled
        if not enable_after_retry:
            await reminder.connection.set_enabled(True)
        assert await turn("попробуй еще раз") == (disabled if enable_after_retry else "Что именно напомнить?")
        if enable_after_retry:
            await reminder.connection.set_enabled(True)
        assert await turn("не не не я его включил уже") == "Что именно напомнить?"
        assert reminder.list() == []
        assert await turn("просто тест") == "Напомню через 3 минуты: Просто тест."
        saved, = reminder.list()
        assert saved["title"] == "Просто тест"
        assert datetime.fromisoformat(saved["due_at"]) == now + timedelta(minutes=3)
        assert not llm.calls

    asyncio.run(exercise())
