import asyncio
import contextlib
import contextvars
import io
import logging
import re
import time
import wave
from dataclasses import dataclass, field
from collections.abc import Awaitable, Callable
from typing import TYPE_CHECKING, Any
from uuid import uuid4

from fastapi import WebSocket, WebSocketDisconnect

from apps.backend.app.agents.character.agent import CharacterAgent
from apps.backend.app.agents.character.protocol import metadata_frame
from apps.backend.app.schemas.character import Emotion, Gesture, Intent
from apps.backend.app.voice.providers import (
    TTSProvider,
    TTSRequest,
    _minimum_tts_duration_seconds,
)
from apps.backend.app.voice.text import FencedCodeFilter, TextChunker, TextNormalizer
from apps.backend.app.voice.directives import (
    AvatarDirective, LiveDirectiveParser, clean_live_reply, make_live_directive_expressive,
    infer_animation_directive,
)
from apps.backend.app.voice.delivery import (
    LiveVoiceDirectiveParser,
    MAX_SPEECH_TEMPO,
    MIN_SPEECH_TEMPO,
    SpeechEmphasis,
    SpeechPace,
    SpeechSegment,
    VoiceDirective,
    coerce_speech_pace,
    make_speech_segment,
)
from apps.backend.app.voice.style import VoiceStyle, coerce_voice_style, resolve_voice_style
from apps.backend.app.voice.latency import VoiceLatencyTrace, current_voice_trace, latency_mark, latency_span
from apps.backend.app.avatar.schemas import StreamMotionCuePayload

logger = logging.getLogger(__name__)
if TYPE_CHECKING:
    from apps.backend.app.conversation.behavior import BehaviorGuide
TextCompletedHandler = Callable[[str, str, int, str], Awaitable[None]]
AssistantTerminalHandler = Callable[[str], Awaitable[None]]


@dataclass
class VoiceConnection:
    websocket: WebSocket
    lock: asyncio.Lock = field(default_factory=asyncio.Lock)

    async def json(self, payload: dict[str, Any]) -> None:
        async with self.lock:
            await self.websocket.send_json(payload)

    async def segment(self, started: dict[str, Any], audio: bytes, finished: dict[str, Any]) -> None:
        async with self.lock:
            await self.websocket.send_json(started)
            await self.websocket.send_bytes(audio)
            await self.websocket.send_json(finished)


@dataclass
class UtteranceContext:
    session_id: str
    utterance_id: str
    generation: int = 0
    task: asyncio.Task | None = None
    cancelled: bool = False
    audio_started: bool = False
    text_completed: bool = False
    voice_style: VoiceStyle = VoiceStyle.AUTO
    base_pace: SpeechPace = SpeechPace.NORMAL
    playback_rate: float = 1.0
    voice: str = ""
    started_at: float = field(default_factory=time.perf_counter)
    tracks_end_of_speech: bool = False
    uses_voice_models: bool = True
    avatar_segment_texts: dict[int, str] = field(default_factory=dict)
    owner_is_current: Callable[[], bool] | None = None
    latency_trace: VoiceLatencyTrace | None = None
    playback_owner: str | None = None
    playback_recorded: bool = False
    playback_muted: bool | None = None
    audio_paused: bool = False
    audio_task: asyncio.Task | None = None
    avatar_start_task: asyncio.Task | None = None
    notification: bool = False


@dataclass
class TTSJob:
    index: int
    segment: SpeechSegment
    queue: asyncio.Queue
    task: asyncio.Task


