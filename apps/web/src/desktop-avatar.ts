import { invoke } from "@tauri-apps/api/core";
import type { AvatarOverlaySettings, DesktopAvatarLayout, DesktopAvatarMode } from "./types";
export type DesktopRect = { x: number; y: number; width: number; height: number };
export type DesktopMonitor = { id: string; name: string; area: DesktopRect; scale: number; primary: boolean };
export type DesktopAvatarGeometry = {
  desktop_mode: DesktopAvatarMode; monitor: DesktopMonitor; rect: DesktopRect;
  layout: DesktopAvatarLayout; transforming: boolean; commit: boolean;
  physics?: {
    pose: "standing" | "held" | "falling" | "settling" | "sitting" | "lying";
    facing_left: boolean;
    ground_offset: number;
    angle: number;
    viewport: DesktopRect;
    scale: number;
  };
};
export const getDesktopAvatarMonitors = () => invoke<DesktopMonitor[]>("get_desktop_avatar_monitors");
export const configureDesktopAvatar = (config: AvatarOverlaySettings) => invoke<DesktopAvatarGeometry | null>("configure_desktop_avatar", { config });
export function localAvatarRect(g: DesktopAvatarGeometry): DesktopRect {
  const { viewport: area, scale } = g.physics ?? { viewport: g.monitor.area, scale: g.monitor.scale };
  return { x: (g.rect.x-area.x)/scale, y: (g.rect.y-area.y)/scale,
    width: g.rect.width/scale, height: g.rect.height/scale };
}
export function localAvatarWorkArea(g: DesktopAvatarGeometry): DesktopRect {
  const { viewport, scale } = g.physics ?? { viewport: g.monitor.area, scale: g.monitor.scale };
  const area = g.monitor.area;
  return { x: (area.x - viewport.x) / scale, y: (area.y - viewport.y) / scale,
    width: area.width / scale, height: area.height / scale };
}
export function placePanel(avatar: DesktopRect, width: number, height: number, work: DesktopRect): DesktopRect {
  const gap = 12;
  width = Math.min(width, work.width-gap*2);
  const controls = desktopAvatarControls(avatar, work);
  let x = controls.left.x-width-gap;
  let y = controls.left.y;
  if (x < work.x + gap) {
    x = controls.left.x;
    const below = y+controls.left.height+gap;
    const above = y-height-gap;
    const between = controls.left.x+controls.left.width+gap;
    const right = controls.right.x+controls.right.width+gap;
    if (below+height <= work.y+work.height-gap) y = below;
    else if (above >= work.y+gap) y = above;
    else if (between+width <= controls.right.x-gap) x = between;
    else if (right+width <= work.width-gap) x = right;
    else y = below;
  }
  return { x: Math.max(work.x+gap, Math.min(x,work.x+work.width-width-gap)),
    y: Math.max(work.y+gap, Math.min(y,work.y+work.height-height-gap)), width, height };
}

/** Controls stay inside the existing Unity bounds; no window resize is needed. */
export function desktopAvatarControls(avatar: DesktopRect, work: DesktopRect) {
  const size = Math.max(44, Math.min(56, Math.round(avatar.height*.11), Math.floor((avatar.width-4)/2)));
  const gap = Math.round(size*.23);
  const inset = Math.min(8, Math.max(0, (avatar.width-size*2-4)/2));
  const y = Math.max(work.y+6, Math.min(avatar.y+avatar.height*.12, work.y+work.height-size*2-gap-6));
  return {
    size, gap,
    left: { x: Math.max(work.x, avatar.x+inset), y, width: size, height: size*2+gap },
    right: { x: Math.max(work.x, Math.min(avatar.x+avatar.width-inset-size, work.x+work.width-size)), y, width: size, height: size*2 },
  };
}
