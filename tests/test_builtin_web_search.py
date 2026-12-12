"""Production conversational search runs inside one DeepSeek completion."""
import asyncio
import json
from types import SimpleNamespace as NS

import pytest
from openai import OpenAIError

from apps.backend.app.agents.character.agent import CharacterAgent
from apps.backend.app.context.manager import ContextManager
from apps.backend.app.environment.search_service import SearchService
from apps.backend.app.llm.base import ChatMessage, LLMProviderError
from apps.backend.app.llm.providers import deepseek
from apps.backend.app.llm.web_search import builtin_web, current_web_call, web_metadata
from apps.backend.app.runtime.settings import RuntimeSettings
from apps.backend.app.storage.timeline import TimelineStore
from tests.test_deepseek_provider import FakeClient, FakeStream, _settings, _chunk, _completion
from tests.test_search_recovery import Environment, History, Lookup


@pytest.fixture
def anyio_backend():
    return "asyncio"


STEPS = [{"index": 0, "calls": [{"index": 0, "id": "srv-search", "type": "deepseek_web_search",
    "kind": "search", "action": {"type": "search", "queries": ["Nvidia руководство новости"]},
    "status": "completed", "sources": [{"title": "Заявление Nvidia", "url": "https://nvidia.com/news/leadership",
    "snippet": "Компания опубликовала заявление.", "published_at": "2026-11-14T00:00:00Z"}]}]},
    {"index": 1, "calls": [{"index": 0, "id": "srv-read", "type": "deepseek_read_url", "kind": "read_link",
    "action": {"type": "read_link", "url": "https://nvidia.com/news/leadership"}, "status": "completed",
    "page": {"url": "https://nvidia.com/news/leadership", "title": "Заявление Nvidia"}, "signature": "opaque-page-signature"}]}]
ANNOTATIONS = [{"type": "url_citation", "url_citation": {"url": "https://nvidia.com/news/leadership",
    "title": "Заявление Nvidia", "start_index": 0, "end_index": 15}}]
ANSWER = "[[avatar emotion=neutral gesture=auto intensity=1.0]] Nvidia опубликовала заявление о руководстве."


def completion():
    result = _completion(ANSWER)
    result.choices[0].message.server_tool_calls = STEPS
    result.choices[0].message.annotations = ANNOTATIONS
    return result


def event_chunk(kind):
    result = _chunk()
    result.choices[0].server_tool_event = {"type": kind, "step": 0, "call": STEPS[0]["calls"][0]}
    return result


def final_chunk():
    result = _chunk(finish_reason="stop")
    result.choices[0].delta.server_tool_calls = STEPS
    result.choices[0].delta.annotations = ANNOTATIONS
    return result


@pytest.mark.anyio
@pytest.mark.parametrize("live", [False, True])
async def test_character_search_answers_in_one_request_without_local_pipeline(monkeypatch, live):
    result = FakeStream([event_chunk("call_started"), event_chunk("call_completed"), _chunk(ANSWER), final_chunk()]) if live else completion()
    fake = FakeClient([result])
    monkeypatch.setattr(deepseek, "_shared_client", lambda *_: fake)
    lookup = Lookup()
    agent = CharacterAgent(deepseek.DeepSeekProvider(_settings()), History(), 12,
        situational_coordinator=Environment(lookup), runtime_settings=RuntimeSettings())
    if live:
        reply = "".join([part async for part in agent.stream_user_message("s", "Поищи, что произошло с руководством Nvidia", persist_reply=False)])
    else:
        reply = (await agent.handle_user_message("s", "Поищи, что произошло с руководством Nvidia", persist_reply=False))["reply"]
    assert "Nvidia опубликовала" in reply and not lookup.calls
    assert len(fake.completions.calls) == 1
    request = fake.completions.calls[0]
    assert [tool["type"] for tool in request["tools"]] == ["deepseek_web_search", "deepseek_read_url"]
    assert "response_format" not in request
    assert request["extra_body"]["thinking"]["type"] == "disabled"
    metadata = agent.last_web_search_metadata
    assert metadata["provider"] == "deepseek_native" and metadata["status"] == "ok"
    assert metadata["provider_payload"]["server_tool_calls"] == STEPS
    assert metadata["provider_payload"]["content"] == ANSWER
    assert metadata["citations"] and metadata["sources"]
    assert not any(t.get("function", {}).get("name") == "web_search" for t in agent._skills.tools())


