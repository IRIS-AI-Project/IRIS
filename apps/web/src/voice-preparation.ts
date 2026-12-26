import { useCallback, useEffect, useRef } from "react";
import { controlVoicePreparation, restoreVoiceModels, unloadVoiceModels } from "./api";
import { DEFAULT_DURATIONS, notify, type AppNotification, type NotificationAction } from "./notifications";
import type { ReadinessResponse, VoicePreparation } from "./types";

const NOTICE_ID = "voice.preparation";
const STEP_LABELS: Record<NonNullable<VoicePreparation["current"]>, string> = {
  runtime: "Подготавливаю голосовые сервисы",
  vad: "Подготавливаю определение речи",
  smart_turn: "Подготавливаю определение конца реплики",
  stt: "Подготавливаю распознавание речи",
  tts: "Подготавливаю голос Iris",
};

type VoiceAction = "start" | "stop" | "unload" | "restore";

function ttsReadyOrNotRequired(readiness: ReadinessResponse | null): boolean {
  if (!readiness) return false;
  return readiness.tts === "ready"
    || readiness.tts === "disabled"
    || Boolean(readiness.tts_paused);
}

function modelsReady(readiness: ReadinessResponse | null): boolean {
  return Boolean(readiness?.live_ready
    && readiness.stt === "ready"
    && (readiness.vad === "ready" || readiness.vad === "fallback")
    && ttsReadyOrNotRequired(readiness));
}

function preparationNotice(
  status: VoicePreparation,
  run: (action: VoiceAction) => void,
  errors: string[],
  restoring: boolean,
  ttsPaused: boolean,
): Omit<AppNotification, "id" | "createdAt"> {
  const action = (label: string, command: VoiceAction): NotificationAction =>
    ({ label, onClick: () => run(command), keepOpen: true });
  const progress = status.total > 0 ? Math.min(status.completed / status.total, 0.99) : 0;
  const base = {
    type: "info",
    title: restoring ? "Восстанавливает модели" : "Загрузка голосовых моделей",
    duration: "persistent",
    pinned: true,
    actions: undefined,
    actionPlacement: undefined,
    details: undefined,
    progress: undefined,
  } as const;
  switch (status.phase) {
    case "loading":
      return { ...base, message: restoring ? "Восстанавливаю голосовые сервисы" : STEP_LABELS[status.current ?? "runtime"], progress,
        actionPlacement: "inline", actions: [action("Остановить", "stop")] };
    case "stopping":
      return { ...base, message: "Завершаю загрузку текущей модели", progress, actionPlacement: "inline" };
    case "unloading":
      return { ...base, title: "Выгрузка голосовых моделей", message: "Освобождаю ресурсы голосовых моделей", progress };
    case "unloaded":
      return { ...base, title: "Голосовые модели выгружены", message: "Файлы моделей сохранены на диске.",
        actions: [action("Восстановить модели", "restore")] };
    case "suspending":
      return { ...base, title: "Выгружает голосовые модели", message: "Игровой режим освобождает ресурсы голосовых моделей.", progress };
    case "suspended":
      return { ...base, title: "Голосовые модели приостановлены", message: "Игровой режим восстановит их после завершения игры.", progress: undefined };
    case "paused":
      return { ...base, message: "Загрузка приостановлена.", actions: [action("Продолжить загрузку", restoring ? "restore" : "start")] };
    case "ready":
      if (ttsPaused) {
        return { ...base, type: "success", title: "Распознавание речи готово",
          message: "Озвучивание приостановлено.", duration: DEFAULT_DURATIONS.success };
      }
      return { ...base, type: "success", title: "Голосовые модели готовы", message: "Голосовые модели готовы.",
        duration: DEFAULT_DURATIONS.success, progress: undefined,
        actions: [action("Выгрузить голосовые модели", "unload")] };
    case "failed":
      return { ...base, type: "warning", title: "Не удалось подготовить голосовые модели",
        message: status.error || "Не все голосовые модели удалось загрузить.",
        details: errors.join("\n"),
        actions: [action(restoring ? "Повторить восстановление" : "Повторить загрузку", restoring ? "restore" : "start")] };
    case "waiting":
    case "disabled":
      if (status.mode === "dialog") return { ...base, message: "Модели загрузятся при входе в «Диалог»." };
      return { ...base, message: "Начать загрузку голосовых моделей?", actions: [action("Начать загрузку", "start")] };
  }
}

