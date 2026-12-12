import { useCallback, useEffect, useRef, useState } from "react";
import type { DesktopAvatarGeometry, DesktopRect } from "../desktop-avatar";
import type { DesktopAvatarMode } from "../types";
import {
  DEFAULT_POSE_MANIFEST,
  defaultSupportFacing,
  isNearBottomSupport,
  resolveFacing,
  sequenceDurationMs,
  type IrisFacing,
  type IrisPose,
  type IrisPoseManifest,
} from "../iris-poses";

export const DEFAULT_LIE_IDLE_MS = 25_000;
const OFF_SUPPORT_FLIGHT_MS = 260;

export type UseIrisDesktopPoseOptions = {
  enabled: boolean;
  physics?: DesktopAvatarGeometry["physics"];
  desktopMode: DesktopAvatarMode;
  rect: DesktopRect;
  work: DesktopRect;
  transforming: boolean;
  hover: boolean;
  openPanel: string | null;
  speaking: boolean;
  loading: boolean;
  microphoneActive: boolean;
  cursorX: number | null;
  lieIdleMs?: number;
  manifest?: IrisPoseManifest;
  onSnapToBottomSupport?: () => void;
};

export type IrisDesktopPoseState = {
  pose: IrisPose;
  autoPose: IrisPose;
  facing: IrisFacing;
  debugPose: IrisPose | "auto";
  debugFacing: IrisFacing | "auto";
  setDebugPose: (pose: IrisPose | "auto") => void;
  setDebugFacing: (facing: IrisFacing | "auto") => void;
  playLandingPreview: () => void;
  toggleSit: () => void;
  toggleLie: () => void;
  onBottomSupport: boolean;
};

