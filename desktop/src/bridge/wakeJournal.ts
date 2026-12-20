import { rustInvoke } from "./rustInvoke";
import { subscribe } from "./events";

export type WakeEntry = { id:number; at:number; kind:string; word:string | null };
export type JournalSnapshot = {revision:number; entries:WakeEntry[]};
const isWindows = typeof navigator !== "undefined" && /Win/i.test(navigator.platform);

export function readJournal(): Promise<JournalSnapshot> {
  if (isWindows) return rustInvoke<JournalSnapshot>("wake_journal");
  return Promise.reject(new Error("unsupported"));
}
export function clearJournal(): Promise<JournalSnapshot> {
  if (isWindows) return rustInvoke<JournalSnapshot>("clear_wake_journal");
  return Promise.reject(new Error("unsupported"));
}
export function subscribeJournal(callback:(next:JournalSnapshot)=>void) {
  return subscribe<JournalSnapshot>("wake-journal", callback);
}
