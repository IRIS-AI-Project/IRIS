import { BloomMenu } from "./bloom-menu/BloomMenu";
import { Disclosure } from "../components/Disclosure";

import { ButtonMaterialLayers, MaterialButton } from "../components/MaterialButton";
import { buttonSeed, materialStyle } from "../components/buttonMaterial";
import { useMaterialFeedback } from "../components/useMaterialFeedback";

import { CustomSelect } from "../components/CustomSelect";

import { useEffect, useRef, useState } from "react";
import { isDesktopApp, configureAvatarEngine } from "../desktop";
import { getDesktopAvatarMonitors, type DesktopMonitor } from "../desktop-avatar";
import { IconInterfaceSparkles as Sparkles, IconInterfaceRefresh as RefreshCw } from "../CustomIcons";

import { getAvatarOverlay, updateRuntimeSettings, sendAvatarTestEmotion, sendAvatarTestGesture, sendAvatarTestPhrase, stopAvatar, updateAvatarOverlay } from "../api";
import type { AvatarEngine, AvatarStatusResponse, AvatarOverlaySettings, AvatarPlacement, AvatarQuality, PublicSettings, InterfaceLocale } from "../types";

import { InfoRow } from "../components/InfoRow";

import { notify } from "../notifications";

import { animateButtonPress } from "../animations";

import { DevBadge, formatTime } from "./SettingsControls";
import { AppSwitch as SettingsSwitch } from "../components/AppSwitch";
const AVATAR_EMOTION_LABELS: Record<string, string> = {
  neutral: "Нейтральная", happy: "Радость", sad: "Грусть", angry: "Злость",
  annoyed: "Раздражение", smirk: "Ухмылка", thinking: "Задумчивость", surprised: "Удивление",
  embarrassed: "Смущение", concerned: "Обеспокоенность",
  playful: "Озорная / Игривая", pouting: "Надутые щёчки",
  wink: "Подмигивание (правый)", wink_left: "Подмигивание (левый)",
  skeptical: "Скептицизм", proud: "Гордость / Довольная", sleepy: "Сонная",
  excited: "Восторг", shocked: "Шок", touched: "Растроганная",
  teasing: "Дразнящая", relaxed: "Расслабленная", curious: "Любопытство", confused: "Озадаченная",
};
const AVATAR_GESTURE_LABELS: Record<string, string> = {
  greeting: "Приветствие (авто)", greeting_right: "Приветствие (правая рука)",
  greeting_left: "Приветствие (левая рука)", greeting_casual: "Приветствие (непринуждённое)",
  farewell: "Прощание (авто)", farewell_right: "Прощание (правая рука)",
  farewell_left: "Прощание (левая рука)", farewell_casual: "Прощание (спокойное)",
  talk: "Разговор (авто)", talk_right: "Разговор (правая рука)", talk_left: "Разговор (левая рука)",
  thinking: "Размышление (авто)", thinking_right: "Размышление (правая рука)", thinking_left: "Размышление (левая рука)",
  question: "Вопрос (авто)", question_right: "Вопрос (правая рука)", question_left: "Вопрос (левая рука)",
  explanation: "Объяснение (авто)", explanation_right: "Объяснение (правая рука)", explanation_left: "Объяснение (левая рука)",
  agreement: "Согласие", disagreement: "Несогласие",
  surprise: "Удивление", frustration: "Фрустрация", shrug: "Пожимание плечами", nod: "Кивок",
  head_scratch: "Почесать голову", clapping: "Аплодисменты", laughing: "Смех",
  thumbs_up: "Палец вверх", facepalm: "Фейспалм", pointing: "Указать пальцем", bow: "Поклон",
};

function AvatarOptionCard({
  materialKey,
  name,
  label,
  description,
  checked,
  disabled,
  onChange,
}: {
  materialKey: string;
  name: string;
  label: string;
  description: string;
  checked: boolean;
  disabled?: boolean;
  onChange: () => void;
}) {
  const ref = useRef<HTMLLabelElement>(null);
  const seed = buttonSeed(materialKey);
  useMaterialFeedback(ref, { disabled, seed, pressSurface: true });
  return (
    <label
      ref={ref}
      className={`avatar-placement-option dp-lens dp-${checked ? "accent" : "graphite"}${disabled ? " is-disabled" : ""}`}
      data-material-seed={seed}
      style={materialStyle(seed, 0.35)}
    >
      <input
        className="avatar-placement-input"
        type="radio"
        name={name}
        aria-label={label}
        checked={checked}
        disabled={disabled}
        onChange={onChange}
      />
      <ButtonMaterialLayers />
      <span className="avatar-placement-copy">
        <strong>{label}</strong>
        <small>{description}</small>
      </span>
    </label>
  );
}

