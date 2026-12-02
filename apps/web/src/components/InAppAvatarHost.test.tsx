// @vitest-environment jsdom

import "@testing-library/jest-dom/vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const desktop = vi.hoisted(() => ({
  isDesktopApp: vi.fn(() => true),
  listenForAvatarLayoutInvalidation: vi.fn(),
  setAvatarInAppBounds: vi.fn(),
  setAvatarInAppVisible: vi.fn(),
}));

vi.mock("../desktop", () => desktop);

import { InAppAvatarHost } from "./InAppAvatarHost";
import type { AvatarHostStatus } from "../desktop";

function avatarStatus(
  phase: AvatarHostStatus["phase"],
  error: string | null = null,
): AvatarHostStatus {
  return {
    placement: "in_app",
    running: phase !== "failed" && phase !== "not_configured" && phase !== "disabled",
    embedded: phase === "warming" || phase === "ready",
    visible: true,
    ready: phase === "ready",
    phase,
    error,
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((next) => { resolve = next; });
  return { promise, resolve };
}

describe("InAppAvatarHost", () => {
  beforeEach(() => {
    desktop.listenForAvatarLayoutInvalidation.mockResolvedValue(() => undefined);
    desktop.setAvatarInAppBounds.mockResolvedValue(undefined);
    desktop.setAvatarInAppVisible.mockResolvedValue(undefined);
    Object.defineProperty(HTMLElement.prototype, "getBoundingClientRect", {
      configurable: true,
      value: () => ({ left: 18, top: 24, width: 220, height: 360 }),
    });
  });

  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
    vi.restoreAllMocks();
  });

  it("maps the native avatar slot to physical pixels before revealing it", async () => {
    Object.defineProperty(window, "devicePixelRatio", { configurable: true, value: 1.5 });
    render(<InAppAvatarHost />);
    await vi.waitFor(() => expect(desktop.setAvatarInAppVisible).toHaveBeenCalledWith(true, expect.any(Number)));
    expect(desktop.setAvatarInAppBounds).toHaveBeenCalledWith(expect.objectContaining({
      x: 27, y: 36, width: 330, height: 540,
    }));
    const revision = desktop.setAvatarInAppBounds.mock.calls[0][0].revision;
    expect(desktop.setAvatarInAppVisible).toHaveBeenCalledWith(true, revision);
  });

  it("hides the native popup when its chat host unmounts", () => {
    const { unmount } = render(<InAppAvatarHost />);
    unmount();
    expect(desktop.setAvatarInAppVisible).toHaveBeenCalledWith(false, expect.any(Number));
  });

  it("does not reveal a popup after an in-flight bounds update unmounts", async () => {
    const bounds = deferred<void>();
    desktop.setAvatarInAppBounds.mockReturnValueOnce(bounds.promise);
    const { unmount } = render(<InAppAvatarHost />);

    unmount();
    bounds.resolve();
    await Promise.resolve();
    await Promise.resolve();

    expect(desktop.setAvatarInAppVisible).not.toHaveBeenCalledWith(true, expect.any(Number));
  });

  it("temporarily hides the native popup without letting a pending layout reveal it, then restores its bounds", async () => {
    Object.defineProperty(window, "devicePixelRatio", { configurable: true, value: 1 });
    const bounds = deferred<void>();
    desktop.setAvatarInAppBounds.mockReturnValueOnce(bounds.promise);
    const view = render(<InAppAvatarHost />);
    view.rerender(<InAppAvatarHost suspended />);
    expect(view.getByLabelText("Аватар Iris")).toHaveStyle({ visibility: "hidden" });
    expect(desktop.setAvatarInAppVisible).toHaveBeenLastCalledWith(false, expect.any(Number));
    bounds.resolve();
    await Promise.resolve();
    await Promise.resolve();
    expect(desktop.setAvatarInAppVisible).not.toHaveBeenCalledWith(true, expect.any(Number));
    view.rerender(<InAppAvatarHost suspended={false} />);
    await vi.waitFor(() => expect(desktop.setAvatarInAppVisible).toHaveBeenLastCalledWith(true, expect.any(Number)));
    expect(view.getByLabelText("Аватар Iris")).not.toHaveStyle({ visibility: "hidden" });
    expect(desktop.setAvatarInAppBounds).toHaveBeenLastCalledWith(expect.objectContaining({ x: 18, y: 24, width: 220, height: 360 }));
  });

  it("coalesces native layout invalidations into one animation-frame sync", async () => {
    let invalidate: (() => void) | undefined;
    desktop.listenForAvatarLayoutInvalidation.mockImplementation(async (listener: () => void) => {
      invalidate = listener;
      return () => undefined;
    });
    let frameCallback: FrameRequestCallback | undefined;
    const requestFrame = vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
      frameCallback = callback;
      return 1;
    });

    render(<InAppAvatarHost />);
    await vi.waitFor(() => expect(invalidate).toBeTypeOf("function"));
    await vi.waitFor(() => expect(desktop.setAvatarInAppVisible).toHaveBeenCalledWith(true, expect.any(Number)));
    desktop.setAvatarInAppBounds.mockClear();
    invalidate?.();
    invalidate?.();

    expect(requestFrame).toHaveBeenCalledTimes(1);
    expect(desktop.setAvatarInAppBounds).not.toHaveBeenCalled();
    frameCallback?.(0);
    expect(desktop.setAvatarInAppBounds).toHaveBeenCalledTimes(1);
    requestFrame.mockRestore();
  });

  it("resends the current geometry when Unity attaches late", async () => {
    const view = render(<InAppAvatarHost status={avatarStatus("warming")} />);
    await vi.waitFor(() => expect(desktop.setAvatarInAppVisible).toHaveBeenCalledWith(true, expect.any(Number)));
    const initialRevision = desktop.setAvatarInAppBounds.mock.lastCall![0].revision;

    view.rerender(<InAppAvatarHost status={avatarStatus("ready")} />);
    await vi.waitFor(() => expect(desktop.setAvatarInAppBounds).toHaveBeenCalledTimes(2));
    const readyRevision = desktop.setAvatarInAppBounds.mock.lastCall![0].revision;
    expect(readyRevision).toBeGreaterThan(initialRevision);
    await vi.waitFor(() => expect(desktop.setAvatarInAppVisible).toHaveBeenLastCalledWith(true, readyRevision));
    expect(desktop.setAvatarInAppVisible).not.toHaveBeenCalledWith(false, expect.any(Number));
  });

  it("preserves the ready resync while the first bounds call is still pending", async () => {
    const first = deferred<void>();
    desktop.setAvatarInAppBounds.mockReturnValueOnce(first.promise);
    const frame = vi.spyOn(window, "requestAnimationFrame");
    try {
      const view = render(<InAppAvatarHost status={avatarStatus("warming")} />);
      view.rerender(<InAppAvatarHost status={avatarStatus("ready")} />);
      await vi.waitFor(() => expect(frame).toHaveBeenCalled());
      await act(async () => { first.resolve(); });
      await vi.waitFor(() => expect(desktop.setAvatarInAppBounds).toHaveBeenCalledTimes(2));
      const revision = desktop.setAvatarInAppBounds.mock.lastCall![0].revision;
      await vi.waitFor(() => expect(desktop.setAvatarInAppVisible).toHaveBeenLastCalledWith(true, revision));
    } finally {
      frame.mockRestore();
    }
  });

  it("shows loader fallback when avatar is not ready", () => {
    const { getByRole } = render(<InAppAvatarHost status={avatarStatus("warming")} />);
    expect(getByRole("status")).toHaveTextContent("Прогреваю 3D-аватар…");
  });

  it("replaces an endless loader with a retryable failure", async () => {
    const retry = vi.fn().mockResolvedValue(undefined);
    const { getByRole } = render(
      <InAppAvatarHost status={avatarStatus("failed", "warmup timeout")} onRetry={retry} />,
    );

    expect(getByRole("alert")).toHaveTextContent("Не удалось загрузить 3D-аватар");
    fireEvent.click(getByRole("button", { name: "Повторить" }));
    await vi.waitFor(() => expect(retry).toHaveBeenCalledTimes(1));
  });
});
