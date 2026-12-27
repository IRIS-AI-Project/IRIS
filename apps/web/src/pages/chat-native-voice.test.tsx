// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { notify } from "../notifications";
import type { NativeVoiceState } from "../api";
import type { BackendEvent, PublicSettings, ReadinessResponse } from "../types";

const mockApi = vi.hoisted(() => ({
  getNativeVoiceState: vi.fn(),
  startNativeVoice: vi.fn(),
  stopNativeVoice: vi.fn(),
  setNativeVoiceMute: vi.fn(),
  setNativeVoiceVolume: vi.fn(),
  getReadiness: vi.fn(),
  getTimelineMessages: vi.fn(),
  getCharacterState: vi.fn(),
  getConversationDebug: vi.fn(),
  interruptVoiceSession: vi.fn(),
  restoreVoiceModels: vi.fn(),
  controlVoicePreparation: vi.fn(),
  sendChatMessage: vi.fn(),
  sendLiveTextMessage: vi.fn(),
  getVoiceTtsStatus: vi.fn(),
  requestJson: vi.fn(),
}));

const mockSocketConnect = vi.fn().mockResolvedValue(undefined);
const mockSocketClose = vi.fn();

vi.mock("../api", () => ({
  ...mockApi,
  isDesktopManaged: () => true,
  resolveApiUrl: (p: string) => p,
  voiceWebSocketUrl: (s: string) => `ws://127.0.0.1/ws/voice/${s}`,
  voiceInputWebSocketUrl: (s: string) => `ws://127.0.0.1/ws/voice-input/${s}`,
}));

vi.mock("../voice-live", () => ({
  PlaybackCoordinator: class {
    acquire() {}
    release() {}
    cancel() {}
    snapshot() { return null; }
    isOwner() { return true; }
  },
  TTSStreamPlayer: class {
    updateOptions() {}
    setMuted() {}
    unlock() { return Promise.resolve(); }
    begin() {}
    enqueue() { return Promise.resolve(); }
    finish() {}
    stop() {}
    setOutputDevice() { return Promise.resolve(); }
  },
  VoiceSocketClient: class {
    activeUtteranceId: string | null = null;
    connect() { return mockSocketConnect(); }
    close() { mockSocketClose(); }
    send() {}
    activate(id: string) { this.activeUtteranceId = id; }
    clearActive() { this.activeUtteranceId = null; }
    cancel() { return false; }
  },
}));

vi.mock("../vad", () => ({
  BrowserVadRecorder: class {
    start() {
      throw new Error("BrowserVadRecorder must not be used when native WASAPI voice is enabled");
    }
    stop() {}
    setMuted() {}
  },
  PcmInputClient: class {
    connect() {
      throw new Error("PcmInputClient must not be used when native WASAPI voice is enabled");
    }
    sendPcm() {}
    close() {}
  },
}));

import { ChatPage } from "./chat";

const readyWithNative: ReadinessResponse = {
  phase: "ready",
  text_chat: "ready",
  stt: "ready",
  tts: "ready",
  vad: "ready",
  live_ready: true,
  native_audio: true,
  errors: [],
};

const baseSettings = {
  voice_volume: 1.0,
  voice_muted: false,
  voice_language: "ru",
  voice_input_device_id: "",
  voice_output_device_id: "",
} as PublicSettings;

function chatView(events: BackendEvent[] = []) {
  return (
    <ChatPage
      sessionId="sess-1"
      sessionStarting={false}
      isActive={true}
      events={events}
      settings={baseSettings}
      readiness={readyWithNative}
      avatarStatus={null}
      avatarHostStatus={null}
      showInAppAvatar={false}
      onRefreshEvents={vi.fn().mockResolvedValue(undefined)}
      onOpenMemory={vi.fn()}
      onStartNewDialog={vi.fn().mockResolvedValue(undefined)}
      onRetryAvatar={vi.fn().mockResolvedValue(undefined)}
    />
  );
}

function renderChat(events: BackendEvent[] = []) {
  return render(chatView(events));
}

function playbackEvent(type: string, utteranceId: string, text?: string): BackendEvent {
  return {
    id: crypto.randomUUID(), type, level: "info", message: type,
    created_at: new Date().toISOString(),
    metadata: { session_id: "sess-1", utterance_id: utteranceId, text, duration_seconds: 2 },
  };
}

