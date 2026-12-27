import type { VoiceServerEvent } from "./types";
import { setAudioContextOutput } from "./audio-devices";
import { audioAnalyzer } from "./audio-analyzer";

export type TTSStreamPlayerOptions = {
  prebufferSegments?: number;
  prebufferMs?: number;
  playbackRate?: number;
  startLeadMs?: number;
  outputDeviceId?: string;
  onTiming?: (timing: PlaybackTiming) => void;
};

export type PlaybackTiming = {
  stage: "decoded" | "scheduled" | "started";
  segment_id: number;
  decode_ms?: number;
  unlock_ms?: number;
  receive_to_decode_ms?: number;
  buffer_wait_ms?: number;
  schedule_lead_ms?: number;
  base_latency_ms?: number;
  output_latency_ms?: number;
};

type DecodedSegment = { buffer: AudioBuffer; text: string; segmentId: number; readyAtMs: number };

export type PlaybackOwner = "unity" | "desktop_ui" | "none";

export type PlaybackLease = {
  owner: Exclude<PlaybackOwner, "none">;
  utteranceId: string;
  generation: number;
};

/** Ensures the browser and Unity never play the same utterance concurrently. */
export class PlaybackCoordinator {
  private current: PlaybackLease | null = null;
  private generation = 0;

  acquire(owner: Exclude<PlaybackOwner, "none">, utteranceId: string): PlaybackLease {
    this.generation += 1;
    this.current = { owner, utteranceId, generation: this.generation };
    return this.current;
  }

  release(lease: PlaybackLease | null): boolean {
    if (!lease || !this.isCurrent(lease)) return false;
    this.current = null;
    return true;
  }

  cancel(): void {
    this.generation += 1;
    this.current = null;
  }

  isOwner(owner: Exclude<PlaybackOwner, "none">, utteranceId: string): boolean {
    return this.current?.owner === owner && this.current.utteranceId === utteranceId;
  }

  isCurrent(lease: PlaybackLease): boolean {
    return this.current?.generation === lease.generation
      && this.current.utteranceId === lease.utteranceId
      && this.current.owner === lease.owner;
  }

  snapshot(): PlaybackLease | null {
    return this.current;
  }
}

export class TTSStreamPlayer {
  private static readonly NATIVE_PREBUFFER_MS = 120;
  private static readonly NATIVE_PREBUFFER_SECONDS = 0.75;
  private context: AudioContext | null = null;
  private muted = false;

  setMuted(muted: boolean): void {
    if (this.muted === muted) return;
    this.muted = muted;
    if (!this.context) return;
    for (const source of this.sources) {
      try {
        if (muted) source.disconnect(this.context.destination);
        else source.connect(this.context.destination);
      } catch { /* A source may have finished between the snapshot and disconnect. */ }
    }
  }
  private scheduledFrom = 0;
  private scheduledUntil = 0;

  get isPlaying(): boolean {
    const context = this.context;
    return !this.muted && context?.state === "running" &&
      this.sources.size > 0 && context.currentTime >= this.scheduledFrom && context.currentTime < this.scheduledUntil;
  }

  private sources = new Set<AudioBufferSourceNode>();
  private readyBuffers: DecodedSegment[] = [];
  private generation = 0;
  private started = false;
  private decodedBySegment = new Map<number, DecodedSegment>();
  private nextDecodedSegment = 0;
  private pendingDecodes = 0;
  private activeUtteranceId: string | null = null;
  private lastQueuedSegment = -1;
  private serverFinished = false;
  private prebufferTimer: ReturnType<typeof globalThis.setTimeout> | null = null;
  private prebufferSegments: number;
  private underrunPrebufferSegments = 0;
  private underrunsThisUtterance = 0;
  private utteranceStreamMode: "native" | "chunked" = "chunked";
  private prebufferMs: number;
  private startLeadMs: number;
  private outputDeviceId: string;
  private currentSinkId: string | null = null;
  private onTiming?: (timing: PlaybackTiming) => void;