export function useIrisDesktopPose({
  enabled,
  physics,
  desktopMode,
  rect,
  work,
  transforming,
  hover,
  openPanel,
  speaking,
  loading,
  microphoneActive,
  cursorX,
  lieIdleMs = DEFAULT_LIE_IDLE_MS,
  manifest = DEFAULT_POSE_MANIFEST,
  onSnapToBottomSupport,
}: UseIrisDesktopPoseOptions): IrisDesktopPoseState {
  const [previewPose, setAutoPose] = useState<IrisPose>("idle");
  const [debugPose, setDebugPoseState] = useState<IrisPose | "auto">("auto");
  const [debugFacing, setDebugFacing] = useState<IrisFacing | "auto">("auto");
  const [autoFacing, setAutoFacing] = useState<IrisFacing>("right");

  const wasTransforming = useRef(false);
  const dragAnchorX = useRef<number | null>(null);
  const transitionTimers = useRef<Array<ReturnType<typeof setTimeout>>>([]);
  const previewTimers = useRef<Array<ReturnType<typeof setTimeout>>>([]);
  const snapRef = useRef(onSnapToBottomSupport);
  snapRef.current = onSnapToBottomSupport;

  const clearTimers = (bucket: { current: Array<ReturnType<typeof setTimeout>> }) => {
    for (const timer of bucket.current) clearTimeout(timer);
    bucket.current = [];
  };

  useEffect(() => {
    return () => {
      clearTimers(transitionTimers);
      clearTimers(previewTimers);
    };
  }, []);

  const onBottomSupport = desktopMode === "full_body" && isNearBottomSupport(rect, work);
  const avatarCenterX = rect.x + rect.width / 2;

  const physical = physics !== undefined;
  const physicsPose = physics?.pose;
  const physicsFacing = physics?.facing_left ? "left" : "right";

  // Handle drag start -> hold and drag release -> flight -> landing -> sit (or idle).
  useEffect(() => {
    if (!enabled || physical) {
      wasTransforming.current = false;
      dragAnchorX.current = null;
      clearTimers(transitionTimers);
      setAutoPose("idle");
      return;
    }

    if (transforming) {
      if (!wasTransforming.current) {
        wasTransforming.current = true;
        dragAnchorX.current = avatarCenterX;
        clearTimers(transitionTimers);
        setAutoPose("hold");
      } else if (dragAnchorX.current !== null && Math.abs(avatarCenterX - dragAnchorX.current) > 12) {
        setAutoFacing(avatarCenterX < dragAnchorX.current ? "left" : "right");
        dragAnchorX.current = avatarCenterX;
      }
      return;
    }

    if (wasTransforming.current) {
      wasTransforming.current = false;
      dragAnchorX.current = null;
      clearTimers(transitionTimers);
      if (desktopMode === "full_body" && isNearBottomSupport(rect, work)) {
        snapRef.current?.();
        const flightMs = sequenceDurationMs(manifest, "flight");
        const landingMs = sequenceDurationMs(manifest, "landing");
        setAutoPose("flight");
        transitionTimers.current.push(
          setTimeout(() => setAutoPose("landing"), flightMs),
          setTimeout(() => setAutoPose("sit"), flightMs + landingMs),
        );
      } else {
        setAutoPose("flight");
        transitionTimers.current.push(setTimeout(() => setAutoPose("idle"), OFF_SUPPORT_FLIGHT_MS));
      }
    }
  }, [enabled, physical, transforming, desktopMode, rect, work, avatarCenterX, manifest]);

  // Keep sit/lie valid only while full_body stays on bottom support.
  useEffect(() => {
    if (!enabled || physical) return;
    if ((previewPose === "sit" || previewPose === "lie") && (desktopMode !== "full_body" || !onBottomSupport)) {
      setAutoPose("idle");
    }
  }, [enabled, physical, previewPose, desktopMode, onBottomSupport]);

  // Idle sitting settles into lying down after calm inactivity; activity wakes Iris back up.
  const activeInteraction = speaking || loading || microphoneActive || openPanel !== null;
  useEffect(() => {
    if (!enabled || physical || debugPose !== "auto") return;
    if (previewPose === "lie" && activeInteraction) {
      setAutoPose(onBottomSupport ? "sit" : "idle");
      return;
    }
    if (previewPose !== "sit" || !onBottomSupport || activeInteraction || hover || transforming) {
      return;
    }
    const timer = setTimeout(() => setAutoPose("lie"), lieIdleMs);
    return () => clearTimeout(timer);
  }, [
    enabled,
    physical,
    debugPose,
    previewPose,
    onBottomSupport,
    activeInteraction,
    hover,
    transforming,
    lieIdleMs,
  ]);

  // Shared facing rule with deadzone hysteresis to avoid flipping near the center.
  useEffect(() => {
    if (!enabled || debugFacing !== "auto") return;
    if (physical) {
      if ((physicsPose === "standing" || physicsPose === "sitting") && hover && cursorX !== null) {
        setAutoFacing(current => resolveFacing(current, cursorX, avatarCenterX, 24));
      } else {
        setAutoFacing(physicsFacing);
      }
      return;
    }
    if (transforming) return;
    if ((hover || openPanel !== null) && cursorX !== null && rect.width > 0) {
      setAutoFacing(current => resolveFacing(current, cursorX, avatarCenterX, 24));
      return;
    }
    const pose = debugPose === "auto" ? previewPose : debugPose;
    if ((pose === "sit" || pose === "lie" || onBottomSupport) && work.width > 0 && rect.width > 0) {
      setAutoFacing(current => defaultSupportFacing(avatarCenterX, work.width, current, 40));
    }
  }, [
    enabled,
    debugFacing,
    physical,
    physicsPose,
    physicsFacing,
    debugPose,
    previewPose,
    transforming,
    hover,
    openPanel,
    cursorX,
    avatarCenterX,
    rect.width,
    work.width,
    onBottomSupport,
  ]);

  const setDebugPose = useCallback((next: IrisPose | "auto") => {
    clearTimers(previewTimers);
    setDebugPoseState(next);
  }, []);

  const playLandingPreview = useCallback(() => {
    clearTimers(previewTimers);
    const holdMs = 260;
    const flightMs = sequenceDurationMs(manifest, "flight");
    const landingMs = sequenceDurationMs(manifest, "landing");
    setDebugPoseState("hold");
    previewTimers.current.push(
      setTimeout(() => setDebugPoseState("flight"), holdMs),
      setTimeout(() => setDebugPoseState("landing"), holdMs + flightMs),
      setTimeout(() => setDebugPoseState("sit"), holdMs + flightMs + landingMs),
    );
  }, [manifest]);

  const toggleSit = useCallback(() => {
    clearTimers(previewTimers);
    setDebugPoseState(current => (current === "sit" ? "auto" : "sit"));
  }, []);

  const toggleLie = useCallback(() => {
    clearTimers(previewTimers);
    setDebugPoseState(current => (current === "lie" ? "auto" : "lie"));
  }, []);

  const physicalPoses = { standing: "idle", held: "flight", falling: "flight", settling: "flight", sitting: "sit", lying: "lie" } as const;
  const uprightLanding = physicsPose === "settling" && Math.abs(physics?.angle ?? 0) < 0.045;
  const autoPose = uprightLanding ? "idle" : physicsPose ? physicalPoses[physicsPose] : previewPose;
  const pose = debugPose === "auto" ? autoPose : debugPose;
  const facing = debugFacing === "auto" ? autoFacing : debugFacing;

  return {
    pose,
    autoPose,
    facing,
    debugPose,
    debugFacing,
    setDebugPose,
    setDebugFacing,
    playLandingPreview,
    toggleSit,
    toggleLie,
    onBottomSupport,
  };
}
