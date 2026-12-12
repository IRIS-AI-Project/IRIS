"""Regression tests for voice, KV-prefix, tool-gating, and adjudicator latency optimizations."""

from __future__ import annotations

import asyncio
import json
from types import SimpleNamespace

import pytest
from pydantic import BaseModel

from apps.backend.app.agents.character.agent import CharacterAgent
from apps.backend.app.context.manager import ContextManager
from apps.backend.app.conversation.adjudicator import StructuredConversationAdjudicator
from apps.backend.app.conversation.decision import ConversationDecisionEngine
from apps.backend.app.conversation.participation import ConversationFloor
from apps.backend.app.conversation.schemas import (
    ConversationAction,
    ConversationDecision,
    DecisionReason,
    EventAppraisal,
)
from apps.backend.app.llm.base import ChatMessage, LLMProvider, LLMResponse
from apps.backend.app.runtime.settings import RuntimeSettings
from apps.backend.app.skills.runtime import Skill
from apps.backend.app.skills.text_editor import TextEditor
from apps.backend.app.storage.timeline import TimelineStore
from apps.backend.app.voice.audio import Pcm16Audio
from apps.backend.app.voice.gigaam_onnx import GigaAMOnnxSTTProvider, LiveGigaAMTranscription
from apps.backend.app.voice.input import SileroVadProvider, VoiceInputSessionManager
from apps.backend.app.voice.providers import STTResult
from tests.test_search_recovery import History, ReplayLLM


class _EmptyArgs(BaseModel):
    query: str = ""


@pytest.mark.anyio
async def test_text_editor_voice_intent_skips_casual_utterances_and_keeps_edit_cues() -> None:
    calls: list[dict] = []

    class _Provider(LLMProvider):
        async def generate(self, messages):
            calls.append(json.loads(messages[-1].content))
            return LLMResponse(
                content=json.dumps({"source": "selection", "instruction": "Перепиши короче.", "example": ""}),
                model="fixture",
            )

    settings = RuntimeSettings(text_editor_enabled=True)
    editor = TextEditor(settings, lambda: _Provider())

    casual = await editor.classify_intent("Слушай, а какая завтра погода в Москве?", followup_only=False)
    assert casual is None
    assert calls == []

    edit = await editor.classify_intent("Ирис, перепиши этот текст короче", followup_only=False)
    assert edit is not None
    assert edit.instruction == "Перепиши короче."
    assert len(calls) == 1


def test_group_decision_accepts_clear_mid_and_end_vocatives_without_false_positives() -> None:
    engine = ConversationDecisionEngine()
    assert engine.is_explicit_iris_address("Подскажи, Ирис, что делать") is True
    assert engine.is_explicit_iris_address("Как дела, Ирис?") is True
    assert engine.is_explicit_iris_address("Привет, Ирис.") is True
    assert engine.is_explicit_iris_address("Олег, спроси у Ирис") is False
    assert engine.is_explicit_iris_address("Он сказал «привет, Ирис»") is False
    assert engine.is_explicit_iris_address("Вчера с Ирис обсуждали") is False


@pytest.mark.anyio
async def test_adjudicator_compacts_group_context_without_mutating_conversation_floor() -> None:
    sent_payloads: list[dict] = []

    class _Provider(LLMProvider):
        async def generate(self, messages):
            sent_payloads.append(json.loads(messages[-1].content))
            return LLMResponse(
                model="fixture",
                content=json.dumps({
                    "version": 1,
                    "decision": {
                        "action": "respond", "reason": "invited", "confidence": 0.9,
                        "addressedness": 1.0, "relevance": 0.9, "significance": 0.7,
                    },
                    "appraisal": {"event_kind": "neutral", "confidence": 0.9, "intensity": 0.3},
                    "dialogue_style": {"mode": "clean"},
                }),
            )

    floor = ConversationFloor()
    for index in range(20):
        floor.remember(f"ход-{index} " + ("текст " * 40), f"m-{index}", now=float(index + 1), kind="banter")
    original_turns = floor.recent(now=25.0)
    assert len(original_turns) == 20

    adjudicator = StructuredConversationAdjudicator(_Provider())
    await adjudicator.adjudicate(
        "Ирис, как думаешь?",
        fallback_decision=ConversationDecision(
            action=ConversationAction.RESPOND,
            reason=DecisionReason.INVITED,
            confidence=0.8,
            addressedness=1.0,
            relevance=0.9,
            significance=0.5,
        ),
        fallback_appraisal=EventAppraisal(event_kind="neutral", confidence=0.8),
        cause_message_id="m-20",
        speaker_role="human",
        group_context={"recent_turns": floor.recent(now=25.0)},
    )

    recent_sent = sent_payloads[0]["group_context"]["recent_turns"]
    assert 4 <= len(recent_sent) <= 12
    assert sum(len(str(turn.get("text") or "")) for turn in recent_sent) <= 2800
    assert recent_sent[-1]["id"] == "m-19"
    assert len(floor.recent(now=25.0)) == 20