export function AvatarControls({
  diagnostics = false,
  avatarStatus,
  avatarEngine = "2d",
  overlay: initialOverlay,
  placement,
  inAppVisible,
  inAppQuality: _inAppQuality,
  desktopQuality: _desktopQuality,
  interfaceLocale,
  developerMode: _developerMode = false,
  onUnlockRequest: _onUnlockRequest,
  onRefresh,
  onOverlayChanged,
  onSettingsChanged,
  onOpenQaStudio: _onOpenQaStudio,
}: {
  diagnostics?: boolean;
  avatarStatus: AvatarStatusResponse | null;
  avatarEngine?: AvatarEngine | "3d";
  overlay: AvatarOverlaySettings | null;
  placement: AvatarPlacement;
  inAppVisible: boolean;
  inAppQuality: AvatarQuality;
  desktopQuality: AvatarQuality;
  interfaceLocale: InterfaceLocale;
  developerMode?: boolean;
  onUnlockRequest?: () => void;
  onRefresh: () => Promise<void>;
  onOverlayChanged: (overlay: AvatarOverlaySettings | null) => void;
  onSettingsChanged: (settings: PublicSettings) => void;
  onOpenQaStudio?: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [overlay, setOverlay] = useState<AvatarOverlaySettings | null>(initialOverlay);
  const [monitors, setMonitors] = useState<DesktopMonitor[]>([]);
  useEffect(() => {
    if (!isDesktopApp()) return;
    const refresh = () => void getDesktopAvatarMonitors().then(setMonitors).catch(() => {});
    refresh(); window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, []);
  const normalizeEngine = (value?: AvatarEngine | "3d"): AvatarEngine =>
    value === "bloom" || value === "none" ? value : "2d";
  const [selectedEngine, setSelectedEngine] = useState<AvatarEngine>(() => normalizeEngine(avatarEngine));
  useEffect(() => {
    setSelectedEngine(normalizeEngine(avatarEngine));
  }, [avatarEngine]);
  const changeEngine = async (nextEngine: AvatarEngine) => {
    if (nextEngine === selectedEngine) return;
    setBusy(true);
    try {
      setSelectedEngine(nextEngine);
      const nextSettings = await updateRuntimeSettings({ avatar_engine: nextEngine });
      onSettingsChanged(nextSettings);
      await configureAvatarEngine(nextEngine);
      notify.success("Настройки", nextEngine === "bloom" ? "Выбран аватар Bloom." : nextEngine === "none" ? "Аватар отключён." : "Выбран аватар Iris Pixel.");
    } catch (error) {
      notify.error("Настройки", error instanceof Error ? error.message : "Не удалось переключить вид аватара.");
    } finally { setBusy(false); }
  };
  const enabled = selectedEngine === "2d" && isDesktopApp();
  void interfaceLocale;

  useEffect(() => { setOverlay(initialOverlay); }, [initialOverlay]);
  useEffect(() => {
    if (initialOverlay) return;
    void getAvatarOverlay().then((nextOverlay) => {
      setOverlay(nextOverlay);
      onOverlayChanged(nextOverlay);
    }).catch(() => setOverlay(null));
  }, [initialOverlay, onOverlayChanged]);

  const updateOverlay = async (patch: Partial<AvatarOverlaySettings>) => {
    setBusy(true);
    try {
      const nextOverlay = await updateAvatarOverlay(patch);
      setOverlay(nextOverlay);
      onOverlayChanged(nextOverlay);
      notify.success("Настройки", placement === "in_app" ? "Отображение аватара в диалоге обновлено." : "Настройки оверлея обновлены.");
    }
    catch { notify.error("Настройки", "Не удалось сохранить настройки оверлея."); }
    finally { setBusy(false); }
  };

  const updateInAppVisibility = async (visible: boolean) => {
    setBusy(true);
    try {
      const nextSettings = await updateRuntimeSettings({ avatar_in_app_visible: visible });
      onSettingsChanged(nextSettings);
      notify.success("Настройки", visible ? "Аватар будет показан в диалоге." : "Аватар скрыт в диалоге.");
    } catch (error) {
      notify.error("Настройки", error instanceof Error ? error.message : "Не удалось сохранить отображение аватара.");
    } finally { setBusy(false); }
  };

  void avatarStatus;

  const changePlacement = async (nextPlacement: AvatarPlacement) => {
    if (nextPlacement === placement) return;
    setBusy(true);
    try {
      const nextSettings = await updateRuntimeSettings({ avatar_placement: nextPlacement });
      onSettingsChanged(nextSettings);
      // The app-level effect owns the native transition and avoids duplicate
      // host starts when this state update re-renders the app.
      notify.success("Настройки", nextPlacement === "in_app"
        ? "Режим сохранён. Аватар появится внутри Iris на экране диалога."
        : "Режим сохранён. Аватар снова будет отдельным оверлеем на рабочем столе.");
    } catch (error) {
      notify.error("Настройки", error instanceof Error ? error.message : "Не удалось переключить размещение аватара.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="avatar-controls" aria-label="Управление аватаром">
      <div className="settings-card" hidden={diagnostics}>
        <div className="settings-card-header">
          <div className="settings-card-header-main">
            <div className="settings-card-title-group">
              <h2 className="settings-card-title">Управление аватаром</h2>
              <p className="settings-card-subtitle">Выберите, где показывать аватар Iris.</p>
            </div>
          </div>
          <div className="settings-card-header-actions">
            <span className={`settings-status-pill${selectedEngine !== "none" ? " is-active" : ""}`}>
              {selectedEngine === "bloom" ? "Bloom" : selectedEngine === "none" ? "Выключен" : "Iris Pixel"}
            </span>
            <MaterialButton materialKey={"App.button-41"} className="icon-button" onClick={() => void onRefresh()} disabled={busy} aria-label="Обновить статус аватара" title="Обновить статус аватара">
              <RefreshCw size={15} />
            </MaterialButton>
          </div>
        </div>

        <fieldset className="avatar-placement avatar-render-mode" disabled={busy}>
          <legend>Вид аватара</legend>
          <div className="avatar-placement-grid">
            <AvatarOptionCard
              materialKey="avatar.render_mode.2d"
              name="avatar-render-mode"
              label="Iris Pixel"
              description="Пиксельная Ирис из готовых кадров."
              checked={selectedEngine === "2d"}
              disabled={busy}
              onChange={() => void changeEngine("2d")}
            />
            <AvatarOptionCard
              materialKey="avatar.render_mode.bloom"
              name="avatar-render-mode"
              label="Bloom"
              description="Маскот IrisTiny на рабочем столе."
              checked={selectedEngine === "bloom"}
              disabled={busy}
              onChange={() => void changeEngine("bloom")}
            />
            <AvatarOptionCard
              materialKey="avatar.render_mode.none"
              name="avatar-render-mode"
              label="Без аватара"
              description="Скрыть аватар в диалоге и на рабочем столе."
              checked={selectedEngine === "none"}
              disabled={busy}
              onChange={() => void changeEngine("none")}
            />
          </div>
        </fieldset>

        {selectedEngine === "bloom" && (
          <p className="settings-card-subtitle">Bloom работает как отдельный нативный маскот IrisTiny на рабочем столе и продолжает отображаться при свёрнутом окне Iris.</p>
        )}

        {selectedEngine === "bloom" && isDesktopApp() && <BloomMenu />}

        {selectedEngine === "2d" && (
          <>
            <fieldset className="avatar-placement" disabled={busy}>
              <legend>Где показывать аватар</legend>
              <div className="avatar-placement-grid">
                <AvatarOptionCard
                  materialKey="avatar.placement.in_app"
                  name="avatar-placement"
                  label="Внутри Iris"
                  description="В левом нижнем углу диалога."
                  checked={placement === "in_app"}
                  disabled={busy}
                  onChange={() => void changePlacement("in_app")}
                />
                <AvatarOptionCard
                  materialKey="avatar.placement.desktop_overlay"
                  name="avatar-placement"
                  label="На рабочем столе"
                  description="В отдельном окне поверх рабочего стола."
                  checked={placement === "desktop_overlay"}
                  disabled={busy}
                  onChange={() => void changePlacement("desktop_overlay")}
                />
              </div>
            </fieldset>

            <div className="avatar-options">
              <SettingsSwitch
                checked={placement === "in_app" ? inAppVisible : (overlay?.visible ?? true)}
                label={placement === "in_app" ? "Показывать в диалоге" : "Показывать на рабочем столе"}
                disabled={!enabled || busy}
                onChange={(checked) => void (placement === "in_app" ? updateInAppVisibility(checked) : updateOverlay({ visible: checked }))}
              />
            </div>
          </>
        )}
      </div>

      {selectedEngine === "2d" && placement === "desktop_overlay" && (
        <div className="settings-card avatar-overlay-card" hidden={diagnostics}>
          <fieldset className="avatar-placement" disabled={!enabled || busy}>
            <legend>Вид на рабочем столе</legend>
            <div className="avatar-placement-grid">
              <AvatarOptionCard
                materialKey="avatar.desktop_mode.waist"
                name="desktop-avatar-mode"
                label="По пояс"
                description="Над панелью задач. Перемещение только по горизонтали."
                checked={(overlay?.desktop_mode ?? "full_body") === "waist"}
                disabled={!enabled || busy}
                onChange={() => void updateOverlay({ desktop_mode: "waist" })}
              />
              <AvatarOptionCard
                materialKey="avatar.desktop_mode.full_body"
                name="desktop-avatar-mode"
                label="Целиком"
                description="Показывать Iris целиком."
                checked={(overlay?.desktop_mode ?? "full_body") === "full_body"}
                disabled={!enabled || busy}
                onChange={() => void updateOverlay({ desktop_mode: "full_body" })}
              />
            </div>
          </fieldset>

          <div className="settings-card-grid avatar-overlay-selects">
            <label htmlFor="desktop-avatar-monitor">
              Монитор
              <CustomSelect id="desktop-avatar-monitor" value={overlay?.layouts?.[overlay.desktop_mode ?? "full_body"]?.monitor ?? overlay?.monitor ?? "primary"}
                disabled={!enabled || busy || monitors.length === 0} onChange={event => {
                  const mode = overlay?.desktop_mode ?? "full_body";
                  const current = overlay?.layouts?.[mode];
                  const display = monitors.find(m => m.id === event.target.value) ?? monitors.find(m => m.primary);
                  void updateOverlay({ layouts: { [mode]: { monitor: event.target.value, x_ratio: current?.x_ratio ?? 0.8, y_ratio: current?.y_ratio ?? 1,
                    height_dip: current?.height_dip ?? (display ? display.area.height / display.scale * 0.7 : 520) } } });
                }}>
                <option value="primary">Основной монитор</option>
                {monitors.map((monitor, index) => <option key={monitor.id} value={monitor.id}>{`Монитор ${index + 1} · ${monitor.name} · ${Math.round(monitor.area.width)} × ${Math.round(monitor.area.height)}${monitor.primary ? " · основной" : ""}`}</option>)}
              </CustomSelect>
            </label>
            <label htmlFor="desktop-avatar-subtitles">
              Положение субтитров
              <CustomSelect id="desktop-avatar-subtitles" value={overlay?.subtitle_position ?? "above"} disabled={!enabled || busy || overlay?.subtitles_enabled === false}
                onChange={event => void updateOverlay({ subtitle_position: event.target.value as "above" | "below" | "left" | "right" })}>
                <option value="above">Над аватаром</option><option value="below">Под аватаром</option><option value="left">Слева</option><option value="right">Справа</option>
              </CustomSelect>
            </label>
          </div>

          <div className="avatar-options">
            <SettingsSwitch
              checked={overlay?.always_on_top ?? true}
              label="Поверх окон"
              disabled={!enabled || busy}
              onChange={(checked) => void updateOverlay({ always_on_top: checked })}
            />
            <SettingsSwitch
              checked={overlay?.locked ?? false}
              label="Закрепить положение"
              description="Снимите замок, чтобы переместить Iris. Положение сохраняется отдельно для каждого кадрирования."
              disabled={!enabled || busy}
              onChange={(checked) => void updateOverlay({ locked: checked })}
            />
            <SettingsSwitch
              checked={overlay?.subtitles_enabled ?? true}
              label="Показывать субтитры"
              description="Не больше двух строк, даже без наведения. У края экрана субтитры переходят на свободную сторону."
              disabled={!enabled || busy}
              onChange={checked => void updateOverlay({ subtitles_enabled: checked })}
            />
          </div>
        </div>
      )}
    </section>
  );
}
