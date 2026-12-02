import { useCallback, useEffect, useRef } from "react";
import { controlVoicePreparation } from "./api";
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

function preparationNotice(
  status: VoicePreparation,
  run: (action: "start" | "stop") => void,
  errors: string[],
): Omit<AppNotification, "id" | "createdAt"> {
  const action = (label: string, command: "start" | "stop"): NotificationAction =>
    ({ label, onClick: () => run(command), keepOpen: true });
  const progress = status.total > 0 ? status.completed / status.total : 0;
  const base = {
    type: "info",
    title: "Загрузка голосовых моделей",
    duration: "persistent",
    pinned: true,
    actions: undefined,
    actionPlacement: undefined,
    details: undefined,
    progress: undefined,
  } as const;
  switch (status.phase) {
    case "loading":
      return { ...base, message: STEP_LABELS[status.current ?? "runtime"], progress,
        actionPlacement: "inline", actions: [action("Остановить", "stop")] };
    case "stopping":
      return { ...base, message: "Завершаю загрузку текущей модели", progress, actionPlacement: "inline" };
    case "paused":
      return { ...base, message: "Загрузка приостановлена.", actions: [action("Продолжить загрузку", "start")] };
    case "ready":
      return { ...base, type: "success", message: "Голосовые модели готовы.", duration: DEFAULT_DURATIONS.success };
    case "failed":
      return { ...base, type: "warning", message: "Не все голосовые модели удалось загрузить.", details: errors.join("\n"), actions: [action("Повторить загрузку", "start")] };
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
  const previousPhase = useRef<VoicePreparation["phase"]>(undefined);
  const shown = useRef(false);
  const commandPending = useRef(false);
  const run = useCallback((action: "start" | "stop") => {
    if (commandPending.current) return;
    commandPending.current = true;
    void controlVoicePreparation(action).then(refresh).catch(error => {
      notify.error("Не удалось изменить загрузку голосовых моделей", String(error));
    }).finally(() => { commandPending.current = false; });
  }, [refresh]);

  const automaticAction = visible && preparation?.phase === "waiting"
    ? preparation.mode === "background" ? "interface"
      : preparation.mode === "dialog" && inDialog ? "dialog" : null
    : null;
  useEffect(() => {
    if (!automaticAction) return;
    let active = true;
    let timer: number;
    const send = async () => {
      // Let the first interactive frame paint before the core starts work.
      try {
        await controlVoicePreparation(automaticAction);
        const next = await refresh();
        if (next && next.voice_preparation?.phase !== "waiting") return;
      } catch {
        // A reconnect can race the first interactive frame.
      }
      if (active) timer = window.setTimeout(send, 1500);
    };
    const frame = window.requestAnimationFrame(() => { timer = window.setTimeout(send, 0); });
    return () => { active = false; window.cancelAnimationFrame(frame); window.clearTimeout(timer); };
  }, [automaticAction, refresh, startupAttempt]);

  useEffect(() => {
    shown.current = false;
    previousPhase.current = undefined;
    return () => notify.dismiss(NOTICE_ID);
  }, [startupAttempt]);

  const showNotice = useCallback(() => {
    if (!preparation || preparation.phase === "disabled") return;
    shown.current = true;
    notify.show({ ...preparationNotice(preparation, run, readiness?.errors ?? []), id: NOTICE_ID });
  }, [preparation, readiness, run]);

  useEffect(() => {
    if (!visible || !preparation || preparation.phase === "disabled") return;
    if (previousPhase.current === "ready" && preparation.phase !== "ready") shown.current = false;
    previousPhase.current = preparation.phase;
    if (!shown.current) {
      if (!automaticAction) showNotice();
    } else {
      notify.update(NOTICE_ID, preparationNotice(preparation, run, readiness?.errors ?? []));
    }
  }, [visible, preparation, readiness, showNotice, automaticAction, run]);

  return { run, showNotice, canShowNotice: Boolean(preparation && preparation.phase !== "disabled") };
}