export function useVoicePreparation(
  readiness: ReadinessResponse | null,
  visible: boolean,
  inDialog: boolean,
  startupAttempt: number,
  refresh: () => Promise<ReadinessResponse | null>,
) {
  const preparation = readiness?.voice_preparation;
  const ttsPaused = Boolean(readiness?.tts_paused && !readiness?.game_mode_voice_paused);
  const allModelsReady = modelsReady(readiness);
  const previousPhase = useRef<VoicePreparation["phase"]>(undefined);
  const shown = useRef(false);
  const commandPending = useRef(false);
  const restoring = useRef(false);

  if (preparation?.phase === "loading" && ["unloaded", "suspending", "suspended"].includes(previousPhase.current ?? "")) restoring.current = true;
  if (["unloaded", "unloading", "suspending", "suspended", "waiting", "paused", "failed", "ready"].includes(preparation?.phase ?? "")) restoring.current = false;
  if (allModelsReady) restoring.current = false;

  const hasExplicitFailure = Boolean(
    readiness && (readiness.stt === "failed" || readiness.vad === "failed" || (readiness.tts === "failed" && !readiness.tts_paused)),
  );
  const hasExplicitLoading = Boolean(
    readiness && (readiness.stt === "loading" || readiness.vad === "loading" || (readiness.tts === "loading" && !readiness.tts_paused)),
  );
  const effectivePreparation = preparation && preparation.phase === "ready"
    && !allModelsReady && !(ttsPaused && readiness?.live_ready)
    && (hasExplicitFailure || (hasExplicitLoading && previousPhase.current !== "ready"))
    ? {
      ...preparation,
      phase: hasExplicitFailure ? "failed" as const : "loading" as const,
      error: preparation.error ?? (readiness?.errors.length ? readiness.errors.join("\n") : null),
    }
    : preparation;

  const run = useCallback(async (action: VoiceAction): Promise<void> => {
    if (commandPending.current) return;
    commandPending.current = true;
    if (action === "restore") restoring.current = true;
    const command = action === "unload" ? unloadVoiceModels()
      : action === "restore" ? restoreVoiceModels()
        : controlVoicePreparation(action);
    try {
      await command;
      await refresh();
    } catch (error) {
      notify.error(action === "unload" ? "Не удалось выгрузить голосовые модели"
        : "Не удалось изменить загрузку голосовых моделей", String(error));
    } finally {
      commandPending.current = false;
    }
  }, [refresh]);

  // Startup normally begins in Core. A reconnect or a change of mode can
  // still leave it waiting. Background preparation starts after the UI opens.
  const automaticAction = visible && effectivePreparation
    && (effectivePreparation.phase === "waiting" || effectivePreparation.phase === "suspended")
    ? effectivePreparation.mode === "background" || effectivePreparation.mode === "startup" ? "interface"
      : effectivePreparation.mode === "dialog" && inDialog ? "dialog" : null
    : null;
  useEffect(() => {
    if (!automaticAction) return;
    let active = true;
    let timer: number;
    const send = async () => {
      try {
        await controlVoicePreparation(automaticAction);
        const next = await refresh();
        if (next && next.voice_preparation?.phase !== "waiting") return;
      } catch {
        // A reconnect can race the first interactive frame.
      }
      if (active) timer = window.setTimeout(send, 1500);
    };
    // A minimized WebView can suspend animation frames indefinitely.
    timer = window.setTimeout(send, 0);
    return () => { active = false; window.clearTimeout(timer); };
  }, [automaticAction, refresh, startupAttempt]);

  useEffect(() => {
    shown.current = false;
    previousPhase.current = undefined;
    restoring.current = false;
    return () => notify.dismiss(NOTICE_ID);
  }, [startupAttempt]);

  const showNotice = useCallback(() => {
    if (!effectivePreparation || effectivePreparation.phase === "disabled") return;
    shown.current = true;
    notify.show({ ...preparationNotice(effectivePreparation, run, [
      ...(readiness?.errors ?? []),
      ...(effectivePreparation.error ? [effectivePreparation.error] : []),
    ], restoring.current, ttsPaused), id: NOTICE_ID });
  }, [effectivePreparation, readiness, run, ttsPaused]);

  useEffect(() => {
    if (!visible || !effectivePreparation || effectivePreparation.phase === "disabled") return;
    if (previousPhase.current === "ready" && effectivePreparation.phase !== "ready") shown.current = false;
    previousPhase.current = effectivePreparation.phase;
    if (!shown.current) {
      if (!automaticAction || effectivePreparation.phase === "suspended") showNotice();
    } else {
      notify.update(NOTICE_ID, preparationNotice(effectivePreparation, run, [
        ...(readiness?.errors ?? []),
        ...(effectivePreparation.error ? [effectivePreparation.error] : []),
      ], restoring.current, ttsPaused));
    }
  }, [visible, effectivePreparation, readiness, showNotice, automaticAction, run, ttsPaused]);

  return { run, showNotice, canShowNotice: Boolean(effectivePreparation && effectivePreparation.phase !== "disabled") };
}
