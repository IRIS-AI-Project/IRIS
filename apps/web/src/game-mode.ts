import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { isDesktopApp } from "./desktop";
import type { GameModePreferences, GameModeStatus, ModelUnloadProfile } from "./types";

export const DEFAULT_GAME_MODE_PREFERENCES: GameModePreferences = {
  enabled: false,
  profile: "voice",
  always: [],
  exceptions: [],
};

const INITIAL_STATUS: GameModeStatus = {
  phase: "disabled",
  profile: null,
  manual_profile: null,
  application: null,
  error: null,
};

export function getGameModeStatus(): Promise<GameModeStatus> {
  return invoke<GameModeStatus>("get_game_mode_status");
}

export function setManualModelUnload(profile: ModelUnloadProfile | null): Promise<void> {
  return invoke<void>("set_manual_model_unload", { profile });
}

export function listGameModeApps(): Promise<string[]> {
  return invoke<string[]>("list_game_mode_apps");
}

export function chooseGameModeApp(): Promise<string | null> {
  return invoke<string | null>("choose_game_mode_app");
}

export function useGameModeStatus(): GameModeStatus {
  const [status, setStatus] = useState<GameModeStatus>(() => isDesktopApp()
    ? { ...INITIAL_STATUS, phase: "waiting" }
    : INITIAL_STATUS);

  useEffect(() => {
    if (!isDesktopApp()) {
      setStatus(INITIAL_STATUS);
      return undefined;
    }

    let disposed = false;
    let receivedEvent = false;
    let unlisten: UnlistenFn | undefined;
    void (async () => {
      try {
        const stopListening = await listen<GameModeStatus>("game-mode-status", ({ payload }) => {
          if (!disposed) {
            receivedEvent = true;
            setStatus(payload);
          }
        });
        if (disposed) stopListening();
        else unlisten = stopListening;
      } catch {
        // The snapshot still provides a useful status when event listening is unavailable.
      }
      if (disposed) return;
      try {
        const snapshot = await getGameModeStatus();
        if (!disposed && !receivedEvent && snapshot) setStatus(snapshot);
      } catch (error) {
        if (!disposed && !receivedEvent) setStatus({ ...INITIAL_STATUS, phase: "error", error: String(error) });
      }
    })();

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  return status;
}
