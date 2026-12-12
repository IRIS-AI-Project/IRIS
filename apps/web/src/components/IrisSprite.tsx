import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import {
  DEFAULT_POSE_MANIFEST,
  IRIS_WAIST_HEIGHT,
  groundedPoseOffset,
  loadPoseManifest,
  normalizeIrisAngle,
  rotatedCanvasBounds,
  resolvePoseFrame,
  type IrisGrounding,
  type IrisFacing,
  type IrisPose,
  type IrisPoseManifest,
} from "../iris-poses";
import type { VoiceState } from "../types";
import "./IrisSprite.css";

const folders = {
  neutral: "00_neutral",
  half: "01_eyes_half",
  closed: "02_eyes_closed",
  listening: "03_eyes_listening",
  thinking: "04_eyes_thinking",
  slight: "05_mouth_slight",
  wide: "06_mouth_wide",
  round: "07_mouth_round",
} as const;

type Face = keyof typeof folders;
export type IrisMouth = "neutral" | "slight" | "wide" | "round";
export type IrisExpression = "neutral" | "listening" | "thinking" | "speaking";

const FRAME_COUNT = 13; // The supplied fourteenth frame duplicates the first.
const FRAME_MS = 140;
const BLINK_MS = 155;
const WIDTH = 96;
const FULL_HEIGHT = 144;
const DEFAULT_CSS_WIDTH = 192;
const blinkDelay = () => 2700 + Math.random() * 2800;

type Sprites = Map<string, HTMLImageElement>;
type FaceOverlays = Map<Face, HTMLCanvasElement>;
type SpriteBundle = {
  sprites: Sprites;
  faceOverlays: FaceOverlays;
  manifest: IrisPoseManifest;
};

function cssPixelValue(value: CSSProperties["left"] | CSSProperties["width"] | undefined): number | undefined {
  if (typeof value === "number") return value;
  if (typeof value !== "string" || !/^-?\d+(?:\.\d+)?(?:px)?$/.test(value.trim())) return undefined;
  return Number.parseFloat(value);
}

function addCssPixels(
  value: CSSProperties["left"] | undefined,
  offset: number,
): CSSProperties["left"] {
  const parsed = cssPixelValue(value);
  if (parsed !== undefined) return parsed + offset;
  if (offset === 0) return value;
  return `calc(${value ?? "0px"} + ${offset}px)`;
}

function snapCssPixel(
  value: CSSProperties["left"] | CSSProperties["width"] | undefined,
  devicePixelRatio: number,
): CSSProperties["left"] | CSSProperties["width"] {
  const parsed = cssPixelValue(value);
  if (parsed === undefined) return value;
  return Math.round(parsed * devicePixelRatio) / devicePixelRatio;
}

let bundleCache: Promise<SpriteBundle> | undefined;

async function decodeImage(src: string): Promise<HTMLImageElement | null> {
  const image = new Image();
  image.src = src;
  try {
    if (typeof image.decode === "function") {
      await image.decode();
    }
    return image;
  } catch {
    return null;
  }
}

