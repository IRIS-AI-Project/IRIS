import { notificationStore, notify } from "./notifications";
// @vitest-environment jsdom

import "@testing-library/jest-dom/vitest";
import { act, cleanup, createEvent, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  requestJson: vi.fn().mockResolvedValue({ items: [], document: null }),
  getVoicePreview: vi.fn(),
  getSkills: vi.fn().mockResolvedValue({ plugins: {} }),
  getCodingStatus: vi.fn(), getCodingTasks: vi.fn(), getCodingTask: vi.fn(),
  getStatus: vi.fn(), getSettings: vi.fn(), getAvatarStatus: vi.fn(), getEvents: vi.fn(),
  getReadiness: vi.fn(),
  getTimelineMessages: vi.fn(), getConversationUsage: vi.fn(), getModels: vi.fn(), getBackups: vi.fn(), getAvatarOverlay: vi.fn(),
  getMemories: vi.fn(), createMemory: vi.fn(), getMemoryAudit: vi.fn(),
  getMemoryTopics: vi.fn(), getMemoryCommitments: vi.fn(),
  getPronunciations: vi.fn(), updatePronunciations: vi.fn(), updateVoiceExpression: vi.fn(), updateVoiceStyle: vi.fn(),
  getSttTerms: vi.fn(), updateSttTerms: vi.fn(),
  updateRuntimeSettings: vi.fn(), getTimelineJournal: vi.fn(), searchTimeline: vi.fn(),
  getVoiceTtsStatus: vi.fn(), sendChatMessage: vi.fn(), sendLiveTextMessage: vi.fn(), interruptVoiceSession: vi.fn(),
  installModel: vi.fn(), removeModel: vi.fn(), createBackup: vi.fn(),
  clearMemories: vi.fn(), reindexMemories: vi.fn(), resetAllCompanionData: vi.fn(),
  resetConversationSession: vi.fn(), getConversationSession: vi.fn(), getCharacterState: vi.fn(),
  confirmMemory: vi.fn(), rejectMemory: vi.fn(), deleteMemory: vi.fn(), purgeMemory: vi.fn(), restoreMemory: vi.fn(), updateMemory: vi.fn(),
  deleteTimelineRange: vi.fn(), deleteTimelineEpisode: vi.fn(), clearTimelineHistory: vi.fn(), saveDesktopApiKey: vi.fn(), sendAvatarTestEmotion: vi.fn(),
  sendAvatarTestGesture: vi.fn(), sendAvatarTestPhrase: vi.fn(), stopAvatar: vi.fn(), updateAvatarOverlay: vi.fn(),
  getLlmTokenStats: vi.fn(), getLlmTotalTokens: vi.fn(), getLlmTokenRecords: vi.fn(), resetLlmTokenStats: vi.fn(),
  getTimelineOverview: vi.fn(),
}));

vi.mock("./api", async original => ({
  ...await original<typeof import("./api")>(),
  ...api,
  isDesktopManaged: () => false,
  resolveApiUrl: (value: string) => value,
  voiceWebSocketUrl: () => "ws://test/voice",
  voiceInputWebSocketUrl: () => "ws://test/voice-input",
  WS_EVENTS_URL: "ws://test/events",
}));

import App from "./App";
import { SettingsPage } from "./settings/SettingsPage";
import { JournalPage } from "./journal";
import { MemoryPage } from "./memory";
import { BrowserVadRecorder, PcmInputClient } from "./vad";
import { TTSStreamPlayer, VoiceSocketClient } from "./voice-live";
import type { PublicSettings } from "./types";

const settings = {
  developer_mode_enabled: false,
  provider: "deepseek", model: "deepseek-flash", personality: "default", interface_locale: "ru" as const, voice_language: "ru",
  voice_microphone_profile: "balanced", voice_input_device_id: "", voice_output_device_id: "", voice_vad: { configured_provider: "silero", active_provider: "silero", ready: true, fallback: false },
  voice_input_diagnostic_audio_enabled: false,
  voice_stt_model: "small", voice_tts_enabled: true, avatar_enabled: false, avatar_placement: "desktop_overlay", avatar_in_app_visible: true, avatar_in_app_quality: "high", avatar_desktop_quality: "medium", voice_tts_voice: "ru_f1",
  voice_tts_provider: "teratts", voice_tts_model: "TeraSpace/TeraTTSv2", voice_tts_device: "cpu", voice_tts_style: "auto", voice_tts_expression_level: "natural",
  voice_playback_rate: 1, voice_live_playback_prebuffer_segments: 2, voice_live_playback_prebuffer_ms: 700,
  voice_live_playback_start_lead_ms: 30,
  chat_history_limit: 40, episodes_enabled: true, episode_soft_inactivity_minutes: 30,
  episode_hard_inactivity_minutes: 120, episode_maximum_messages: 100, episode_maximum_estimated_tokens: 12000,
  memory_enabled: true, memory_mode: "balanced", memory_incognito: false, log_level: "info",
  live_conversation_enabled: true, live_conversation_participant_mode: "one_to_one",
  live_conversation_engagement: "balanced", live_conversation_initiative: "rare",
  live_conversation_address_strictness: "balanced", live_conversation_interruption_sensitivity: "balanced",
  live_conversation_pause_tolerance: "natural", live_conversation_emotion_expression: "natural",
  live_conversation_mood_recovery: "natural", live_conversation_recent_event_weight: "balanced",
  live_conversation_echo_mode: "auto",
  api_key_configured: true, available_personalities: ["default"], available_voice_languages: ["ru"],
  available_tts_voices: ["ru_f1"],
};


function chooseSelectOption(trigger: HTMLElement, name: string | RegExp) {
  fireEvent.click(trigger);
  fireEvent.click(screen.getByRole("option", { name }));
}

function settingButton(label: string): HTMLElement {
 const nav=screen.getByRole('navigation',{name:/^(Разделы настроек|Settings sections)$/});
 const groups: Record<string,string>={
 'Разговор':'Общение','Голос Iris':'Общение','Микрофон и звук':'Общение','Распознавание речи':'Общение','Аватар':'Общение',
 'Поиск в интернете':'Интернет и окружение','Город, погода и новости':'Интернет и окружение',
 'Сохранение и приватность':'Память и данные','Управление данными':'Память и данные','Резервные копии':'Память и данные',
 'Интерфейс и окно':'Приложение','Сочетания клавиш':'Приложение','Уведомления':'Приложение',
 'API-ключи':'Подключения','Локальные модели':'Подключения','Расходы и запросы':'Подключения',
 'Состояние Iris':'Диагностика','Для разработчиков':'Диагностика','Журнал событий':'Диагностика',
 'Data management':'Memory and data'
 };
 if(groups[label]){const group=within(nav).getByRole('button',{name:groups[label]});if(group.getAttribute('aria-expanded')!=='true')fireEvent.click(group);}
 return within(nav).getByRole('button',{name:label});
}

