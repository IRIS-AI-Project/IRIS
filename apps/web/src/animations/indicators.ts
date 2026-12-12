import { useEffect } from "react";
import { waapi } from "animejs";
import { isTestEnvironment } from "./core";

/** Legacy indicators use the same Anime.js lifecycle as authored Iris controls. */
export function useIndicatorAnimations() {
  useEffect(() => {
    if (isTestEnvironment()) return;
    const media = window.matchMedia("(prefers-reduced-motion: reduce)");
    const spinning = new Map<HTMLElement | SVGElement, ReturnType<typeof waapi.animate>>();
    const entered = new WeakSet<Element>();
    const spinSelector = ".spin, .is-spinning, .stt-capture-spinner";
    const fadeSelector = ".assistant-thinking, .chat-subtitle-status, .memory-action-menu > div, .token-popover-portal, .bklit-chart-tooltip, .avatar-dev-studio-window, .avatar-dev-statusbar";
    const selector = `${spinSelector}, ${fadeSelector}`;
    const pending = new Set<Element>();
    let frame: number | undefined;
    const discover = (root: Element) => {
      if (root.matches(selector)) pending.add(root);
      root.querySelectorAll(selector).forEach(element => pending.add(element));
    };
    const update = () => {
      frame = undefined;
      const suspended = document.hidden || media.matches;
      for (const [element, motion] of spinning) {
        if (!element.isConnected || !element.matches(spinSelector) || element.closest("[hidden]") || suspended) {
          motion.revert(); spinning.delete(element);
        }
      }
      if (!suspended) {
        for (const element of pending) {
          if (!(element instanceof HTMLElement || element instanceof SVGElement) || !element.isConnected || element.closest("[hidden]")) continue;
          if (element.matches(spinSelector) && !spinning.has(element)) {
            spinning.set(element, waapi.animate(element, { rotate: [0, 360], duration: 1000, ease: "linear", loop: true }));
          }
          if (element.matches(fadeSelector) && !entered.has(element)) {
            entered.add(element);
            waapi.animate(element, { opacity: [0, 1], duration: 180, ease: "outQuad" });
          }
        }
      }
      pending.clear();
    };
    const schedule = () => { frame ??= requestAnimationFrame(update); };
    const observer = new MutationObserver(records => {
      let checkSpinners = false;
      for (const record of records) {
        if (record.type === "childList") {
          record.addedNodes.forEach(node => { if (node instanceof Element) discover(node); });
          checkSpinners ||= record.removedNodes.length > 0;
        } else if (record.target instanceof Element) {
          if (record.attributeName === "hidden") {
            if (record.target.hasAttribute("hidden")) checkSpinners = true;
            else discover(record.target);
          } else {
            if (record.target.matches(selector)) pending.add(record.target);
            if (record.target.matches(".memory-action-menu")) discover(record.target);
            checkSpinners ||= spinning.has(record.target as HTMLElement | SVGElement);
          }
        }
      }
      if (pending.size || (checkSpinners && spinning.size)) schedule();
    });
    observer.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ["class", "hidden"] });
    const refreshVisibility = () => {
      if (!document.hidden && !media.matches) discover(document.body);
      if (frame !== undefined) cancelAnimationFrame(frame);
      update();
    };
    document.addEventListener("visibilitychange", refreshVisibility);
    media.addEventListener("change", refreshVisibility);
    refreshVisibility();
    return () => {
      observer.disconnect();
      if (frame !== undefined) cancelAnimationFrame(frame);
      document.removeEventListener("visibilitychange", refreshVisibility);
      media.removeEventListener("change", refreshVisibility);
      spinning.forEach(motion => motion.revert());
    };
  }, []);
}
