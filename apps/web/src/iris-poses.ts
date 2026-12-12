import type { DesktopRect } from "./desktop-avatar";

export type IrisPose = "idle" | "hold" | "flight" | "landing" | "sit" | "lie";
export type IrisActivePose = Exclude<IrisPose, "idle">;
export type IrisFacing = "left" | "right";
export type IrisGrounding = boolean | "window";

export type IrisPoseAnchor = {
  x: number;
  y: number;
  kind: "torso" | "seat" | "surface";
};

export type IrisPoseFrame = {
  file: string;
  source: string;
  sourceSize: [number, number];
  shift: [number, number];
  anchor: IrisPoseAnchor;
  defaultFacing: IrisFacing;
  faceOverlay: boolean;
  chestCropY: number;
  bbox: { x0: number; y0: number; x1: number; y1: number; width: number; height: number };
  note?: string;
};

export type IrisPoseSequenceFrame = {
  id: string;
  ms: number;
};

export type IrisPoseSequence = {
  loop: boolean;
  frames: IrisPoseSequenceFrame[];
};

export type IrisPoseManifest = {
  version: number;
  canvas: { width: number; height: number; chestHeight: number };
  resampling: string;
  reference: {
    source: string;
    size: [number, number];
    bbox: { x0: number; y0: number; x1: number; y1: number; width: number; height: number };
    usedAsIdleReplacement: boolean;
  };
  frames: Record<string, IrisPoseFrame>;
  sequences: Record<IrisActivePose, IrisPoseSequence>;
  alternates?: Record<string, IrisPoseFrame>;
};

// The bottom pixels span columns 38–55. Pixel centers therefore average x=47.
const IDLE_FEET_CENTER_X = 47;
// The last occupied row is y=137, so its lower edge is y=138.
const IDLE_FEET_BOTTOM_Y = 138;
const ROTATION_PIVOT_Y = 72;

export type IrisCanvasBounds = { x: number; y: number; width: number; height: number };

export function normalizeIrisAngle(angle: number): number {
  if (!Number.isFinite(angle)) return 0;
  const normalized = Math.atan2(Math.sin(angle), Math.cos(angle));
  return Math.abs(normalized) < 1e-10 ? 0 : normalized;
}

export function rotatedCanvasBounds(angle: number, canvasHeight: number): IrisCanvasBounds {
  const rotation = normalizeIrisAngle(angle);
  const canvasWidth = DEFAULT_POSE_MANIFEST.canvas.width;
  if (rotation === 0) return { x: 0, y: 0, width: canvasWidth, height: canvasHeight };

  const pivotX = canvasWidth / 2;
  const pivotY = ROTATION_PIVOT_Y;
  const cosine = Math.cos(rotation);
  const sine = Math.sin(rotation);
  const corners = [
    [0, 0],
    [canvasWidth, 0],
    [0, canvasHeight],
    [canvasWidth, canvasHeight],
  ];
  const rotated = corners.map(([x, y]) => {
    const relativeX = x - pivotX;
    const relativeY = y - pivotY;
    return [
      pivotX + relativeX * cosine - relativeY * sine,
      pivotY + relativeX * sine + relativeY * cosine,
    ];
  });
  const minX = Math.floor(Math.min(...rotated.map(([x]) => x)) + 1e-10);
  const minY = Math.floor(Math.min(...rotated.map(([, y]) => y)) + 1e-10);
  const maxX = Math.ceil(Math.max(...rotated.map(([x]) => x)) - 1e-10);
  const maxY = Math.ceil(Math.max(...rotated.map(([, y]) => y)) - 1e-10);
  return { x: minX, y: minY, width: maxX - minX, height: maxY - minY };
}

export function groundedPoseOffset(
  manifest: IrisPoseManifest,
  pose: IrisPose,
  grounded: IrisGrounding,
  chest: boolean,
): { x: number; y: number } {
  if (chest) return { x: 0, y: 0 };
  if (pose === "idle") {
    return {
      x: manifest.canvas.width / 2 - IDLE_FEET_CENTER_X,
      y: grounded ? manifest.canvas.height - IDLE_FEET_BOTTOM_Y : 0,
    };
  }
  if (!grounded) return { x: 0, y: 0 };
  if (pose !== "sit" && pose !== "lie") return { x: 0, y: 0 };

  const supportFrame = pose === "lie" ? manifest.frames.lie_l0 : manifest.frames.sit_s0;
  const supportY = grounded === "window" ? supportFrame.anchor.y : supportFrame.bbox.y1 + 1;
  return { x: 0, y: manifest.canvas.height - supportY };
}

export const IRIS_WAIST_HEIGHT = 74;

