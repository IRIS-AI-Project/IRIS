import type { SettingsSection, SettingsNavigationRequest } from "./settings/registry";
import { MaterialButton } from "./components/MaterialButton";
import { CorpusSurface } from "./components/CorpusSurface";
import { DOCUMENT_CHANGED } from "./desktop-avatar-bridge";
import { REMINDERS_CHANGED } from "./reminder-events";
import { IconInterfaceHome2, IconMailChatBubbleTextSquare, IconInterfaceTimeStopWatchCircle, IconComputerRobotCyborg1, IconInterfacePageControllerSettings, IconProgrammingModulePuzzle2, IconInterfaceCursorArrow2 } from "./CustomIcons";
import { lazy, memo, startTransition, Suspense, use, useCallback, useEffect, useMemo, useRef, useState, type ComponentProps, type ComponentType } from "react";
import { FigmaSettingsIcon } from "./FigmaIcons";
import { getAvatarStatus, getAvatarOverlay, getEvents, getConversationSession, getModels, getSettings, getStatus, getReadiness, isDesktopManaged, resetConversationSession, WS_EVENTS_URL, type ConversationBoundaryReason } from "./api";
import { EDITOR_SETTING_EVENT, getSkills, syncEditor, type BuiltinPluginStatus } from "./skills/api";
import type { BackendEvent, AvatarStatusResponse, AvatarOverlaySettings, ManagedModel, PublicSettings, ReadinessResponse, StatusResponse, TimelineJournalItem, InterfaceLocale } from "./types";
import { LoadingRing } from "./components/LoadingRing";
import { WorkspaceView } from "./components/WorkspaceView";
import { OverviewPage } from "./overview";
import { acknowledgeChangelog, CHANGELOG_NOTICE_ID, watchChangelogNotice } from "./changelog/notice";
import { useShortcutCommands } from "./shortcuts";
import type { SearchFocus } from "./search-navigation";
import { ReminderDelivery } from "./components/ReminderDelivery";
import { configureAvatarPlacement, confirmMainHide, getAvatarHostStatus, getDesktopRuntime, initialCoreStatus, isDesktopApp, listenForAppCloseRequest, listenForAvatarStatus, listenForAvatarVisibility, listenForCoreStatus, listenForPrepareHide, restartDesktopCore, importDesktopBackup, restoreDesktopBackup, restartAvatar, setDesktopInterfaceLocale, startGracefulShutdown, type CoreStatus, type AvatarHostStatus, openQaStudioWindow, closeQaStudioWindow, isQaStudioWindowOpen, listenForQaStudioState } from "./desktop";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { StartupScreen } from "./components/StartupScreen";
import { getStartupProgress, getStartupStage, voiceDownloadStatus } from "./startup";
import { useIndicatorAnimations } from "./animations/indicators";
import { WindowChrome } from "./components/WindowChrome";
import { AppDialog } from "./components/AppDialog";
import { RetrievalNotifications } from "./retrievalNotifications";
import { NotificationHost } from "./components/NotificationHost";
import { notify, notifyBackendEvent } from "./notifications";
import { useVoicePreparation } from "./voice-preparation";
import { useGameModeStatus } from "./game-mode";
import { initialInterfaceLocale, INTERFACE_LOCALE_CHANGED_EVENT, setInterfaceLocalePreference, useInterfaceLocale } from "./i18n";
import { animateButtonPress, animateTabSwitch, useInterfaceMotion, useDrawerMotion, usePresence } from "./animations";


const AvatarDevStudioStandalonePage = lazy(() => import("./components/AvatarDevPanel").then(module => ({ default: module.AvatarDevStudioStandalonePage })));
const Avatar2DPreviewPage = lazy(() => import("./components/Avatar2DPreview").then(module => ({ default: module.Avatar2DPreview })));
const ProgramsDialog = lazy(() => import("./components/ProgramsDialog").then(module => ({ default: module.ProgramsDialog })));
const DesktopAvatarPage = lazy(() => import("./components/DesktopAvatar").then(module => ({ default: module.DesktopAvatar })));
const TextEditorPage = lazy(() => import("./skills/TextEditorWindow").then(module => ({ default: module.TextEditorWindow })));

function workspaceRoute<Props extends object>(load: () => Promise<ComponentType<Props>>) {
  let page: ComponentType<Props> | undefined;
  let pending: Promise<ComponentType<Props>> | undefined;
  const preload = () => {
    if (page) return undefined;
    return pending ??= load().then(component => {
      page = memo(component);
      return page;
    });
  };
  function Route(props: Props) {
    const Page = page ?? use(preload()!);
    return <Page {...props} />;
  }
  return { Route, preload };
}

const routes = {
  chat: workspaceRoute(() => import("./pages/chat").then(module => module.ChatPage)),
  journal: workspaceRoute<NonNullable<ComponentProps<typeof import("./journal").JournalPage>>>(() => import("./journal").then(module => module.JournalPage)),
  memory: workspaceRoute(() => import("./memory").then(module => module.MemoryPage)),
  state: workspaceRoute(() => import("./state").then(module => module.StatePage)),
  skills: workspaceRoute(() => import("./skills/SkillsPage").then(module => module.SkillsPage)),
  coding: workspaceRoute(() => import("./coding").then(module => module.CodingAgentPage)),
  settings: workspaceRoute(() => import("./settings/SettingsPage").then(module => module.SettingsPage)),
};
type AppView = "overview" | keyof typeof routes;
const { chat: { Route: ChatPage }, journal: { Route: JournalPage }, memory: { Route: MemoryPage },
  state: { Route: StatePage }, skills: { Route: SkillsPage }, coding: { Route: CodingAgentPage },
  settings: { Route: SettingsPage } } = routes;
const LazyInstallerPreview = lazy(() => import("./installer/InstallerPreviewApp").then(module => ({ default: module.InstallerPreviewApp })));
const GlobalSearch = lazy(() => import("./components/GlobalSearch").then(({ GlobalSearch }) => ({ default: GlobalSearch })));
const ChangelogDialog = lazy(() => import("./components/Changelog").then(({ ChangelogDialog }) => ({ default: ChangelogDialog })));
const FirstConversationSetup = lazy(() => import("./components/FirstConversationSetup").then(({ FirstConversationSetup }) => ({ default: FirstConversationSetup })));

function preloadView(view: AppView) {
  if (view !== "overview") return routes[view].preload();
}

const WORKSPACE_PRELOAD_ORDER = ["journal", "memory", "state", "chat", "skills", "settings"] as const;

function preloadWorkspace() {
  const views = WORKSPACE_PRELOAD_ORDER.values();
  let stopped = false;
  let cancelIdle = () => {};
  const schedule = () => {
    if (stopped || document.hidden) return;
    const { value, done } = views.next();
    if (done) return;
    const load = () => {
      const request = preloadView(value);
      if (request) void request.then(schedule, schedule);
      else schedule();
    };
    if (typeof window.requestIdleCallback === "function") {
      const id = window.requestIdleCallback(load);
      cancelIdle = () => window.cancelIdleCallback(id);
    } else {
      const id = window.setTimeout(load, 60);
      cancelIdle = () => window.clearTimeout(id);
    }
  };
  const timer = window.setTimeout(schedule, 250);
  return () => { stopped = true; window.clearTimeout(timer); cancelIdle(); };
}

const SIDEBAR_COLLAPSED_STORAGE_KEY = "iris.sidebar.collapsed";
function dedupeEvents(events: BackendEvent[]): BackendEvent[] {
  const map = new Map<string, BackendEvent>();
  for (const event of events) {
    map.set(event.id, event);
  }
  return Array.from(map.values()).slice(-300);
}

