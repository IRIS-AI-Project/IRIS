import { useLayoutEffect } from "react";
import { observeScrollEdgeFade } from "./useScrollEdgeFade";

// Actual content viewports, including body portals and responsive workspaces.
// Keep shells and editable controls out: their material/focus must stay intact.
export const scrollEdgeFadeSelector = [
  ".workspace", ".sidebar", ".message-list", ".search-results",
  ".history-list", ".journal-messages-container", ".avatar-dev-content-pane",
  ".settings-navigation-scroll", ".settings-content", ".setup-page", ".changelog-article",
  ".state-sidebar-panels", ".state-timeline-scroll", ".mood-causes ul",
  ".custom-select-dropdown", ".desktop-avatar-popover-body", ".expense-breakdown-legend",
  ".notification-stack", ".notification-details", ".spotlight-results-area",
  ".first-conversation-setup", ".document-attachment-details", ".document-source-text",
  ".memory-context-details", ".token-dialog-body", ".token-json-viewer",
  ".event-list", ".coding-events-list", ".inspect-pre",
  // Includes inline preparation logs as well as lazy-loaded diagnostic JSON.
  "pre",
  ".startup-content",
].join(", ");

export function installScrollEdgeFades(root: HTMLElement) {
  const attached = new Map<HTMLElement, () => void>();
  const added = new Set<Element>();
  const changed = new Set<Element>();
  let removed = false;
  let frame: number | undefined;
  const reconcile = (element: Element) => {
    if (!(element instanceof HTMLElement)) return;
    if (element.matches(scrollEdgeFadeSelector) && root.contains(element)) {
      if (!attached.has(element)) attached.set(element, observeScrollEdgeFade(element));
    } else if (attached.has(element)) {
      attached.get(element)?.();
      attached.delete(element);
    }
  };
  const scan = (element: Element) => {
    if (!root.contains(element)) return;
    reconcile(element);
    element.querySelectorAll(scrollEdgeFadeSelector).forEach(reconcile);
  };
  const refresh = () => {
    frame = undefined;
    if (removed) {
      for (const [viewport, dispose] of attached) {
        if (!root.contains(viewport)) { dispose(); attached.delete(viewport); }
      }
    }
    for (const element of added) scan(element);
    for (const element of changed) reconcile(element);
    added.clear();
    changed.clear();
    removed = false;
  };
  const mutations = new MutationObserver(records => {
    for (const record of records) {
      if (record.type === "childList") {
        record.addedNodes.forEach(node => { if (node instanceof Element) added.add(node); });
        removed ||= Array.from(record.removedNodes).some(node => node instanceof Element);
      } else if (record.target instanceof HTMLElement) {
        if (attached.has(record.target) || record.target.matches(scrollEdgeFadeSelector)) changed.add(record.target);
      }
    }
    if (removed || added.size || changed.size) frame ??= requestAnimationFrame(refresh);
  });
  mutations.observe(root, { subtree: true, childList: true, attributes: true, attributeFilter: ["class"] });
  scan(root);
  return () => {
    mutations.disconnect();
    if (frame !== undefined) cancelAnimationFrame(frame);
    for (const dispose of attached.values()) dispose();
    attached.clear();
  };
}

/** Covers route changes and dialogs portalled outside the application root. */
export function ScrollEdgeFades() {
  useLayoutEffect(() => installScrollEdgeFades(document.body), []);
  return null;
}