export const DEFAULT_POSE_MANIFEST: IrisPoseManifest = {
  version: 1,
  canvas: { width: 96, height: 144, chestHeight: IRIS_WAIST_HEIGHT },
  resampling: "nearest_alpha128_source_contour_repair",
  reference: {
    source: "frame_13.png_c45becea.png",
    size: [96, 144],
    bbox: { x0: 10, y0: 8, x1: 84, y1: 137, width: 75, height: 130 },
    usedAsIdleReplacement: false,
  },
  frames: {
    hold_d0: {
      file: "hold_d0.png",
      source: "D0_7e266fe6.png",
      sourceSize: [960, 1440],
      shift: [0, 0],
      anchor: { x: 48, y: 62, kind: "torso" },
      defaultFacing: "right",
      faceOverlay: true,
      chestCropY: 0,
      bbox: { x0: 10, y0: 8, x1: 84, y1: 137, width: 75, height: 130 },
    },
    hold_d1: {
      file: "hold_d1.png",
      source: "D1_2ab2bb29.png",
      sourceSize: [832, 1248],
      shift: [0, 0],
      anchor: { x: 48, y: 62, kind: "torso" },
      defaultFacing: "right",
      faceOverlay: true,
      chestCropY: 0,
      bbox: { x0: 6, y0: 8, x1: 83, y1: 136, width: 78, height: 129 },
    },
    flight_f1: {
      file: "flight_f1.png",
      source: "F1_3c6f035e.png",
      sourceSize: [832, 1248],
      shift: [-5, 0],
      anchor: { x: 52, y: 61, kind: "torso" },
      defaultFacing: "right",
      faceOverlay: false,
      chestCropY: 0,
      bbox: { x0: 0, y0: 8, x1: 70, y1: 136, width: 71, height: 129 },
    },
    flight_f2: {
      file: "flight_f2.png",
      source: "F2_499299f6.png",
      sourceSize: [832, 1248],
      shift: [-5, 0],
      anchor: { x: 52, y: 61, kind: "torso" },
      defaultFacing: "right",
      faceOverlay: false,
      chestCropY: 0,
      bbox: { x0: 1, y0: 8, x1: 79, y1: 130, width: 79, height: 123 },
    },
    flight_f3: {
      file: "flight_f3.png",
      source: "F3_158e455f.png",
      sourceSize: [832, 1248],
      shift: [0, 0],
      anchor: { x: 48, y: 61, kind: "torso" },
      defaultFacing: "right",
      faceOverlay: false,
      chestCropY: 0,
      bbox: { x0: 10, y0: 8, x1: 84, y1: 130, width: 75, height: 123 },
    },
    landing_a1_touchdown: {
      file: "landing_a1_touchdown.png",
      source: "A1_8574da71.png",
      sourceSize: [832, 1248],
      shift: [0, 0],
      anchor: { x: 48, y: 85, kind: "seat" },
      defaultFacing: "right",
      faceOverlay: false,
      chestCropY: 0,
      bbox: { x0: 10, y0: 8, x1: 84, y1: 135, width: 75, height: 128 },
    },
    landing_a2_settle: {
      file: "landing_a2_settle.png",
      source: "A2_57b5a02d.png",
      sourceSize: [832, 1248],
      shift: [0, 0],
      anchor: { x: 48, y: 85, kind: "seat" },
      defaultFacing: "right",
      faceOverlay: false,
      chestCropY: 0,
      bbox: { x0: 8, y0: 10, x1: 85, y1: 135, width: 78, height: 126 },
    },
    sit_s0: {
      file: "sit_s0.png",
      source: "S0_733fa611.png",
      sourceSize: [960, 1440],
      shift: [0, 0],
      anchor: { x: 48, y: 85, kind: "seat" },
      defaultFacing: "right",
      faceOverlay: true,
      chestCropY: 0,
      bbox: { x0: 10, y0: 8, x1: 84, y1: 135, width: 75, height: 128 },
    },
    sit_s1: {
      file: "sit_s1.png",
      source: "S1_b7563e9b.png",
      sourceSize: [832, 1248],
      shift: [0, 0],
      anchor: { x: 48, y: 85, kind: "seat" },
      defaultFacing: "right",
      faceOverlay: true,
      chestCropY: 0,
      bbox: { x0: 10, y0: 8, x1: 84, y1: 135, width: 75, height: 128 },
    },
    lie_l0: {
      file: "lie_l0.png",
      source: "L0_fc8ac3b6.png",
      sourceSize: [960, 1440],
      shift: [1, 34],
      anchor: { x: 48, y: 137, kind: "surface" },
      defaultFacing: "left",
      faceOverlay: false,
      chestCropY: 74,
      bbox: { x0: 3, y0: 76, x1: 93, y1: 137, width: 91, height: 62 },
    },
  },
  sequences: {
    hold: {
      loop: true,
      frames: [
        { id: "hold_d0", ms: 260 },
        { id: "hold_d1", ms: 260 },
      ],
    },
    flight: {
      loop: false,
      frames: [
        { id: "flight_f1", ms: 130 },
        { id: "flight_f2", ms: 130 },
        { id: "flight_f3", ms: 140 },
      ],
    },
    landing: {
      loop: false,
      frames: [
        { id: "landing_a1_touchdown", ms: 120 },
        { id: "landing_a2_settle", ms: 140 },
      ],
    },
    sit: {
      loop: true,
      frames: [
        { id: "sit_s0", ms: 5600 },
        { id: "sit_s1", ms: 800 },
      ],
    },
    lie: {
      loop: true,
      frames: [{ id: "lie_l0", ms: 1000 }],
    },
  },
  alternates: {
    landing_a1_alt: {
      file: "landing_a1_alt.png",
      source: "A1_e0e8242c.png",
      sourceSize: [832, 1248],
      shift: [0, 0],
      anchor: { x: 48, y: 85, kind: "seat" },
      defaultFacing: "right",
      faceOverlay: false,
      chestCropY: 0,
      bbox: { x0: 11, y0: 8, x1: 85, y1: 135, width: 75, height: 128 },
    },
  },
};

