"""Cost controls preserve search autonomy and isolate background model calls."""
import asyncio

import pytest

from apps.backend.app.llm.base import ChatMessage, llm_call_purpose
from apps.backend.app.llm.providers import deepseek
from apps.backend.app.llm.web_search import WEB_RULE, builtin_web, current_web_call
from tests.test_deepseek_provider import FakeClient, FakeStream, _chunk, _completion, _settings


@pytest.mark.parametrize("live", [False, True])
@pytest.mark.parametrize("purpose", ["memory", "reflection", "adjudication", "text_editor", "coding"])
@pytest.mark.parametrize("parent_purpose", ["chat_live", "chat_task"])
def test_background_fork_cannot_inherit_conversational_search(monkeypatch, live, purpose, parent_purpose):
    response = FakeStream([_chunk("ok"), _chunk(finish_reason="stop")]) if live else _completion('{"reply":"ok"}')
    fake = FakeClient([response])
    monkeypatch.setattr(deepseek, "_shared_client", lambda *_: fake)
    provider = deepseek.DeepSeekProvider(_settings()).fork_for_purpose(purpose)
    events, completed = [], []

    async def background():
        # A task created inside the scope inherits its ContextVar even after
        # the parent exits it. This is the actual background-job failure mode.
        await asyncio.sleep(0)
        assert current_web_call() is not None
        messages = [ChatMessage(role="user", content="Данные для фоновой обработки")]
        if live:
            return [part async for part in provider.stream(messages)]
        return await provider.generate(messages)

    async def run():
        with llm_call_purpose(parent_purpose), builtin_web(True, events.append, completed.append):
            task = asyncio.create_task(background())
        await task
        assert current_web_call() is None

    asyncio.run(run())
    request = fake.completions.calls[0]
    assert "tools" not in request
    assert len(request["messages"]) == 1
    assert not events and not completed
    assert provider.last_response.purpose == purpose
    assert request["extra_body"]["thinking"]["type"] == ("enabled" if purpose == "coding" else "disabled")


def test_web_policy_is_stable_before_changing_history_and_preserves_page_signatures():
    steps = [{"index": 0, "calls": [{"type": "deepseek_read_url", "kind": "read_link",
        "signature": "opaque-original", "page": {"url": "https://example.com"}}]}]
    original = [ChatMessage(role="system", content="Stable persona"),
        ChatMessage(role="system", content="Changing continuity A"),
        ChatMessage(role="user", content="Прочитай страницу"),
        ChatMessage(role="assistant", content="Visible reply", provider_content="Original reply",
                    server_tool_calls=steps), ChatMessage(role="user", content="А первая строка?")]
    revised = [*original[:1], ChatMessage(role="system", content="Changing continuity B"), *original[2:]]
    with builtin_web(True, lambda _: None, lambda _: None):
        first, tools, scope = deepseek._web_request(original, None, purpose="chat_live")
        second, _, _ = deepseek._web_request(revised, None, purpose="chat_live")
    assert first[:2] == second[:2]
    assert first[1]["content"] == WEB_RULE
    assert first[2] != second[2]
    assert first[-1]["content"].startswith("Текущая дата UTC:")
    assistant = next(m for m in first if m["role"] == "assistant")
    assert assistant["server_tool_calls"] == steps
    assert assistant["content"] == "Original reply"
    assert original[1].content == "Changing continuity A"
    assert scope is not None
    assert [t["type"] for t in tools] == ["deepseek_web_search", "deepseek_read_url"]


@pytest.mark.parametrize("purpose", ["chat_json", "chat_live", "chat_task"])
def test_conversational_profiles_keep_both_server_tools(purpose):
    with builtin_web(True, lambda _: None, lambda _: None):
        payload, tools, scope = deepseek._web_request(
            [ChatMessage(role="user", content="Проверь первоисточники и сравни версии")], None, purpose=purpose)
    assert scope is not None
    assert {tool["type"] for tool in tools} == {"deepseek_web_search", "deepseek_read_url"}
    assert payload[-2]["role"] == "user"


def test_explicit_memory_repair_keeps_its_own_profile():
    provider = deepseek.DeepSeekProvider(_settings(), purpose="memory")
    with llm_call_purpose("memory_repair"):
        assert provider._profile(stream=False).purpose == "memory_repair"


def test_usage_audit_is_read_only_and_separates_calls_from_saved_replies(tmp_path):
    import json
    import sqlite3
    from datetime import datetime
    from scripts.analyze_llm_usage import analyze

    path = tmp_path / "audit.sqlite3"
    since = datetime.fromisoformat("2026-11-16T00:00:00+03:00")
    until = datetime.fromisoformat("2026-11-17T00:00:00+03:00")
    with sqlite3.connect(path) as connection:
        connection.executescript("""
            CREATE TABLE llm_telemetry_records(timestamp REAL, purpose TEXT, prompt INTEGER,
                completion INTEGER, cache_hit INTEGER, cache_miss INTEGER, status TEXT);
            CREATE TABLE conversation_messages(created_at TEXT, role TEXT, metadata_json TEXT);
        """)
        connection.executemany("INSERT INTO llm_telemetry_records VALUES (?, ?, ?, ?, ?, ?, ?)", [
            (since.timestamp(), "chat_live", 100, 10, 40, 60, "success"),
            (since.timestamp(), "memory", 50, 5, 10, 40, "success"),
            (until.timestamp(), "chat_live", 900, 90, 0, 900, "success"),
        ])
        connection.execute("INSERT INTO conversation_messages VALUES (?, 'assistant', ?)",
            (since.isoformat(), json.dumps({"tokens": {"prompt_tokens": 100, "completion_tokens": 10,
                "prompt_cache_hit_tokens": 40, "prompt_cache_miss_tokens": 60},
                "web_search": {"attempts": [{"status": "ok"}], "tool_usage": {"tool_search": 2}}})))
    before = path.read_bytes()
    report = analyze(path, since, until)
    assert path.read_bytes() == before
    assert report["telemetry"]["total"] == 165
    assert report["telemetry"]["calls"] == 2
    assert report["persisted_replies"]["with_search"]["total"] == 110
    assert report["native_search"] == {"replies": 1, "queries": 2, "max_queries_per_reply": 2}
    assert "memory" in report["by_purpose"]
