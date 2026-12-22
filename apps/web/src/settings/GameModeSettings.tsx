import { useEffect, useRef, useState } from "react";
import { isDesktopApp } from "../desktop";
import { chooseGameModeApp, listGameModeApps, setManualModelUnload, useGameModeStatus } from "../game-mode";
import type { GameModePreferences, InterfaceLocale, ModelUnloadProfile, ReadinessResponse } from "../types";
import { AppSwitch } from "../components/AppSwitch";
import { CustomSelect } from "../components/CustomSelect";
import { Disclosure } from "../components/Disclosure";
import { MaterialButton } from "../components/MaterialButton";

type GameModeSettingsProps = {
  settings: GameModePreferences;
  locale: InterfaceLocale;
  readiness: ReadinessResponse | null;
  onChange: (settings: GameModePreferences) => void;
  onVoicePreparationAction: (action: "unload" | "restore") => Promise<void>;
  onRefreshReadiness: () => Promise<ReadinessResponse | null>;
};

function executableBasename(value: string): string | null {
  const basename = value.trim().replaceAll("\\", "/").split("/").at(-1)?.trim() ?? "";
  return basename.toLowerCase().endsWith(".exe") ? basename.toLowerCase() : null;
}

function profileLabel(profile: ModelUnloadProfile, english: boolean): string {
  if (profile === "tts") return english ? "TTS only" : "Только TTS";
  if (profile === "voice") return english ? "Speech models" : "Голосовые модели";
  return english ? "All local models" : "Все локальные модели";
}

function voiceModelsReady(readiness: ReadinessResponse | null): boolean {
  return Boolean(readiness?.live_ready
    && readiness.stt === "ready"
    && (readiness.tts === "ready" || readiness.tts === "disabled" || readiness.tts_paused)
    && (readiness.vad === "ready" || readiness.vad === "fallback"));
}

