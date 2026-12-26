import { useEffect, useRef, useState } from "react";
import { isDesktopApp } from "../desktop";
import { chooseGameModeApp, listGameModeApps, setManualModelUnload, useGameModeStatus } from "../game-mode";
import type { GameModePreferences, InterfaceLocale, ModelUnloadProfile, ReadinessResponse } from "../types";
import {
  IconInterfaceFolder, IconInterfaceRefresh, IconInterfacePlus, IconInterfaceMinus,
  IconInterfaceUploadBox1, IconInterfaceDownloadBox1,
} from "../CustomIcons";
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
    || status.phase === "unloading" || status.phase === "restoring";
  const isRestoring = status.phase === "restoring"
    || (readiness?.game_mode_transitioning && readiness.game_mode_profile === null);
  const voicePaused = Boolean(readiness?.game_mode_voice_paused || preparation?.suspended
    || status.profile === "voice" || status.profile === "all");
  const ttsPaused = Boolean(readiness?.tts_paused || status.profile === "tts");
  const releaseProfile = !status.application && Boolean(status.manual_profile || voicePaused || ttsPaused);
  const failed = preparation?.phase === "failed" || readiness?.stt === "failed"
    || readiness?.tts === "failed" || readiness?.vad === "failed";
  const phaseBusy = ["loading", "stopping", "unloading", "suspending"].includes(preparation?.phase ?? "");
  const manualControlsBlocked = !desktop || manualActionPending || phaseBusy || transition
    || Boolean(status.application) || preparation?.phase === "disabled";
  const restoreAvailable = releaseProfile || (!status.application && Boolean(readiness)
    && (failed || !ready || preparation?.phase === "paused" || preparation?.phase === "unloaded"));
  const canLoad = preparation?.phase === "waiting" || preparation?.phase === "paused";

  function gameLabel() {
    if (status.phase === "error") return english ? "Error" : "Ошибка";
    if (isRestoring) return english ? "Restoring models" : "Восстанавливаю модели";
    if (transition) return english ? "Freeing memory" : "Освобождаю память";
    if (status.phase === "active" && status.profile && status.application) {
      return `${english ? "Active" : "Активен"} · ${profileLabel(status.profile, english)} ${english ? "unloaded" : "выгружены"}`;
    }
    return settings.enabled && desktop ? (english ? "Waiting for a game" : "Ожидает игру") : (english ? "Off" : "Выключен");
  }

  function voiceLabel() {
    if (isRestoring) return english ? "Restoring models" : "Восстанавливаю модели";
    if (transition || preparation?.phase === "unloading") return english ? "Unloading models" : "Выгружаю модели";
    if (voicePaused && status.application) return english ? "Paused during the game" : "Голос приостановлен на время игры";
    if (voicePaused || preparation?.phase === "unloaded") return english ? "Speech models unloaded" : "Голосовые модели выгружены";
    if (ttsPaused) return english ? "Speech output paused" : "Озвучивание приостановлено";
    if (failed) return english ? "Voice is unavailable" : "Голос недоступен";
    if (preparation?.phase === "disabled") return english ? "Voice disabled" : "Голос отключён";
    if (preparation?.phase === "stopping") return english ? "Stopping…" : "Останавливаю загрузку…";
    if (preparation?.phase === "loading") return english ? "Loading voice models" : "Загружаю голосовые модели";
    if (ready) return english ? "Voice is ready" : "Голос готов";
    if (preparation?.phase === "paused") return english ? "Loading paused" : "Загрузка приостановлена";
    if (readiness) return english ? "Ready to load" : "Можно загрузить модели";
    return english ? "Checking voice…" : "Проверяю состояние голоса…";
  }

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
      if (releaseProfile) {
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
    const values = settings[list].some(item => item.toLowerCase() === name) ? settings[list] : [...settings[list], name];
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
            <MaterialButton type="button" materialKey={`game-mode.remove.${list}.${name}`} className="secondary" disabled={!desktop} onClick={() => removeApplication(list, name)}>
              {english ? "Remove" : "Убрать"}
            </MaterialButton>
            <MaterialButton type="button" materialKey={`game-mode.move.${list}.${name}`} className="secondary" disabled={!desktop} onClick={() => addApplication(list === "always" ? "exceptions" : "always", name)}>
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
        ? "Iris frees memory for recognized fullscreen games and restores models when you exit."
        : "Iris освобождает память для распознанных полноэкранных игр и возвращает модели после выхода."}
      onChange={enabled => updatePreference({ enabled })}
    />
    {!desktop && <p className="settings-saved-note">{english ? "Automatic detection is available in the Windows desktop app." : "Автоматическое обнаружение работает в настольном приложении для Windows."}</p>}

    <div className="game-mode-status" role="status" aria-live="polite">
      <span>{english ? "Game mode" : "Игровой режим"}</span>
      <strong>{gameLabel()}</strong>
      {status.application && <small>{english ? "Application ·" : "Приложение ·"} <code>{status.application}</code></small>}
      {status.manual_profile && <small>{english ? "Manual unload ·" : "Ручная выгрузка ·"} {profileLabel(status.manual_profile, english)}</small>}
      {status.error && <small role="alert">{status.error}</small>}
    </div>

    <label>
      {english ? "Unload during a game" : "Во время игры выгружать"}
      <CustomSelect value={settings.profile} disabled={!desktop} onChange={event => updatePreference({ profile: event.target.value as GameModePreferences["profile"] })}>
        <option value="voice">{english ? "Speech models" : "Голосовые модели"}</option>
        <option value="all">{english ? "All local models" : "Все локальные модели"}</option>
      </CustomSelect>
      <small>{english
        ? "Unloading all models also pauses semantic memory search and hides the desktop avatar."
        : "При выгрузке всех моделей Iris также приостановит смысловой поиск по памяти и скроет аватар с рабочего стола."}</small>
    </label>

    <div className="game-mode-manual">
      <div className="settings-card-title-group">
        <h3 className="settings-card-title">{english ? "Voice models" : "Голосовые модели"}</h3>
        <p className="settings-card-subtitle">{status.application
          ? (english ? "Manual controls will be available after the game closes." : "Ручное управление станет доступно после выхода из игры.")
          : (english ? "Unloading frees memory and keeps the model files on disk." : "Выгрузка освобождает память. Файлы моделей остаются на диске.")}</p>
      </div>
      <div className="game-mode-manual-actions">
        <div className="game-mode-status" role="status" aria-live="polite">
          <strong>{voiceLabel()}</strong>
          {preparation?.phase === "loading" && preparation.total > 0 &&
            <span>{preparation.completed} / {preparation.total}</span>}
        </div>
        <MaterialButton type="button" materialKey={restoreAvailable ? "game-mode.manual-restore" : "game-mode.manual-unload"}
          className={restoreAvailable && !manualControlsBlocked ? "primary-button" : "secondary"}
          disabled={manualControlsBlocked || (!restoreAvailable && !ready)}
          onClick={() => void runManualAction()}>
          {restoreAvailable
            ? <IconInterfaceUploadBox1 size={18} aria-hidden="true" />
            : <IconInterfaceDownloadBox1 size={18} aria-hidden="true" />}
          {manualActionPending
            ? (english ? "Applying…" : "Выполняю…")
            : restoreAvailable
              ? failed ? (english ? "Retry restore" : "Повторить восстановление")
                : canLoad && !releaseProfile ? (english ? "Load models" : "Загрузить модели")
                  : (english ? "Restore models" : "Восстановить модели")
              : (english ? "Unload voice models" : "Выгрузить голосовые модели")}
        </MaterialButton>
      </div>
      {failed && <p className="settings-saved-note" role="alert">{preparation?.error || readiness?.errors.join("\n")
        || (english ? "Voice services failed to load." : "Не удалось загрузить голосовые сервисы.")}</p>}
      {manualActionError && <p className="settings-saved-note" role="alert">{manualActionError}</p>}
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
        ? "Add windowed or unrecognized games to Always activate for. Exceptions take priority."
        : "Добавьте оконные и нераспознанные игры в «Включать всегда». Исключения имеют приоритет."}</p>
      <div className="game-mode-app-picker">
        <label>
          {english ? "Applications" : "Приложение"}
          <CustomSelect value={selected} disabled={!desktop || choices.length === 0} onChange={event => setSelectedApplication(event.target.value)}>
            {choices.length === 0
              ? <option value="">{loadingApplications ? (english ? "Loading…" : "Загрузка…") : (english ? "No apps found" : "Приложения не найдены")}</option>
              : choices.map(name => <option key={name} value={name}>{name}</option>)}
          </CustomSelect>
        </label>
        <MaterialButton type="button" materialKey="game-mode.refresh" className="secondary game-mode-refresh"
          aria-label={english ? "Refresh" : "Обновить"} title={english ? "Refresh" : "Обновить"}
          disabled={!desktop || loadingApplications} onClick={() => void refreshApplications()}>
          <IconInterfaceRefresh size={18} aria-hidden="true" />
        </MaterialButton>
        <MaterialButton type="button" materialKey="game-mode.choose-exe" className="secondary game-mode-choose"
          disabled={!desktop || choosingApplication} onClick={() => void chooseApplication()}>
          <IconInterfaceFolder size={18} aria-hidden="true" />
          {choosingApplication ? (english ? "Selecting…" : "Выбираю…") : (english ? "Choose .exe…" : "Выбрать .exe…")}
        </MaterialButton>
      </div>
      <div className="game-mode-rule-actions">
        <MaterialButton type="button" materialKey="game-mode.add-always" className="secondary"
          disabled={!desktop || !selected || settings.always.some(item => item.toLowerCase() === selected)}
          onClick={() => addApplication("always", selected)}>
          <IconInterfacePlus size={16} aria-hidden="true" />
          {english ? "Always activate" : "Включать всегда"}
        </MaterialButton>
        <MaterialButton type="button" materialKey="game-mode.add-exception" className="secondary"
          disabled={!desktop || !selected || settings.exceptions.some(item => item.toLowerCase() === selected)}
          onClick={() => addApplication("exceptions", selected)}>
          <IconInterfaceMinus size={16} aria-hidden="true" />
          {english ? "Add exception" : "Добавить исключение"}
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