describe("ChatPage native WASAPI voice lifecycle", () => {
  it("ignores late terminal events from an older playback while a new one is speaking", async () => {
    const old = playbackEvent("voice.playback_segment_started", "old", "Старый ответ.");
    const current = playbackEvent("voice.playback_segment_started", "new", "Встреча в 12:45.");
    const view = renderChat([old, current]);
    await waitFor(() => expect(screen.getByText("Встреча в 12:45.")).toBeTruthy());
    view.rerender(chatView([
      old, current, playbackEvent("voice.playback_interrupted", "old"),
      playbackEvent("voice.playback_finished", "old"),
    ]));
    await waitFor(() => expect(screen.getByText("Встреча в 12:45.")).toBeTruthy());
    expect(screen.queryByText("Думаю . . .")).toBeNull();
  });

  it("stops the native utterance by ID and ignores its delayed segments after the shortcut", async () => {
    const current = playbackEvent("voice.playback_segment_started", "speaking-id", "Ответ вслух.");
    const view = renderChat([current]);
    await screen.findByText("Ответ вслух.");
    fireEvent.keyDown(window, { code: "KeyX", key: "X", ctrlKey: true, shiftKey: true });
    await waitFor(() => expect(mockApi.interruptVoiceSession).toHaveBeenCalledWith("sess-1", "speaking-id"));
    expect(screen.queryByText("Ответ вслух.")).toBeNull();
    view.rerender(chatView([current, playbackEvent("voice.playback_segment_started", "speaking-id", "Лишний текст.")]));
    expect(screen.queryByText("Лишний текст.")).toBeNull();
    expect(mockApi.interruptVoiceSession).toHaveBeenCalledTimes(1);
  });

  beforeEach(() => {
    vi.clearAllMocks();
    mockApi.getNativeVoiceState.mockResolvedValue({
      active: false,
      muted: false,
      volume: 1.0,
      phase: "idle",
      iris_speaking: false,
      speech_energy: 0,
      input_device_id: "",
      output_device_id: "",
      session_id: null,
      native_audio: true,
      error: null,
    });
    mockApi.startNativeVoice.mockResolvedValue({
      active: true,
      muted: false,
      volume: 1.0,
      phase: "listening",
      iris_speaking: false,
      speech_energy: 0,
      input_device_id: "",
      output_device_id: "",
      session_id: "sess-1",
      native_audio: true,
      error: null,
    });
    mockApi.stopNativeVoice.mockResolvedValue({
      active: false,
      muted: false,
      volume: 1.0,
      phase: "idle",
      iris_speaking: false,
      speech_energy: 0,
      input_device_id: "",
      output_device_id: "",
      session_id: null,
      native_audio: true,
      error: null,
    });
    mockApi.getTimelineMessages.mockResolvedValue({ items: [] });
    mockApi.getCharacterState.mockResolvedValue(null);
    mockApi.getReadiness.mockResolvedValue(readyWithNative);
    mockApi.interruptVoiceSession.mockResolvedValue({});
  });

  afterEach(() => {
    cleanup();
  });

  it("restores history without replaying subtitles and accepts the next live segment", async () => {
    mockApi.getTimelineMessages.mockResolvedValue({ items: [
      { id: "saved", role: "assistant", content: "Сохранённый ответ.", utterance_id: "old" },
    ] });
    const view = renderChat();
    await waitFor(() => expect(mockApi.getTimelineMessages).toHaveBeenCalled());
    await waitFor(() => expect(screen.queryByRole("button", { name: /Начать/i })).toBeNull());
    expect(view.container.querySelector(".subtitle-cue")).toBeNull();
    view.rerender(chatView([playbackEvent("voice.playback_segment_started", "new", "Новый ответ.")]));
    expect(await screen.findByText("Новый ответ.")).toBeTruthy();
  });

  it("clears the 85% notification when voice.state wins the startup race", async () => {
    const dismiss = vi.spyOn(notify, "dismiss");
    let finish!: () => void;
    mockApi.startNativeVoice.mockReturnValueOnce(new Promise<void>(resolve => { finish = resolve; }));
    const view = renderChat();
    fireEvent.click(screen.getByRole("button", { name: /Начать/i }));
    await waitFor(() => expect(mockApi.startNativeVoice).toHaveBeenCalled());
    view.rerender(chatView([{
      ...playbackEvent("voice.state", "current"),
      metadata: { session_id: "sess-1", native_voice_active: true, muted: true },
    }]));
    finish();
    await waitFor(() => expect(dismiss).toHaveBeenCalledWith("voice-microphone-startup"));
    dismiss.mockRestore();
  });

  it("starts native WASAPI voice instead of BrowserVadRecorder and keeps it alive on unmount", async () => {
    const view = renderChat();
    const startButton = screen.getByRole("button", { name: /Начать/i });
    fireEvent.click(startButton);

    await waitFor(() => {
      expect(mockApi.startNativeVoice).toHaveBeenCalledWith("sess-1");
    });
    expect(mockSocketConnect).toHaveBeenCalled();

    // Closing the main window to tray unmounts ChatPage; native voice must stay active.
    view.unmount();
    expect(mockApi.stopNativeVoice).not.toHaveBeenCalled();
  });

  it("restores active native voice state and displays tray transcript events after reopening", async () => {
    mockApi.getNativeVoiceState.mockResolvedValue({
      active: true,
      muted: false,
      volume: 1.0,
      phase: "listening",
      iris_speaking: false,
      speech_energy: 0,
      input_device_id: "",
      output_device_id: "",
      session_id: "sess-1",
      native_audio: true,
      error: null,
    });

    const events: BackendEvent[] = [
      {
        id: "evt-transcript-1",
        type: "voice.transcript.final",
        level: "info",
        message: "Voice transcript finalized",
        created_at: new Date().toISOString(),
        metadata: { session_id: "sess-1", text: "Привет из трея" },
      },
    ];

    renderChat(events);

    await waitFor(() => {
      expect(mockApi.getNativeVoiceState).toHaveBeenCalled();
      expect(screen.getByText("Привет из трея")).toBeTruthy();
    });
    expect(mockSocketConnect).toHaveBeenCalled();
  });

  it("keeps a newer voice.state event when the initial state request resolves late", async () => {
    let resolveInitialState: (state: NativeVoiceState) => void = () => undefined;
    mockApi.getNativeVoiceState.mockReturnValue(new Promise((resolve) => {
      resolveInitialState = resolve;
    }));

    const event: BackendEvent = {
      id: "evt-voice-state-new",
      type: "voice.state",
      level: "info",
      message: "Voice state changed",
      created_at: new Date().toISOString(),
      metadata: {
        session_id: "sess-1",
        active: true,
        native_voice_active: true,
        muted: true,
        volume: 0,
        sound_muted: false,
      },
    };

    renderChat([event]);
    await waitFor(() => expect(mockApi.getNativeVoiceState).toHaveBeenCalled());
    resolveInitialState({
      active: true,
      native_voice_active: true,
      muted: false,
      volume: 0,
      sound_muted: true,
      phase: "listening",
      iris_speaking: false,
      speech_energy: 0,
      input_device_id: "",
      output_device_id: "",
      session_id: "sess-1",
      native_audio: true,
      error: null,
    });

    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Звук включён" })).toBeTruthy();
      expect(screen.getByTitle(/^Микрофон выключен \(нажмите, чтобы включить\)/)).toBeTruthy();
    });
    expect(mockSocketConnect).toHaveBeenCalled();
  });

  it("syncs sound and microphone from voice.state without echoing native requests", async () => {
    const event: BackendEvent = {
      id: "evt-voice-state-muted",
      type: "voice.state",
      level: "info",
      message: "Voice state changed",
      created_at: new Date().toISOString(),
      metadata: {
        session_id: "sess-1",
        active: true,
        native_voice_active: true,
        muted: true,
        volume: 1,
        sound_muted: true,
      },
    };

    renderChat([event]);

    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Звук выключен" })).toBeTruthy();
      expect(screen.getByTitle(/^Микрофон выключен \(нажмите, чтобы включить\)/)).toBeTruthy();
    });
    expect(mockApi.setNativeVoiceMute).not.toHaveBeenCalled();
    expect(mockApi.setNativeVoiceVolume).not.toHaveBeenCalled();
  });

  it("does not apply an older voice.state event over a local sound toggle", async () => {
    mockApi.getNativeVoiceState.mockResolvedValue({
      active: true,
      native_voice_active: true,
      muted: false,
      volume: 1,
      sound_muted: false,
      phase: "listening",
      iris_speaking: false,
      speech_energy: 0,
      input_device_id: "",
      output_device_id: "",
      session_id: "sess-1",
      native_audio: true,
      error: null,
    });
    mockApi.setNativeVoiceVolume.mockResolvedValue(undefined);
    const view = renderChat();
    await waitFor(() => expect(screen.getByRole("button", { name: "Звук включён" })).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "Звук включён" }));

    view.rerender(
      <ChatPage
        sessionId="sess-1"
        sessionStarting={false}
        isActive={true}
        events={[{
          id: "evt-voice-state-old",
          type: "voice.state",
          level: "info",
          message: "Voice state changed",
          created_at: new Date(Date.now() - 10_000).toISOString(),
          metadata: { session_id: "sess-1", active: false, native_voice_active: false, muted: false, volume: 1, sound_muted: false },
        }]}
        settings={baseSettings}
        readiness={readyWithNative}
        avatarStatus={null}
        avatarHostStatus={null}
        showInAppAvatar={false}
        onRefreshEvents={vi.fn().mockResolvedValue(undefined)}
        onOpenMemory={vi.fn()}
        onStartNewDialog={vi.fn().mockResolvedValue(undefined)}
        onRetryAvatar={vi.fn()}
      />,
    );

    await waitFor(() => expect(screen.getByRole("button", { name: "Звук выключен" })).toBeTruthy());
    expect(mockApi.setNativeVoiceVolume).toHaveBeenCalledWith(0);
  });

  it("rolls back a sound toggle when the native request fails", async () => {
    mockApi.getNativeVoiceState.mockResolvedValue({
      active: true,
      native_voice_active: true,
      muted: false,
      volume: 1,
      sound_muted: false,
      phase: "listening",
      iris_speaking: false,
      speech_energy: 0,
      input_device_id: "",
      output_device_id: "",
      session_id: "sess-1",
      native_audio: true,
      error: null,
    });
    mockApi.setNativeVoiceVolume.mockRejectedValueOnce(new Error("request failed"));
    renderChat();
    await waitFor(() => expect(screen.getByRole("button", { name: "Звук включён" })).toBeTruthy());

    fireEvent.click(screen.getByRole("button", { name: "Звук включён" }));

    await waitFor(() => expect(screen.getByRole("button", { name: "Звук включён" })).toBeTruthy());
    expect(mockApi.setNativeVoiceVolume).toHaveBeenCalledWith(0);
  });
});