@pytest.mark.anyio
async def test_character_agent_conversation_tools_preserve_custom_skills_and_omit_idle_body() -> None:
    async def _noop(_args: _EmptyArgs) -> dict[str, str]:
        return {"ok": "yes"}

    custom_skill = Skill(
        name="local_reference",
        description="Read local reference file.",
        arguments=_EmptyArgs,
        execute=_noop,
        available=lambda: True,
    )
    avatar_service = SimpleNamespace(
        available=lambda: True,
        perform_body_action=lambda *_args, **_kwargs: None,
        status=lambda *_args, **_kwargs: {},
    )
    agent = CharacterAgent(
        ReplayLLM(['{"reply":"Окей.","emotion":"neutral","intent":"casual_chat"}']),
        History(),
        history_limit=10,
        skills=(custom_skill,),
        avatar_service=avatar_service,
    )

    agent._prepare_turn("s1", "Привет, как настроение?", "voice")
    casual_tools = [tool["function"]["name"] for tool in agent._conversation_tools()]
    assert "local_reference" in casual_tools
    assert "avatar_body" not in casual_tools

    agent._prepare_turn("s1", "Подними левую руку, пожалуйста!", "voice")
    body_tools = [tool["function"]["name"] for tool in agent._conversation_tools()]
    assert "local_reference" in body_tools
    assert "avatar_body" in body_tools

    # Follow-up right after a body-context exchange keeps avatar_body in bridge context.
    agent._prepare_turn("s1", "Ну вот так", "voice")
    agent._bridge_context = [ChatMessage(role="user", content="Подними руку выше")]
    bridged_tools = [tool["function"]["name"] for tool in agent._conversation_tools()]
    assert "avatar_body" in bridged_tools


def test_context_manager_places_temporal_message_after_recent_turns_for_kv_cache(tmp_path) -> None:
    store = TimelineStore(tmp_path / "timeline.sqlite3")
    store.init_db()
    store.append_message(
        role="user",
        content="Вчера пили кофе в кафе",
        input_mode="voice",
        session_id="s1",
        created_at="2026-11-14T12:00:00+00:00",
    )
    store.append_message(
        role="assistant",
        content="Ага, латте.",
        input_mode="voice",
        session_id="s1",
        created_at="2026-11-14T12:01:00+00:00",
    )
    store.append_message(role="user", content="Привет сейчас", input_mode="voice", session_id="s1")

    built = ContextManager(store, recent_turns=8).build("Что я вчера пил?", session_id="s1")
    turn_indices = [idx for idx, msg in enumerate(built.messages) if msg.role in {"user", "assistant"}]
    temporal_indices = [
        idx for idx, msg in enumerate(built.messages)
        if msg.role == "system" and "Контекст недавнего прошлого разговора" in msg.content
    ]
    assert turn_indices and temporal_indices
    assert max(turn_indices) < min(temporal_indices)


@pytest.mark.anyio
async def test_truthful_search_stream_flushes_safe_clauses_early_and_blocks_split_search_lie() -> None:
    agent = CharacterAgent(
        ReplayLLM(['{"reply":"Окей.","emotion":"neutral","intent":"casual_chat"}']),
        History(),
        history_limit=10,
    )
    agent._search_performed = False
    agent._retrieval_sources = ()
    agent._web_reference_context = ""

    async def _safe_clauses():
        yield "Окей, понял тебя, "
        yield "это вполне рабочий вариант, "
        yield "давай сделаем так."

    emitted = [delta async for delta in agent._truthful_search_stream(_safe_clauses())]
    assert len(emitted) == 2
    assert emitted[0] == "Окей, понял тебя, это вполне рабочий вариант, "
    assert emitted[1] == "давай сделаем так."

    async def _split_lie():
        yield "Кстати, я уже по"
        yield "гуглила этот вопрос."

    guarded = "".join([delta async for delta in agent._truthful_search_stream(_split_lie())])
    assert "гугл" not in guarded.lower()
    assert "поиск не выполнялся" in guarded.lower()


