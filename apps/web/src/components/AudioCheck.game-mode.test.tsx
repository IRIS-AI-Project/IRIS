// @vitest-environment jsdom
import "@testing-library/jest-dom/vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  desktop: true,
  invoke: vi.fn(),
  listen: vi.fn(),
  getVoicePreview: vi.fn(),
  setAudioElementOutput: vi.fn(),
}));
vi.mock("../desktop", () => ({ isDesktopApp: () => mocks.desktop }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("../api", () => ({ getVoicePreview: mocks.getVoicePreview }));
vi.mock("../audio-devices", () => ({ setAudioElementOutput: mocks.setAudioElementOutput }));
vi.mock("./MaterialButton", () => ({ MaterialButton: ({ materialKey: _key, children, ...props }: any) => <button {...props}>{children}</button> }));

import { AudioCheck } from "./AudioCheck";

let sendStatus: ((event: { payload: { phase: string; profile: "voice" | "all" | null; application: string | null; error: string | null } }) => void) | undefined;

beforeEach(() => {
  mocks.desktop = true;
  mocks.invoke.mockReset();
  mocks.listen.mockReset();
  mocks.getVoicePreview.mockReset();
  mocks.setAudioElementOutput.mockReset().mockResolvedValue(undefined);
  sendStatus = undefined;
  mocks.listen.mockImplementation(async (_event: string, listener: typeof sendStatus) => {
    sendStatus = listener;
    return () => undefined;
  });
  mocks.invoke.mockResolvedValue({ phase: "waiting", profile: null, application: null, error: null });
});
afterEach(cleanup);

describe("voice preview during game mode", () => {
  it("disables audio checks while game mode is active", async () => {
    mocks.invoke.mockResolvedValue({ phase: "active", profile: "voice", application: "game.exe", error: null });
    render(<AudioCheck />);

    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Послушать Iris" })).toBeDisabled();
      expect(screen.getByRole("button", { name: "Проверить микрофон" })).toBeDisabled();
    });
  });

  it("keeps the microphone check available when only TTS is unloaded", async () => {
    mocks.invoke.mockResolvedValue({ phase: "active", profile: "tts", manual_profile: "tts", application: null, error: null });
    render(<AudioCheck />);

    await waitFor(() => expect(screen.getByRole("button", { name: "Послушать Iris" })).toBeDisabled());
    expect(screen.getByRole("button", { name: "Проверить микрофон" })).toBeEnabled();
  });

  it("aborts an in-flight preview and ignores its result when unloading begins", async () => {
    let resolvePreview!: (value: Blob) => void;
    mocks.getVoicePreview.mockImplementation(() => new Promise(resolve => { resolvePreview = resolve; }));
    const createObjectUrl = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:preview");
    render(<AudioCheck checks={["voice"]} />);
    const preview = await screen.findByRole("button", { name: "Послушать Iris" });
    await waitFor(() => expect(mocks.invoke).toHaveBeenCalledWith("get_game_mode_status"));

    fireEvent.click(preview);
    await waitFor(() => expect(mocks.getVoicePreview).toHaveBeenCalledOnce());
    const signal = mocks.getVoicePreview.mock.calls[0][0] as AbortSignal;
    expect(signal.aborted).toBe(false);

    act(() => sendStatus?.({ payload: { phase: "unloading", profile: "voice", application: "game.exe", error: null } }));
    expect(signal.aborted).toBe(true);
    expect(screen.getByRole("button", { name: "Послушать Iris" })).toBeDisabled();

    await act(async () => { resolvePreview(new Blob(["audio"])); });
    expect(createObjectUrl).not.toHaveBeenCalled();
    createObjectUrl.mockRestore();
  });
});
