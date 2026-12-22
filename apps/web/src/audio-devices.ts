import { getNativeAudioDevices, isDesktopManaged } from "./api";

export const DEFAULT_AUDIO_DEVICE_ID = "";

export type AudioDeviceOption = {
  deviceId: string;
  label: string;
};

export type AudioDeviceCatalog = {
  inputs: AudioDeviceOption[];
  outputs: AudioDeviceOption[];
  canEnumerate: boolean;
  canSelectOutput: boolean;
};

type AudioElementWithSinkId = HTMLAudioElement & {
  setSinkId?: (deviceId: string) => Promise<void>;
};

type AudioContextWithSinkId = AudioContext & {
  setSinkId?: (deviceId: string) => Promise<void>;
};

function deviceLabel(device: MediaDeviceInfo, index: number, fallback: string): string {
  return device.label.trim() || `${fallback} ${index + 1}`;
}

function canUseMediaDevices(): boolean {
  return typeof navigator !== "undefined" && Boolean(navigator.mediaDevices?.enumerateDevices);
}

/** The Tauri WebView uses this for local audio URLs, while live TTS uses AudioContext. */
export function canSelectAudioOutput(): boolean {
  if (typeof HTMLAudioElement === "undefined" || typeof AudioContext === "undefined") return false;
  return typeof (HTMLAudioElement.prototype as AudioElementWithSinkId).setSinkId === "function"
    && typeof (AudioContext.prototype as AudioContextWithSinkId).setSinkId === "function";
}

/**
 * Device names are hidden until the person grants microphone access. Asking
 * for that access is deliberately opt-in from the settings screen.
 */
export async function getAudioDeviceCatalog(requestMicrophoneAccess = false): Promise<AudioDeviceCatalog> {
  if (isDesktopManaged()) {
    try {
      const native = await getNativeAudioDevices();
      if (native.native) {
        return {
          inputs: native.inputs.map((d) => ({ deviceId: d.device_id, label: d.label })),
          outputs: native.outputs.map((d) => ({ deviceId: d.device_id, label: d.label })),
          canEnumerate: true,
          canSelectOutput: true,
        };
      }
    } catch {
      // Fall through to browser enumeration when running against Python core or tests.
    }
  }
  if (!canUseMediaDevices()) {
    return { inputs: [], outputs: [], canEnumerate: false, canSelectOutput: false };
  }

  if (requestMicrophoneAccess && navigator.mediaDevices?.getUserMedia) {
    const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    stream.getTracks().forEach((track) => track.stop());
  }

  const devices = await navigator.mediaDevices.enumerateDevices();
  const inputs = devices
    .filter((device) => device.kind === "audioinput" && device.deviceId !== "default")
    .map((device, index) => ({ deviceId: device.deviceId, label: deviceLabel(device, index, "Микрофон") }));
  const outputs = devices
    .filter((device) => device.kind === "audiooutput" && device.deviceId !== "default")
    .map((device, index) => ({ deviceId: device.deviceId, label: deviceLabel(device, index, "Устройство вывода") }));
  return { inputs, outputs, canEnumerate: true, canSelectOutput: canSelectAudioOutput() };
}

const WASAPI_ID_PATTERN = /^\{[0-9.]+\}\./i;
let nativeDevicesCache: { at: number; inputs: AudioDeviceOption[]; outputs: AudioDeviceOption[] } | null = null;

function normalizeDeviceLabel(label: string): string {
  return label
    .trim()
    .toLowerCase()
    .replace(/^(?:default|communications|по умолчанию|связь)\s*[-–—]\s*/i, "");
}

export function isWasapiDeviceId(deviceId: string): boolean {
  return WASAPI_ID_PATTERN.test(deviceId.trim());
}

async function getCachedNativeDevices(): Promise<{ inputs: AudioDeviceOption[]; outputs: AudioDeviceOption[] } | null> {
  if (!isDesktopManaged()) return null;
  if (nativeDevicesCache && Date.now() - nativeDevicesCache.at < 5_000) {
    return nativeDevicesCache;
  }
  try {
    const native = await getNativeAudioDevices();
    if (!native.native) return null;
    nativeDevicesCache = {
      at: Date.now(),
      inputs: native.inputs.map((d) => ({ deviceId: d.device_id, label: d.label })),
      outputs: native.outputs.map((d) => ({ deviceId: d.device_id, label: d.label })),
    };
    return nativeDevicesCache;
  } catch {
    return null;
  }
}

/**
 * Translates a persisted device ID (which may be a Windows WASAPI endpoint GUID
 * returned by `/voice/devices`) into a Chromium `MediaDeviceInfo.deviceId` usable
 * by `getUserMedia` and `setSinkId`. Falls back to `""` (system default) when no
 * matching browser device exists so WebView2 never throws `NotFoundError`.
 */
export async function resolveBrowserDeviceId(
  kind: "audioinput" | "audiooutput",
  deviceId: string,
): Promise<string> {
  const wanted = deviceId.trim();
  if (!wanted) return "";
  if (!canUseMediaDevices()) {
    return isWasapiDeviceId(wanted) ? "" : wanted;
  }
  let devices: MediaDeviceInfo[] = [];
  try {
    devices = (await navigator.mediaDevices.enumerateDevices()).filter(
      (device) => device.kind === kind && device.deviceId !== "default",
    );
  } catch {
    return isWasapiDeviceId(wanted) ? "" : wanted;
  }
  if (devices.some((device) => device.deviceId === wanted)) {
    return wanted;
  }
  const native = await getCachedNativeDevices();
  const nativeList = kind === "audioinput" ? native?.inputs : native?.outputs;
  const matchedNative = nativeList?.find((item) => item.deviceId === wanted);
  if (matchedNative) {
    const targetLabel = normalizeDeviceLabel(matchedNative.label);
    const browserMatch = devices.find((device) => {
      const lbl = normalizeDeviceLabel(device.label);
      return lbl.length > 0 && lbl === targetLabel;
    });
    if (browserMatch) {
      return browserMatch.deviceId;
    }
  }
  return "";
}

export async function setAudioElementOutput(audio: HTMLAudioElement, deviceId: string): Promise<void> {
  const setSinkId = (audio as AudioElementWithSinkId).setSinkId;
  if (typeof setSinkId !== "function") {
    if (deviceId) throw new Error("Выбор устройства вывода не поддерживается WebView");
    return;
  }
  const resolved = await resolveBrowserDeviceId("audiooutput", deviceId);
  try {
    await setSinkId.call(audio, resolved);
  } catch (error) {
    if (resolved && error instanceof Error && (error.name === "NotFoundError" || error.name === "AbortError")) {
      await setSinkId.call(audio, "");
      return;
    }
    throw error;
  }
}

export async function setAudioContextOutput(context: AudioContext, deviceId: string): Promise<void> {
  const setSinkId = (context as AudioContextWithSinkId).setSinkId;
  if (typeof setSinkId !== "function") {
    if (deviceId) throw new Error("Выбор устройства вывода не поддерживается WebView");
    return;
  }
  const resolved = await resolveBrowserDeviceId("audiooutput", deviceId);
  try {
    await setSinkId.call(context, resolved);
  } catch (error) {
    if (resolved && error instanceof Error && (error.name === "NotFoundError" || error.name === "AbortError")) {
      await setSinkId.call(context, "");
      return;
    }
    throw error;
  }
}