def test_silero_vad_prefers_onnx_without_eval_and_falls_back_on_error() -> None:
    class _OnnxStub:
        def __call__(self, tensor, sample_rate):
            return tensor

    requested: list[bool] = []
    provider = object.__new__(SileroVadProvider)
    provider._package_loader = lambda *, onnx: requested.append(onnx) or _OnnxStub()
    model = provider._load_package_model()
    assert isinstance(model, _OnnxStub)
    assert requested == [True]

    fallback_requests: list[bool] = []

    class _JitStub:
        def __init__(self) -> None:
            self.eval_called = False

        def eval(self) -> None:
            self.eval_called = True

    def _fail_onnx(*, onnx: bool):
        fallback_requests.append(onnx)
        if onnx:
            raise RuntimeError("ort unavailable")
        return _JitStub()

    provider._package_loader = _fail_onnx
    jit_model = provider._load_package_model()
    assert isinstance(jit_model, _JitStub) and jit_model.eval_called
    assert fallback_requests == [True, False]


@pytest.mark.anyio
async def test_live_stt_speculate_reuses_exact_snapshot_and_discards_stale_audio(monkeypatch, tmp_path) -> None:
    calls: list[bytes] = []
    provider = GigaAMOnnxSTTProvider("v3_rnnt", "cpu", tmp_path)

    async def _fake_transcribe(audio: Pcm16Audio, language: str = "ru") -> STTResult:
        calls.append(audio.data)
        await asyncio.sleep(0)
        return STTResult(text=f"текст-{len(audio.data)}", language=language, duration_ms=10, provider="gigaam_onnx", model="v3_rnnt")

    monkeypatch.setattr(provider, "transcribe_chunk", _fake_transcribe)

    sample = b"\x01\x00" * 16_000
    stream = LiveGigaAMTranscription(provider)
    stream.speculate(sample, "ru")
    await asyncio.sleep(0.02)

    reused = await stream.finish(Pcm16Audio(sample), "ru")
    assert reused.text == f"текст-{len(sample)}"
    assert stream.reused_chunks == 1
    assert len(calls) == 1

    altered = sample + (b"\x02\x00" * 8_000)
    recomputed = await stream.finish(Pcm16Audio(altered), "ru")
    assert recomputed.text == f"текст-{len(altered)}"
    assert stream.reused_chunks == 0
    assert len(calls) == 2
    await stream.close()


@pytest.mark.anyio
async def test_force_endpoint_triggers_speculate_during_long_wait() -> None:
    events: list[tuple[str, object]] = []

    class _Socket:
        async def send_json(self, payload: dict) -> None:
            events.append(("send", payload["type"]))

    class _LiveStt:
        def speculate(self, audio_bytes: bytes, language: str = "ru") -> None:
            events.append(("speculate", (len(audio_bytes), language)))

        async def close(self) -> None:
            events.append(("close", None))

    async def _on_utterance(_session_id, audio, language, _conn) -> None:
        events.append(("deliver", (len(audio.data), language)))

    manager = VoiceInputSessionManager(
        SimpleNamespace(transcribe_pcm16=True),
        _on_utterance,
    )
    await manager.register("s", _Socket())
    session = manager._sessions["s"]
    session.language = "ru"
    session.live_stt = _LiveStt()
    session.pending_candidate_id = 1

    sample = b"\x01\x00" * 4_000
    await manager._force_endpoint(session, session.connection, sample, session.connection.generation, 1, 0.45)

    order = [kind for kind, _ in events]
    assert "speculate" in order and "deliver" in order
    assert order.index("speculate") < order.index("deliver")
    assert ("speculate", (len(sample), "ru")) in events
    assert ("close", None) in events
