import { Disclosure } from "../components/Disclosure";
import { MaterialButton, MaterialButtonGroup } from "../components/MaterialButton";
import { BackgroundConversationControls, BackgroundConversationExpandButton } from "../components/BackgroundConversationControls";
import { useDockScale } from "../components/useDockScale";
import { ChatWelcomeScenery } from "../components/ChatWelcomeScenery";
import { ChatWelcomePortrait } from "../components/ChatWelcomePortrait";
import { useDesktopConversationBridge, DOCUMENT_CHANGED } from "../desktop-avatar-bridge";
import { requestJson } from "../api";
import { openEditor } from "../skills/api";
import { FormEvent, KeyboardEvent as ReactKeyboardEvent, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { IconInterfaceCursorArrow2 as SendHorizontal, IconMailChatBubblePlus as MessageSquarePlus } from "../CustomIcons";
import { FigmaStartFlowerIcon, FigmaMicIcon, FigmaHeadphonesIcon, FigmaSettingsIcon, FigmaExitIcon, FigmaNewChatIcon, FigmaDockBg, FigmaInputPlateFullBg } from "../FigmaIcons";
import {
  controlVoicePreparation,
  getCharacterState,
  getConversationDebug,
  getNativeVoiceState,
  getReadiness,
  getTimelineMessages,
  getVoiceTtsStatus,
  interruptVoiceSession,
  isDesktopManaged,
  resolveApiUrl,
  restoreVoiceModels,
  sendChatMessage,
  sendLiveTextMessage,
  setNativeVoiceMute,
  setNativeVoiceVolume,
  startNativeVoice,
  stopNativeVoice,
  voiceInputWebSocketUrl,
  voiceWebSocketUrl,
  type ConversationBoundaryReason,
} from "../api";
import type { BackendEvent, AvatarStatusResponse, ChatMessage, PublicSettings, ReadinessResponse, VoiceTtsStatusResponse, MemoryUpdate, ConversationDebug, VoiceState } from "../types";
import type { VoiceServerEvent } from "../types";
import { PlaybackCoordinator, TTSStreamPlayer, VoiceSocketClient } from "../voice-live";
import { canSelectAudioOutput, setAudioElementOutput } from "../audio-devices";
import { BrowserVadRecorder, PcmInputClient, type VadEvent, type VadState } from "../vad";
import { useShortcutCommands, useShortcutBindings, formatBinding } from "../shortcuts";
import { DocumentAttachment } from "../components/DocumentAttachment";
import { isDesktopApp, takeUiDraft, type AvatarHostStatus } from "../desktop";
import { AppDialog } from "../components/AppDialog";
import { IrisPortalBackground } from "../components/IrisPortalBackground";
import { IrisSubtitles } from "../components/IrisSubtitles";
import { ConversationSurface } from "../components/ConversationSurface";
import { notify } from "../notifications";
import { audioAnalyzer } from "../audio-analyzer";
import { IrisSprite, irisExpression } from "../components/IrisSprite";
import { useIrisMouth } from "../iris-mouth";
import { animateButtonPress, animateMessagePop, animateThinkingWave } from "../animations";

function IrisPetalsIcon({ size = 20, className = "" }: { size?: number; className?: string }) {
  return (
    <FigmaStartFlowerIcon width={size} height={size} className={className} />
  );
}

const CHAT_ERROR_AUTO_DISMISS_MS = 8_000;

function voiceReadinessProgress(readiness: ReadinessResponse | null): number {
  if (!readiness) return 0.08;
  if (voiceModelsReady(readiness)) return 0.72;
  const prep = readiness.voice_preparation;
  if (prep && prep.total > 0) {
    return Math.min(0.7, 0.08 + (prep.completed / prep.total) * 0.62);
  }
  const ttsRequired = readiness.tts !== "disabled" && !readiness.tts_paused;
  const parts = [
    readiness.text_chat === "ready",
    readiness.stt === "ready",
    readiness.vad === "ready" || readiness.vad === "fallback",
    ...(ttsRequired ? [readiness.tts === "ready"] : []),
  ];
  const readyParts = parts.filter(Boolean).length;
  return 0.08 + (readyParts / Math.max(parts.length, 1)) * 0.62;
}

function voiceModelsReady(readiness: ReadinessResponse | null): boolean {
  return Boolean(readiness?.live_ready
    && readiness.stt === "ready"
    && (readiness.vad === "ready" || readiness.vad === "fallback"));
}

function isLiveVoiceTransportError(error: unknown): boolean {
  if (!(error instanceof Error)) return false;
  return (
    error.message.includes("Live voice connection failed") ||
    error.message.includes("Voice WebSocket must be connected") ||
    error.message.includes("Live text requires backend TTS") ||
    // A closed HTTP body during /chat/live is a transport failure, not a
    // failed user message. Fall back to the ordinary /chat request so typing
    // remains reliable while the live socket/core reconnects.
    error.message.includes("incomplete chunked read") ||
    error.message.includes("peer closed connection") ||
    error.message.includes("Failed to fetch")
  );
}

export function ChatPage({
  sessionId,
  sessionStarting,
  isActive,
  backgroundConversationHost,
  events,
  settings,
  readiness,
  gameModeVoicePaused = false,
  gameModeTtsPaused = false,
  avatarStatus,
  avatarHostStatus,
  showInAppAvatar,
  avatarSuspended = false,
  onRefreshEvents,
  onOpenMemory,
  onOpenChat,
  onOpenSettings,
  onStartNewDialog,
  onCheckSession,
  onRetryAvatar,
}: {
  sessionId: string | null;
  sessionStarting: boolean;
  isActive: boolean;
  backgroundConversationHost?: React.RefObject<HTMLDivElement | null>;
  events: BackendEvent[];
  settings: PublicSettings | null;
  readiness: ReadinessResponse | null;
  gameModeVoicePaused?: boolean;
  gameModeTtsPaused?: boolean;
  avatarStatus: AvatarStatusResponse | null;
  avatarHostStatus: AvatarHostStatus | null;
  showInAppAvatar: boolean;
  avatarSuspended?: boolean;
  onRefreshEvents: () => Promise<void>;
  onOpenMemory: () => void;
  onOpenChat?: () => void;
  onOpenSettings?: () => void;
  onStartNewDialog: (boundaryReason?: ConversationBoundaryReason) => Promise<void>;
  onCheckSession?: () => Promise<void>;
  onRetryAvatar: () => Promise<void>;
}) {
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [draft, setDraft] = useState("");
  const trayDraft = useRef<ReturnType<typeof takeUiDraft> | null>(null);
  useEffect(() => {
    if (!sessionId || !isDesktopApp()) return;
    let active = true;
    const pending = trayDraft.current ??= takeUiDraft();
    void pending.then(saved => {
      if (!active || saved?.sessionId !== sessionId || typeof saved.composerDraft !== "string") return;
      const text = saved.composerDraft;
      setDraft(current => current || text);
    });
    return () => { active = false; };
  }, [sessionId]);
  const [documentBusy, setDocumentBusy] = useState(false);
  const [desktopDocumentBusy, setDesktopDocumentBusy] = useState(false);
  const [desktopSubtitleCue, setDesktopSubtitleCue] = useState("");
  const [liveSttTranscript, setLiveSttTranscript] = useState("");
  const composerTextareaRef = useRef<HTMLTextAreaElement | null>(null);
  const [composerExtraHeight, setComposerExtraHeight] = useState(0);
  const [manualComposerExtraHeight, setManualComposerExtraHeight] = useState<number | null>(null);
  const [isResizingComposer, setIsResizingComposer] = useState(false);
  const composerResizeStartYRef = useRef<number>(0);
  const composerResizeStartHeightRef = useRef<number>(0);
  const [loading, setLoading] = useState(false);
  const [isStarted, setIsStarted] = useState(false);
  const [soundMuted, setSoundMuted] = useState(false);
  const soundMutedRef = useRef(soundMuted);
  soundMutedRef.current = soundMuted;
  const muteQueueRef = useRef<Promise<unknown>>(Promise.resolve());
  const [voiceState, setVoiceState] = useState<VoiceState>("idle");
  const [error, setError] = useState<string | null>(null);
  const [retryText, setRetryText] = useState<string | null>(null);
  const [memoryNotice, setMemoryNotice] = useState<string | null>(null);
  const [liveConversation, setLiveConversation] = useState(false);
  const [microphoneMuted, setMicrophoneMuted] = useState(false);
  const [microphoneStarting, setMicrophoneStarting] = useState(false);
  const [activeAudioElement, setActiveAudioElement] = useState<HTMLAudioElement | null>(null);
  const [completedSubtitleUtterance, setCompletedSubtitleUtterance] = useState<string | null>(null);
  const [subtitleUtteranceId, setSubtitleUtteranceId] = useState<string | null>(null);
  const [subtitleInterrupted, setSubtitleInterrupted] = useState(false);
  const [livePlaybackSegment, setLivePlaybackSegment] = useState("");
  const [livePlaybackDurationSeconds, setLivePlaybackDurationSeconds] = useState(0);
  const [livePlaybackElapsedSeconds, setLivePlaybackElapsedSeconds] = useState(0);
  const [livePlaybackTotalDurationSeconds, setLivePlaybackTotalDurationSeconds] = useState(0);
  const [livePlaybackRevision, setLivePlaybackRevision] = useState(0);
  const [conversationStatus, setConversationStatus] = useState("Микрофон включён");
  const [conversationDebug, setConversationDebug] = useState<ConversationDebug | null>(null);
  const [newDialogConfirmationOpen, setNewDialogConfirmationOpen] = useState(false);
  const [newDialogPending, setNewDialogPending] = useState(false);
  const listRef = useRef<HTMLDivElement | null>(null);
  const chatPanelRef = useRef<HTMLElement | null>(null);
  const dockScale = useDockScale(chatPanelRef);
  const handledVoiceEventIdsRef = useRef<Set<string>>(new Set());
  const activeAudioRef = useRef<HTMLAudioElement | null>(null);
  const liveSocketRef = useRef<VoiceSocketClient | null>(null);
  const liveSocketSessionIdRef = useRef<string | null>(null);
  const livePlayerRef = useRef<TTSStreamPlayer | null>(null);
  const vadRecorderRef = useRef<BrowserVadRecorder | null>(null);
  const pcmInputRef = useRef<PcmInputClient | null>(null);
  const liveConnectingRef = useRef(false);
  const playbackCoordinatorRef = useRef(new PlaybackCoordinator());
  const avatarOwnsAudioRef = useRef(false);
  const liveAudioStartedRef = useRef(false);
  const liveSpeechEnabledRef = useRef(true);
  const liveMetadataRef = useRef({ emotion: "neutral", intent: "unknown" });
  const [liveVoiceEmotion, setLiveVoiceEmotion] = useState<string | null>(null);
  const [persistentEmotion, setPersistentEmotion] = useState<string>("neutral");

  const refreshCharacterState = useCallback(async () => {
    try {
      const state = await getCharacterState();
      if (state?.mood?.primary_emotion) {
        setPersistentEmotion(state.mood.primary_emotion);
      }
    } catch {
      // The state service may be unavailable during startup
    }
  }, []);

  useEffect(() => {
    void refreshCharacterState();
  }, [refreshCharacterState, sessionId]);

  useEffect(() => {
    const latest = events[events.length - 1]?.type ?? "";
    if (latest.startsWith("character.state.") || latest.startsWith("character.state_reset") || latest.startsWith("character.reflection.")) {
      void refreshCharacterState();
    }
  }, [events, refreshCharacterState]);
  const pendingSpeakerLabelRef = useRef("Вы");
  const latestPlaybackSegmentRef = useRef("");
  const playbackSegmentTextsRef = useRef<string[]>([]);
  const playbackSegmentDurationsRef = useRef<number[]>([]);
  const playbackSegmentMetaRef = useRef<Array<{
    partId: number;
    partChunkIndex: number;
    partFinal: boolean;
    streamMode?: string;
    spokenTextLength?: number;
    text: string;
  } | undefined>>([]);
  const nativePartProgressRef = useRef<Record<number, {
    chunkDurations: Record<number, number>;
    playedChunks: Set<number>;
    playedOffsetSeconds: number;
    knownTotalSeconds: number;
    finalReceived: boolean;
    text: string;
  }>>({});
  const avatarSubtitleTimerRef = useRef<number | null>(null);
  const avatarSubtitleSequenceRef = useRef(0);
  const avatarSubtitleUsesBoundariesRef = useRef(false);
  const activeVoiceGenerationRef = useRef<number | undefined>(undefined);
  const conversationStatusTimerRef = useRef<number | null>(null);
  const bargeInTimerRef = useRef<number | null>(null);
  const browserVadRef = useRef<((state: VadState, event: VadEvent) => void) | null>(null);
  const sttClearTimerRef = useRef<number | null>(null);
  const pendingTextDeltasRef = useRef(new Map<string, string>());
  const pendingTextDeltaTimerRef = useRef<number | null>(null);
  const messagesRef = useRef<ChatMessage[]>([]);
  const submissionRef = useRef<{ id: string; text: string; sessionId: string } | null>(null);
  const chatRevisionRef = useRef(0);
  const currentSessionRef = useRef(sessionId);
  currentSessionRef.current = sessionId;
  const replyRecoveryTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const latestStartedUtteranceRef = useRef<string | null>(null);
  const outputDisconnectRevisionRef = useRef(0);
  const handledCodingReviewEventIdsRef = useRef<Set<string>>(new Set());
  const handledCodingSpeechRequestIdsRef = useRef<Set<string>>(new Set());
  const processedNativeEventIdsRef = useRef<Set<string>>(new Set());
  const interruptedUtteranceIdsRef = useRef<Set<string>>(new Set());
  const activeNativeUtteranceIdRef = useRef<string | null>(null);
  const nativePlaybackGenerationRef = useRef<string | null>(null);
  const nativeVoiceActiveRef = useRef(false);
  const nativeVoiceStateRevisionRef = useRef(0);
  const nativeVoiceLocalChangeAtRef = useRef(0);
  const nativeMicRequestRevisionRef = useRef(0);
  const nativeSoundRequestRevisionRef = useRef(0);
  const lastNativeVolumeRef = useRef(1.0);
  messagesRef.current = messages;

  const clearLiveSttTranscript = useCallback(() => {
    if (sttClearTimerRef.current !== null) {
      window.clearTimeout(sttClearTimerRef.current);
      sttClearTimerRef.current = null;
    }
    setLiveSttTranscript("");
  }, []);

  const clearAvatarSubtitleTimer = useCallback(() => {
    if (avatarSubtitleTimerRef.current !== null) {
      window.clearTimeout(avatarSubtitleTimerRef.current);
      avatarSubtitleTimerRef.current = null;
    }
  }, []);

  const resetPlaybackSegmentRefs = useCallback(() => {
    playbackSegmentTextsRef.current = [];
    playbackSegmentDurationsRef.current = [];
    playbackSegmentMetaRef.current = [];
    nativePartProgressRef.current = {};
  }, []);

  const clearPlaybackSubtitleState = useCallback(() => {
    setLivePlaybackSegment("");
    setLivePlaybackDurationSeconds(0);
    setLivePlaybackElapsedSeconds(0);
    setLivePlaybackTotalDurationSeconds(0);
    resetPlaybackSegmentRefs();
  }, [resetPlaybackSegmentRefs]);

  const applyPlaybackSubtitleSegment = useCallback((
    text: string,
    chunkDurationSeconds: number,
    segmentId?: number,
  ) => {
    const meta = segmentId === undefined ? undefined : playbackSegmentMetaRef.current[segmentId];
    if (!meta || meta.streamMode !== "native") {
      setLivePlaybackSegment(text);
      setLivePlaybackDurationSeconds(chunkDurationSeconds);
      setLivePlaybackElapsedSeconds(0);
      setLivePlaybackTotalDurationSeconds(0);
      setLivePlaybackRevision((revision) => revision + 1);
      return;
    }
    const partId = meta.partId;
    const progress = (nativePartProgressRef.current[partId] ??= {
      chunkDurations: {},
      playedChunks: new Set<number>(),
      playedOffsetSeconds: 0,
      knownTotalSeconds: 0,
      finalReceived: false,
      text,
    });
    if (text) progress.text = text;
    const elapsed = progress.playedOffsetSeconds;
    if (segmentId !== undefined && !progress.playedChunks.has(segmentId)) {
      progress.playedChunks.add(segmentId);
      progress.playedOffsetSeconds += chunkDurationSeconds;
    }
    const knownTotal = progress.knownTotalSeconds;
    let totalDuration: number;
    if (meta.partFinal) {
      totalDuration = elapsed + chunkDurationSeconds;
    } else if (progress.finalReceived) {
      totalDuration = Math.max(knownTotal, elapsed + chunkDurationSeconds);
    } else {
      const spokenChars = meta.spokenTextLength ?? text.length;
      totalDuration = Math.max(
        knownTotal + 0.8,
        elapsed + chunkDurationSeconds + 0.8,
        spokenChars / 13.5,
      );
    }
    setLivePlaybackSegment(text);
    setLivePlaybackDurationSeconds(chunkDurationSeconds);
    setLivePlaybackElapsedSeconds(elapsed);
    setLivePlaybackTotalDurationSeconds(totalDuration);
    setLivePlaybackRevision((revision) => revision + 1);
  }, []);

  const startAvatarSubtitleFallback = useCallback(() => {
    clearAvatarSubtitleTimer();
    avatarSubtitleUsesBoundariesRef.current = false;
    avatarSubtitleSequenceRef.current = 0;

    const advance = () => {
      if (avatarSubtitleUsesBoundariesRef.current) return;
      const sequence = avatarSubtitleSequenceRef.current;
      const text = playbackSegmentTextsRef.current[sequence];
      const durationSeconds = playbackSegmentDurationsRef.current[sequence];
      if (!text || !durationSeconds) {
        avatarSubtitleTimerRef.current = window.setTimeout(advance, 50);
        return;
      }
      applyPlaybackSubtitleSegment(text, durationSeconds, sequence);
      avatarSubtitleTimerRef.current = window.setTimeout(() => {
        avatarSubtitleSequenceRef.current = sequence + 1;
        advance();
      }, Math.max(120, durationSeconds * 1000));
    };

    advance();
  }, [applyPlaybackSubtitleSegment, clearAvatarSubtitleTimer]);

  const updateLiveSttTranscript = useCallback((text: string, autoClearMs = 5000) => {
    if (sttClearTimerRef.current !== null) {
      window.clearTimeout(sttClearTimerRef.current);
      sttClearTimerRef.current = null;
    }
    setLiveSttTranscript(text);
    if (text && autoClearMs > 0) {
      sttClearTimerRef.current = window.setTimeout(() => {
        sttClearTimerRef.current = null;
        setLiveSttTranscript("");
      }, autoClearMs);
    }
  }, []);

  const adjustComposerHeight = useCallback(() => {
    const textarea = composerTextareaRef.current;
    if (!textarea) return;

    textarea.style.height = "auto";
    const scrollHeight = textarea.scrollHeight;

    const autoHeight = Math.min(Math.max(scrollHeight, 24), 144);
    const textExtra = Math.max(0, autoHeight - 24);

    const targetExtra = manualComposerExtraHeight !== null
      ? Math.max(manualComposerExtraHeight, textExtra)
      : textExtra;

    const targetTextareaHeight = 24 + targetExtra;
    textarea.style.height = `${targetTextareaHeight}px`;

    if (scrollHeight > targetTextareaHeight) {
      textarea.classList.add("has-scroll");
    } else {
      textarea.classList.remove("has-scroll");
    }

    setComposerExtraHeight(targetExtra);
  }, [manualComposerExtraHeight]);

  useLayoutEffect(() => {
    adjustComposerHeight();
  }, [draft, liveSttTranscript, adjustComposerHeight]);

  const onComposerResizeStart = (e: React.PointerEvent) => {
    e.preventDefault();
    setIsResizingComposer(true);
    composerResizeStartYRef.current = e.clientY;
    composerResizeStartHeightRef.current = composerExtraHeight;

    const onPointerMove = (moveEvent: PointerEvent) => {
      const scale = Number(dockScale) || 1;
      const deltaY = (composerResizeStartYRef.current - moveEvent.clientY) / scale;
      const newExtra = Math.max(0, Math.min(composerResizeStartHeightRef.current + deltaY, 200));
      setManualComposerExtraHeight(newExtra);
    };

    const onPointerUp = () => {
      setIsResizingComposer(false);
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerup", onPointerUp);
      window.removeEventListener("pointercancel", onPointerUp);
    };

    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", onPointerUp);
    window.addEventListener("pointercancel", onPointerUp);
  };

  const updateConversationStatus = useCallback((status: string, resetAfterMs?: number) => {
    if (conversationStatusTimerRef.current !== null) {
      window.clearTimeout(conversationStatusTimerRef.current);
      conversationStatusTimerRef.current = null;
    }
    setConversationStatus(status);
    if (resetAfterMs !== undefined) {
      conversationStatusTimerRef.current = window.setTimeout(() => {
        setConversationStatus("Микрофон включён");
        conversationStatusTimerRef.current = null;
      }, resetAfterMs);
    }
  }, []);

  const cancelPendingBargeIn = useCallback(() => {
    if (bargeInTimerRef.current !== null) {
      window.clearTimeout(bargeInTimerRef.current);
      bargeInTimerRef.current = null;
    }
  }, []);

  useEffect(() => () => {
    if (conversationStatusTimerRef.current !== null) {
      window.clearTimeout(conversationStatusTimerRef.current);
    }
    if (sttClearTimerRef.current !== null) {
      window.clearTimeout(sttClearTimerRef.current);
    }
    cancelPendingBargeIn();
  }, [cancelPendingBargeIn]);

  useEffect(() => {
    if (!error) return;

    notify.error("Диалог", error, {
      actions: retryText
        ? [
            {
              label: "Повторить",
              onClick: () => {
                setDraft(retryText);
                setRetryText(null);
              },
              variant: "primary",
            },
          ]
        : undefined,
    });

    const visibleError = error;
    const visibleRetryText = retryText;
    const dismissTimer = window.setTimeout(() => {
      setError((currentError) => currentError === visibleError ? null : currentError);
      setRetryText((currentRetryText) => (
        currentRetryText === visibleRetryText ? null : currentRetryText
      ));
    }, CHAT_ERROR_AUTO_DISMISS_MS);

    return () => window.clearTimeout(dismissTimer);
  }, [error, retryText]);

  const showMemoryUpdates = useCallback((updates?: MemoryUpdate[]) => {
    const update = updates && updates.length ? updates[updates.length - 1] : undefined;
    if (!update || update.action !== "saved") return;
    setMemoryNotice(`Сохранено в памяти: ${update.predicate}.`);
    notify.info("Память", `Сохранено в памяти: ${update.predicate}.`, {
      navigateView: "memory",
      actions: [
        {
          label: "Открыть память",
          onClick: onOpenMemory,
          variant: "primary",
        },
      ],
    });
  }, [onOpenMemory]);

  const flushPendingTextDeltas = useCallback(() => {
    if (pendingTextDeltaTimerRef.current !== null) window.clearTimeout(pendingTextDeltaTimerRef.current);
    pendingTextDeltaTimerRef.current = null;
    const pending = pendingTextDeltasRef.current;
    if (pending.size === 0) return;
    pendingTextDeltasRef.current = new Map();
    setMessages((current) => {
      let next = current;
      for (const [utteranceId, delta] of pending) {
        const index = next.findIndex((message) => message.utteranceId === utteranceId);
        if (index < 0) {
          next = [...next, {
            id: crypto.randomUUID(),
            role: "assistant",
            content: delta,
            utteranceId,
            emotion: liveMetadataRef.current.emotion,
            intent: liveMetadataRef.current.intent,
          }];
          continue;
        }
        const existing = next[index];
        // A coding notification is already stored before its single spoken delta.
        // Ordinary streamed deltas may legitimately repeat the entire prior text.
        if (existing.voiceRequestId && existing.content === delta) continue;
        next = next.map((message, messageIndex) => messageIndex === index
          ? { ...message, content: message.content + delta } : message);
      }
      return next;
    });
  }, []);

  const queueTextDelta = useCallback((utteranceId: string, delta: string) => {
    pendingTextDeltasRef.current.set(
      utteranceId,
      `${pendingTextDeltasRef.current.get(utteranceId) ?? ""}${delta}`,
    );
    if (pendingTextDeltaTimerRef.current !== null) return;
    pendingTextDeltaTimerRef.current = window.setTimeout(flushPendingTextDeltas, 16);
  }, [flushPendingTextDeltas]);

  const refreshTimelineMessages = useCallback((targetSessionId?: string) => {
    const revision = chatRevisionRef.current;
    const activeUtterance = liveSocketRef.current?.activeUtteranceId;
    const knownMessageIds = new Set(messagesRef.current.map(message => message.id));
    return (targetSessionId ? getTimelineMessages(50, targetSessionId) : getTimelineMessages(50)).then((payload) => {
      if (revision !== chatRevisionRef.current || activeUtterance !== liveSocketRef.current?.activeUtteranceId || (targetSessionId && targetSessionId !== currentSessionRef.current)) return;
      const restored = payload.items
        .filter((message) => message.role === "user" || message.role === "assistant")
        .map((message) => ({ id: message.id, fromHistory: true, role: message.role as "user" | "assistant", content: message.content,
          clientMessageId: message.client_message_id ?? undefined, utteranceId: message.utterance_id ?? undefined }));
      setMessages(current => [...restored, ...current.filter(message =>
        (!knownMessageIds.has(message.id)
          || (submissionRef.current !== null && message.role === "user" && message.clientMessageId === submissionRef.current.id))
        && !restored.some(item => item.id === message.id
          || (message.clientMessageId && item.clientMessageId === message.clientMessageId)))]);
      if (payload.items.length > 0) {
        setIsStarted(true);
      }
    }).catch(() => {
      // The V0.4 compatibility backend may intentionally keep Timeline V2 disabled.
    });
  }, []);

  const restoredSessionRef = useRef(sessionId);
  useEffect(() => {
    const previousSession = restoredSessionRef.current;
    restoredSessionRef.current = sessionId;
    if (previousSession && previousSession !== sessionId) {
      chatRevisionRef.current++;
      submissionRef.current = null;
      pendingTextDeltasRef.current.clear();
      liveSocketRef.current?.close();
      liveSocketRef.current = null;
      liveSocketSessionIdRef.current = null;
      livePlayerRef.current?.stop();
      setMessages([]);
      setIsStarted(false);
      setLoading(false);
      setVoiceState("idle");
      setRetryText(null);
      setError(null);
    }
    if (sessionId) void refreshTimelineMessages(sessionId);
  }, [refreshTimelineMessages, sessionId]);

  const canCheckSessionRef = useRef(false);
  canCheckSessionRef.current = !loading && !liveConversation && !microphoneStarting
    && !sessionStarting && !newDialogPending && voiceState === "idle";
  const dialogHasMessagesRef = useRef(false);
  dialogHasMessagesRef.current = messages.length > 0 || isStarted;

  useEffect(() => {
    if (!isActive || !sessionId || !onCheckSession) return;
    let pending = false;
    const check = () => {
      if (pending || !canCheckSessionRef.current || document.visibilityState === "hidden") return;
      pending = true;
      void onCheckSession().catch(() => {
        // Keep the saved conversation visible until the core is reachable.
      }).finally(() => { pending = false; });
    };
    // Covers returning from another section, restoring a window, and sleep.
    if (dialogHasMessagesRef.current) check();
    const timer = window.setInterval(check, 60_000);
    window.addEventListener("focus", check);
    document.addEventListener("visibilitychange", check);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", check);
      document.removeEventListener("visibilitychange", check);
    };
  }, [isActive, sessionId, onCheckSession]);

  useEffect(() => {
    if (!sessionId) return;
    for (const event of events) {
      if (
        (event.type !== "coding.review_notification" && event.type !== "coding.attention_notification")
        || handledCodingReviewEventIdsRef.current.has(event.id)
      ) {
        continue;
      }
      handledCodingReviewEventIdsRef.current.add(event.id);
      if (getStringMetadata(event, "session_id") !== sessionId) continue;
      const messageId = getStringMetadata(event, "message_id");
      const content = getStringMetadata(event, "notification");
      const voiceUtteranceId = getStringMetadata(event, "voice_utterance_id");
      const voiceRequestId = getStringMetadata(event, "voice_request_id");
      if (!messageId || !content) continue;
      setMessages((current) => {
        if (
          current.some((message) => message.id === messageId)
          || (voiceUtteranceId && current.some((message) => message.utteranceId === voiceUtteranceId))
        ) {
          return current;
        }
        return [...current, {
          id: messageId,
          role: "assistant",
          content,
          utteranceId: voiceUtteranceId ?? undefined,
          voiceRequestId: voiceRequestId ?? undefined,
          ttsStatus: voiceRequestId ? "queued" : undefined,
        }];
      });
    }
  }, [events, sessionId]);

  useEffect(() => {
    if (!import.meta.env.DEV || !liveConversation || !settings?.conversation_diagnostics_enabled) {
      setConversationDebug(null);
      return;
    }
    let active = true;
    const refresh = () => {
      if (!sessionId || document.hidden) return;
      void getConversationDebug(sessionId)
        .then((snapshot) => { if (active) setConversationDebug(snapshot); })
        .catch(() => { if (active) setConversationDebug(null); });
    };
    refresh();
    const timer = window.setInterval(refresh, 2000);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [liveConversation, sessionId, settings?.conversation_diagnostics_enabled]);

  const useNativeVoice = isDesktopManaged() && Boolean(readiness?.native_audio);
  const useNativeVoiceRef = useRef(useNativeVoice);
  useNativeVoiceRef.current = useNativeVoice;
  useEffect(() => {
    if (typeof settings?.voice_volume === "number" && settings.voice_volume > 0.001) {
      lastNativeVolumeRef.current = settings.voice_volume;
    }
  }, [settings?.voice_volume]);

  const liveVoiceSupported = useNativeVoice || (
    typeof navigator !== "undefined"
    && Boolean(navigator.mediaDevices?.getUserMedia)
    && typeof AudioWorkletNode !== "undefined"
  );
  const preparationPhase = readiness?.voice_preparation?.phase;
  const voicePaused = gameModeVoicePaused || Boolean(readiness?.game_mode_voice_paused);
  const ttsPaused = voicePaused || gameModeTtsPaused || Boolean(readiness?.tts_paused);
  const voicePausedRef = useRef(voicePaused);
  const ttsPausedRef = useRef(ttsPaused);
  const voicePauseRevision = useRef(0);
  voicePausedRef.current = voicePaused;
  ttsPausedRef.current = ttsPaused;
  const liveReady = voiceModelsReady(readiness) && !voicePaused;
  const liveStatusLabel = voicePaused
    ? (readiness?.game_mode_transitioning ? "Выгружаю голосовые модели" : "Голосовые модели выгружены")
    : preparationPhase === "unloading"
    ? "Выгружаю голосовые модели"
    : preparationPhase === "unloaded"
      ? "Голосовые модели выгружены"
      : preparationPhase === "failed" || readiness?.stt === "failed" || readiness?.tts === "failed" || readiness?.vad === "failed"
    ? "Голос недоступен"
    : liveReady
      ? "Голос готов"
      : "Голос загружается";
  const browserSpeechSupported =
    typeof window !== "undefined" &&
    "speechSynthesis" in window &&
    "SpeechSynthesisUtterance" in window;
  const selectedInputDeviceId = settings?.voice_input_device_id ?? "";
  const selectedOutputDeviceId = settings?.voice_output_device_id ?? "";
  // A concrete output requires Web Audio/HTML audio routing. In that mode the
  // avatar remains visually in sync but its Unity AudioSource is muted by the
  // backend, so the browser is the only audible playback owner.
  const routeAvatarAudioThroughDesktop = Boolean(selectedOutputDeviceId && canSelectAudioOutput());
  const avatarOwnsAudio = Boolean(
    !isDesktopApp()
    && avatarStatus?.enabled
    && avatarStatus.client_count > 0
    && !routeAvatarAudioThroughDesktop,
  );

  useEffect(() => {
    if (!avatarStatus?.enabled || isDesktopApp()) return;
    muteQueueRef.current = muteQueueRef.current.catch(() => {}).then(() => requestJson("/avatar/audio/mute", {
      method: "POST", body: JSON.stringify({muted: soundMuted}),
    })).catch(() => setError("Не удалось применить выключение звука к аватару."));
  }, [soundMuted, selectedOutputDeviceId, avatarStatus?.enabled, avatarStatus?.client_count]);

  useEffect(() => {
    avatarOwnsAudioRef.current = avatarOwnsAudio;
  }, [avatarOwnsAudio]);

  useEffect(() => {
    let cancelled = false;
    const applyOutput = async () => {
      try {
        if (activeAudioRef.current) {
          await setAudioElementOutput(activeAudioRef.current, selectedOutputDeviceId);
        }
        await livePlayerRef.current?.setOutputDevice(selectedOutputDeviceId);
      } catch (outputError) {
        if (!cancelled) {
          setError(outputError instanceof Error
            ? `Не удалось переключить вывод звука: ${outputError.message}`
            : "Не удалось переключить вывод звука");
        }
      }
    };
    void applyOutput();
    return () => { cancelled = true; };
  }, [selectedOutputDeviceId]);

  const activeInputDeviceRef = useRef(selectedInputDeviceId);
  useEffect(() => {
    if (useNativeVoice) {
      activeInputDeviceRef.current = selectedInputDeviceId;
      return;
    }
    if (activeInputDeviceRef.current === selectedInputDeviceId) return;
    activeInputDeviceRef.current = selectedInputDeviceId;
    if (!liveConversation || !vadRecorderRef.current || !pcmInputRef.current || voicePausedRef.current || liveConnectingRef.current) {
      return;
    }
    let cancelled = false;
    const switchInputDevice = async () => {
      const oldRecorder = vadRecorderRef.current;
      const input = pcmInputRef.current;
      if (!oldRecorder || !input) return;
      oldRecorder.stop();
      cancelPendingBargeIn();
      const nextRecorder = new BrowserVadRecorder();
      vadRecorderRef.current = nextRecorder;
      try {
        const capture = await nextRecorder.start(
          (pcm16) => { if (!cancelled && !voicePausedRef.current) pcmInputRef.current?.sendPcm(pcm16); },
          (nextState, event) => {
            if (cancelled || voicePausedRef.current) return;
            browserVadRef.current?.(nextState, event);
          },
          "live",
          selectedInputDeviceId,
        );
        if (cancelled) {
          nextRecorder.stop();
          return;
        }
        await input.connect(capture.sampleRate, settings?.voice_language ?? "ru", capture);
        if (!cancelled) {
          updateConversationStatus("Микрофон включён");
        }
      } catch {
        if (!cancelled) {
          nextRecorder.stop();
          setError("Не удалось переключить микрофон.");
        }
      }
    };
    void switchInputDevice();
    return () => { cancelled = true; };
  }, [cancelPendingBargeIn, liveConversation, selectedInputDeviceId, settings?.voice_language, updateConversationStatus, useNativeVoice]);

  const stopVoicePlayback = useCallback((except?: HTMLAudioElement) => {
    if (typeof window !== "undefined" && "speechSynthesis" in window) {
      window.speechSynthesis.cancel();
    }

    const activeAudio = activeAudioRef.current;
    if (activeAudio && activeAudio !== except) {
      activeAudio.pause();
      activeAudio.currentTime = 0;
    }
    activeAudioRef.current = except ?? null;
    setActiveAudioElement(except ?? null);
  }, []);

  const rememberInterrupted = useCallback((id: string) => {
    const ids = interruptedUtteranceIdsRef.current;
    ids.add(id);
    if (ids.size > 32) {
      const oldest = ids.values().next().value;
      if (oldest !== undefined) ids.delete(oldest);
    }
  }, []);

  useEffect(() => {
    setDesktopDocumentBusy(false);
    setDesktopSubtitleCue("");
    activeNativeUtteranceIdRef.current = null;
    nativePlaybackGenerationRef.current = null;
    latestStartedUtteranceRef.current = null;
    clearPlaybackSubtitleState();
    setSubtitleUtteranceId(null);
    setSubtitleInterrupted(false);
  }, [sessionId, clearPlaybackSubtitleState]);

  useEffect(() => {
    if (!voicePaused) return;
    voicePauseRevision.current++;
    cancelPendingBargeIn();
    if (useNativeVoiceRef.current && nativeVoiceActiveRef.current) {
      nativeVoiceLocalChangeAtRef.current = Date.now();
      nativeVoiceStateRevisionRef.current++;
      nativeMicRequestRevisionRef.current++;
      nativeVoiceActiveRef.current = false;
      void stopNativeVoice().catch(() => undefined);
    }
    vadRecorderRef.current?.stop();
    pcmInputRef.current?.close(false);
    vadRecorderRef.current = null;
    pcmInputRef.current = null;
    setLiveConversation(false);
    if (!useNativeVoiceRef.current) setMicrophoneMuted(false);
    clearLiveSttTranscript();
    setVoiceState(current => current === "thinking" ? current : "idle");
    notify.dismiss("voice-microphone-startup");
  }, [voicePaused, cancelPendingBargeIn, clearLiveSttTranscript]);

  useEffect(() => {
    if (!ttsPaused) return;
    if (activeNativeUtteranceIdRef.current) rememberInterrupted(activeNativeUtteranceIdRef.current);
    activeNativeUtteranceIdRef.current = null;
    liveSpeechEnabledRef.current = false;
    livePlayerRef.current?.stop();
    stopVoicePlayback();
    playbackCoordinatorRef.current.cancel();
    clearAvatarSubtitleTimer();
    clearPlaybackSubtitleState();
    setSubtitleInterrupted(true);
    setVoiceState(current => current === "thinking" ? current : "idle");
  }, [ttsPaused, stopVoicePlayback, clearAvatarSubtitleTimer, clearPlaybackSubtitleState, rememberInterrupted]);

  const interruptAssistantSpeech = useCallback(() => {
    cancelPendingBargeIn();
    const socket = liveSocketRef.current;
    const utteranceId = activeNativeUtteranceIdRef.current ?? socket?.activeUtteranceId ?? undefined;
    if (utteranceId) rememberInterrupted(utteranceId);
    activeNativeUtteranceIdRef.current = null;
    setSubtitleInterrupted(true);
    clearAvatarSubtitleTimer();
    clearPlaybackSubtitleState();
    // Local audio must stop before waiting for either WebSocket or REST I/O.
    stopVoicePlayback();
    livePlayerRef.current?.stop();
    // Native audio can outlive the socket’s active generation. A cancel
    // without an ID could land after the next message and stop its audio.
    const sentOverLiveSocket = Boolean(utteranceId && socket?.activeUtteranceId === utteranceId && socket.cancel());
    socket?.clearActive();
    playbackCoordinatorRef.current.cancel();
    setLoading(false);
    setVoiceState("idle");
    // A live socket normally carries the cancellation.  REST covers a batch
    // fallback (or a temporarily disconnected socket), including Unity audio.
    if (!sentOverLiveSocket && sessionId) {
      void interruptVoiceSession(sessionId, utteranceId).catch(() => undefined);
    }
  }, [sessionId, stopVoicePlayback, clearAvatarSubtitleTimer, clearPlaybackSubtitleState, cancelPendingBargeIn, rememberInterrupted]);

  // Both the initial microphone and a replacement device use the same
  // confirmation delay. A short noise must leave playback and its cue intact.
  browserVadRef.current = (state, event) => {
    if (state !== "speech") cancelPendingBargeIn();
    const utteranceId = liveSocketRef.current?.activeUtteranceId;
    if (event === "speech_started") {
      const recording = () => {
        setVoiceState("recording");
        updateConversationStatus("Слышу вас");
      };
      if (!utteranceId) {
        recording();
        return;
      }
      const confirmationMs = { low: 650, balanced: 450, high: 300 }[
        settings?.live_conversation_interruption_sensitivity ?? "balanced"
      ];
      cancelPendingBargeIn();
      bargeInTimerRef.current = window.setTimeout(() => {
        bargeInTimerRef.current = null;
        if (liveSocketRef.current?.activeUtteranceId !== utteranceId) return;
        interruptAssistantSpeech();
        recording();
      }, confirmationMs);
    } else if (event === "speech_ended" && !utteranceId) {
      setVoiceState("transcribing");
    }
  };

  const playMuteTone = useCallback((muted: boolean) => {
    try {
      const AudioContextConstructor = globalThis.AudioContext
        ?? (globalThis as typeof globalThis & { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
      if (!AudioContextConstructor) return;
      const context = new AudioContextConstructor();
      const oscillator = context.createOscillator();
      const gain = context.createGain();
      const now = context.currentTime;
      oscillator.type = "sine";
      oscillator.frequency.setValueAtTime(muted ? 220 : 520, now);
      gain.gain.setValueAtTime(0.0001, now);
      gain.gain.exponentialRampToValueAtTime(0.025, now + 0.008);
      gain.gain.exponentialRampToValueAtTime(0.0001, now + 0.055);
      oscillator.connect(gain).connect(context.destination);
      oscillator.start(now);
      oscillator.stop(now + 0.06);
      oscillator.addEventListener("ended", () => { void context.close(); }, { once: true });
    } catch {
      // Audio feedback is optional and must never block microphone control.
    }
  }, []);

  const playAudioUrl = useCallback(
    async (audioUrl: string): Promise<boolean> => {
      if (soundMuted || ttsPausedRef.current) return false;
      stopVoicePlayback();
      const audio = new Audio(audioUrl);
      audio.playbackRate = 1;
      activeAudioRef.current = audio;
      audio.onended = () => {
        if (activeAudioRef.current === audio) {
          activeAudioRef.current = null;
          setActiveAudioElement(null);
          setVoiceState("idle");
        }
      };
      audio.onerror = () => {
        if (activeAudioRef.current === audio) {
          activeAudioRef.current = null;
          setActiveAudioElement(null);
          setVoiceState("error");
        }
      };

      try {
        await setAudioElementOutput(audio, selectedOutputDeviceId);
        if (ttsPausedRef.current || activeAudioRef.current !== audio) return false;
        try {
          audioAnalyzer.attachAudioElement(audio);
        } catch {
          // Analyzer connection optional
        }
        await audio.play();
        if (ttsPausedRef.current || activeAudioRef.current !== audio) {
          audio.pause();
          return false;
        }
        setActiveAudioElement(audio);
        setVoiceState("speaking");
        return true;
      } catch {
        if (activeAudioRef.current === audio) {
          activeAudioRef.current = null;
          setActiveAudioElement(null);
          setVoiceState("error");
        }
        return false;
      }
    },
    [selectedOutputDeviceId, settings?.voice_playback_rate, soundMuted, stopVoicePlayback],
  );

  const speakTextInBrowser = useCallback(
    (text: string): boolean => {
      if (soundMuted || !browserSpeechSupported || ttsPausedRef.current) {
        return false;
      }
      stopVoicePlayback();
      const utterance = new SpeechSynthesisUtterance(text);
      utterance.lang = settings?.voice_language === "en" ? "en-US" : "ru-RU";
      utterance.rate = settings?.voice_playback_rate ?? 1;
      utterance.onstart = () => { setVoiceState("speaking"); };
      utterance.onend = () => { setVoiceState("idle"); };
      utterance.onerror = () => { setVoiceState("idle"); };
      window.speechSynthesis.speak(utterance);
      return true;
    },
    [browserSpeechSupported, settings?.voice_language, settings?.voice_playback_rate, soundMuted, stopVoicePlayback],
  );

  const setSoundMutedFromNative = useCallback((muted: boolean) => {
    soundMutedRef.current = muted;
    setSoundMuted(muted);
    if (activeAudioRef.current) activeAudioRef.current.muted = muted;
    livePlayerRef.current?.setMuted(muted);
    if (muted && typeof speechSynthesis !== "undefined") speechSynthesis.cancel();
  }, []);

  const toggleSoundMute = useCallback(() => {
    const previous = soundMutedRef.current;
    const next = !previous;
    const actionRevision = ++nativeSoundRequestRevisionRef.current;
    nativeVoiceLocalChangeAtRef.current = Date.now();
    const stateRevision = ++nativeVoiceStateRevisionRef.current;
    setSoundMutedFromNative(next);
    if (useNativeVoiceRef.current) {
      void setNativeVoiceVolume(next ? 0 : lastNativeVolumeRef.current).catch(() => {
        if (nativeSoundRequestRevisionRef.current !== actionRevision
          || nativeVoiceStateRevisionRef.current !== stateRevision) return;
        setSoundMutedFromNative(previous);
        setError("Не удалось переключить звук Iris");
      });
    }
  }, [setSoundMutedFromNative]);

  const ensureLivePlayer = useCallback(() => {
    if (!livePlayerRef.current) {
      livePlayerRef.current = new TTSStreamPlayer(
        (startedUtteranceId) => {
          clearLiveSttTranscript();
          liveAudioStartedRef.current = true;
          liveSocketRef.current?.send("playback.started", {
            utterance_id: startedUtteranceId || liveSocketRef.current?.activeUtteranceId,
          });
          setVoiceState("speaking");
        },
        (finishedUtteranceId) => {
          clearLiveSttTranscript();
          clearPlaybackSubtitleState();
          const resolvedUtteranceId = finishedUtteranceId || liveSocketRef.current?.activeUtteranceId;
          liveSocketRef.current?.send("playback.finished", {
            utterance_id: resolvedUtteranceId,
          });
          playbackCoordinatorRef.current.release(playbackCoordinatorRef.current.snapshot());
          liveSocketRef.current?.clearActive();
          setLoading(false);
          setVoiceState("idle");
        },
        (playerError) => {
          clearLiveSttTranscript();
          clearPlaybackSubtitleState();
          livePlayerRef.current?.stop();
          playbackCoordinatorRef.current.cancel();
          liveSocketRef.current?.cancel();
          setError(`Не удалось воспроизвести ответ: ${playerError.message}`);
          setLoading(false);
          setVoiceState("error");
        },
        {
          prebufferSegments: settings?.voice_live_playback_prebuffer_segments ?? 1,
          prebufferMs: settings?.voice_live_playback_prebuffer_ms ?? 0,
          playbackRate: 1,
          startLeadMs: settings?.voice_live_playback_start_lead_ms ?? 30,
          outputDeviceId: selectedOutputDeviceId,
          onTiming: (timing) => {
            liveSocketRef.current?.send("playback.timing", { ...timing });
          },
        },
        (gapMs) => {
          liveSocketRef.current?.send("playback.underrun", { underrun_ms: gapMs });
        },
        (text) => {
          liveSocketRef.current?.send("playback.segment.finished", {
            text,
            generation: activeVoiceGenerationRef.current,
          });
        },
        (segmentId, decodeMs) => {
          liveSocketRef.current?.send("playback.segment.decoded", {
            segment_id: segmentId,
            decode_ms: decodeMs,
          });
        },
        (text, durationSeconds, segmentId) => {
          applyPlaybackSubtitleSegment(text, durationSeconds, segmentId);
        },
      );
    }
    livePlayerRef.current.updateOptions({
      prebufferSegments: settings?.voice_live_playback_prebuffer_segments ?? 1,
      prebufferMs: settings?.voice_live_playback_prebuffer_ms ?? 0,
      playbackRate: 1,
      startLeadMs: settings?.voice_live_playback_start_lead_ms ?? 30,
      outputDeviceId: selectedOutputDeviceId,
    });
    livePlayerRef.current.setMuted(soundMutedRef.current);
    return livePlayerRef.current;
  }, [
    applyPlaybackSubtitleSegment,
    clearLiveSttTranscript,
    clearPlaybackSubtitleState,
    selectedOutputDeviceId,
    settings?.voice_live_playback_prebuffer_ms,
    settings?.voice_live_playback_prebuffer_segments,
    settings?.voice_live_playback_start_lead_ms,
  ]);

  const ensureLiveOutput = useCallback(async (withAudio: boolean) => {
    if (!sessionId) throw new Error("Сессия ещё создаётся");
    const player = withAudio && !ttsPausedRef.current ? ensureLivePlayer() : null;
    // A conversation reset gives the microphone a new session URL. Reusing an
    // output socket from the previous session leaves STT working but gives the
    // backend no matching channel on which to stream its answer.
    if (liveSocketSessionIdRef.current !== sessionId) {
      liveSocketRef.current?.close();
      liveSocketRef.current = null;
      liveSocketSessionIdRef.current = null;
    }
    if (!liveSocketRef.current) {
      const onEvent = (event: VoiceServerEvent) => {
        if (event.type === "voice.utterance.started") {
          if (interruptedUtteranceIdsRef.current.has(event.utterance_id)) {
            liveSocketRef.current?.clearActive();
            return;
          }
          if (!activeNativeUtteranceIdRef.current) {
            clearPlaybackSubtitleState();
            setSubtitleUtteranceId(event.utterance_id);
            setSubtitleInterrupted(false);
          }
          latestStartedUtteranceRef.current = event.utterance_id;
          setCompletedSubtitleUtterance(null);
          clearLiveSttTranscript();
          clearAvatarSubtitleTimer();
          avatarSubtitleUsesBoundariesRef.current = false;
          activeVoiceGenerationRef.current = event.generation;
          liveSpeechEnabledRef.current = event.audio_enabled !== false && !ttsPausedRef.current;
          liveSocketRef.current?.activate(event.utterance_id);
          if (liveSpeechEnabledRef.current) {
            const player = ensureLivePlayer();
            void player.unlock().catch(() => undefined);
            playbackCoordinatorRef.current.acquire(
              avatarOwnsAudioRef.current ? "unity" : "desktop_ui",
              event.utterance_id,
            );
            liveSocketRef.current?.send("playback.owner", {
              utterance_id: event.utterance_id,
              owner: avatarOwnsAudioRef.current ? "unity" : "desktop_ui",
              muted: soundMutedRef.current,
            });
            player.begin(event.utterance_id);
          }
          setVoiceState(activeNativeUtteranceIdRef.current ? "speaking" : "thinking");
        } else if (event.type === "voice.metadata") {
          clearLiveSttTranscript();
          const nextEmotion = event.emotion ?? "neutral";
          liveMetadataRef.current = {
            emotion: nextEmotion,
            intent: event.intent ?? "unknown",
          };
          setLiveVoiceEmotion(nextEmotion);
          if (nextEmotion && nextEmotion !== "neutral") {
            setPersistentEmotion(nextEmotion);
          }
          setMessages((current) => current.map((message) =>
            message.utteranceId === event.utterance_id
              ? { ...message, emotion: event.emotion, intent: event.intent }
              : message,
          ));
        } else if (event.type === "voice.text.delta" && event.delta) {
          clearLiveSttTranscript();
          queueTextDelta(event.utterance_id, event.delta);
        } else if (event.type === "voice.text.completed") {
          clearLiveSttTranscript();
          flushPendingTextDeltas();
          setCompletedSubtitleUtterance(event.utterance_id);
          showMemoryUpdates(event.memory_updates);
        } else if (event.type === "tts.segment.started") {
          clearLiveSttTranscript();
          latestPlaybackSegmentRef.current = event.text ?? "";
          if (event.segment_id !== undefined) {
            if (event.text) {
              playbackSegmentTextsRef.current[event.segment_id] = event.text;
            }
            playbackSegmentMetaRef.current[event.segment_id] = {
              partId: event.part_id ?? event.segment_id,
              partChunkIndex: event.part_chunk_index ?? 0,
              partFinal: event.part_final ?? (event.stream_mode !== "native"),
              streamMode: event.stream_mode,
              spokenTextLength: event.spoken_text_length,
              text: event.text ?? "",
            };
          }
          liveSocketRef.current?.send("playback.segment.started", {
            text: event.text ?? "",
            generation: event.generation,
          });
        } else if (event.type === "tts.segment.finished") {
          if (event.segment_id !== undefined && event.duration_seconds !== undefined) {
            playbackSegmentDurationsRef.current[event.segment_id] = event.duration_seconds;
            const meta = playbackSegmentMetaRef.current[event.segment_id];
            if (meta?.streamMode === "native") {
              const progress = (nativePartProgressRef.current[meta.partId] ??= {
                chunkDurations: {},
                playedChunks: new Set<number>(),
                playedOffsetSeconds: 0,
                knownTotalSeconds: 0,
                finalReceived: false,
                text: meta.text,
              });
              progress.chunkDurations[event.segment_id] = event.duration_seconds;
              progress.knownTotalSeconds = Object.values(progress.chunkDurations).reduce(
                (sum, value) => sum + value,
                0,
              );
              if (meta.partFinal) {
                progress.finalReceived = true;
              }
            }
          }
        } else if (event.type === "avatar.playback.started") {
          clearLiveSttTranscript();
          setVoiceState("speaking");
          startAvatarSubtitleFallback();
        } else if (event.type === "avatar.playback.segment.started") {
          flushPendingTextDeltas();
          clearLiveSttTranscript();
          avatarSubtitleUsesBoundariesRef.current = true;
          clearAvatarSubtitleTimer();
          applyPlaybackSubtitleSegment(
            event.text ?? "",
            event.segment_id === undefined
              ? 0
              : (playbackSegmentDurationsRef.current[event.segment_id] ?? 0),
            event.segment_id,
          );
          setVoiceState("speaking");
        } else if (event.type === "voice.utterance.finished") {
          clearLiveSttTranscript();
          if (!liveSpeechEnabledRef.current) {
            liveSocketRef.current?.clearActive();
            setLoading(false);
            if (!activeNativeUtteranceIdRef.current) setVoiceState("idle");
          } else if (!avatarOwnsAudioRef.current) {
            livePlayerRef.current?.finish(event.utterance_id);
          }
        } else if (event.type === "avatar.playback.finished") {
          if (activeNativeUtteranceIdRef.current && activeNativeUtteranceIdRef.current !== event.utterance_id) {
            liveSocketRef.current?.clearActive();
            setLoading(false);
            return;
          }
          clearLiveSttTranscript();
          clearAvatarSubtitleTimer();
          clearPlaybackSubtitleState();
          playbackCoordinatorRef.current.release(playbackCoordinatorRef.current.snapshot());
          liveSocketRef.current?.clearActive();
          setLoading(false);
          setVoiceState("idle");
        } else if (event.type === "avatar.playback.failed") {
          if (activeNativeUtteranceIdRef.current && activeNativeUtteranceIdRef.current !== event.utterance_id) {
            liveSocketRef.current?.clearActive();
            setLoading(false);
            setError(event.message ?? "Не удалось воспроизвести голос Ирис");
            return;
          }
          clearLiveSttTranscript();
          clearAvatarSubtitleTimer();
          clearPlaybackSubtitleState();
          playbackCoordinatorRef.current.cancel();
          liveSocketRef.current?.clearActive();
          setError(event.message ?? "Не удалось воспроизвести голос Ирис");
          setLoading(false);
          setVoiceState("error");
        } else if (event.type === "voice.utterance.cancelled") {
          if (activeNativeUtteranceIdRef.current && activeNativeUtteranceIdRef.current !== event.utterance_id) {
            liveSocketRef.current?.clearActive();
            setLoading(false);
            return;
          }
          setSubtitleInterrupted(true);
          clearLiveSttTranscript();
          clearAvatarSubtitleTimer();
          clearPlaybackSubtitleState();
          flushPendingTextDeltas();
          livePlayerRef.current?.stop();
          stopVoicePlayback();
          playbackCoordinatorRef.current.cancel();
          liveSocketRef.current?.clearActive();
          setLoading(false);
          setVoiceState("idle");
        } else if (event.type === "voice.error") {
          clearLiveSttTranscript();
          flushPendingTextDeltas();
          if (activeNativeUtteranceIdRef.current && activeNativeUtteranceIdRef.current !== event.utterance_id) {
            liveSocketRef.current?.clearActive();
            setLoading(false);
            setError(event.message ?? event.code ?? "Не удалось выполнить голосовой запрос");
            return;
          }
          livePlayerRef.current?.stop();
          playbackCoordinatorRef.current.cancel();
          liveSocketRef.current?.clearActive();
          setError(event.message ?? event.code ?? "Не удалось выполнить голосовой запрос");
          setLoading(false);
          setVoiceState("error");
          if (liveSpeechEnabledRef.current && !liveAudioStartedRef.current) {
            setMessages((current) => {
              const message = current.find((item) => item.utteranceId === event.utterance_id);
              if (message) speakTextInBrowser(message.content);
              return current;
            });
          }
        }
      };
      liveSocketRef.current = new VoiceSocketClient(
        voiceWebSocketUrl(sessionId),
        onEvent,
        (audio, segment) => {
          if (
            !ttsPausedRef.current && segment.segment_id !== undefined
            && playbackCoordinatorRef.current.isOwner("desktop_ui", segment.utterance_id)
          ) {
            void livePlayerRef.current?.enqueue(
              segment.utterance_id, segment.segment_id, audio, segment,
            ).catch(() => undefined);
          }
        },
        (state) => {
          if (currentSessionRef.current !== sessionId) return;
          if (state === "disconnected") {
            outputDisconnectRevisionRef.current++;
            flushPendingTextDeltas();
            // The native renderer continues while the text socket reconnects.
            if (activeNativeUtteranceIdRef.current) {
              setLoading(false);
              return;
            }
            clearAvatarSubtitleTimer();
            clearPlaybackSubtitleState();
            livePlayerRef.current?.stop();
            stopVoicePlayback();
            playbackCoordinatorRef.current.cancel();
            setLoading(false);
            setVoiceState("idle");
            setError("Соединение прервано. Восстанавливаем связь с Ирис.");
          } else {
            void refreshTimelineMessages(sessionId);
          }
        },
      );
      liveSocketSessionIdRef.current = sessionId;
    }
    await player?.unlock();
    await liveSocketRef.current.connect();
  }, [applyPlaybackSubtitleSegment, clearAvatarSubtitleTimer, clearLiveSttTranscript, clearPlaybackSubtitleState, ensureLivePlayer, flushPendingTextDeltas, queueTextDelta, refreshTimelineMessages, sessionId, showMemoryUpdates, speakTextInBrowser, startAvatarSubtitleFallback, stopVoicePlayback]);

  const ensureLiveOutputRef = useRef(ensureLiveOutput);
  ensureLiveOutputRef.current = ensureLiveOutput;

  useEffect(() => () => {
    chatRevisionRef.current++;
    if (replyRecoveryTimerRef.current !== null) clearTimeout(replyRecoveryTimerRef.current);
    livePlayerRef.current?.stop();
    liveSocketRef.current?.close();
    liveSocketRef.current = null;
    liveSocketSessionIdRef.current = null;
    vadRecorderRef.current?.stop();
    pcmInputRef.current?.close();
    if (pendingTextDeltaTimerRef.current !== null) {
      window.clearTimeout(pendingTextDeltaTimerRef.current);
    }
    clearAvatarSubtitleTimer();
  }, [clearAvatarSubtitleTimer]);

  useEffect(() => () => stopVoicePlayback(), [stopVoicePlayback]);

  const applyTtsStatus = useCallback((status: VoiceTtsStatusResponse) => {
    setMessages((current) =>
      current.map((message) => {
        if (message.voiceRequestId !== status.voice_request_id) {
          return message;
        }

        if (status.status === "ready" && status.audio_url) {
          return {
            ...message,
            audioUrl: resolveApiUrl(status.audio_url),
            ttsStatus: "ready",
            ttsError: undefined,
          };
        }

        if (status.status === "failed") {
          return {
            ...message,
            ttsStatus: "failed",
            ttsError: browserSpeechSupported
              ? undefined
              : "TTS failed; no browser speech support",
          };
        }

        return {
          ...message,
          ttsStatus: status.status,
          ttsError:
            status.status === "queued" ? "Аудио ещё создаётся" : message.ttsError,
        };
      }),
    );
  }, [browserSpeechSupported]);

  const syncVoiceTtsStatus = useCallback(
    async (voiceRequestId: string): Promise<VoiceTtsStatusResponse | null> => {
      try {
        const status = await getVoiceTtsStatus(voiceRequestId);
        applyTtsStatus(status);
        return status;
      } catch (statusError) {
        setMessages((current) =>
          current.map((message) =>
            message.voiceRequestId === voiceRequestId
              ? {
                  ...message,
                  ttsError:
                    statusError instanceof Error
                      ? statusError.message
                      : "Не удалось проверить статус аудио",
                }
              : message,
          ),
        );
        return null;
      }
    },
    [applyTtsStatus],
  );

  const pollVoiceTtsStatus = useCallback(
    async (voiceRequestId: string): Promise<VoiceTtsStatusResponse | null> => {
      const started = Date.now();
      while (Date.now() - started < 30000) {
        const status = await syncVoiceTtsStatus(voiceRequestId);
        if (status?.status === "ready" || status?.status === "failed") {
          return status;
        }
        await new Promise((resolve) => window.setTimeout(resolve, 500));
      }
      return null;
    },
    [syncVoiceTtsStatus],
  );

  useEffect(() => {
    if (!sessionId) return;
    for (const event of events) {
      if (event.type !== "coding.review_notification" && event.type !== "coding.attention_notification") {
        continue;
      }
      const voiceRequestId = getStringMetadata(event, "voice_request_id");
      const content = getStringMetadata(event, "notification");
      if (!voiceRequestId || !content || handledCodingSpeechRequestIdsRef.current.has(voiceRequestId)) {
        continue;
      }
      handledCodingSpeechRequestIdsRef.current.add(voiceRequestId);
      void pollVoiceTtsStatus(voiceRequestId).then((status) => {
        if (status?.status === "ready" && status.audio_url) {
          if (!avatarOwnsAudio) {
            void playAudioUrl(resolveApiUrl(status.audio_url));
          }
        } else if (status?.status === "failed" && browserSpeechSupported) {
          speakTextInBrowser(content);
        }
      });
    }
  }, [avatarOwnsAudio, browserSpeechSupported, events, playAudioUrl, pollVoiceTtsStatus, sessionId, speakTextInBrowser]);

  const scrollTimerRef = useRef<number | null>(null);
  useEffect(() => {
    if (!isActive || !messages.length || messages.at(-1)?.fromHistory || scrollTimerRef.current !== null) return;
    // Streaming text can arrive many times per frame. Coalesce layout reads
    // and writes so a long answer does not enqueue a smooth scroll animation
    // for every token.
    scrollTimerRef.current = window.setTimeout(() => {
      scrollTimerRef.current = null;
      listRef.current?.scrollTo({
        top: listRef.current.scrollHeight,
        behavior: "auto",
      });
    }, 32);
  }, [isActive, messages]);

  const lastMessageCountRef = useRef(0);
  useEffect(() => {
    if (messages.length > lastMessageCountRef.current && listRef.current) {
      const messageElements = listRef.current.querySelectorAll<HTMLElement>(".message");
      if (messageElements.length > 0) {
        const newest = messageElements[messageElements.length - 1];
        if (newest) {
          animateMessagePop(newest);
        }
      }
    }
    lastMessageCountRef.current = messages.length;
  }, [messages]);

  const thinkingRef = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    if (loading && thinkingRef.current) {
      const dots = thinkingRef.current.querySelectorAll<HTMLElement>("span");
      const anim = animateThinkingWave(dots);
      return () => {
        anim?.cancel();
      };
    }
  }, [loading]);

  useEffect(() => () => {
    if (scrollTimerRef.current !== null) {
      window.clearTimeout(scrollTimerRef.current);
    }
  }, []);

  useEffect(() => {
    for (const event of events) {
      if (handledVoiceEventIdsRef.current.has(event.id)) {
        continue;
      }
      if (event.type !== "voice.tts_ready" && event.type !== "voice.tts_failed") {
        continue;
      }
      handledVoiceEventIdsRef.current.add(event.id);

      const voiceRequestId = getStringMetadata(event, "voice_request_id");
      if (!voiceRequestId) {
        continue;
      }
      const isCodingNotificationSpeech = handledCodingSpeechRequestIdsRef.current.has(voiceRequestId);

      if (event.type === "voice.tts_ready") {
        const audioUrl = getStringMetadata(event, "audio_url");
        if (!audioUrl) {
          continue;
        }
        const resolvedAudioUrl = resolveApiUrl(audioUrl);
        setMessages((current) =>
          current.map((message) =>
            message.voiceRequestId === voiceRequestId
              ? {
                  ...message,
                  audioUrl: resolvedAudioUrl,
                  ttsStatus: "ready",
                  ttsError: undefined,
                }
              : message,
          ),
        );
        if (!avatarOwnsAudio && !isCodingNotificationSpeech) {
          void playAudioUrl(resolvedAudioUrl);
        }
      } else {
        const fallbackMessage = messagesRef.current.find(
          (message) => message.voiceRequestId === voiceRequestId,
        );
        const fallbackAlreadyStarted = fallbackMessage?.ttsStatus === "browser_fallback";
        const fallbackStarted = isCodingNotificationSpeech
          ? false
          : browserSpeechSupported && fallbackAlreadyStarted
          ? true
          : browserSpeechSupported && fallbackMessage
            ? speakTextInBrowser(fallbackMessage.content)
            : false;
        setMessages((current) =>
          current.map((message) =>
            message.voiceRequestId === voiceRequestId
              ? {
                  ...message,
                  ttsStatus: fallbackStarted ? "browser_fallback" : "failed",
                  ttsError: fallbackStarted
                    ? undefined
                    : "Не удалось синтезировать голос",
                }
              : message,
          ),
        );
      }
    }
  }, [avatarOwnsAudio, browserSpeechSupported, events, playAudioUrl, speakTextInBrowser]);

  const submitText = async (inputText: string) => {
    clearLiveSttTranscript();
    const text = inputText.trim();
    if (!text || !sessionId || loading || documentBusy || desktopDocumentBusy) {
      throw new Error("Дождитесь готовности диалога или завершения обработки файла.");
    }
    flushPendingTextDeltas();
    if (replyRecoveryTimerRef.current !== null) clearTimeout(replyRecoveryTimerRef.current);
    if (activeNativeUtteranceIdRef.current || liveSocketRef.current?.activeUtteranceId) {
      interruptAssistantSpeech();
    } else {
      stopVoicePlayback();
      livePlayerRef.current?.stop();
      setSubtitleInterrupted(true);
      clearPlaybackSubtitleState();
    }

    const previousSubmission = submissionRef.current;
    const clientId = previousSubmission?.sessionId === sessionId && previousSubmission.text === text
      ? previousSubmission.id : crypto.randomUUID();
    submissionRef.current = { id: clientId, text, sessionId };
    const revision = ++chatRevisionRef.current;
    const userMessage: ChatMessage = {
      id: clientId,
      clientMessageId: clientId,
      role: "user",
      content: text,
    };
    setMessages((current) => current.some(message => message.clientMessageId === clientId || message.id === clientId) ? current : [...current, userMessage]);
    setDraft("");
    setManualComposerExtraHeight(null);
    setComposerExtraHeight(0);
    if (composerTextareaRef.current) {
      composerTextareaRef.current.style.height = "24px";
      composerTextareaRef.current.classList.remove("has-scroll");
    }
    setLoading(true);
    setError(null);
    setRetryText(null);

    const handleEditor = async (response: { editor_intent?: Parameters<typeof openEditor>[1]; editor_revision?: number | null }) => {
      if (!response.editor_intent || response.editor_revision == null) return false;
      setMessages(current => current.filter(message => message.clientMessageId !== clientId));
      try {
        await openEditor(response.editor_revision, response.editor_intent);
      } catch {
        notify.error("Редактор текста", "Не удалось открыть редактор. Проверьте, подключён ли навык.");
        if (revision === chatRevisionRef.current && currentSessionRef.current === sessionId) setDraft(text);
      }
      return true;
    };

    try {
      try {
        await ensureLiveOutput(readiness?.tts === "ready");
        liveSocketRef.current?.clearActive();
        liveAudioStartedRef.current = false;
        const disconnectRevision = outputDisconnectRevisionRef.current;
        const response = await sendLiveTextMessage(sessionId, text, clientId);
        if (revision !== chatRevisionRef.current || currentSessionRef.current !== sessionId) return;
        submissionRef.current = null;
        if (await handleEditor(response)) return;
        if (response.message_id) {
          setMessages((current) => current.map((message) =>
            message.clientMessageId === clientId ? { ...message, id: response.message_id! } : message,
          ));
        }
        if (disconnectRevision !== outputDisconnectRevisionRef.current) {
          void refreshTimelineMessages(sessionId);
          return;
        }
        if (response.replayed && response.reply) {
          setSubtitleUtteranceId(response.utterance_id);
          setSubtitleInterrupted(false);
          setMessages(current => [...current.filter(message => message.id !== response.assistant_message_id && message.utteranceId !== response.utterance_id), {
            id: response.assistant_message_id ?? response.utterance_id, role: "assistant", content: response.reply!, utteranceId: response.utterance_id,
          }]);
        }
        if (response.status && response.status !== "streaming") {
          liveSocketRef.current?.clearActive();
          if (response.status !== "completed") setError("Предыдущий ответ был прерван. Его сохранённая часть восстановлена.");
          return;
        }
        const activeUtterance = liveSocketRef.current?.activeUtteranceId;
        if ((latestStartedUtteranceRef.current === response.utterance_id && activeUtterance !== response.utterance_id)
          || (activeUtterance && activeUtterance !== response.utterance_id)) return;
        liveSocketRef.current?.activate(response.utterance_id);
        if (response.replayed && response.assistant_message_id) {
          let attempts = 0;
          const check = async () => {
            if (revision !== chatRevisionRef.current || currentSessionRef.current !== sessionId || liveSocketRef.current?.activeUtteranceId !== response.utterance_id) return;
            try {
              const snapshot = await getTimelineMessages(50, sessionId);
              if (revision !== chatRevisionRef.current || currentSessionRef.current !== sessionId || liveSocketRef.current?.activeUtteranceId !== response.utterance_id) return;
              const saved = snapshot.items.find(item => item.id === response.assistant_message_id);
              if (saved && saved.status !== "streaming") {
                flushPendingTextDeltas();
                setMessages(current => [...current.filter(item => item.id !== saved.id && item.utteranceId !== response.utterance_id), {
                  id: saved.id, role: "assistant", content: saved.content, utteranceId: response.utterance_id,
                }]);
                liveSocketRef.current?.clearActive();
                setLoading(false);
                setVoiceState("idle");
                return;
              }
            } catch { /* A later read can recover a transient failure. */ }
            if (revision !== chatRevisionRef.current || currentSessionRef.current !== sessionId || liveSocketRef.current?.activeUtteranceId !== response.utterance_id) return;
            if (++attempts < 180) replyRecoveryTimerRef.current = setTimeout(() => void check(), 1000);
            else {
              liveSocketRef.current?.clearActive();
              setLoading(false);
              setVoiceState("idle");
              setError("Не удалось восстановить ответ. Проверьте историю диалога.");
            }
          };
          void check();
        }
        setVoiceState(current => current === "speaking" ? current : "thinking");
        return;
      } catch (liveError) {
        if (!isLiveVoiceTransportError(liveError)) {
          throw liveError;
        }
        liveSocketRef.current?.close();
        liveSocketRef.current = null;
        setError("Потоковый режим недоступен: использован обычный ответ.");
      }
      const response = await sendChatMessage(sessionId, text, clientId);
      if (revision !== chatRevisionRef.current || currentSessionRef.current !== sessionId) return;
      setSubtitleUtteranceId(null);
      setSubtitleInterrupted(false);
      submissionRef.current = null;
      if (await handleEditor(response)) return;
      showMemoryUpdates(response.memory_updates);
      if (response.emotion && response.emotion !== "neutral") {
        setPersistentEmotion(response.emotion);
      }
      setMessages((current) => [
        ...current.filter(message => message.id !== response.assistant_message_id).map((message) => message.clientMessageId === clientId && response.message_id
          ? { ...message, id: response.message_id }
          : message),
        {
          id: response.assistant_message_id ?? crypto.randomUUID(),
          role: "assistant",
          content: response.reply,
          emotion: response.emotion,
          intent: response.intent,
          voiceRequestId: response.voice_request_id ?? undefined,
          ttsStatus: response.tts_status ?? undefined,
        },
      ]);
      if (response.status && response.status !== "completed") setError("Предыдущий ответ был прерван. Его сохранённая часть восстановлена.");
      if (response.voice_request_id && response.tts_status === "queued") {
        void pollVoiceTtsStatus(response.voice_request_id);
      }
      await onRefreshEvents();
    } catch (requestError) {
      if (revision !== chatRevisionRef.current || currentSessionRef.current !== sessionId) return;
      setError(requestError instanceof Error ? requestError.message : "Не удалось отправить сообщение");
      setRetryText(text);
      throw requestError;
      // A transport failure is ambiguous: the server may already have
      // accepted the client id.  Keep the optimistic user bubble so retry
      // cannot silently erase a durable turn.
    } finally {
      if (revision === chatRevisionRef.current && currentSessionRef.current === sessionId && !liveSocketRef.current?.activeUtteranceId) {
        setLoading(false);
        if (!activeNativeUtteranceIdRef.current) setVoiceState("idle");
      }
    }
  };

  const onSubmit = async (event: FormEvent) => {
    event.preventDefault();
    try { await submitText(draft); } catch { /* submitText already reports transport errors. */ }
  };

  const submitOnEnter = (event: ReactKeyboardEvent<HTMLTextAreaElement>) => {
    // Chat uses Enter for the common one-line send action.  Keep multiline
    // prompts available through Shift+Enter and never interrupt IME text
    // composition (important for Russian and other non-Latin input methods).
    if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing === true) return;
    event.preventDefault();
    event.currentTarget.form?.requestSubmit();
  };

  useEffect(() => {
    if (!useNativeVoice || !sessionId) return;
    let cancelled = false;
    const revision = nativeVoiceStateRevisionRef.current;
    void getNativeVoiceState()
      .then((state) => {
        if (cancelled || revision !== nativeVoiceStateRevisionRef.current) return;
        if (state.volume > 0.001) {
          lastNativeVolumeRef.current = state.volume;
        }
        const active = state.native_voice_active ?? state.active;
        const muted = state.muted;
        const soundMuted = state.sound_muted ?? (state.volume <= 0.001);
        setSoundMutedFromNative(soundMuted);
        nativeVoiceActiveRef.current = active;
        setLiveConversation(active);
        setMicrophoneMuted(muted);
        if (active) {
          setIsStarted(true);
          setVoiceState(state.iris_speaking ? "speaking" : "idle");
          updateConversationStatus(muted ? "Микрофон выключен" : "Микрофон включён");
          void ensureLiveOutputRef.current(false).catch(() => undefined);
        } else {
          setVoiceState("idle");
          updateConversationStatus("Live выключен");
        }
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [sessionId, setSoundMutedFromNative, updateConversationStatus, useNativeVoice]);

  useEffect(() => {
    if (!useNativeVoice || !sessionId) return;
    for (const event of events) {
      if (processedNativeEventIdsRef.current.has(event.id)) continue;
      if (!event.type.startsWith("voice.")) continue;
      const processed = processedNativeEventIdsRef.current;
      processed.add(event.id);
      // The app retains the most recent 300 events for reconnection.
      if (processed.size > 600) {
        const oldest = processed.values().next().value;
        if (oldest !== undefined) processed.delete(oldest);
      }
      const eventSession = getStringMetadata(event, "session_id");
      if (eventSession && eventSession !== sessionId && event.type !== "voice.state") {
        continue;
      }
      if (event.type === "voice.state") {
        const eventTime = Date.parse(event.created_at);
        if (Number.isFinite(eventTime) && eventTime < nativeVoiceLocalChangeAtRef.current) continue;
        nativeVoiceStateRevisionRef.current++;
        const active = typeof event.metadata?.native_voice_active === "boolean"
          ? event.metadata.native_voice_active
          : event.metadata?.active === true;
        const muted = event.metadata?.muted === true;
        const volume = typeof event.metadata?.volume === "number" ? event.metadata.volume : undefined;
        const soundMuted = typeof event.metadata?.sound_muted === "boolean"
          ? event.metadata.sound_muted
          : volume !== undefined && volume <= 0.001;
        if (volume !== undefined && volume > 0.001) lastNativeVolumeRef.current = volume;
        const soundRequestRevision = nativeSoundRequestRevisionRef.current;
        const micRequestRevision = nativeMicRequestRevisionRef.current;
        nativeVoiceActiveRef.current = active;
        setLiveConversation(active);
        setMicrophoneMuted(muted);
        if (typeof event.metadata?.sound_muted === "boolean" || volume !== undefined) {
          setSoundMutedFromNative(soundMuted);
          nativeSoundRequestRevisionRef.current = soundRequestRevision + 1;
        }
        nativeMicRequestRevisionRef.current = micRequestRevision + 1;
        if (active) {
          setIsStarted(true);
          void ensureLiveOutput(false).catch(() => undefined);
          updateConversationStatus(muted ? "Микрофон выключен" : "Микрофон включён");
        } else {
          if (activeNativeUtteranceIdRef.current) {
            rememberInterrupted(activeNativeUtteranceIdRef.current);
            activeNativeUtteranceIdRef.current = null;
            clearPlaybackSubtitleState();
            setSubtitleInterrupted(true);
          }
          setVoiceState("idle");
          updateConversationStatus("Live выключен");
        }
      } else if (event.type === "voice.speech_started") {
        clearLiveSttTranscript();
        setVoiceState("recording");
        updateConversationStatus("Слышу вас");
      } else if (event.type === "voice.turn_candidate") {
        updateConversationStatus("Проверяю конец фразы");
      } else if (event.type === "voice.turn_pending") {
        updateConversationStatus("Жду продолжения");
      } else if (event.type === "voice.turn_completed" || event.type === "voice.finalizing") {
        setVoiceState("transcribing");
        updateConversationStatus("Распознаю");
      } else if (event.type === "voice.transcript.final") {
        const text = getStringMetadata(event, "text");
        if (!text) continue;
        updateLiveSttTranscript(text, 5000);
        setMessages((current) => {
          if (current.some((msg) => msg.id === event.id)) return current;
          const tail = current[current.length - 1];
          if (tail && tail.role === "user" && tail.content.trim() === text.trim()) {
            return current;
          }
          return [
            ...current,
            { id: event.id, role: "user", content: text, speakerLabel: pendingSpeakerLabelRef.current },
          ];
        });
        setVoiceState(current => activeNativeUtteranceIdRef.current ? current : "thinking");
        updateConversationStatus("Iris отвечает");
      } else if (event.type === "voice.empty_transcript") {
        if (activeNativeUtteranceIdRef.current) continue;
        setVoiceState("idle");
        updateConversationStatus(microphoneMuted ? "Микрофон выключен" : "Микрофон включён");
      } else if (event.type === "voice.playback_started") {
        const utteranceId = getStringMetadata(event, "utterance_id");
        if (ttsPausedRef.current || (utteranceId && interruptedUtteranceIdsRef.current.has(utteranceId))) {
          continue;
        }
        nativeVoiceStateRevisionRef.current++;
        setIsStarted(true);
        if (utteranceId !== activeNativeUtteranceIdRef.current) nativePlaybackGenerationRef.current = latestStartedUtteranceRef.current;
        if (utteranceId) activeNativeUtteranceIdRef.current = utteranceId;
        if (utteranceId) setSubtitleUtteranceId(utteranceId);
        setSubtitleInterrupted(false);
        clearLiveSttTranscript();
        setVoiceState("speaking");
        updateConversationStatus("Iris отвечает");
      } else if (event.type === "voice.playback_segment_started") {
        const utteranceId = getStringMetadata(event, "utterance_id");
        if (ttsPausedRef.current || (utteranceId && interruptedUtteranceIdsRef.current.has(utteranceId))) {
          continue;
        }
        nativeVoiceStateRevisionRef.current++;
        setIsStarted(true);
        if (utteranceId !== activeNativeUtteranceIdRef.current) nativePlaybackGenerationRef.current = latestStartedUtteranceRef.current;
        if (utteranceId) activeNativeUtteranceIdRef.current = utteranceId;
        if (utteranceId) setSubtitleUtteranceId(utteranceId);
        setSubtitleInterrupted(false);
        clearLiveSttTranscript();
        setVoiceState("speaking");
        updateConversationStatus("Iris отвечает");
        const segText = getStringMetadata(event, "text");
        const rawDur = event.metadata?.duration_seconds;
        const rawSegId = event.metadata?.segment_id;
        const durationSeconds = typeof rawDur === "number" && Number.isFinite(rawDur) ? rawDur : 0;
        const segmentId = typeof rawSegId === "number" && Number.isFinite(rawSegId) ? rawSegId : undefined;
        if (segText) {
          applyPlaybackSubtitleSegment(segText, durationSeconds, segmentId);
        }
      } else if (event.type === "voice.playback_interrupted") {
        const utteranceId = getStringMetadata(event, "utterance_id");
        if (utteranceId) rememberInterrupted(utteranceId);
        // A terminal event for an earlier playback must never clear a newer
        // segment or change its speaking state.
        if (utteranceId && utteranceId !== activeNativeUtteranceIdRef.current) continue;
        nativeVoiceStateRevisionRef.current++;
        setSubtitleInterrupted(true);
        activeNativeUtteranceIdRef.current = null;
        clearPlaybackSubtitleState();
        const newerGeneration = Boolean(latestStartedUtteranceRef.current
          && latestStartedUtteranceRef.current !== nativePlaybackGenerationRef.current
          && latestStartedUtteranceRef.current !== utteranceId);
        if (!newerGeneration) setLoading(false);
        setVoiceState((current) => current === "recording" ? current : newerGeneration ? "thinking" : "idle");
        updateConversationStatus(microphoneMuted ? "Микрофон выключен" : "Микрофон включён");
      } else if (event.type === "voice.playback_finished") {
        const utteranceId = getStringMetadata(event, "utterance_id");
        if (utteranceId && utteranceId !== activeNativeUtteranceIdRef.current) {
          continue;
        }
        nativeVoiceStateRevisionRef.current++;
        activeNativeUtteranceIdRef.current = null;
        clearPlaybackSubtitleState();
        const newerGeneration = Boolean(latestStartedUtteranceRef.current
          && latestStartedUtteranceRef.current !== nativePlaybackGenerationRef.current
          && latestStartedUtteranceRef.current !== utteranceId);
        if (!newerGeneration) setLoading(false);
        setVoiceState(newerGeneration ? "thinking" : "idle");
        updateConversationStatus(microphoneMuted ? "Микрофон выключен" : "Микрофон включён");
      } else if (event.type === "voice.device_error" || event.type === "voice.error") {
        setError(getStringMetadata(event, "message") ?? event.message ?? "Ошибка голосового тракта");
        setVoiceState("idle");
      }
    }
  }, [applyPlaybackSubtitleSegment, clearLiveSttTranscript, clearPlaybackSubtitleState, ensureLiveOutput, events, microphoneMuted, rememberInterrupted, sessionId, setSoundMutedFromNative, updateConversationStatus, updateLiveSttTranscript, useNativeVoice]);

  const toggleLive = async () => {
    if (!sessionId || liveConnectingRef.current || microphoneStarting || voicePausedRef.current) return;
    if (liveConversation) {
      cancelPendingBargeIn();
      if (useNativeVoiceRef.current) {
        nativeVoiceLocalChangeAtRef.current = Date.now();
        nativeVoiceStateRevisionRef.current++;
        nativeMicRequestRevisionRef.current++;
        nativeVoiceActiveRef.current = false;
        await stopNativeVoice().catch(() => undefined);
      }
      vadRecorderRef.current?.stop();
      pcmInputRef.current?.close();
      pcmInputRef.current = null;
      vadRecorderRef.current = null;
      if (!useNativeVoiceRef.current) setMicrophoneMuted(false);
      setLiveConversation(false);
      setVoiceState("idle");
      updateConversationStatus("Live выключен");
      return;
    }
    if (!liveVoiceSupported) {
      notify.error("Микрофон недоступен", "Браузер не поддерживает необходимый аудиорежим.");
      return;
    }
    const startupNotificationId = "voice-microphone-startup";
    const voiceRevision = voicePauseRevision.current;
    const captureWasPaused = () => voicePausedRef.current || voicePauseRevision.current !== voiceRevision;
    liveConnectingRef.current = true;
    setMicrophoneStarting(true);
    cancelPendingBargeIn();
    vadRecorderRef.current?.stop();
    pcmInputRef.current?.close();
    pcmInputRef.current = null;
    vadRecorderRef.current = null;
    if (!useNativeVoiceRef.current) setMicrophoneMuted(false);
    setLiveConversation(false);
    try {
      let nextReadiness = voiceModelsReady(readiness) ? readiness : await getReadiness(false).catch(() => readiness);
      if (captureWasPaused() || nextReadiness?.game_mode_voice_paused) return;
      let triggeredStart = false;
      const initialPhase = nextReadiness?.voice_preparation?.phase;
      if (initialPhase === "unloaded") {
        triggeredStart = true;
        await restoreVoiceModels();
        nextReadiness = await getReadiness(false).catch(() => nextReadiness);
      } else if (initialPhase && ["waiting", "paused", "failed"].includes(initialPhase)) {
        triggeredStart = true;
        await controlVoicePreparation("start");
        nextReadiness = await getReadiness(false).catch(() => nextReadiness);
      }
      const readinessDeadline = Date.now() + 60_000;
      let settledNotReadyTicks = 0;
      while (!voiceModelsReady(nextReadiness)) {
        const phase = nextReadiness?.voice_preparation?.phase;
        if (captureWasPaused() || nextReadiness?.game_mode_voice_paused || phase === "suspended") {
          notify.dismiss(startupNotificationId);
          return;
        }
        if (phase === "paused") {
          notify.dismiss(startupNotificationId);
          return;
        }
        if (phase === "unloading") {
          throw new Error("Выгрузка голосовых моделей ещё не завершена.");
        }
        const preparing = phase === "loading" || phase === "stopping";
        const sttUnavailable = nextReadiness?.stt === "failed" || nextReadiness?.stt === "disabled";
        const prepFailed = phase === "failed" && !voiceModelsReady(nextReadiness);
        if ((sttUnavailable || prepFailed) && !preparing) {
          throw new Error(nextReadiness?.voice_preparation?.error
            ?? nextReadiness?.errors[0]
            ?? "Не удалось загрузить распознавание речи (GigaAM).");
        }
        if (!preparing) {
          if (!triggeredStart && (phase === "unloaded" || phase === "waiting")) {
            triggeredStart = true;
            if (phase === "unloaded") {
              await restoreVoiceModels();
            } else {
              await controlVoicePreparation("start");
            }
            nextReadiness = await getReadiness(false).catch(() => nextReadiness);
            continue;
          }
          settledNotReadyTicks += 1;
          if (settledNotReadyTicks >= 2) {
            throw new Error(nextReadiness?.voice_preparation?.error
              ?? nextReadiness?.errors[0]
              ?? "Голосовые сервисы не перешли в состояние готовности. Попробуйте ещё раз.");
          }
        } else {
          settledNotReadyTicks = 0;
        }
        if (Date.now() >= readinessDeadline) {
          throw new Error("Голосовые сервисы загружаются слишком долго. Попробуйте ещё раз.");
        }
        const hasPrepNotification = Boolean(nextReadiness?.voice_preparation && phase !== "disabled");
        if (!hasPrepNotification) {
          const progress = voiceReadinessProgress(nextReadiness);
          notify.info(
            "Подготавливаю микрофон",
            `Загружаю голосовые сервисы · ${Math.round(progress * 100)}%`,
            { id: startupNotificationId, duration: "persistent", progress },
          );
        }
        await new Promise((resolve) => window.setTimeout(resolve, 500));
        nextReadiness = await getReadiness(false).catch(() => nextReadiness);
      }
      notify.info(
        "Подготавливаю микрофон",
        "Запрашиваю доступ к устройству · 78%",
        { id: startupNotificationId, duration: "persistent", progress: 0.78 },
      );
      if (useNativeVoiceRef.current) {
        notify.info(
          "Подготавливаю микрофон",
          "Запускаю нативный аудиотракт · 85%",
          { id: startupNotificationId, duration: "persistent", progress: 0.85 },
        );
        await ensureLiveOutput(false);
        if (captureWasPaused()) return;
        nativeVoiceLocalChangeAtRef.current = Date.now();
        const stateRevision = ++nativeVoiceStateRevisionRef.current;
        nativeMicRequestRevisionRef.current++;
        const nativeState = await startNativeVoice(sessionId);
        if (captureWasPaused()) {
          await stopNativeVoice().catch(() => undefined);
          return;
        }
        // A voice.state event can arrive before the POST response. Keep its
        // newer state, but retire the persistent startup notification.
        if (nativeVoiceStateRevisionRef.current !== stateRevision) {
          notify.dismiss(startupNotificationId);
          return;
        }
        nativeVoiceActiveRef.current = true;
        setLiveConversation(true);
        setMicrophoneMuted(Boolean(nativeState.muted));
        updateConversationStatus(nativeState.muted ? "Микрофон выключен" : "Микрофон включён");
        notify.success(
          "Микрофон готов",
          "Можно говорить — повторное нажатие не требуется.",
          { id: startupNotificationId },
        );
        return;
      }
      await ensureLiveOutput(true);
      if (captureWasPaused()) return;
      const input = new PcmInputClient(voiceInputWebSocketUrl(sessionId, 3), (event) => {
        if (captureWasPaused()) return;
        if (event.type === "text_editor.intent" && event.editor_intent && event.editor_revision !== undefined) {
          if (pcmInputRef.current !== input) return;
          clearLiveSttTranscript();
          setVoiceState("idle");
          void openEditor(event.editor_revision, event.editor_intent).catch(() => {
            notify.error("Редактор текста", "Не удалось открыть редактор. Проверьте, подключён ли навык.");
          });
        } else if (event.type === "voice.input.transcript" && event.transcript) {
          updateLiveSttTranscript(event.transcript, event.observation_only ? 3000 : 5000);
          setMessages((current) => [...current, {
            id: crypto.randomUUID(),
            role: "user",
            content: event.transcript!,
            speakerLabel: pendingSpeakerLabelRef.current,
          }]);
          if (!event.observation_only) {
            setVoiceState("thinking");
            updateConversationStatus("Iris отвечает");
          }
        } else if (event.type === "voice.input.speech_started") {
          clearLiveSttTranscript();
          updateConversationStatus("Слышу вас");
        } else if (event.type === "voice.input.finalizing") {
          updateConversationStatus("Распознаю");
        } else if (event.type === "conversation.turn_candidate") {
          updateConversationStatus("Проверяю конец фразы");
        } else if (event.type === "conversation.turn_completed") {
          updateConversationStatus("Распознаю");
        } else if (event.type === "conversation.phase" && event.phase) {
          if (event.phase === "listening") {
            setVoiceState(current => current === "transcribing" ? "idle" : current);
          }
          if (event.phase === "speaking" || event.phase === "generating" || event.phase === "listening") {
            clearLiveSttTranscript();
          }
          const labels: Record<string, string> = {
            listening: "Микрофон включён",
            endpoint_pending: "Жду продолжения",
            transcribing: "Распознаю",
            deciding: "Думаю, стоит ли отвечать",
            generating: "Iris отвечает",
            speaking: "Iris отвечает",
          };
          updateConversationStatus(labels[event.phase] ?? "Микрофон включён");
        } else if (event.type === "conversation.observation") {
          pendingSpeakerLabelRef.current = event.speaker_role === "other"
            ? "Собеседник"
            : event.speaker_role === "unknown"
              ? "Неизвестный голос"
              : "Вы";
        } else if (event.type === "conversation.decision") {
          if (event.action !== "respond" && event.action !== "backchannel") {
            clearLiveSttTranscript();
          }
          updateConversationStatus(event.action === "respond" || event.action === "backchannel"
            ? "Iris отвечает"
            : "Iris решила промолчать");
        } else if (event.type === "conversation.silent") {
          clearLiveSttTranscript();
          updateConversationStatus("Iris решила промолчать", 1800);
        } else if (event.type === "conversation.echo_rejected") {
          clearLiveSttTranscript();
          updateConversationStatus("Микрофон включён");
        } else if (event.type === "conversation.noise_ignored") {
          clearLiveSttTranscript();
          updateConversationStatus("Короткий шум пропущен", 900);
        } else if (event.type === "conversation.reaction") {
          updateConversationStatus(event.initiative ? "Iris вступает в разговор" : "Iris реагирует");
        } else if (event.type === "conversation.deferred") {
          clearLiveSttTranscript();
          updateConversationStatus("Iris подождёт подходящую паузу");
        } else if (event.type === "conversation.cancelled") {
          clearLiveSttTranscript();
          updateConversationStatus("Микрофон включён");
        } else if (event.type === "voice.input.vad_changed") {
          updateConversationStatus("Микрофон включён");
        } else if (event.type === "voice.input.error") {
          clearLiveSttTranscript();
          setError(event.message ?? "Не удалось обработать голосовой ввод");
          setVoiceState((current) => (current === "transcribing" || current === "thinking" ? "idle" : current));
        }
      });
      pcmInputRef.current = input;
      const recorder = new BrowserVadRecorder();
      vadRecorderRef.current = recorder;
      const capture = await recorder.start(
        (pcm16) => { if (!captureWasPaused()) pcmInputRef.current?.sendPcm(pcm16); },
        (nextState, event) => {
          if (captureWasPaused()) return;
          browserVadRef.current?.(nextState, event);
        },
        "live",
        selectedInputDeviceId,
      );
      if (captureWasPaused()) {
        recorder.stop();
        input.close(false);
        return;
      }
      notify.info(
        "Подготавливаю микрофон",
        "Подключаю поток распознавания · 92%",
        { id: startupNotificationId, duration: "persistent", progress: 0.92 },
      );
      await input.connect(
        capture.sampleRate,
        settings?.voice_language ?? "ru",
        capture,
      );
      if (captureWasPaused()) {
        recorder.stop();
        input.close(false);
        return;
      }
      setLiveConversation(true);
      if (!useNativeVoiceRef.current) setMicrophoneMuted(false);
      if (captureWasPaused()) return;
      updateConversationStatus("Микрофон включён");
      notify.success(
        "Микрофон готов",
        "Можно говорить — повторное нажатие не требуется.",
        { id: startupNotificationId },
      );
    } catch (vadError) {
      if (captureWasPaused()) return;
      cancelPendingBargeIn();
      vadRecorderRef.current?.stop();
      pcmInputRef.current?.close(!captureWasPaused());
      vadRecorderRef.current = null;
      pcmInputRef.current = null;
      if (!useNativeVoiceRef.current) setMicrophoneMuted(false);
      const rawMsg = vadError instanceof Error ? vadError.message : "";
      let userMsg = "Live-режим недоступен";
      if (vadError instanceof Error && vadError.name === "TimeoutError") {
        if (nativeVoiceActiveRef.current) {
          notify.dismiss(startupNotificationId);
          return;
        }
        userMsg = "Аудиосервер не ответил за 20 секунд. Попробуйте ещё раз.";
      } else if (rawMsg.includes("WebSocket") || rawMsg.includes("closed before")) {
        userMsg = "Не удалось подключиться к аудиосерверу диалога. Попробуйте ещё раз.";
      } else if (/worklet/i.test(rawMsg)) {
        userMsg = "Не удалось запустить обработку звука. Перезапустите Iris и попробуйте ещё раз.";
      } else if (rawMsg.includes("AudioWorklet") || rawMsg.includes("getUserMedia") || rawMsg.includes("Permission") || rawMsg.includes("NotAllowed")) {
        userMsg = "Микрофон недоступен или заблокирован в браузере.";
      } else if (rawMsg) {
        userMsg = rawMsg;
      }
      setError(null);
      notify.error(
        "Не удалось включить микрофон",
        userMsg,
        {
          id: startupNotificationId,
          duration: "persistent",
          actions: [{ label: "Повторить", onClick: () => { void toggleLive(); } }],
        },
      );
      setLiveConversation(false);
    } finally {
      if (captureWasPaused()) notify.dismiss(startupNotificationId);
      liveConnectingRef.current = false;
      setMicrophoneStarting(false);
    }
  };

  const toggleMicrophoneMute = useCallback(() => {
    if (voicePausedRef.current || !liveConversation) return;
    if (!useNativeVoiceRef.current && !vadRecorderRef.current) return;
    const nextMuted = !microphoneMuted;
    const previousMuted = microphoneMuted;
    const actionRevision = ++nativeMicRequestRevisionRef.current;
    nativeVoiceLocalChangeAtRef.current = Date.now();
    const stateRevision = ++nativeVoiceStateRevisionRef.current;
    if (nextMuted) cancelPendingBargeIn();
    if (useNativeVoiceRef.current) {
      void setNativeVoiceMute(nextMuted).catch(() => {
        if (nativeMicRequestRevisionRef.current !== actionRevision
          || nativeVoiceStateRevisionRef.current !== stateRevision) return;
        setMicrophoneMuted(previousMuted);
        updateConversationStatus(previousMuted ? "Микрофон выключен" : "Микрофон включён");
        setError("Не удалось переключить микрофон");
      });
    } else {
      vadRecorderRef.current?.setMuted(nextMuted);
    }
    setMicrophoneMuted(nextMuted);
    playMuteTone(nextMuted);
    updateConversationStatus(nextMuted ? "Микрофон выключен" : "Микрофон включён");
  }, [cancelPendingBargeIn, liveConversation, microphoneMuted, playMuteTone, updateConversationStatus]);

  const shortcutBindings = useShortcutBindings();
  useShortcutCommands({
    microphone: () => { if (!liveConversation || (!useNativeVoiceRef.current && !vadRecorderRef.current)) return false; toggleMicrophoneMute(); },
    sound: () => { if (!sessionId) return false; toggleSoundMute(); },
    stopSpeech: () => { if (voiceState !== "speaking") return false; interruptAssistantSpeech(); setVoiceState("idle"); },
    composer: () => { if (!isActive || !composerTextareaRef.current) return false; composerTextareaRef.current.focus(); },
  });

  const isDialogActive = isStarted || messages.length > 0 || liveConversation;
  const showConversationAvatar = isDialogActive && showInAppAvatar && isActive;
  const microphoneActive = liveConversation && !microphoneMuted;
  const spriteExpression = irisExpression(voiceState, loading, microphoneActive, soundMuted);
  const spriteMouth = useIrisMouth(spriteExpression === "speaking", activeAudioElement, livePlayerRef);

  const handleStart = async (event?: React.MouseEvent<HTMLElement>) => {
    if (event) animateButtonPress(event.currentTarget);
    clearLiveSttTranscript();
    setIsStarted(true);
    if (liveReady && liveVoiceSupported && !liveConversation) {
      await toggleLive();
    }
  };

  useDesktopConversationBridge({
    session_id: sessionId, ready: Boolean(sessionId && !sessionStarting),
    loading, document_busy: documentBusy || desktopDocumentBusy,
    microphone_active: microphoneActive, microphone_starting: microphoneStarting,
    sound_muted: soundMuted, voice_state: voiceState, mouth: spriteMouth, cue: desktopSubtitleCue, error,
  }, async command => {
    if (command.type === "attachment_busy") { setDesktopDocumentBusy(Boolean(command.busy)); if(command.busy) setIsStarted(true); return; }
    if (command.type === "attachment_changed") { window.dispatchEvent(new Event(DOCUMENT_CHANGED)); return; }
    if (!sessionId || sessionStarting) throw new Error("Диалог ещё подготавливается.");
    if (command.type === "sound") toggleSoundMute();
    if (command.type === "microphone") {
      setIsStarted(true);
      if (liveConversation) toggleMicrophoneMute(); else await toggleLive();
    }
    if (command.type === "send") { setIsStarted(true); await submitText(command.text ?? ""); }
  });

  const handleFinish = async () => {
    chatRevisionRef.current++;
    submissionRef.current = null;
    clearLiveSttTranscript();
    cancelPendingBargeIn();
    if (useNativeVoiceRef.current && nativeVoiceActiveRef.current) {
      nativeVoiceLocalChangeAtRef.current = Date.now();
      nativeVoiceStateRevisionRef.current++;
      nativeMicRequestRevisionRef.current++;
      nativeVoiceActiveRef.current = false;
      void stopNativeVoice().catch(() => undefined);
    }
    vadRecorderRef.current?.stop();
    pcmInputRef.current?.close();
    pcmInputRef.current = null;
    vadRecorderRef.current = null;
    setLiveConversation(false);
    if (!useNativeVoiceRef.current) setMicrophoneMuted(false);
    interruptAssistantSpeech();
    stopVoicePlayback();
    setVoiceState("idle");
    if (currentEmotion && currentEmotion !== "neutral") {
      setPersistentEmotion(currentEmotion);
    }
    try {
      await onStartNewDialog("manual_reset");
      setMessages([]);
      setIsStarted(false);
      void refreshCharacterState();
    } catch (finishError) {
      setError(finishError instanceof Error ? finishError.message : "Не удалось завершить диалог.");
    }
  };

  const startNewDialog = async () => {
    if (!sessionId || newDialogPending) return;
    chatRevisionRef.current++;
    submissionRef.current = null;
    setNewDialogPending(true);
    setError(null);
    clearLiveSttTranscript();
    try {
      // A new session must not inherit a live microphone stream or an answer
      // that was still playing in the previous dialog.
      cancelPendingBargeIn();
      if (useNativeVoiceRef.current && nativeVoiceActiveRef.current) {
        nativeVoiceLocalChangeAtRef.current = Date.now();
        nativeVoiceStateRevisionRef.current++;
        nativeMicRequestRevisionRef.current++;
        nativeVoiceActiveRef.current = false;
        void stopNativeVoice().catch(() => undefined);
      }
      vadRecorderRef.current?.stop();
      pcmInputRef.current?.close();
      pcmInputRef.current = null;
      vadRecorderRef.current = null;
      setLiveConversation(false);
      if (!useNativeVoiceRef.current) setMicrophoneMuted(false);
      interruptAssistantSpeech();
      if (currentEmotion && currentEmotion !== "neutral") {
        setPersistentEmotion(currentEmotion);
      }
      await onStartNewDialog("new_dialog");
      setMessages([]);
      setIsStarted(false);
      setNewDialogConfirmationOpen(false);
      void refreshCharacterState();
    } catch (newDialogError) {
      setError(newDialogError instanceof Error ? newDialogError.message : "Не удалось начать новый диалог.");
    } finally {
      setNewDialogPending(false);
    }
  };

  const currentEmotion = useMemo(() => {
    if (liveVoiceEmotion && liveVoiceEmotion !== "neutral") {
      return liveVoiceEmotion;
    }
    if (liveMetadataRef.current.emotion && liveMetadataRef.current.emotion !== "neutral") {
      return liveMetadataRef.current.emotion;
    }
    const lastAssistant = [...messages].reverse().find((m) => m.role === "assistant");
    if (lastAssistant?.emotion && lastAssistant.emotion !== "neutral") {
      return lastAssistant.emotion;
    }
    if (avatarStatus?.emotion_engine?.current_emotion && avatarStatus.emotion_engine.current_emotion !== "neutral") {
      return avatarStatus.emotion_engine.current_emotion;
    }
    if (persistentEmotion && persistentEmotion !== "neutral") {
      return persistentEmotion;
    }
    if (lastAssistant?.emotion) {
      return lastAssistant.emotion;
    }
    if (avatarStatus?.emotion_engine?.current_emotion) {
      return avatarStatus.emotion_engine.current_emotion;
    }
    return persistentEmotion || "neutral";
  }, [avatarStatus?.emotion_engine?.current_emotion, liveVoiceEmotion, messages, persistentEmotion]);

  let lastAssistantIndex = -1;
  for (let i = messages.length - 1; i >= 0; i--) {
    if (messages[i].role === "assistant") {
      lastAssistantIndex = i;
      break;
    }
  }

  if (!isDialogActive) {
    return (
      <section
        ref={chatPanelRef}
        className="panel chat-panel is-idle"
        style={{ "--dock-scale": dockScale } as React.CSSProperties}
      >
        <IrisPortalBackground
          key="iris-portal-bg"
          emotion={currentEmotion}
          voiceState={voiceState}
          loading={loading}
          isDialogActive={false}
          showInAppAvatar={false}
          isActive={isActive}
        />
        <div className="chat-idle-stage">
          <ChatWelcomeScenery active={isActive} />
          <div className="chat-start-banner">
            <ChatWelcomePortrait />
            <div className="chat-start-banner-inner">
              <MaterialButton materialKey={"App.button-4"}
                className="chat-start-button"
                type="button"
                onClick={handleStart}
                title="Начать"
                aria-label="Начать"
              >
                <span className="btn-content">
                  <IrisPetalsIcon size={28} />
                  <span>Начать</span>
                </span>
              </MaterialButton>
              <p className="chat-start-caption">Голосом или текстом</p>
            </div>
          </div>
        </div>
        <AppDialog
          open={newDialogConfirmationOpen}
          title="Начать новый диалог?"
          icon={<MessageSquarePlus size={24} aria-hidden="true" />}
          description="Текущий диалог будет завершён и сохранён в истории. Начнётся новый разговор с Iris."
          onClose={() => !newDialogPending && setNewDialogConfirmationOpen(false)}
          variant="danger"
        >
          <div className="dialog-actions">
            <MaterialButton materialKey={"App.button-5"} className="secondary" type="button" disabled={newDialogPending} onClick={() => setNewDialogConfirmationOpen(false)}>
              Отмена
            </MaterialButton>
            <MaterialButton materialKey={"App.button-6"}
              className="danger-button"
              type="button"
              disabled={newDialogPending}
              onClick={() => void startNewDialog()}
              aria-label="Начать новый диалог"
              title="Начать новый диалог"
            >
              {newDialogPending ? "Создаю…" : "Новый диалог"}
            </MaterialButton>
          </div>
        </AppDialog>
      </section>
    );
  }

  return (
    <section
      ref={chatPanelRef}
      className={`panel chat-panel is-active${showConversationAvatar ? " has-in-app-avatar" : ""}`}
      style={{ "--dock-scale": dockScale } as React.CSSProperties}
    >
      <IrisPortalBackground
        key="iris-portal-bg"
        emotion={currentEmotion}
        voiceState={voiceState}
        loading={loading}
        isDialogActive={true}
        showInAppAvatar={showConversationAvatar}
        isActive={isActive}
      />
      {showConversationAvatar && (
        <div className="in-app-avatar-stage in-app-avatar-stage-2d" style={{ visibility: avatarSuspended ? "hidden" : undefined }}>
          <IrisSprite visible={!avatarSuspended} chest expression={spriteExpression} mouth={spriteMouth} />
        </div>
      )}
      {(settings?.avatar_engine ?? "2d") === "2d" && settings?.avatar_placement === "desktop_overlay" && isActive && (
        <div className="chat-avatar-away">
          <img
            src="/brand/iris-avatar-away.png"
            alt="Ирис в другом месте — аватар на рабочем столе"
            draggable={false}
            width={941}
            height={1672}
          />
        </div>
      )}
      <div className="chat-content">
        {memoryNotice && (
          <div className="notice" role="status">
            <span>{memoryNotice}</span>{" "}
            <MaterialButton materialKey={"App.button-7"} className="text-button" onClick={onOpenMemory}>Открыть память</MaterialButton>
          </div>
        )}
        <ConversationSurface
          active={isActive}
          backgroundVisible={(settings?.background_conversation_notifications_enabled ?? true) && (isStarted || liveConversation || microphoneStarting || loading || voiceState !== "idle")}
          backgroundHost={backgroundConversationHost}
        >
          {(inBackground, minimized, toggleMinimized) => <>
          {inBackground && minimized && <BackgroundConversationExpandButton onExpand={toggleMinimized} />}
          <div className="background-conversation-body" hidden={inBackground && minimized}>
          {inBackground && (
            <BackgroundConversationControls
              microphoneActive={liveConversation && !microphoneMuted}
              microphoneStarting={microphoneStarting}
              microphoneDisabled={!liveVoiceSupported || microphoneStarting || !sessionId || voiceState === "stopping"}
              soundMuted={soundMuted}
              onMicrophone={() => { liveConversation ? toggleMicrophoneMute() : void toggleLive(); }}
              onSound={toggleSoundMute}
              onMinimize={toggleMinimized}
            />
          )}
          <IrisSubtitles
            playbackUtteranceId={subtitleUtteranceId}
            interrupted={subtitleInterrupted}
            cueMaxChars={settings?.avatar_placement === "desktop_overlay" && isDesktopApp() ? 28 : 45}
            silentPlayback={soundMuted || ttsPaused || readiness?.tts !== "ready"}
            completedUtteranceId={completedSubtitleUtterance}
            onCueChange={setDesktopSubtitleCue}
            messages={messages}
            loading={loading}
            voiceState={voiceState}
            activeAudio={activeAudioElement}
            livePlaybackSegment={livePlaybackSegment}
            livePlaybackDurationSeconds={livePlaybackDurationSeconds}
            livePlaybackElapsedSeconds={livePlaybackElapsedSeconds}
            livePlaybackTotalDurationSeconds={livePlaybackTotalDurationSeconds}
            livePlaybackRevision={livePlaybackRevision}
            containerRef={listRef}
            onOpenMemory={onOpenMemory}
            compact={inBackground}
          />
          </div>
          </>}
        </ConversationSurface>

        <div
          className="chat-composer-container"
          style={{ "--composer-extra-height": `${composerExtraHeight}px` } as React.CSSProperties}
        >
          {settings?.memory_incognito && <span className="chat-memory-mode" title="Новые реплики и факты не сохраняются. Прежняя история и память остаются. Запросы по-прежнему отправляются выбранной модели.">Инкогнито</span>}
          <form className="chat-form" onSubmit={onSubmit}>
            <div className={`chat-composer ${isResizingComposer ? "is-resizing" : ""}`}>
              <div
                className="chat-composer-resizer"
                onPointerDown={onComposerResizeStart}
                onDoubleClick={() => setManualComposerExtraHeight(null)}
                title="Потяните вверх для изменения размера (двойной клик для сброса)"
                aria-hidden="true"
              />
              <FigmaInputPlateFullBg
                className="chat-composer-bg"
                preserveAspectRatio="none"
                extraHeight={composerExtraHeight}
              />
              <div className="chat-composer-inner">
                <DocumentAttachment sessionId={sessionId} disabled={loading || voiceState === "thinking" || sessionStarting} onBusyChange={setDocumentBusy} />
                <textarea
                  ref={composerTextareaRef}
                  data-iris-composer={liveSttTranscript ? undefined : sessionId ?? undefined}
                  value={liveSttTranscript || draft}
                  onFocus={() => {
                    if (liveSttTranscript) clearLiveSttTranscript();
                  }}
                  onClick={() => {
                    if (liveSttTranscript) clearLiveSttTranscript();
                  }}
                  onChange={(event) => {
                    if (liveSttTranscript) clearLiveSttTranscript();
                    setDraft(event.target.value);
                  }}
                  onKeyDown={(event) => {
                    if (liveSttTranscript && event.key !== "Enter") {
                      clearLiveSttTranscript();
                    }
                    submitOnEnter(event);
                  }}
                  placeholder={liveSttTranscript ? "" : "Ввод сообщения..."}
                  rows={1}
                  title="Enter — отправить сообщение; Shift+Enter — новая строка"
                />
                <MaterialButton materialKey={"App.button-8"}
                  className="send-button"
                  type="submit"
                  disabled={!sessionId || sessionStarting || loading || documentBusy || desktopDocumentBusy || !draft.trim().length}
                  onClick={(e) => animateButtonPress(e.currentTarget)}
                  aria-label={sessionStarting ? "Подготавливаем сессию" : loading ? "Отправка сообщения" : "Отправить сообщение"}
                  title={sessionStarting ? "Подготавливаем сессию" : loading ? "Отправка сообщения" : "Отправить сообщение"}
                >
                  <SendHorizontal size={18} aria-hidden="true" />
                </MaterialButton>
              </div>
            </div>

            <div className="chat-dock-toolbar voice-controls">
              <FigmaDockBg className="dock-bg-svg" preserveAspectRatio="none" />
              <div className="dock-left-actions">
                <MaterialButtonGroup materialKey="chat.media-controls" muted={[microphoneMuted, soundMuted]} className="dock-dual-pill" role="group" aria-label="Микрофон и звук">
                  <MaterialButton materialKey={"App.button-9"}
                    appearance="joined" tone={microphoneMuted ? "danger" : "graphite"}
                    className={`dock-dual-btn ${microphoneMuted ? "is-muted" : ""}${microphoneStarting ? " is-loading" : ""}`}
                    disabled={voicePaused || !liveVoiceSupported || !sessionId || microphoneStarting || voiceState === "stopping" || preparationPhase === "unloading"}
                    onClick={(e) => {
                      animateButtonPress(e.currentTarget);
                      if (!liveConversation) {
                        void toggleLive();
                      } else {
                        toggleMicrophoneMute();
                      }
                    }}
                    title={(
                      voicePaused ? liveStatusLabel : microphoneStarting
                        ? "Микрофон подключается"
                        : preparationPhase === "unloaded"
                          ? "Восстановить голосовые модели и включить микрофон"
                        : microphoneMuted
                        ? "Микрофон выключен (нажмите, чтобы включить)"
                        : liveConversation
                          ? "Микрофон включён (нажмите, чтобы выключить)"
                          : liveReady
                            ? "Включить микрофон"
                            : "Подготовить голос и включить микрофон"
                    ) + (shortcutBindings.microphone ? ` · ${formatBinding(shortcutBindings.microphone)}` : "")}
                    aria-label={microphoneStarting ? "Микрофон подключается" : liveReady ? "Live" : liveStatusLabel}
                    aria-busy={microphoneStarting}
                    aria-pressed={liveConversation && !microphoneMuted}
                    type="button"
                  >
                    <FigmaMicIcon width={24} height={26} />
                  </MaterialButton>
                  <MaterialButton materialKey={"App.button-10"}
                    appearance="joined" tone={soundMuted ? "danger" : "graphite"}
                    className={`dock-dual-btn ${soundMuted ? "is-muted" : ""}`}
                    onClick={(e) => {
                      animateButtonPress(e.currentTarget);
                      toggleSoundMute();
                    }}
                    title={(soundMuted ? "Звук выключен (нажмите, чтобы включить)" : "Звук включён (нажмите, чтобы выключить)") + (shortcutBindings.sound ? ` · ${formatBinding(shortcutBindings.sound)}` : "")}
                    aria-label={soundMuted ? "Звук выключен" : "Звук включён"}
                    aria-pressed={!soundMuted}
                    type="button"
                  >
                    <FigmaHeadphonesIcon width={26} height={25} />
                  </MaterialButton>
                </MaterialButtonGroup>

                <MaterialButton materialKey={"App.button-11"}
                  className="dock-icon-btn"
                  onClick={(e) => {
                    animateButtonPress(e.currentTarget);
                    onOpenSettings?.();
                  }}
                  title="Настройки"
                  aria-label="Параметры"
                  type="button"
                >
                  <span className="btn-content"><FigmaSettingsIcon width={26} height={26} /></span>
                </MaterialButton>
                {ttsPaused && <span className="game-mode-voice-status" role="status">{voicePaused ? liveStatusLabel : "Озвучивание приостановлено"}</span>}
              </div>

              <MaterialButton materialKey={"App.button-12"}
                className="dock-finish-btn"
                type="button"
                onClick={(e) => {
                  animateButtonPress(e.currentTarget);
                  handleFinish();
                }}
                title="Завершить"
                aria-label="Завершить"
              >
                <span className="btn-content">
                  <FigmaExitIcon />
                  <span>Завершить</span>
                </span>
              </MaterialButton>

              <MaterialButton materialKey={"App.button-13"}
                className="dock-new-dialog-btn new-dialog-button"
                disabled={!sessionId || sessionStarting || newDialogPending || voiceState === "recording" || voiceState === "transcribing"}
                onClick={(e) => {
                  animateButtonPress(e.currentTarget);
                  setNewDialogConfirmationOpen(true);
                }}
                title="Новый диалог"
                aria-label="Новый диалог"
                type="button"
              >
                <span className="btn-content">
                  <FigmaNewChatIcon />
                  <span>Новый диалог</span>
                </span>
              </MaterialButton>
            </div>
          </form>
        </div>

          {import.meta.env.DEV && liveConversation && conversationDebug && (
            <Disclosure materialKey="conversation.debug" label={<>Диагностика живого разговора</>} className="conversation-debug">

              <dl>
                <div><dt>Phase / generation</dt><dd>{conversationDebug.phase} / {conversationDebug.generation}</dd></div>
                <div><dt>Decision</dt><dd>{conversationDebug.last_decision?.action ?? "—"} · {conversationDebug.last_decision?.reason ?? "—"} · {conversationDebug.last_decision_source ?? "—"}</dd></div>
                <div><dt>Speaker</dt><dd>{conversationDebug.last_speaker_estimate?.role ?? "—"} ({conversationDebug.last_speaker_estimate?.confidence?.toFixed(2) ?? "—"})</dd></div>
                <div><dt>Detector</dt><dd>{conversationDebug.turn_detector?.provider ?? "—"}{conversationDebug.turn_detector?.fallback ? " · fallback" : ""}</dd></div>
                <div><dt>Budget</dt><dd>{Math.round((conversationDebug.speech_budget?.iris_share_2m ?? 0) * 100)}% · {conversationDebug.speech_budget?.initiative_count_10m ?? 0}/2</dd></div>
                <div><dt>Deferred / tasks</dt><dd>{conversationDebug.deferred_reactions?.length ?? 0} / {conversationDebug.active_tasks?.length ?? 0}</dd></div>
              </dl>
            </Disclosure>
          )}
        </div>
      <AppDialog
        open={newDialogConfirmationOpen}
        title="Начать новый диалог?"
        icon={<MessageSquarePlus size={24} aria-hidden="true" />}
        description="Текущий диалог будет завершён и сохранён в истории. Начнётся новый разговор с Iris."
        onClose={() => !newDialogPending && setNewDialogConfirmationOpen(false)}
        variant="danger"
      >
        <div className="dialog-actions">
          <MaterialButton materialKey={"App.button-14"} className="secondary" type="button" disabled={newDialogPending} onClick={() => setNewDialogConfirmationOpen(false)}>
            Отмена
          </MaterialButton>
          <MaterialButton materialKey={"App.button-15"}
            className="danger-button"
            type="button"
            disabled={newDialogPending}
            onClick={() => void startNewDialog()}
            aria-label="Начать новый диалог"
            title="Начать новый диалог"
          >
            {newDialogPending ? "Создаю…" : "Новый диалог"}
          </MaterialButton>
        </div>
      </AppDialog>
    </section>
  );
}

function getStringMetadata(event: BackendEvent, key: string): string | null {
  const value = event.metadata[key];
  return typeof value === "string" && value.length > 0 ? value : null;
}

export default ChatPage;
