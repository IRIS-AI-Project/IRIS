// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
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

function renderChat(events: BackendEvent[] = []) {
  return render(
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
    />,
  );
}

describe("ChatPage native WASAPI voice lifecycle", () => {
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
});
