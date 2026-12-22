// @vitest-environment jsdom

import { afterEach, describe, expect, it, vi } from "vitest";

import { getAudioDeviceCatalog, setAudioContextOutput, setAudioElementOutput } from "./audio-devices";

afterEach(() => vi.unstubAllGlobals());

describe("audio devices", () => {
  it("lists non-default input and output devices after a deliberate permission request", async () => {
    const stop = vi.fn();
    const getUserMedia = vi.fn(async () => ({ getTracks: () => [{ stop }] }));
    const enumerateDevices = vi.fn(async () => [
      { kind: "audioinput", deviceId: "default", label: "Default" },
      { kind: "audioinput", deviceId: "microphone", label: "USB Microphone" },
      { kind: "audiooutput", deviceId: "headphones", label: "Headphones" },
    ] as MediaDeviceInfo[]);
    vi.stubGlobal("navigator", { mediaDevices: { getUserMedia, enumerateDevices } });

    const catalog = await getAudioDeviceCatalog(true);

    expect(getUserMedia).toHaveBeenCalledWith({ audio: true });
    expect(stop).toHaveBeenCalledTimes(1);
    expect(catalog.inputs).toEqual([{ deviceId: "microphone", label: "USB Microphone" }]);
    expect(catalog.outputs).toEqual([{ deviceId: "headphones", label: "Headphones" }]);
  });

  it("applies a selected sink to both native browser playback paths", async () => {
    const setElementSink = vi.fn(async () => undefined);
    const setContextSink = vi.fn(async () => undefined);

    await setAudioElementOutput({ setSinkId: setElementSink } as unknown as HTMLAudioElement, "headphones");
    await setAudioContextOutput({ setSinkId: setContextSink } as unknown as AudioContext, "headphones");

    expect(setElementSink).toHaveBeenCalledWith("headphones");
    expect(setContextSink).toHaveBeenCalledWith("headphones");
  });

  it("permits system-default playback when a sink API is unavailable", async () => {
    await expect(setAudioElementOutput({} as HTMLAudioElement, "")).resolves.toBeUndefined();
    await expect(setAudioContextOutput({} as AudioContext, "")).resolves.toBeUndefined();
  });

  it("maps WASAPI endpoint GUIDs to Chromium device IDs by friendly label", async () => {
    const wasapiId = "{0.0.1.00000000}.{11111111-2222-3333-4444-555555555555}";
    vi.stubGlobal("window", {
      __NEUROASIST_DESKTOP_CONFIG__: { apiBaseUrl: "http://127.0.0.1:9999", apiToken: "tok" },
      __TAURI_INTERNALS__: { invoke: vi.fn() },
    });
    vi.stubGlobal("fetch", vi.fn(async () => ({
      ok: true,
      status: 200,
      json: async () => ({
        native: true,
        inputs: [{ device_id: wasapiId, label: "USB Mic (Pro)", is_default: false }],
        outputs: [{ device_id: "{0.0.0.00000000}.{aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee}", label: "Studio Headphones", is_default: false }],
      }),
    })));
    vi.stubGlobal("navigator", {
      mediaDevices: {
        enumerateDevices: vi.fn(async () => [
          { kind: "audioinput", deviceId: "chromium-mic-id", label: "Default - USB Mic (Pro)" },
          { kind: "audiooutput", deviceId: "chromium-out-id", label: "Studio Headphones" },
        ] as MediaDeviceInfo[]),
      },
    });

    vi.resetModules();
    const { resolveBrowserDeviceId } = await import("./audio-devices");
    await expect(resolveBrowserDeviceId("audioinput", wasapiId)).resolves.toBe("chromium-mic-id");
    await expect(
      resolveBrowserDeviceId("audiooutput", "{0.0.0.00000000}.{aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee}"),
    ).resolves.toBe("chromium-out-id");
    await expect(
      resolveBrowserDeviceId("audioinput", "{0.0.1.00000000}.{99999999-9999-9999-9999-999999999999}"),
    ).resolves.toBe("");
  });

  it("falls back to default sink when an unmatched WASAPI GUID is passed", async () => {
    const setContextSink = vi.fn(async () => undefined);
    vi.stubGlobal("navigator", {
      mediaDevices: {
        enumerateDevices: vi.fn(async () => [] as MediaDeviceInfo[]),
      },
    });
    await setAudioContextOutput(
      { setSinkId: setContextSink } as unknown as AudioContext,
      "{0.0.0.00000000}.{deadbeef-dead-beef-dead-beefdeadbeef}",
    );
    expect(setContextSink).toHaveBeenCalledWith("");
  });
});
