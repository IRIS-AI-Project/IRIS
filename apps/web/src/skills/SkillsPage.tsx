import { ApiError } from "../api";
import { AppDialog } from "../components/AppDialog";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { animate, animateStaggerCards, isTestEnvironment, prefersReducedMotion, stagger } from "../animations";
import { AppCheckbox } from "../components/AppCheckbox";
import { CustomSelect } from "../components/CustomSelect";
import { LoadingRing } from "../components/LoadingRing";
import { MaterialButton } from "../components/MaterialButton";
import { SlidingSegments } from "../components/SlidingSegments";
import {
  IconInterfaceAlertAlarmBell2,
  IconInterfaceAlertTriangle,
  IconInterfaceArrowUpRight,
  IconInterfaceEditQuill,
  IconInterfaceKey,
  IconInterfaceRefresh,
  IconInterfaceSearch,
  IconProgrammingModulePuzzle2,
  IconProgrammingScript2,
  IconTravelMapEarth1,
} from "../CustomIcons";
import { getSkills, setPluginEnabled, toggleEditor, type BuiltinPluginStatus, type ExternalSearchProvider } from "./api";
import { DEFAULT_QUICK_ACTIONS, QUICK_ACTION_ORDER, QUICK_ACTIONS } from "./quickActions";
import { SkillCard, type SkillCardProps } from "./SkillCard";
import { useSkillsCatalog, type SkillCategory, type SkillsFilter } from "./useSkillsCatalog";
import "./skills.css";

type SkillEntry = SkillCardProps & { kind: SkillCategory; isActive: boolean };

const FILTER_OPTIONS: ReadonlyArray<{ id: SkillsFilter; label: string }> = [
  { id: "all", label: "Все" },
  { id: "active", label: "Активные" },
  { id: "builtin", label: "Встроенные" },
  { id: "connectable", label: "Подключаемые" },
];