function reuseSnapshot<T>(current: T, next: T): T {
  return JSON.stringify(current) === JSON.stringify(next) ? current : next;
}

function isQaStudioWindow(): boolean {
  if (typeof window === "undefined") return false;
  if ((window as unknown as { __IRIS_VIEW__?: string }).__IRIS_VIEW__ === "qa-studio") {
    return true;
  }
  if (isDesktopApp()) {
    try {
      if (getCurrentWindow().label === "qa_studio") {
        return true;
      }
    } catch {
      // Ignore
    }
  }
  try {
    if (window.location) {
      const params = new URLSearchParams(window.location.search);
      if (params.get("view") === "qa-studio" || window.location.hash === "#qa-studio") {
        return true;
      }
    }
  } catch {
    // Ignore
  }
  return false;
}

export default function App() {
  useIndicatorAnimations();
  if (typeof window !== "undefined") {
    const params = new URLSearchParams(window.location.search);
    if (params.get("view") === "installer" || params.get("installer") === "1") {
      return (
        <Suspense fallback={<p role="status">Загрузка установщика…</p>}>
          <LazyInstallerPreview />
        </Suspense>
      );
    }
    if (params.get("view") === "avatar-2d-preview") {
      return (
        <Suspense fallback={<p role="status">Загрузка превью 2D-аватара…</p>}>
          <Avatar2DPreviewPage />
        </Suspense>
      );
    }
  }
  if ((window as unknown as { __IRIS_VIEW__?: string }).__IRIS_VIEW__ === "desktop-avatar") {
    return <Suspense fallback={null}><DesktopAvatarPage /></Suspense>;
  }
  if ((window as unknown as { __IRIS_VIEW__?: string }).__IRIS_VIEW__ === "text-editor") {
    return <Suspense fallback={<p role="status">Открываю редактор…</p>}><TextEditorPage /></Suspense>;
  }
  if (isQaStudioWindow()) {
    return <Suspense fallback={<p role="status">Загрузка студии…</p>}><AvatarDevStudioStandalonePage /></Suspense>;
  }
  return <MainApp />;
}

