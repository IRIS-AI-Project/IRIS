import { useLayoutEffect, useState, type RefObject } from "react";
import { audioAnalyzer } from "./audio-analyzer";
import type { IrisMouth } from "./components/IrisSprite";
import type { TTSStreamPlayer } from "./voice-live";

const rhythm: IrisMouth[] = ["slight", "round", "wide", "slight", "neutral", "wide", "round", "slight"];

export function useIrisMouth(
  speaking: boolean,
  media: HTMLAudioElement | null,
  player: RefObject<TTSStreamPlayer | null>,
): IrisMouth {
  const [mouth, setMouth] = useState<IrisMouth>("neutral");

  useLayoutEffect(() => {
    setMouth("neutral");
    if (!speaking) return;

    const started = performance.now();
    const update = () => {
      const synthesis = window.speechSynthesis;
      const browserSpeech = synthesis?.speaking && !synthesis.paused;
      const mediaPlaying = media && !media.paused && !media.ended && !media.muted &&
        media.readyState >= HTMLMediaElement.HAVE_FUTURE_DATA;
      const playing = mediaPlaying || player.current?.isPlaying;
      if (!playing && !browserSpeech) {
        setMouth("neutral");
        return;
      }
      if (!playing || !audioAnalyzer.canSample) {
        setMouth(rhythm[Math.floor((performance.now() - started) / 85) % rhythm.length]);
        return;
      }
      const { level, low, mid } = audioAnalyzer.getAudioBands();
      setMouth(level < 0.023 ? "neutral" : level < 0.1 ? "slight" : low > mid * 0.95 ? "round" : "wide");
    };
    const close = () => setMouth("neutral");
    const stopEvents = ["pause", "ended", "error", "waiting", "emptied"];
    stopEvents.forEach(event => media?.addEventListener(event, close));
    update();
    const timer = setInterval(update, 40);
    return () => {
      clearInterval(timer);
      stopEvents.forEach(event => media?.removeEventListener(event, close));
    };
  }, [speaking, media, player]);

  return speaking ? mouth : "neutral";
}