function buildFaceOverlays(sprites: Sprites): FaceOverlays {
  const overlays: FaceOverlays = new Map();
  const base = sprites.get(folders.neutral + "/0");
  if (!base || typeof document === "undefined") return overlays;
  try {
    const baseCanvas = document.createElement("canvas");
    baseCanvas.width = WIDTH;
    baseCanvas.height = FULL_HEIGHT;
    const baseCtx = baseCanvas.getContext("2d", { willReadFrequently: true });
    if (!baseCtx) return overlays;
    baseCtx.drawImage(base, 0, 0, WIDTH, FULL_HEIGHT);
    const baseData = baseCtx.getImageData(0, 0, WIDTH, FULL_HEIGHT).data;

    for (const face of Object.keys(folders) as Face[]) {
      if (face === "neutral") continue;
      const variant = sprites.get(folders[face] + "/0");
      if (!variant) continue;
      const varCanvas = document.createElement("canvas");
      varCanvas.width = WIDTH;
      varCanvas.height = FULL_HEIGHT;
      const varCtx = varCanvas.getContext("2d", { willReadFrequently: true });
      if (!varCtx) continue;
      varCtx.drawImage(variant, 0, 0, WIDTH, FULL_HEIGHT);
      const varImageData = varCtx.getImageData(0, 0, WIDTH, FULL_HEIGHT);
      const varData = varImageData.data;

      const diffCanvas = document.createElement("canvas");
      diffCanvas.width = WIDTH;
      diffCanvas.height = FULL_HEIGHT;
      const diffCtx = diffCanvas.getContext("2d");
      if (!diffCtx) continue;
      const diffImageData = diffCtx.createImageData(WIDTH, FULL_HEIGHT);
      const diffData = diffImageData.data;

      for (let i = 0; i < baseData.length; i += 4) {
        if (
          varData[i] !== baseData[i] ||
          varData[i + 1] !== baseData[i + 1] ||
          varData[i + 2] !== baseData[i + 2] ||
          varData[i + 3] !== baseData[i + 3]
        ) {
          diffData[i] = varData[i];
          diffData[i + 1] = varData[i + 1];
          diffData[i + 2] = varData[i + 2];
          diffData[i + 3] = varData[i + 3];
        }
      }
      diffCtx.putImageData(diffImageData, 0, 0);
      overlays.set(face, diffCanvas);
    }
  } catch {
    // Ignore canvas pixel read errors in constrained test environments.
  }
  return overlays;
}

function loadSprites(): Promise<SpriteBundle> {
  bundleCache ??= (async () => {
    const manifest = await loadPoseManifest().catch(() => DEFAULT_POSE_MANIFEST);
    const standingRequests = Object.values(folders).flatMap(folder =>
      Array.from({ length: FRAME_COUNT }, async (_, phase) => {
        const file = folder + "/frame_" + String(phase).padStart(2, "0") + ".png";
        const image = await decodeImage(import.meta.env.BASE_URL + "avatar-2d/" + file);
        return image ? ([folder + "/" + phase, image] as const) : null;
      }),
    );
    const poseRequests = Object.entries(manifest.frames).map(async ([frameId, frame]) => {
      const image = await decodeImage(import.meta.env.BASE_URL + "avatar-2d/poses/" + frame.file);
      return image ? (["pose/" + frameId, image] as const) : null;
    });
    const entries = await Promise.all([...standingRequests, ...poseRequests]);
    const sprites: Sprites = new Map(entries.filter((entry): entry is readonly [string, HTMLImageElement] => entry !== null));
    const faceOverlays = buildFaceOverlays(sprites);
    return { sprites, faceOverlays, manifest };
  })();
  return bundleCache;
}

export function irisExpression(
  voice: VoiceState, loading: boolean, microphone: boolean, muted: boolean,
): IrisExpression {
  if (voice === "speaking") return muted ? "neutral" : "speaking";
  if (voice === "stopping" || voice === "error") return "neutral";
  if (loading || voice === "thinking") return "thinking";
  return microphone ? "listening" : "neutral";
}