export function GameModeSettings({ settings, locale, readiness, onChange, onVoicePreparationAction, onRefreshReadiness }: GameModeSettingsProps) {
  const english = locale === "en";
  const desktop = isDesktopApp();
  const status = useGameModeStatus();
  const preparation = readiness?.voice_preparation;
  const ready = voiceModelsReady(readiness);
  const [restorationPending, setRestorationPending] = useState(false);
  const [rulesOpen, setRulesOpen] = useState(false);
  const [applications, setApplications] = useState<string[]>([]);
  const [pickedApplication, setPickedApplication] = useState("");
  const [selectedApplication, setSelectedApplication] = useState("");
  const [loadingApplications, setLoadingApplications] = useState(false);
  const [applicationError, setApplicationError] = useState("");
  const [choosingApplication, setChoosingApplication] = useState(false);
  const [manualActionPending, setManualActionPending] = useState(false);
  const [manualActionError, setManualActionError] = useState("");
  const manualActionRef = useRef(false);

  const choices = pickedApplication && !applications.includes(pickedApplication)
    ? [...applications, pickedApplication]
    : applications;
  const selected = choices.includes(selectedApplication) ? selectedApplication : choices[0] ?? "";
  const transition = Boolean(readiness?.game_mode_transitioning)
    || status.phase === "unloading"
    || status.phase === "restoring";
  const requestedProfile = readiness?.game_mode_profile ?? status.profile;
  const gameModeVoicePaused = Boolean(readiness?.game_mode_voice_paused || preparation?.suspended
    || (status.application && (status.profile === "voice" || status.profile === "all")));
  const gameModeTtsPaused = Boolean(readiness?.tts_paused || (status.application && status.profile));
  const gameModeOwnsResources = Boolean(status.application)
    || Boolean(readiness?.game_mode_voice_paused || readiness?.tts_paused)
    && !(status.manual_profile && !status.application);
  const restoreOnlyManualHold = Boolean(status.manual_profile && !status.application);
  const failed = status.phase === "error"
    || preparation?.phase === "failed"
    || readiness?.stt === "failed"
    || readiness?.tts === "failed"
    || readiness?.vad === "failed";
  const isRestoring = status.phase === "restoring"
    || (Boolean(readiness?.game_mode_transitioning) && readiness?.game_mode_profile === null);
  const voiceStatusLabel = isRestoring
    ? (english ? "Restoring models" : "Восстанавливает модели")
    : transition
      ? requestedProfile === null ? (english ? "Restoring models" : "Восстанавливает модели") : (english ? "Freeing model resources" : "Выгружает модели")
    : restorationPending && !ready
      ? failed ? (english ? "Model restoration failed" : "Не удалось восстановить модели") : (english ? "Restoring models" : "Восстанавливает модели")
      : gameModeVoicePaused
        ? (english ? "Speech models are paused by game mode" : "Игровой режим приостановил голосовые модели")
        : gameModeTtsPaused
          ? (english ? "Speech output is paused" : "Озвучивание приостановлено")
          : preparation?.phase === "unloaded"
            ? (english ? "Speech models are unloaded" : "Голосовые модели выгружены")
            : failed
              ? (english ? "Voice is unavailable" : "Голос недоступен")
              : ready
                ? (english ? "Voice is ready" : "Голос готов")
                : (english ? "Voice models are loading" : "Голосовые модели загружаются");
  const statusLabel = isRestoring
    ? (english ? "Restoring models" : "Восстанавливает модели")
    : transition
      ? requestedProfile === null ? (english ? "Restoring models" : "Восстанавливает модели") : (english ? "Freeing memory" : "Освобождает память")
    : restorationPending && !ready
      ? failed ? (english ? "Restore failed" : "Ошибка восстановления") : (english ? "Restoring models" : "Восстанавливает модели")
      : status.phase === "active" && status.profile
        ? `${english ? "Active" : "Активен"} · ${profileLabel(status.profile, english)} ${english ? "unloaded" : "выгружены"}`
        : status.phase === "waiting"
          ? (english ? "Waiting for a game" : "Ожидает игру")
          : status.phase === "error"
            ? (english ? "Error" : "Ошибка")
            : status.phase === "disabled"
              ? (english ? "Off" : "Выключен")
              : status.phase === "restoring"
                ? (english ? "Restoring models" : "Восстанавливает модели")
                : (english ? "Freeing memory" : "Освобождает память");
  const phaseBusy = ["loading", "stopping", "unloading", "suspending"].includes(preparation?.phase ?? "");
  const manualControlsBlocked = !desktop
    || manualActionPending
    || phaseBusy
    || transition
    || gameModeOwnsResources;
  const restoreAvailable = restoreOnlyManualHold || preparation?.phase === "unloaded" || restorationPending || failed;

  useEffect(() => {
    if (status.phase === "unloading") setRestorationPending(false);
    if (status.phase === "restoring" || (readiness?.game_mode_transitioning && requestedProfile === null)) setRestorationPending(true);
    if (preparation?.phase === "unloaded" && status.phase !== "restoring" && !readiness?.game_mode_transitioning) setRestorationPending(false);
    if (ready && status.phase !== "restoring" && !readiness?.game_mode_transitioning) setRestorationPending(false);
  }, [preparation?.phase, ready, readiness?.game_mode_transitioning, requestedProfile, status.phase]);

  const refreshApplications = async () => {
    setLoadingApplications(true);
    setApplicationError("");
    try {
      const listed = await listGameModeApps();
      const normalized = [...new Set(listed.map(executableBasename).filter((name): name is string => Boolean(name)))].sort();
      setApplications(normalized);
    } catch (error) {
      setApplicationError(error instanceof Error ? error.message : String(error));
    } finally {
      setLoadingApplications(false);
    }
  };

  useEffect(() => {
    if (desktop && rulesOpen) void refreshApplications();
  }, [desktop, rulesOpen]);

  const updatePreference = (patch: Partial<GameModePreferences>) => onChange({ ...settings, ...patch });
  const runManualAction = async () => {
    if (manualActionRef.current || manualControlsBlocked) return;
    manualActionRef.current = true;
    setManualActionPending(true);
    setManualActionError("");
    try {
      if (restoreAvailable) setRestorationPending(true);
      if (restoreOnlyManualHold) {
        await setManualModelUnload(null);
        await onRefreshReadiness();
      } else {
        await onVoicePreparationAction(restoreAvailable ? "restore" : "unload");
      }
    } catch (error) {
      setManualActionError(error instanceof Error ? error.message : String(error));
    } finally {
      manualActionRef.current = false;
      setManualActionPending(false);
    }
  };

  const addApplication = (list: "always" | "exceptions", value: string) => {
    const name = executableBasename(value);
    if (!name) return;
    const otherList = list === "always" ? "exceptions" : "always";
    const values = settings[list].includes(name) ? settings[list] : [...settings[list], name];
    updatePreference({ [list]: values, [otherList]: settings[otherList].filter(item => item.toLowerCase() !== name) });
  };

  const removeApplication = (list: "always" | "exceptions", value: string) => {
    updatePreference({ [list]: settings[list].filter(item => item.toLowerCase() !== value.toLowerCase()) });
  };

  const chooseApplication = async () => {
    setChoosingApplication(true);
    setApplicationError("");
    try {
      const path = await chooseGameModeApp();
      const name = path && executableBasename(path);
      if (name) {
        setPickedApplication(name);
        setSelectedApplication(name);
      }
    } catch (error) {
      setApplicationError(error instanceof Error ? error.message : String(error));
    } finally {
      setChoosingApplication(false);
    }
  };

  const renderApplicationList = (list: "always" | "exceptions") => {
    const names = settings[list];
    const title = list === "always"
      ? english ? "Always activate for" : "Включать всегда"
      : english ? "Exceptions" : "Исключения";
    const empty = list === "always"
      ? english ? "No additional applications." : "Дополнительных приложений пока нет."
      : english ? "No excluded applications." : "Исключений пока нет.";
    return <section className="game-mode-app-list" aria-label={title} key={list}>
      <h4>{title}</h4>
      {names.length ? <ul>
        {names.map(name => <li key={name}>
          <code>{name}</code>
          <div className="game-mode-app-actions">
            <MaterialButton type="button" materialKey={`game-mode.remove.${list}.${name}`} appearance="quiet" className="secondary" onClick={() => removeApplication(list, name)}>
              {english ? "Remove" : "Убрать"}
            </MaterialButton>
            <MaterialButton type="button" materialKey={`game-mode.move.${list}.${name}`} appearance="quiet" className="secondary" onClick={() => addApplication(list === "always" ? "exceptions" : "always", name)}>
              {list === "always" ? english ? "Exclude" : "Исключить" : english ? "Always activate" : "Всегда включать"}
            </MaterialButton>
          </div>
        </li>)}
      </ul> : <p className="settings-saved-note">{empty}</p>}
    </section>;
  };

  return <section className="settings-card game-mode-card">
    <AppSwitch
      checked={settings.enabled}
      disabled={!desktop}
      label={english ? "Automatic game mode" : "Автоматический игровой режим"}
      description={english
        ? "Iris frees resources when a game is detected and restores its services after the game closes."
        : "Ирис освобождает ресурсы при запуске игры и восстанавливает работу после её закрытия."}
      onChange={enabled => updatePreference({ enabled })}
    />
    {!desktop && <p className="settings-saved-note">{english ? "Automatic detection is available in the Windows desktop app." : "Автоматическое обнаружение работает в настольном приложении для Windows."}</p>}

    <div className="game-mode-status" role="status" aria-live="polite">
      <span>{english ? "Game mode" : "Игровой режим"}</span>
      <strong>{statusLabel}</strong>
      {status.application && <small>{english ? "Application ·" : "Приложение ·"} <code>{status.application}</code></small>}
      {status.manual_profile && <small>{english ? "Manual unload ·" : "Ручная выгрузка ·"} {profileLabel(status.manual_profile, english)}</small>}
      {status.error && <small role="alert">{status.error}</small>}
    </div>

    <label>
      {english ? "During a game" : "Во время игры"}
      <CustomSelect value={settings.profile} disabled={!desktop} onChange={event => updatePreference({ profile: event.target.value as GameModePreferences["profile"] })}>
        <option value="voice">{english ? "Voice only" : "Только голос"}</option>
        <option value="all">{english ? "All local models" : "Все локальные модели"}</option>
      </CustomSelect>
      <small>{english
        ? "Both profiles unload speech models. The full profile also pauses semantic memory search and hides the desktop avatar."
        : "Оба профиля выгружают голосовые модели. Полный профиль также приостанавливает смысловой поиск по памяти и скрывает аватар с рабочего стола."}</small>
    </label>

    <div className="game-mode-manual">
      <div className="settings-card-header">
        <div className="settings-card-title-group">
          <h3 className="settings-card-title">{english ? "Manual voice model unload" : "Ручная выгрузка голосовых моделей"}</h3>
          <p className="settings-card-subtitle">{english
            ? "Model files stay on disk. Restore voice models here without restarting Iris."
            : "Файлы моделей останутся на диске. Здесь можно вернуть голос без перезапуска Iris."}</p>
        </div>
      </div>
      <div className="game-mode-status game-mode-voice-status" role="status" aria-live="polite">
        <span>{english ? "Voice" : "Голос"}</span>
        <strong>{voiceStatusLabel}</strong>
        {preparation?.current && !ready && <small>{preparation.current.toUpperCase()}</small>}
        {preparation?.error && <small role="alert">{preparation.error}</small>}
        {failed && !preparation?.error && !status.error && <small role="alert">{readiness?.errors.join("\n") || (english ? "Voice services failed to load." : "Не удалось загрузить голосовые сервисы.")}</small>}
      </div>
      <div className="game-mode-manual-actions">
        <MaterialButton type="button" materialKey={restoreAvailable ? "game-mode.manual-restore" : "game-mode.manual-unload"}
          className={restoreAvailable ? "secondary" : undefined}
          disabled={manualControlsBlocked || (!restoreAvailable && !ready)}
          onClick={() => void runManualAction()}>
          {manualActionPending
            ? (english ? "Applying…" : "Выполняем…")
            : restoreAvailable
              ? (failed ? (english ? "Retry restore" : "Повторить восстановление") : (english ? "Restore models" : "Восстановить модели"))
              : (english ? "Unload voice models" : "Выгрузить голосовые модели")}
        </MaterialButton>
        {manualActionError && <p className="settings-saved-note" role="alert">{manualActionError}</p>}
      </div>
      {!desktop && <p className="settings-saved-note">{english ? "Manual voice model controls are available in the Windows desktop app." : "Ручное управление голосовыми моделями доступно в приложении для Windows."}</p>}
    </div>

    <Disclosure
      materialKey="game-mode.application-rules"
      label={english ? "Application rules" : "Правила для приложений"}
      open={rulesOpen}
      onOpenChange={setRulesOpen}
      contentClassName="game-mode-rules-content"
    >
      <p className="settings-card-subtitle">{english
        ? "Always listed applications trigger game mode. Exceptions take priority."
        : "Приложения в первом списке всегда включают режим. Исключения имеют приоритет."}</p>
      <div className="game-mode-app-picker">
        <label>
          {english ? "Applications" : "Приложение"}
          <CustomSelect value={selected} disabled={!desktop || choices.length === 0} onChange={event => setSelectedApplication(event.target.value)}>
            {choices.length === 0
              ? <option value="">{loadingApplications ? (english ? "Loading…" : "Загрузка…") : (english ? "No apps found" : "Приложения не найдены")}</option>
              : choices.map(name => <option key={name} value={name}>{name}</option>)}
          </CustomSelect>
        </label>
        <MaterialButton type="button" materialKey="game-mode.refresh" className="secondary" disabled={!desktop || loadingApplications} onClick={() => void refreshApplications()}>
          {loadingApplications ? (english ? "Refreshing…" : "Обновляем…") : (english ? "Refresh" : "Обновить")}
        </MaterialButton>
        <MaterialButton type="button" materialKey="game-mode.add-always" className="secondary" disabled={!desktop || !selected} onClick={() => addApplication("always", selected)}>
          {english ? "Always activate" : "Включать всегда"}
        </MaterialButton>
        <MaterialButton type="button" materialKey="game-mode.add-exception" className="secondary" disabled={!desktop || !selected} onClick={() => addApplication("exceptions", selected)}>
          {english ? "Add exception" : "Добавить исключение"}
        </MaterialButton>
        <MaterialButton type="button" materialKey="game-mode.choose-exe" className="secondary" disabled={!desktop || choosingApplication} onClick={() => void chooseApplication()}>
          {choosingApplication ? (english ? "Selecting…" : "Выбираем…") : (english ? "Choose .exe…" : "Выбрать .exe…")}
        </MaterialButton>
      </div>
      {applicationError && <p className="settings-saved-note" role="alert">{applicationError}</p>}
      <div className="game-mode-app-lists">
        {renderApplicationList("always")}
        {renderApplicationList("exceptions")}
      </div>
    </Disclosure>
  </section>;
}
