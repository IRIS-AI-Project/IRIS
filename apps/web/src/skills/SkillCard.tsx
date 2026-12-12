import { useId, useLayoutEffect, useRef, type ReactNode } from "react";
import { animate, isTestEnvironment, prefersReducedMotion } from "../animations";
import { DisclosureTrigger } from "../components/Disclosure";
import type { CustomIconComponent } from "../CustomIcons";
import type { SkillId } from "./useSkillsCatalog";

export interface SkillCardDisclosure {
  materialKey: string;
  label: string;
  open: boolean;
  onToggle: () => void;
  content: ReactNode;
  regionLabel?: string;
}

export interface SkillCardProps {
  id: SkillId;
  title: string;
  description: string;
  icon: CustomIconComponent;
  state: "active" | "warning" | "idle";
  surface: 1 | 2 | 3 | 4;
  status?: string;
  statusTone?: "active" | "warning";
  note?: string;
  config?: ReactNode;
  error?: ReactNode;
  actions?: ReactNode;
  disclosure?: SkillCardDisclosure;
}

export function SkillCard({
  id,
  title,
  description,
  icon: Icon,
  state,
  surface,
  status,
  statusTone,
  note,
  config,
  error,
  actions,
  disclosure,
}: SkillCardProps) {
  const panelId = useId();
  const triggerId = `${panelId}-trigger`;
  const overlayOpen = Boolean(disclosure?.open);
  const mainFaceRef = useRef<HTMLDivElement>(null);
  const settingsFaceRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const mountedRef = useRef(false);

  useLayoutEffect(() => {
    if (!disclosure) {
      mountedRef.current = false;
      return;
    }
    if (!overlayOpen && settingsFaceRef.current?.contains(document.activeElement)) {
      triggerRef.current?.focus();
    }
    if (!mountedRef.current) {
      mountedRef.current = true;
      return;
    }
    if (isTestEnvironment()) return;
    const target = overlayOpen ? settingsFaceRef.current : mainFaceRef.current;
    if (!target) return;
    const reduced = prefersReducedMotion();
    const motion = animate(target, {
      opacity: [0, 1],
      translateY: reduced ? 0 : [4, 0],
      duration: reduced ? 100 : 180,
      ease: "outQuad",
      onComplete: () => {
        target.style.removeProperty("opacity");
        target.style.removeProperty("transform");
      },
    });
    return () => {
      motion.revert();
    };
  }, [overlayOpen, Boolean(disclosure)]);

  return (
    <article
      className={`skills-card skills-reveal${overlayOpen ? " is-settings-open" : ""}`}
      data-state={state}
      data-surface={surface}
      aria-labelledby={`skill-${id}`}
    >
      <div className={`skills-card-stage${disclosure ? " has-overlay" : ""}`}>
        <div
          ref={mainFaceRef}
          className="skills-card-face skills-card-face--main"
          aria-hidden={overlayOpen || undefined}
          inert={overlayOpen || undefined}
        >
          <header className="skills-card-header">
            <div className="skills-card-identity">
              <span className="skills-card-icon" aria-hidden="true">
                <Icon size={22} />
              </span>
              <h2 id={`skill-${id}`}>{title}</h2>
            </div>
            {status && (
              <span
                className={statusTone ? `settings-status-pill is-${statusTone}` : "settings-status-pill"}
                role="status"
              >
                {status}
              </span>
            )}
          </header>
          <div className="skills-card-body">
            <p className="skills-card-description">{description}</p>
            {note && <p className="skills-card-note">{note}</p>}
            {config}
          </div>
        </div>

        {disclosure && (
          <div
            ref={settingsFaceRef}
            id={panelId}
            className="skills-card-face skills-card-face--settings"
            role="region"
            aria-label={disclosure.regionLabel ?? disclosure.label}
            aria-hidden={!overlayOpen || undefined}
            inert={!overlayOpen || undefined}
          >
            {disclosure.content}
          </div>
        )}
      </div>

      {error}

      {(actions || disclosure) && (
        <footer className="skills-card-footer">
          <div className="skills-card-controls">
            {actions && <div className="skills-card-actions">{actions}</div>}
            {disclosure && (
              <DisclosureTrigger
                ref={triggerRef}
                id={triggerId}
                materialKey={disclosure.materialKey}
                className="skills-details-toggle"
                open={disclosure.open}
                aria-controls={panelId}
                onClick={disclosure.onToggle}
              >
                {disclosure.label}
              </DisclosureTrigger>
            )}
          </div>
        </footer>
      )}
    </article>
  );
}