export function SkillsPage({
  active,
  onOpenInternet,
  onOpenDeepSeek,
  onOpenTavily,
  onRemindersChanged,
  onOpenCoding,
  onOpenCodingApi,
  onCodingAgentStatusChanged,
}: {
  active: boolean;
  onOpenInternet: () => void;
  onOpenDeepSeek: () => void;
  onOpenTavily?: () => void;
  onRemindersChanged?: (enabled: boolean) => void;
  onOpenCoding?: () => void;
  onOpenCodingApi?: () => void;
  onCodingAgentStatusChanged?: (status: BuiltinPluginStatus | null) => void;
}) {
  const {
    catalog, data, desktop, editor, externalSearch, quickActions,
    needsKey, searchNeedsKey, syncPending,
    saving, saveError, savingReminders, remindersError, savingSearch, searchError,
    activeById, activeCount, totalCount,
    refresh, saveEditor, saveReminders, saveExternalSearch, patchEditor, updatePlugin,
  } = useSkillsCatalog({ active, onRemindersChanged });

  const [codingAgentSaving, setCodingAgentSaving] = useState(false);
  const [codingAgentError, setCodingAgentError] = useState<string | null>(null);
  const [codingAgentUnavailable, setCodingAgentUnavailable] = useState(false);
  const [disableCodingAgentDialog, setDisableCodingAgentDialog] = useState(false);
  const [disableChoice, setDisableChoice] = useState<"wait" | "stop" | null>(null);
  const codingAgentSavingRef = useRef(false);
  const [filter, setFilter] = useState<SkillsFilter>("all");
  const [quickOpen, setQuickOpen] = useState(false);
  const pageRef = useRef<HTMLElement>(null);
  const gridRef = useRef<HTMLDivElement>(null);
  const refreshBtnRef = useRef<HTMLButtonElement>(null);
  const didMountFilterRef = useRef(false);

  useEffect(() => {
    if (!editor?.enabled) setQuickOpen(false);
  }, [editor?.enabled]);

  useEffect(() => {
    if (!active || !pageRef.current) return;
    const motion = animateStaggerCards(pageRef.current, ".skills-reveal", 24);
    return () => { motion?.revert(); };
  }, [active]);

  useLayoutEffect(() => {
    if (!didMountFilterRef.current) { didMountFilterRef.current = true; return; }
    if (!gridRef.current || isTestEnvironment()) return;
    const cards = Array.from(gridRef.current.children) as HTMLElement[];
    if (!cards.length) return;
    const reduced = prefersReducedMotion();
    const motion = animate(cards, {
      opacity: [0.55, 1],
      translateY: reduced ? 0 : [6, 0],
      duration: reduced ? 100 : 200,
      delay: reduced ? 0 : stagger(20),
      ease: "outQuad",
      onComplete: () => { cards.forEach(card => card.style.removeProperty("transform")); },
    });
    return () => { motion.revert(); };
  }, [filter]);

  useEffect(() => {
    const icon = refreshBtnRef.current?.querySelector("svg");
    if (!icon || catalog.phase !== "loading" || isTestEnvironment() || prefersReducedMotion()) return;
    const motion = animate(icon, { rotate: [0, 360], duration: 900, loop: true, ease: "linear" });
    return () => { motion.revert(); };
  }, [catalog.phase]);

  const editorStatus = !desktop ? "Только в приложении для Windows"
    : saving ? "Сохраняем…"
    : needsKey ? "Нужен ключ DeepSeek"
    : editor ? (editor.enabled ? "Подключён" : "Не подключён") : undefined;

  const externalSearchStatus = savingSearch ? "Сохраняем…"
    : searchNeedsKey ? "Нужен ключ Tavily"
    : externalSearch ? (
      externalSearch.provider === "tavily" ? "Tavily подключён"
      : externalSearch.provider === "free" ? "Активен" : "Не выбран"
    ) : undefined;

  const codingAgent = data?.plugins?.["coding-agent"];

  useEffect(() => {
    if (catalog.phase === "ready") onCodingAgentStatusChanged?.(codingAgent ?? null);
  }, [codingAgent, catalog.phase, onCodingAgentStatusChanged]);

  useEffect(() => {
    if (!active || !codingAgent?.disabling) return;
    let cancelled = false;
    let timer = 0;
    const poll = async () => {
      try {
        const next = await getSkills();
        if (cancelled) return;
        updatePlugin("coding-agent", next.plugins?.["coding-agent"]);
        if (next.plugins?.["coding-agent"]?.disabling) {
          timer = window.setTimeout(() => void poll(), 1200);
        } else {
          setDisableChoice(null);
        }
      } catch {
        if (!cancelled) timer = window.setTimeout(() => void poll(), 2500);
      }
    };
    timer = window.setTimeout(() => void poll(), 900);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [active, codingAgent?.disabling, updatePlugin]);

  async function changeCodingAgent(enabled: boolean, whenActive?: "wait" | "stop") {
    if (codingAgentSavingRef.current) return;
    codingAgentSavingRef.current = true;
    setCodingAgentSaving(true);
    setCodingAgentError(null);
    setCodingAgentUnavailable(false);
    try {
      const next = await setPluginEnabled("coding-agent", enabled, whenActive);
      updatePlugin("coding-agent", next);
      if (whenActive) setDisableCodingAgentDialog(false);
      setDisableChoice(whenActive ?? null);
    } catch (cause) {
      if (cause instanceof ApiError && cause.status === 409 && cause.code === "skill_busy" && !enabled && !whenActive) {
        setDisableCodingAgentDialog(true);
      } else {
        if (whenActive) setDisableCodingAgentDialog(false);
        setCodingAgentError(cause instanceof Error ? cause.message : "Не удалось изменить настройку Coding Agent.");
        setCodingAgentUnavailable(cause instanceof ApiError && cause.code === "skill_unavailable");
      }
    } finally {
      codingAgentSavingRef.current = false;
      setCodingAgentSaving(false);
    }
  }

  const cards: SkillEntry[] = [
    {
      id: "web_search", kind: "builtin", surface: 1,
      title: "Поиск DeepSeek",
      description: "DeepSeek ищет сведения и читает страницы во время ответа.",
      icon: IconInterfaceSearch,
      isActive: activeById.web_search,
      state: data?.web_search ? "active" : "idle",
      status: data ? (data.web_search ? "Включён" : "Выключен") : undefined,
      statusTone: data?.web_search ? "active" : undefined,
      actions: (
        <MaterialButton type="button" materialKey="skills.internet" className="skills-action" onClick={onOpenInternet}>
          <span>Настройки поиска</span>
          <IconInterfaceArrowUpRight size={16} aria-hidden="true" />
        </MaterialButton>
      ),
    },
    ...(codingAgent ? [{
      id: "coding_agent", kind: "builtin", surface: 1,
      title: "Coding Agent",
      description: "Выполняет задачи разработки в изолированной среде проекта.",
      icon: IconProgrammingScript2,
      isActive: activeById.coding_agent,
      state: codingAgent.enabled ? "active" : "idle",
      status: "Экспериментальный",
      statusTone: "warning",
      note: codingAgent.disabling
        ? disableChoice === "stop" ? "Останавливаем активную задачу перед отключением."
          : disableChoice === "wait" ? "Отключение начнётся после завершения задачи." : "Отключение выполняется."
        : codingAgent.enabled ? "Включён для этой установки Iris." : "Выключен по умолчанию.",
      error: codingAgentError && <div>
        <p className="skills-error" role="alert">{codingAgentError}</p>
        {codingAgentUnavailable && onOpenCodingApi && <MaterialButton type="button" materialKey="skills.coding.api"
          className="skills-action" onClick={onOpenCodingApi}>Настройки API</MaterialButton>}
      </div>,
      actions: <>
        {codingAgent.enabled && onOpenCoding && <MaterialButton type="button" materialKey="skills.coding.open"
          className="skills-action" disabled={codingAgentSaving} onClick={onOpenCoding}>Открыть задачи</MaterialButton>}
        <MaterialButton type="button" materialKey="skills.coding.toggle" className="skills-action"
          tone={codingAgent.enabled ? "graphite" : "accent"}
          disabled={codingAgentSaving || codingAgent.disabling}
          onClick={() => void changeCodingAgent(!codingAgent.enabled)}>
          {codingAgentSaving ? "Сохраняем…" : codingAgent.disabling ? "Отключается…" : codingAgent.enabled ? "Отключить" : "Включить"}
        </MaterialButton>
      </>,
    } satisfies SkillEntry] : []),
    {
      id: "reminders", kind: "connectable", surface: 2,
      title: "Напоминания",
      description: "Скажите Ирис, о чём и когда напомнить.",
      icon: IconInterfaceAlertAlarmBell2,
      isActive: activeById.reminders,
      state: data?.reminders ? "active" : "idle",
      status: savingReminders ? "Сохраняем…" : data
        ? (data.reminders ? "Подключены" : data.reminders_installed ? "Не подключены" : "Временно недоступны") : undefined,
      statusTone: data?.reminders && !savingReminders ? "active" : undefined,
      error: remindersError && <p className="skills-error" role="alert">Не удалось сохранить настройку. Попробуйте ещё раз.</p>,
      actions: data?.reminders_installed && (
        <MaterialButton type="button" materialKey="skills.reminders.connection" className="skills-action"
          tone={data.reminders ? "graphite" : "accent"} disabled={savingReminders}
          aria-label={data.reminders ? "Отключить напоминания" : "Подключить напоминания"}
          onClick={() => void saveReminders()}>
          {data.reminders ? "Отключить" : "Подключить"}
        </MaterialButton>
      ),
    },
    {
      id: "text_editor", kind: "connectable", surface: 3,
      title: "Редактор текста",
      description: "Исправляет, сокращает и переводит выделенный или вставленный текст.",
      note: desktop ? "Действия у аватара отправляют выбранный текст в DeepSeek. Если выделение недоступно, кнопка берёт текст из буфера обмена." : undefined,
      icon: IconInterfaceEditQuill,
      isActive: activeById.text_editor,
      state: needsKey ? "warning" : desktop && editor?.enabled ? "active" : "idle",
      status: editorStatus,
      statusTone: saving ? undefined : needsKey ? "warning" : desktop && editor?.enabled ? "active" : undefined,
      error: saveError ? <p className="skills-error" role="alert">Не удалось сохранить настройку. Попробуйте ещё раз.</p>
        : syncPending ? <p className="skills-error" role="alert">Настройка сохранена. Не удалось обновить настольный интерфейс.</p> : undefined,
      actions: (needsKey && !syncPending) || (desktop && editor && (syncPending || editor.enabled || !needsKey)) ? <>
        {needsKey && !syncPending && (
          <MaterialButton type="button" materialKey="skills.editor.key" className="skills-action"
            disabled={saving} onClick={onOpenDeepSeek}>
            <IconInterfaceKey size={16} aria-hidden="true" />
            <span>Настроить ключ</span>
          </MaterialButton>
        )}
        {desktop && editor && (syncPending || editor.enabled || !needsKey) && (
          <MaterialButton type="button" materialKey="skills.editor.connection" className="skills-action"
            tone={editor.enabled || syncPending ? "graphite" : "accent"} disabled={saving}
            onClick={() => void saveEditor(() => toggleEditor(!editor.enabled))}>
            {syncPending ? "Повторить обновление" : editor.enabled ? "Отключить" : "Подключить"}
          </MaterialButton>
        )}
      </> : undefined,
      disclosure: desktop && editor?.enabled ? {
        materialKey: "skills.editor.quick",
        label: "Кнопки у аватара",
        open: quickOpen,
        onToggle: () => setQuickOpen(value => !value),
        content: (
          <fieldset className="skills-quick-actions" aria-labelledby="skills-quick-legend" disabled={saving || syncPending}>
            <span id="skills-quick-legend" className="skills-quick-legend">Показывать в панели инструментов</span>
            <div className="skills-quick-grid">
              {QUICK_ACTION_ORDER.map(action => {
                const { icon: Glyph, label } = QUICK_ACTIONS[action];
                const checked = (quickActions ?? DEFAULT_QUICK_ACTIONS).includes(action);
                const locked = checked && quickActions.length === 1;
                return (
                  <label key={action} className={`skills-quick-row${checked ? " is-checked" : ""}${locked ? " is-locked" : ""}`}>
                    <span className="skills-quick-row-main">
                      <span className="skills-quick-icon" aria-hidden="true">
                        <Glyph size={16} />
                      </span>
                      <span className="skills-quick-label">{label}</span>
                    </span>
                    <AppCheckbox
                      checked={checked}
                      disabled={locked}
                      aria-label={label}
                      onChange={event => {
                        const next = event.target.checked ? [...quickActions, action] : quickActions.filter(item => item !== action);
                        void saveEditor(() => patchEditor({ quick_actions: QUICK_ACTION_ORDER.filter(item => next.includes(item)) }));
                      }}
                    />
                  </label>
                );
              })}
            </div>
          </fieldset>
        ),
      } : undefined,
    },
    {
      id: "external_web_search", kind: "connectable", surface: 4,
      title: "Внешний веб-поиск",
      description: "Добавляет веб-поиск для моделей без встроенного поиска.",
      note: searchNeedsKey ? "Добавьте ключ Tavily или выберите открытые источники." : undefined,
      icon: IconTravelMapEarth1,
      isActive: activeById.external_web_search,
      state: searchNeedsKey ? "warning" : externalSearch && externalSearch.provider !== "off" ? "active" : "idle",
      status: externalSearchStatus,
      statusTone: savingSearch ? undefined : searchNeedsKey ? "warning" : externalSearch && externalSearch.provider !== "off" ? "active" : undefined,
      config: externalSearch && (
        <label className="skills-field" htmlFor="external-search-provider">
          <span className="skills-field-label">Источник внешнего поиска</span>
          <CustomSelect id="external-search-provider" value={externalSearch.provider} disabled={savingSearch}
            onChange={event => void saveExternalSearch(event.target.value as ExternalSearchProvider)}>
            <option value="off">Отключён</option>
            <option value="free">Открытые источники</option>
            <option value="tavily">Tavily</option>
          </CustomSelect>
        </label>
      ),
      error: searchError && <p className="skills-error" role="alert">Не удалось сохранить источник. Попробуйте ещё раз.</p>,
      actions: searchNeedsKey && onOpenTavily && (
        <MaterialButton type="button" materialKey="skills.external-search.key" className="skills-action" onClick={onOpenTavily}>
          <IconInterfaceKey size={16} aria-hidden="true" />
          <span>Настроить ключ Tavily</span>
        </MaterialButton>
      ),
    },
  ];

  const visibleCards = cards.filter(card => {
    if (filter === "active") return card.isActive;
    if (filter === "builtin" || filter === "connectable") return card.kind === filter;
    return true;
  });

  return (
    <section ref={pageRef} className="panel skills-page" aria-label="Навыки Ирис">
      <div className="skills-layout">
        <div className="skills-toolbar skills-reveal">
          <SlidingSegments className="skills-filter-segments" value={filter} aria-label="Фильтр навыков">
            {FILTER_OPTIONS.map(({ id, label }) => (
              <MaterialButton key={id} appearance="plain" materialKey={`skills.filter.${id}`} type="button"
                className={filter === id ? "is-active" : ""} aria-pressed={filter === id} onClick={() => setFilter(id)}>
                <span>{label}</span>
                {id === "active" && catalog.phase === "ready" && (
                  <span className="skills-filter-count" data-i18n-skip>{activeCount}</span>
                )}
              </MaterialButton>
            ))}
          </SlidingSegments>
          <div className="skills-toolbar-meta">
            {catalog.phase === "loading" && (
              <div className="skills-loading-inline" role="status">
                <LoadingRing className="is-inline skills-loading-ring" label="Проверяем доступность навыков…" />
                <span>Проверяем доступность навыков…</span>
              </div>
            )}
            {catalog.phase === "ready" && (
              <span className="skills-count-caption">
                <strong data-testid="skills-active-count" data-i18n-skip>{activeCount} из {totalCount}</strong>{" "}
                <span>активно</span>
              </span>
            )}
            <MaterialButton ref={refreshBtnRef} type="button" materialKey="skills.refresh-header" appearance="quiet"
              className="icon-button skills-refresh-btn" aria-label="Обновить список навыков"
              title="Обновить список навыков" disabled={catalog.phase === "loading"} onClick={refresh}>
              <IconInterfaceRefresh size={18} aria-hidden="true" />
            </MaterialButton>
          </div>
        </div>

        <p className="skills-intro-line skills-reveal">
          В разговоре Ирис сама выбирает подходящий навык. Дополнительные возможности можно подключить здесь.
        </p>

        {catalog.phase === "failed" && (
          <div className="skills-error-banner skills-reveal">
            <div className="skills-error-banner-copy">
              <IconInterfaceAlertTriangle size={18} aria-hidden="true" />
              <p role="alert">Не удалось проверить доступность навыков.</p>
            </div>
            <MaterialButton type="button" materialKey="skills.refresh" className="skills-action" onClick={refresh}>
              Повторить
            </MaterialButton>
          </div>
        )}

        {visibleCards.length > 0 ? (
          <div className="skills-grid" ref={gridRef}>
            {visibleCards.map(({ kind: _kind, isActive: _isActive, ...cardProps }) => (
              <SkillCard key={cardProps.id} {...cardProps} />
            ))}
          </div>
        ) : (
          <div className="skills-empty skills-reveal">
            <span className="skills-empty-icon" aria-hidden="true"><IconProgrammingModulePuzzle2 size={24} /></span>
            <div className="skills-empty-copy">
              <h2>Сейчас нет активных навыков</h2>
              <p>Включите поиск или подключите нужные возможности, чтобы Ирис могла использовать их в разговоре.</p>
            </div>
            <MaterialButton type="button" materialKey="skills.filter.reset" className="skills-action" onClick={() => setFilter("all")}>
              Показать все навыки
            </MaterialButton>
          </div>
        )}
      </div>
      <AppDialog open={disableCodingAgentDialog} title="Отключить Coding Agent?"
        description="Сейчас выполняется задача. Выберите, дождаться её завершения или остановить задачу и отключить навык."
        onClose={() => setDisableCodingAgentDialog(false)} variant="warning">
        <div className="dialog-actions">
          <MaterialButton type="button" materialKey="skills.coding.wait" className="secondary"
            onClick={() => void changeCodingAgent(false, "wait")}>Дождаться завершения</MaterialButton>
          <MaterialButton type="button" materialKey="skills.coding.stop" className="danger-button"
            onClick={() => void changeCodingAgent(false, "stop")}>Остановить задачу</MaterialButton>
          <MaterialButton type="button" materialKey="skills.coding.cancel" className="secondary"
            onClick={() => setDisableCodingAgentDialog(false)}>Отмена</MaterialButton>
        </div>
      </AppDialog>
    </section>
  );
}
