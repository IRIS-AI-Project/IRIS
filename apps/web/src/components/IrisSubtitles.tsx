import React, { useEffect, useMemo, useRef, useState } from "react";
import type { ChatMessage, VoiceState } from "../types";
import { animateSubtitleCue, animateThinkingWave } from "../animations/transitions";
import "./IrisSubtitles.css";

const intlWithSegmenter = typeof Intl !== "undefined" && "Segmenter" in Intl
  ? (Intl as unknown as { Segmenter: new (locale: string, options?: { granularity: "sentence" | "word" | "grapheme" }) => { segment: (input: string) => Iterable<{ segment: string }> } })
  : null;
const cachedSentenceSegmenter = intlWithSegmenter
  ? new intlWithSegmenter.Segmenter("ru", { granularity: "sentence" })
  : null;

/**
 * Splits text into readable subtitle cues (1-2 sentences / max ~75-85 characters),
 * cleanly splitting on newlines, sentence boundaries, punctuation pauses, or word boundaries.
 */
export function splitIntoSubtitleCues(text: string, maxChars = 45): string[] {
  if (!text || !text.trim()) return [];
  const normalized = text.trim();

  const cues: string[] = [];
  const rawParagraphs = normalized.split(/\n+/);
  const sentenceSegmenter = cachedSentenceSegmenter;

  for (const para of rawParagraphs) {
    const p = para.trim();
    if (!p) continue;

    if (p.length <= maxChars) {
      cues.push(p);
      continue;
    }

    let sentences: string[] = [];
    if (sentenceSegmenter) {
      sentences = Array.from(sentenceSegmenter.segment(p))
        .map((s) => s.segment.trim())
        .filter(Boolean);
    } else {
      sentences = p.split(/(?<=[.!?…])\s+/)
        .map((s) => s.trim())
        .filter(Boolean);
    }

    let currentChunk = "";

    for (const sentence of sentences) {
      if (sentence.length <= maxChars) {
        if (!currentChunk) {
          currentChunk = sentence;
        } else if (currentChunk.length + 1 + sentence.length <= maxChars) {
          currentChunk += " " + sentence;
        } else {
          cues.push(currentChunk);
          currentChunk = sentence;
        }
        continue;
      }

      if (currentChunk) {
        cues.push(currentChunk);
        currentChunk = "";
      }

      // Split only at a punctuation mark followed by whitespace. A colon
      // inside a time or a URL must remain part of the word.
      const clauses = sentence.split(/(?<=[,;:—–])\s+/)
        .map((c) => c.trim())
        .filter(Boolean);

      for (const clause of clauses) {
        if (clause.length <= maxChars) {
          if (!currentChunk) {
            currentChunk = clause;
          } else if (currentChunk.length + 1 + clause.length <= maxChars) {
            currentChunk += " " + clause;
          } else {
            cues.push(currentChunk);
            currentChunk = clause;
          }
        } else {
          if (currentChunk) {
            cues.push(currentChunk);
            currentChunk = "";
          }
          const words = clause.split(/\s+/);
          for (const word of words) {
            if (!word) continue;
            if (!currentChunk) {
              currentChunk = word;
            } else if (currentChunk.length + 1 + word.length <= maxChars) {
              currentChunk += " " + word;
            } else {
              cues.push(currentChunk);
              currentChunk = word;
            }
          }
        }
      }
    }

    if (currentChunk) {
      cues.push(currentChunk);
    }
  }

  return cues;
}

export interface IrisSubtitlesProps {
  messages: ChatMessage[];
  loading: boolean;
  voiceState: VoiceState;
  activeAudio?: HTMLAudioElement | null;
  livePlaybackSegment?: string;
  livePlaybackDurationSeconds?: number;
  livePlaybackElapsedSeconds?: number;
  livePlaybackTotalDurationSeconds?: number;
  livePlaybackRevision?: number;
  onOpenMemory?: () => void;
  containerRef?: React.RefObject<HTMLDivElement | null>;
  compact?: boolean;
  cueMaxChars?: number;
  silentPlayback?: boolean;
  completedUtteranceId?: string | null;
  playbackUtteranceId?: string | null;
  interrupted?: boolean;
  onCueChange?: (text: string) => void;
}

