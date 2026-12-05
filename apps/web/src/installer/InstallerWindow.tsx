import React, { useState, useEffect } from "react";
import type {
  InstallerStep,
  InstallOptions,
  DiskStatus,
  InstallerScenario,
  InstallerMode,
} from "./types";
import { VerticalArtPanel } from "./VerticalArtPanel";
import { StepWizard } from "./StepWizard";
import { ChangelogDialog } from "../components/Changelog";
import { InstallerInfoDialog, type InstallerInfoTopic } from "./InstallerInfoDialog";
import { UninstallFlow } from "./UninstallFlow";
import {
  ProcessLockDialog,
  LowDiskDialog,
} from "./InstallerDialogs";

interface InstallerWindowProps {
  currentScenario?: InstallerScenario;
  mode?: InstallerMode;
  path?: string;
  installedVersion?: string | null;
  requiredBytes?: number;
  freeBytes?: number;
  progress?: number;
  result?: boolean | null;
  nativeProgress?: boolean;
  operationError?: string | null;
  onScenarioChange?: (scenario: InstallerScenario) => void;
  onClose?: () => void;
  onMinimize?: () => void;
  onLaunchIris?: () => void;
  onOpenAppFolder?: () => void;
  onBrowse?: () => void;
  onInstall?: (options: InstallOptions) => void;
  onUninstall?: (deleteAppData: boolean) => void;
  onRetry?: () => void;
  onDrag?: () => void;
}

export function InstallerWindow(props: InstallerWindowProps) {
  const mode: InstallerMode = props.mode ?? (props.currentScenario === "uninstall" ? "uninstall" : props.currentScenario === "upgrade" ? "upgrade" : "install");
  return <InstallerSession key={mode} {...props} mode={mode} />;
}

