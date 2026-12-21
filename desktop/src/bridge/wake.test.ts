import { afterEach, expect, it, vi } from "vitest";
import { rustInvoke } from "./rustInvoke";

vi.mock("./rustInvoke", () => ({ rustInvoke: vi.fn() }));

afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetModules();
  vi.clearAllMocks();
});

it("sends only the changed settings and uses dedicated read-only preview commands", async () => {
  vi.stubGlobal("navigator", { platform: "Win32" });
  const { configureWake, musicExamples, wakePreview } = await import("./wake");
  const music = { enabled: true, step: 8, disabled: ["pc_mute"], fallback: false, aliases: { next: ["дальше"] } };
  await configureWake(false, ["Jarvis"]);
  await configureWake(false, ["Jarvis"], undefined, music);
  await musicExamples();
  await wakePreview("дальше");
  expect(vi.mocked(rustInvoke).mock.calls).toEqual([
    ["wake_configure", { enabled: false, words: ["Jarvis"] }],
    ["wake_configure", { enabled: false, words: ["Jarvis"], music }],
    ["music_examples"],
    ["wake_preview", { text: "дальше" }],
  ]);
});

it("rejects music requests before IPC on unsupported platforms", async () => {
  vi.stubGlobal("navigator", { platform: "MacIntel" });
  const { musicExamples, wakePreview } = await import("./wake");
  await expect(musicExamples()).rejects.toThrow("unsupported");
  await expect(wakePreview("next")).rejects.toThrow("unsupported");
  expect(rustInvoke).not.toHaveBeenCalled();
});