class VoiceSessionManager:
    _FINAL_PUNCTUATION_RE = re.compile(r"[.!?…]$")
    _SOFT_PAUSE_RE = re.compile(r"\s*[,;:—–]+\s*|\s+-\s+")
    _SPACE_RE = re.compile(r"\s+")

    def __init__(
        self,
        tts_provider: TTSProvider,
        queue_size: int = 3,
        tts_timeout: float = 20,
        retry_count: int = 0,
        idle_flush_ms: int = 500,
        first_idle_flush_ms: int | None = None,
        next_idle_flush_ms: int | None = None,
        first_segment_chars: int = 40,
        next_segment_chars: int = 75,
        max_segment_chars: int = 110,
        max_segment_words: int = 18,
        safe_segment_words: int | None = None,
        tts_concurrency_mode: str = "1",
        tts_concurrency_min: int = 1,
        tts_concurrency_max: int = 2,
        avatar_service=None,
        event_publisher=None,
        character_state_service=None,
    ) -> None:
        self._tts_provider = tts_provider
        self.game_mode_paused = False
        self._queue_size = queue_size
        self._tts_timeout = tts_timeout
        self._retry_count = retry_count
        self._first_idle_flush_seconds = (
            first_idle_flush_ms if first_idle_flush_ms is not None else idle_flush_ms
        ) / 1000
        self._next_idle_flush_seconds = (
            next_idle_flush_ms if next_idle_flush_ms is not None else idle_flush_ms
        ) / 1000
        self._chunker_options = {
            "first_target": first_segment_chars,
            "next_target": next_segment_chars,
            "max_chars": max_segment_chars,
            "max_words": max_segment_words,
        }
        self._safe_segment_words = safe_segment_words if safe_segment_words and safe_segment_words > 0 else None
        self._tts_concurrency = self._resolve_tts_concurrency(
            tts_concurrency_mode,
            tts_concurrency_min,
            tts_concurrency_max,
        )
        self._tts_semaphore = asyncio.Semaphore(self._tts_concurrency)
        self._connections: dict[str, VoiceConnection] = {}
        self._connection_events: dict[str, asyncio.Event] = {}
        self._active: dict[str, UtteranceContext] = {}
        self._playback_pending: dict[str, UtteranceContext] = {}
        self.models_available = lambda: True
        self._known_reply_tasks: set[asyncio.Task] = set()
        self._avatar_playback: dict[str, UtteranceContext] = {}
        self._latency_contexts: dict[str, UtteranceContext] = {}
        self._avatar_service = avatar_service
        self._event_publisher = event_publisher
        self._character_state_service = character_state_service
        self._text_completed_handler: TextCompletedHandler | None = None

    def _provider_name_for_voice(self, voice: str | None = None) -> str:
        meta_reader = getattr(self._tts_provider, "metadata_for_voice", None)
        if callable(meta_reader):
            meta = meta_reader(voice)
            if isinstance(meta, dict) and meta.get("provider"):
                return str(meta["provider"])
        resolver = getattr(self._tts_provider, "provider_for_voice", None)
        provider = resolver(voice) if callable(resolver) else self._tts_provider
        return getattr(
            provider,
            "name",
            provider.__class__.__name__.removesuffix("Provider").lower(),
        )

    def _sample_rate_for_voice(self, voice: str | None = None) -> int:
        reader = getattr(self._tts_provider, "sample_rate_for_voice", None)
        if callable(reader):
            return int(reader(voice))
        resolver = getattr(self._tts_provider, "provider_for_voice", None)
        provider = resolver(voice) if callable(resolver) else self._tts_provider
        return int(getattr(provider, "sample_rate", 24000))

    def _live_streaming_profile_for_voice(self, voice: str | None = None) -> dict[str, Any] | None:
        checker = getattr(self._tts_provider, "supports_native_streaming", None)
        if not (callable(checker) and checker(voice)):
            return None
        profile_reader = getattr(self._tts_provider, "live_streaming_profile", None)
        profile = profile_reader(voice) if callable(profile_reader) else None
        return dict(profile) if isinstance(profile, dict) else {"native_streaming": True}

    def _make_live_chunker(self, profile: dict[str, Any] | None) -> TextChunker:
        if not profile:
            return TextChunker(**self._chunker_options)
        return TextChunker(
            first_target=int(profile.get("first_segment_chars", 180)),
            next_target=int(profile.get("next_segment_chars", 240)),
            max_chars=int(profile.get("max_segment_chars", 320)),
            max_words=int(profile.get("max_segment_words", 52)),
            cohesive_min_chars=int(profile.get("cohesive_min_chars", 110)),
            first_cohesive_min_chars=profile.get("first_cohesive_min_chars"),
        )

    def _build_spoken_segment(
        self,
        text: str,
        *,
        sequence: int,
        context: UtteranceContext,
        directive: VoiceDirective | None,
        forced_clause_split: bool,
        profile: dict[str, Any] | None,
        fallback_emotion: str | None = None,
        fallback_intensity: float | None = None,
    ) -> SpeechSegment:
        segment = make_speech_segment(
            text,
            sequence=sequence,
            base_pace=context.base_pace,
            directive=directive,
            forced_clause_split=forced_clause_split,
        )
        effective_emotion = segment.emotion or fallback_emotion
        effective_intensity = (
            segment.emotion_intensity if segment.emotion_intensity is not None else fallback_intensity
        )
        if profile and profile.get("preserve_uniform_tempo", True):
            return SpeechSegment(
                text=segment.text,
                pace=SpeechPace.NORMAL,
                tempo=max(MIN_SPEECH_TEMPO, min(MAX_SPEECH_TEMPO, context.playback_rate)),
                emphasis=SpeechEmphasis.NONE,
                pause_before_ms=segment.pause_before_ms,
                pause_after_ms=segment.pause_after_ms,
                sequence=segment.sequence,
                motion_gesture=segment.motion_gesture,
                emotion=effective_emotion,
                emotion_intensity=effective_intensity,
            )
        return SpeechSegment(
            text=segment.text,
            pace=segment.pace,
            tempo=max(MIN_SPEECH_TEMPO, min(MAX_SPEECH_TEMPO, segment.tempo * context.playback_rate)),
            emphasis=segment.emphasis,
            pause_before_ms=segment.pause_before_ms,
            pause_after_ms=segment.pause_after_ms,
            sequence=segment.sequence,
            motion_gesture=segment.motion_gesture,
            emotion=effective_emotion,
            emotion_intensity=effective_intensity,
        )

    def bind_avatar_service(self, avatar_service) -> None:
        self._avatar_service = avatar_service

    def bind_character_state_service(self, character_state_service) -> None:
        self._character_state_service = character_state_service

    def bind_text_completed_handler(
        self,
        handler: TextCompletedHandler | None,
    ) -> None:
        self._text_completed_handler = handler

    async def register(self, session_id: str, websocket: WebSocket) -> VoiceConnection:
        previous = self._connections.get(session_id)
        if previous is not None:
            with contextlib.suppress(Exception):
                await previous.websocket.close(code=1000)
        connection = VoiceConnection(websocket)
        self._connections[session_id] = connection
        self._connection_events.setdefault(session_id, asyncio.Event()).set()
        return connection

    async def unregister(self, session_id: str, connection: VoiceConnection) -> None:
        if self._connections.get(session_id) is connection:
            for utterance_id, context in list(self._latency_contexts.items()):
                if context.session_id == session_id:
                    context.latency_trace.finish("disconnected")
                    self._latency_contexts.pop(utterance_id, None)
            self._connections.pop(session_id, None)
            self._connection_events.setdefault(session_id, asyncio.Event()).clear()
            await self.cancel(session_id, notify=False)
            self._playback_pending.pop(session_id, None)
            self._avatar_playback = {
                utterance_id: context
                for utterance_id, context in self._avatar_playback.items()
                if context.session_id != session_id
            }

    def connected(self, session_id: str) -> bool:
        return session_id in self._connections

    async def wait_for_connection(self, session_id: str, timeout: float = 2.0) -> bool:
        """Allow the output socket a short window to recover after a reset."""
        if self.connected(session_id):
            return True
        connected_event = self._connection_events.setdefault(session_id, asyncio.Event())
        try:
            await asyncio.wait_for(connected_event.wait(), timeout=max(0.0, timeout))
        except TimeoutError:
            return self.connected(session_id)
        return self.connected(session_id)

    async def close(self) -> None:
        """Cancel active utterances and close live sockets during app shutdown."""
        for session_id in list(self._active):
            await self.cancel(session_id, notify=False)
        for connection in list(self._connections.values()):
            with contextlib.suppress(Exception):
                await connection.websocket.close(code=1001)
        self._connections.clear()
        self._connection_events.clear()
        self._playback_pending.clear()
        self._avatar_playback.clear()
        for context in self._latency_contexts.values():
            context.latency_trace.finish("disconnected")
        self._latency_contexts.clear()

    def set_game_mode_paused(self, paused: bool) -> None:
        self.game_mode_paused = paused
        if paused:
            for context in (*self._active.values(), *self._playback_pending.values()):
                context.audio_paused = True

    async def pause_audio(self) -> None:
        # The same socket carries typed replies. Keep text generation and its
        # ownership intact while discarding speech for already accepted turns.
        contexts = {context.utterance_id: context for context in (*self._active.values(), *self._playback_pending.values())}
        tasks = set()
        for context in contexts.values():
            context.audio_paused = True
            for task in (context.audio_task, context.avatar_start_task):
                if task is not None and not task.done():
                    task.cancel()
                    tasks.add(task)
        if tasks:
            await asyncio.gather(*tasks, return_exceptions=True)
        for context in contexts.values():
            if context.notification:
                await self.cancel(context.session_id, context.utterance_id)
            if context.latency_trace is not None:
                context.latency_trace.finish("game_mode")
                self._latency_contexts.pop(context.utterance_id, None)
        self._playback_pending.clear()
        self._avatar_playback.clear()

    async def avatar_playback_segment_started(self, utterance_id: str, sequence: int) -> None:
        """Forward the renderer's real audio boundary to the browser subtitles."""
        context = self._avatar_playback.get(utterance_id)
        if context is None:
            return
        text = context.avatar_segment_texts.get(sequence)
        connection = self._connections.get(context.session_id)
        if connection is None or text is None:
            return
        await connection.json({
            **self._event(context, segment_id=sequence, text=text),
            "type": "avatar.playback.segment.started",
        })

    async def avatar_playback_started(self, utterance_id: str) -> None:
        """Forward Unity's real stream start for legacy subtitle timing."""
        context = self._avatar_playback.get(utterance_id)
        if context is None:
            return
        self._record_playback_started(context, "unity")
        connection = self._connections.get(context.session_id)
        if connection is not None:
            await connection.json({
                **self._event(context),
                "type": "avatar.playback.started",
            })

    async def avatar_playback_finished(self, utterance_id: str) -> None:
        """Tell the browser when Unity has actually drained its audio queue."""
        context = self._avatar_playback.pop(utterance_id, None)
        if context is None:
            return
        if context.playback_owner in {None, "unity"} and context.latency_trace is not None:
            context.latency_trace.finish("completed")
            self._latency_contexts.pop(utterance_id, None)
        connection = self._connections.get(context.session_id)
        if connection is not None:
            await connection.json({
                **self._event(context),
                "type": "avatar.playback.finished",
            })

    async def avatar_playback_failed(self, utterance_id: str, reason: str | None) -> None:
        """Release browser playback state if the Unity audio queue fails."""
        context = self._avatar_playback.pop(utterance_id, None)
        if context is None:
            return
        if context.playback_owner in {None, "unity"} and context.latency_trace is not None:
            context.latency_trace.finish("error", reason="playback_failed")
            self._latency_contexts.pop(utterance_id, None)
        connection = self._connections.get(context.session_id)
        if connection is not None:
            await connection.json({
                **self._event(context, message=reason or "Avatar playback failed"),
                "type": "avatar.playback.failed",
            })

    def playback_started(self, session_id: str, utterance_id: str | None) -> None:
        """Record a software start acknowledgement, not an acoustic measurement."""
        context = self._playback_context(session_id, utterance_id)
        if context is not None:
            self._record_playback_started(context, "desktop_ui")

    def _playback_context(self, session_id: str, utterance_id: str | None) -> UtteranceContext | None:
        if utterance_id is not None and not isinstance(utterance_id, str):
            return None
        candidates = [self._active.get(session_id), self._playback_pending.get(session_id)]
        if utterance_id:
            candidates.append(self._avatar_playback.get(utterance_id))
            candidates.append(self._latency_contexts.get(utterance_id))
        for context in candidates:
            if (context is not None and context.session_id == session_id and not context.cancelled
                    and (utterance_id is None or context.utterance_id == utterance_id)
                    and (context.owner_is_current is None or context.owner_is_current())):
                return context
        return None

    def set_playback_owner(self, session_id: str, utterance_id: str | None, owner: str, muted: bool | None = None) -> None:
        if not isinstance(owner, str) or not isinstance(utterance_id, str):
            return
        context = self._playback_context(session_id, utterance_id)
        if (context is None or owner not in {"unity", "desktop_ui"} or context.playback_recorded
                or (context.latency_trace is not None and context.latency_trace.finished)):
            return
        context.playback_owner = owner
        context.playback_muted = muted if isinstance(muted, bool) else None
        if context.latency_trace is not None:
            context.latency_trace.mark("playback.owner", playback_owner=owner, muted=context.playback_muted)

    def playback_timing(self, session_id: str, utterance_id: str | None, payload: dict) -> None:
        context = self._playback_context(session_id, utterance_id)
        if (context is None or context.playback_owner == "unity" or context.latency_trace is None
                or context.latency_trace.finished):
            return
        stage = payload.get("stage")
        if not isinstance(stage, str) or stage not in {"decoded", "scheduled", "started"} or payload.get("segment_id") != 0:
            return
        fields = {key: value for key, value in payload.items()
                  if isinstance(value, (int, float)) and not isinstance(value, bool) and 0 <= value <= 120_000}
        context.latency_trace.once("playback.browser_" + stage, playback_owner="desktop_ui", **fields)

    def playback_finished(self, session_id: str, utterance_id: str | None) -> None:
        context = self._playback_context(session_id, utterance_id)
        if context is not None and context.playback_owner in {None, "desktop_ui"}:
            if context.latency_trace is not None:
                context.latency_trace.finish("completed")
            self._latency_contexts.pop(context.utterance_id, None)
            self._avatar_playback.pop(context.utterance_id, None)
            if self._playback_pending.get(session_id) is context:
                self._playback_pending.pop(session_id, None)

    def _record_playback_started(self, context: UtteranceContext, owner: str) -> None:
        if (
            not context.tracks_end_of_speech or context.cancelled or context.playback_recorded
            or (context.latency_trace is not None and context.latency_trace.finished)
            or (context.playback_owner is not None and context.playback_owner != owner)
            or (context.owner_is_current is not None and not context.owner_is_current())
        ):
            return
        context.playback_recorded = True
        context.playback_owner = owner
        self._playback_pending.pop(context.session_id, None)
        elapsed_ms = int((time.perf_counter() - context.started_at) * 1000)
        self._publish_latency(
            context,
            "voice.end_of_speech_to_playback",
            end_of_speech_to_playback_ms=elapsed_ms,
            playback_owner=owner,
            measurement="software_playback_ack",
            origin="server_vad_estimate",
            muted=context.playback_muted,
        )

    @property
    def busy(self) -> bool:
        return (any(ctx.uses_voice_models and ctx.task is not None and not ctx.task.done()
                    for ctx in self._active.values())
                or any(not task.done() for task in self._known_reply_tasks)
                or bool(self._playback_pending or self._avatar_playback))

    def active_utterance_id(self, session_id: str) -> str | None:
        context = self._active.get(session_id) or self._playback_pending.get(session_id)
        return context.utterance_id if context is not None else None

    async def start(
        self,
        *,
        session_id: str,
        utterance_id: str,
        transcript: str,
        language: str,
        voice: str,
        agent: CharacterAgent,
        input_mode: str = "voice",
        style_override: str | VoiceStyle = VoiceStyle.AUTO,
        generation: int = 0,
        source_message=None,
        state_context: str | None = None,
        presentation_cue: "BehaviorGuide | None" = None,
        persist_reply: bool | None = None,
        on_assistant_completed: AssistantTerminalHandler | None = None,
        on_assistant_interrupted: AssistantTerminalHandler | None = None,
        raw_transcript: str | None = None,
        transcript_corrections: tuple[dict[str, object], ...] = (),
        playback_rate: float = 1.0,
        pipeline_started_at: float | None = None,
        owner_is_current: Callable[[], bool] | None = None,
        response_mode: str = "normal",
        room_context: str | None = None,
        speak: bool = True,
    ) -> asyncio.Task[None]:
        if owner_is_current is not None and not owner_is_current():
            raise asyncio.CancelledError
        if not self.connected(session_id):
            raise RuntimeError("Voice WebSocket is not connected")
        await self.cancel(session_id)
        if owner_is_current is not None and not owner_is_current():
            raise asyncio.CancelledError
        speak = speak and self.models_available()
        self._playback_pending.pop(session_id, None)
        self._avatar_playback = {
            active_utterance_id: active_context
            for active_utterance_id, active_context in self._avatar_playback.items()
            if active_context.session_id != session_id
        }
        context = UtteranceContext(
            session_id,
            utterance_id,
            generation=generation,
            voice_style=coerce_voice_style(style_override),
            base_pace=self._pace_for_style(style_override),
            playback_rate=max(MIN_SPEECH_TEMPO, min(MAX_SPEECH_TEMPO, float(playback_rate))),
            voice=voice,
            started_at=pipeline_started_at or time.perf_counter(),
            tracks_end_of_speech=pipeline_started_at is not None,
            uses_voice_models=speak,
            owner_is_current=owner_is_current,
            latency_trace=current_voice_trace(),
            audio_paused=self.game_mode_paused,
        )
        if context.latency_trace is not None:
            context.latency_trace.bind(utterance_id)
            self._latency_contexts[utterance_id] = context
            while len(self._latency_contexts) > 120:
                self._latency_contexts.pop(next(iter(self._latency_contexts)))
        self._active[session_id] = context
        context.task = asyncio.create_task(
            self._run(
                context, transcript, language, voice, agent, input_mode, source_message, state_context, presentation_cue,
                persist_reply, on_assistant_completed, on_assistant_interrupted,
                raw_transcript, transcript_corrections, response_mode, room_context, speak,
            ),
            name=f"voice-{utterance_id}",
        )
        return context.task

    def enqueue_reply(
        self,
        *,
        session_id: str,
        reply: str,
        language: str,
        voice: str,
        style_override: str | VoiceStyle = VoiceStyle.AUTO,
        playback_rate: float = 1.0,
        intent: str = "casual_chat",
        emotion: str = "neutral",
        gesture: str = "auto",
        gesture_intensity: float = 1.0,
        only_if_idle: bool = False,
    ) -> str | None:
        """Send a known Iris reply through the normal live-output protocol.

        This is intentionally separate from ``start``: a durable system
        notification must not call an LLM, create another chat-history entry,
        or invoke the conversation state machine.  The browser still receives
        exactly the events used for an ordinary streamed DeepSeek reply.
        """
        text = reply.strip()
        if (self.game_mode_paused or not self.models_available() or not text or not self.connected(session_id)
                or (only_if_idle and self.active_utterance_id(session_id))):
            return None
        self._avatar_playback = {
            active_utterance_id: active_context
            for active_utterance_id, active_context in self._avatar_playback.items()
            if active_context.session_id != session_id
        }
        try:
            loop = asyncio.get_running_loop()
        except RuntimeError:
            logger.warning(
                "Cannot enqueue live reply without a running event loop: session_id=%s",
                session_id,
            )
            return None

        utterance_id = uuid4().hex
        context = UtteranceContext(
            session_id=session_id,
            utterance_id=utterance_id,
            voice_style=coerce_voice_style(style_override),
            base_pace=self._pace_for_style(style_override),
            playback_rate=max(MIN_SPEECH_TEMPO, min(MAX_SPEECH_TEMPO, float(playback_rate))),
            voice=voice,
            notification=True,
        )
        if only_if_idle:
            self._active[session_id] = context
        context.task = loop.create_task(
            self._run_known_reply(
                context,
                text,
                language,
                voice,
                intent=intent,
                emotion=emotion,
                gesture=gesture,
                gesture_intensity=gesture_intensity,
                only_if_idle=only_if_idle,
            ),
            name=f"voice-{utterance_id}",
        )
        self._known_reply_tasks.add(context.task)
        context.task.add_done_callback(self._known_reply_tasks.discard)
        return utterance_id

    async def cancel(self, session_id: str, utterance_id: str | None = None, notify: bool = True) -> None:
        for tracked_id, tracked in list(self._latency_contexts.items()):
            if tracked.session_id == session_id and (utterance_id is None or tracked_id == utterance_id):
                tracked.latency_trace.finish("cancelled")
                self._latency_contexts.pop(tracked_id, None)
        context = self._active.get(session_id) or self._playback_pending.get(session_id)
        if context is None or context.cancelled or (utterance_id and context.utterance_id != utterance_id):
            return
        context.cancelled = True
        self._avatar_playback.pop(context.utterance_id, None)
        if notify:
            connection = self._connections.get(session_id)
            if connection is not None:
                # The normal send guard blocks audio from a cancelled context.
                with contextlib.suppress(WebSocketDisconnect, OSError, RuntimeError):
                    await connection.json({**self._event(context), "type": "voice.utterance.cancelled"})
            if self._avatar_service is not None:
                await self._avatar_service.stop(
                    session_id=session_id, utterance_id=context.utterance_id
                )
        if context.task and not context.task.done() and context.task is not asyncio.current_task():
            context.task.cancel()
            with contextlib.suppress(asyncio.CancelledError):
                await context.task
        if self._active.get(session_id) is context:
            self._active.pop(session_id, None)
        if self._playback_pending.get(session_id) is context:
            self._playback_pending.pop(session_id, None)

    async def _run_known_reply(
        self,
        context: UtteranceContext,
        reply: str,
        language: str,
        voice: str,
        *,
        intent: str,
        emotion: str,
        gesture: str,
        gesture_intensity: float,
        only_if_idle: bool = False,
    ) -> None:
        """Stream a deterministic reply with the same websocket envelope as LLM output."""
        queue: asyncio.Queue[SpeechSegment | None] = asyncio.Queue(self._queue_size)
        worker: asyncio.Task | None = None
        try:
            # Match a normal incoming turn: the new response interrupts any
            # old voice, then becomes the sole active utterance for the session.
            if only_if_idle:
                if not self._is_active(context):
                    return
            else:
                await self.cancel(context.session_id)
            if self.game_mode_paused or context.audio_paused or not self.connected(context.session_id):
                return
            self._active[context.session_id] = context
            worker = asyncio.create_task(self._tts_worker(context, queue, language, voice))
            context.audio_task = worker

            await self._send(context, "voice.utterance.started")
            normalized_intent = Intent(intent).value
            directive = AvatarDirective(
                emotion=Emotion(emotion),
                gesture=Gesture(gesture).value,
                intensity=gesture_intensity,
            )
            frame = metadata_frame(
                intent=normalized_intent,
                emotion=directive.emotion.value,
                gesture=directive.gesture,
                intensity=directive.intensity,
            )
            if self._avatar_service is not None:
                if not self._is_active(context):
                    raise asyncio.CancelledError
                await self._avatar_service.stream_start(
                    session_id=context.session_id,
                    utterance_id=context.utterance_id,
                    intent=normalized_intent,
                )
                await self._avatar_service.stream_metadata(
                    session_id=context.session_id,
                    utterance_id=context.utterance_id,
                    emotion=directive.emotion.value if hasattr(directive.emotion, "value") else str(directive.emotion),
                    gesture=directive.gesture,
                    gesture_intensity=directive.intensity,
                    intensity=directive.intensity,
                )
                if not self._is_active(context):
                    await self._avatar_service.stop(
                        session_id=context.session_id,
                        utterance_id=context.utterance_id,
                    )
                    raise asyncio.CancelledError
            await self._send(
                context,
                "voice.metadata",
                metadata=frame,
                emotion=directive.emotion,
                gesture=directive.gesture,
                gesture_intensity=directive.intensity,
                intent=normalized_intent,
            )

            # A single delta is deliberate: it retains the ordinary live
            # channel while keeping the already-durable Coding Agent notice
            # from appearing twice in the chat when Events and WebSocket race.
            await self._send(context, "voice.text.delta", delta=reply)
            normalizer = TextNormalizer()
            streaming_profile = self._live_streaming_profile_for_voice(voice)
            chunker = self._make_live_chunker(streaming_profile)
            sequence = 0
            for raw_segment in [*chunker.feed(normalizer.normalize(reply, preserve_newlines=True)), *chunker.flush()]:
                text = normalizer.normalize(raw_segment)
                if not text:
                    continue
                segment = self._build_spoken_segment(
                    text,
                    sequence=sequence,
                    context=context,
                    directive=VoiceDirective(
                        gesture=directive.gesture if sequence == 0 else "none",
                        emotion=directive.emotion.value,
                        emotion_intensity=directive.intensity,
                    ),
                    forced_clause_split=text.rstrip().endswith((",", ";", ":")),
                    profile=streaming_profile,
                )
                if sequence == 0 and directive.gesture != "auto":
                    segment = SpeechSegment(
                        text=segment.text,
                        pace=segment.pace,
                        tempo=segment.tempo,
                        emphasis=segment.emphasis,
                        pause_before_ms=segment.pause_before_ms,
                        pause_after_ms=segment.pause_after_ms,
                        sequence=segment.sequence,
                        motion_gesture=directive.gesture,
                        emotion=directive.emotion.value,
                        emotion_intensity=directive.intensity,
                    )
                if sequence == 0:
                    self._publish_latency(
                        context,
                        "voice.first_speakable_segment",
                        first_speakable_segment_ms=int(
                            (time.perf_counter() - context.started_at) * 1000
                        ),
                        text_length=len(segment.text),
                    )
                await self._enqueue_tts_segment(
                    queue,
                    worker,
                    segment,
                    streaming_profile=streaming_profile,
                )
                sequence += 1
            await self._send(
                context,
                "voice.text.completed",
                reply=reply,
                memory_updates=[],
            )
            context.text_completed = True
            await self._enqueue(queue, worker, None)
            await worker
            latency_mark("generation.completed")
            if context.latency_trace is not None and not context.audio_started:
                context.latency_trace.finish("empty")
                self._latency_contexts.pop(context.utterance_id, None)
            await self._send(context, "voice.utterance.finished")
            if self._avatar_service is not None and self._is_active(context):
                await self._avatar_service.stream_end(
                    session_id=context.session_id,
                    utterance_id=context.utterance_id,
                )
        except asyncio.CancelledError:
            if worker is not None:
                worker.cancel()
                with contextlib.suppress(asyncio.CancelledError):
                    await worker
            raise
        except Exception as exc:
            if worker is not None:
                worker.cancel()
                with contextlib.suppress(asyncio.CancelledError, Exception):
                    await worker
            await self._send(
                context,
                "voice.error",
                code="provider_unavailable",
                message=str(exc),
            )
        finally:
            if self._active.get(context.session_id) is context:
                self._active.pop(context.session_id, None)

    async def _run(
        self,
        context: UtteranceContext,
        transcript: str,
        language: str,
        voice: str,
        agent: CharacterAgent,
        input_mode: str,
        source_message,
        state_context: str | None,
        presentation_cue: "BehaviorGuide | None",
        persist_reply: bool | None,
        on_assistant_completed: AssistantTerminalHandler | None,
        on_assistant_interrupted: AssistantTerminalHandler | None,
        raw_transcript: str | None,
        transcript_corrections: tuple[dict[str, object], ...],
        response_mode: str = "normal",
        room_context: str | None = None,
        speak: bool = True,
    ) -> None:
        started = time.perf_counter()
        speak = speak and not context.audio_paused and not self.game_mode_paused
        queue: asyncio.Queue[SpeechSegment | None] = asyncio.Queue(self._queue_size)
        worker = asyncio.create_task(self._tts_worker(context, queue, language, voice)) if speak else None
        context.audio_task = worker
        reply_parts: list[str] = []
        streaming_profile = self._live_streaming_profile_for_voice(voice) if speak else None
        chunker = self._make_live_chunker(streaming_profile)
        normalizer = TextNormalizer()
        code_filter = FencedCodeFilter()
        pending: asyncio.Task | None = None
        stream: Any = None
        stream_context: contextvars.Context | None = None
        first_delta_seen = False
        directive_parser = LiveDirectiveParser(user_text=transcript)
        voice_directive_parser = LiveVoiceDirectiveParser()
        directive_sent = False
        pending_voice_directive: VoiceDirective | None = None
        active_emotion: str | None = None
        active_emotion_intensity: float | None = None
        speech_sequence = 0
        avatar_start_task: asyncio.Task | None = None
        latest_applied_directive: AvatarDirective = AvatarDirective()

        async def ensure_avatar_stream_started() -> None:
            nonlocal avatar_start_task
            if avatar_start_task is None:
                return
            task = avatar_start_task
            avatar_start_task = None
            try:
                await task
            except asyncio.CancelledError:
                if not context.audio_paused or asyncio.current_task().cancelling():
                    raise

        async def apply_directive(directive: AvatarDirective) -> None:
            nonlocal directive_sent, latest_applied_directive, active_emotion, active_emotion_intensity, pending_voice_directive
            effective_gesture = directive.gesture
            effective_emotion = directive.emotion

            directive = AvatarDirective(
                emotion=effective_emotion,
                gesture=effective_gesture,
                intensity=directive.intensity,
            )
            latest_applied_directive = directive
            active_emotion = directive.emotion.value
            active_emotion_intensity = directive.intensity
            if pending_voice_directive is None and directive.gesture:
                pending_voice_directive = VoiceDirective(
                    gesture=directive.gesture,
                    emotion=directive.emotion.value,
                    emotion_intensity=directive.intensity,
                )
            # Pure neural authority: the AI model's directive is authoritative and unmodified.
            if not directive_sent:
                directive_sent = True
                context.voice_style = resolve_voice_style(
                    context.voice_style,
                    emotion=directive.emotion.value,
                    pace=presentation_cue.tts_pace if presentation_cue is not None else None,
                    emphasis=presentation_cue.tts_emphasis if presentation_cue is not None else 0.0,
                    intensity=directive.intensity,
                )
                if presentation_cue is not None:
                    context.base_pace = coerce_speech_pace(presentation_cue.tts_pace)
                await ensure_avatar_stream_started()
            frame = metadata_frame(
                intent=intent,
                emotion=directive.emotion.value,
                gesture=directive.gesture,
                intensity=directive.intensity,
            )
            if self._avatar_service is not None:
                if not self._is_active(context):
                    raise asyncio.CancelledError
                if speak and not context.audio_paused:
                    await self._avatar_service.stream_metadata(
                        session_id=context.session_id,
                        utterance_id=context.utterance_id,
                        emotion=directive.emotion.value,
                        gesture=directive.gesture,
                        gesture_intensity=directive.intensity,
                        intensity=directive.intensity,
                    )
                else:
                    await self._avatar_service.set_emotion(
                        session_id=context.session_id, emotion=directive.emotion.value, intensity=directive.intensity,
                    )
                    if directive.gesture not in {"none", "auto"}:
                        await self._avatar_service.gesture(
                            session_id=context.session_id, gesture=directive.gesture, intensity=directive.intensity,
                        )
                if not self._is_active(context):
                    await self._avatar_service.stop(
                        session_id=context.session_id,
                        utterance_id=context.utterance_id,
                    )
                    raise asyncio.CancelledError
            await self._send(
                context,
                "voice.metadata",
                metadata=frame,
                emotion=directive.emotion,
                gesture=directive.gesture,
                gesture_intensity=directive.intensity,
                intent=intent,
            )

        async def enqueue_spoken_segment(raw_segment: str) -> None:
            nonlocal pending_voice_directive, speech_sequence
            if worker is None or context.audio_paused:
                return
            segment_text = normalizer.normalize(raw_segment)
            if not segment_text:
                return
            paragraph_pause = "\n\n" in raw_segment
            segment = self._build_spoken_segment(
                segment_text,
                sequence=speech_sequence,
                context=context,
                directive=pending_voice_directive,
                forced_clause_split=segment_text.rstrip().endswith((",", ";", ":")),
                profile=streaming_profile,
                fallback_emotion=active_emotion,
                fallback_intensity=active_emotion_intensity,
            )
            if paragraph_pause:
                segment = SpeechSegment(
                    text=segment.text,
                    pace=segment.pace,
                    tempo=segment.tempo,
                    emphasis=segment.emphasis,
                    pause_before_ms=segment.pause_before_ms,
                    pause_after_ms=max(180, segment.pause_after_ms),
                    sequence=segment.sequence,
                    motion_gesture=segment.motion_gesture,
                    emotion=segment.emotion,
                    emotion_intensity=segment.emotion_intensity,
                )
            if speech_sequence == 0:
                self._publish_latency(
                    context,
                    "voice.first_speakable_segment",
                    first_speakable_segment_ms=int(
                        (time.perf_counter() - context.started_at) * 1000
                    ),
                    text_length=len(segment.text),
                )
            pending_voice_directive = None
            speech_sequence += 1
            try:
                await self._enqueue_tts_segment(queue, worker, segment, streaming_profile=streaming_profile)
            except asyncio.CancelledError:
                if not context.audio_paused or asyncio.current_task().cancelling():
                    raise

        async def consume_spoken(parts: list[str]) -> None:
            nonlocal pending_voice_directive
            for spoken in parts:
                if not spoken:
                    continue
                for item in voice_directive_parser.feed(spoken):
                    if isinstance(item, VoiceDirective):
                        min_directive_flush = int(streaming_profile.get("cohesive_min_chars", 110)) if streaming_profile else 0
                        if chunker.has_pending_text and (not streaming_profile or chunker.pending_text_length >= min_directive_flush):
                            for raw_segment in chunker.flush():
                                await enqueue_spoken_segment(raw_segment)
                        pending_voice_directive = item
                        if item.emotion is not None:
                            try:
                                parsed_emotion = Emotion(item.emotion)
                            except ValueError:
                                parsed_emotion = Emotion.NEUTRAL
                            await apply_directive(AvatarDirective(
                                emotion=parsed_emotion,
                                gesture=item.gesture,
                                intensity=item.emotion_intensity if item.emotion_intensity is not None else 1.0,
                            ))
                        continue
                    reply_parts.append(item)
                    await self._send(context, "voice.text.delta", delta=item)
                    for raw_segment in chunker.feed(code_filter.feed(item)):
                        await enqueue_spoken_segment(raw_segment)

        try:
            await self._send(context, "voice.utterance.started", audio_enabled=speak and not context.audio_paused)
            intent = agent.classify_intent(transcript)
            if self._avatar_service is not None and speak and not context.audio_paused:
                if not self._is_active(context):
                    raise asyncio.CancelledError
                # Avatar startup is independent of LLM preparation. Keep the
                # ordering guarantee by awaiting it before metadata, while
                # allowing its websocket round-trip to overlap first-token
                # latency.
                avatar_start_task = asyncio.create_task(
                    self._avatar_service.stream_start(
                        session_id=context.session_id,
                        utterance_id=context.utterance_id,
                        intent=intent,
                    ),
                    name=f"avatar-stream-start-{context.utterance_id}",
                )
                context.avatar_start_task = avatar_start_task
            async def clarification():
                yield "Это мне?" if language.startswith("ru") else "Was that for me?"

            if response_mode == "clarify":
                stream = clarification()
            elif response_mode == "contribution":
                stream = agent.stream_contribution(transcript, state_context or "")
            else:
                stream = agent.stream_user_message(
                    context.session_id,
                    transcript,
                    stored_reply_transform=clean_live_reply,
                    input_mode=input_mode,
                    source_message=source_message,
                    state_context=state_context,
                    room_context=room_context,
                    state_behavior=presentation_cue,
                    schedule_memory=source_message is None,
                    persist_reply=persist_reply,
                    raw_user_text=raw_transcript,
                    voice_corrections=transcript_corrections,
                )
            stream_context = contextvars.copy_context()
            iterator = stream.__aiter__()
            pending = asyncio.create_task(anext(iterator), context=stream_context)
            while True:
                if not self._is_active(context):
                    raise asyncio.CancelledError
                if streaming_profile is not None:
                    idle_timeout = max(0.5, float(streaming_profile.get("idle_flush_ms", 2500)) / 1000.0)
                else:
                    idle_timeout = (
                        self._next_idle_flush_seconds
                        if chunker.emitted
                        else self._first_idle_flush_seconds
                    )
                done, _ = await asyncio.wait({pending}, timeout=idle_timeout if speak and not context.audio_paused else None)
                if not done:
                    for raw_segment in chunker.flush_idle(allow_unpunctuated=streaming_profile is None):
                        await enqueue_spoken_segment(raw_segment)
                    continue
                try:
                    delta = pending.result()
                except StopAsyncIteration:
                    pending = None
                    break
                if not self._is_active(context):
                    raise asyncio.CancelledError
                if not first_delta_seen:
                    first_delta_seen = True
                    elapsed_ms = int((time.perf_counter() - started) * 1000)
                    logger.info(
                        "Live voice first LLM delta: session_id=%s utterance_id=%s llm_first_delta_ms=%s",
                        context.session_id,
                        context.utterance_id,
                        elapsed_ms,
                    )
                    self._publish_latency(context, "voice.llm_first_delta", llm_first_delta_ms=elapsed_ms)
                directive, spoken = directive_parser.feed(delta)
                if directive is not None:
                    await apply_directive(directive)
                await consume_spoken(spoken)
                pending = asyncio.create_task(anext(iterator), context=stream_context)
            directive, spoken = directive_parser.finish()
            if directive is not None:
                await apply_directive(directive)
            await consume_spoken(spoken)
            for item in voice_directive_parser.finish():
                if isinstance(item, VoiceDirective):
                    min_directive_flush = int(streaming_profile.get("cohesive_min_chars", 110)) if streaming_profile else 0
                    if chunker.has_pending_text and (not streaming_profile or chunker.pending_text_length >= min_directive_flush):
                        for raw_segment in chunker.flush():
                            await enqueue_spoken_segment(raw_segment)
                    pending_voice_directive = item
                    if item.emotion is not None:
                        try:
                            parsed_emotion = Emotion(item.emotion)
                        except ValueError:
                            parsed_emotion = Emotion.NEUTRAL
                        await apply_directive(AvatarDirective(
                            emotion=parsed_emotion,
                            gesture=item.gesture,
                            intensity=item.emotion_intensity if item.emotion_intensity is not None else 1.0,
                        ))
                elif item:
                    reply_parts.append(item)
                    await self._send(context, "voice.text.delta", delta=item)
                    for raw_segment in chunker.feed(code_filter.feed(item)):
                        await enqueue_spoken_segment(raw_segment)
            if not directive_sent:
                inferred = AvatarDirective()
                await apply_directive(inferred)
            for raw_segment in [*chunker.feed(code_filter.finish()), *chunker.flush()]:
                await enqueue_spoken_segment(raw_segment)
            completed_reply = re.sub(r"[ \t]+", " ", "".join(reply_parts)).strip()
            completed_reply = re.sub(r" ([.,!?:;…])", r"\1", completed_reply)
            if not self._is_active(context):
                raise asyncio.CancelledError
            if on_assistant_completed is not None:
                await on_assistant_completed(completed_reply)
            if self._character_state_service is not None and completed_reply:
                await asyncio.to_thread(
                    self._character_state_service.record_assistant_turn,
                    reply_text=completed_reply,
                    emotion=latest_applied_directive.emotion.value,
                    intensity=latest_applied_directive.intensity,
                )
            if self._text_completed_handler is not None and self._is_active(context):
                await self._text_completed_handler(
                    context.session_id,
                    context.utterance_id,
                    context.generation,
                    completed_reply,
                )
            token_reader = getattr(agent, "token_metadata", None)
            tokens_usage = token_reader() if callable(token_reader) else None
            await self._send(
                context,
                "voice.text.completed",
                reply=completed_reply,
                memory_updates=getattr(agent, "last_memory_updates", ()),
                usage=tokens_usage,
            )
            context.text_completed = True
            if worker is not None and not context.audio_paused:
                try:
                    await self._enqueue(queue, worker, None)
                    await worker
                except asyncio.CancelledError:
                    if not context.audio_paused or asyncio.current_task().cancelling():
                        raise
            await self._send(context, "voice.utterance.finished")
            if speak and not context.audio_paused and self._avatar_service is not None and self._is_active(context):
                await self._avatar_service.stream_end(
                    session_id=context.session_id, utterance_id=context.utterance_id
                )
        except asyncio.CancelledError:
            if context.latency_trace is not None:
                context.latency_trace.finish("cancelled")
            if on_assistant_interrupted is not None:
                await on_assistant_interrupted("".join(reply_parts).strip())
            if avatar_start_task is not None:
                avatar_start_task.cancel()
                with contextlib.suppress(asyncio.CancelledError):
                    await avatar_start_task
            if worker is not None:
                worker.cancel()
                with contextlib.suppress(asyncio.CancelledError):
                    await worker
            raise
        except Exception as exc:
            if on_assistant_interrupted is not None:
                await on_assistant_interrupted("".join(reply_parts).strip())
            if avatar_start_task is not None:
                with contextlib.suppress(Exception):
                    await avatar_start_task
            tts_failed = False
            if worker is not None:
                worker.cancel()
                # Preserve the controlled error event when the worker already failed.
                with contextlib.suppress(asyncio.CancelledError, Exception):
                    await worker
                tts_failed = not worker.cancelled() and worker.exception() is not None
            if context.latency_trace is not None:
                context.latency_trace.finish("error", error_type=type(exc).__name__)
            code = "provider_unavailable" if context.text_completed or tts_failed else "llm_error"
            await self._send(context, "voice.error", code=code, message=str(exc))
        finally:
            if pending is not None:
                if not pending.done():
                    pending.cancel()
                with contextlib.suppress(asyncio.CancelledError, StopAsyncIteration, Exception):
                    await pending
            aclose = getattr(stream, "aclose", None)
            if callable(aclose):
                with contextlib.suppress(asyncio.CancelledError, Exception):
                    if stream_context is not None:
                        await asyncio.create_task(aclose(), context=stream_context)
                    else:
                        await aclose()
            if self._active.get(context.session_id) is context:
                self._active.pop(context.session_id, None)

    async def _tts_worker(self, context: UtteranceContext, queue: asyncio.Queue, language: str, voice: str) -> None:
        segment_id = 0
        next_job_index = 0
        emit_job_index = 0
        input_finished = False
        jobs: dict[int, TTSJob] = {}
        profile = self._live_streaming_profile_for_voice(voice)
        job_concurrency = (
            max(1, min(self._tts_concurrency, int(profile.get("tts_concurrency", 1))))
            if profile is not None
            else self._tts_concurrency
        )

        async def fill_jobs(*, block: bool = False) -> None:
            nonlocal input_finished, next_job_index
            while not input_finished and len(jobs) < job_concurrency:
                if block:
                    segment = await queue.get()
                    block = False
                else:
                    try:
                        segment = queue.get_nowait()
                    except asyncio.QueueEmpty:
                        return
                if segment is None:
                    input_finished = True
                    return
                if isinstance(segment, str):
                    segment = make_speech_segment(segment, sequence=next_job_index)
                jobs[next_job_index] = self._create_tts_job(
                    next_job_index, segment, language, voice, context.voice_style
                )
                logger.info(
                    "Live TTS job started: session_id=%s utterance_id=%s job_index=%s "
                    "text_length=%s words=%s queue_depth=%s tts_concurrency=%s",
                    context.session_id,
                    context.utterance_id,
                    next_job_index,
                    len(segment.text),
                    len(segment.text.split()),
                    queue.qsize(),
                    self._tts_concurrency,
                )
                next_job_index += 1

        try:
            await fill_jobs(block=True)
            while jobs:
                await fill_jobs()
                current = jobs[emit_job_index]
                item = await current.queue.get()
                if item is None:
                    await current.task
                    jobs.pop(emit_job_index, None)
                    emit_job_index += 1
                    if not jobs and not input_finished:
                        await fill_jobs(block=True)
                    continue
                if isinstance(item, Exception):
                    raise item
                part, synth_ms = item
                await self._send_tts_part(
                    context,
                    segment_id,
                    part,
                    queue_depth=queue.qsize(),
                    synth_ms=synth_ms,
                )
                context.audio_started = True
                segment_id += 1
        finally:
            for job in jobs.values():
                if not job.task.done():
                    job.task.cancel()
            for job in jobs.values():
                with contextlib.suppress(asyncio.CancelledError):
                    await job.task

    def _create_tts_job(
        self, index: int, segment: SpeechSegment, language: str, voice: str, style: VoiceStyle
    ) -> TTSJob:
        output: asyncio.Queue = asyncio.Queue()

        async def produce() -> None:
            started = time.perf_counter()
            try:
                with latency_span("tts.job", segment_id=index, text_length=len(segment.text)):
                    async for part in self._synthesize_part_stream(segment, language, voice, style=style):
                        synth_ms = int((time.perf_counter() - started) * 1000)
                        await output.put((part, synth_ms))
            except Exception as exc:
                await output.put(exc)
            finally:
                await output.put(None)

        return TTSJob(
            index=index,
            segment=segment,
            queue=output,
            task=asyncio.create_task(produce(), name=f"tts-job-{index}"),
        )

    async def _send_tts_part(
        self,
        context: UtteranceContext,
        segment_id: int,
        part: tuple[Any, ...],
        *,
        queue_depth: int,
        synth_ms: int,
    ) -> None:
        connection = self._connections.get(context.session_id)
        active_context = self._active.get(context.session_id)
        if (
            connection is None
            or context.cancelled
            or context.audio_paused
            or self.game_mode_paused
            or active_context is not context
        ):
            raise asyncio.CancelledError
        part_meta: dict[str, Any] | None = None
        if len(part) >= 7:
            part_text, audio, audio_format, duration, attempts, tempo_processing_ms, part_meta = part[:7]
        elif len(part) == 5:
            part_text, audio, audio_format, duration, attempts = part
            tempo_processing_ms = 0
        else:
            part_text, audio, audio_format, duration, attempts, tempo_processing_ms = part
        if isinstance(part_text, str):
            part_text = make_speech_segment(part_text, sequence=segment_id)
        context.avatar_segment_texts[segment_id] = part_text.text
        self._avatar_playback[context.utterance_id] = context
        resolved_voice = context.voice or None
        provider_name = self._provider_name_for_voice(resolved_voice)
        sample_rate = self._sample_rate_for_voice(resolved_voice)
        streaming_profile = self._live_streaming_profile_for_voice(resolved_voice)
        base = self._event(context, segment_id=segment_id, format=audio_format, sample_rate=sample_rate)
        started = {
            **base,
            "type": "tts.segment.started",
            "text": part_text.text,
            "text_length": len(part_text.text),
            "queue_depth": queue_depth,
            "tts_concurrency": self._tts_concurrency,
            "synth_ms": synth_ms,
            "pace": part_text.pace.value,
            "tempo": part_text.tempo,
            "emphasis": part_text.emphasis.value,
            "pause_after_ms": part_text.pause_after_ms,
            "provider": provider_name,
            **({"stream_mode": "native"} if streaming_profile is not None else {}),
            **(part_meta if isinstance(part_meta, dict) else {}),
            "tempo_processing_ms": tempo_processing_ms,
        }
        finished = {
            **base,
            "type": "tts.segment.finished",
            "audio_bytes": len(audio),
            "duration_seconds": duration,
            "synth_ms": synth_ms,
            **(
                {
                    "part_id": part_meta["part_id"],
                    "part_final": part_meta["part_final"],
                }
                if isinstance(part_meta, dict) and "part_id" in part_meta
                else {}
            ),
        }
        sent_started = time.perf_counter()
        if segment_id == 0 and context.tracks_end_of_speech:
            # Keep the latency origin alive until the browser confirms the
            # scheduled first frame. Short replies can otherwise finish on the
            # server before decodeAudioData sends playback.started back.
            self._playback_pending[context.session_id] = context
        if context.latency_trace is not None:
            context.latency_trace.mark("audio.segment_ready", segment_id=segment_id, audio_bytes=len(audio), synthesis_ms=synth_ms)
        with latency_span("audio.websocket_send", segment_id=segment_id):
            await connection.segment(started, audio, finished)
        websocket_send_ms = int((time.perf_counter() - sent_started) * 1000)
        if self._avatar_service is not None:
            if not self._is_active(context):
                raise asyncio.CancelledError
            with latency_span("audio.avatar_send", segment_id=segment_id):
                await self._avatar_service.stream_segment(
                    session_id=context.session_id,
                    utterance_id=context.utterance_id,
                    sequence=segment_id,
                    audio=audio,
                    duration_seconds=duration,
                    sample_rate=sample_rate,
                    is_final=False,
                    motion=StreamMotionCuePayload(
                        gesture=part_text.motion_gesture,
                    emphasized=part_text.emphasis is not SpeechEmphasis.NONE,
                        emotion=part_text.emotion,
                        intensity=part_text.emotion_intensity,
                    ),
                )
            if not self._is_active(context):
                await self._avatar_service.stop(
                    session_id=context.session_id,
                    utterance_id=context.utterance_id,
                )
                raise asyncio.CancelledError
        self._publish_latency(
            context,
            "voice.tts_first_segment_ready" if segment_id == 0 else "voice.tts_segment_ready",
            segment_id=segment_id,
            tts_synthesis_ms=synth_ms,
            tempo_processing_ms=tempo_processing_ms,
            websocket_send_ms=websocket_send_ms,
            pipeline_elapsed_ms=int((time.perf_counter() - context.started_at) * 1000),
        )
        logger.info(
            "Live TTS segment ready: session_id=%s utterance_id=%s segment_id=%s "
            "text_length=%s words=%s audio_bytes=%s duration=%.3f attempts=%s "
            "synth_ms=%s ws_audio_sent_ms=%s queue_depth=%s tts_concurrency=%s",
            context.session_id,
            context.utterance_id,
            segment_id,
            len(part_text.text),
            len(part_text.text.split()),
            len(audio),
            duration,
            attempts,
            synth_ms,
            websocket_send_ms,
            queue_depth,
            self._tts_concurrency,
        )

    async def _synthesize_parts(
        self, segment: SpeechSegment | str, language: str, voice: str, depth: int = 0, style: VoiceStyle = VoiceStyle.AUTO
    ) -> list[tuple[SpeechSegment | str, bytes, str, float, int, int]]:
        legacy_text_result = isinstance(segment, str)
        if legacy_text_result:
            segment = make_speech_segment(segment)
        parts = [
            part async for part in self._synthesize_part_stream(segment, language, voice, depth, style)
        ]
        if legacy_text_result:
            return [(part[0].text, *part[1:]) for part in parts]
        return parts

    async def _synthesize_part_stream(
        self, segment: SpeechSegment | str, language: str, voice: str, depth: int = 0, style: VoiceStyle = VoiceStyle.AUTO
    ):
        if isinstance(segment, str):
            segment = make_speech_segment(segment)
        text = segment.text
        words = text.split()
        request = TTSRequest(
            text=text,
            language=language,
            voice=voice,
            style=style,
            pace=segment.pace,
            tempo=segment.tempo,
            emphasis=segment.emphasis,
            pause_before_ms=segment.pause_before_ms,
            pause_after_ms=segment.pause_after_ms,
        )
        profile = self._live_streaming_profile_for_voice(voice)
        last_error: Exception | None = None
        for attempt in range(1, self._retry_count + 2):
            if profile is not None:
                yielded_any = False
                try:
                    stream_fn = getattr(self._tts_provider, "stream_live", None)
                    provider_stream = (
                        stream_fn(request) if callable(stream_fn) else self._tts_provider.stream(request)
                    )
                    latency_mark("tts.semaphore_requested")
                    async with self._tts_semaphore:
                        latency_mark("tts.semaphore_acquired")
                        iterator = provider_stream.__aiter__()
                        part_chunk_index = 0
                        try:
                            while True:
                                try:
                                    chunk = await asyncio.wait_for(
                                        iterator.__anext__(), timeout=self._tts_timeout,
                                    )
                                except StopAsyncIteration:
                                    break
                                if not chunk.data:
                                    continue
                                chunk_format = chunk.format or "wav"
                                chunk_tempo_ms = int((chunk.metadata or {}).get("tempo_processing_ms", 0))
                                spoken_text = str((chunk.metadata or {}).get("text") or segment.text)
                                duration = await asyncio.to_thread(
                                    self._validate_audio,
                                    chunk.data,
                                    chunk_format,
                                    text,
                                    False,
                                )
                                yielded_any = True
                                part_meta = {
                                    "part_id": segment.sequence,
                                    "part_chunk_index": part_chunk_index,
                                    "part_final": bool(chunk.is_final),
                                    "spoken_text_length": len(spoken_text),
                                }
                                part_chunk_index += 1
                                yield (
                                    segment,
                                    chunk.data,
                                    chunk_format,
                                    duration,
                                    attempt,
                                    chunk_tempo_ms,
                                    part_meta,
                                )
                        finally:
                            aclose = getattr(provider_stream, "aclose", None)
                            if callable(aclose):
                                with contextlib.suppress(Exception):
                                    await aclose()
                    if not yielded_any:
                        raise RuntimeError("Live TTS provider returned empty audio stream")
                    return
                except Exception as exc:
                    last_error = exc
                    if yielded_any:
                        raise
                    if attempt <= self._retry_count:
                        await asyncio.sleep(0.1)
                    continue

            chunks: list[bytes] = []
            audio_format = "mp3"
            tempo_processing_ms = 0

            async def collect() -> None:
                nonlocal audio_format, tempo_processing_ms
                async for chunk in self._tts_provider.stream(request):
                    if chunk.data:
                        chunks.append(chunk.data)
                        audio_format = chunk.format
                        tempo_processing_ms += int(
                            (chunk.metadata or {}).get("tempo_processing_ms", 0)
                        )

            try:
                latency_mark("tts.semaphore_requested")
                async with self._tts_semaphore:
                    latency_mark("tts.semaphore_acquired")
                    await asyncio.wait_for(collect(), timeout=self._tts_timeout)
                audio = b"".join(chunks)
                duration = await asyncio.to_thread(
                    self._validate_audio, audio, audio_format, text
                )
                yield (
                    segment,
                    audio,
                    audio_format,
                    duration,
                    attempt,
                    tempo_processing_ms,
                )
                return
            except Exception as exc:
                last_error = exc
                if attempt <= self._retry_count:
                    await asyncio.sleep(0.1)

        if len(words) <= 2 or depth >= 4:
            raise RuntimeError("Live TTS could not produce a complete audio segment") from last_error
        logger.warning(
            "Adaptive live TTS split: text_length=%s words=%s depth=%s error_type=%s",
            len(text), len(words), depth, type(last_error).__name__,
        )
        async for part in self._split_and_synthesize(segment, language, voice, depth, style):
            yield part

    async def _split_and_synthesize(
        self, segment: SpeechSegment, language: str, voice: str, depth: int, style: VoiceStyle
    ):
        text = segment.text
        words = self._SOFT_PAUSE_RE.sub(" ", text).split()
        split_at = self._adaptive_split_index(text, words)
        minimum = min(5, max(1, len(words) // 2))
        split_at = max(minimum, min(split_at, len(words) - minimum))
        final_punctuation = text[-1] if self._FINAL_PUNCTUATION_RE.search(text.strip()) else ""
        left = self._cleanup_tts_job_text(
            " ".join(words[:split_at]),
            keep_final_punctuation=False,
        )
        right = " ".join(words[split_at:])
        if final_punctuation and not self._FINAL_PUNCTUATION_RE.search(right):
            right = f"{right}{final_punctuation}"
        right = self._cleanup_tts_job_text(
            right,
            keep_final_punctuation=bool(final_punctuation),
        )
        right_task = asyncio.create_task(
            self._synthesize_parts(
                self._segment_child(segment, right, final=True),
                language,
                voice,
                depth + 1,
                style,
            ),
            name=f"tts-adaptive-right-{depth + 1}",
        )
        try:
            async for part in self._synthesize_part_stream(
                self._segment_child(segment, left, final=False),
                language,
                voice,
                depth + 1,
                style,
            ):
                yield part
            for part in await right_task:
                yield part
        finally:
            if not right_task.done():
                right_task.cancel()
            await asyncio.gather(right_task, return_exceptions=True)

    def _split_tts_jobs(
        self,
        text: str,
        *,
        max_words: int | None = None,
        safe_words: int | None = None,
    ) -> list[str]:
        text = self._SPACE_RE.sub(" ", text).strip()
        if not text:
            return []
        # `max_segment_words` is configurable, so the split bounds have to track
        # it. Native streaming profiles can override the ceiling to keep multi-
        # sentence thoughts in one cohesive synthesis call.
        resolved_max_words = max(
            1,
            int(max_words if max_words is not None else self._chunker_options["max_words"]),
        )
        resolved_safe_words = (
            max(1, int(safe_words))
            if safe_words is not None
            else self._safe_segment_words
        )
        words = text.split()
        if len(words) <= min(resolved_max_words, resolved_safe_words or resolved_max_words):
            return [self._cleanup_tts_job_text(text, keep_final_punctuation=True)]

        jobs: list[str] = []
        remaining = text
        first = True
        while remaining:
            remaining_words = remaining.split()
            if len(remaining_words) <= resolved_max_words:
                jobs.append(self._cleanup_tts_job_text(remaining, keep_final_punctuation=True))
                break
            # A seven-word opening is quick, but makes ordinary conversational
            # sentences sound like independently stitched fragments.  Keep a
            # complete thought whenever possible; only use the shorter split
            # after a genuine provider recovery path requires it.
            opening_words = min(14, resolved_max_words)
            target = (
                min(opening_words, resolved_safe_words or opening_words)
                if first
                else (resolved_safe_words or resolved_max_words)
            )
            split_at = self._preferred_split_offset(
                remaining, target_words=target, max_words=resolved_max_words
            )
            left = self._cleanup_tts_job_text(
                remaining[:split_at],
                keep_final_punctuation=True,
            )
            right = self._cleanup_tts_job_text(
                remaining[split_at:],
                keep_final_punctuation=True,
            )
            if not left or not right:
                break
            jobs.append(left)
            remaining = right
            first = False

        if len(jobs) >= 2 and len(jobs[-1].split()) <= 3:
            candidate = f"{jobs[-2]} {jobs[-1]}"
            if len(candidate.split()) <= resolved_max_words:
                jobs[-2] = candidate
                jobs.pop()
        return jobs or [text]

    @staticmethod
    def _pace_for_style(style: str | None) -> SpeechPace:
        normalized = coerce_voice_style(style)
        if normalized in {"calm", "thoughtful"}:
            return SpeechPace.SLOW
        if normalized == "energetic":
            return SpeechPace.FAST
        return SpeechPace.NORMAL

    @staticmethod
    def _segment_child(
        parent: SpeechSegment,
        text: str,
        *,
        final: bool,
    ) -> SpeechSegment:
        return SpeechSegment(
            text=text,
            pace=parent.pace,
            tempo=parent.tempo,
            emphasis=parent.emphasis,
            pause_before_ms=0 if final else parent.pause_before_ms,
            pause_after_ms=parent.pause_after_ms if final else 60,
            sequence=parent.sequence,
            motion_gesture=parent.motion_gesture,
            emotion=parent.emotion,
            emotion_intensity=parent.emotion_intensity,
        )

    def _preferred_split_offset(self, text: str, *, target_words: int, max_words: int) -> int:
        words = text.split()
        min_words = 4
        best: tuple[int, int] | None = None
        patterns = (
            r"[.!?…]\s+",
            r"[;:]\s+",
            r",\s+",
        )
        for priority, pattern in enumerate(patterns):
            for match in re.finditer(pattern, text):
                prefix_words = text[: match.end()].split()
                word_count = len(prefix_words)
                if min_words <= word_count <= max_words:
                    score = priority * 100 + abs(word_count - target_words)
                    if best is None or score < best[0]:
                        best = (score, match.end())
            if best is not None and best[0] < 100:
                return best[1]
        if best is not None:
            return best[1]

        split_words = min(max(target_words, min_words), max_words, len(words) - 1)
        offset = 0
        for index, word in enumerate(words[:split_words]):
            found_at = text.find(word, offset)
            offset = found_at + len(word)
            if index < split_words - 1:
                offset = text.find(" ", offset) + 1
        return offset

    def _adaptive_split_index(self, text: str, words: list[str]) -> int:
        if len(words) <= 2:
            return 1

        midpoint = len(text) // 2
        candidates: list[tuple[int, int]] = []
        for match in re.finditer(r"[,;:—–-]\s+", text):
            prefix_words = self._SOFT_PAUSE_RE.sub(" ", text[: match.end()]).split()
            index = len(prefix_words)
            if 2 <= index <= len(words) - 2:
                candidates.append((abs(match.end() - midpoint), index))
        if candidates:
            return min(candidates)[1]

        if self._safe_segment_words and len(words) <= self._safe_segment_words * 2:
            return min(self._safe_segment_words, len(words) - 1)
        return max(1, len(words) // 2)

    def _cleanup_tts_job_text(self, text: str, *, keep_final_punctuation: bool) -> str:
        text = self._SPACE_RE.sub(" ", text).strip()
        if not text:
            return ""
        if not keep_final_punctuation:
            text = re.sub(r"\s*[,;:—–-]+\s*$", "", text).strip()
        if keep_final_punctuation:
            return text
        if not self._FINAL_PUNCTUATION_RE.search(text):
            text = self._SOFT_PAUSE_RE.sub(" ", text)
            text = self._SPACE_RE.sub(" ", text).strip()
        return text

    @staticmethod
    def _wav_duration_seconds(audio: bytes) -> float:
        """Duration from the RIFF header, without decoding the PCM payload.

        The local TeraTTS path yields WAV for every segment, so this replaces a
        full PyAV decode (~9 ms per 3 s segment) on the critical path. The
        declared frame count is cross-checked against the bytes actually
        present, so a truncated payload still fails validation.
        """
        with wave.open(io.BytesIO(audio), "rb") as container:
            frames = container.getnframes()
            frame_rate = container.getframerate()
            block_align = max(1, container.getnchannels() * container.getsampwidth())
            payload_bytes = len(container.readframes(frames))
        if frame_rate <= 0:
            raise RuntimeError("WAV header declares a non-positive sample rate")
        # `getnframes()` reflects the declared data-chunk size; if the provider
        # truncated the stream mid-chunk the buffer is shorter than that.
        if frames * block_align != payload_bytes:
            raise RuntimeError("WAV payload is shorter than its declared data chunk")
        return frames / frame_rate

    def _validate_audio(
        self,
        audio: bytes,
        audio_format: str,
        text: str,
        enforce_min_duration: bool = True,
    ) -> float:
        if not audio:
            raise RuntimeError("TTS provider returned empty audio")
        try:
            if audio_format == "wav":
                duration = self._wav_duration_seconds(audio)
            else:
                import av

                duration = 0.0
                with av.open(io.BytesIO(audio), mode="r") as container:
                    for frame in container.decode(audio=0):
                        if frame.sample_rate:
                            duration += frame.samples / frame.sample_rate
        except Exception as exc:
            raise RuntimeError("TTS provider returned undecodable audio") from exc
        if duration <= 0:
            raise RuntimeError("TTS provider returned zero-duration audio")
        if enforce_min_duration and audio_format == "mp3" and duration < _minimum_tts_duration_seconds(text):
            raise RuntimeError("TTS provider returned suspiciously short audio")
        return duration

    @staticmethod
    def _is_tiny_recovery_text(text: str) -> bool:
        return 0 < len(text.split()) <= 2

    async def _enqueue(self, queue: asyncio.Queue, worker: asyncio.Task, job: Any) -> None:
        if worker.done():
            worker.result()
        queued_started = time.perf_counter()
        if isinstance(job, SpeechSegment):
            latency_mark("tts.enqueue_requested", segment_id=job.sequence, text_length=len(job.text), queue_depth=queue.qsize())
        put = asyncio.create_task(queue.put(job))
        done, _ = await asyncio.wait({put, worker}, return_when=asyncio.FIRST_COMPLETED)
        if worker in done:
            put.cancel()
            with contextlib.suppress(asyncio.CancelledError):
                await put
            worker.result()
        await put
        if job is not None:
            latency_mark("tts.enqueue_completed", duration_ms=(time.perf_counter() - queued_started) * 1000,
                         segment_id=job.sequence if isinstance(job, SpeechSegment) else 0, queue_depth=queue.qsize())
            job_text = job.text if isinstance(job, SpeechSegment) else str(job)
            logger.info(
                "Live TTS chunk queued: text_length=%s words=%s queue_depth=%s chunk_queued_ms=%s",
                len(job_text),
                len(job_text.split()),
                queue.qsize(),
                int((time.perf_counter() - queued_started) * 1000),
            )

    async def _enqueue_tts_segment(
        self,
        queue: asyncio.Queue,
        worker: asyncio.Task,
        segment: SpeechSegment,
        *,
        streaming_profile: dict[str, Any] | None = None,
    ) -> None:
        profile_max_words = None
        if streaming_profile is not None:
            raw_limit = streaming_profile.get("max_segment_words")
            if raw_limit is not None and int(raw_limit) > 0:
                profile_max_words = int(raw_limit)
        jobs = self._split_tts_jobs(
            segment.text,
            max_words=profile_max_words,
            safe_words=profile_max_words,
        )
        for index, text in enumerate(jobs):
            is_first = index == 0
            is_last = index == len(jobs) - 1
            job = SpeechSegment(
                text=text,
                pace=segment.pace,
                tempo=segment.tempo,
                emphasis=segment.emphasis,
                pause_before_ms=segment.pause_before_ms if is_first else 0,
                pause_after_ms=segment.pause_after_ms if is_last else 60,
                sequence=segment.sequence + index,
                # A retry-safe subchunk must not replay the same semantic accent.
                motion_gesture=segment.motion_gesture if is_first else "auto",
                emotion=segment.emotion if is_first else None,
                emotion_intensity=segment.emotion_intensity if is_first else None,
            )
            await self._enqueue(queue, worker, job)
        if len(jobs) > 1:
            logger.info(
                "Live TTS safe pre-split queued: source_length=%s source_words=%s jobs=%s safe_words=%s",
                len(segment.text),
                len(segment.text.split()),
                len(jobs),
                self._safe_segment_words,
            )

    async def _enqueue_tts_text(self, queue: asyncio.Queue, worker: asyncio.Task, text: str) -> None:
        """Backward-compatible adapter used by existing tests."""
        await self._enqueue_tts_segment(
            queue,
            worker,
            make_speech_segment(text, sequence=0),
        )

    def _event(self, context: UtteranceContext, **payload: Any) -> dict[str, Any]:
        return {
            "version": 1,
            "session_id": context.session_id,
            "utterance_id": context.utterance_id,
            "generation": context.generation,
            "timestamp_ms": int(time.monotonic() * 1000),
            **payload,
        }

    async def _send(self, context: UtteranceContext, event_type: str, **payload: Any) -> None:
        connection = self._connections.get(context.session_id)
        if connection is None or not self._is_active(context):
            return
        await connection.json({**self._event(context, **payload), "type": event_type})

    def _is_active(self, context: UtteranceContext) -> bool:
        return (
            not context.cancelled
            and self._active.get(context.session_id) is context
            and (context.owner_is_current is None or context.owner_is_current())
        )

    def _publish_latency(self, context: UtteranceContext, event_type: str, **payload: Any) -> None:
        if context.latency_trace is not None:
            stage = {
                "voice.llm_first_delta": "agent.first_delta",
                "voice.first_speakable_segment": "speech.first_segment",
                "voice.end_of_speech_to_playback": "playback.started",
            }.get(event_type, event_type.removeprefix("voice."))
            context.latency_trace.mark(stage, **payload)
        if self._event_publisher is None:
            return
        self._event_publisher(
            event_type,
            "info",
            "Voice latency milestone",
            {"session_id": context.session_id, "utterance_id": context.utterance_id,
             "generation": context.generation,
             "trace_id": context.latency_trace.trace_id if context.latency_trace is not None else None,
             **payload},
        )

    @staticmethod
    def _resolve_tts_concurrency(mode: str, minimum: int, maximum: int) -> int:
        minimum = max(1, minimum)
        maximum = max(minimum, maximum)
        if mode == "auto":
            # TeraTTS serialises inference behind its own lock, so extra slots
            # only buy the overlap of one segment's encode with the next
            # render. Stay at the configured floor rather than below it.
            return minimum
        try:
            requested = int(mode)
        except ValueError:
            return minimum
        # `maximum` is the configured ceiling. It used to be intersected with a
        # hardcoded 2, which silently discarded any larger configured value.
        return max(minimum, min(maximum, requested))