function InstallerSession({
  currentScenario = "normal",
  path,
  installedVersion = null,
  requiredBytes,
  freeBytes,
  progress,
  result,
  nativeProgress = false,
  operationError = null,
  onScenarioChange,
  onClose,
  onMinimize,
  onLaunchIris,
  onOpenAppFolder,
  onBrowse,
  onInstall,
  onUninstall,
  onRetry,
  onDrag,
  mode,
}: InstallerWindowProps & { mode: InstallerMode }) {
  const [dialogContainer, setDialogContainer] = useState<HTMLDivElement | null>(null);
  const [currentStep, setCurrentStep] = useState<InstallerStep>("welcome");
  const [installProgress, setInstallProgress] = useState(28);
  const [infoTopic, setInfoTopic] = useState<InstallerInfoTopic | null>(null);
  const [changelogOpen, setChangelogOpen] = useState(false);
  const [scenarioDialogDismissed, setScenarioDialogDismissed] = useState(false);
  const [options, setOptions] = useState<InstallOptions>({
    installPath: path ?? "%LOCALAPPDATA%\\Programs\\Iris",
    desktopShortcut: false,
    startMenuShortcut: true,
  });

  useEffect(() => {
    if (path !== undefined) setOptions(value => ({ ...value, installPath: path }));
  }, [path]);

  useEffect(() => {
    if (progress !== undefined) setInstallProgress(Math.max(0, Math.min(100, progress)));
  }, [progress]);

  useEffect(() => {
    if (result === null || result === undefined) return;
    if (result) {
      setInstallProgress(100);
      setCurrentStep("completed");
    } else if (currentScenario === "normal" || currentScenario === "upgrade" || currentScenario === "uninstall") {
      setInstallProgress(0);
      setCurrentStep("options");
    }
  }, [result, currentScenario]);

  // Reset dialog dismissal whenever scenario changes from the preview toolbar
  useEffect(() => {
    setScenarioDialogDismissed(false);
  }, [currentScenario]);

  const driveLetter = options.installPath.match(/^[A-Za-z]:/)?.[0] ?? (options.installPath.startsWith("D:") ? "D:" : "C:");
  const lowDisk = currentScenario === "low-disk";
  const totalRequiredBytes = requiredBytes ?? 1.8 * 1024 * 1024 * 1024;
  const availableBytes = freeBytes ?? (
    lowDisk && driveLetter === "C:"
      ? 640 * 1024 * 1024
      : driveLetter === "D:"
        ? 318.6 * 1024 * 1024 * 1024
        : 142.4 * 1024 * 1024 * 1024
  );
  const diskStatus: DiskStatus = {
    totalRequiredBytes,
    freeBytes: availableBytes,
    driveLetter,
    hasEnoughSpace: availableBytes >= totalRequiredBytes,
  };

  return (
    <div
      ref={setDialogContainer}
      className="installer-window"
      onMouseDown={event => {
        const target = event.target as HTMLElement;
        if (target.closest("[data-tauri-drag-region]") && !target.closest("button, a, input, textarea, select")) onDrag?.();
      }}
    >
      {/* ====================================================================
          LEFT WORKSTAGE: Single Brand Lockup + Step Rail + Typography & Controls
          ==================================================================== */}
      <div className="installer-left-workstage">
        {/* Top Brand Row — strictly ONE logo in the entire installer */}
        <header className="installer-brand-bar" data-tauri-drag-region>
          <span className="brand-lockup brand-lockup-wordmark installer-brand-lockup">
            <img
              className="brand-logo"
              src="/brand/iris-wordmark-light.svg"
              alt="Iris"
              draggable={false}
            />
          </span>
        </header>

        {/* 4-Step Flow */}
        <StepWizard
          mode={mode}
          onOpenChangelog={() => setChangelogOpen(true)}
          currentStep={currentStep}
          onStepChange={setCurrentStep}
          options={options}
          onOptionsChange={setOptions}
          diskStatus={diskStatus}
          installProgress={installProgress}
          onProgressChange={setInstallProgress}
          nativeProgress={nativeProgress}
          installedVersion={installedVersion}
          operationError={operationError}
          onBrowse={onBrowse}
          onInstall={onInstall}
          onLaunchIris={() => onLaunchIris?.()}
          onOpenAppFolder={() => onOpenAppFolder?.()}
          onFinish={() => onClose?.()}
          uninstallContent={mode === "uninstall" ? <UninstallFlow currentStep={currentStep} onStepChange={setCurrentStep}
            progress={installProgress} onProgressChange={setInstallProgress} onClose={() => onClose?.()}
            nativeProgress={nativeProgress} operationError={operationError} onUninstall={onUninstall}
            container={dialogContainer} /> : undefined}
        />
      </div>

      {/* ====================================================================
          RIGHT SCULPTED ART STAGE: Liquid Notches + Protruding Iris Cutout
          ==================================================================== */}
      <VerticalArtPanel
        currentStep={currentStep}
        currentScenario={currentScenario}
        onOpenInfo={setInfoTopic}
        onOpenScenario={() => setScenarioDialogDismissed(false)}
        onOpenChangelog={() => setChangelogOpen(true)}
        onMinimize={onMinimize}
        onClose={onClose}
      />

      {/* In-Window Modal Dialogs using genuine Iris AppDialog */}
      {dialogContainer && <>
        <ChangelogDialog open={changelogOpen} onClose={() => setChangelogOpen(false)}
          installedVersion={installedVersion} container={dialogContainer} />
        <InstallerInfoDialog
          topic={infoTopic ?? "trust"}
          open={infoTopic !== null}
          onClose={() => setInfoTopic(null)}
          container={dialogContainer}
        />

        <ProcessLockDialog
          open={currentScenario === "process-running" && !scenarioDialogDismissed}
          onCloseAppAndRetry={() => {
            if (onRetry) onRetry();
            else if (onScenarioChange) onScenarioChange("normal");
          }}
          onCancel={() => setScenarioDialogDismissed(true)}
          container={dialogContainer}
        />

        <LowDiskDialog
          open={currentScenario === "low-disk" && !scenarioDialogDismissed}
          onSelectAnotherDrive={() => {
            if (onBrowse) {
              setScenarioDialogDismissed(true);
              onBrowse();
            } else {
              setOptions({ ...options, installPath: "D:\\Programs\\Iris" });
              if (onScenarioChange) onScenarioChange("normal");
            }
            setCurrentStep("options");
          }}
          onCancel={() => setScenarioDialogDismissed(true)}
          container={dialogContainer}
          requiredBytes={diskStatus.totalRequiredBytes}
          freeBytes={diskStatus.freeBytes}
        />

      </>}
    </div>
  );
}