class MockWebSocket {
  onopen: (() => void) | null = null;
  onmessage: ((event: MessageEvent) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  close() {}
  send() {}
}

beforeEach(() => {
  vi.stubGlobal("WebSocket", MockWebSocket);
  Object.defineProperty(HTMLElement.prototype, "scrollTo", { configurable: true, value: vi.fn() });
  Object.defineProperty(HTMLDialogElement.prototype, "showModal", { configurable: true, value() { this.setAttribute("open", ""); } });
  Object.defineProperty(HTMLDialogElement.prototype, "close", { configurable: true, value() { this.removeAttribute("open"); this.dispatchEvent(new Event("close")); } });
  api.requestJson.mockResolvedValue({ items: [], document: null });
  api.getCodingStatus.mockResolvedValue({
    enabled: true, configured_enabled: true, available: true, availability_reason: null,
    docker_cli_available: true, docker_daemon_available: true, docker_image_available: true,
    docker_image_name: "neuroasist-sandbox:latest", model: "deepseek-coder", available_models: [],
    project_root: "", allowed_project_roots: [], workspace_name: "work", workspace_root: "", auto_delegate: false, queued_count: 0,
  });
  api.getCodingTasks.mockResolvedValue([]);
  api.getStatus.mockResolvedValue({ app_name: "Iris", backend: "ok", database: "ok", version: "1.0.0", api_key_configured: true, llm_provider: "deepseek", llm_model: "deepseek-flash" });
  api.getSettings.mockResolvedValue(settings);
  api.getReadiness.mockResolvedValue({ live_ready: false, text_chat: "ready", stt: "loading", tts: "loading", vad: "ready", errors: [] });
  api.getAvatarStatus.mockResolvedValue({ enabled: false, protocol_version: 1, broadcast_policy: "", client_count: 0, clients: [], emotion_engine: { mapping_valid: true, current_emotion: "neutral", target_emotion: "neutral", intensity: 0, gesture: "", motion_profile: "", attack_ms: 0, minimum_hold_ms: 0, release_ms: 0, generation: 0, speaking: false } });
  api.getEvents.mockResolvedValue({ events: [] });
  api.getTimelineMessages.mockResolvedValue({ items: [], next_offset: null });
  api.getTimelineOverview.mockResolvedValue({ count: 0, latest: null, preview: null });
  api.getLlmTotalTokens.mockResolvedValue({ total_tokens: 0 });
  api.getConversationUsage.mockResolvedValue({ active_seconds: 0, tracking_started_at: "2026-10-29T00:00:00Z" });
  api.interruptVoiceSession.mockResolvedValue(undefined);
  api.resetConversationSession.mockResolvedValue({ session_id: "test-session", messages: 0, episodes: 0 });
  api.getConversationSession.mockResolvedValue({ session_id: "test-session", created: false });
  api.getModels.mockResolvedValue({ models: [] });
  api.getBackups.mockResolvedValue([]);
  api.getAvatarOverlay.mockResolvedValue({ visible: true, always_on_top: true, locked: true, scale: 1, monitor: "", x: 0, y: 0, width: 0, height: 0 });
  api.getPronunciations.mockResolvedValue({ pronunciations: {} });
  api.getSttTerms.mockResolvedValue({ terms: {} });
  api.getMemories.mockResolvedValue({ items: [] });
  api.createMemory.mockResolvedValue({ memory: {} });
  api.getMemoryAudit.mockResolvedValue({ items: [] });
  api.deleteMemory.mockResolvedValue({ memory: {} });
  api.purgeMemory.mockResolvedValue({ memory: { id: "memory-1", purged: true } });
  api.restoreMemory.mockResolvedValue({ memory: {} });
  api.updateMemory.mockResolvedValue({ memory: {} });
  api.updateRuntimeSettings.mockResolvedValue(settings);
  api.getCharacterState.mockResolvedValue({
    mood: { primary_emotion: "neutral", expression_strength: "subtle", secondary_emotions: [] },
    relationship: {},
    causes: [],
    incognito: false,
    updated_at: "2026-01-01T00:00:00Z",
  });
  api.getLlmTokenStats.mockResolvedValue({
    timeframe: "24h", total_tokens: 0, prompt_tokens: 0, completion_tokens: 0, reasoning_tokens: 0,
    cache_hit_tokens: 0, cache_miss_tokens: 0, cache_hit_rate: 0, request_count: 0, success_count: 0,
    error_count: 0, latency_avg_ms: 0, latency_p95_ms: 0, estimated_cost_usd: 0,
    by_purpose: {}, by_model: {}, timeseries: [],
  });
  api.getLlmTokenRecords.mockResolvedValue({ items: [], total: 0, limit: 20, offset: 0 });
});

afterEach(() => {
  notify.dismissAll();
  cleanup();
  window.localStorage.clear();
  delete window.__NEUROASIST_DESKTOP_CONFIG__;
  vi.clearAllMocks();
});

it("returns from the Coding Agent workbench when its disable drain finishes", async () => {
  const draining = {
    id: "coding-agent", title: "Coding Agent", experimental: true, enabled: true, disabling: true,
  };
  let finishDrain = false;
  api.requestJson.mockImplementation(async (path: string) => path === "/skills" ? {
    web_search: true,
    reminders: true,
    text_editor: { enabled: false, revision: 1, model_available: true },
    plugins: { "coding-agent": finishDrain ? { ...draining, enabled: false, disabling: false } : draining },
  } : {});

  render(<App />);
  const nav = await screen.findByRole("navigation", { name: "Разделы приложения" });
  await act(async () => { fireEvent.click(within(nav).getByRole("button", { name: "Навыки" })); });
  const openTasks = await screen.findByRole("button", { name: "Открыть задачи" }, { timeout: 5000 });
  await act(async () => { fireEvent.click(openTasks); });
  await screen.findByRole("heading", { name: "Задачи кодинг-агента" }, { timeout: 5000 });

  finishDrain = true;
  await waitFor(() => {
    expect(within(nav).getByRole("button", { name: "Навыки" })).toHaveAttribute("aria-current", "page");
    expect(screen.queryByRole("heading", { name: "Задачи кодинг-агента" })).toBeNull();
  }, { timeout: 4000 });
}, 15_000);

describe("русский интерфейс", () => {
  it("retries a lost text request with the same client id and renders a completed replay", async () => {
    const unlock = vi.spyOn(TTSStreamPlayer.prototype, "unlock").mockResolvedValue();
    const connect = vi.spyOn(VoiceSocketClient.prototype, "connect").mockResolvedValue();
    api.sendLiveTextMessage.mockRejectedValueOnce(new Error("lost HTTP response")).mockResolvedValueOnce({
      session_id: "test-session", utterance_id: "original", voice_request_id: "original", message_id: "saved-user",
      assistant_message_id: "saved-reply", reply: "Восстановленный ответ", status: "completed", replayed: true,
    });
    try {
      render(<App />);
      fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
      fireEvent.click(await screen.findByRole("button", { name: "Начать" }));
      const composer = await screen.findByPlaceholderText("Ввод сообщения...");
      fireEvent.change(composer, { target: { value: "мой вопрос" } });
      fireEvent.submit(composer.closest("form")!);
      await waitFor(() => expect(api.sendLiveTextMessage).toHaveBeenCalledTimes(1));
      const retry = await screen.findByRole("button", { name: "Повторить" });
      fireEvent.click(retry);
      fireEvent.submit(composer.closest("form")!);
      await waitFor(() => expect(api.sendLiveTextMessage).toHaveBeenCalledTimes(2));
      expect(api.sendLiveTextMessage.mock.calls[1]).toEqual(api.sendLiveTextMessage.mock.calls[0]);
      await waitFor(() => expect(screen.queryByRole("button", { name: "Отправка сообщения" })).not.toBeInTheDocument());
      expect(api.sendChatMessage).not.toHaveBeenCalled();
    } finally { unlock.mockRestore(); connect.mockRestore(); }
  });

  it.each([false, true])("clears an interrupted spinner even when the HTTP response is late (%s)", async (lateResponse) => {
    const unlock = vi.spyOn(TTSStreamPlayer.prototype, "unlock").mockResolvedValue();
    let client: VoiceSocketClient;
    const connect = vi.spyOn(VoiceSocketClient.prototype, "connect").mockImplementation(async function (this: VoiceSocketClient) { client = this; });
    let resolveLive!: (value: unknown) => void;
    const response = { session_id: "test-session", utterance_id: "original", voice_request_id: "original", status: "streaming" };
    api.sendLiveTextMessage.mockImplementationOnce(() => lateResponse ? new Promise(resolve => { resolveLive = resolve; }) : Promise.resolve(response));
    try {
      render(<App />);
      fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
      fireEvent.click(await screen.findByRole("button", { name: "Начать" }));
      const composer = await screen.findByPlaceholderText("Ввод сообщения...");
      fireEvent.change(composer, { target: { value: "вопрос" } });
      fireEvent.submit(composer.closest("form")!);
      await waitFor(() => expect(screen.getByRole("button", { name: "Отправка сообщения" })).toBeDisabled());
      const sessionChecks = api.getConversationSession.mock.calls.length;
      fireEvent(window, new Event("focus"));
      expect(api.getConversationSession).toHaveBeenCalledTimes(sessionChecks);
      api.getTimelineMessages.mockResolvedValue({ items: [{ id: "saved-reply", role: "assistant", content: "Сохранённая часть", status: "interrupted", utterance_id: "original" }] });
      const connectionState = (client! as unknown as { onConnectionState: (state: "connected" | "disconnected") => void }).onConnectionState;
      act(() => { client!.clearActive(); connectionState("disconnected"); });
      expect(screen.queryByRole("button", { name: "Отправка сообщения" })).not.toBeInTheDocument();
      if (lateResponse) await act(async () => resolveLive(response));
      expect(client!.activeUtteranceId).toBeNull();
      await act(async () => { connectionState("connected"); });
      await waitFor(() => expect(api.getTimelineMessages).toHaveBeenCalledWith(50, "test-session"));
    } finally { unlock.mockRestore(); connect.mockRestore(); }
  });

  it.each(["Темы", "Планы"])("submits and clears the search query in %s", async section => {
    api.getMemories.mockResolvedValue({ items: [], next_offset: null });
    const rows = [{ id: "first", title: "Alpha", status: section === "Темы" ? "active" : "open", links: [], evidence: [] }, { id: "second", title: "Beta", status: section === "Темы" ? "active" : "open", links: [], evidence: [] }];
    api.getMemoryTopics.mockImplementation(async query => ({ items: rows.filter(item => !query || item.title.includes(query)) }));
    api.getMemoryCommitments.mockImplementation(async (_status, query) => ({ items: rows.filter(item => !query || item.title.includes(query)) }));
    render(<MemoryPage />);
    fireEvent.click(screen.getByRole("button", { name: new RegExp(`^${section}`) }));
    await screen.findByText("Beta");
    fireEvent.change(screen.getByRole("textbox", { name: "Поиск по памяти" }), { target: { value: "Alpha" } });
    fireEvent.click(screen.getByRole("button", { name: "Найти в памяти" }));
    await waitFor(() => expect(screen.queryByText("Beta")).not.toBeInTheDocument());
    if (section === "Темы") expect(api.getMemoryTopics).toHaveBeenLastCalledWith("Alpha");
    else expect(api.getMemoryCommitments).toHaveBeenLastCalledWith(undefined, "Alpha");
    fireEvent.click(screen.getByRole("button", { name: "Очистить" }));
    await screen.findByText("Beta");
    if (section === "Планы") {
      const input = screen.getByRole("textbox", { name: "Поиск по памяти" });
      fireEvent.change(input, { target: { value: "No match" } });
      fireEvent.click(screen.getByRole("button", { name: "Найти в памяти" }));
      expect(await screen.findByText("По запросу ничего не найдено")).toBeVisible();
      expect(screen.queryByText("Предстоящих планов пока нет")).not.toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "Очистить поиск" }));
      expect(input).toHaveValue("");
      expect(await screen.findByText("Beta")).toBeVisible();
    }
  });

  it("loads the next page of saved memories", async () => {
    const item = (id: string) => ({ id, status: "active", predicate: "note", value_text: id, source_message_ids: [], access_count: 0 });
    api.getMemories.mockImplementation(async (_status, _query, offset) => offset
      ? { items: [item("second page")], next_offset: null }
      : { items: [item("first page")], next_offset: 100 });
    render(<MemoryPage />);
    await screen.findByText("first page");
    fireEvent.click(screen.getByRole("button", { name: "Загрузить ещё" }));
    await screen.findByText("second page");
    expect(api.getMemories).toHaveBeenLastCalledWith("active", undefined, 100);
    expect(screen.queryByRole("button", { name: "Загрузить ещё" })).not.toBeInTheDocument();
  });

  it("оставляет раздел окна доступным без подключения к ядру", () => {
    render(<SettingsPage
      settings={null} avatarStatus={null} avatarOverlay={null} events={[]}
      onRefreshEvents={vi.fn()} onRefreshAvatar={vi.fn()} onAvatarOverlayChanged={vi.fn()}
      onInterfaceLocaleChange={vi.fn()} onSettingsChanged={vi.fn()}
    />);
    const navigation = screen.getByRole("navigation", { name: "Разделы настроек" });
    fireEvent.click(settingButton("Диагностика"));
    fireEvent.click(settingButton("Интерфейс и окно"));
    expect(screen.getByRole("heading", { name: "Интерфейс и окно" })).toBeVisible();
    expect(screen.getByRole("button", { name: "Вернуть исходный размер" })).toBeVisible();
  });
  it("открывает отдельный раздел эталонного окна в системных настройках", async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Настройки" }));
    const navigation = await screen.findByRole("navigation", { name: "Разделы настроек" });
    fireEvent.click(settingButton("Диагностика"));
    fireEvent.click(settingButton("Интерфейс и окно"));
    expect(screen.getByRole("heading", { name: "Интерфейс и окно" })).toBeVisible();
    expect(screen.getByRole("button", { name: "Вернуть исходный размер" })).toBeDisabled();
    expect(screen.getByRole("switch", { name: /Запретить изменение размера окна/ })).toBeDisabled();
  }, 10_000);
  it("открывает историю обновлений из О приложении и возвращает фокус", async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Настройки" }));
    await screen.findByRole("navigation", { name: "Разделы настроек" }, { timeout: 5000 });
    fireEvent.click(settingButton("О приложении"));
    const opener = await screen.findByRole("button", { name: "Что нового" });
    opener.focus();
    fireEvent.click(opener);

    expect(await screen.findByRole("dialog", { name: "Что нового" }, { timeout: 5000 })).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Закрыть диалог" }));

    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: "Что нового" })).not.toBeInTheDocument();
      expect(opener).toHaveFocus();
    });
  }, 15_000);

  it("собирает диалог в отдельную рабочую область с закреплённым композером", async () => {
    api.getReadiness.mockResolvedValue({ live_ready: true, text_chat: "ready", stt: "ready", tts: "ready", vad: "ready", errors: [] });
    const { container } = render(<App />);

    await screen.findByRole("button", { name: "Диалог" });
    expect(screen.getByRole("img", { name: "Iris" })).toBeInTheDocument();
    expect(container.querySelector("img.brand-logo-wordmark")).toHaveAttribute("src", "/brand/iris-wordmark-light.svg");
    fireEvent.click(screen.getByRole("button", { name: "Диалог" }));
    expect(container.querySelector("main.workspace-chat")).toBeInTheDocument();
    expect(container.querySelector(".workspace-chat > .chat-view")).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Начать" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Начать" }));
    expect(await screen.findByRole("button", { name: "Live" })).toBeInTheDocument();
    expect(container.querySelector(".chat-panel .message-list")).toBeInTheDocument();
    expect(container.querySelector(".chat-panel .chat-composer")).toBeInTheDocument();
    expect(container.querySelector(".chat-composer textarea")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Свободные руки" })).not.toBeInTheDocument();
  });

  it("отправляет форму по Enter и оставляет Shift+Enter для новой строки", async () => {
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    fireEvent.click(await screen.findByRole("button", { name: "Начать" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Новый диалог" })).not.toBeDisabled());
    const composer = await screen.findByPlaceholderText("Ввод сообщения...");

    const enterEvent = createEvent.keyDown(composer, { key: "Enter", isComposing: false });
    fireEvent(composer, enterEvent);
    expect(enterEvent.defaultPrevented).toBe(true);

    const shiftEnterEvent = createEvent.keyDown(composer, {
      key: "Enter", shiftKey: true, isComposing: false,
    });
    fireEvent(composer, shiftEnterEvent);
    expect(shiftEnterEvent.defaultPrevented).toBe(false);
  });

  it("позволяет свободно вводить текст в поле сообщения и обновляет значение", async () => {
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    fireEvent.click(await screen.findByRole("button", { name: "Начать" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Новый диалог" })).not.toBeDisabled());
    const composer = await screen.findByPlaceholderText("Ввод сообщения...");

    fireEvent.focus(composer);
    fireEvent.change(composer, { target: { value: "Привет, Iris!" } });
    expect(composer).toHaveValue("Привет, Iris!");
  });

  it("поддерживает многострочный ввод и содержит элемент регулировки высоты", async () => {
    const { container } = render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    fireEvent.click(await screen.findByRole("button", { name: "Начать" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Новый диалог" })).not.toBeDisabled());
    const composer = await screen.findByPlaceholderText("Ввод сообщения...");
    const resizer = container.querySelector(".chat-composer-resizer");
    expect(resizer).toBeInTheDocument();

    // Вводим многострочный текст (3 строки)
    fireEvent.change(composer, { target: { value: "Первая строка\nВторая строка\nТретья строка" } });
    expect(composer).toHaveValue("Первая строка\nВторая строка\nТретья строка");

    // Проверяем наличие SVG фона с классом chat-composer-bg
    const plate = container.querySelector(".chat-composer-bg");
    expect(plate).toBeInTheDocument();
  });

  it("озвучивает готовое уведомление Coding Agent через фоновой TTS-запрос", async () => {
    const play = vi.fn(async () => undefined);
    const pause = vi.fn();
    const previousAudio = globalThis.Audio;

    class TestAudio {
      playbackRate = 1;
      onended: (() => void) | null = null;
      onerror: (() => void) | null = null;

      constructor(_url: string) {}
      addEventListener() {}
      removeEventListener() {}

      pause() { pause(); }

      play() {
        return play();
      }
    }

    vi.stubGlobal("Audio", TestAudio);
    api.getEvents.mockResolvedValue({
      events: [{
        id: "coding-review-event",
        type: "coding.review_notification",
        level: "info",
        message: "Coding Agent task is ready for review",
        created_at: "2026-09-01T00:00:00Z",
        metadata: {
          session_id: "test-session",
          message_id: "coding-review-message",
          notification: "Coding Agent закончил задачу.",
          voice_request_id: "coding-review-voice",
        },
      }],
    });
    api.getVoiceTtsStatus.mockResolvedValue({
      voice_request_id: "coding-review-voice",
      status: "ready",
      audio_url: "/voice/audio/coding-review.wav",
    });

    try {
      render(<App />);
      fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
      // The notification itself opens the dialog, even if it beats timeline loading.
      await screen.findByRole("button", { name: "Завершить" });
      await waitFor(() => expect(api.getVoiceTtsStatus).toHaveBeenCalledWith("coding-review-voice"));
      await waitFor(() => expect(play).toHaveBeenCalledOnce());
      const subtitles = screen.getByRole("region", { name: "Субтитры Iris" });
      pause.mockClear();
      fireEvent.click(screen.getByRole("button", { name: "Обзор" }));
      expect(screen.getByText("Coding Agent закончил задачу.")).toBeVisible();
      expect(screen.getByRole("region", { name: "Субтитры Iris" })).toBe(subtitles);
      expect(screen.getByRole("button", { name: "Включить микрофон" })).toBeVisible();
      const notificationHost = screen.getByRole("complementary", { name: "Уведомления приложения" });
      expect(notificationHost.querySelector(".notification-pinned-slot")).toContainElement(subtitles);
      expect(document.querySelector(".background-conversation-host")).toBeNull();
      expect(pause).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole("button", { name: "Диалог" }));
      expect(screen.getByRole("region", { name: "Субтитры Iris" })).toBe(subtitles);
      expect(screen.getByText("Coding Agent закончил задачу.")).toBeVisible();
      expect(play).toHaveBeenCalledOnce();
      expect(pause).not.toHaveBeenCalled();
    } finally {
      vi.stubGlobal("Audio", previousAudio);
    }
  });

  it("принимает уведомление Coding Agent как обычный live-ответ Iris", async () => {
    api.getEvents.mockResolvedValue({
      events: [{
        id: "coding-live-review-event",
        type: "coding.review_notification",
        level: "info",
        message: "Coding Agent task is ready for review",
        created_at: "2026-09-01T00:00:00Z",
        metadata: {
          session_id: "test-session",
          message_id: "coding-live-review-message",
          notification: "Coding Agent закончил задачу.",
          voice_utterance_id: "coding-live-utterance",
        },
      }],
    });

    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    await screen.findByRole("button", { name: "Завершить" });
    await waitFor(() => expect(api.getEvents).toHaveBeenCalled());
    expect(api.getVoiceTtsStatus).not.toHaveBeenCalled();
  });

  it("переключает sidebar в компактный режим без смены активного раздела", async () => {
    const { container } = render(<App />);

    await screen.findByRole("button", { name: "Обзор" });
    const collapseButton = screen.getByRole("button", { name: "Свернуть меню" });
    expect(collapseButton).toHaveAttribute("aria-pressed", "false");
    expect(screen.getByRole("button", { name: "Обзор" })).toHaveAttribute("aria-current", "page");

    fireEvent.click(collapseButton);

    expect(container.querySelector(".app-shell")).toHaveClass("is-sidebar-collapsed");
    expect(screen.getByRole("button", { name: "Развернуть меню" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("button", { name: "Обзор" })).toHaveAttribute("aria-current", "page");
    expect(container.querySelector("img.brand-logo-mark")).toHaveAttribute("src", "/brand/iris-mark-light.svg");
    expect(window.localStorage.getItem("iris.sidebar.collapsed")).toBe("true");

    fireEvent.click(screen.getByRole("button", { name: "Диалог" }));
    expect(container.querySelector("main.workspace-chat")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Развернуть меню" }));
    expect(container.querySelector(".app-shell")).not.toHaveClass("is-sidebar-collapsed");
    expect(container.querySelector("img.brand-logo-wordmark")).toHaveAttribute("src", "/brand/iris-wordmark-light.svg");
  });

  it("восстанавливает компактный sidebar из локального предпочтения", async () => {
    window.localStorage.setItem("iris.sidebar.collapsed", "true");
    const { container } = render(<App />);

    await screen.findByRole("button", { name: "Обзор" });
    expect(container.querySelector(".app-shell")).toHaveClass("is-sidebar-collapsed");
    expect(screen.getByRole("button", { name: "Развернуть меню" })).toHaveAttribute("aria-pressed", "true");
  });

  it("управляет drawer с aria-состоянием, фокусом, scrim и Escape", async () => {
    const { container } = render(<App />);

    const menuButton = await screen.findByRole("button", { name: "Открыть меню" });
    expect(menuButton).toHaveAttribute("aria-expanded", "false");
    expect(menuButton).toHaveAttribute("aria-controls", "main-sidebar");

    fireEvent.click(menuButton);
    const sidebar = screen.getByRole("complementary", { name: "Основная навигация" });
    await waitFor(() => expect(menuButton).toHaveFocus());
    expect(menuButton).toHaveAttribute("aria-expanded", "true");
    expect(container.querySelector(".sidebar.is-open")).toBeInTheDocument();
    expect(within(sidebar).queryByRole("button", { name: "Закрыть меню" })).not.toBeInTheDocument();
    expect(container.querySelector("img.brand-logo-wordmark")).toHaveAttribute("src", "/brand/iris-wordmark-light.svg");

    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(menuButton).toHaveFocus());
    expect(menuButton).toHaveAttribute("aria-expanded", "false");

    fireEvent.click(menuButton);
    const scrim = document.querySelector<HTMLButtonElement>(".navigation-scrim");
    expect(scrim).not.toBeNull();
    fireEvent.click(scrim!);
    await waitFor(() => expect(menuButton).toHaveAttribute("aria-expanded", "false"));
  });

  it("показывает картинку до начала и возвращает встроенный аватар в разговоре", async () => {
    api.getSettings.mockResolvedValue({ ...settings, avatar_placement: "in_app" });
    window.__NEUROASIST_DESKTOP_CONFIG__ = {
      apiBaseUrl: "",
      apiToken: "",
      wsEventsUrl: "",
      safeMode: false,
      unityAvatar: true,
      coreStatus: "ready",
    };
    const { container } = render(<App />);

    const chatButton = await screen.findByRole("button", { name: "Диалог" });
    vi.stubGlobal("__TAURI_INTERNALS__", undefined);
    mockWindows("main");
    mockIPC(() => undefined, { shouldMockEvents: true });
    const presentationModes = () => api.requestJson.mock.calls
      .filter(([path]) => path === "/avatar/presentation")
      .map(([, options]) => JSON.parse(options.body).mode);
    try {
      fireEvent.click(chatButton);
      await screen.findByRole("button", { name: "Начать" });
      expect(container.querySelector(".chat-welcome-portrait img")).toHaveAttribute("src", "/brand/iris-pixel/seated.png");
      expect(container.querySelector(".in-app-avatar-stage")).not.toBeInTheDocument();
      expect(presentationModes()).toEqual([]);
      fireEvent.click(screen.getByRole("button", { name: "Начать" }));
      expect(presentationModes()).toEqual(["portrait"]);
      expect(container.querySelector(".chat-welcome-portrait")).not.toBeInTheDocument();
      expect(container.querySelector(".chat-panel.has-in-app-avatar .in-app-avatar-stage")).toBeInTheDocument();
      expect(container.querySelector(".chat-avatar-away")).not.toBeInTheDocument();

      fireEvent.click(screen.getByRole("button", { name: "Настройки" }));
      fireEvent.click(await screen.findByRole("button", { name: "Аватар" }));
      expect(screen.getByText("Вид аватара")).toBeInTheDocument();
      expect(screen.getByLabelText("2D")).not.toBeChecked();
      expect(screen.getByLabelText("3D")).toBeChecked();
      expect(screen.getByLabelText("3D")).toBeDisabled();
      expect(screen.getByText("Где показывать аватар")).toBeInTheDocument();
      expect(screen.getByLabelText("Внутри Iris")).toBeChecked();
      expect(screen.getByLabelText("На рабочем столе")).not.toBeChecked();
    } finally {
      await act(async () => { cleanup(); });
      vi.unstubAllGlobals();
    }
  });

  it("заменяет знак на встроенный аватар при смене размещения в активном диалоге", async () => {
    const { container } = render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    expect(container.querySelector(".chat-avatar-away")).not.toBeInTheDocument();
    fireEvent.click(await screen.findByRole("button", { name: "Начать" }));
    expect(screen.getByRole("img", { name: "Ирис в другом месте — аватар на рабочем столе" })).toBeInTheDocument();
    expect(container.querySelector(".in-app-avatar-stage")).not.toBeInTheDocument();

    api.updateRuntimeSettings.mockResolvedValue({ ...settings, avatar_placement: "in_app" });
    api.getSettings.mockResolvedValue({ ...settings, avatar_placement: "in_app" });
    fireEvent.click(screen.getByRole("button", { name: "Настройки" }));
    fireEvent.click(await screen.findByRole("button", { name: "Аватар" }));
    fireEvent.click(screen.getByLabelText("Внутри Iris"));
    await waitFor(() => expect(api.updateRuntimeSettings).toHaveBeenCalledWith({ avatar_placement: "in_app" }));
    fireEvent.click(screen.getByRole("button", { name: "Диалог" }));
    expect(container.querySelector(".chat-avatar-away")).not.toBeInTheDocument();
    await waitFor(() => expect(container.querySelector(".in-app-avatar-stage-2d .iris-sprite")).toHaveAttribute("height", "74"));
  });

  it("по умолчанию показывает кадрирование целиком и предлагает вариант по пояс", async () => {
    api.getSettings.mockResolvedValue({ ...settings, avatar_placement: "desktop_overlay" });
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Настройки" }));
    fireEvent.click(await screen.findByRole("button", { name: "Аватар" }));
    expect(screen.getByLabelText("2D")).toBeChecked();
    expect(screen.getByLabelText("3D")).toBeDisabled();
    expect(screen.getByText("Временно недоступно")).toBeInTheDocument();
    expect(screen.getByLabelText("Целиком")).toBeChecked();
    expect(screen.getByLabelText("По пояс")).not.toBeChecked();
  });

  it("сохраняет качество аватара отдельно для приложения и рабочего стола", async () => {
    window.__NEUROASIST_DESKTOP_CONFIG__ = {
      apiBaseUrl: "",
      apiToken: "",
      wsEventsUrl: "",
      safeMode: false,
      unityAvatar: true,
      coreStatus: "ready",
    };
    let confirmed = { ...settings };
    api.getSettings.mockImplementation(async () => confirmed);
    api.updateRuntimeSettings.mockImplementation(async patch => {
      confirmed = { ...confirmed, ...patch };
      return confirmed;
    });
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Настройки" }));
    fireEvent.click(await screen.findByRole("button", { name: "Аватар" }));
    expect(screen.getByLabelText("По пояс")).toBeInTheDocument();
    expect(screen.getByLabelText("В полный рост")).toBeChecked();
    expect(screen.queryByLabelText("Целиком")).not.toBeInTheDocument();
    const inside = await screen.findByLabelText("Качество внутри Iris");
    const desktop = screen.getByLabelText("Качество на рабочем столе");
    expect(inside).toHaveTextContent("Высокое");
    expect(desktop).toHaveTextContent("Среднее");
    chooseSelectOption(desktop, "Высокое");
    await waitFor(() => expect(desktop).toHaveTextContent("Высокое"));
    expect(api.updateRuntimeSettings).toHaveBeenLastCalledWith({ avatar_desktop_quality: "high" });
    expect(inside).toHaveTextContent("Высокое");
    chooseSelectOption(inside, "Низкое");
    await waitFor(() => expect(inside).toHaveTextContent("Низкое"));
    expect(api.updateRuntimeSettings).toHaveBeenLastCalledWith({ avatar_in_app_quality: "low" });
    expect(desktop).toHaveTextContent("Высокое");
  });

  it("не связывает встроенный аватар со скрытым внешним оверлеем", async () => {
    api.getSettings.mockResolvedValue({ ...settings, avatar_placement: "in_app", avatar_in_app_visible: true });
    api.getAvatarOverlay.mockResolvedValue({ visible: false, always_on_top: true, locked: true, scale: 1, monitor: "", x: 0, y: 0, width: 0, height: 0 });
    const { container } = render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    fireEvent.click(screen.getByRole("button", { name: "Начать" }));
    expect(container.querySelector(".chat-panel.has-in-app-avatar .in-app-avatar-stage")).toBeInTheDocument();
  });

  it("скрывает аватар на время центрального поиска и возвращает после Escape", async () => {
    api.getSettings.mockResolvedValue({ ...settings, avatar_placement: "in_app", avatar_in_app_visible: true });
    const { container } = render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    fireEvent.click(screen.getByRole("button", { name: "Начать" }));
    const avatar = container.querySelector(".in-app-avatar-stage");
    expect(avatar).not.toHaveStyle({ visibility: "hidden" });
    fireEvent.keyDown(window, { key: "л", code: "KeyK", ctrlKey: true });
    expect(await screen.findByRole("dialog", { name: "Найти в Iris" })).toBeInTheDocument();
    expect(avatar).toHaveStyle({ visibility: "hidden" });
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Найти в Iris" })).not.toBeInTheDocument());
    expect(avatar).not.toHaveStyle({ visibility: "hidden" });
  });

  it("восстанавливает активную сессию без сброса диалога при новом входе", async () => {
    render(<App />);

    await screen.findByRole("button", { name: "Диалог" });
    await waitFor(() => expect(api.getConversationSession).toHaveBeenCalledTimes(1));
    expect(api.resetConversationSession).not.toHaveBeenCalled();
  });

  it("ожидает активную сессию и не подмешивает общую историю в новый диалог", async () => {
    let resolveSession!: (value: { session_id: string; created: boolean }) => void;
    api.getConversationSession.mockImplementationOnce(() => new Promise(resolve => { resolveSession = resolve; }));
    api.getTimelineMessages.mockImplementation(async (_limit, session) => ({
      items: session === "morning-session" ? [] : [{ id: "yesterday", role: "assistant", content: "Вчерашний разговор", metadata: {} }],
      next_offset: null,
    }));
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    await waitFor(() => expect(api.getConversationSession).toHaveBeenCalled());
    expect(api.getTimelineMessages).not.toHaveBeenCalled();

    await act(async () => resolveSession({ session_id: "morning-session", created: true }));

    await waitFor(() => expect(api.getTimelineMessages).toHaveBeenCalledWith(50, "morning-session"));
    expect(screen.queryByText("Вчерашний разговор")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Начать" })).toBeVisible();
  });

  it("показывает начало диалога при возвращении к окну после завершения старой сессии", async () => {
    api.getTimelineMessages.mockImplementation(async (_limit, session) => ({
      items: session === "test-session" ? [{ id: "evening", role: "assistant", content: "Вечерний разговор", metadata: {} }] : [],
      next_offset: null,
    }));
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    expect(await screen.findByText("Вечерний разговор")).toBeVisible();
    api.getConversationSession.mockResolvedValue({ session_id: "morning-session", created: true });

    fireEvent(window, new Event("focus"));

    expect(await screen.findByRole("button", { name: "Начать" })).toBeVisible();
    expect(screen.queryByText("Вечерний разговор")).not.toBeInTheDocument();
    expect(api.resetConversationSession).not.toHaveBeenCalled();
    expect(api.getTimelineMessages).toHaveBeenLastCalledWith(50, "morning-session");
  });

  it("сохраняет открытый чат при переходе между разделами", async () => {
    api.getTimelineMessages.mockResolvedValue({
      items: [{ id: "saved-message", role: "assistant", content: "Не теряй меня", metadata: {} }],
      next_offset: null,
    });
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    expect(await screen.findByText("Не теряй меня")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Обзор" }));
    fireEvent.click(screen.getByRole("button", { name: "Диалог" }));

    expect(screen.getByText("Не теряй меня")).toBeVisible();
    expect(api.getTimelineMessages).toHaveBeenCalledTimes(1);
  });

  it("продолжает передавать микрофон в памяти и обзоре и управляет mute из общей панели", async () => {
    const mediaDescriptor = Object.getOwnPropertyDescriptor(navigator, "mediaDevices");
    const previousWorklet = globalThis.AudioWorkletNode;
    Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: { getUserMedia: vi.fn() } });
    vi.stubGlobal("AudioWorkletNode", class {});
    api.getReadiness.mockResolvedValue({ live_ready: true, text_chat: "ready", stt: "ready", tts: "ready", vad: "ready", errors: [] });
    let capturePcm: ((pcm: ArrayBuffer, rate: number) => void) | undefined;
    const start = vi.spyOn(BrowserVadRecorder.prototype, "start").mockImplementation(async (onPcm) => {
      capturePcm = onPcm;
      return { sampleRate: 48000, channels: 1, profile: "live", settings: {}, constraints: {}, supportedConstraints: {} };
    });
    const stop = vi.spyOn(BrowserVadRecorder.prototype, "stop").mockImplementation(() => {});
    const mute = vi.spyOn(BrowserVadRecorder.prototype, "setMuted").mockImplementation(() => {});
    const close = vi.spyOn(PcmInputClient.prototype, "close").mockImplementation(() => {});
    const sendPcm = vi.spyOn(PcmInputClient.prototype, "sendPcm").mockImplementation(() => {});
    vi.spyOn(PcmInputClient.prototype, "connect").mockResolvedValue();
    vi.spyOn(VoiceSocketClient.prototype, "connect").mockResolvedValue();
    vi.spyOn(TTSStreamPlayer.prototype, "unlock").mockResolvedValue();
    try {
      render(<App />);
      await waitFor(() => expect(api.getReadiness).toHaveBeenCalled());
      fireEvent.click(screen.getByRole("button", { name: "Диалог" }));
      const startButton = await screen.findByRole("button", { name: "Начать" });
      await waitFor(() => expect(startButton).toBeEnabled());
      fireEvent.click(startButton);
      await waitFor(() => expect(start).toHaveBeenCalledOnce());
      expect(await screen.findByText("Микрофон готов")).toBeVisible();
      expect(screen.queryByText("Подготавливаю микрофон")).toBeNull();
      expect(screen.queryByRole("progressbar", { name: "Прогресс" })).toBeNull();
      stop.mockClear(); close.mockClear();
      fireEvent.click(screen.getByRole("button", { name: "Обзор" }));
      expect(await screen.findByRole("button", { name: "Выключить микрофон" })).toHaveAttribute("aria-pressed", "true");
      capturePcm!(new ArrayBuffer(32), 48000);
      expect(sendPcm).toHaveBeenCalledOnce();
      fireEvent.click(within(screen.getByRole("navigation", { name: "Разделы приложения" })).getByRole("button", { name: "Память" }));
      expect(await screen.findByTitle("Обновить память")).toBeVisible();
      capturePcm!(new ArrayBuffer(32), 48000);
      expect(sendPcm).toHaveBeenCalledTimes(2);
      fireEvent.click(screen.getByRole("button", { name: "Выключить микрофон" }));
      expect(mute).toHaveBeenLastCalledWith(true);
      fireEvent.click(screen.getByRole("button", { name: "Включить микрофон" }));
      expect(mute).toHaveBeenLastCalledWith(false);
      api.updateRuntimeSettings.mockImplementation(async (patch) => {
        const nextSettings = { ...settings, ...patch };
        api.getSettings.mockResolvedValue(nextSettings);
        return nextSettings;
      });
      const subtitles = screen.getByRole("region", { name: "Субтитры Iris" });
      fireEvent.click(screen.getByRole("button", { name: "Настройки" }));
      fireEvent.click(screen.getByRole("button", { name: "Свернуть панель разговора" }));
      expect(subtitles).not.toBeVisible();
      expect(subtitles).toBeInTheDocument();
      expect(document.querySelector(".conversation-surface.is-background")).toHaveClass("is-minimized");
      expect(screen.queryByRole("button", { name: "Выключить микрофон" })).toBeNull();
      expect(stop).not.toHaveBeenCalled();
      expect(close).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole("button", { name: "Развернуть панель разговора" }));
      expect(screen.getByRole("region", { name: "Субтитры Iris" })).toBe(subtitles);
      expect(subtitles).toBeVisible();
      expect(document.querySelector(".conversation-surface.is-background")).not.toHaveClass("is-minimized");
      const settingsNavigation = await screen.findByRole("navigation", { name: "Разделы настроек" });
      fireEvent.click(settingButton("Диагностика"));
      fireEvent.click(settingButton("Уведомления"));
      const preference = await screen.findByRole("switch", { name: /Разговор в уведомлениях/ });
      expect(preference).toBeChecked();
      fireEvent.click(preference);
      await waitFor(() => expect(api.updateRuntimeSettings).toHaveBeenCalledWith({ background_conversation_notifications_enabled: false }));
      await waitFor(() => expect(screen.queryByRole("button", { name: "Выключить микрофон" })).toBeNull());
      expect(document.querySelector(".notification-pinned-slot")).toBeEmptyDOMElement();
      capturePcm!(new ArrayBuffer(32), 48000);
      expect(sendPcm).toHaveBeenCalledTimes(3);
      fireEvent.click(preference);
      await waitFor(() => expect(screen.getByRole("button", { name: "Выключить микрофон" })).toBeVisible());
      expect(screen.getByRole("region", { name: "Субтитры Iris" })).toBe(subtitles);
      fireEvent.click(screen.getByRole("button", { name: "Диалог" }));
      capturePcm!(new ArrayBuffer(32), 48000);
      expect(sendPcm).toHaveBeenCalledTimes(4);
      expect(document.querySelector(".notification-pinned-slot")).toBeEmptyDOMElement();
      expect(start).toHaveBeenCalledOnce();
      expect(stop).not.toHaveBeenCalled();
      expect(close).not.toHaveBeenCalled();
      expect(api.resetConversationSession).not.toHaveBeenCalled();
    } finally {
      cleanup();
      vi.restoreAllMocks();
      vi.stubGlobal("AudioWorkletNode", previousWorklet);
      if (mediaDescriptor) Object.defineProperty(navigator, "mediaDevices", mediaDescriptor);
      else Reflect.deleteProperty(navigator, "mediaDevices");
    }
  }, 20_000);

  it("открывает сохранённый диалог на последнем сообщении", async () => {
    api.getTimelineMessages.mockResolvedValue({
      items: [{ id: "last-message", role: "assistant", content: "Последнее сообщение", metadata: {} }],
      next_offset: null,
    });
    const { container } = render(<App />);

    await screen.findByText("Последнее сообщение");
    const list = container.querySelector<HTMLElement>(".message-list");
    expect(list).not.toBeNull();
    Object.defineProperty(list!, "scrollHeight", { configurable: true, value: 640 });
    fireEvent.click(screen.getByRole("button", { name: "Диалог" }));

    await waitFor(() => expect(HTMLElement.prototype.scrollTo).toHaveBeenCalledWith({
      top: 640,
      behavior: "auto",
    }));
  });

  it("открывает обзор с реальными данными и переводит к диалогу", async () => {
    api.getTimelineOverview.mockResolvedValue({
      count: 1, preview: null,
      latest: { day: "2026-07-27", message_count: 8, started_at: "2026-07-27T10:00:00Z", last_activity_at: "2026-07-27T10:40:00Z", title: "Идеи интерфейса" },
    });
    api.getMemories.mockResolvedValue({
      items: [
        { id: "m1", status: "active", predicate: "имя", value_text: "Роман", source_message_ids: [] },
      ],
    });

    render(<App />);

    expect(await screen.findByRole("heading", { name: "Iris", level: 1 })).toBeInTheDocument();
    expect(await screen.findByText("Идеи интерфейса")).toBeInTheDocument();
    expect(screen.getByTestId("overview-stat-conversations-value")).toHaveTextContent("1");
    expect(screen.getByRole("region", { name: "Статистика общения" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Начать диалог/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Начать" }));
    expect(await screen.findByPlaceholderText("Ввод сообщения...")).toBeInTheDocument();
  });

  it("открывает состояние и модели, скрывая журнал без режима разработчика",async()=>{
 render(<App/>);fireEvent.click(await screen.findByRole('button',{name:'Настройки'}));await screen.findByRole('navigation',{name:'Разделы настроек'});
 fireEvent.click(settingButton('Состояние Iris'));expect(screen.getByRole('heading',{name:'Состояние Iris'})).toBeVisible();
 fireEvent.click(settingButton('Локальные модели'));expect(await screen.findByRole('heading',{name:'Модели'})).toBeVisible();
 expect(screen.queryByRole('button',{name:'Журнал событий'})).not.toBeInTheDocument();
});

  it("меняет только язык интерфейса и сохраняет выбор", async () => {
    api.updateRuntimeSettings.mockResolvedValue({ ...settings, interface_locale: "en" });
    api.getSettings.mockResolvedValueOnce(settings).mockResolvedValue({ ...settings, interface_locale: "en" });
    api.getTimelineOverview.mockResolvedValue({
      count: 1, preview: null,
      latest: { day: "2026-08-08", message_count: 28, started_at: "2026-08-08T22:00:00Z", last_activity_at: "2026-08-08T22:28:00Z" },
    });
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Настройки" }));
    const settingsNavigation = await screen.findByRole("navigation", { name: "Разделы настроек" });
    fireEvent.click(settingButton("Диагностика"));
    fireEvent.click(settingButton("Интерфейс и окно"));
    await screen.findByRole("heading", { name: "Интерфейс и окно" });

    const interfaceLanguage = screen.getByLabelText("Язык приложения");
    expect(interfaceLanguage).toBeVisible();
    chooseSelectOption(interfaceLanguage, "Английский");

    await waitFor(() => expect(api.updateRuntimeSettings).toHaveBeenCalledWith({ interface_locale: "en" }));
    await waitFor(() => expect(document.documentElement.lang).toBe("en"));
    await screen.findByRole("button", { name: "Settings" });
    expect(interfaceLanguage).toHaveTextContent("English");
    fireEvent.click(interfaceLanguage);
    expect(await screen.findByRole("option", { name: "Russian" })).toBeInTheDocument();
    expect(screen.getByRole("option", { name: "English" })).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(interfaceLanguage, { key: "Escape" });

    const applicationNavigation = screen.getByRole("navigation", { name: "Application sections" });
    fireEvent.click(within(applicationNavigation).getByRole("button", { name: "Overview" }));
    expect(await screen.findByRole("heading", { name: "Conversation with Iris" })).toBeInTheDocument();
    expect(screen.getByText(/28 messages/)).toBeInTheDocument();

    fireEvent.click(within(applicationNavigation).getByRole("button", { name: "Chat" }));
    expect(await screen.findByRole("button", { name: "Start" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    expect(await screen.findByRole("button", { name: "New chat" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    const englishSettingsNavigation = await screen.findByRole("navigation", { name: "Settings sections" });
    fireEvent.click(within(englishSettingsNavigation).getByRole("button", { name: /^Conversation$/ }));
    fireEvent.click(within(englishSettingsNavigation).getByRole("button", { name: "Avatar" }));
    expect(await screen.findByRole("radio", { name: "Inside Iris" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Open testing window" })).not.toBeInTheDocument();

    fireEvent.click(settingButton("Data management"));
    expect(await screen.findByRole("button",{name:"Archive memories"})).toBeInTheDocument();
    expect(screen.getByRole("button",{name:"Delete history and memories"})).toBeInTheDocument();
    expect(screen.queryByRole("button",{name:"Rebuild memory index"})).not.toBeInTheDocument();
  }, 20_000);

  it("показывает настройки TeraTTSv2 f1 без выбора модели", async () => {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Настройки" }));
    await screen.findByRole("navigation", { name: "Разделы настроек" });
    fireEvent.click(settingButton("Голос Iris"));

    expect(screen.getByRole("heading", { name: "TeraTTSv2 f1" })).toBeVisible();
    expect(screen.getByRole("slider", { name: /Скорость воспроизведения/ })).toBeVisible();
    expect(screen.queryByRole("combobox", { name: /^Голос/ })).not.toBeInTheDocument();
  });

  it("разделяет ввод, звучание и параметры разговора",async()=>{
 render(<App/>);fireEvent.click(await screen.findByRole('button',{name:'Настройки'}));await screen.findByRole('navigation',{name:'Разделы настроек'});
 expect(screen.getByLabelText('Участники')).toBeVisible();expect(screen.getByLabelText('Чувствительность к перебиванию')).not.toBeVisible();
 fireEvent.click(screen.getByRole('button',{name:'Настроить подробнее'}));expect(screen.getByLabelText('Чувствительность к перебиванию')).toBeVisible();
 fireEvent.click(settingButton('Голос Iris'));expect(await screen.findByRole('heading',{name:'TeraTTSv2 f1'})).toBeVisible();expect(screen.getByLabelText('Язык голосового ввода')).not.toBeVisible();
 expect(screen.getByRole('heading',{name:'Произношение слов'})).toBeVisible();fireEvent.click(settingButton('Распознавание речи'));
 expect(await screen.findByLabelText('Язык голосового ввода')).toBeVisible();expect(screen.queryByRole('heading',{name:'Произношение слов'})).not.toBeInTheDocument();
});

  it("показывает логические группы и выделяет текущий раздел",async()=>{
 render(<App/>);fireEvent.click(await screen.findByRole('button',{name:'Настройки'}));await screen.findByLabelText('Участники');const nav=screen.getByRole('navigation',{name:'Разделы настроек'});
 const group=within(nav).getByRole('button',{name:'Общение'});expect(group).toHaveAttribute('aria-expanded','true');
 const internet=within(nav).getByRole('button',{name:'Интернет и окружение'});
 fireEvent.click(internet);expect(internet).toHaveAttribute('aria-expanded','true');expect(group).toHaveAttribute('aria-expanded','false');
 expect(screen.getByLabelText('Участники')).toBeVisible();
 fireEvent.click(internet);expect(internet).toHaveAttribute('aria-expanded','false');
 fireEvent.click(group);expect(group).toHaveAttribute('aria-expanded','true');
 expect(settingButton('Разговор')).toHaveAttribute('aria-current','page');fireEvent.click(settingButton('Аватар'));
 expect(screen.getByRole('heading',{name:'Аватар'})).toBeVisible();fireEvent.click(settingButton('Сохранение и приватность'));
 expect(screen.getByRole('heading',{name:'Сохранение и приватность'})).toBeVisible();expect(settingButton('Сохранение и приватность')).toHaveAttribute('aria-current','page');
 expect(within(nav).getByRole('button',{name:'Память и данные'})).toHaveAttribute('aria-expanded','true');
 expect(group).toHaveAttribute('aria-expanded','false');expect(internet).toHaveAttribute('aria-expanded','false');
});

  it("открывает раздел Токены и расходы без ошибок", async () => {
    render(<App />);
    expect(await screen.findByRole("button", { name: "Диалог" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Настройки" }));
    const navigation = await screen.findByRole("navigation", { name: "Разделы настроек" });
    const systemGroup = settingButton("Диагностика");
    if (systemGroup.getAttribute("aria-expanded") !== "true") {
      fireEvent.click(systemGroup);
    }
    const tokenUsageBtn = settingButton("Расходы и запросы");
    fireEvent.click(tokenUsageBtn);

    expect(await screen.findByRole("heading", { name: "Расходы и запросы" }, { timeout: 10_000 })).toBeVisible();
  }, 12_000);

  it("автосохраняет отдельное поле и откатывает его при ошибке", async () => {
    api.updateRuntimeSettings.mockImplementation(async patch => ({ ...settings, ...patch }));
    render(<App />);
    expect(await screen.findByRole("button", { name: "Диалог" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Настройки" }));
    await screen.findByRole("navigation", { name: "Разделы настроек" });
    fireEvent.click(settingButton("Сохранение и приватность"));
    const mode = screen.getByLabelText("Режим сохранения");
    chooseSelectOption(mode, "Не сохранять новые факты");

    await waitFor(() => expect(api.updateRuntimeSettings).toHaveBeenCalledWith({ memory_mode: "off" }));
    expect(screen.queryByRole("button", { name: "Сохранить изменения" })).not.toBeInTheDocument();

    api.updateRuntimeSettings.mockRejectedValueOnce(new Error("Не удалось сохранить"));
    chooseSelectOption(mode, /Автоматический — все обычные факты/);
    await waitFor(() => expect(screen.getByRole("button", { name: "Повторить" })).toBeInTheDocument());
    expect(mode).toHaveTextContent("Не сохранять новые факты");

    fireEvent.click(screen.getByRole("button", { name: "Повторить" }));
    await waitFor(() => expect(api.updateRuntimeSettings).toHaveBeenCalledWith({ memory_mode: "automatic" }));
    await waitFor(() => expect(mode).toHaveTextContent("Автоматический — все обычные факты"));
  }, 10_000);

  it("откладывает сохранение скорости до окончания debounce", async () => {
    render(<App />);
    expect(await screen.findByRole("button", { name: "Диалог" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Настройки" }));
    const settingsNavigation = await screen.findByRole("navigation", { name: "Разделы настроек" });
    const voiceGroup = settingButton("Общение");
    fireEvent.click(voiceGroup);
    fireEvent.click(voiceGroup);
    fireEvent.click(settingButton("Голос Iris"));
    fireEvent.change(screen.getByRole("slider", { name: /Скорость воспроизведения/ }), { target: { value: "1.2" } });

    expect(api.updateRuntimeSettings).not.toHaveBeenCalled();
    await waitFor(() => expect(api.updateRuntimeSettings).toHaveBeenCalledWith({ voice_playback_rate: 1.2 }));
  });

  it("не теряет выбранных участников при фоновом обновлении настроек", async () => {
    const savedSettings = { ...settings, live_conversation_participant_mode: "group" as const };
    api.updateRuntimeSettings.mockResolvedValue(savedSettings);
    const { container } = render(<App />);
    expect(await screen.findByRole("button", { name: "Диалог" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Настройки" }));
    fireEvent.click(await settingButton("Разговор"));
    const participantMode = await screen.findByLabelText("Участники");
    chooseSelectOption(participantMode, "Несколько собеседников");

    await waitFor(() => expect(api.updateRuntimeSettings).toHaveBeenCalledWith(
      expect.objectContaining({ live_conversation_participant_mode: "group" }),
    ));
    await waitFor(() => expect(participantMode).toHaveTextContent("Несколько собеседников"));
    expect(container.querySelector(".settings-panel")).toBeInTheDocument();
  });

  it("оставляет бытовые параметры доступными и скрывает технические инструменты",async()=>{
 render(<App/>);fireEvent.click(await screen.findByRole('button',{name:'Настройки'}));await screen.findByRole('navigation',{name:'Разделы настроек'});
 fireEvent.click(settingButton('Микрофон и звук'));expect(screen.getByLabelText(/Профиль микрофона/)).toBeEnabled();expect(screen.getByLabelText('Защита от собственного голоса')).toBeEnabled();
 fireEvent.click(settingButton('Разговор'));fireEvent.click(screen.getByRole('button',{name:'Настроить подробнее'}));expect(screen.getByLabelText('Терпимость к паузам')).toBeEnabled();
 fireEvent.click(settingButton('Для разработчиков'));expect(screen.getByRole('switch',{name:/Режим разработчика/})).not.toBeChecked();
 expect(screen.queryByRole('button',{name:'Журнал событий'})).not.toBeInTheDocument();expect(screen.getByLabelText('Сегментов в буфере')).not.toBeVisible();
});

  it("включает режим разработчика через Интерфейс и разблокирует расширенные настройки", async () => {
    render(<App />);
    expect(await screen.findByRole("button", { name: "Диалог" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Настройки" }));
    const settingsNavigation = await screen.findByRole("navigation", { name: "Разделы настроек" });
    fireEvent.click(settingButton("Диагностика"));
    fireEvent.click(settingButton("Для разработчиков"));

    const devSwitch = await screen.findByRole("switch", { name: /Режим разработчика/ });
    expect(devSwitch).not.toBeChecked();

    const enabledSettings = { ...settings, developer_mode_enabled: true };
    api.updateRuntimeSettings.mockResolvedValueOnce(enabledSettings);

    fireEvent.click(devSwitch);
    await waitFor(() => expect(api.updateRuntimeSettings).toHaveBeenCalledWith({ developer_mode_enabled: true }));
  });

  it("раскрывает точный параметр разговора из локального поиска",async()=>{
 render(<App/>);fireEvent.click(await screen.findByRole('button',{name:'Настройки'}));await screen.findByLabelText('Участники');const nav=screen.getByRole('navigation',{name:'Разделы настроек'});
 fireEvent.click(within(nav).getByRole('button',{name:'Интернет и окружение'}));
 fireEvent.change(screen.getByRole('searchbox',{name:'Поиск по настройкам'}),{target:{value:'перебивания'}});
 fireEvent.click(screen.getByRole('button',{name:'Паузы и перебивания'}));
 await waitFor(()=>expect(screen.getByRole('heading',{name:'Паузы и перебивания'})).toHaveFocus());expect(screen.getByLabelText('Чувствительность к перебиванию')).toBeVisible();
 expect(within(nav).getByRole('button',{name:'Общение'})).toHaveAttribute('aria-expanded','true');
 expect(within(nav).getByRole('button',{name:'Интернет и окружение'})).toHaveAttribute('aria-expanded','false');
});

  it("сохраняет выбранные устройства ввода и вывода", async () => {
    const mediaDevicesDescriptor = Object.getOwnPropertyDescriptor(navigator, "mediaDevices");
    const sinkDescriptor = Object.getOwnPropertyDescriptor(HTMLAudioElement.prototype, "setSinkId");
    class TestAudioContext {
      setSinkId() { return Promise.resolve(); }
    }
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      value: {
        enumerateDevices: vi.fn(async () => [
          { kind: "audioinput", deviceId: "usb-microphone", label: "USB-микрофон" },
          { kind: "audiooutput", deviceId: "headphones", label: "Наушники" },
        ]),
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      },
    });
    Object.defineProperty(HTMLAudioElement.prototype, "setSinkId", {
      configurable: true,
      value: vi.fn(async () => undefined),
    });
    vi.stubGlobal("AudioContext", TestAudioContext);

    try {
      render(<App />);
      expect(await screen.findByRole("button", { name: "Диалог" })).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "Настройки" }));
      const settingsNavigation = await screen.findByRole("navigation", { name: "Разделы настроек" });
      const voiceGroup = settingButton("Общение");
      fireEvent.click(voiceGroup);
      fireEvent.click(voiceGroup);
      fireEvent.click(settingButton("Микрофон и звук"));

      const input = await screen.findByLabelText(/Микрофон для разговора/);
      const output = screen.getByLabelText(/Где воспроизводить голос Iris/);
      await waitFor(() => expect(input).not.toBeDisabled());
      await waitFor(() => expect(output).not.toBeDisabled());
      chooseSelectOption(input, "USB-микрофон");
      await waitFor(() => expect(output).toBeEnabled());
      chooseSelectOption(output, "Наушники");

      await waitFor(() => expect(api.updateRuntimeSettings).toHaveBeenCalledWith({ voice_input_device_id: "usb-microphone" }));
      await waitFor(() => expect(api.updateRuntimeSettings).toHaveBeenCalledWith({ voice_output_device_id: "headphones" }));
    } finally {
      if (mediaDevicesDescriptor) Object.defineProperty(navigator, "mediaDevices", mediaDevicesDescriptor);
      else delete (navigator as { mediaDevices?: MediaDevices }).mediaDevices;
      if (sinkDescriptor) Object.defineProperty(HTMLAudioElement.prototype, "setSinkId", sinkDescriptor);
      else delete (HTMLAudioElement.prototype as unknown as { setSinkId?: unknown }).setSinkId;
      vi.unstubAllGlobals();
    }
  });

  it("не показывает ручное создание и очередь проверки", async () => {
    render(<MemoryPage />);
    await screen.findByText("Записей пока нет");

    expect(screen.queryByRole("button", { name: "Добавить запись" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "На проверке" })).not.toBeInTheDocument();
    expect(api.createMemory).not.toHaveBeenCalled();
  });

  it("переключает раздел памяти в таком же меню", async () => {
    render(<MemoryPage />);
    await screen.findByRole("button", { name: "Текущие" });

    fireEvent.click(screen.getByRole("button", { name: "Архив" }));

    await waitFor(() => expect(api.getMemories).toHaveBeenLastCalledWith("archive", undefined));
  });

  it("скрывает заменённые записи из текущей памяти и объясняет архив", async () => {
    api.getMemories.mockResolvedValue({
      items: [
        {
          id: "active", status: "active", predicate: "name", slot_key: "user.name",
          value_text: "Федя", source_message_ids: ["source"], source_count: 1,
          access_count: 2, user_locked: false,
        },
        {
          id: "old", status: "superseded", predicate: "name", slot_key: "user.name",
          value_text: "Федор", source_message_ids: ["source", "another-source"], source_count: 2,
          access_count: 3, user_locked: false,
          replacement: { id: "active", predicate: "name", value_text: "Федя", status: "active" },
        },
      ],
    });
    const onOpenSource = vi.fn();
    render(<MemoryPage onOpenSource={onOpenSource} />);

    expect(await screen.findByText("Федя")).toBeInTheDocument();
    expect(screen.queryByText("Федор")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Архив" }));

    expect(await screen.findByText("Федор")).toBeInTheDocument();
    expect(screen.getByText("Заменено на:")).toBeInTheDocument();
    expect(screen.getByText("Федя")).toBeInTheDocument();
    expect(screen.getByText("Имя пользователя")).toBeInTheDocument();
    expect(screen.queryByText("Использовалось до замены")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Открыть источник" }));
    expect(onOpenSource).toHaveBeenLastCalledWith("source");
    fireEvent.click(screen.getByRole("button", { name: "Подробности записи" }));
    const details = screen.getByRole("region", { name: "Подробности записи" });
    expect(within(details).getByText("Использовалось до замены")).toBeVisible();
    expect(within(details).getByText("3")).toBeVisible();
    fireEvent.click(within(details).getByRole("button", { name: "Сообщение 2" }));
    expect(onOpenSource).toHaveBeenLastCalledWith("another-source");
  });

  it("начинает новый диалог из чата и сохраняет память", async () => {
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    fireEvent.click(await screen.findByRole("button", { name: "Начать" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Новый диалог" })).not.toBeDisabled());
    fireEvent.click(screen.getByRole("button", { name: "Новый диалог" }));
    expect(await screen.findByRole("heading", { name: "Начать новый диалог?" })).toBeInTheDocument();
    expect(screen.getByText(/Текущий диалог будет завершён и сохранён в истории/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Начать новый диалог" }));

    await waitFor(() => expect(api.resetConversationSession).toHaveBeenCalledWith("new_dialog"));
    expect(api.resetConversationSession).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Настройки" }));
    fireEvent.click(settingButton("Разговор"));
    expect(screen.queryByRole("button", { name: "Сбросить сессию" })).not.toBeInTheDocument();
  });

  it("сохраняет настроение персонажа в фоне при начале нового диалога", async () => {
    api.getCharacterState.mockResolvedValue({
      mood: { primary_emotion: "hurt", expression_strength: "noticeable", secondary_emotions: [] },
      relationship: {},
      causes: [{ label: "insult", status: "active" }],
      incognito: false,
      updated_at: "2026-01-01T00:00:00Z",
    });

    const { container } = render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    await waitFor(() => {
      const backdrop = container.querySelector(".iris-portal-backdrop");
      expect(backdrop).toHaveAttribute("data-emotion", "hurt");
    });

    fireEvent.click(screen.getByRole("button", { name: "Начать" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Новый диалог" })).not.toBeDisabled());
    fireEvent.click(screen.getByRole("button", { name: "Новый диалог" }));
    expect(await screen.findByRole("heading", { name: "Начать новый диалог?" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Начать новый диалог" }));

    await waitFor(() => expect(api.resetConversationSession).toHaveBeenCalledWith("new_dialog"));
    const backdrop = container.querySelector(".iris-portal-backdrop");
    expect(backdrop).toHaveAttribute("data-emotion", "hurt");
  });

  it("завершает даже пустой диалог одним атомарным сбросом с правильной причиной", async () => {
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    fireEvent.click(await screen.findByRole("button", { name: "Начать" }));
    fireEvent.click(await screen.findByRole("button", { name: "Завершить" }));

    await waitFor(() => expect(api.resetConversationSession).toHaveBeenCalledWith("manual_reset"));
    expect(api.resetConversationSession).toHaveBeenCalledTimes(1);
    expect(await screen.findByRole("button", { name: "Начать" })).toBeInTheDocument();
  });

  it("даёт исправить, закрепить, архивировать и окончательно забыть запись", async () => {
    api.getMemories.mockResolvedValue({
      items: [{
        id: "memory-1", scope: "user", kind: "fact", subject: "user", predicate: "напиток",
        value_text: "Чай", importance: 0.8, confidence: 0.9, sensitivity: "normal",
        status: "active", user_locked: false, source_message_ids: [], created_at: "", updated_at: "",
        access_count: 1,
      }],
    });
    render(<MemoryPage />);

    fireEvent.click(await screen.findByRole("button", { name: "Дополнительные действия" }));
    expect(screen.getByRole("button", { name: "История записи" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Изменить" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Закрепить" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Архивировать" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Забыть навсегда" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Изменить" }));
    fireEvent.change(screen.getByLabelText("Значение"), { target: { value: "Кофе" } });
    fireEvent.click(screen.getByRole("button", { name: "Сохранить" }));

    await waitFor(() => expect(api.updateMemory).toHaveBeenCalledWith(
      "memory-1", { value_text: "Кофе", user_locked: true },
    ));
  });

  it("удаляет только выбранный диалог по ID после подтверждения", async () => {
    api.getTimelineJournal.mockResolvedValue({
      items: [
        { id: "ep-delete", day: "2026-07-27", message_count: 4, started_at: "2026-07-27T10:00:00Z", last_activity_at: "2026-07-27T11:00:00Z", title: "Удаляемый диалог" },
        { id: "ep-keep", day: "2026-07-27", message_count: 2, started_at: "2026-07-27T09:00:00Z", last_activity_at: "2026-07-27T09:30:00Z", title: "Сохраняемый диалог" },
      ],
    });
    api.deleteTimelineEpisode.mockResolvedValue({ deleted_messages: 4 });
    render(<JournalPage />);

    fireEvent.click((await screen.findAllByRole("button", { name: /Диалог от/ }))[0]);
    fireEvent.click(await screen.findByRole("button", { name: "Удалить этот диалог" }));
    expect(screen.getByRole("heading", { name: "Удалить этот диалог?" })).toBeInTheDocument();
    expect(api.deleteTimelineEpisode).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Отмена" }));
    expect(api.deleteTimelineEpisode).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Удалить этот диалог" }));
    api.getTimelineJournal.mockResolvedValue({ items: [
      { id: "ep-keep", day: "2026-07-27", message_count: 2, started_at: "2026-07-27T09:00:00Z", last_activity_at: "2026-07-27T09:30:00Z", title: "Сохраняемый диалог" },
    ] });
    fireEvent.click(screen.getByRole("button", { name: "Удалить диалог" }));

    await waitFor(() => expect(api.deleteTimelineEpisode).toHaveBeenCalledWith("ep-delete"));
    expect(api.deleteTimelineRange).not.toHaveBeenCalled();
    expect(api.clearTimelineHistory).not.toHaveBeenCalled();
    expect(await screen.findByText("Сохраняемый диалог")).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByText("Удаляемый диалог")).not.toBeInTheDocument());
  });

  it("не удаляет историю при отсутствии ID диалога", async () => {
    api.getTimelineJournal.mockResolvedValue({ items: [
      { day: "2026-07-27", message_count: 4, started_at: "2026-07-27T10:00:00Z", last_activity_at: "2026-07-27T11:00:00Z" },
    ] });
    render(<JournalPage />);
    fireEvent.click(await screen.findByRole("button", { name: /Диалог от/ }));
    expect(screen.getByRole("button", { name: "Удалить этот диалог" })).toBeDisabled();
    expect(api.deleteTimelineRange).not.toHaveBeenCalled();
  });

  it("сохраняет открытый диалог при ошибке удаления", async () => {
    api.getTimelineJournal.mockResolvedValue({ items: [
      { id: "ep-failed", day: "2026-07-27", message_count: 4, started_at: "2026-07-27T10:00:00Z", last_activity_at: "2026-07-27T11:00:00Z" },
    ] });
    api.deleteTimelineEpisode.mockRejectedValueOnce(new Error("Сервер недоступен"));
    render(<JournalPage />);
    fireEvent.click(await screen.findByRole("button", { name: /Диалог от/ }));
    fireEvent.click(screen.getByRole("button", { name: "Удалить этот диалог" }));
    fireEvent.click(screen.getByRole("button", { name: "Удалить диалог" }));
    await waitFor(() => expect(api.deleteTimelineEpisode).toHaveBeenCalledWith("ep-failed"));
    await waitFor(() => expect(screen.getByRole("button", { name: "Удалить диалог" })).not.toBeDisabled());
    expect(screen.getByRole("heading", { name: "Удалить этот диалог?" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Удалить этот диалог" })).toBeInTheDocument();
    expect(api.deleteTimelineRange).not.toHaveBeenCalled();
  });

  it("подтверждает очистку всей истории отдельно в обслуживании данных", async () => {
    api.clearTimelineHistory.mockResolvedValue({ deleted: 6 });
    render(<SettingsPage
      settings={{ ...settings, developer_mode_enabled: true } as PublicSettings} avatarStatus={null} avatarOverlay={null} events={[]}
      onRefreshEvents={vi.fn()} onRefreshAvatar={vi.fn()} onAvatarOverlayChanged={vi.fn()}
      onInterfaceLocaleChange={vi.fn()} onSettingsChanged={vi.fn()}
    />);
    const navigation = screen.getByRole("navigation", { name: "Разделы настроек" });
    fireEvent.click(settingButton("Диагностика"));
    fireEvent.click(settingButton("Управление данными"));
    fireEvent.click(await screen.findByRole("button", { name: "Удалить всю историю" }));
    expect(screen.getByRole("heading", { name: "Удалить всю историю диалогов?" })).toBeInTheDocument();
    expect(api.clearTimelineHistory).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Отмена" }));
    expect(api.clearTimelineHistory).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Удалить всю историю" }));
    fireEvent.click(screen.getByRole("button", { name: "Подтвердить" }));
    await waitFor(() => expect(api.clearTimelineHistory).toHaveBeenCalledOnce());
    expect(api.clearMemories).not.toHaveBeenCalled();
    expect(api.resetAllCompanionData).not.toHaveBeenCalled();
    await waitFor(() => expect(notificationStore.getSnapshot().some(item => item.message === "Вся история диалогов удалена.")).toBe(true));
  });

  it("отображает двухпанельный интерфейс истории и загружает сообщения выбранного диалога", async () => {
    api.getTimelineJournal.mockResolvedValue({
      items: [
        { id: "ep-1", day: "2026-08-10", message_count: 2, started_at: "2026-08-10T12:00:00Z", last_activity_at: "2026-08-10T12:10:00Z", title: "Обсуждение планов", ended_at: "2026-08-10T12:15:00Z" },
        { id: "ep-2", day: "2026-08-11", message_count: 3, started_at: "2026-08-11T15:00:00Z", last_activity_at: "2026-08-11T15:30:00Z", title: "Текущий диалог", ended_at: null },
      ],
    });
    api.getTimelineMessages.mockResolvedValue({
      items: [
        { id: "m-1", role: "user", content: "Привет, как дела?", original_content: "Привет, как дела?", status: "done", input_mode: "text", created_at: "2026-08-10T12:00:00Z" },
        {
          id: "m-2",
          role: "assistant",
          content: "Привет! Всё отлично, готова помочь.",
          original_content: "Привет! Всё отлично, готова помочь.",
          status: "done",
          input_mode: "text",
          created_at: "2026-08-10T12:01:00Z",
          metadata: {
            tokens: {
              prompt_tokens: 150,
              completion_tokens: 30,
              total_tokens: 180,
              latency_ms: 350,
              model: "deepseek-flash",
            },
            companion: {
              emotion: "happy",
              intensity: 0.9,
              gesture: "nod",
              intent: "casual_chat",
              cognitive_appraisal: "Пользователь настроен дружелюбно",
              diary_note: "Приятно снова общаться",
            },
            memory_updates: [
              {
                subject: "Пользователь",
                predicate: "настроение",
                value_text: "позитивное",
                confidence: 0.95,
              },
            ],
          },
        },
      ],
      next_offset: null,
    });

    const { container } = render(<JournalPage />);

    // Layout elements
    expect(container.querySelector(".journal-layout")).toBeInTheDocument();
    expect(container.querySelector(".journal-sidebar")).toBeInTheDocument();
    expect(container.querySelector(".journal-content")).toBeInTheDocument();

    // Episodes in sidebar
    expect(await screen.findByText("Обсуждение планов")).toBeInTheDocument();
    expect(screen.getByText("Текущий диалог")).toBeInTheDocument();
    expect(screen.getByText("2 сообщения")).toBeInTheDocument();

    // Active episode has "Текущий" badge
    const activeBadge = screen.getByTitle("Текущий диалог");
    expect(activeBadge).toBeInTheDocument();
    expect(activeBadge.querySelector(".journal-pulse-dot")).toBeInTheDocument();

    // Placeholder before selection
    expect(screen.getByText("Выберите диалог для просмотра")).toBeInTheDocument();

    // Select episode
    fireEvent.click(screen.getByText("Обсуждение планов"));

    // Fetches messages with episode.id
    await waitFor(() => expect(api.getTimelineMessages).toHaveBeenCalledWith(200, undefined, "ep-1"));

    // Messages displayed with roles and content
    expect(await screen.findByText("Привет, как дела?")).toBeInTheDocument();
    expect(screen.getByText("Привет! Всё отлично, готова помочь.")).toBeInTheDocument();
    expect(screen.getByText("Вы")).toBeInTheDocument();
    expect(screen.getByText("Iris")).toBeInTheDocument();

    expect(screen.queryByRole("group", { name: "Режим детализации" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Простой$/ })).not.toBeInTheDocument();

    // In simple mode (default), micro-pills are visible
    expect(screen.getByText(/Радость/i)).toBeInTheDocument();
    expect(screen.getByText("Память: 1")).toBeInTheDocument();
    expect(screen.queryByTestId("journal-turn-details")).not.toBeInTheDocument();

    // Toggle to detailed mode
    fireEvent.click(screen.getByRole("button", { name: /^Подробнее$/ }));

    // Detailed metrics and cues are now displayed
    expect(screen.getByTestId("journal-turn-details")).toBeInTheDocument();
    expect(screen.getByText("Запрос к модели")).toBeInTheDocument();
    expect(screen.getByText("Эмоции и жесты Iris")).toBeInTheDocument();
    expect(screen.getByText("Что Iris запомнила")).toBeInTheDocument();
    expect(screen.getByText("Пользователь настроен дружелюбно")).toBeInTheDocument();
    expect(screen.getByText("Приятно снова общаться")).toBeInTheDocument();

    // Open raw JSON dialog
    const inspectBtn = screen.getByTitle("Открыть JSON сообщения");
    fireEvent.click(inspectBtn);
    expect(screen.getByText("Сырой JSON токенов, эмоций и памяти:")).toBeInTheDocument();

    // Switch back to simple mode
    fireEvent.click(screen.getByRole("button", { name: /^Свернуть$/ }));
    expect(screen.queryByTestId("journal-turn-details")).not.toBeInTheDocument();

    // Back button returns to list
    const backButton = screen.getByRole("button", { name: "Назад к списку" });
    expect(backButton).toBeInTheDocument();
    fireEvent.click(backButton);

    expect(await screen.findByText("Выберите диалог для просмотра")).toBeInTheDocument();
  });

  it("выполняет поиск по истории и сбрасывает результаты", async () => {
    api.getTimelineJournal.mockResolvedValue({ items: [] });
    api.searchTimeline.mockResolvedValue({
      items: [
        { id: "s-1", role: "assistant", content: "Найденный ответ про погоду", original_content: "Найденный ответ про погоду", status: "done", input_mode: "text", created_at: "2026-08-10T10:00:00Z" },
      ],
    });

    render(<JournalPage />);

    const searchInput = screen.getByPlaceholderText("Поиск по истории");
    fireEvent.change(searchInput, { target: { value: "погода" } });
    fireEvent.click(screen.getByRole("button", { name: "Найти в истории" }));

    await waitFor(() => expect(api.searchTimeline).toHaveBeenCalledWith("погода"));
    expect(await screen.findByText("Найденный ответ про погоду")).toBeInTheDocument();

    const resetButton = screen.getByRole("button", { name: "Сбросить" });
    fireEvent.click(resetButton);

    expect(screen.queryByText("Найденный ответ про погоду")).not.toBeInTheDocument();
    expect(screen.getByText("История пока пуста")).toBeInTheDocument();
  });

  it("предотвращает race conditions при быстром переключении между диалогами", async () => {
    let resolveFirst!: (value: { items: any[]; next_offset: null }) => void;
    const firstPromise = new Promise<{ items: any[]; next_offset: null }>((resolve) => {
      resolveFirst = resolve;
    });

    api.getTimelineJournal.mockResolvedValue({
      items: [
        { id: "ep-slow", day: "2026-08-10", message_count: 1, started_at: "2026-08-10T12:00:00Z", last_activity_at: "2026-08-10T12:10:00Z", title: "Медленный диалог", ended_at: "2026-08-10T12:15:00Z" },
        { id: "ep-fast", day: "2026-08-11", message_count: 1, started_at: "2026-08-11T15:00:00Z", last_activity_at: "2026-08-11T15:30:00Z", title: "Быстрый диалог", ended_at: null },
      ],
    });

    api.getTimelineMessages.mockImplementation((limit, sessionId, episodeId) => {
      if (episodeId === "ep-slow" || sessionId === "ep-slow") {
        return firstPromise;
      }
      return Promise.resolve({
        items: [
          { id: "m-fast", role: "assistant", content: "Ответ из быстрого диалога", original_content: "Ответ из быстрого диалога", status: "done", input_mode: "text", created_at: "2026-08-11T15:00:00Z" },
        ],
        next_offset: null,
      });
    });

    render(<JournalPage />);

    // Click slow first
    fireEvent.click(await screen.findByText("Медленный диалог"));
    // Immediately click fast
    fireEvent.click(screen.getByText("Быстрый диалог"));

    // Fast resolves first
    expect(await screen.findByText("Ответ из быстрого диалога")).toBeInTheDocument();

    // Now slow resolves late
    resolveFirst({
      items: [
        { id: "m-slow", role: "assistant", content: "Устаревший ответ из медленного диалога", original_content: "Устаревший ответ из медленного диалога", status: "done", input_mode: "text", created_at: "2026-08-10T12:00:00Z" },
      ],
      next_offset: null,
    });

    // Ensure the fast dialog content remains and slow was NOT rendered
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.queryByText("Устаревший ответ из медленного диалога")).not.toBeInTheDocument();
    expect(screen.getByText("Ответ из быстрого диалога")).toBeInTheDocument();
  });

  it("отображает состояние ошибки и пустое состояние сообщений", async () => {
    api.getTimelineJournal.mockResolvedValue({
      items: [
        { id: "ep-error", day: "2026-08-10", message_count: 0, started_at: "2026-08-10T12:00:00Z", last_activity_at: "2026-08-10T12:10:00Z", title: "Ошибочный диалог", ended_at: "2026-08-10T12:15:00Z" },
        { id: "ep-empty", day: "2026-08-11", message_count: 0, started_at: "2026-08-11T15:00:00Z", last_activity_at: "2026-08-11T15:30:00Z", title: "Пустой диалог", ended_at: "2026-08-11T15:30:00Z" },
      ],
    });

    api.getTimelineMessages.mockImplementation((limit, sessionId, episodeId) => {
      if (episodeId === "ep-error" || sessionId === "ep-error") {
        return Promise.reject(new Error("Сетевая ошибка при загрузке"));
      }
      return Promise.resolve({ items: [], next_offset: null });
    });

    render(<JournalPage />);

    // Click error episode
    fireEvent.click(await screen.findByText("Ошибочный диалог"));
    expect(await screen.findByText("Сетевая ошибка при загрузке")).toBeInTheDocument();

    // Native button keyboard activation is covered in the browser smoke.
    const emptyCard = screen.getByText("Пустой диалог").closest("button")!;
    expect(emptyCard).toHaveAttribute("type", "button");
    fireEvent.click(emptyCard);

    expect(await screen.findByText("В этом диалоге нет сообщений")).toBeInTheDocument();
    expect(screen.queryByText("Сетевая ошибка при загрузке")).not.toBeInTheDocument();
  });

  it("корректно отображает различные роли сообщений, включая системные события", async () => {
    api.getTimelineJournal.mockResolvedValue({
      items: [
        { id: "ep-roles", day: "2026-08-12", message_count: 3, started_at: "2026-08-12T10:00:00Z", last_activity_at: "2026-08-12T10:05:00Z", title: "Диалог с событиями", ended_at: null },
      ],
    });
    api.getTimelineMessages.mockResolvedValue({
      items: [
        { id: "m-user", role: "user", content: "Пользовательский ввод", original_content: "Пользовательский ввод", status: "done", input_mode: "text", created_at: "2026-08-12T10:00:00Z" },
        { id: "m-assistant", role: "assistant", content: "Ответ ассистента", original_content: "Ответ ассистента", status: "done", input_mode: "text", created_at: "2026-08-12T10:01:00Z" },
        { id: "m-sys", role: "system_event", content: "Сессия восстановлена", original_content: "Сессия восстановлена", status: "done", input_mode: "system", created_at: "2026-08-12T10:02:00Z" },
      ],
      next_offset: null,
    });

    render(<JournalPage />);

    fireEvent.click(await screen.findByText("Диалог с событиями"));

    expect(await screen.findByText("Пользовательский ввод")).toBeInTheDocument();
    expect(screen.getByText("Ответ ассистента")).toBeInTheDocument();
    expect(screen.getByText("Сессия восстановлена")).toBeInTheDocument();
    expect(screen.getByText("Вы")).toBeInTheDocument();
    expect(screen.getByText("Iris")).toBeInTheDocument();
    expect(screen.getByText("Событие")).toBeInTheDocument();
  });
});


describe("переходы и размещение настроек", () => {
  function renderSettings(extra: Record<string, unknown> = {}) {
    return render(<SettingsPage settings={{ ...settings, coding_api_key_configured: true,
      web_search_enabled: true, search_api_keys_configured: {}, ...extra } as PublicSettings}
      initialSection="internet" avatarStatus={null} avatarOverlay={null} events={[]}
      onRefreshEvents={vi.fn()} onRefreshAvatar={vi.fn()} onAvatarOverlayChanged={vi.fn()}
      onInterfaceLocaleChange={vi.fn()} onSettingsChanged={vi.fn()} />);
  }
  it("начинает новый раздел сверху и сохраняет прокрутку меню", () => {
    const { container } = renderSettings();
    const navigation = screen.getByRole("navigation", { name: "Разделы настроек" });
    const content = container.querySelector<HTMLElement>(".settings-content")!;
    navigation.scrollTop = 180;
    content.scrollTop = 640;

    fireEvent.click(settingButton("Сохранение и приватность"));

    expect(content.scrollTop).toBe(0);
    expect(navigation.scrollTop).toBe(180);
    expect(screen.getByRole("heading", { name: "Сохранение и приватность" })).toBeVisible();
  });
  it("повторяет переход к DeepSeek с фокусом из настроек веб-поиска", async () => {
    renderSettings();
    for (let repeat = 0; repeat < 2; repeat += 1) {
      fireEvent.click(await screen.findByRole("button", { name: "Настроить API-ключ" }));
      const heading = await screen.findByRole("heading", { name: "DeepSeek API" });
      await waitFor(() => expect(heading).toHaveFocus());
      expect(screen.getByLabelText("API-ключ DeepSeek")).toBeVisible();
      fireEvent.click(settingButton("Поиск в интернете"));
      await waitFor(() => expect(screen.getByRole("heading", { name: "Веб-поиск" })).toBeVisible());
      expect(screen.queryByLabelText("API-ключ DeepSeek")).not.toBeVisible();
    }
  });
  it("повторно открывает целевой ключ из внешнего запроса", async () => {
    const props = { settings: settings as PublicSettings, avatarStatus: null, avatarOverlay: null, events: [],
      onRefreshEvents: vi.fn(), onRefreshAvatar: vi.fn(), onAvatarOverlayChanged: vi.fn(),
      onInterfaceLocaleChange: vi.fn(), onSettingsChanged: vi.fn() };
    const { rerender } = render(<SettingsPage {...props} navigationRequest={{ section: "api-keys", target: "coding", id: 1 }} />);
    await waitFor(() => expect(screen.getByRole("heading", { name: "Coding Agent API" })).toHaveFocus());
    fireEvent.click(settingButton("Разговор"));
    rerender(<SettingsPage {...props} navigationRequest={{ section: "api-keys", target: "coding", id: 2 }} />);
    await waitFor(() => expect(screen.getByRole("heading", { name: "Coding Agent API" })).toHaveFocus());
  });
  it("размещает доступную эхозащиту рядом с устройствами",()=>{
 renderSettings();fireEvent.click(settingButton('Микрофон и звук'));expect(screen.getByLabelText('Защита от собственного голоса')).toBeVisible();expect(screen.getByLabelText('Защита от собственного голоса')).toBeEnabled();
 fireEvent.click(settingButton('Разговор'));expect(screen.getByLabelText('Защита от собственного голоса')).not.toBeVisible();expect(screen.getByRole('heading',{name:'Эмоции и настроение',hidden:true})).not.toBeVisible();
});
});


it("сохраняет оба поля буфера при быстром изменении и выходе из подраздела", async () => {
  let confirmed = { ...settings, developer_mode_enabled: true };
  api.updateRuntimeSettings.mockImplementation(async patch => { confirmed = { ...confirmed, ...patch }; return confirmed; });
  render(<SettingsPage settings={confirmed as PublicSettings} initialSection="voice-advanced"
    avatarStatus={null} avatarOverlay={null} events={[]} onRefreshEvents={vi.fn()} onRefreshAvatar={vi.fn()}
    onAvatarOverlayChanged={vi.fn()} onInterfaceLocaleChange={vi.fn()} onSettingsChanged={vi.fn()} />);
  fireEvent.change(screen.getByLabelText("Сегментов в буфере"), { target: { value: "3" } });
  fireEvent.change(screen.getByLabelText("Задержка буфера, мс"), { target: { value: "800" } });
  expect(api.updateRuntimeSettings).not.toHaveBeenCalled();
  fireEvent.click(settingButton("Микрофон и звук"));
  await waitFor(() => expect(confirmed.voice_live_playback_prebuffer_segments).toBe(3));
  await waitFor(() => expect(confirmed.voice_live_playback_prebuffer_ms).toBe(800));
  fireEvent.click(settingButton("Для разработчиков"));
  expect(screen.getByLabelText("Сегментов в буфере")).toHaveValue(3);
  expect(screen.getByLabelText("Задержка буфера, мс")).toHaveValue(800);
});


describe("новые сценарии настроек", () => {
  const baseProps = () => ({ settings: settings as PublicSettings, avatarStatus: null, avatarOverlay: null, events: [],
    onRefreshEvents: vi.fn(), onRefreshAvatar: vi.fn(), onAvatarOverlayChanged: vi.fn(),
    onInterfaceLocaleChange: vi.fn(), onSettingsChanged: vi.fn() });

  it("сохраняет подачу и выразительность через постоянные настройки", async () => {
    api.updateRuntimeSettings.mockImplementation(async patch => ({ ...settings, ...patch }));
    render(<SettingsPage {...baseProps()} initialSection="voice" />);
    chooseSelectOption(screen.getByLabelText(/Подача голоса/), "Задумчиво");
    const expression = screen.getByLabelText(/Выразительность/);
    await waitFor(() => expect(expression).toBeEnabled());
    chooseSelectOption(expression, "Минимальная — почти нейтрально");
    await waitFor(() => expect(api.updateRuntimeSettings).toHaveBeenCalledWith({ voice_tts_expression_level: "minimal" }));
    expect(api.updateRuntimeSettings).toHaveBeenCalledWith({ voice_tts_style: "thoughtful" });
    expect(api.updateVoiceStyle).not.toHaveBeenCalled();
    expect(api.updateVoiceExpression).not.toHaveBeenCalled();
  });

  it("сохраняет черновик словаря при переходах и не сохраняет незавершённую строку", async () => {
    render(<SettingsPage {...baseProps()} initialSection="voice" />);
    const word = screen.getByLabelText("Слово");
    await waitFor(() => expect(word).toBeEnabled());
    fireEvent.change(word, { target: { value: "Iris" } });
    expect(screen.getByRole("button", { name: "Сохранить словарь" })).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Как произносить"), { target: { value: "Ирис" } });
    fireEvent.click(settingButton("Разговор"));
    fireEvent.click(settingButton("Голос Iris"));
    expect(screen.getByLabelText("Слово")).toHaveValue("Iris");
    expect(screen.getByRole("button", { name: "Сохранить словарь" })).toBeEnabled();
    expect(api.updatePronunciations).not.toHaveBeenCalled();
  });

  it("возвращает прокрутку посещённого раздела", () => {
    const { container } = render(<SettingsPage {...baseProps()} />);
    const content = container.querySelector<HTMLElement>(".settings-content")!;
    content.scrollTop = 310;
    fireEvent.click(settingButton("Голос Iris"));
    expect(content.scrollTop).toBe(0);
    fireEvent.click(settingButton("Разговор"));
    expect(content.scrollTop).toBe(310);
  });

  it("не теряет введённый ключ при отмене перехода", async () => {
    const original = Object.getOwnPropertyDescriptor(window, "__TAURI_INTERNALS__");
    Object.defineProperty(window, "__TAURI_INTERNALS__", { configurable: true, value: {} });
    try {
      render(<SettingsPage {...baseProps()} initialSection="api-keys" />);
      const input = screen.getByLabelText("API-ключ DeepSeek");
      fireEvent.change(input, { target: { value: "test-unsaved-key" } });
      fireEvent.click(settingButton("Разговор"));
      expect(await screen.findByRole("alertdialog", { name: "Отбросить введённый ключ?" })).toBeVisible();
      fireEvent.click(screen.getByRole("button", { name: "Остаться" }));
      expect(input).toHaveValue("test-unsaved-key");
      fireEvent.click(settingButton("Разговор"));
      fireEvent.click(screen.getByRole("button", { name: "Отбросить и перейти" }));
      await waitFor(() => expect(screen.getByRole("heading", { name: "Разговор" })).toBeVisible());
      fireEvent.click(settingButton("API-ключи"));
      expect(input).toHaveValue("");
      expect(api.saveDesktopApiKey).not.toHaveBeenCalled();
    } finally {
      if (original) Object.defineProperty(window, "__TAURI_INTERNALS__", original);
      else Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
    }
  });

  it("группирует результаты поиска и открывает нужный параметр из боковой навигации", async () => {
    render(<SettingsPage {...baseProps()} initialSection="voice" />);
    const navigation = within(screen.getByRole("navigation", { name: "Разделы настроек" }));
    const search = screen.getByRole("searchbox", { name: "Поиск по настройкам" });
    fireEvent.change(search, { target: { value: "ра" } });

    const conversationGroup = navigation.getByRole("button", { name: "Общение" });
    const applicationGroup = navigation.getByRole("button", { name: "Приложение" });
    const currentPage = navigation.getByRole("button", { name: "Голос Iris" });
    expect(currentPage).toHaveAttribute("aria-current", "page");
    expect(currentPage).toHaveClass("settings-nav-button", "is-active");
    expect(conversationGroup).toHaveAttribute("aria-expanded", "true");
    expect(applicationGroup).toHaveAttribute("aria-expanded", "true");
    expect(navigation.queryByRole("button", { name: "Интернет и окружение" })).not.toBeInTheDocument();

    fireEvent.click(conversationGroup);
    expect(conversationGroup).toHaveAttribute("aria-expanded", "false");
    expect(applicationGroup).toHaveAttribute("aria-expanded", "true");
    expect(navigation.queryByRole("button", { name: "Голос Iris" })).not.toBeInTheDocument();

    fireEvent.click(navigation.getByRole("button", { name: "Размер окна" }));
    expect(search).toHaveValue("");
    expect(navigation.getByRole("button", { name: "Интерфейс и окно" })).toHaveAttribute("aria-current", "page");
    await waitFor(() => expect(document.getElementById("settings-system-window")).toHaveFocus());
  });

  it("выбирает раздел через компактное окно", async () => {
    render(<SettingsPage {...baseProps()} />);
    fireEvent.click(screen.getByRole("button", { name: /Выбрать раздел настроек:/ }));
    const picker = await screen.findByRole("dialog", { name: "Разделы настроек" });
    fireEvent.change(within(picker).getByRole("searchbox"), { target: { value: "инкогнито" } });
    expect(within(picker).getByRole("heading", { name: "Память и данные" })).toBeVisible();
    fireEvent.click(within(picker).getByRole("button", { name: "Режим инкогнито" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Разделы настроек" })).not.toBeInTheDocument());
    expect(screen.getByRole("switch", { name: /Режим инкогнито/ })).toBeVisible();
    expect(document.getElementById("memory-incognito")).toHaveFocus();
  });
});


it("открывает параметры из советов обзора и фокусирует нужное поле", async () => {
  render(<App />);
  const next = await screen.findByRole("button", { name: "Следующая карточка" });
  for (let step = 0; step < 5; step += 1) fireEvent.click(next);
  fireEvent.click(screen.getByRole("button", { name: "Открыть словарь" }));
  await waitFor(() => expect(document.getElementById("voice-pronunciations")).toHaveFocus());
  expect(screen.getByLabelText("Слово")).toBeVisible();
  fireEvent.click(within(screen.getByRole("navigation", { name: "Разделы приложения" })).getByRole("button", { name: "Обзор" }));
  fireEvent.click(screen.getByRole("button", { name: "Следующая карточка" }));
  fireEvent.click(screen.getByRole("button", { name: "Перейти к инкогнито" }));
  await waitFor(() => expect(document.getElementById("memory-incognito")).toHaveFocus());
  expect(screen.getByRole("switch", { name: /Режим инкогнито/ })).toBeVisible();
});

it("сохраняет черновик словаря после ухода в другой раздел приложения", async () => {
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Настройки" }));
  await screen.findByRole("navigation", { name: "Разделы настроек" });
  fireEvent.click(settingButton("Голос Iris"));
  const word = screen.getByLabelText("Слово");
  await waitFor(() => expect(word).toBeEnabled());
  fireEvent.change(word, { target: { value: "Iris" } });
  fireEvent.change(screen.getByLabelText("Как произносить"), { target: { value: "Ирис" } });
  fireEvent.click(within(screen.getByRole("navigation", { name: "Разделы приложения" })).getByRole("button", { name: "Обзор" }));
  const beforeUnload = new Event("beforeunload", { cancelable: true });
  window.dispatchEvent(beforeUnload);
  expect(beforeUnload.defaultPrevented).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Настройки" }));
  await screen.findByRole("navigation", { name: "Разделы настроек" });
  expect(screen.getByLabelText("Слово")).toHaveValue("Iris");
  expect(screen.getByLabelText("Как произносить")).toHaveValue("Ирис");
  expect(api.updatePronunciations).not.toHaveBeenCalled();
}, 10_000);

it("прокручивает субтитры ответа в App, пока голосовая модель недоступна", async () => {
  let client!: VoiceSocketClient;
  const connect = vi.spyOn(VoiceSocketClient.prototype, "connect").mockImplementation(async function (this: VoiceSocketClient) {
    client = this;
  });
  const utteranceId = "silent-turn";
  api.sendLiveTextMessage.mockResolvedValueOnce({
    session_id: "test-session", utterance_id: utteranceId, voice_request_id: utteranceId, status: "streaming",
  });
  try {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    fireEvent.click(await screen.findByRole("button", { name: "Начать" }));
    const composer = await screen.findByPlaceholderText("Ввод сообщения...");
    fireEvent.change(composer, { target: { value: "Проверка субтитров" } });
    fireEvent.submit(composer.closest("form")!);
    await waitFor(() => expect(api.sendLiveTextMessage).toHaveBeenCalledTimes(1));

    const { onEvent: emit } = client as unknown as { onEvent: (ev: Record<string, unknown>) => void };
    const turn = { session_id: "test-session", utterance_id: utteranceId, generation: 0 };
    const text = "Первая строка.\nВторая строка.";
    act(() => {
      emit({ ...turn, type: "voice.utterance.started", audio_enabled: false });
      emit({ ...turn, type: "voice.text.delta", delta: text });
      emit({ ...turn, type: "voice.text.completed", text });
    });

    expect(screen.getByText("Первая строка.").closest("article")).toHaveClass("is-active-cue");
    await waitFor(() => {
      expect(screen.getByText("Вторая строка.").closest("article")).toHaveClass("is-active-cue");
    }, { timeout: 5000 });
  } finally {
    connect.mockRestore();
  }
}, 10_000);

it("синхронизирует прогрессивные аудиочанки в App без проскакивания всех фраз на первом чанке", async () => {
  let player!: TTSStreamPlayer;
  let client!: VoiceSocketClient;
  const unlock = vi.spyOn(TTSStreamPlayer.prototype, "unlock").mockImplementation(async function (this: TTSStreamPlayer) {
    player = this;
  });
  const connect = vi.spyOn(VoiceSocketClient.prototype, "connect").mockImplementation(async function (this: VoiceSocketClient) {
    client = this;
  });
  const send = vi.spyOn(VoiceSocketClient.prototype, "send").mockReturnValue(true);
  const utteranceId = "native-utt-1";
  const replyText = "Первая длинная фраза для проверки. Вторая длинная фраза не должна проскочить сразу. Третья длинная фраза завершения.";
  api.sendLiveTextMessage.mockResolvedValueOnce({
    session_id: "test-session",
    utterance_id: utteranceId,
    voice_request_id: utteranceId,
    status: "streaming",
  });
  try {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    fireEvent.click(await screen.findByRole("button", { name: "Начать" }));
    const composer = await screen.findByPlaceholderText("Ввод сообщения...");
    fireEvent.change(composer, { target: { value: "тест аудиопотока" } });
    fireEvent.submit(composer.closest("form")!);
    await waitFor(() => expect(api.sendLiveTextMessage).toHaveBeenCalledTimes(1));
    await act(async () => {
      await Promise.resolve();
    });

    const emit = (client as unknown as { onEvent: (ev: Record<string, unknown>) => void }).onEvent;
    act(() => {
      emit({
        type: "voice.utterance.started",
        session_id: "test-session",
        utterance_id: utteranceId,
        generation: 0,
        audio_enabled: true,
      });
    });
    const onSegStart = (player as unknown as {
      onSegmentStarted: (text: string, durationSeconds: number, segmentId: number) => void;
    }).onSegmentStarted;
    act(() => {
      emit({
        type: "voice.text.delta",
        session_id: "test-session",
        utterance_id: utteranceId,
        generation: 0,
        delta: replyText,
      });
      emit({
        type: "voice.text.completed",
        session_id: "test-session",
        utterance_id: utteranceId,
        generation: 0,
        text: replyText,
      });
      emit({
        type: "tts.segment.started",
        session_id: "test-session",
        utterance_id: utteranceId,
        generation: 0,
        segment_id: 0,
        text: replyText,
        part_id: 0,
        part_chunk_index: 0,
        part_final: false,
        spoken_text_length: replyText.length,
        provider: "teratts",
      });
      onSegStart(replyText, 0.48, 0);
      emit({
        type: "tts.segment.finished",
        session_id: "test-session",
        utterance_id: utteranceId,
        generation: 0,
        segment_id: 0,
        part_id: 0,
        part_final: false,
        duration_seconds: 0.48,
      });
    });

    const subtitles = screen.getByRole("region", { name: "Субтитры Iris" });
    await waitFor(() => expect(subtitles).toHaveTextContent("Первая длинная фраза для проверки."));
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 550));
    });
    expect(subtitles).toHaveTextContent("Первая длинная фраза для проверки.");
    expect(screen.getByText("Первая длинная фраза для проверки.").closest("article")).toHaveClass("is-active-cue");
    expect(screen.queryByText("Третья длинная фраза завершения.")).not.toBeInTheDocument();
  } finally {
    unlock.mockRestore();
    connect.mockRestore();
    send.mockRestore();
  }
}, 10_000);

it("separates the memory saved notice text from the action button with a space", async () => {
  let client!: VoiceSocketClient;
  const unlock = vi.spyOn(TTSStreamPlayer.prototype, "unlock").mockResolvedValue();
  const connect = vi.spyOn(VoiceSocketClient.prototype, "connect").mockImplementation(async function (this: VoiceSocketClient) {
    client = this;
  });
  api.sendLiveTextMessage.mockResolvedValueOnce({
    session_id: "test-session",
    utterance_id: "utt-memory-1",
    voice_request_id: "utt-memory-1",
    status: "streaming",
  });
  try {
    const { container } = render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Диалог" }));
    fireEvent.click(await screen.findByRole("button", { name: "Начать" }));
    const composer = await screen.findByPlaceholderText("Ввод сообщения...");
    fireEvent.change(composer, { target: { value: "запомни" } });
    fireEvent.submit(composer.closest("form")!);
    await waitFor(() => expect(api.sendLiveTextMessage).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(client).toBeDefined());

    const emit = (client as unknown as { onEvent: (ev: Record<string, unknown>) => void }).onEvent;
    act(() => {
      emit({
        type: "voice.text.completed",
        session_id: "test-session",
        utterance_id: "utt-memory-1",
        generation: 0,
        text: "Запомнила.",
        memory_updates: [
          {
            action: "saved",
            subject: "user",
            predicate: "friend",
            value_text: "Да",
            confidence: 0.95,
          },
        ],
      });
    });

    await waitFor(() => {
      const notice = container.querySelector('.chat-content > .notice[role="status"]');
      expect(notice).not.toBeNull();
      expect(notice!.textContent).toBe("Сохранено в памяти: friend. Открыть память");
      expect(within(notice as HTMLElement).getByRole("button", { name: "Открыть память" })).toBeInTheDocument();
    });
  } finally {
    unlock.mockRestore();
    connect.mockRestore();
  }
}, 10_000);
