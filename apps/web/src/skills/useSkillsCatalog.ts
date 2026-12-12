import { useCallback, useEffect, useRef, useState } from "react";
import { emit } from "@tauri-apps/api/event";
import { isDesktopApp } from "../desktop";
import {
  closeEditor,
  configureExternalSearch,
  EDITOR_SETTING_EVENT,
  getSkills,
  patchEditor,
  syncEditor,
  toggleReminders,
  type BuiltinPluginStatus,
  type EditorAvailability,
  type ExternalSearchProvider,
  type SkillsCatalog,
} from "./api";
import { DEFAULT_QUICK_ACTIONS } from "./quickActions";

export type SkillId = "web_search" | "reminders" | "text_editor" | "external_web_search" | "coding_agent";
export type SkillCategory = "builtin" | "connectable";
export type SkillsFilter = "all" | "active" | "builtin" | "connectable";
export type CatalogState = { phase: "loading" | "failed" } | { phase: "ready"; data: SkillsCatalog };

export function useSkillsCatalog({
  active,
  onRemindersChanged,
}: {
  active: boolean;
  onRemindersChanged?: (enabled: boolean) => void;
}) {
  const [catalog, setCatalog] = useState<CatalogState>({ phase: "loading" });
  const [attempt, setAttempt] = useState(0);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState(false);
  const [syncError, setSyncError] = useState<EditorAvailability | null>(null);
  const savingRef = useRef(false);
  const [savingReminders, setSavingReminders] = useState(false);
  const [remindersError, setRemindersError] = useState(false);
  const savingRemindersRef = useRef(false);
  const [savingSearch, setSavingSearch] = useState(false);
  const [searchError, setSearchError] = useState(false);
  const savingSearchRef = useRef(false);
  const desktop = isDesktopApp();

  useEffect(() => {
    if (!active || savingRef.current || savingSearchRef.current) return;
    const controller = new AbortController();
    setCatalog({ phase: "loading" });
    void getSkills(controller.signal).then(
      (data) => {
        if (!controller.signal.aborted) setCatalog({ phase: "ready", data });
      },
      () => {
        if (!controller.signal.aborted) setCatalog({ phase: "failed" });
      },
    );
    return () => controller.abort();
  }, [active, attempt]);

  const refresh = useCallback(() => {
    setAttempt((value) => value + 1);
  }, []);

  const data = catalog.phase === "ready" ? catalog.data : null;
  const editor = data?.text_editor;
  const externalSearch = data?.external_web_search;
  const searchNeedsKey = externalSearch?.provider === "tavily" && !externalSearch.tavily_configured;
  const quickActions = editor?.quick_actions ?? DEFAULT_QUICK_ACTIONS;
  const needsKey = desktop && editor?.model_available === false;
  const syncPending =
    syncError !== null &&
    editor?.revision === syncError.revision &&
    editor.enabled === syncError.enabled;

  const saveEditor = useCallback(
    async (save: () => Promise<EditorAvailability>) => {
      if (!editor || savingRef.current) return;
      savingRef.current = true;
      setSaving(true);
      setSaveError(false);
      try {
        const next = syncPending ? editor : await save();
        setCatalog((current) =>
          current.phase === "ready"
            ? { phase: "ready", data: { ...current.data, text_editor: next } }
            : current,
        );
        const update = await Promise.allSettled([
          emit(EDITOR_SETTING_EVENT, next),
          ...(syncPending || next.enabled !== editor.enabled ? [syncEditor()] : []),
          ...(!next.enabled ? [closeEditor(null)] : []),
        ]);
        setSyncError(update.some((result) => result.status === "rejected") ? next : null);
      } catch {
        setSaveError(true);
      } finally {
        savingRef.current = false;
        setSaving(false);
      }
    },
    [editor, syncPending],
  );

  const saveReminders = useCallback(async () => {
    if (!data?.reminders_installed || savingRemindersRef.current) return;
    savingRemindersRef.current = true;
    setSavingReminders(true);
    setRemindersError(false);
    try {
      const { enabled } = await toggleReminders(!data.reminders);
      setCatalog((current) =>
        current.phase === "ready"
          ? { phase: "ready", data: { ...current.data, reminders: enabled } }
          : current,
      );
      onRemindersChanged?.(enabled);
    } catch {
      setRemindersError(true);
    } finally {
      savingRemindersRef.current = false;
      setSavingReminders(false);
    }
  }, [data, onRemindersChanged]);

  const saveExternalSearch = useCallback(
    async (provider: ExternalSearchProvider) => {
      if (!externalSearch || externalSearch.provider === provider || savingSearchRef.current) return;
      savingSearchRef.current = true;
      setSavingSearch(true);
      setSearchError(false);
      try {
        const next = await configureExternalSearch(provider);
        setCatalog((current) =>
          current.phase === "ready"
            ? { phase: "ready", data: { ...current.data, external_web_search: next } }
            : current,
        );
      } catch {
        setSearchError(true);
      } finally {
        savingSearchRef.current = false;
        setSavingSearch(false);
      }
    },
    [externalSearch],
  );

  const activeById: Record<SkillId, boolean> = {
    web_search: Boolean(data?.web_search),
    reminders: Boolean(data?.reminders),
    text_editor: Boolean(desktop && editor?.enabled && !needsKey),
    external_web_search: Boolean(externalSearch && externalSearch.provider !== "off"),
    coding_agent: Boolean(data?.plugins?.["coding-agent"]?.enabled),
  };

  const totalCount = data?.plugins?.["coding-agent"] ? 5 : 4;
  const activeCount = Object.values(activeById).filter(Boolean).length;

  const updatePlugin = useCallback((id: string, plugin?: BuiltinPluginStatus) => {
    setCatalog(current => {
      if (current.phase !== "ready") return current;
      const plugins = { ...current.data.plugins };
      if (plugin) plugins[id] = plugin;
      else delete plugins[id];
      return { phase: "ready", data: { ...current.data, plugins } };
    });
  }, []);

  return {
    catalog,
    data,
    desktop,
    editor,
    externalSearch,
    quickActions,
    needsKey,
    searchNeedsKey,
    syncPending,
    saving,
    saveError,
    savingReminders,
    remindersError,
    savingSearch,
    searchError,
    activeById,
    activeCount,
    totalCount,
    refresh,
    saveEditor,
    saveReminders,
    saveExternalSearch,
    patchEditor,
    updatePlugin,
  };
}