  constructor(
    private readonly onStarted: (utteranceId?: string | null) => void,
    private readonly onFinished: (utteranceId?: string | null) => void,
    private readonly onError: (error: Error) => void,
    options: TTSStreamPlayerOptions = {},
    private readonly onUnderrun: (gapMs: number) => void = () => undefined,
    private readonly onSegmentFinished: (text: string) => void = () => undefined,
    private readonly onDecoded: (segmentId: number, decodeMs: number) => void = () => undefined,
    private readonly onSegmentStarted: (text: string, durationSeconds: number, segmentId: number) => void = () => undefined,
  ) {
    this.prebufferSegments = Math.max(1, options.prebufferSegments ?? 1);
    this.prebufferMs = Math.max(0, options.prebufferMs ?? 0);
    this.startLeadMs = Math.max(0, options.startLeadMs ?? 30);
    this.outputDeviceId = options.outputDeviceId ?? "";
    this.onTiming = options.onTiming;
  }

  updateOptions(options: TTSStreamPlayerOptions): void {
    if (options.onTiming !== undefined) this.onTiming = options.onTiming;
    this.prebufferSegments = Math.max(1, options.prebufferSegments ?? this.prebufferSegments);
    this.prebufferMs = Math.max(0, options.prebufferMs ?? this.prebufferMs);
    this.startLeadMs = Math.max(0, options.startLeadMs ?? this.startLeadMs);
    const newOutputDeviceId = options.outputDeviceId ?? this.outputDeviceId;
    if (newOutputDeviceId !== this.outputDeviceId) {
      this.outputDeviceId = newOutputDeviceId;
      if (this.context && this.currentSinkId !== newOutputDeviceId) {
        void this.setOutputDevice(newOutputDeviceId).catch(() => undefined);
      }
    }
  }

  async unlock(): Promise<void> {
    this.context ??= new AudioContext();
    if (this.outputDeviceId && this.currentSinkId !== this.outputDeviceId) {
      this.currentSinkId = this.outputDeviceId;
      await setAudioContextOutput(this.context, this.outputDeviceId);
    }
    if (this.context.state === "suspended") await this.context.resume();
  }

  async setOutputDevice(deviceId: string): Promise<void> {
    this.outputDeviceId = deviceId;
    if (this.context && this.currentSinkId !== deviceId) {
      this.currentSinkId = deviceId;
      await setAudioContextOutput(this.context, deviceId);
    }
  }

  begin(utteranceId: string): void {
    if (this.activeUtteranceId !== utteranceId) {
      // The underrun ratchet buys smoothness with latency, so it has to be able
      // to give that latency back: an utterance that never starved lowers it by
      // one step. Without this it only ever climbs, and the first stutter of a
      // session taxes every reply after it.
      if (this.underrunsThisUtterance === 0 && this.underrunPrebufferSegments > 0) {
        this.underrunPrebufferSegments -= 1;
      }
      this.underrunsThisUtterance = 0;
      this.stop();
    }
    this.activeUtteranceId = utteranceId;
    this.serverFinished = false;
    this.utteranceStreamMode = "chunked";
  }

  enqueue(
    utteranceId: string,
    segmentId: number,
    data: ArrayBuffer,
    audio: Pick<VoiceServerEvent, "format" | "sample_rate" | "channels" | "text" | "stream_mode" | "provider"> = {},
  ): Promise<void> {
    if (utteranceId !== this.activeUtteranceId) return Promise.resolve();
    if (audio.stream_mode === "native") {
      this.utteranceStreamMode = "native";
    }
    if (segmentId !== this.lastQueuedSegment + 1) {
      const error = new Error(`Unexpected TTS segment order: ${segmentId}`);
      this.onError(error);
      return Promise.reject(error);
    }
    this.lastQueuedSegment = segmentId;
    const generation = this.generation;
    this.pendingDecodes += 1;
    const decodeStarted = performance.now();
    const result = (async () => {
      await this.unlock();
      const context = this.context!;
      const decodeAudioStarted = performance.now();
      const buffer = await context.decodeAudioData(data.slice(0));
      const decoded = { buffer, text: audio.text ?? "", segmentId, readyAtMs: performance.now() };
      if (generation !== this.generation || utteranceId !== this.activeUtteranceId) return;
      this.onDecoded(segmentId, Math.round(performance.now() - decodeStarted));
      this.reportTiming({ stage: "decoded", segment_id: segmentId,
        unlock_ms: decodeAudioStarted - decodeStarted,
        decode_ms: decoded.readyAtMs - decodeAudioStarted,
        receive_to_decode_ms: decoded.readyAtMs - decodeStarted });
      this.decodedBySegment.set(segmentId, decoded);
      this.flushDecodedInOrder();
    })();
    void result
      .catch((error: unknown) => {
        if (generation === this.generation) {
          this.onError(error instanceof Error ? error : new Error("Could not decode TTS audio"));
        }
      })
      .finally(() => {
        if (generation === this.generation) {
          this.pendingDecodes -= 1;
          this.maybeFinished();
        }
      });
    return result;
  }