@pytest.mark.anyio
async def test_enabled_external_search_does_not_override_native_search_setting(monkeypatch):
    fake = FakeClient([_completion('{"reply":"Отвечаю без поиска.","emotion":"neutral","intent":"question"}')])
    monkeypatch.setattr(deepseek, "_shared_client", lambda *_: fake)
    settings = RuntimeSettings(web_search_enabled=False, external_search_provider="tavily")
    agent = CharacterAgent(deepseek.DeepSeekProvider(_settings()), History(), 12,
        situational_coordinator=Environment(SearchService(skill_provider=lambda: settings.external_search_provider)),
        runtime_settings=settings)
    await agent.handle_user_message("s", "Поищи новости Nvidia", persist_reply=False)
    assert not any(t.get("type") == "deepseek_web_search" for t in fake.completions.calls[0].get("tools", []))
    assert not any(t.get("function", {}).get("name") == "web_search" for t in agent._skills.tools())


@pytest.mark.anyio
async def test_answer_text_streams_before_final_citations(monkeypatch):
    release = asyncio.Event()
    class Stream:
        async def __aiter__(self):
            yield event_chunk("call_started")
            yield event_chunk("call_completed")
            yield _chunk("Ответ по источнику.")
            await release.wait()
            yield final_chunk()
    fake = FakeClient([Stream()])
    monkeypatch.setattr(deepseek, "_shared_client", lambda *_: fake)
    provider = deepseek.DeepSeekProvider(_settings())
    completed = []
    with builtin_web(True, lambda event: None, completed.append):
        stream = provider.stream([ChatMessage(role="user", content="Проверь новость")])
        assert await asyncio.wait_for(anext(stream), timeout=1) == "Ответ по источнику."
        assert not completed
        release.set()
        assert [text async for text in stream] == []
    assert completed[0]["citations"]


@pytest.mark.anyio
@pytest.mark.parametrize("text,enabled", [("Без интернета, ответь из знаний модели", True),
    ("Поищи новости Nvidia", False), ("Мой пароль: secret123, найди его", True)])
async def test_forbidden_disabled_and_private_turns_do_not_enable_web(monkeypatch, text, enabled):
    fake = FakeClient([_completion('{"reply":"Отвечаю без поиска.","emotion":"neutral","intent":"question"}')])
    monkeypatch.setattr(deepseek, "_shared_client", lambda *_: fake)
    agent = CharacterAgent(deepseek.DeepSeekProvider(_settings()), History(), 12,
        situational_coordinator=Environment(Lookup()), runtime_settings=RuntimeSettings(web_search_enabled=enabled))
    await agent.handle_user_message("s", text, persist_reply=False)
    assert not any(t.get("type") == "deepseek_web_search" for t in fake.completions.calls[0].get("tools", []))


@pytest.mark.anyio
async def test_native_error_has_no_fallback_or_duplicate_request(monkeypatch):
    fake = FakeClient([OpenAIError("upstream failed")])
    monkeypatch.setattr(deepseek, "_shared_client", lambda *_: fake)
    lookup = Lookup()
    agent = CharacterAgent(deepseek.DeepSeekProvider(_settings()), History(), 12,
        situational_coordinator=Environment(lookup))
    with pytest.raises(LLMProviderError):
        await agent.handle_user_message("s", "Поищи новости Nvidia", persist_reply=False)
    assert not lookup.calls and len(fake.completions.calls) == 1
    assert agent.last_web_search_metadata["status"] == "error"


@pytest.mark.anyio
@pytest.mark.parametrize("kind", ["error_chunk", "content_filter", "missing_final"])
async def test_stream_errors_are_not_reported_as_success(monkeypatch, kind):
    bad = NS(choices=[], error={"type": "api_error"}) if kind == "error_chunk" else _chunk(finish_reason="content_filter")
    chunks = [event_chunk("call_started"), bad] if kind != "missing_final" else [event_chunk("call_completed"), _chunk("Часть ответа.")]
    fake = FakeClient([FakeStream(chunks)])
    monkeypatch.setattr(deepseek, "_shared_client", lambda *_: fake)
    with builtin_web(True, lambda event: None, lambda result: None), pytest.raises(LLMProviderError):
        _ = [text async for text in deepseek.DeepSeekProvider(_settings()).stream([ChatMessage(role="user", content="Вопрос")])]
    assert len(fake.completions.calls) == 1


def test_signature_and_original_reply_survive_both_history_paths(tmp_path):
    store = TimelineStore(tmp_path / "history.sqlite3")
    store.init_db()
    metadata = web_metadata(STEPS, ANNOTATIONS, ANSWER)
    store.append_message(role="user", content="Прочитай ссылку", input_mode="text", session_id="s")
    store.append_message(role="assistant", content="Nvidia опубликовала заявление.", input_mode="text", session_id="s", metadata={"web_search": metadata})
    messages = store.get_recent_messages("s", 12)
    assert messages[-1].server_tool_calls == STEPS
    assert deepseek._request_messages(messages)[-1]["content"] == ANSWER
    material = store.context_material("Уточни первую строку", 12, session_id="s")
    turns, _ = ContextManager._group_timed_turns(material["recent"], annotate_all=False)
    assistant = next(m for turn in turns for m in turn if m.role == "assistant")
    assert assistant.server_tool_calls[-1]["calls"][0]["signature"] == "opaque-page-signature"


