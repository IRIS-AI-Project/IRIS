// @vitest-environment jsdom
import "@testing-library/jest-dom/vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mock = vi.hoisted(() => ({
  listeners: new Map<string, (event: { payload: any }) => void>(),
  invoke: vi.fn(),
  overlay: vi.fn(),
  update: vi.fn(),
  drawCalls: [] as Array<{
    src: string; sx: number; sy: number; sw: number; sh: number;
    dx: number; dy: number; dw: number; dh: number; scaleX: number;
  }>,
  translateCalls: [] as Array<[number, number]>,
  rotateCalls: [] as number[],
  currentScaleX: 1,
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: mock.invoke }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, callback: (event: { payload: any }) => void) => {
    mock.listeners.set(name, callback);
    return () => mock.listeners.delete(name);
  }),
}));
vi.mock("../api", () => ({
  getAvatarOverlay: mock.overlay,
  updateAvatarOverlay: mock.update,
  WS_EVENTS_URL: "ws://test/events",
  requestJson: vi.fn(async () => ({})),
}));

import { DesktopAvatar } from "./DesktopAvatar";
import { IrisSprite } from "./IrisSprite";
import { DEFAULT_POSE_MANIFEST } from "../iris-poses";

const layout = { monitor: "primary", x_ratio: 0.75, y_ratio: 1, height_dip: 288 };
const overlay = {
  visible: true,
  always_on_top: true,
  locked: false,
  desktop_mode: "full_body" as const,
  layouts: { full_body: layout },
  subtitles_enabled: true,
  subtitle_position: "above" as const,
  scale: 1,
  monitor: "primary",
  x: 0,
  y: 0,
  width: 640,
  height: 720,
};
const baseGeometry = {
  desktop_mode: "full_body" as const,
  monitor: {
    id: "primary",
    name: "Test",
    area: { x: 0, y: 0, width: 1024, height: 760 },
    scale: 1,
    primary: true,
  },
  rect: { x: 750, y: 472, width: 192, height: 288 },
  layout,
  transforming: false,
  commit: false,
};
const conversation = {
  session_id: "session",
  ready: true,
  loading: false,
  document_busy: false,
  microphone_active: false,
  microphone_starting: false,
  sound_muted: false,
  voice_state: "idle" as const,
  cue: "",
  error: null,
};

function emit(name: string, payload: unknown) {
  mock.listeners.get(name)?.({ payload });
}

