import { describe, expect, it } from "vitest";
import disk from "../public/avatar-2d/poses/manifest.json";
import {
  DEFAULT_POSE_MANIFEST,
  defaultSupportFacing,
  isNearBottomSupport,
  resolveFacing,
  resolvePoseFrame,
  sequenceDurationMs,
} from "./iris-poses";

describe("iris-poses helpers & manifest", () => {
  it("matches the generated manifest.json on disk", () => {
    expect(disk.canvas).toEqual({ width: 96, height: 144, chestHeight: 74 });
    expect(disk.reference.usedAsIdleReplacement).toBe(false);
    expect(Object.keys(disk.frames)).toHaveLength(10);
    expect(Object.keys(disk.alternates)).toEqual(["landing_a1_alt"]);

    // Shared seat contact line between landing and sitting poses.
    for (const id of ["landing_a1_touchdown", "landing_a2_settle", "sit_s0", "sit_s1"] as const) {
      expect(disk.frames[id].anchor.y).toBe(85);
      expect(disk.frames[id].anchor.kind).toBe("seat");
    }

    // Face overlay only on poses whose head coordinates match standing idle.
    expect(disk.frames.hold_d0.faceOverlay).toBe(true);
    expect(disk.frames.hold_d1.faceOverlay).toBe(true);
    expect(disk.frames.sit_s0.faceOverlay).toBe(true);
    expect(disk.frames.sit_s1.faceOverlay).toBe(true);
    expect(disk.frames.flight_f1.faceOverlay).toBe(false);
    expect(disk.frames.flight_f2.faceOverlay).toBe(false);
    expect(disk.frames.flight_f3.faceOverlay).toBe(false);
    expect(disk.frames.landing_a1_touchdown.faceOverlay).toBe(false);
    expect(disk.frames.landing_a2_settle.faceOverlay).toBe(false);
    expect(disk.frames.lie_l0.faceOverlay).toBe(false);

    expect(Object.keys(disk.frames)).toEqual(Object.keys(DEFAULT_POSE_MANIFEST.frames));
    expect(disk.sequences).toEqual(DEFAULT_POSE_MANIFEST.sequences);
  });

  it("keeps previous facing inside deadzone to avoid flickering near center", () => {
    expect(resolveFacing("right", 510, 500, 24)).toBe("right");
    expect(resolveFacing("left", 510, 500, 24)).toBe("left");
    expect(resolveFacing("right", 470, 500, 24)).toBe("left");
    expect(resolveFacing("left", 530, 500, 24)).toBe("right");
  });

  it("faces inward on support edges and keeps previous facing near screen center", () => {
    expect(defaultSupportFacing(900, 1000, "right", 40)).toBe("left");
    expect(defaultSupportFacing(100, 1000, "left", 40)).toBe("right");
    expect(defaultSupportFacing(510, 1000, "left", 40)).toBe("left");
    expect(defaultSupportFacing(490, 1000, "right", 40)).toBe("right");
  });

  it("detects bottom desktop support band accurately", () => {
    const work = { x: 0, y: 0, width: 1200, height: 800 };
    expect(isNearBottomSupport({ x: 300, y: 512, width: 192, height: 288 }, work)).toBe(true);
    expect(isNearBottomSupport({ x: 300, y: 400, width: 192, height: 288 }, work)).toBe(true);
    expect(isNearBottomSupport({ x: 300, y: 200, width: 192, height: 288 }, work)).toBe(false);
  });

  it("resolves looping and non-looping pose sequences accurately", () => {
    const f0 = resolvePoseFrame(DEFAULT_POSE_MANIFEST, "flight", 0);
    expect(f0.frameId).toBe("flight_f1");
    expect(f0.done).toBe(false);

    const f1 = resolvePoseFrame(DEFAULT_POSE_MANIFEST, "flight", 150);
    expect(f1.frameId).toBe("flight_f2");
    expect(f1.done).toBe(false);

    const fEnd = resolvePoseFrame(DEFAULT_POSE_MANIFEST, "flight", sequenceDurationMs(DEFAULT_POSE_MANIFEST, "flight") + 50);
    expect(fEnd.frameId).toBe("flight_f3");
    expect(fEnd.done).toBe(true);

    const holdLoop = resolvePoseFrame(DEFAULT_POSE_MANIFEST, "hold", 300);
    expect(holdLoop.frameId).toBe("hold_d1");
    expect(holdLoop.done).toBe(false);
  });
});
