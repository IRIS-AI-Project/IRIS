import { useEffect, useRef } from "react";
import { animate, isTestEnvironment, type Animation } from "../animations";
import floraLeft from "../../../../assets/startup-flora-left.webp";
import floraRight from "../../../../assets/startup-flora-right.webp";
import "./ChatWelcomeScenery.css";

/** Transparent scenery stays behind the seated welcome illustration. */
export function ChatWelcomeScenery({ active }: { active: boolean }) {
  const rootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const root = rootRef.current;
    if (!root || !active || isTestEnvironment()) return;
    const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
    let animations: Animation[] = [];
    const sync = () => {
      animations.forEach(animation => animation.revert());
      animations = [];
      if (!active || document.hidden || motion.matches) return;
      root.querySelectorAll<HTMLImageElement>("img").forEach((plant, index) => {
        const sign = index === 0 ? 1 : -1;
        animations.push(animate(plant, {
          rotate: [0, sign * 0.7, 0],
          translateX: [0, sign * 3, 0],
          duration: index === 0 ? 16000 : 19000,
          ease: "inOutSine",
          loop: true,
        }));
      });
    };
    sync();
    document.addEventListener("visibilitychange", sync);
    motion.addEventListener("change", sync);
    return () => {
      document.removeEventListener("visibilitychange", sync);
      motion.removeEventListener("change", sync);
      animations.forEach(animation => animation.revert());
    };
  }, [active]);

  return <div ref={rootRef} className="chat-welcome-scenery" aria-hidden="true">
    <div className="chat-welcome-depth" />
    <div className="chat-welcome-flora chat-welcome-flora-left">
      <img src={floraLeft} alt="" draggable={false} loading={active ? "eager" : "lazy"} decoding="async" />
    </div>
    <div className="chat-welcome-flora chat-welcome-flora-right">
      <img src={floraRight} alt="" draggable={false} loading={active ? "eager" : "lazy"} decoding="async" />
    </div>
    <div className="chat-welcome-ground" />
  </div>;
}
