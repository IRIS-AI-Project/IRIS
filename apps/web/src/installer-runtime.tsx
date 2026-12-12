import React, { useEffect, useLayoutEffect, useRef, useState } from "react";
import ReactDOM from "react-dom/client";
import { MaterialButtonContours } from "./components/MaterialButtonContours";
import { ScrollEdgeFades } from "./components/ScrollEdgeFades";
import { StartupScreen } from "./components/StartupScreen";
import { InstallerWindow } from "./installer/InstallerWindow";
import type { InstallOptions, InstallerMode, InstallerScenario } from "./installer/types";
import "./tokens.css";
import "./styles.css";
import "./product-improvements.css";
import "./components/NotificationHost.css";
import "./components/ConfirmationSurface.css";
import "./components/MaterialButton.css";
import "./components/FieldMaterial.css";
import "./components/StatusBadge.css";
import "./animations/motion.css";
import "./installer/installer.css";

type RuntimeMessage =
  | ({ type: "state" } & RuntimeState)
  | { type: "shown" }
  | { type: "disk"; path: string; freeBytes: number }
  | { type: "progress"; value: number }
  | { type: "result"; success: boolean }
  | { type: "scenario"; value: "low-disk" | "process-running" | "normal" };

interface WebViewBridge extends EventTarget {
  postMessage(message: string): void;
}

interface RuntimeState {
  mode: InstallerMode;
  intro: boolean;
  path: string;
  installedVersion: string | null;
  requiredBytes: number;
  freeBytes: number;
}

function getBridge(): WebViewBridge | null {
  return (window as Window & { chrome?: { webview?: WebViewBridge } }).chrome?.webview ?? null;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function parseMessage(data: unknown): RuntimeMessage | null {
  let value = data;
  if (typeof value === "string") {
    try { value = JSON.parse(value); } catch { return null; }
  }
  if (!isRecord(value) || typeof value.type !== "string") return null;

  if (value.type === "state"
    && (value.mode === "normal" || value.mode === "upgrade" || value.mode === "uninstall")
    && typeof value.intro === "boolean"
    && typeof value.path === "string"
    && (typeof value.installedVersion === "string" || value.installedVersion === null)
    && typeof value.requiredBytes === "number"
    && typeof value.freeBytes === "number") {
    return value as RuntimeMessage;
  }
  if (value.type === "shown") return { type: "shown" };
  if (value.type === "disk" && typeof value.path === "string" && typeof value.freeBytes === "number") return value as RuntimeMessage;
  if (value.type === "progress" && typeof value.value === "number") return value as RuntimeMessage;
  if (value.type === "result" && typeof value.success === "boolean") return value as RuntimeMessage;
  if (value.type === "scenario" && (value.value === "low-disk" || value.value === "process-running" || value.value === "normal")) return value as RuntimeMessage;
  return null;
}

function InstallerRuntime() {
  const [nativeState, setNativeState] = useState<RuntimeState | null>(null);
  const [scenario, setScenario] = useState<InstallerScenario>("normal");
  const [progress, setProgress] = useState(0);
  const [result, setResult] = useState<boolean | null>(null);
  const [operationError, setOperationError] = useState<string | null>(null);
  const [shown, setShown] = useState(false);
  const [revealWizard, setRevealWizard] = useState(false);
  const [introComplete, setIntroComplete] = useState(false);
  const revealTarget = useRef<HTMLDivElement>(null);
  const awaitingDiskSelection = useRef(false);

  useEffect(() => {
    const bridge = getBridge();
    if (!bridge) return;

    const handleMessage = (event: Event) => {
      const message = parseMessage((event as MessageEvent).data);
      if (!message) return;

      switch (message.type) {
        case "state":
          setNativeState({
            mode: message.mode,
            intro: message.intro,
            path: message.path,
            installedVersion: message.installedVersion,
            requiredBytes: message.requiredBytes,
            freeBytes: message.freeBytes,
          });
          setScenario(message.mode === "uninstall" ? "uninstall" : message.mode === "upgrade" ? "upgrade" : "normal");
          break;
        case "shown":
          setShown(true);
          break;
        case "disk":
          setNativeState(current => current ? { ...current, path: message.path, freeBytes: message.freeBytes } : current);
          if (awaitingDiskSelection.current) {
            bridge.postMessage("select-path\n" + message.path);
            awaitingDiskSelection.current = false;
          }
          break;
        case "progress":
          setProgress(Math.max(0, Math.min(100, message.value)));
          break;
        case "result":
          setResult(message.success);
          setOperationError(message.success ? null : "Операция не выполнена. Проверьте сообщение установщика и повторите попытку.");
          break;
        case "scenario":
          setScenario(message.value);
          break;
      }
    };

    bridge.addEventListener("message", handleMessage);
    bridge.postMessage("ready");
    return () => bridge.removeEventListener("message", handleMessage);
  }, []);

  const canPresent = nativeState !== null;
  useLayoutEffect(() => {
    if (canPresent) getBridge()?.postMessage("present");
  }, [canPresent]);

  if (!nativeState) return null;
  const bridge = getBridge();
  const send = (message: string) => bridge?.postMessage(message);
  const startInstall = (options: InstallOptions) => {
    setResult(null);
    setOperationError(null);
    setProgress(0);
    send("install\n" + options.installPath + "\n" + (options.desktopShortcut ? 1 : 0) + "\n" + (options.startMenuShortcut ? 1 : 0));
  };
  const startUninstall = (deleteAppData: boolean) => {
    setResult(null);
    setOperationError(null);
    setProgress(0);
    send("uninstall\n" + (deleteAppData ? 1 : 0));
  };
  const browse = () => {
    awaitingDiskSelection.current = true;
    send("browse");
  };

  const showIntro = nativeState.intro && !introComplete;
  const wizard = <InstallerWindow
    mode={nativeState.mode}
    currentScenario={scenario}
    path={nativeState.path}
    installedVersion={nativeState.installedVersion}
    requiredBytes={nativeState.requiredBytes}
    freeBytes={nativeState.freeBytes}
    progress={progress}
    result={result}
    nativeProgress
    operationError={operationError}
    onClose={() => send("close")}
    onMinimize={() => send("minimize")}
    onDrag={() => send("drag")}
    onBrowse={browse}
    onInstall={startInstall}
    onUninstall={startUninstall}
    onRetry={() => {
      setResult(null);
      setOperationError(null);
      send("retry");
    }}
    onLaunchIris={() => send("launch")}
    onOpenAppFolder={() => send("open-folder")}
  />;
  if (!nativeState.intro) return wizard;

  return <>
    {revealWizard && <div ref={revealTarget} inert={showIntro || undefined} aria-hidden={showIntro || undefined}
      style={showIntro ? { opacity: 0 } : undefined}>
      {wizard}
    </div>}
    {showIntro && <StartupScreen status="ready"
      installer={{ visible: shown, onMinimize: () => send("minimize") }}
      onClose={() => send("close")}
      revealTarget={revealTarget}
      onReveal={() => setRevealWizard(true)}
      onComplete={() => setIntroComplete(true)}
    />}
  </>;
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <MaterialButtonContours />
    <ScrollEdgeFades />
    <InstallerRuntime />
  </React.StrictMode>,
);
