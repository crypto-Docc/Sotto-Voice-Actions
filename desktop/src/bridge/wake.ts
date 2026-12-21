import { rustInvoke } from "./rustInvoke";
import { subscribe } from "./events";

export type WakeQuality = {
  mode: "balanced" | "sensitive";
  corrections: boolean;
  vad: boolean;
  denoise: boolean;
  sensitivity: number;
  disabled: string[];
};

export type Music = {
  enabled: boolean;
  step: number;
  fallback: boolean;
  disabled: string[];
  aliases: Record<string, string[]>;
};

export type WakeState = {
  music?: Music;
  quality?: WakeQuality;
  enabled: boolean;
  words: string[];
  blocked: boolean;
  helper?: "off" | "connecting" | "connected" | "unavailable";
  phase: "off" | "starting" | "listening" | "paused" | "checking" | "monitoring" | "locked" | "error";
  audio: "unchecked" | "unknown" | "active" | "idle" | "inactive";
  issue: "none" | "model" | "microphone" | "storage" | "launch" | "audio" | "engine";
  revision: number;
};

const isWindows = typeof navigator !== "undefined" && /Win/i.test(navigator.platform);
export function wakeStatus(): Promise<WakeState> {
  if (isWindows) return rustInvoke<WakeState>("wake_status");
  return Promise.reject(new Error("unsupported"));
}
export function configureWake(enabled: boolean, words: string[], quality?: WakeQuality, music?: Music): Promise<WakeState> {
  if (isWindows) return rustInvoke<WakeState>("wake_configure", {
    enabled, words, ...(quality && { quality }), ...(music && { music }),
  });
  return Promise.reject(new Error("unsupported"));
}
export function musicExamples(): Promise<Record<string, string[]>> {
  if (isWindows) return rustInvoke("music_examples");
  return Promise.reject(new Error("unsupported"));
}
export function wakePreview(text: string): Promise<string> {
  if (isWindows) return rustInvoke("wake_preview", { text });
  return Promise.reject(new Error("unsupported"));
}
export function reconnectWake(): Promise<WakeState> {
  if (isWindows) return rustInvoke<WakeState>("wake_reconnect");
  return Promise.reject(new Error("unsupported"));
}
export function onWake(handler: (s: WakeState) => void): () => void {
  return subscribe<WakeState>("wake-state", handler);
}