let manifestCache: Promise<IrisPoseManifest> | undefined;

export function loadPoseManifest(): Promise<IrisPoseManifest> {
  if (typeof fetch !== "function") {
    return Promise.resolve(DEFAULT_POSE_MANIFEST);
  }
  manifestCache ??= fetch(import.meta.env.BASE_URL + "avatar-2d/poses/manifest.json")
    .then(async (response) => {
      if (!response.ok) return DEFAULT_POSE_MANIFEST;
      const parsed = (await response.json()) as Partial<IrisPoseManifest>;
      if (!parsed || !parsed.frames || !parsed.sequences) return DEFAULT_POSE_MANIFEST;
      return parsed as IrisPoseManifest;
    })
    .catch(() => DEFAULT_POSE_MANIFEST);
  return manifestCache;
}

export function resolveFacing(
  current: IrisFacing,
  targetX: number,
  centerX: number,
  deadzonePx = 24,
): IrisFacing {
  const delta = targetX - centerX;
  if (Math.abs(delta) <= deadzonePx) return current;
  return delta < 0 ? "left" : "right";
}

export function defaultSupportFacing(
  avatarCenterX: number,
  workWidth: number,
  current: IrisFacing,
  deadzonePx = 40,
): IrisFacing {
  const screenCenterX = workWidth / 2;
  const delta = screenCenterX - avatarCenterX;
  if (Math.abs(delta) <= deadzonePx) return current;
  return delta < 0 ? "left" : "right";
}

export function isNearBottomSupport(
  rect: DesktopRect,
  work: DesktopRect,
  bandDip = 140,
): boolean {
  if (rect.height <= 0 || work.height <= 0) return false;
  return rect.y + rect.height >= work.height - bandDip;
}

export function sequenceDurationMs(
  manifest: IrisPoseManifest,
  pose: IrisActivePose,
): number {
  const sequence = manifest.sequences[pose];
  return sequence.frames.reduce((total, step) => total + step.ms, 0);
}

export function resolvePoseFrame(
  manifest: IrisPoseManifest,
  pose: IrisActivePose,
  elapsedMs: number,
): { frameId: string; frame: IrisPoseFrame; done: boolean } {
  const sequence = manifest.sequences[pose];
  const total = sequenceDurationMs(manifest, pose);
  const safeElapsed = Math.max(0, elapsedMs);
  if (sequence.loop && total > 0) {
    let cursor = safeElapsed % total;
    for (const step of sequence.frames) {
      if (cursor < step.ms) {
        return { frameId: step.id, frame: manifest.frames[step.id], done: false };
      }
      cursor -= step.ms;
    }
    const first = sequence.frames[0];
    return { frameId: first.id, frame: manifest.frames[first.id], done: false };
  }

  let cursor = safeElapsed;
  for (const step of sequence.frames) {
    if (cursor < step.ms) {
      return { frameId: step.id, frame: manifest.frames[step.id], done: false };
    }
    cursor -= step.ms;
  }
  const last = sequence.frames[sequence.frames.length - 1];
  return { frameId: last.id, frame: manifest.frames[last.id], done: true };
}