@pytest.mark.anyio
async def test_background_llm_calls_do_not_inherit_web_scope(monkeypatch):
    fake = FakeClient([_completion('{"reply":"ok"}')])
    monkeypatch.setattr(deepseek, "_shared_client", lambda *_: fake)
    assert current_web_call() is None
    await deepseek.DeepSeekProvider(_settings(), purpose="memory").generate([ChatMessage(role="user", content="Данные")])
    assert "tools" not in fake.completions.calls[0] and current_web_call() is None


@pytest.mark.anyio
async def test_builtin_web_stream_handles_per_delta_asyncio_tasks(monkeypatch):
    fake = FakeClient([
        FakeStream([event_chunk("call_started"), event_chunk("call_completed"), _chunk("Nvidia "), _chunk("ответила."), final_chunk()])
    ])
    monkeypatch.setattr(deepseek, "_shared_client", lambda *_: fake)
    agent = CharacterAgent(
        deepseek.DeepSeekProvider(_settings()),
        History(),
        12,
        situational_coordinator=Environment(Lookup()),
        runtime_settings=RuntimeSettings(),
    )
    iterator = agent.stream_user_message("s", "Поищи, что произошло с руководством Nvidia", persist_reply=False).__aiter__()
    parts = []
    while True:
        try:
            parts.append(await asyncio.create_task(anext(iterator)))
        except StopAsyncIteration:
            break
    assert "".join(parts) == "Nvidia ответила."
    assert agent.last_web_search_metadata["status"] == "ok"
    assert agent.last_web_search_metadata["citations"]
    assert current_web_call() is None


@pytest.mark.anyio
async def test_builtin_web_stream_early_close_in_different_task_reports_cancelled(monkeypatch):
    gate = asyncio.Event()

    class HangingStream:
        async def __aiter__(self):
            yield event_chunk("call_started")
            yield _chunk("Начало ответа.")
            await gate.wait()

    fake = FakeClient([HangingStream()])
    monkeypatch.setattr(deepseek, "_shared_client", lambda *_: fake)
    agent = CharacterAgent(
        deepseek.DeepSeekProvider(_settings()),
        History(),
        12,
        situational_coordinator=Environment(Lookup()),
        runtime_settings=RuntimeSettings(),
    )
    iterator = agent.stream_user_message("s", "Поищи, что произошло с руководством Nvidia", persist_reply=False).__aiter__()
    first = await asyncio.create_task(anext(iterator))
    assert "Начало" in first
    await asyncio.create_task(iterator.aclose())
    assert agent.last_web_search_metadata["status"] == "cancelled"
    assert current_web_call() is None


@pytest.mark.anyio
async def test_skill_model_stream_with_task_reasoning_handles_per_delta_asyncio_tasks(monkeypatch):
    from apps.backend.app.llm.base import ChatMessage, current_llm_call_purpose

    seen_purposes = []

    class RecordingStream:
        async def __aiter__(self):
            seen_purposes.append(current_llm_call_purpose())
            yield event_chunk("call_started")
            yield event_chunk("call_completed")
            seen_purposes.append(current_llm_call_purpose())
            yield _chunk("Ок.")
            yield final_chunk()

    fake = FakeClient([RecordingStream()])
    monkeypatch.setattr(deepseek, "_shared_client", lambda *_: fake)
    agent = CharacterAgent(
        deepseek.DeepSeekProvider(_settings()),
        History(),
        12,
        situational_coordinator=Environment(Lookup()),
        runtime_settings=RuntimeSettings(),
    )
    agent._task_reasoning = True
    agent._search_user_text = "А дальше?"
    iterator = agent._skill_model_stream([ChatMessage(role="user", content="А дальше?")]).__aiter__()
    parts = []
    while True:
        assert current_llm_call_purpose() is None
        assert current_web_call() is None
        try:
            parts.append(await asyncio.create_task(anext(iterator)))
        except StopAsyncIteration:
            break
    assert "".join(parts) == "Ок."
    assert seen_purposes == ["chat_task", "chat_task"]
    assert agent.last_web_search_metadata["status"] == "ok"
    assert current_llm_call_purpose() is None
    assert current_web_call() is None