const SUBTITLE_NORM_STRIP_RE = /[*_`~#«»"'()[\]]/;

/** Match the spoken text while keeping the subtitle readable as plain text. */
export function subtitlePlainText(text: string): string {
  return text
    .replace(/\[([^\]]+)\]\([^\n)]*\)/g, "$1")
    .replace(/(?:\*\*|__)(.+?)(?:\*\*|__)/g, "$1")
    .replace(/`([^`\n]+)`/g, "$1")
    .replace(/^\s{0,3}#{1,6}\s+/gm, "")
    .replace(/^\s*[-*+]\s+/gm, "")
    .trim();
}

function findSegmentRangeInText(
  fullText: string,
  segText: string,
  searchFrom = 0,
): { startPos: number; endPos: number } | null {
  const directStart = fullText.indexOf(segText, searchFrom);
  if (directStart >= 0) {
    return { startPos: directStart, endPos: directStart + segText.length };
  }

  let normFull = "";
  const normToRaw: number[] = [];
  let prevSpace = true;
  for (let i = 0; i < fullText.length; i++) {
    const ch = fullText[i];
    if (SUBTITLE_NORM_STRIP_RE.test(ch)) continue;
    if (/\s/.test(ch)) {
      if (!prevSpace) {
        normFull += " ";
        normToRaw.push(i);
        prevSpace = true;
      }
      continue;
    }
    normFull += ch.toLowerCase();
    normToRaw.push(i);
    prevSpace = false;
  }

  let normSeg = "";
  let segPrevSpace = true;
  for (let i = 0; i < segText.length; i++) {
    const ch = segText[i];
    if (SUBTITLE_NORM_STRIP_RE.test(ch)) continue;
    if (/\s/.test(ch)) {
      if (!segPrevSpace) {
        normSeg += " ";
        segPrevSpace = true;
      }
      continue;
    }
    normSeg += ch.toLowerCase();
    segPrevSpace = false;
  }
  normSeg = normSeg.trim();
  if (!normSeg) return null;

  const normalizedFrom = normToRaw.findIndex((rawIndex) => rawIndex >= searchFrom);
  const normStart = normFull.indexOf(normSeg, Math.max(0, normalizedFrom));
  if (normStart < 0) return null;

  const startPos = normToRaw[normStart] ?? 0;
  const normEndIdx = Math.min(normToRaw.length - 1, normStart + normSeg.length - 1);
  const endPos = Math.max(startPos + 1, (normToRaw[normEndIdx] ?? startPos) + 1);
  return { startPos, endPos };
}

export function IrisSubtitles({
  messages,
  loading,
  voiceState,
  activeAudio,
  livePlaybackSegment,
  livePlaybackDurationSeconds = 0,
  livePlaybackElapsedSeconds = 0,
  livePlaybackTotalDurationSeconds = 0,
  livePlaybackRevision = 0,
  containerRef,
  compact = false,
  cueMaxChars = 45,
  silentPlayback = false,
  completedUtteranceId,
  playbackUtteranceId,
  interrupted = false,
  onCueChange,
}: IrisSubtitlesProps) {
  const thinkingRef = useRef<HTMLDivElement | null>(null);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const lastSpokenSegmentRef = useRef({ utteranceId: null as string | null, text: "" });

  // History may anchor ongoing playback by ID, but must never start silent reading.
  const assistantMessages = useMemo(
    () => messages.filter((m) => m.role === "assistant"),
    [messages],
  );
  const latest = assistantMessages.at(-1);
  const latestAssistantMessage = playbackUtteranceId
    ? assistantMessages.find(message => message.utteranceId === playbackUtteranceId)
    : latest?.fromHistory ? undefined : latest;
  const plainMessage = useMemo(() => subtitlePlainText(latestAssistantMessage?.content || ""), [latestAssistantMessage?.content]);
  const spokenSegment = useMemo(() => subtitlePlainText(livePlaybackSegment || ""), [livePlaybackSegment]);
  useEffect(() => {
    if (interrupted || voiceState === "stopping") {
      lastSpokenSegmentRef.current = { utteranceId: null, text: "" };
    } else if (voiceState === "speaking" && spokenSegment) {
      lastSpokenSegmentRef.current = { utteranceId: playbackUtteranceId ?? null, text: spokenSegment };
    }
  }, [interrupted, voiceState, spokenSegment, playbackUtteranceId]);
  const lastSegment = lastSpokenSegmentRef.current;
  const displaySegment = spokenSegment || (voiceState === "idle" && lastSegment.utteranceId === (playbackUtteranceId ?? null)
    ? lastSegment.text : "");
  // Audio can start before its text delta reaches the UI. Show the actual
  // spoken segment until the corresponding message catches up.
  const useSegment = Boolean(displaySegment) && (voiceState === "speaking" || voiceState === "idle")
    && !findSegmentRangeInText(plainMessage, displaySegment);
  const messageContent = useSegment ? displaySegment : plainMessage;
  const messageId = useSegment
    ? `playback:${playbackUtteranceId ?? ""}:${displaySegment}`
    : latestAssistantMessage?.utteranceId ?? latestAssistantMessage?.id ?? "";
  const ttsStatus = latestAssistantMessage?.ttsStatus;
  const latestIsAssistant = useSegment || messages.at(-1)?.id === latestAssistantMessage?.id;
  const waitingForText = loading && voiceState !== "speaking"
    && !(latestIsAssistant && completedUtteranceId != null && messageId === completedUtteranceId);
  const hasVoicePending = !latestAssistantMessage?.utteranceId
    && latestAssistantMessage?.voiceRequestId
    && (ttsStatus === "queued" || ttsStatus === undefined);

  // Split the latest message into subtitle cues
  const cues = useMemo(
    () => splitIntoSubtitleCues(messageContent, cueMaxChars).flatMap(cue => {
      if (cue.length <= cueMaxChars) return [cue];
      return cue.match(new RegExp(`[\\s\\S]{1,${cueMaxChars}}`, "g")) ?? [];
    }),
    [messageContent, cueMaxChars],
  );

  // Core synchronization state
  const isInitialMountRef = useRef(true);
  const [activeCueIndex, setActiveCueIndex] = useState(() => (
    voiceState === "speaking" || silentPlayback ? 0 : (cues.length > 0 ? cues.length - 1 : 0)
  ));
  const [speechCompleted, setSpeechCompleted] = useState(false);
  const [expiredMessageId, setExpiredMessageId] = useState<string | null>(null);
  const lastMessageIdRef = useRef<string>(messageId);
  const wasSpeakingRef = useRef(false);
  const segmentClockRef = useRef<{ key: string; startedAtMs: number; baseElapsed: number }>({
    key: "",
    startedAtMs: 0,
    baseElapsed: 0,
  });
  const segmentMatchRef = useRef({ messageId: "", text: "", start: 0, end: 0, revision: 0 });
  const cueCallback = useRef(onCueChange);
  cueCallback.current = onCueChange;

  // Thinking wave animation
  useEffect(() => {
    if (waitingForText && thinkingRef.current) {
      const dots = thinkingRef.current.querySelectorAll<HTMLElement>("span");
      const anim = animateThinkingWave(dots);
      return () => {
        anim?.cancel();
      };
    }
  }, [waitingForText]);

  // Handle new message arrival
  useEffect(() => {
    if (isInitialMountRef.current) {
      isInitialMountRef.current = false;
      lastMessageIdRef.current = messageId;
      setActiveCueIndex(voiceState === "speaking" || silentPlayback ? 0 : (cues.length > 0 ? cues.length - 1 : 0));
      return;
    }

    if (messageId !== lastMessageIdRef.current) {
      lastMessageIdRef.current = messageId;
      setActiveCueIndex(0);
      setSpeechCompleted(false);
      setExpiredMessageId(null);
      wasSpeakingRef.current = false;
      segmentClockRef.current = { key: "", startedAtMs: 0, baseElapsed: 0 };
      segmentMatchRef.current = { messageId, text: "", start: 0, end: 0, revision: 0 };
    }
  }, [messageId, cues.length]);

  const hasAudioClock = Boolean(activeAudio || (voiceState === "speaking" && livePlaybackSegment));
  const allowReading = !interrupted && !waitingForText && latestIsAssistant && voiceState !== "stopping";
  const cueToRead = cues[activeCueIndex];
  const nextCueExists = activeCueIndex + 1 < cues.length;
  const audioExpected = !silentPlayback && voiceState !== "error"
    && (ttsStatus === "queued" || ttsStatus === "ready" || (latestAssistantMessage?.utteranceId != null && ttsStatus === undefined));

  useEffect(() => {
    if (!messageId || !allowReading || hasAudioClock || speechCompleted || !cueToRead || !nextCueExists) return;
    const punctuationPause = /[.!?…]$/.test(cueToRead) ? 250 : 0;
    const readTime = Math.max(1400, cueToRead.length / 14 * 1000) + punctuationPause;
    // Give a pending first audio segment time to take over the cue clock.
    const waitForAudio = audioExpected && activeCueIndex === 0 ? 1200 : 0;
    const timer = window.setTimeout(() => setActiveCueIndex(activeCueIndex + 1), readTime + waitForAudio);
    return () => window.clearTimeout(timer);
  }, [messageId, allowReading, hasAudioClock, speechCompleted, cueToRead, nextCueExists, audioExpected, activeCueIndex]);

  // Move with the segment that has actually started playing. A single TTS
  // segment can span several visual cues (commas are a common boundary), so
  // schedule every covered cue inside the segment instead of showing only its
  // first line until the next audio segment arrives.
  useEffect(() => {
    if (activeAudio) return; // HTML5 Audio controls exact index directly below

    if (!livePlaybackSegment) {
      segmentClockRef.current = { key: "", startedAtMs: 0, baseElapsed: 0 };
      return;
    }

    if (voiceState === "speaking" && livePlaybackSegment) {
      const fullText = cues.join(" ");
      const segText = subtitlePlainText(livePlaybackSegment);
      if (!segText) return;

      const previousMatch = segmentMatchRef.current;
      const repeatedSegment = previousMatch.text === segText
        && livePlaybackRevision !== previousMatch.revision && livePlaybackElapsedSeconds === 0;
      const searchFrom = previousMatch.messageId !== messageId ? 0
        : previousMatch.text === segText && !repeatedSegment ? previousMatch.start : previousMatch.end;
      const matched = findSegmentRangeInText(fullText, segText, searchFrom)
        ?? findSegmentRangeInText(fullText, segText);
      if (matched) {
        const { startPos, endPos: segmentEnd } = matched;
        segmentMatchRef.current = { messageId, text: segText, start: startPos, end: segmentEnd, revision: livePlaybackRevision };
        const cueStarts: number[] = [];
        let charsSoFar = 0;
        let matchedStartIndex = 0;

        for (let i = 0; i < cues.length; i++) {
          cueStarts.push(charsSoFar);
          const cueEnd = charsSoFar + cues[i].length;
          if (startPos <= cueEnd) {
            matchedStartIndex = i;
            break;
          }
          charsSoFar = cueEnd + 1;
        }
        for (let i = cueStarts.length; i < cues.length; i++) {
          cueStarts.push(cueStarts[i - 1] + cues[i - 1].length + 1);
        }
        const takingOver = !wasSpeakingRef.current;
        setActiveCueIndex((previous) => takingOver ? matchedStartIndex : Math.max(previous, matchedStartIndex));

        const totalDuration = livePlaybackTotalDurationSeconds > 0
          ? livePlaybackTotalDurationSeconds
          : livePlaybackDurationSeconds;
        const segmentKey = `${messageId}:${livePlaybackRevision}:${segText}`;
        if (segmentClockRef.current.key !== segmentKey) {
          segmentClockRef.current = {
            key: segmentKey,
            startedAtMs: Date.now(),
            baseElapsed: Math.max(0, livePlaybackElapsedSeconds),
          };
        }
        const effectiveElapsedSeconds = segmentClockRef.current.baseElapsed
          + Math.max(0, (Date.now() - segmentClockRef.current.startedAtMs) / 1000);
        const spanLength = Math.max(1, segmentEnd - startPos);

        if (totalDuration > 0 && spanLength > 0) {
          const getCueWeight = (cue: string) => {
            const trimmed = cue.trim();
            const pause = /[.!?…]$/.test(trimmed) ? 10 : /[,;:—–]$/.test(trimmed) ? 5 : 0;
            return Math.max(1, trimmed.length) + pause;
          };
          const coveredIndices: number[] = [];
          for (let i = matchedStartIndex; i < cues.length; i++) {
            if (i > matchedStartIndex && cueStarts[i] >= segmentEnd) break;
            coveredIndices.push(i);
          }
          const coveredWeights = coveredIndices.map((idx) => getCueWeight(cues[idx]));
          const totalWeight = coveredWeights.reduce((sum, w) => sum + w, 0) || 1;
          const onsetSeconds = matchedStartIndex === 0 && segmentClockRef.current.baseElapsed === 0 ? 0.10 : 0;

          const timers: number[] = [];
          let caughtUpIndex = matchedStartIndex;
          let cumulativeWeight = coveredWeights[0] ?? 0;
          for (let k = 1; k < coveredIndices.length; k++) {
            const i = coveredIndices[k];
            const progress = Math.min(0.96, Math.max(0, cumulativeWeight / totalWeight));
            cumulativeWeight += coveredWeights[k];
            const rawDelayMs = (progress * totalDuration + onsetSeconds - effectiveElapsedSeconds) * 1000;
            const delayMs = k === 1 && matchedStartIndex === 0 && effectiveElapsedSeconds < 0.05
              ? Math.max(rawDelayMs, Math.min(totalDuration * 1000 * 0.42, 420))
              : rawDelayMs;
            if (delayMs <= 0) {
              caughtUpIndex = Math.max(caughtUpIndex, i);
            } else {
              timers.push(window.setTimeout(() => {
                setActiveCueIndex((previous) => Math.max(previous, i));
              }, delayMs));
            }
          }
          if (caughtUpIndex > matchedStartIndex) {
            setActiveCueIndex((previous) => Math.max(previous, caughtUpIndex));
          }
          return () => timers.forEach((timer) => window.clearTimeout(timer));
        }
      }
    }
  }, [messageId, livePlaybackSegment, livePlaybackDurationSeconds, livePlaybackElapsedSeconds, livePlaybackTotalDurationSeconds, livePlaybackRevision, voiceState, loading, hasVoicePending, cues, activeAudio]);

  // Once playback ends, keep only the final cue as the muted previous line.
  // A newly generated but not-yet-spoken message remains current.
  useEffect(() => {
    if (voiceState === "stopping") {
      wasSpeakingRef.current = false;
      setExpiredMessageId(messageId);
      setSpeechCompleted(false);
      return;
    }
    if (voiceState === "speaking") setExpiredMessageId(null);
    if (hasAudioClock) {
      wasSpeakingRef.current = true;
      setSpeechCompleted(false);
      setExpiredMessageId(null);
      return;
    }
    if (silentPlayback || voiceState === "error") {
      wasSpeakingRef.current = false;
      return;
    }
    if (wasSpeakingRef.current && voiceState !== "speaking" && !loading && !hasVoicePending) {
      wasSpeakingRef.current = false;
      setActiveCueIndex(cues.length > 0 ? cues.length - 1 : 0);
      setSpeechCompleted(true);
    }
  }, [voiceState, hasAudioClock, loading, hasVoicePending, cues.length, silentPlayback, messageId]);

  // Bloom keeps the final spoken cue visible briefly, then dismisses it.
  useEffect(() => {
    if (!speechCompleted || !messageId) return;
    const timer = window.setTimeout(() => setExpiredMessageId(messageId), 1800);
    return () => window.clearTimeout(timer);
  }, [speechCompleted, messageId]);

  // HTML5 Audio Sync (REST Mode)
  useEffect(() => {
    if (!activeAudio || cues.length <= 1) return;

    const handleTimeUpdate = () => {
      if (!activeAudio.duration || isNaN(activeAudio.duration) || activeAudio.duration <= 0) return;
      const progress = Math.min(1, Math.max(0, (activeAudio.currentTime + 0.12) / activeAudio.duration));

      const getCueWeight = (cue: string) => {
        const hasPunctuation = /[.,:!?…]$/.test(cue.trim());
        return cue.length + (hasPunctuation ? 8 : 0);
      };

      const totalWeight = cues.reduce((sum, c) => sum + getCueWeight(c), 0);
      let cumulative = 0;
      let target = cues.length - 1;

      for (let i = 0; i < cues.length; i++) {
        cumulative += getCueWeight(cues[i]);
        if (progress <= cumulative / totalWeight) {
          target = i;
          break;
        }
      }
      
      setActiveCueIndex(target);
    };

    const handleEnded = () => {
      setActiveCueIndex(cues.length > 0 ? cues.length - 1 : 0);
    };

    activeAudio.addEventListener("timeupdate", handleTimeUpdate);
    activeAudio.addEventListener("loadedmetadata", handleTimeUpdate);
    activeAudio.addEventListener("play", handleTimeUpdate);
    activeAudio.addEventListener("ended", handleEnded);

    handleTimeUpdate();

    return () => {
      activeAudio.removeEventListener("timeupdate", handleTimeUpdate);
      activeAudio.removeEventListener("loadedmetadata", handleTimeUpdate);
      activeAudio.removeEventListener("play", handleTimeUpdate);
      activeAudio.removeEventListener("ended", handleEnded);
    };
  }, [activeAudio, cues]);

  useEffect(() => {
    const cue = viewportRef.current?.querySelector<HTMLElement>(
      speechCompleted ? '[data-completed-cue="true"]' : '[data-active-cue="true"]',
    );
    if (!cue) return;
    if (speechCompleted) return;
    const animation = animateSubtitleCue(cue);
    return () => {
      animation?.cancel();
    };
  }, [activeCueIndex, messageId, speechCompleted]);

  // Build the visible cue stack
  const MAX_VISIBLE_CUES = 2;
  const effectiveIndex = messageId === lastMessageIdRef.current
    ? Math.min(Math.max(0, activeCueIndex), Math.max(0, cues.length - 1))
    : 0;
  const dismissed = interrupted || expiredMessageId === messageId || voiceState === "stopping"
    || (!latestIsAssistant && voiceState !== "speaking" && !useSegment);
  const currentCue = dismissed ? "" : cues[effectiveIndex] ?? "";
  useEffect(() => {
    cueCallback.current?.(currentCue);
  }, [messageId, currentCue]);

  const visibleCues: { text: string; index: number; key: string; age: number }[] = [];

  if (cues.length > 0 && speechCompleted) {
    const finalIndex = cues.length - 1;
    visibleCues.push({
      text: cues[finalIndex],
      index: finalIndex,
      key: `cue-${messageId}-${finalIndex}`,
      age: 1,
    });
    visibleCues.push({
      text: "\u00A0",
      index: -1,
      key: `completed-space-${messageId}`,
      age: 0,
    });
  } else if (cues.length > 0) {
    const startIdx = Math.max(0, effectiveIndex - MAX_VISIBLE_CUES + 1);
    
    // Pad with empty cues so we ALWAYS render exactly MAX_VISIBLE_CUES elements
    const actualCuesCount = effectiveIndex - startIdx + 1;
    const missingCount = MAX_VISIBLE_CUES - actualCuesCount;
    
    for (let i = 0; i < missingCount; i++) {
      visibleCues.push({
        text: "\u00A0",
        index: -100 - i,
        key: `empty-${messageId}-${i}`,
        age: MAX_VISIBLE_CUES - 1 - i,
      });
    }

    for (let i = startIdx; i <= effectiveIndex && i < cues.length; i++) {
      visibleCues.push({
        text: cues[i],
        index: i,
        key: `cue-${messageId}-${i}`,
        age: effectiveIndex - i,
      });
    }
  } else {
    for (let i = 0; i < MAX_VISIBLE_CUES; i++) {
      visibleCues.push({
        text: "\u00A0",
        index: -100 - i,
        key: `empty-no-cues-${i}`,
        age: MAX_VISIBLE_CUES - 1 - i,
      });
    }
  }

  return (
    <div className="message-list subtitles-mode" ref={containerRef} role="region" aria-label="Субтитры Iris">
      <div className="subtitles-viewport" ref={viewportRef}>
        {visibleCues.filter((cue) => !dismissed && (!compact || (cue.age === (speechCompleted ? 1 : 0) && cue.text.trim()))).map((cue) => {
          const isActive = cue.age === 0;
          const ageClass = isActive
            ? "is-latest is-active-cue"
            : cue.age === 1
              ? "is-previous is-fading-cue"
              : "is-older";

          return (
            <article
              key={cue.key}
              className={`message assistant subtitle-cue ${ageClass}`}
              data-active-cue={isActive && cue.text.trim() ? "true" : undefined}
              data-completed-cue={speechCompleted && cue.age === 1 ? "true" : undefined}
            >
              <p data-i18n-skip>{cue.text}</p>
            </article>
          );
        })}

        {latestAssistantMessage?.ttsError && (
          <div className="message-error" data-i18n-skip>
            {latestAssistantMessage.ttsError}
          </div>
        )}

        {waitingForText && (
          <div className="assistant-thinking subtitle-status" ref={thinkingRef} role="status">
            <span></span>
            <span></span>
            <span></span>
            <span className="thinking-text">Думаю . . .</span>
          </div>
        )}

        {!loading && voiceState === "recording" && (
          <div className="chat-subtitle-status subtitle-status">Слушаю . . .</div>
        )}

        {!loading && voiceState === "transcribing" && (
          <div className="chat-subtitle-status subtitle-status">Распознаю . . .</div>
        )}
      </div>
    </div>
  );
}