  finish(utteranceId: string): void {
    if (utteranceId !== this.activeUtteranceId) return;
    this.serverFinished = true;
    if (!this.started && this.readyBuffers.length > 0) this.flushPrebuffer();
    this.maybeFinished();
  }

  stop(): void {
    this.generation += 1;
    this.clearPrebufferTimer();
    for (const source of this.sources) {
      source.onended = null;
      try { source.stop(); } catch { /* already stopped */ }
      source.disconnect();
    }
    this.sources.clear();
    this.readyBuffers = [];
    this.decodedBySegment.clear();
    this.nextDecodedSegment = 0;
    this.scheduledUntil = this.context?.currentTime ?? 0;
    this.started = false;
    this.pendingDecodes = 0;
    this.activeUtteranceId = null;
    this.lastQueuedSegment = -1;
    this.serverFinished = false;
    this.utteranceStreamMode = "chunked";
  }

  private maybeFinished(): void {
    if (
      this.serverFinished
      && this.pendingDecodes === 0
      && this.sources.size === 0
      && this.readyBuffers.length === 0
      && this.decodedBySegment.size === 0
    ) {
      this.serverFinished = false;
      this.utteranceStreamMode = "chunked";
      const finishedUtteranceId = this.activeUtteranceId;
      this.onFinished(finishedUtteranceId);
    }
  }

  private armPrebufferTimer(delayMs: number): void {
    if (this.prebufferTimer !== null || delayMs <= 0) return;
    this.prebufferTimer = globalThis.setTimeout(() => {
      this.prebufferTimer = null;
      this.flushPrebuffer();
    }, delayMs);
  }

  private flushDecodedInOrder(): void {
    while (this.decodedBySegment.has(this.nextDecodedSegment)) {
      const decoded = this.decodedBySegment.get(this.nextDecodedSegment)!;
      this.decodedBySegment.delete(this.nextDecodedSegment);
      this.nextDecodedSegment += 1;
      if (!this.started) {
        this.readyBuffers.push(decoded);
        const bufferedSeconds = this.readyBuffers.reduce((sum, item) => sum + item.buffer.duration, 0);
        if (this.utteranceStreamMode === "native") {
          // Let the next block catch up, with a short cap on added latency.
          if (this.serverFinished || bufferedSeconds >= TTSStreamPlayer.NATIVE_PREBUFFER_SECONDS) {
            this.flushPrebuffer();
          } else {
            this.armPrebufferTimer(TTSStreamPlayer.NATIVE_PREBUFFER_MS);
          }
        } else {
          this.armPrebufferTimer(this.prebufferMs);
          const targetSegments = Math.max(this.prebufferSegments, this.underrunPrebufferSegments);
          if (
            this.readyBuffers.length >= targetSegments
            || (this.prebufferMs > 0 && bufferedSeconds >= this.prebufferMs / 1000)
            || this.serverFinished
          ) {
            this.flushPrebuffer();
          }
        }
      } else {
        this.scheduleBuffer(decoded);
      }
    }
  }

  private clearPrebufferTimer(): void {
    if (this.prebufferTimer === null) return;
    globalThis.clearTimeout(this.prebufferTimer);
    this.prebufferTimer = null;
  }

