import { rustInvoke } from "./rustInvoke";

export function takeFolder(): Promise<string> {
  const isWindows = typeof navigator !== "undefined" && /Win/i.test(navigator.platform);
  if (isWindows) return rustInvoke<string>("take_folder");
  return Promise.reject(new Error("unsupported"));
}
export function takeStart(): Promise<void> {
  const isWindows = typeof navigator !== "undefined" && /Win/i.test(navigator.platform);
  if (isWindows) return rustInvoke<void>("take_start");
  return Promise.reject(new Error("unsupported"));
}
export function takeReveal(): Promise<void> {
  const isWindows = typeof navigator !== "undefined" && /Win/i.test(navigator.platform);
  if (isWindows) return rustInvoke<void>("take_reveal");
  return Promise.reject(new Error("unsupported"));
}

export type TakeInfo = { name: string; bytes: number; modified: number };
export function listTakes() {
  const isWindows = typeof navigator !== "undefined" && /Win/i.test(navigator.platform);
  if (isWindows) return rustInvoke<TakeInfo[]>("take_list");
  return Promise.reject(new Error("unsupported"));
}
export function deleteTake(take: TakeInfo) {
  const isWindows = typeof navigator !== "undefined" && /Win/i.test(navigator.platform);
  if (isWindows) return rustInvoke<void>("take_delete", take);
  return Promise.reject(new Error("unsupported"));
}