export function IrisSprite({
  expression,
  mouth = "neutral",
  visible,
  chest = false,
  pose = "idle",
  facing = "right",
  grounded = false,
  angle = 0,
  pixelSnap = false,
  style,
}: {
  expression: IrisExpression;
  mouth?: IrisMouth;
  visible: boolean;
  chest?: boolean;
  pose?: IrisPose;
  facing?: IrisFacing;
  grounded?: IrisGrounding;
  angle?: number;
  pixelSnap?: boolean;
  style?: CSSProperties;
}) {
  const ref = useRef<HTMLCanvasElement>(null);
  const [bundle, setBundle] = useState<SpriteBundle>();
  const current = useRef({ expression, mouth, pose, facing, grounded, chest, angle });
  const timeline = useRef({
    elapsed: 0,
    poseElapsed: 0,
    lastPose: pose,
    blinkAt: 0,
    blinkingSince: null as number | null,
  });
  const paint = useRef<(() => void) | null>(null);
  const height = chest ? IRIS_WAIST_HEIGHT : FULL_HEIGHT;
  const poseManifest = bundle?.manifest ?? DEFAULT_POSE_MANIFEST;
  const groundedOffset = groundedPoseOffset(poseManifest, pose, grounded, chest);
  const canvasHeight = height + (grounded === "window" && pose !== "idle" ? groundedOffset.y : 0);
  const normalizedAngle = normalizeIrisAngle(angle);
  const bounds = rotatedCanvasBounds(normalizedAngle, canvasHeight);
  const styleWidth = cssPixelValue(style?.width) ?? DEFAULT_CSS_WIDTH;
  const devicePixelRatio = typeof window !== "undefined" && Number.isFinite(window.devicePixelRatio)
    && window.devicePixelRatio > 0
    ? window.devicePixelRatio
    : 1;
  const canSnap = pixelSnap && normalizedAngle === 0;
  const baseWidth = canSnap
    ? Number(snapCssPixel(styleWidth, devicePixelRatio))
    : styleWidth;
  const cssScale = baseWidth / WIDTH;
  const canvasStyle: CSSProperties = {
    ...style,
    left: addCssPixels(style?.left, bounds.x * cssScale),
    top: addCssPixels(style?.top, bounds.y * cssScale),
    width: bounds.width * cssScale,
    height: bounds.height * cssScale,
  };
  if (canSnap) {
    canvasStyle.left = snapCssPixel(style?.left, devicePixelRatio);
    canvasStyle.top = snapCssPixel(style?.top, devicePixelRatio);
    canvasStyle.width = baseWidth;
    canvasStyle.height = snapCssPixel(bounds.height * cssScale, devicePixelRatio);
  }

  useEffect(() => {
    if (!visible || bundle) return;
    let active = true;
    void loadSprites().then(loaded => { if (active) setBundle(loaded); });
    return () => { active = false; };
  }, [visible, bundle]);

  useLayoutEffect(() => {
    const poseChanged = current.current.pose !== pose;
    current.current = { expression, mouth, pose, facing, grounded, chest, angle };
    if (poseChanged) {
      timeline.current.lastPose = pose;
      timeline.current.poseElapsed = 0;
    }
    if (expression === "speaking") timeline.current.blinkingSince = null;
    paint.current?.();
  }, [expression, mouth, pose, facing, grounded, chest, angle]);

  useLayoutEffect(() => {
    const canvas = ref.current;
    const context = canvas?.getContext("2d");
    if (!visible || !canvas || !context || !bundle) return;
    const { sprites, faceOverlays, manifest } = bundle;
    const state = timeline.current;
    if (!state.blinkAt) state.blinkAt = blinkDelay();
    let lastDrawKey: string | undefined;
    let timer: ReturnType<typeof setInterval> | undefined;
    let previous = 0;

    const draw = () => {
      const { expression, mouth, pose, facing, grounded, chest: chestMode, angle } = current.current;
      const drawHeight = chestMode ? IRIS_WAIST_HEIGHT : FULL_HEIGHT;
      const { x: drawX, y: drawY } = groundedPoseOffset(manifest, pose, grounded, chestMode);
      const contentHeight = drawHeight + (grounded === "window" && pose !== "idle" ? drawY : 0);
      const drawAngle = normalizeIrisAngle(angle);
      const drawBounds = rotatedCanvasBounds(drawAngle, contentHeight);
      if (canvas.width !== drawBounds.width) canvas.width = drawBounds.width;
      if (canvas.height !== drawBounds.height) canvas.height = drawBounds.height;
      if (expression !== "speaking" && state.blinkingSince === null && state.elapsed >= state.blinkAt) {
        state.blinkingSince = state.elapsed;
        state.blinkAt = state.elapsed + blinkDelay();
      }
      const blinkAge = state.blinkingSince === null ? BLINK_MS : state.elapsed - state.blinkingSince;
      if (blinkAge >= BLINK_MS) state.blinkingSince = null;
      let face: Face = expression === "speaking" ? mouth : expression;
      if (blinkAge < BLINK_MS) face = blinkAge >= 45 && blinkAge < 110 ? "closed" : "half";

      let imageKey: string;
      let image: HTMLImageElement | undefined;
      let overlay: HTMLCanvasElement | undefined;
      let cropY = 0;
      let defaultFacing: IrisFacing = "right";

      if (pose === "idle") {
        const phase = Math.floor(state.elapsed / FRAME_MS) % FRAME_COUNT;
        const primaryKey = folders[face] + "/" + phase;
        const fallbackKey = folders.neutral + "/" + phase;
        if (sprites.has(primaryKey)) {
          imageKey = primaryKey;
          image = sprites.get(primaryKey);
        } else if (sprites.has(fallbackKey)) {
          imageKey = fallbackKey;
          image = sprites.get(fallbackKey);
        } else {
          imageKey = folders.neutral + "/0";
          image = sprites.get(imageKey);
        }
      } else {
        const resolved = resolvePoseFrame(manifest, pose, state.poseElapsed);
        const frame = resolved.frame;
        const poseKey = "pose/" + resolved.frameId;
        image = sprites.get(poseKey);
        if (!image) {
          imageKey = folders.neutral + "/0";
          image = sprites.get(imageKey);
        } else {
          imageKey = poseKey;
          defaultFacing = frame.defaultFacing;
          cropY = chestMode ? (frame.chestCropY ?? 0) : 0;
          if (frame.faceOverlay && face !== "neutral") {
            overlay = faceOverlays.get(face);
          }
        }
      }

      if (!image) return;
      const flipX = facing !== defaultFacing;
      const drawKey = `${imageKey}|${overlay ? face : "base"}|${flipX ? 1 : 0}|${cropY}|${drawHeight}|${drawX}|${drawY}|${contentHeight}|${drawAngle}|${drawBounds.x}|${drawBounds.y}|${drawBounds.width}|${drawBounds.height}`;
      if (drawKey === lastDrawKey) return;
      lastDrawKey = drawKey;

      context.imageSmoothingEnabled = false;
      context.clearRect(0, 0, drawBounds.width, drawBounds.height);
      context.save();
      if (drawAngle !== 0) {
        context.translate(-drawBounds.x, -drawBounds.y);
        context.translate(WIDTH / 2, FULL_HEIGHT / 2);
        context.rotate(drawAngle);
        context.translate(-WIDTH / 2, -FULL_HEIGHT / 2);
      }
      if (flipX) {
        context.translate(WIDTH, 0);
        context.scale(-1, 1);
      }
      context.drawImage(image, 0, cropY, WIDTH, drawHeight, drawX, drawY, WIDTH, drawHeight);
      if (overlay) {
        context.drawImage(overlay, 0, cropY, WIDTH, drawHeight, drawX, drawY, WIDTH, drawHeight);
      }
      context.restore();
    };

    const syncVisibility = () => {
      clearInterval(timer);
      if (document.hidden) return;
      previous = performance.now();
      draw();
      timer = setInterval(() => {
        const now = performance.now();
        const dt = Math.max(0, now - previous);
        state.elapsed += dt;
        state.poseElapsed += dt;
        previous = now;
        draw();
      }, 20);
    };

    paint.current = () => { if (!document.hidden) draw(); };
    syncVisibility();
    document.addEventListener("visibilitychange", syncVisibility);
    return () => {
      paint.current = null;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", syncVisibility);
    };
  }, [visible, bundle]);

  return (
    <canvas
      ref={ref}
      className="iris-sprite"
      role="img"
      aria-label="Iris"
      data-pose={pose}
      data-facing={facing}
      width={WIDTH}
      height={canvasHeight}
      hidden={!visible}
      style={style || pixelSnap || normalizedAngle !== 0 ? canvasStyle : undefined}
    />
  );
}