describe("IrisSprite & 2D desktop pose integration", () => {
  beforeEach(() => {
    mock.listeners.clear();
    mock.invoke.mockReset();
    mock.update.mockReset();
    mock.drawCalls = [];
    mock.translateCalls = [];
    mock.rotateCalls = [];
    mock.currentScaleX = 1;
    mock.overlay.mockResolvedValue(overlay);
    mock.update.mockImplementation(async (patch) => ({ ...overlay, ...patch }));
    mock.invoke.mockImplementation(async (name) => {
      if (name === "configure_desktop_avatar") return baseGeometry;
      return undefined;
    });

    vi.stubGlobal("WebSocket", class {
      close() {}
    });
    vi.stubGlobal("fetch", vi.fn(async () => ({
      ok: true,
      json: async () => DEFAULT_POSE_MANIFEST,
    })));
    vi.stubGlobal("Image", class {
      src = "";
      decode = async () => {};
    });

    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(() => {
      return {
        imageSmoothingEnabled: true,
        clearRect: vi.fn(),
        save: vi.fn(() => { mock.currentScaleX = 1; }),
        translate: vi.fn((x: number, y: number) => mock.translateCalls.push([x, y])),
        rotate: vi.fn((angle: number) => mock.rotateCalls.push(angle)),
        scale: vi.fn((sx: number) => { mock.currentScaleX = sx; }),
        restore: vi.fn(() => { mock.currentScaleX = 1; }),
        drawImage: vi.fn((img: { src?: string }, ...args: number[]) => {
          const [sx, sy, sw, sh, dx, dy, dw, dh] = args.length >= 8
            ? args
            : [0, 0, args[2], args[3], args[0], args[1], args[2], args[3]];
          mock.drawCalls.push({
            src: img?.src ?? "canvas",
            sx,
            sy,
            sw,
            sh,
            dx,
            dy,
            dw,
            dh,
            scaleX: mock.currentScaleX,
          });
        }),
        getImageData: vi.fn(() => ({ data: new Uint8ClampedArray(96 * 144 * 4) })),
        createImageData: vi.fn(() => ({ data: new Uint8ClampedArray(96 * 144 * 4) })),
        putImageData: vi.fn(),
      } as unknown as CanvasRenderingContext2D;
    });
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    document.body.classList.remove("desktop-avatar-body");
  });

  it("renders standing idle, waist chest crop, hiding, and horizontal mirroring without changing size", async () => {
    const { rerender } = render(
      <IrisSprite visible expression="neutral" pose="idle" facing="right" chest={false} />,
    );
    const canvas = screen.getByRole("img", { name: "Iris" });
    expect(canvas).toHaveAttribute("width", "96");
    expect(canvas).toHaveAttribute("height", "144");
    expect(canvas).toHaveAttribute("data-pose", "idle");
    expect(canvas).toHaveAttribute("data-facing", "right");

    // Wait for sprite preload promise to resolve and initial draw.
    await act(async () => {});
    expect(mock.drawCalls.some(c => c.src.includes("00_neutral/frame_00.png") && c.scaleX === 1)).toBe(true);

    // Mirror left keeps exact 96x144 size and flips horizontally.
    rerender(<IrisSprite visible expression="neutral" pose="idle" facing="left" chest={false} />);
    await act(async () => {});
    expect(canvas).toHaveAttribute("width", "96");
    expect(canvas).toHaveAttribute("height", "144");
    expect(mock.drawCalls.some(c => c.src.includes("00_neutral/frame_00.png") && c.scaleX === -1)).toBe(true);

    // Waist mode crops height to 74 and lie_l0 uses chestCropY=74.
    rerender(<IrisSprite visible expression="neutral" pose="lie" facing="right" chest={true} />);
    await act(async () => {});
    expect(canvas).toHaveAttribute("width", "96");
    expect(canvas).toHaveAttribute("height", "74");
    expect(mock.drawCalls.some(c => c.src.includes("poses/lie_l0.png") && c.sy === 74 && c.sh === 74 && c.scaleX === -1)).toBe(true);

    // Hiding sets hidden attribute.
    rerender(<IrisSprite visible={false} expression="neutral" pose="idle" facing="right" chest={false} />);
    expect(canvas).not.toBeVisible();
  });

  it("keeps flipped grounded idle pixels on the integer pixel grid", async () => {
    vi.stubGlobal("devicePixelRatio", 1.25);
    const { rerender } = render(
      <IrisSprite visible expression="listening" pose="idle" facing="right" grounded pixelSnap
        style={{ left: 10.4, top: 20.6, width: 153.6 }} />,
    );
    const canvas = screen.getByRole("img", { name: "Iris" });
    await act(async () => {});

    expect(canvas).toHaveAttribute("width", "96");
    expect(canvas).toHaveAttribute("height", "144");
    expect(canvas.style.height).toBe("230.4px");
    expect(canvas.style.left).toBe("10.4px");
    expect(canvas.style.top).toBe("20.8px");
    expect(canvas.style.width).toBe("153.6px");

    mock.drawCalls = [];
    mock.translateCalls = [];
    rerender(
      <IrisSprite visible expression="listening" pose="idle" facing="left" grounded pixelSnap
        style={{ left: 10.4, top: 20.6, width: 153.6 }} />,
    );
    await act(async () => {});

    const blitCalls = mock.drawCalls.filter(call => call.dw === 96 && call.dh === 144);
    expect(blitCalls).toHaveLength(1);
    expect(blitCalls.map(({ dx, dy }) => [dx, dy])).toEqual([[1, 6]]);
    expect(blitCalls.every(call => call.scaleX === -1)).toBe(true);
    expect(mock.translateCalls).toContainEqual([96, 0]);
  });

  it("mirrors a pose face overlay with the same exact canvas transform", async () => {
    const { rerender } = render(
      <IrisSprite visible expression="listening" pose="sit" facing="right" />,
    );
    await act(async () => {});

    mock.drawCalls = [];
    mock.translateCalls = [];
    rerender(<IrisSprite visible expression="listening" pose="sit" facing="left" />);
    await act(async () => {});

    const blitCalls = mock.drawCalls.filter(call => call.dw === 96 && call.dh === 144);
    expect(blitCalls).toHaveLength(2);
    expect(blitCalls.map(({ dx, dy }) => [dx, dy])).toEqual([[0, 0], [0, 0]]);
    expect(blitCalls.every(call => call.scaleX === -1)).toBe(true);
    expect(mock.translateCalls).toContainEqual([96, 0]);
  });

  it("rotates around the original canvas centre and expands the CSS drawing bounds", async () => {
    render(
      <IrisSprite visible expression="neutral" pose="idle" facing="right" angle={Math.PI / 2}
        style={{ left: 100, top: 50, width: 192 }} />,
    );
    const canvas = screen.getByRole("img", { name: "Iris" });
    await act(async () => {});

    expect(canvas).toHaveAttribute("width", "144");
    expect(canvas).toHaveAttribute("height", "96");
    expect(canvas.style.left).toBe("52px");
    expect(canvas.style.top).toBe("98px");
    expect(canvas.style.width).toBe("288px");
    expect(canvas.style.height).toBe("192px");
    expect(mock.rotateCalls).toContain(Math.PI / 2);
    expect(mock.translateCalls).toContainEqual([48, 72]);
    expect(mock.translateCalls).toContainEqual([-48, -72]);
  });

  it("renders native flight, touchdown and rest poses without changing a window layout", async () => {
    vi.useFakeTimers();
    render(<DesktopAvatar />);
    await act(async () => {});
    act(() => {
      emit("desktop-avatar-render-visible", true);
      emit("desktop-avatar-conversation", conversation);
    });
    const sprite = () => screen.getByRole("img", { name: "Iris" });
    const windowLayout = { ...layout, y_ratio: 0.92 };
    const publish = (pose: string, angle = 0, ground_offset = 0, commit = false) => act(() => {
      emit("desktop-avatar-geometry", {
        ...baseGeometry,
        rect: { ...baseGeometry.rect, y: 440 },
        transforming: pose === "held",
        layout: windowLayout,
        commit,
        physics: { pose, angle, ground_offset, facing_left: false, scale: 1, viewport: baseGeometry.monitor.area },
      });
    });

    publish("held", Math.PI / 2);
    expect(sprite()).toHaveAttribute("data-pose", "flight");
    publish("falling");
    act(() => vi.advanceTimersByTime(450));
    expect(sprite()).toHaveAttribute("data-pose", "flight");
    publish("settling");
    expect(sprite()).toHaveAttribute("data-pose", "idle");
    publish("standing", 0, 0, true);
    expect(mock.update).toHaveBeenCalledWith({ layouts: { full_body: windowLayout } });

    publish("sitting", 0, 118);
    expect(sprite()).toHaveAttribute("data-pose", "sit");
    act(() => vi.advanceTimersByTime(25_000));
    expect(mock.invoke).toHaveBeenCalledWith("desktop_avatar_rest", { action: "lie" });
    publish("lying", 0, 14);
    expect(sprite()).toHaveAttribute("data-pose", "lie");
    act(() => emit("desktop-avatar-conversation", { ...conversation, loading: true }));
    expect(mock.invoke).toHaveBeenCalledWith("desktop_avatar_rest", { action: "stand" });
  });

  it("supports debug pose/facing switcher and cursor direction in DesktopAvatar", async () => {
    render(<DesktopAvatar />);
    await act(async () => {});

    act(() => {
      emit("desktop-avatar-render-visible", true);
      emit("desktop-avatar-conversation", conversation);
      emit("desktop-avatar-hover", true);
    });

    // Cursor well to the left of Iris (center x = 846) flips facing left; near center holds facing.
    act(() => emit("desktop-avatar-cursor", { x: 600, y: 500 }));
    expect(screen.getByRole("img", { name: "Iris" })).toHaveAttribute("data-facing", "left");
    act(() => emit("desktop-avatar-cursor", { x: 855, y: 500 }));
    expect(screen.getByRole("img", { name: "Iris" })).toHaveAttribute("data-facing", "left");

    // Open Tools -> expand 2D pose debug disclosure -> switch to sit & right.
    fireEvent.click(screen.getByRole("button", { name: "Инструменты" }));
    fireEvent.click(screen.getByRole("button", { name: "Позы 2D (отладка)" }));
    fireEvent.click(screen.getByRole("button", { name: "Сидит" }));
    expect(screen.getByRole("img", { name: "Iris" })).toHaveAttribute("data-pose", "sit");

    fireEvent.click(screen.getByRole("button", { name: "Вправо" }));
    expect(screen.getByRole("img", { name: "Iris" })).toHaveAttribute("data-facing", "right");
  });
});
