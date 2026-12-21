// @vitest-environment happy-dom
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { config } from "../../../tests/ui/harness/config";
import { trackUiEvent } from "../bridge/telemetry";
import type { ConfigResult, RuntimeStatusResult } from "../bridge/types";
import { setLocale } from "../i18n";
import Onboarding, { type OnboardingProps } from "./Onboarding";

vi.mock("../bridge/telemetry", () => ({ trackUiEvent: vi.fn() }));
vi.mock("../bridge", () => ({
  invoke: async (method: string) => {
    if (method !== "validate_hotkey") throw new Error(method);
  },
  on: async () => () => {},
}));
vi.mock("../bridge/dictionaries", () => ({ getDictionaryPresets: async () => [] }));
vi.mock("../pages/modelActions", () => ({
  useModelActions: () => ({ activeDownloads: [] }),
  ModelActionOverlays: () => null,
}));
vi.mock("../pages/useModelAssessments", () => ({ useModelAssessments: () => ({ values: {} }) }));
vi.mock("../pages/WakePage", () => ({ WakeIntroduction: () => <div data-testid="wake-intro"/> }));

beforeEach(async () => { await setLocale("ru"); });
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const portableWindows: RuntimeStatusResult = {
  os: "windows", portable: true, model_loaded: false, device: null, recording: false, state: "idle",
};

function openIntroduction(runtime: RuntimeStatusResult | null, step = 2, isReplay = false) {
  const user = userEvent.setup();
  const toolbar = document.createElement("div");
  const navigate = vi.fn();
  let current: ConfigResult = { ...config, onboarding_step: step, onboarding_completed: false };
  const save = vi.fn<OnboardingProps["onConfigChanged"]>(async (change) => {
    const patch = typeof change === "function" ? change(current) : change;
    current = { ...current, onboarding_step: patch.onboarding_step ?? current.onboarding_step,
      onboarding_completed: patch.onboarding_completed ?? current.onboarding_completed };
    return current;
  });
  function Flow() {
    const [saved, setSaved] = useState(current);
    return <Onboarding active={!saved.onboarding_completed} isReplay={isReplay}
      config={saved} runtime={runtime} toolbarTarget={toolbar}
      models={[]} modelsLoading={false} microphones={[]} microphonesLoading progress={null}
      onRetryModels={vi.fn()} onRefreshModels={async () => {}} onNavigate={navigate}
      onToggleTheme={vi.fn()} onEnd={vi.fn()} onConfigChanged={async (change, onError) => {
        const result = await save(change, onError);
        if (result) setSaved(result);
        return result;
      }}/>;
  }
  const view = render(<Flow/>);
  view.container.appendChild(toolbar);
  const click = (name: string) => user.click(screen.getByRole("button", { name }));
  return { save, navigate, click };
}

function checkStage(name: string, position: number, total = 5) {
  expect(document.activeElement).toBe(screen.getByRole("heading", { level: 1, name }));
  expect(screen.getByText(`Шаг ${position} из ${total}`)).toBeTruthy();
  expect(document.querySelectorAll(".onboarding__bar")).toHaveLength(total);
  expect(document.querySelectorAll(".onboarding__bar--done")).toHaveLength(position);
}

describe("portable Windows voice activation introduction", () => {
  it("keeps focus and the four stored indices when moving in both directions", async () => {
    const { save, click } = openIntroduction(portableWindows);
    checkStage("Ваше сочетание", 3);
    await click("Дальше");
    checkStage("Голосовые команды", 4);
    expect(screen.getByTestId("wake-intro")).toBeTruthy();
    expect(screen.getByText("Вызывайте Skydive, управляйте Яндекс Музыкой и звуком компьютера, даже когда Sotto в трее.")).toBeTruthy();
    await click("Назад");
    checkStage("Ваше сочетание", 3);
    expect(save).not.toHaveBeenCalled();
    await click("Дальше");
    await click("Далее");
    checkStage("Словари и запуск", 5);
    await click("Назад");
    checkStage("Голосовые команды", 4);
    await click("Назад");
    checkStage("Ваше сочетание", 3);
    expect(save.mock.calls.map(([patch]) => patch)).toEqual([{ onboarding_step: 3 }, { onboarding_step: 2 }]);
    expect(vi.mocked(trackUiEvent).mock.calls.map(([event]) => event)).toEqual(
      [2, 3, 2].map(step => ({ type: "onboarding_step_viewed", step, is_replay: false })),
    );
  });

  it("can skip the entire replay from the temporary stage", async () => {
    const { click, navigate, save } = openIntroduction(portableWindows, 1, true);
    await click("Пропустить шаг");
    await click("Дальше");
    checkStage("Голосовые команды", 4);
    await click("Пропустить введение");
    expect(save.mock.calls.map(([patch]) => patch)).toEqual([
      { onboarding_step: 2 }, { onboarding_completed: true, onboarding_replay: false },
    ]);
    expect(trackUiEvent).toHaveBeenLastCalledWith({ type: "onboarding_skipped", step: 2, is_replay: true });
    expect(navigate).toHaveBeenCalledWith("models");
    expect(screen.queryByTestId("wake-intro")).toBeNull();
  });

  it("resumes at the saved final step and can return to it without writing", async () => {
    const { click, save } = openIntroduction(portableWindows, 3);
    checkStage("Словари и запуск", 5);
    await click("Назад");
    checkStage("Голосовые команды", 4);
    await click("Далее");
    checkStage("Словари и запуск", 5);
    expect(save).not.toHaveBeenCalled();
    await click("Начать диктовать");
    expect(save.mock.calls[0][0]).toEqual({ onboarding_completed: true, onboarding_replay: false });
  });

  it("keeps the introduction visible if saving the final step fails", async () => {
    const { click, save } = openIntroduction(portableWindows);
    await click("Дальше");
    save.mockResolvedValueOnce(null);
    await click("Далее");
    expect(screen.getByRole("alert")).toBeTruthy();
    expect(screen.getByTestId("wake-intro")).toBeTruthy();
    await click("Назад");
    expect(screen.queryByRole("alert")).toBeNull();
    checkStage("Ваше сочетание", 3);
  });

  it.each([
    { runtime: { ...portableWindows, portable: false } },
    { runtime: { ...portableWindows, os: "linux" } },
    { runtime: null },
  ])("keeps four steps for $runtime", async ({ runtime }) => {
    const { click } = openIntroduction(runtime);
    checkStage("Ваше сочетание", 3, 4);
    await click("Дальше");
    checkStage("Словари и запуск", 4, 4);
    expect(screen.queryByTestId("wake-intro")).toBeNull();
    await click("Назад");
    checkStage("Ваше сочетание", 3, 4);
  });
});
