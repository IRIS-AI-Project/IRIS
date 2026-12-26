// @vitest-environment jsdom
import "@testing-library/jest-dom/vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useState } from "react";
import type { GameModePreferences, ReadinessResponse } from "../types";

const desktop = vi.hoisted(() => ({ enabled: true, invoke: vi.fn(), listen: vi.fn() }));
vi.mock("../desktop", () => ({ isDesktopApp: () => desktop.enabled }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: desktop.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: desktop.listen }));
vi.mock("../components/CustomSelect", () => ({
  CustomSelect: ({ children, value, onChange, disabled, ...props }: any) => <select value={value} onChange={onChange} disabled={disabled} {...props}>{children}</select>,
}));
vi.mock("../components/MaterialButton", () => ({
  MaterialButton: ({ materialKey: _materialKey, appearance: _appearance, children, ...props }: any) => <button {...props}>{children}</button>,
  ButtonMaterialLayers: () => null,
}));

import { GameModeSettings } from "./GameModeSettings";

function Harness({ initial, readiness = null, onVoicePreparationAction = async () => {} }: {
  initial: GameModePreferences;
  readiness?: ReadinessResponse | null;
  onVoicePreparationAction?: (action: "unload" | "restore") => Promise<void>;
}) {
  const [settings, setSettings] = useState(initial);
  return <GameModeSettings settings={settings} locale="ru" onChange={setSettings}
    readiness={readiness} onVoicePreparationAction={onVoicePreparationAction}
    onRefreshReadiness={async () => readiness} />;
}

afterEach(() => cleanup());
beforeEach(() => {
  desktop.enabled = true;
  desktop.invoke.mockReset();
  desktop.listen.mockReset();
  desktop.listen.mockResolvedValue(() => undefined);
  desktop.invoke.mockImplementation((command: string) => {
    if (command === "get_game_mode_status") return Promise.resolve({ phase: "active", profile: "voice", application: "game.exe", error: null });
    if (command === "list_game_mode_apps") return Promise.resolve(["game.exe", "editor.exe"]);
    if (command === "choose_game_mode_app") return Promise.resolve("C:\\Games\\Chosen.exe");
    if (command === "set_manual_model_unload") return Promise.resolve(undefined);
    return Promise.reject(new Error(`Unknown command ${command}`));
  });
});

