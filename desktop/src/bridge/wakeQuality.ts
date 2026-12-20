import { rustInvoke } from "./rustInvoke";
export function wakeVariants(words: string[], mode: string) {
  const isWindows = typeof navigator !== "undefined" && /Win/i.test(navigator.platform);
  if (isWindows) return rustInvoke<string[][]>("wake_variants", { words, mode });
  return Promise.reject(new Error("unsupported"));
}
export function wakeProbe(token: string) {
  const isWindows = typeof navigator !== "undefined" && /Win/i.test(navigator.platform);
  if (isWindows) return rustInvoke<string | null>("wake_probe", { token });
  return Promise.reject(new Error("unsupported"));
}
export function cancelProbe(token: string) {
  const isWindows = typeof navigator !== "undefined" && /Win/i.test(navigator.platform);
  if (isWindows) return rustInvoke<void>("cancel_wake_probe", { token });
  return Promise.reject(new Error("unsupported"));
}
