import type { AvatarHostStatus, CoreStatus } from "./desktop";
import type { ReadinessResponse } from "./types";

export type StartupStage = 1 | 2 | 3;

export type StartupComponentState = "unknown" | "loading" | "ready" | "failed" | "deferred" | "fallback" | "inactive";
export type StartupComponent = {
  id: string;
  label: string;
  state: StartupComponentState;
  activity: string;
};
export type StartupProgressState = {
  components: StartupComponent[];
  /** Display progress across the three startup sections. */
  value: number | null;
  settled: number;
  complete: boolean;
  failed: boolean;
  detail: string;
};

const isSettled = (state: StartupComponentState) => ["ready", "failed", "deferred", "fallback", "inactive"].includes(state);

export function getStartupProgress(
  coreStatus: CoreStatus,
  readiness: ReadinessResponse | null,
  waitingForAvatar: boolean,
  avatar: AvatarHostStatus | null = null,
  readinessUnavailable = false,
): StartupProgressState {
  const failed = coreStatus === "failed" || coreStatus === "crashed";
  // A restarting core must not inherit readiness from the preceding process.
  const snapshot = coreStatus === "ready" ? readiness : null;
  const state = (value: ReadinessResponse["stt"] | ReadinessResponse["vad"] | undefined): StartupComponentState =>
    value === "disabled" ? "deferred" : value ?? "unknown";
  const voice: StartupComponent[] = [
    { id: "stt", label: "Распознавание речи", state: state(snapshot?.stt), activity: "Подготавливаю распознавание речи" },
    { id: "tts", label: "Голос Iris", state: state(snapshot?.tts), activity: "Подготавливаю голос Iris" },
    { id: "vad", label: "Определение речи", state: state(snapshot?.vad), activity: "Подготавливаю определение речи" },
  ];
  const voiceInBackground = snapshot?.fast_startup_enabled === true;
  const components: StartupComponent[] = [
    { id: "core", label: "Службы Iris", state: failed ? "failed" : coreStatus === "ready" ? "ready" : "loading", activity: "Подключаю сервисы Iris" },
    { id: "text", label: "Диалог", state: state(snapshot?.text_chat), activity: "Подготавливаю диалог" },
    ...voice.map(component => voiceInBackground && ["loading", "unknown"].includes(component.state)
      ? { ...component, state: "deferred" as const } : component),
  ];
  if (waitingForAvatar || (avatar?.placement === "in_app" && avatar.visible)) {
    components.push({ id: "avatar", label: "Аватар", state: avatar?.phase === "failed" || avatar?.phase === "not_configured" ? "failed"
      : avatar?.phase === "ready" ? "ready" : waitingForAvatar ? "loading" : "inactive",
      activity: avatar?.phase === "warming" ? "Подготавливаю первый кадр аватара" : "Запускаю аватар" });
  }
  const stage = getStartupStage(coreStatus, readiness, waitingForAvatar, readinessUnavailable);
  const complete = stage === 3;
  const settled = components.filter(component => isSettled(component.state)).length;
  const active = components.filter(component => component.state === "loading");
  // Core and dialogue share the first section. Voice checks share the second,
  // and the last section is reserved for the avatar gate and startup completion.
  let value: number | null = null;
  if (coreStatus === "ready") {
    if (stage === 1) value = 1 / 6;
    else if (stage === 2) {
      const preparation = snapshot?.voice_preparation;
      const voiceFraction = voiceInBackground || !snapshot ? 1
        : preparation && preparation.total > 0 && ["loading", "stopping"].includes(preparation.phase)
          ? preparation.completed / preparation.total
          : voice.filter(component => isSettled(component.state)).length / voice.length;
      value = (1 + voiceFraction) / 3;
    } else if (snapshot) value = 1;
  }
  let detail = "Подключаю сервисы Iris";
  if (failed) detail = "Запуск прерван";
  else if (coreStatus === "ready") {
    if (!snapshot && !readinessUnavailable) detail = "Проверяю готовность сервисов";
    else if (snapshot?.text_chat === "loading") detail = "Подготавливаю диалог";
    else if (stage === 2 && snapshot?.voice_preparation?.phase === "stopping") detail = "Завершаю загрузку текущей модели";
    else if (stage === 2 && !waitingForAvatar && snapshot?.voice_preparation?.phase === "loading") detail = "Подготавливаю голосовые сервисы";
    else if (active.length > 1) detail = active.some(component => component.id === "avatar")
      ? "Подготавливаю голос и аватар" : "Подготавливаю голосовые сервисы";
    else if (active.length === 1) detail = active[0].activity;
    else if (!snapshot) detail = "Iris запущена · сведения о сервисах недоступны";
    else if (components.some(component => component.state === "failed")) detail = "Iris готова · часть функций недоступна";
    else if (snapshot.voice_preparation && snapshot.voice_preparation.phase !== "ready") detail = "Интерфейс Iris готов";
    else detail = "Всё готово к разговору";
  }
  return { components, settled, complete, failed, detail, value };
}

// A failed/disabled optional service is settled, not a reason to hide diagnostics.
// An unavailable readiness endpoint uses the desktop health signal as a fallback.
export function getStartupStage(
  coreStatus: CoreStatus,
  readiness: ReadinessResponse | null,
  waitingForAvatar: boolean,
  readinessUnavailable = false,
): StartupStage {
  if (coreStatus !== "ready") return 1;
  if (!readiness && !readinessUnavailable) return 1;
  if (readiness?.text_chat === "loading") return 1;
  if (waitingForAvatar) return 2;
  if (readiness && !readiness.fast_startup_enabled) {
    const voiceLoading = readiness.voice_preparation
      ? ["loading", "stopping"].includes(readiness.voice_preparation.phase) && readiness.voice_preparation.mode === "startup"
      : [readiness.stt, readiness.tts, readiness.vad].includes("loading");
    if (voiceLoading) return 2;
  }
  return 3;
}

// Runtime slot state alone does not establish whether model files are present.
export function voiceDownloadStatus(models: { id: string; installed?: boolean; status: string }[] = []) {
  const voice = models.filter(model => typeof model.installed === "boolean" && model.id !== "multilingual-e5-small");
  if (!voice.length || voice.some(model => ["verifying", "downloading"].includes(model.status))) return "pending";
  return voice.every(model => model.installed) ? "installed" : "missing";
}