function MainApp() {
  useEffect(() => {
    if (!isDesktopApp()) return;
    const listener = import("@tauri-apps/api/event").then(({ listen }) =>
      listen("desktop-avatar-open-chat", () => switchView("chat")));
    return () => { void listener.then(stop => stop()); };
  }, []);
  const [recoveryBackup, setRecoveryBackup] = useState<string | null>(null);
  const [recoveryBusy, setRecoveryBusy] = useState(false);
  const [recoveryError, setRecoveryError] = useState<string | null>(null);
  const desktopManaged = isDesktopManaged();
  const gameMode = useGameModeStatus();
  const [coreStatus, setCoreStatus] = useState<CoreStatus>(initialCoreStatus);
  const [coreError, setCoreError] = useState<string | null>(window.__NEUROASIST_DESKTOP_CONFIG__?.coreError ?? null);
  const [showStartup, setShowStartup] = useState(desktopManaged);
  const [startupRevealRequested, setStartupRevealRequested] = useState(false);
  const [avatarHostStatus, setAvatarHostStatus] = useState<AvatarHostStatus | null>(null);
  const avatarHostRevision = useRef(0);
  const [isClosing, setIsClosing] = useState(false);
  const [retryingCore, setRetryingCore] = useState(false);
  const [startupAttempt, setStartupAttempt] = useState(0);
  const appShellRef = useRef<HTMLDivElement>(null);
  const readinessEpoch = useRef(0);
  const readinessRequest = useRef(0);
  const appliedReadinessRequest = useRef(0);
  const [activeView, setActiveView] = useState<AppView>("overview");
  const [navigationView, setNavigationView] = useState<AppView>("overview");
  const navigationRevision = useRef(0);
  const codingAgentEnabledRef = useRef(false);
  const [codingAgentAccessible, setCodingAgentAccessible] = useState(false);
  const [codingAgentDisabling, setCodingAgentDisabling] = useState(false);
  const rememberCodingAgentStatus = useCallback((status: BuiltinPluginStatus | null) => {
    const accessible = Boolean(status?.enabled || status?.disabling);
    codingAgentEnabledRef.current = accessible;
    setCodingAgentAccessible(accessible);
    setCodingAgentDisabling(Boolean(status?.disabling));
  }, []);
  useEffect(() => {
    let current = true;
    void getSkills().then(catalog => {
      if (current) rememberCodingAgentStatus(catalog.plugins?.["coding-agent"] ?? null);
    }).catch(() => {
      if (current) rememberCodingAgentStatus(null);
    });
    return () => { current = false; };
  }, [rememberCodingAgentStatus]);
  useEffect(() => {
    if (!codingAgentDisabling || activeView === "skills") return;
    let cancelled = false;
    let timer = 0;
    const poll = async () => {
      try {
        const catalog = await getSkills();
        if (cancelled) return;
        const status = catalog.plugins?.["coding-agent"] ?? null;
        rememberCodingAgentStatus(status);
        if (status?.disabling) timer = window.setTimeout(() => void poll(), 1200);
      } catch {
        if (!cancelled) timer = window.setTimeout(() => void poll(), 2500);
      }
    };
    timer = window.setTimeout(() => void poll(), 900);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [activeView, codingAgentDisabling, rememberCodingAgentStatus]);
  useInterfaceMotion(appShellRef, activeView, !showStartup);
  useEffect(() => {
    if (!showStartup) return preloadWorkspace();
  }, [showStartup]);
  const [programsDialog, setProgramsDialog] = useState<"open" | "closed">();
  const [programsRequest, setProgramsRequest] = useState<{ query: string; revision: number }>();
  const programsRevision = useRef(0);
  const [searchDialog, setSearchDialog] = useState<"open" | "closed">();
  const [changelogDialog, setChangelogDialog] = useState<"open" | "closed">();
  const handleOpenSearch = useCallback(() => setSearchDialog("open"), []);
  const handleOpenChangelog = useCallback(() => {
    setSearchDialog(current => current === "open" ? "closed" : current);
    setChangelogDialog("open");
  }, []);
  const globalSearchOpen = searchDialog === "open";
  useEffect(() => {
    if (!isDesktopApp() || showStartup) return;
    let active = true;
    const subscription = Promise.all([import("@tauri-apps/api/event"), import("@tauri-apps/api/core")])
      .then(async ([{ listen }, { invoke }]) => {
        let taking = false;
        let pending = false;
        const take = async () => {
          if (!active) return;
          if (taking) { pending = true; return; }
          taking = true;
          try {
            do {
              pending = false;
              const query = await invoke<string | null>("take_programs_request").catch(() => null);
              if (typeof query === "string" && active) {
                setSearchDialog("closed");
                setProgramsRequest({ query, revision: ++programsRevision.current });
                setProgramsDialog("open");
              }
            } while (pending && active);
          } finally {
            taking = false;
          }
        };
        const stop = await listen("iris-open-programs", take);
        await take();
        return stop;
      });
    return () => { active = false; void subscription.then(stop => stop()); };
  }, [showStartup]);
  const changelogOpen = changelogDialog === "open";
  const [historyFocus, setHistoryFocus] = useState<SearchFocus>();
  const [historyEpisodeRequest, setHistoryEpisodeRequest] = useState<{ episode: TimelineJournalItem; requestId: string }>();
  const [memoryFocus, setMemoryFocus] = useState<SearchFocus>();
  const [visitedViews, setVisitedViews] = useState<Set<AppView>>(() => new Set<AppView>());
  const [settingsNavigationRequest, setSettingsNavigationRequest] = useState<SettingsNavigationRequest>();
  const [navigationOpen, setNavigationOpen] = useState(false);
  const navigationOpenRef = useRef(navigationOpen);
  navigationOpenRef.current = navigationOpen;
  const closeNavigation = useCallback(() => {
    if (!navigationOpenRef.current) return;
    setNavigationOpen(false);
    window.setTimeout(() => menuToggleRef.current?.focus(), 0);
  }, []);
  const switchView = useCallback((view: AppView) => {
    const targetView = view === "coding" && !codingAgentEnabledRef.current ? "skills" : view;
    const revision = ++navigationRevision.current;
    setNavigationView(targetView);
    closeNavigation();
    const activate = () => {
      if (revision !== navigationRevision.current) return;
      startTransition(() => {
        setVisitedViews(previous => previous.has(targetView) ? previous : new Set([...previous, targetView]));
        setActiveView(targetView);
      });
    };
    const loading = preloadView(targetView);
    if (loading) void loading.then(activate, activate);
    else activate();
  }, [closeNavigation]);
  useEffect(() => {
    if (!codingAgentAccessible && (activeView === "coding" || navigationView === "coding")) {
      switchView("skills");
    }
  }, [activeView, codingAgentAccessible, navigationView, switchView]);
  const openChat = useCallback(() => switchView("chat"), [switchView]);
  const openMemory = useCallback(() => switchView("memory"), [switchView]);
  const openSettings = useCallback(() => switchView("settings"), [switchView]);
  const openHistory = useCallback((episode?: TimelineJournalItem) => {
    if (episode) {
      setHistoryFocus(undefined);
      setHistoryEpisodeRequest({ episode, requestId: crypto.randomUUID() });
    }
    switchView("journal");
  }, [switchView]);
  const openHistorySource = useCallback((id: string) => {
    setHistoryFocus({ id, query: "", requestId: crypto.randomUUID() });
    switchView("journal");
  }, [switchView]);
  const openSettingsSection = useCallback((section: SettingsSection, focusId?: string) => {
    setSettingsNavigationRequest({ section, focusId: focusId ?? `settings-${section}`, id: Date.now() });
    switchView("settings");
  }, [switchView]);
  const openPlans = useCallback(() => {
    setMemoryFocus({ id: "", section: "commitments", query: "", requestId: crypto.randomUUID() });
    switchView("memory");
  }, [switchView]);
  const toggleSidebar = useCallback(() => setSidebarCollapsed(value => !value), []);
  const navigationScrim = usePresence<HTMLButtonElement>(navigationOpen, 0);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(() => {
    try {
      return window.localStorage.getItem(SIDEBAR_COLLAPSED_STORAGE_KEY) === "true";
    } catch {
      return false;
    }
  });
  const menuToggleRef = useRef<HTMLButtonElement>(null);
  const backgroundConversationRef = useRef<HTMLDivElement>(null);
  const settingsDraftRef = useRef(false);
  const [hasSettingsDraft, setHasSettingsDraft] = useState(false);
  const [confirmDiscardSettings, setConfirmDiscardSettings] = useState(false);
  const handleSettingsDraft = useCallback((dirty: boolean) => {
    settingsDraftRef.current = dirty;
    setHasSettingsDraft(dirty);
  }, []);
  useEffect(() => {
    if (!hasSettingsDraft) return;
    const preventLoss = (event: BeforeUnloadEvent) => { event.preventDefault(); event.returnValue = ""; };
    window.addEventListener("beforeunload", preventLoss);
    return () => window.removeEventListener("beforeunload", preventLoss);
  }, [hasSettingsDraft]);

  const handleAppClose = useCallback(() => {
    if (settingsDraftRef.current) { setConfirmDiscardSettings(true); return; }
    setIsClosing(true);
  }, []);

  const handleHideToTray = useCallback(() => {
    if (isDesktopApp()) {
      void getCurrentWindow().close();
      return;
    }
    handleAppClose();
  }, [handleAppClose]);

  useEffect(() => {
    if (isClosing) void startGracefulShutdown();
  }, [isClosing]);

  useEffect(() => {
    let stop: (() => void) | undefined;
    void listenForAppCloseRequest(() => {
      handleAppClose();
    }).then((unlisten) => {
      stop = unlisten;
    });
    return () => stop?.();
  }, [handleAppClose]);

  useEffect(() => {
    const stop = listenForPrepareHide(id => {
      // Ignore settings fields and partial live transcripts. Only the chat
      // composer can hand off typed text to another instance of this window.
      const composer = document.querySelector<HTMLTextAreaElement>("textarea[data-iris-composer]");
      const draft = composer?.value ? { composerDraft: composer.value, sessionId: composer.dataset.irisComposer } : null;
      return confirmMainHide(id, draft, settingsDraftRef.current);
    });
    return () => { void stop.then(unlisten => unlisten()); };
  }, []);
  const [status, setStatus] = useState<StatusResponse | null>(null);
  const [readiness, setReadiness] = useState<ReadinessResponse | null>(null);
  const [readinessUnavailable, setReadinessUnavailable] = useState(false);
  const [avatarStatus, setAvatarStatus] = useState<AvatarStatusResponse | null>(null);
  const [avatarOverlay, setAvatarOverlay] = useState<AvatarOverlaySettings | null>(null);
  const [settings, setSettings] = useState<PublicSettings | null>(null);
  const [setupDialog, setSetupDialog] = useState<"open" | "closed">();
  const setupOpen = setupDialog === "open";
  useEffect(() => {
    if (!showStartup && !setupOpen) return watchChangelogNotice();
  }, [showStartup, setupOpen]);
  useEffect(() => {
    window.addEventListener("iris-open-changelog", handleOpenChangelog);
    return () => window.removeEventListener("iris-open-changelog", handleOpenChangelog);
  }, [handleOpenChangelog]);
  useEffect(() => {
    if (!changelogOpen) return;
    acknowledgeChangelog();
    notify.dismiss(CHANGELOG_NOTICE_ID);
  }, [changelogOpen]);
  const retrievalNotifications = useRef(new RetrievalNotifications());
  useEffect(() => {
    retrievalNotifications.current.setEnabled(settings?.web_search_notifications_enabled ?? false);
  }, [settings?.web_search_notifications_enabled]);
  useEffect(() => () => retrievalNotifications.current.disconnect(), []);
  const [qaStudioOpen, setQaStudioOpen] = useState(false);

  useEffect(() => {
    void isQaStudioWindowOpen().then((open) => {
      setQaStudioOpen(open);
    });
    let stop: (() => void) | undefined;
    void listenForQaStudioState((open) => {
      setQaStudioOpen(open);
    }).then((unlisten) => {
      stop = unlisten;
    });
    return () => stop?.();
  }, []);

  const handleToggleQaStudio = useCallback(async (open: boolean) => {
    setQaStudioOpen(open);
    try {
      if (open) {
        await openQaStudioWindow();
      } else {
        await closeQaStudioWindow();
      }
    } catch (err) {
      console.error("Failed to toggle QA Studio window:", err);
      const actualOpen = await isQaStudioWindowOpen();
      setQaStudioOpen(actualOpen);
    }
  }, []);
  const [interfaceLocale, setInterfaceLocale] = useState<InterfaceLocale>(initialInterfaceLocale);
  const [events, setEvents] = useState<BackendEvent[]>([]);
  // A settings mutation is authoritative.  Do not allow an older polling
  // request to overwrite it after the user has switched avatar placement.
  const overviewRevision = useRef(0);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [startingSession, setStartingSession] = useState(false);
  const servicesReady = !isClosing && (!desktopManaged || coreStatus === "ready");
  const sessionSettingsAvailable = settings !== null;
  const setupRequired = Boolean(settings && !settings.api_key_configured && isDesktopManaged());

  useEffect(() => {
    if (!setupRequired) return;
    setSettingsNavigationRequest(current => ({ section: "api-keys", target: "deepseek", id: (current?.id ?? 0) + 1 }));
    openSettings();
  }, [setupRequired, openSettings]);

  useInterfaceLocale(interfaceLocale);

  useEffect(() => {
    const frame = window.requestAnimationFrame(() => {
      performance.mark("iris:first-ui-paint");
    });
    return () => window.cancelAnimationFrame(frame);
  }, []);

  useEffect(() => {
    if (!showStartup && appShellRef.current && !performance.getEntriesByName("iris:first-interactive").length) {
      performance.mark("iris:first-interactive");
    }
  }, [showStartup]);

  useEffect(() => {
    const handleLocaleChange = (event: Event) => {
      const locale = (event as CustomEvent<InterfaceLocale>).detail;
      if (locale === "ru" || locale === "en") setInterfaceLocale(locale);
    };
    window.addEventListener(INTERFACE_LOCALE_CHANGED_EVENT, handleLocaleChange);
    return () => window.removeEventListener(INTERFACE_LOCALE_CHANGED_EVENT, handleLocaleChange);
  }, []);

  useEffect(() => {
    if (!settings || !["ru", "en"].includes(settings.interface_locale)) return;
    setInterfaceLocale(settings.interface_locale);
    setInterfaceLocalePreference(settings.interface_locale);
  }, [settings?.interface_locale]);

  useEffect(() => {
    void setDesktopInterfaceLocale(interfaceLocale).catch(() => {
      // The browser build has no tray, and an older desktop shell can still
      // show the app safely even if it does not expose this optional command.
    });
  }, [interfaceLocale]);

  useEffect(() => {
    if (!desktopManaged) return;
    let disposed = false;
    let stop: (() => void) | undefined;
    const refresh = async () => {
      if (disposed) return;
      const revision = avatarHostRevision.current;
      const status = await getAvatarHostStatus().catch(() => null);
      if (!disposed && status && revision === avatarHostRevision.current) {
        setAvatarHostStatus(current => reuseSnapshot(current, status));
      }
    };
    void listenForAvatarStatus(status => {
      if (disposed) return;
      avatarHostRevision.current++;
      setAvatarHostStatus(current => reuseSnapshot(current, status));
    }).then(unlisten => {
      if (disposed) { unlisten(); return; }
      stop = unlisten;
    }).then(refresh, refresh);
    return () => { disposed = true; stop?.(); };
  }, [desktopManaged]);

  const avatarEngine = settings?.avatar_engine === "bloom" || settings?.avatar_engine === "none" ? settings.avatar_engine : "2d";
  const avatarPlacement = settings?.avatar_placement;
  const overlayVisible = avatarEngine === "2d" && avatarPlacement === "desktop_overlay"
    ? avatarOverlay?.visible : undefined;
  const avatarInChat = avatarEngine === "2d" && avatarPlacement === "in_app" && (settings?.avatar_in_app_visible ?? true)
    && !window.__NEUROASIST_DESKTOP_CONFIG__?.safeMode && avatarHostStatus?.phase !== "disabled";
  const avatarStarting = !avatarHostStatus || avatarHostStatus.phase === "starting" || avatarHostStatus.phase === "warming";
  const shouldCheckAvatar = !isClosing && desktopManaged && avatarStarting && (showStartup || (activeView === "chat" && avatarInChat));
  useEffect(() => {
    if (!shouldCheckAvatar) return;
    let disposed = false;
    let timer: number;
    const refresh = async () => {
      const revision = avatarHostRevision.current;
      const status = await getAvatarHostStatus().catch(() => null);
      if (disposed) return;
      if (status && revision === avatarHostRevision.current) {
        setAvatarHostStatus(current => reuseSnapshot(current, status));
      }
      timer = window.setTimeout(refresh, 1_000);
    };
    timer = window.setTimeout(refresh, 1_000);
    return () => { disposed = true; window.clearTimeout(timer); };
  }, [shouldCheckAvatar]);

  const isWaitingForAvatar = false;
  const [managedModels, setManagedModels] = useState<ManagedModel[]>([]);
  const refreshManagedModels = useCallback(async () => {
    const epoch = readinessEpoch.current;
    try {
      const { models } = await getModels();
      if (epoch !== readinessEpoch.current) return false;
      setManagedModels(current => reuseSnapshot(current, models));
      return models.some(model => model.status === "verifying" || model.status === "downloading");
    } catch { return false; }
  }, []);
  const inModelSettings = activeView === "settings";
  useEffect(() => {
    if (!desktopManaged || !servicesReady || showStartup) return;
    let cancelled = false;
    const poll = async () => {
      if (await refreshManagedModels() && !cancelled) timer = window.setTimeout(poll, 1500);
    };
    let timer = window.setTimeout(poll, 0);
    return () => { cancelled = true; window.clearTimeout(timer); };
  }, [desktopManaged, servicesReady, showStartup, refreshManagedModels, startupAttempt, inModelSettings]);

  const modelNoticeShown = useRef(false);
  useEffect(() => {
    const status = voiceDownloadStatus(managedModels.length ? managedModels : readiness?.models);
    if (!desktopManaged || status === "pending") return;
    if (status === "installed") {
      notify.dismiss("models.readiness");
      modelNoticeShown.current = false;
    } else if (!modelNoticeShown.current && coreStatus === "ready" && !showStartup) {
      modelNoticeShown.current = true;
      notify.warning("Голос пока недоступен", "Скачайте недостающие модели в настройках, чтобы включить голос.", {
        id: "models.readiness", duration: "persistent", accent: "danger",
        actions: [{ label: "Открыть модели", onClick: () => {
          setSettingsNavigationRequest(current => ({ section: "models", id: (current?.id ?? 0) + 1 }));
          switchView("settings");
          notify.dismiss("models.readiness");
        } }],
      });
    }
  }, [desktopManaged, managedModels, readiness?.models, coreStatus, showStartup]);

  const startupStage = getStartupStage(coreStatus, readiness, isWaitingForAvatar, readinessUnavailable);
  const startupReady = coreStatus === "ready" && startupStage === 3;

  const startupProgress = useMemo(() => getStartupProgress(coreStatus, readiness, isWaitingForAvatar,
    avatarHostStatus, readinessUnavailable), [coreStatus, readiness, isWaitingForAvatar, avatarHostStatus, readinessUnavailable]);
  const startupNoticeAttempt = useRef(-1);
  useEffect(() => {
    if (!desktopManaged || showStartup || !startupReady || startupNoticeAttempt.current === startupAttempt) return;
    startupNoticeAttempt.current = startupAttempt;
    const missingModels = voiceDownloadStatus(readiness?.models) === "missing";
    // Missing model downloads already have their own actionable notification.
    const issues = startupProgress.components.filter(component => component.state === "failed"
      && !((missingModels || readiness?.voice_preparation) && ["stt", "tts", "vad"].includes(component.id)));
    if (issues.length) notify.warning("Iris запущена с ограничениями", "Некоторые функции пока недоступны. Подробности — в диагностике.", {
      id: "startup.readiness", duration: "persistent", details: issues.map(component => component.label).join(", "),
      actions: [{ label: "Открыть диагностику", onClick: () => {
        setSettingsNavigationRequest(current => ({ section: "system-overview", id: (current?.id ?? 0) + 1 }));
        switchView("settings"); notify.dismiss("startup.readiness");
      } }],
    });
  }, [desktopManaged, showStartup, startupReady, startupAttempt, readiness, startupProgress]);

  useEffect(() => {
    let stop: (() => void) | undefined;
    let disposed = false;
    let revision = 0;
    const syncRuntime = () => {
      const request = ++revision;
      void getDesktopRuntime().then(runtime => {
        if (disposed || request !== revision) return;
        setCoreError(runtime.coreError ?? null);
        setCoreStatus(runtime.coreStatus);
        if (runtime.coreStatus !== "ready") setShowStartup(true);
      }).catch(() => { /* Preserve the status delivered by the shell. */ });
    };
    void listenForCoreStatus((nextStatus) => {
      revision++;
      setCoreStatus(nextStatus);
      setRetryingCore(false);
      if (nextStatus !== "ready") setShowStartup(true);
      if (nextStatus === "starting") {
        setCoreError(null);
        setStartupRevealRequested(false);
        readinessEpoch.current += 1;
        setReadiness(null);
        setManagedModels([]);
        setReadinessUnavailable(false);
        setStartupAttempt((value) => value + 1);
      }
      if (nextStatus === "failed" && desktopManaged) syncRuntime();
    }).then((unlisten) => {
      if (disposed) { unlisten(); return; }
      stop = unlisten;
      if (desktopManaged) {
        syncRuntime();
      }
    });
    return () => { disposed = true; revision++; stop?.(); };
  }, [desktopManaged]);

  const retryCore = async () => {
    setCoreError(null);
    setRetryingCore(true);
    setCoreStatus("starting");
    setShowStartup(true);
    setStartupRevealRequested(false);
    avatarHostRevision.current++;
    setAvatarHostStatus(null);
    readinessEpoch.current += 1;
    setReadiness(null);
    setManagedModels([]);
    setReadinessUnavailable(false);
    setStartupAttempt((value) => value + 1);
    try {
      const runtime = await restartDesktopCore();
      setCoreStatus(runtime.coreStatus);
      const revision = avatarHostRevision.current;
      const nextAvatarStatus = await restartAvatar();
      if (nextAvatarStatus && revision === avatarHostRevision.current) setAvatarHostStatus(nextAvatarStatus);
    } catch (cause) {
      setCoreError(cause instanceof Error ? cause.message : String(cause));
      setCoreStatus("failed");
      setRetryingCore(false);
    }
  };

  const refreshEvents = useCallback(async () => {
    try {
      const payload = await getEvents(100);
      setEvents((current) => dedupeEvents([...current, ...payload.events]));
    } catch {
      // The connection indicator already communicates backend availability.
    }
  }, []);

  const refreshReadiness = useCallback(async () => {
    const epoch = readinessEpoch.current;
    const revision = ++readinessRequest.current;
    try {
      const next = await getReadiness(false);
      if (epoch !== readinessEpoch.current || revision < appliedReadinessRequest.current) return null;
      appliedReadinessRequest.current = revision;
      setReadinessUnavailable(false);
      setReadiness(current => reuseSnapshot(current, next));
      return next;
    } catch {
      if (epoch !== readinessEpoch.current || revision < appliedReadinessRequest.current) return null;
      // The core status indicator remains authoritative while the readiness
      // endpoint is unavailable during an older or restarting backend.
      setReadinessUnavailable(true);
      return null;
    }
  }, []);
  const voicePreparation = useVoicePreparation(
    readiness, servicesReady && !showStartup, activeView === "chat", startupAttempt, refreshReadiness,
  );
  const preparation = readiness?.voice_preparation;

  const refreshOverview = useCallback(async () => {
    const revision = ++overviewRevision.current;
    await Promise.allSettled([
      getStatus().then(next => {
        if (revision === overviewRevision.current) setStatus(current => reuseSnapshot(current, next));
      }),
      getSettings().then(next => {
        if (revision === overviewRevision.current) setSettings(current => reuseSnapshot(current, next));
      }),
    ]);
    // Keep diagnostics off the critical path for settings and the native host.
    window.requestAnimationFrame(() => {
      if (revision !== overviewRevision.current) return;
      void Promise.all([
        getAvatarStatus().catch(() => null),
        getAvatarOverlay().catch(() => null),
      ]).then(([nextAvatarStatus, nextAvatarOverlay]) => {
        if (revision !== overviewRevision.current) return;
        setAvatarStatus(current => reuseSnapshot(current, nextAvatarStatus));
        setAvatarOverlay(current => reuseSnapshot(current, nextAvatarOverlay));
      });
    });
  }, []);

  const applyReminderAvailability = useCallback((enabled: boolean) => {
    setSettings(current => current ? { ...current, reminders_enabled: enabled } : current);
  }, []);

  useEffect(() => {
    if (!servicesReady) return;
    let disposed = false;
    let overviewTimer: number;
    const pollOverview = async () => {
      if (!document.hidden) await refreshOverview();
      if (!disposed) overviewTimer = window.setTimeout(pollOverview, 10_000);
    };
    void pollOverview();
    return () => {
      disposed = true;
      overviewRevision.current += 1;
      window.clearTimeout(overviewTimer);
    };
  }, [refreshOverview, servicesReady]);

  // A tray or manual action can start preparation right after an idle poll.
  // Refresh immediately and switch to the short interval for that transition.
  const preparingVoice = ["loading", "stopping", "unloading", "suspending"].includes(preparation?.phase ?? "");
  useEffect(() => {
    if (!servicesReady) return;
    let disposed = false;
    let readinessTimer: number;
    const pollReadiness = async () => {
      const result = await refreshReadiness();
      if (!disposed) {
        const busy = !result || result.game_mode_transitioning === true
          || ["loading", "stopping", "unloading", "suspending"].includes(result.voice_preparation?.phase ?? "")
          || [result.text_chat, result.stt, result.tts, result.vad].includes("loading");
        readinessTimer = window.setTimeout(pollReadiness, busy ? 700 : 10_000);
      }
    };
    void pollReadiness();
    return () => {
      disposed = true;
      readinessEpoch.current += 1;
      window.clearTimeout(readinessTimer);
    };
  }, [refreshReadiness, servicesReady, preparingVoice, gameMode.phase, gameMode.profile]);

  useEffect(() => {
    try {
      window.localStorage.setItem(SIDEBAR_COLLAPSED_STORAGE_KEY, String(sidebarCollapsed));
    } catch {
      // The sidebar remains usable when storage is unavailable.
    }
  }, [sidebarCollapsed]);

  useEffect(() => {
    if (!navigationOpen) return;
    const focusMenuButton = window.setTimeout(() => menuToggleRef.current?.focus(), 0);
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      setNavigationOpen(false);
      window.setTimeout(() => menuToggleRef.current?.focus(), 0);
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.clearTimeout(focusMenuButton);
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [navigationOpen]);

  useEffect(() => {
    let stop: (() => void) | undefined;
    void listenForAvatarVisibility(() => {
      void refreshOverview();
    }).then((unlisten) => {
      stop = unlisten;
    });
    return () => stop?.();
  }, [refreshOverview]);

  useEffect(() => {
    if (!servicesReady || !avatarPlacement) return;
    let disposed = false;
    const revision = avatarHostRevision.current;
    void configureAvatarPlacement(avatarPlacement)
      .then((status) => {
        if (!disposed && status && revision === avatarHostRevision.current) {
          setAvatarHostStatus(current => reuseSnapshot(current, status));
        }
      })
      .catch(() => {
        // Settings remain usable in a browser or when an optional avatar build
        // is unavailable. Avatar diagnostics show the connection state.
      });
    return () => { disposed = true; };
  }, [servicesReady, avatarPlacement, avatarEngine, overlayVisible]);

  const retryAvatar = useCallback(async () => {
    const revision = avatarHostRevision.current;
    const status = await restartAvatar();
    if (status && revision === avatarHostRevision.current) setAvatarHostStatus(status);
  }, []);

  const startFreshSession = useCallback(async (
    boundaryReason: ConversationBoundaryReason = "new_dialog",
  ) => {
    setStartingSession(true);
    try {
      const session = await resetConversationSession(boundaryReason);
      setSessionId(session.session_id);
    } finally {
      setStartingSession(false);
    }
  }, []);

  const checkSession = useCallback(async () => {
    const session = await getConversationSession();
    // A late idle check must not replace a session started manually meanwhile.
    setSessionId(current => current === sessionId ? session.session_id : current);
  }, [sessionId]);

  useEffect(() => {
    if (!servicesReady || !sessionSettingsAvailable || setupRequired || sessionId) return;
    let disposed = false;
    let timer: number;
    const resume = async () => {
      setStartingSession(true);
      try {
        const session = await getConversationSession();
        if (!disposed) setSessionId(current => current ?? session.session_id);
      } catch {
        if (!disposed) timer = window.setTimeout(resume, 2_000);
      } finally {
        if (!disposed) setStartingSession(false);
      }
    };
    const frame = window.requestAnimationFrame(() => { void resume(); });
    return () => {
      disposed = true;
      window.cancelAnimationFrame(frame);
      window.clearTimeout(timer);
    };
  }, [servicesReady, sessionSettingsAvailable, setupRequired, sessionId]);

  useEffect(() => {
    if (!servicesReady) return;
    let socket: WebSocket | null = null;
    let reconnectTimer = 0;
    let closed = false;
    // The socket only streams new events. Keep the initial backlog available
    // in environments where it takes longer to connect or cannot open.
    const backlogTimer = window.setTimeout(() => { void refreshEvents(); }, 250);

    const connect = () => {
      socket = new WebSocket(WS_EVENTS_URL);

      socket.onopen = () => {
        window.clearTimeout(backlogTimer);
        void refreshEvents();
      };

      socket.onmessage = (message) => {
        try {
          const event = JSON.parse(message.data) as BackendEvent;
          if (event.type === "documents.changed") window.dispatchEvent(new Event(DOCUMENT_CHANGED));
          if (event.type === "reminder.created" || event.type === "reminder.due") window.dispatchEvent(new Event(REMINDERS_CHANGED));
          if (event.type === "skills.reminders_changed" && typeof event.metadata.enabled === "boolean") {
            applyReminderAvailability(event.metadata.enabled);
          }
          if (event.type === "skills.text_editor_changed" && desktopManaged) {
            void import("@tauri-apps/api/event").then(async ({ emit }) => {
              const { text_editor } = await getSkills();
              if (!closed) await Promise.all([syncEditor(), emit(EDITOR_SETTING_EVENT, text_editor)]);
            }).catch(() => undefined);
          }
          if (desktopManaged && ["models.installed", "models.removed"].includes(event.type)) void refreshManagedModels();
          setEvents((current) => dedupeEvents([...current, event]));
          if (["voice.preparation_changed", "game_mode.changed"].includes(event.type)) void refreshReadiness();
          else if (!["voice.stt_preload_failed", "voice.tts_preload_failed", "voice.vad_fallback", "voice.smart_turn_fallback"].includes(event.type)) {
            notifyBackendEvent(event, () => { setSettingsNavigationRequest(current => ({ section: "models", id: (current?.id ?? 0) + 1 })); switchView("settings"); });
          }
          retrievalNotifications.current.consume(event);
        } catch {
          // Ignore malformed event frames.
        }
      };

      socket.onclose = () => {
        retrievalNotifications.current.disconnect();
        if (closed) {
          return;
        }
        reconnectTimer = window.setTimeout(connect, 2000);
      };

      socket.onerror = () => {
        socket?.close();
      };
    };

    const firstFrame = window.requestAnimationFrame(connect);

    return () => {
      closed = true;
      window.cancelAnimationFrame(firstFrame);
      window.clearTimeout(reconnectTimer);
      window.clearTimeout(backlogTimer);
      socket?.close();
    };
  }, [applyReminderAvailability, desktopManaged, refreshEvents, refreshManagedModels, refreshReadiness, servicesReady, switchView]);

  const toggleNavigation = () => {
    setNavigationOpen((current) => {
      const next = !current;
      if (!next) window.setTimeout(() => menuToggleRef.current?.focus(), 0);
      return next;
    });
  };

  useShortcutCommands({
    search: handleOpenSearch,
    settings: () => switchView("settings"),
    chat: () => switchView("chat"),
    history: () => switchView("journal"),
    memory: () => switchView("memory"),
    plans: openPlans,
    sidebar: () => setSidebarCollapsed(current => !current),
  }, !isClosing && !showStartup && !setupOpen && programsDialog !== "open");
  if (isClosing) {
    return <StartupScreen key="closing" status="closing" onClose={handleAppClose} />;
  }

  return (
    <>
    {(!showStartup || (startupReady && startupRevealRequested)) && (
    <div ref={appShellRef} className={`app-shell${sidebarCollapsed ? " is-sidebar-collapsed" : ""}`}
      inert={showStartup || undefined} aria-hidden={showStartup || undefined}
      style={showStartup ? { opacity: 0 } : undefined}>
      <CorpusSurface />
      <Sidebar
        activeView={activeView}
        navigationView={navigationView}
        isOpen={navigationOpen}
        isCollapsed={sidebarCollapsed}
        onNavigate={switchView}
        onToggleCollapsed={toggleSidebar}
      />
      {navigationScrim.present && <button ref={navigationScrim.ref} className="navigation-scrim" type="button" aria-label="Закрыть меню" inert={!navigationOpen || undefined} aria-hidden={!navigationOpen || undefined} onClick={closeNavigation} />}
      <WindowChrome
        onOpenSearch={handleOpenSearch}
        title=""
        navigationOpen={navigationOpen}
        navigationButtonRef={menuToggleRef}
        onOpenNavigation={toggleNavigation}
        onClose={handleHideToTray}
        closeTitle={isDesktopApp() ? "Свернуть в трей" : undefined}
      />
      <section className="app-content">
        <main className={`workspace workspace-${activeView}`}>
          <WorkspaceView active={activeView === "overview"}>
            <OverviewPage
              isActive={activeView === "overview"}
              onOpenChat={openChat}
              onOpenHistory={openHistory}
              onOpenMemory={openMemory}
              onOpenSettings={openSettingsSection}
              onOpenPlans={openPlans}
              />
          </WorkspaceView>
          {(visitedViews.has("chat") || sessionId !== null) && <div className="chat-view" hidden={activeView !== "chat"}>
            <Suspense fallback={<LoadingRing className="page-loading" />}>
              <ChatPage
                sessionId={sessionId}
                sessionStarting={startingSession}
                isActive={activeView === "chat"}
                backgroundConversationHost={backgroundConversationRef}
                events={events}
                settings={settings}
                readiness={readiness}
                gameModeVoicePaused={gameMode.profile === "voice" || gameMode.profile === "all"}
                gameModeTtsPaused={gameMode.profile !== null || gameMode.phase === "restoring"}
                avatarStatus={avatarStatus}
                avatarHostStatus={avatarHostStatus}
                showInAppAvatar={avatarInChat}
                avatarSuspended={globalSearchOpen || changelogOpen || programsDialog === "open"}
                onRefreshEvents={refreshEvents}
                onOpenMemory={openMemory}
                onOpenChat={openChat}
                onOpenSettings={openSettings}
                onStartNewDialog={startFreshSession}
                onCheckSession={checkSession}
                onRetryAvatar={retryAvatar}
              />
            </Suspense>
          </div>}
          {visitedViews.has("journal") && (
            <WorkspaceView active={activeView === "journal"}>
              <Suspense fallback={<LoadingRing className="page-loading" />}>
                <JournalPage focusRequest={historyFocus} episodeRequest={historyEpisodeRequest} developerMode={settings?.developer_mode_enabled ?? false} currentSessionId={sessionId} onOpenChat={openChat} isActive={activeView === "journal"} />
              </Suspense>
            </WorkspaceView>
          )}
          {visitedViews.has("memory") && (
            <WorkspaceView active={activeView === "memory"}>
              <Suspense fallback={<LoadingRing className="page-loading" />}>
                <MemoryPage focusRequest={memoryFocus} developerMode={settings?.developer_mode_enabled ?? false}
                  remindersEnabled={settings?.reminders_enabled !== false} onOpenSource={openHistorySource} />
              </Suspense>
            </WorkspaceView>
          )}
          {visitedViews.has("state") && (
            <WorkspaceView active={activeView === "state"}>
              <Suspense fallback={<LoadingRing className="page-loading" />}>
                <StatePage events={events} />
              </Suspense>
            </WorkspaceView>
          )}
          {visitedViews.has("coding") && codingAgentAccessible && (
            <WorkspaceView active={activeView === "coding"}>
              <Suspense fallback={<LoadingRing className="page-loading" />}>
                <CodingAgentPage
                  settings={settings}
                  events={events}
                  sessionId={sessionId}
                  pluginDisabling={codingAgentDisabling}
                  onOpenApiSettings={() => {
                    setSettingsNavigationRequest(current => ({ section: "api-keys", target: "coding", id: (current?.id ?? 0) + 1 }));
                    switchView("settings");
                  }}
                  onSettingsChanged={(nextSettings) => {
                    overviewRevision.current += 1;
                    setSettings(nextSettings);
                  }}
                />
              </Suspense>
            </WorkspaceView>
          )}
          {visitedViews.has("skills") && (
            <WorkspaceView active={activeView === "skills"}>
              <Suspense fallback={<LoadingRing className="page-loading" />}>
                <SkillsPage active={activeView === "skills"} onOpenCoding={() => switchView("coding")}
                  onCodingAgentStatusChanged={rememberCodingAgentStatus} onRemindersChanged={applyReminderAvailability} onOpenInternet={() => {
                  setSettingsNavigationRequest({ section: "internet", id: Date.now() });
                  switchView("settings");
                }} onOpenDeepSeek={() => {
                  setSettingsNavigationRequest({ section: "api-keys", target: "deepseek", id: Date.now() });
                  switchView("settings");
                }} onOpenCodingApi={() => {
                  setSettingsNavigationRequest({ section: "api-keys", target: "coding", id: Date.now() });
                  switchView("settings");
                }} onOpenTavily={() => {
                  setSettingsNavigationRequest({ section: "api-keys", target: "tavily", id: Date.now() });
                  switchView("settings");
                }} />
              </Suspense>
            </WorkspaceView>
          )}
          {visitedViews.has("settings") && (
            <WorkspaceView active={activeView === "settings"}>
              <Suspense fallback={<LoadingRing className="page-loading" />}>
                <SettingsPage
                  settings={settings}
                  onOpenSetup={() => setSetupDialog("open")}
                  onDraftChange={handleSettingsDraft}
                  navigationRequest={settingsNavigationRequest}
                  avatarStatus={avatarStatus}
                  avatarOverlay={avatarOverlay}
                  events={events}
                  onRefreshEvents={refreshEvents}
                  onRefreshAvatar={refreshOverview}
                  onAvatarOverlayChanged={(nextOverlay) => {
                    overviewRevision.current += 1;
                    setAvatarOverlay(nextOverlay);
                  }}
                  onInterfaceLocaleChange={(locale) => {
                    setInterfaceLocale(locale);
                    setInterfaceLocalePreference(locale);
                  }}
                  onSettingsChanged={(nextSettings) => {
                    overviewRevision.current += 1;
                    setSettings(nextSettings);
                    void refreshOverview();
                    void refreshEvents();
                    void refreshReadiness();
                  }}
                  onShowVoicePreparation={voicePreparation.canShowNotice ? voicePreparation.showNotice : undefined}
                  readiness={readiness}
                  onVoicePreparationAction={voicePreparation.run}
                  onRefreshReadiness={refreshReadiness}
                  qaStudioEnabled={qaStudioOpen}
                  onToggleQaStudioEnabled={handleToggleQaStudio}
                  onOpenQaStudio={() => void handleToggleQaStudio(true)}
                />
              </Suspense>
            </WorkspaceView>
          )}
        </main>
        <Suspense fallback={null}>
          {programsDialog && <ProgramsDialog open={programsDialog === "open"} request={programsRequest} onClose={() => { setProgramsDialog("closed"); setProgramsRequest(undefined); }} />}
          {searchDialog && programsDialog !== "open" && <GlobalSearch open={globalSearchOpen} developerMode={settings?.developer_mode_enabled ?? false} onClose={() => setSearchDialog("closed")} onSelect={destination => {
            if (destination.kind === "programs") setProgramsDialog("open");
            else if (destination.kind === "history") { setHistoryFocus(destination.focus); switchView("journal"); }
            else if (destination.kind === "memory") { setMemoryFocus(destination.focus); switchView("memory"); }
            else if (destination.section === "changelog") handleOpenChangelog();
            else { setSettingsNavigationRequest({ section: destination.section as SettingsSection, focusId: destination.focusId || `settings-${destination.section}`, id: Date.now() }); switchView("settings"); }
          }} />}
          {changelogDialog && <ChangelogDialog open={changelogOpen} onClose={() => setChangelogDialog("closed")} />}
          {setupDialog && <FirstConversationSetup open={setupOpen} settings={settings} onSettingsChanged={setSettings} onClose={() => setSetupDialog("closed")} onStart={openChat} />}
        </Suspense>
        <ReminderDelivery enabled={status?.backend === "ok" && settings !== null && settings.reminders_enabled !== false} systemNotifications={settings?.reminder_system_notifications_enabled}
          snoozeMinutes={settings?.reminder_snooze_minutes} />
        <AppDialog open={confirmDiscardSettings} title="Есть несохранённые настройки" description="Город, словарь или новый API-ключ ещё не сохранены. Можно вернуться к настройкам или закрыть Iris без сохранения черновиков." onClose={() => setConfirmDiscardSettings(false)} variant="warning">
          <MaterialButton materialKey="settings.close.keep-drafts" className="secondary" onClick={() => { setConfirmDiscardSettings(false); switchView("settings"); }}>Вернуться к настройкам</MaterialButton>
          <MaterialButton materialKey="settings.close.discard-drafts" className="danger-button" onClick={() => { handleSettingsDraft(false); setConfirmDiscardSettings(false); handleAppClose(); }}>Закрыть без сохранения</MaterialButton>
        </AppDialog>
        <NotificationHost pinnedContentRef={backgroundConversationRef} onNavigate={(view) => { if (view === "changelog") handleOpenChangelog(); else if (view === "reminders") { setMemoryFocus({ id: "", section: "commitments", query: "", requestId: crypto.randomUUID() }); switchView("memory"); } else switchView(view as AppView); }} />
      </section>
    </div>
    )}
    {showStartup && (
      <StartupScreen key={startupAttempt} status={startupReady ? "ready" : coreStatus}
        stage={startupStage} progress={startupProgress} subdetail={recoveryError || coreError || startupProgress.detail} retrying={retryingCore || recoveryBusy}
        fastStartup={readiness?.fast_startup_enabled}
        voiceAction={preparation?.phase === "waiting" && preparation.mode === "ask"
          ? { label: "Загрузить голосовые модели", onClick: () => voicePreparation.run("start") }
          : startupStage === 2 && preparation?.phase === "loading" && readiness?.fast_startup_enabled === false
            ? { label: "Остановить загрузку моделей", onClick: () => voicePreparation.run("stop") }
            : undefined}
        onRestoreBackup={desktopManaged ? () => { void (async () => {
          setRecoveryBusy(true); setRecoveryError(null);
          try { const backup = await importDesktopBackup(); if (backup) setRecoveryBackup(backup.name); }
          catch (error) { setRecoveryError(String(error)); }
          finally { setRecoveryBusy(false); }
        })(); } : undefined}
        onRetry={() => void retryCore()} onClose={handleHideToTray} revealTarget={appShellRef}
        onReveal={() => setStartupRevealRequested(true)}
        onComplete={() => setShowStartup(false)} />
    )}
    <AppDialog open={recoveryBackup !== null} title="Восстановить данные?" description="Iris сохранит текущие данные перед заменой. После восстановления приложение перезапустится." onClose={() => { if (!recoveryBusy) setRecoveryBackup(null); }} variant="danger">
      {recoveryError && <p role="alert">{recoveryError}</p>}
      <MaterialButton materialKey="startup.recovery.cancel" className="secondary" disabled={recoveryBusy} onClick={() => setRecoveryBackup(null)}>Отмена</MaterialButton>
      <MaterialButton materialKey="startup.recovery.confirm" className="primary-button" disabled={recoveryBusy} onClick={() => { if (!recoveryBackup) return; void (async () => {
        setRecoveryBusy(true); setRecoveryError(null);
        try { await restoreDesktopBackup(recoveryBackup); window.location.reload(); }
        catch (error) { setRecoveryError(String(error)); }
        finally { setRecoveryBusy(false); }
      })(); }}>{recoveryBusy ? "Выполняем операцию…" : "Восстановить"}</MaterialButton>
    </AppDialog>
    </>
  );
}

const MAIN_NAVIGATION: Array<{ id: Exclude<AppView, "settings">; label: string; icon: any }> = [
  { id: "overview", label: "Обзор", icon: IconInterfaceHome2 },
  { id: "chat", label: "Диалог", icon: IconMailChatBubbleTextSquare },
  { id: "journal", label: "История", icon: IconInterfaceTimeStopWatchCircle },
  { id: "memory", label: "Память", icon: IconComputerRobotCyborg1 },
  { id: "state", label: "Состояние", icon: IconInterfacePageControllerSettings },
  { id: "skills", label: "Навыки", icon: IconProgrammingModulePuzzle2 },
];

const Sidebar = memo(function Sidebar({
  activeView,
  navigationView,
  isOpen,
  isCollapsed,
  onNavigate,
  onToggleCollapsed,
}: {
  activeView: AppView;
  navigationView: AppView;
  isOpen: boolean;
  isCollapsed: boolean;
  onNavigate: (view: AppView) => void;
  onToggleCollapsed: () => void;
}) {
  const sidebarRef = useRef<HTMLElement>(null);
  useDrawerMotion(sidebarRef, isOpen);

  return (
    <aside id="main-sidebar" ref={sidebarRef} className={`sidebar${isOpen ? " is-open" : ""}`} aria-label="Основная навигация">
      <div className="sidebar-brand" data-tauri-drag-region>
        <span className="brand-lockup brand-lockup-wordmark">
          <img className="brand-logo brand-logo-wordmark" src="/brand/iris-wordmark-light.svg" alt="Iris" />
        </span>
        <span className="brand-lockup brand-lockup-mark" aria-hidden="true">
          <img className="brand-logo brand-logo-mark" src="/brand/iris-mark-light.svg" alt="" aria-hidden="true" />
        </span>
      </div>
      <nav className="sidebar-nav" aria-label="Разделы приложения">
        {MAIN_NAVIGATION.map(({ id, label, icon: Icon }) => (
          <NavigationButton key={id} view={id} icon={Icon} label={label} active={activeView === id} selected={navigationView === id} compact={isCollapsed} onClick={() => onNavigate(id)} />
        ))}
      </nav>
      <div className="sidebar-footer">
        <div className="sidebar-footer-row">
          <NavigationButton view="settings" icon={FigmaSettingsIcon} label="Настройки" active={activeView === "settings"} selected={navigationView === "settings"} compact={isCollapsed} iconSize={20} onClick={() => onNavigate("settings")} />
          <MaterialButton materialKey={"App.button-2"}
            appearance="quiet"
            className="icon-button sidebar-collapse-toggle"
            type="button"
            aria-label={isCollapsed ? "Развернуть меню" : "Свернуть меню"}
            aria-pressed={isCollapsed}
            title={isCollapsed ? "Развернуть меню" : "Свернуть меню"}
            onClick={(e) => {
              animateButtonPress(e.currentTarget);
              onToggleCollapsed();
            }}
          >
            {isCollapsed ? <IconInterfaceCursorArrow2 size={19} aria-hidden="true" /> : <IconInterfaceCursorArrow2 size={19} aria-hidden="true" />}
          </MaterialButton>
        </div>
      </div>
    </aside>
  );
});

function NavigationButton({
  view,
  icon: Icon,
  label,
  active,
  selected,
  compact = false,
  iconSize = 21,
  onClick,
}: {
  view: AppView;
  icon: any;
  label: string;
  active: boolean;
  selected: boolean;
  compact?: boolean;
  iconSize?: number;
  onClick: () => void;
}) {
  const hoverTimer = useRef<number>(0);
  const preload = () => { void preloadView(view)?.catch(() => { /* The route owns loading errors. */ }); };
  useEffect(() => () => window.clearTimeout(hoverTimer.current), []);
  return (
    <MaterialButton materialKey={`navigation.${view}`}
      className={`navigation-button${selected ? " is-active" : ""}`}
      aria-label={label}
      aria-current={active ? "page" : undefined}
      data-tooltip={compact ? label : undefined}
      title={compact ? label : undefined}
      onPointerEnter={event => {
        if (event.pointerType === "mouse") hoverTimer.current = window.setTimeout(preload, 70);
      }}
      onPointerLeave={() => window.clearTimeout(hoverTimer.current)}
      onFocus={preload}
      onClick={(e) => {
        animateTabSwitch(e.currentTarget);
        onClick();
      }}
    >
      <Icon size={iconSize} aria-hidden="true" />
      <span>{label}</span>
    </MaterialButton>
  );
}