  private flushPrebuffer(): void {
    if (this.activeUtteranceId === null || this.readyBuffers.length === 0) return;
    this.clearPrebufferTimer();
    const buffers = this.readyBuffers;
    this.readyBuffers = [];
    for (const buffer of buffers) this.scheduleBuffer(buffer);
    this.maybeFinished();
  }

  private reportTiming(timing: PlaybackTiming): void {
    if (timing.segment_id !== 0) return;
    // Timing collectors must never change audio scheduling or error handling.
    try { this.onTiming?.(timing); } catch { /* optional diagnostics */ }
  }

  private scheduleBuffer(item: DecodedSegment): void {
    const { buffer, text, segmentId } = item;
    const context = this.context!;
    const gapMs = this.started ? Math.max(0, (context.currentTime - this.scheduledUntil) * 1000) : 0;
    if (gapMs > 50) {
      this.underrunsThisUtterance += 1;
      if (this.utteranceStreamMode !== "native") {
        this.underrunPrebufferSegments = Math.min(
          3,
          Math.max(this.prebufferSegments, this.underrunPrebufferSegments) + 1,
        );
      }
      this.onUnderrun(Math.round(gapMs));
    }
    const source = context.createBufferSource();
    source.buffer = buffer;
    source.playbackRate.value = 1;
    if (!this.muted) source.connect(context.destination);
    try {
      const analyser = audioAnalyzer.getOrCreateAnalyser(context);
      if (analyser) source.connect(analyser);
    } catch {
      // Analyzer connection must never fail speech playback
    }
    const leadMs = this.utteranceStreamMode === "native" ? Math.min(this.startLeadMs, 30) : this.startLeadMs;
    const leadSeconds = leadMs / 1000;
    // Apply start lead only for the initial segment or after playback has already
    // run out; pushing future chunks forward by leadMs mid-stream creates micro-gaps.
    const startAt = this.started && this.scheduledUntil > context.currentTime
      ? this.scheduledUntil
      : Math.max(context.currentTime + leadSeconds, this.scheduledUntil);
    if (this.scheduledUntil <= context.currentTime) this.scheduledFrom = startAt;
    this.scheduledUntil = startAt + buffer.duration;
    this.sources.add(source);
    const gen = this.generation;
    const utterance = this.activeUtteranceId;
    source.onended = () => {
      if (this.generation !== gen || this.activeUtteranceId !== utterance) return;
      this.sources.delete(source);
      source.disconnect();
      this.onSegmentFinished(text);
      this.maybeFinished();
    };
    source.start(startAt);
    const segmentStartDelay = Math.max(0, (startAt - context.currentTime) * 1000);
    this.reportTiming({ stage: "scheduled", segment_id: segmentId,
      buffer_wait_ms: Math.max(0, performance.now() - item.readyAtMs),
      schedule_lead_ms: segmentStartDelay,
      base_latency_ms: Number.isFinite(context.baseLatency) ? context.baseLatency * 1000 : undefined,
      output_latency_ms: Number.isFinite(context.outputLatency) ? context.outputLatency * 1000 : undefined });
    globalThis.setTimeout(() => {
      if (this.generation === gen && this.activeUtteranceId === utterance) {
        this.onSegmentStarted(text, buffer.duration, segmentId);
      }
    }, segmentStartDelay);
    if (!this.started) {
      this.started = true;
      const startedUtteranceId = utterance;
      globalThis.setTimeout(() => {
        if (this.generation === gen && this.activeUtteranceId === utterance) {
          this.reportTiming({ stage: "started", segment_id: segmentId });
          this.onStarted(startedUtteranceId);
        }
      }, Math.max(0, (startAt - context.currentTime) * 1000));
    }
  }

}

export class VoiceSocketClient {
  private socket: WebSocket | null = null;
  private connecting: Promise<void> | null = null;
  private pendingSegment: VoiceServerEvent | null = null;
  private reconnectTimer: ReturnType<typeof globalThis.setTimeout> | null = null;
  private reconnectAttempt = 0;
  private manuallyClosed = true;
  private recovering = false;
  activeUtteranceId: string | null = null;

  constructor(
    private readonly url: string,
    private readonly onEvent: (event: VoiceServerEvent) => void,
    private readonly onAudio: (audio: ArrayBuffer, segment: VoiceServerEvent) => void,
    private readonly onConnectionState: (state: "connected" | "disconnected") => void = () => undefined,
  ) {}