describe("game mode settings", () => {
  it("shows native status and persists the selected resource profile", async () => {
    render(<Harness initial={{ enabled: false, profile: "voice", always: [], exceptions: [] }} />);

    expect(await screen.findByText("Активен · Голосовые модели выгружены")).toBeInTheDocument();
    fireEvent.change(screen.getByRole("combobox", { name: /Во время игры/ }), { target: { value: "all" } });

    expect(await screen.findByRole("combobox", { name: /Во время игры/ })).toHaveValue("all");
  });

  it("shows a manual tray profile alongside the automatic profile and blocks manual voice changes during the game", async () => {
    desktop.invoke.mockImplementation((command: string) => {
      if (command === "get_game_mode_status") return Promise.resolve({
        phase: "active",
        profile: "voice",
        application: "game.exe",
        manual_profile: "tts",
        error: null,
      });
      if (command === "set_manual_model_unload") return Promise.resolve(undefined);
      return Promise.reject(new Error(`Unknown command ${command}`));
    });

    render(<Harness initial={{ enabled: true, profile: "voice", always: [], exceptions: [] }} />);

    expect(await screen.findByText("Активен · Голосовые модели выгружены")).toBeInTheDocument();
    expect(screen.getByText(/Приложение ·/)).toHaveTextContent("game.exe");
    expect(screen.getByText("Ручная выгрузка · Только TTS")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Выгрузить голосовые модели" })).toBeDisabled();
  });

  it("restores a manual tray profile when there is no active game", async () => {
    desktop.invoke.mockImplementation((command: string) => {
      if (command === "get_game_mode_status") return Promise.resolve({
        phase: "active", profile: "tts", application: null, manual_profile: "tts", error: null,
      });
      if (command === "set_manual_model_unload") return Promise.resolve(undefined);
      return Promise.reject(new Error(`Unknown command ${command}`));
    });
    render(<Harness initial={{ enabled: false, profile: "voice", always: [], exceptions: [] }} />);

    fireEvent.click(await screen.findByRole("button", { name: "Восстановить модели" }));
    await waitFor(() => expect(desktop.invoke).toHaveBeenCalledWith("set_manual_model_unload", { profile: null }));
  });

  it.each([
    ["waiting", "Загрузить модели"],
    ["paused", "Загрузить модели"],
    ["unloaded", "Восстановить модели"],
    ["failed", "Повторить восстановление"],
  ] as const)("allows a manual load after leaving the game in %s", async (phase, label) => {
    desktop.invoke.mockResolvedValue({ phase: "waiting", profile: null, application: null, manual_profile: null, error: null });
    const restore = vi.fn(async () => {});
    render(<Harness initial={{ enabled: true, profile: "voice", always: [], exceptions: [] }}
      readiness={{
        phase: "text_ready", text_chat: "ready", stt: "deferred", tts: "deferred", vad: "deferred",
        live_ready: false, errors: [],
        voice_preparation: { phase, mode: "ask", current: null, completed: 0, total: 4 },
      }} onVoicePreparationAction={restore} />);
    const button = await screen.findByRole("button", { name: label });
    expect(button).toBeEnabled();
    fireEvent.click(button);
    await waitFor(() => expect(restore).toHaveBeenCalledWith("restore"));
  });

  it("can clear an orphaned game suspension without an active application", async () => {
    desktop.invoke.mockResolvedValue({ phase: "waiting", profile: null, application: null, manual_profile: null, error: null });
    render(<Harness initial={{ enabled: true, profile: "voice", always: [], exceptions: [] }}
      readiness={{
        phase: "text_ready", text_chat: "ready", stt: "deferred", tts: "deferred", vad: "deferred",
        live_ready: false, errors: [], game_mode_voice_paused: true,
        voice_preparation: { phase: "suspended", mode: "background", current: null, completed: 0, total: 4, suspended: true },
      }} />);
    fireEvent.click(await screen.findByRole("button", { name: "Восстановить модели" }));
    await waitFor(() => expect(desktop.invoke).toHaveBeenCalledWith("set_manual_model_unload", { profile: null }));
  });

  it("moves applications between inclusion and exclusion lists without duplicates", async () => {
    render(<Harness initial={{ enabled: true, profile: "voice", always: ["game.exe"], exceptions: [] }} />);
    expect(desktop.invoke).not.toHaveBeenCalledWith("list_game_mode_apps");
    fireEvent.click(screen.getByRole("button", { name: "Правила для приложений" }));
    await screen.findByRole("option", { name: "game.exe" });

    fireEvent.click(screen.getByRole("button", { name: "Исключить" }));
    await waitFor(() => expect(screen.getByRole("region", { name: "Исключения" })).toHaveTextContent("game.exe"));
    expect(screen.getByRole("region", { name: "Включать всегда" })).toHaveTextContent("Дополнительных приложений пока нет.");

    fireEvent.click(within(screen.getByRole("region", { name: "Исключения" })).getByRole("button", { name: "Всегда включать" }));
    await waitFor(() => expect(screen.getByRole("region", { name: "Включать всегда" })).toHaveTextContent("game.exe"));
    expect(screen.getByRole("region", { name: "Исключения" })).toHaveTextContent("Исключений пока нет.");
  });

  it("adds a chosen executable directly to exceptions without a temporary inclusion rule", async () => {
    render(<Harness initial={{ enabled: true, profile: "voice", always: [], exceptions: [] }} />);
    fireEvent.click(screen.getByRole("button", { name: "Правила для приложений" }));
    fireEvent.click(screen.getByRole("button", { name: "Выбрать .exe…" }));

    await waitFor(() => expect(screen.getByRole("combobox", { name: "Приложение" })).toHaveValue("chosen.exe"));
    expect(screen.getByRole("region", { name: "Включать всегда" })).not.toHaveTextContent("chosen.exe");
    fireEvent.click(screen.getByRole("button", { name: "Добавить исключение" }));
    expect(screen.getByRole("region", { name: "Исключения" })).toHaveTextContent("chosen.exe");
    expect(desktop.invoke).toHaveBeenCalledWith("choose_game_mode_app");
  });
});