  async connect(): Promise<void> {
    this.manuallyClosed = false;
    if (this.socket?.readyState === WebSocket.OPEN) return;
    if (this.connecting) return this.connecting;
    if (this.reconnectTimer !== null) {
      globalThis.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    const connection = this.openSocket();
    this.connecting = connection;
    try {
      await connection;
    } finally {
      if (this.connecting === connection) this.connecting = null;
    }
  }

  private async openSocket(): Promise<void> {
    const socket = new WebSocket(this.url);
    this.socket = socket;
    socket.binaryType = "arraybuffer";
    await new Promise<void>((resolve, reject) => {
      let opened = false;
      const deadline = globalThis.setTimeout(() => {
        reject(new Error("Voice WebSocket connection timed out"));
        socket.close();
      }, 10_000);
      const fail = () => {
        globalThis.clearTimeout(deadline);
        if (!opened) reject(new Error("Live voice connection failed"));
      };
      socket.onopen = () => {
        if (this.socket !== socket || this.manuallyClosed) { socket.close(); return; }
        globalThis.clearTimeout(deadline);
        opened = true;
        this.reconnectAttempt = 0;
        resolve();
        if (this.recovering) {
          this.recovering = false;
          this.onConnectionState("connected");
        }
      };
      socket.onerror = () => {
        fail();
        socket.close();
      };
      socket.onclose = () => {
        const isCurrent = this.socket === socket;
        fail();
        if (!isCurrent) return;
        this.socket = null;
        this.clearActive();
        if (opened && !this.manuallyClosed) {
          this.recovering = true;
          this.onConnectionState("disconnected");
        }
        // The microphone WebSocket already reconnects itself. Keep the output
        // socket in the same lifecycle, otherwise STT can succeed while the
        // backend has nowhere to stream the response after a transient reset.
        if (!this.manuallyClosed) this.scheduleReconnect();
      };
      socket.onmessage = (message) => {
        if (this.socket !== socket || this.manuallyClosed) return;
        if (message.data instanceof ArrayBuffer) {
          if (this.pendingSegment) {
            this.onAudio(message.data, this.pendingSegment);
            this.pendingSegment = null;
          }
          return;
        }
        const event = JSON.parse(String(message.data)) as VoiceServerEvent;
        if (event.type === "voice.utterance.started") {
          this.activeUtteranceId = event.utterance_id;
        }
        // A cancelled lease has no active utterance: discard every late frame
        // until a fresh server-side start establishes the next generation.
        if (event.type !== "voice.utterance.started" && !this.activeUtteranceId) return;
        if (this.activeUtteranceId && event.utterance_id !== this.activeUtteranceId) return;
        if (event.type === "tts.segment.started") this.pendingSegment = event;
        this.onEvent(event);
      };
    });
  }

  private scheduleReconnect(): void {
    if (this.reconnectTimer !== null || this.manuallyClosed) return;
    const delay = Math.min(2000, 250 * (2 ** this.reconnectAttempt));
    this.reconnectAttempt = Math.min(this.reconnectAttempt + 1, 4);
    this.reconnectTimer = globalThis.setTimeout(() => {
      this.reconnectTimer = null;
      void this.connect().catch(() => undefined);
    }, delay);
  }

  activate(utteranceId: string): void {
    this.activeUtteranceId = utteranceId;
  }

  clearActive(): void {
    this.activeUtteranceId = null;
    this.pendingSegment = null;
  }

  send(type: string, payload: Record<string, unknown> = {}): boolean {
    if (this.socket?.readyState === WebSocket.OPEN) {
      this.socket.send(JSON.stringify({ type, utterance_id: this.activeUtteranceId, ...payload }));
      return true;
    }
    return false;
  }

  cancel(): boolean { return this.send("voice.cancel"); }
  close(): void {
    this.manuallyClosed = true;
    if (this.reconnectTimer !== null) {
      globalThis.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    this.socket?.close();
    this.socket = null;
    this.connecting = null;
    this.clearActive();
    this.recovering = false;
  }
}
