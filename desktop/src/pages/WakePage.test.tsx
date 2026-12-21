// @vitest-environment happy-dom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { configureWake, musicExamples, onWake, wakePreview, wakeStatus, reconnectWake, type WakeState } from "../bridge/wake";
import { wakeVariants, wakeProbe, cancelProbe } from "../bridge/wakeQuality";
vi.mock("../bridge/wakeQuality", () => ({
  wakeVariants: vi.fn(), wakeProbe: vi.fn(), cancelProbe: vi.fn(),
}));
import { setLocale } from "../i18n";
import { WakeIntroduction, WakePage } from "./WakePage";

vi.mock("../bridge/wake", () => ({
  musicExamples: vi.fn(async () => ({})), wakePreview: vi.fn(),
  wakeStatus: vi.fn(), configureWake: vi.fn(), reconnectWake: vi.fn(), onWake: vi.fn(),
}));
vi.mock("../bridge/wakeJournal", () => ({
  readJournal: async () => ({revision: 0, entries: []}),
  clearJournal: vi.fn(),
  subscribeJournal: () => () => {},
}));

const initial: WakeState = {
  enabled: false, words: ["Джарвис", "Jarvis"], blocked: false,
  phase: "off", audio: "unchecked", issue: "none", revision: 0,
};
const locked: WakeState = {
  ...initial, enabled: true, blocked: true, phase: "locked", audio: "active", issue: "audio", revision: 1,
};
const button = (name: string) => screen.getByRole<HTMLButtonElement>("button", { name });
let publish: (state: WakeState) => void;
const unsubscribe = vi.fn();

beforeEach(async () => {
  vi.resetAllMocks();
  await setLocale("ru");
  vi.mocked(onWake).mockImplementation(handler => {
    publish = handler;
    return unsubscribe;
  });
  vi.mocked(wakeStatus).mockResolvedValue(initial);
  vi.mocked(musicExamples).mockResolvedValue({ next: ["следующий трек", "переключи трек"], pc_mute: ["выключи звук на компьютере"] });
});

afterEach(cleanup);

const paused: WakeState = { ...initial, enabled: true, helper: "unavailable", phase: "paused", revision: 1 };
const connected: WakeState = { ...initial, enabled: true, helper: "connected", phase: "listening", revision: 2 };

it("uses one switch for listening and the helper without a separate startup request", async () => {
  const user = userEvent.setup();
  vi.mocked(configureWake).mockResolvedValueOnce({ ...paused, phase: "starting", helper: "connecting" });
  render(<WakePage/>);
  await screen.findByText("Ожидание выключено");
  const toggle = button("Постоянное прослушивание");
  expect(screen.getAllByRole("button", { pressed: false })).toEqual([toggle]);
  expect(configureWake).not.toHaveBeenCalled();
  expect(screen.getByText(/SottoSkydiveMic.exe/).textContent).toContain("OpenAI");
  const action = screen.getByText(/Ctrl\+D один раз/).textContent;
  expect(action).toContain("панель Skydive в фокусе");
  expect(action).toContain("выключенный микрофон и захвата звука нет");
  await user.click(toggle);
  expect(vi.mocked(configureWake).mock.calls).toEqual([[true, initial.words]]);
  expect(screen.getByText(/Ожидаем разрешения Windows/)).toBeTruthy();
  expect(toggle.disabled).toBe(true);
  expect(screen.queryByRole("button", { name: "Подключить" })).toBeNull();
  expect(reconnectWake).not.toHaveBeenCalled();
});

it.each([WakePage, WakeIntroduction])("retries only after a user request while the helper is unavailable on %s", async View => {
  const user = userEvent.setup();
  vi.mocked(configureWake).mockResolvedValueOnce(paused);
  vi.mocked(reconnectWake).mockResolvedValueOnce(connected);
  render(<View/>);
  await waitFor(() => expect(button("Постоянное прослушивание").disabled).toBe(false));
  await user.click(button("Постоянное прослушивание"));
  expect(screen.getByText("Ожидание приостановлено")).toBeTruthy();
  expect(screen.getByText(/Модуль Skydive не подключён/).textContent).toContain("Обычная диктовка доступна");
  expect(reconnectWake).not.toHaveBeenCalled();
  await user.click(button("Подключить"));
  expect(vi.mocked(reconnectWake).mock.calls).toEqual([[]]);
  expect(screen.getByText("Модуль подключён")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Подключить" })).toBeNull();
  expect(configureWake).toHaveBeenCalledTimes(1);
});

it("keeps a connected helper across listening toggles without reconnecting", async () => {
  const user = userEvent.setup();
  vi.mocked(wakeStatus).mockResolvedValue(connected);
  vi.mocked(configureWake)
    .mockResolvedValueOnce({ ...connected, enabled: false, phase: "off", revision: 3 })
    .mockResolvedValueOnce({ ...connected, revision: 4 });
  render(<WakePage/>);
  await screen.findByText("Модуль подключён");
  const toggle = button("Постоянное прослушивание");
  await user.click(toggle);
  expect(screen.getByText(/Повторное разрешение не нужно/)).toBeTruthy();
  await user.click(toggle);
  expect(screen.getByText("Ожидание голосовой команды")).toBeTruthy();
  expect(vi.mocked(configureWake).mock.calls).toEqual([[false, initial.words], [true, initial.words]]);
  expect(reconnectWake).not.toHaveBeenCalled();
});

it("allows only listening to be switched off while monitoring an active Skydive session", async () => {
  const user = userEvent.setup();
  const state: WakeState = { ...locked, helper: "connected", phase: "monitoring", issue: "none" };
  vi.mocked(wakeStatus).mockResolvedValue(state);
  vi.mocked(configureWake).mockResolvedValueOnce({ ...state, enabled: false, phase: "locked", revision: 2 });
  render(<WakePage/>);
  await screen.findByText(/Skydive использует микрофон/);
  expect(screen.getByText(/голосовой командой в Skydive или вручную/)).toBeTruthy();
  expect(screen.getByText(/Выключение ожидания не выключает микрофон/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: /^(Проверить ещё раз|Я проверил)/ })).toBeNull();
  expect(screen.queryByText(/Команда распознана/)).toBeNull();
  expect(screen.getByRole<HTMLInputElement>("textbox", { name: "Ещё одно ключевое слово" }).disabled).toBe(true);
  expect(button("Проверить фразу").disabled).toBe(true);
  expect(button("Музыка и звук").disabled).toBe(true);
  for (const name of ["Добавить", "Удалить «Jarvis»"]) {
    expect(button(name).disabled).toBe(true);
  }
  await user.click(button("Постоянное прослушивание"));
  expect(configureWake).toHaveBeenCalledWith(false, initial.words);
  expect(reconnectWake).not.toHaveBeenCalled();
  expect(screen.getByText("Ожидание выключено")).toBeTruthy();
  expect(screen.getByText(/модуль сам проверит прошлый сеанс/)).toBeTruthy();
});

it("explains automatic activation and consent in onboarding before enabling it", async () => {
  render(<WakeIntroduction/>);
  await screen.findByText(/сама отправит Ctrl\+D/);
  expect(screen.getByText(/В тишине достаточно/).textContent).toContain("«Эй, Джарвис» или «Джарвис, включись»");
  expect(screen.getByText(/чужой голос/)).toBeTruthy();
  expect(screen.getByText(/снова начнёт ждать фразу/)).toBeTruthy();
  const notice = screen.getByText(/вместе с Sotto/).textContent;
  expect(notice).toContain("один раз за сеанс");
  expect(notice).toContain("OpenAI");
  expect(notice).toContain("лимиты");
  expect(configureWake).not.toHaveBeenCalled();
  expect(reconnectWake).not.toHaveBeenCalled();
});

it("checks a saved block on enable and waits for the backend to resume listening", async () => {
  const user = userEvent.setup();
  vi.mocked(wakeStatus).mockResolvedValue({ ...initial, blocked: true, phase: "locked" });
  vi.mocked(configureWake).mockResolvedValueOnce({
    ...locked, helper: "connected", phase: "monitoring", audio: "unknown",
  });
  render(<WakePage/>);
  await screen.findByText(/модуль сам проверит прошлый сеанс/);
  await user.click(button("Постоянное прослушивание"));
  expect(configureWake).toHaveBeenCalledWith(true, ["Джарвис", "Jarvis"]);
  expect(screen.getByText(/Новый вызов недоступен/).textContent).toContain("Повторяем проверку в фоне");
  expect(screen.queryByRole("button", { name: /^(Проверить ещё раз|Я проверил)/ })).toBeNull();
  expect(screen.queryByText("Ожидание голосовой команды")).toBeNull();
  act(() => publish(connected));
  expect(screen.getByText("Ожидание голосовой команды")).toBeTruthy();
  expect(screen.queryByText(/Повторяем проверку/)).toBeNull();
  expect(wakeStatus).toHaveBeenCalledOnce();
  expect(configureWake).toHaveBeenCalledOnce();
});

it("adds on Enter, removes only the chosen phrase and keeps the last one", async () => {
  const user = userEvent.setup();
  let revision = 0;
  vi.mocked(configureWake).mockImplementation(async (enabled, words) =>
    ({ ...initial, enabled, words, revision: ++revision }));
  render(<WakePage/>);
  await screen.findByText("Ожидание выключено");
  const field = screen.getByRole("textbox", { name: "Ещё одно ключевое слово" });
  await user.type(field, "  Мой   агент-2{Enter}");
  expect(configureWake).toHaveBeenCalledWith(false, [...initial.words, "Мой агент-2"]);
  await user.click(button("Удалить «Джарвис»"));
  await user.click(button("Удалить «Мой агент-2»"));
  expect(button("Удалить «Jarvis»").disabled).toBe(true);
  expect(configureWake).toHaveBeenLastCalledWith(false, ["Jarvis"]);
});

it("rejects duplicates, malformed words and a seventeenth phrase before IPC", async () => {
  const user = userEvent.setup();
  render(<WakePage/>);
  await screen.findByText("Ожидание выключено");
  const field = screen.getByRole("textbox", { name: "Ещё одно ключевое слово" });
  for (const invalid of ["jarVIS", "Я12", "раз!", "-тест", "а".repeat(49)]) {
    await user.clear(field);
    await user.type(field, invalid);
    await user.click(button("Добавить"));
    expect(field.getAttribute("aria-invalid")).toBe("true");
  }
  act(() => publish({ ...initial, words: Array.from({ length: 16 }, (_, i) => "слово " + i), revision: 1 }));
  await user.clear(field);
  await user.type(field, "помощник{Enter}");
  expect(screen.getByRole("alert").textContent).toContain("16");
  expect(configureWake).not.toHaveBeenCalled();
});

it.each(["idle", "inactive"] as const)("shows the automatic pause for %s without treating it as permission to launch", async audio => {
  const state: WakeState = { ...locked, phase: "monitoring", helper: "connected", audio };
  vi.mocked(wakeStatus).mockResolvedValue(state);
  render(<WakePage/>);
  await screen.findByText(/Короткая пауза/);
  expect(screen.queryByText("Ожидание голосовой команды")).toBeNull();
  expect(screen.queryByRole("button", { name: /^(Проверить ещё раз|Я проверил)/ })).toBeNull();
  act(() => publish({ ...state, audio: "unknown", revision: 2 }));
  expect(screen.queryByText(/Короткая пауза/)).toBeNull();
  expect(screen.getByText(/Повторяем проверку в фоне/)).toBeTruthy();
  act(() => publish({ ...state, audio: "active", revision: 3 }));
  expect(screen.getByText(/Skydive использует микрофон/)).toBeTruthy();
  expect(configureWake).not.toHaveBeenCalled();
  expect(wakeStatus).toHaveBeenCalledOnce();
});

it("explains a background check and repeated phrase examples in English", async () => {
  await setLocale("en");
  vi.mocked(wakeStatus).mockResolvedValue({ ...locked, helper: "connected", phase: "monitoring", audio: "unknown", words: ["Jarvis"] });
  render(<WakePage/>);
  await screen.findByText(/Further requests are blocked. Checking again in the background/);
  expect(screen.getByText(/In a quiet room/).textContent).toContain("“Hey, Jarvis” or “Jarvis, wake up”");
  expect(screen.queryByRole("button", { name: /^(Check again|Confirm)/ })).toBeNull();
});

it("keeps controls disabled during the pre-launch check", async () => {
  vi.mocked(wakeStatus).mockResolvedValue({ ...locked, phase: "checking", audio: "unchecked" });
  render(<WakePage/>);
  await screen.findByText("Проверяем…");
  for (const name of ["Постоянное прослушивание", "Добавить", "Удалить «Jarvis»"]) {
    expect(button(name).disabled).toBe(true);
  }
});

it("ignores a stale status and a stale mutation reply, then unsubscribes", async () => {
  const user = userEvent.setup();
  let resolveStatus!: (state: WakeState) => void;
  vi.mocked(wakeStatus).mockReturnValue(new Promise(resolve => { resolveStatus = resolve; }));
  const view = render(<WakePage/>);
  act(() => publish({ ...initial, revision: 2, words: ["Помощник"] }));
  await act(async () => { resolveStatus(initial); });
  expect(button("Удалить «Помощник»")).toBeTruthy();
  vi.mocked(configureWake).mockImplementationOnce(async (): Promise<WakeState> => {
    publish({ ...locked, revision: 4 });
    return { ...initial, enabled: true, phase: "listening", revision: 3 };
  });
  await user.click(button("Постоянное прослушивание"));
  expect(screen.getByText("Ожидание приостановлено")).toBeTruthy();
  expect(wakeStatus).toHaveBeenCalledTimes(1);
  view.unmount();
  expect(unsubscribe).toHaveBeenCalledOnce();
});

it("uses the configured first phrase in onboarding and leaves listening off on model failure", async () => {
  const user = userEvent.setup();
  vi.mocked(wakeStatus).mockResolvedValue({ ...initial, words: ["Помощник"] });
  vi.mocked(configureWake).mockRejectedValueOnce("model");
  render(<WakeIntroduction/>);
  await screen.findByText("Скажите «Помощник»");
  expect(screen.getByText(/В тишине достаточно/).textContent).toContain("«Эй, Помощник» или «Помощник, включись»");
  const toggle = button("Постоянное прослушивание");
  expect(configureWake).not.toHaveBeenCalled();
  await user.click(toggle);
  expect(configureWake).toHaveBeenCalledWith(true, ["Помощник"]);
  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("локальную модель"));
  expect(toggle.getAttribute("aria-pressed")).toBe("false");
});

it("offers two modes and reuses the existing expanded profile value", async () => {
  const user = userEvent.setup();
  vi.mocked(wakeVariants).mockResolvedValue([[], []]);
  vi.mocked(configureWake).mockImplementation(async (enabled, words, quality) =>
    ({ ...initial, enabled, words, quality, revision: 2 }));
  render(<WakePage/>);
  await waitFor(() => expect(button("Настроить").disabled).toBe(false));
  await user.click(button("Настроить"));
  expect(screen.queryByText("Строгий")).toBeNull();
  expect(screen.queryByText("Чувствительный")).toBeNull();
  expect(button("Сбалансированный").getAttribute("aria-pressed")).toBe("true");
  await user.click(button("Расширенный"));
  await waitFor(() => expect(button("Расширенный").getAttribute("aria-pressed")).toBe("true"));
  expect(wakeVariants).toHaveBeenLastCalledWith(initial.words, "sensitive");
  expect(configureWake).toHaveBeenCalledWith(false, initial.words, expect.objectContaining({
    sensitivity: 0, mode: "sensitive",
  }));
});

it("shows exact matching when corrections are off and skips variants", async () => {
  const user = userEvent.setup();
  vi.mocked(wakeStatus).mockResolvedValue({ ...initial, quality: {
    mode: "balanced", corrections: false, vad: true, denoise: true, sensitivity: 0, disabled: [],
  } });
  render(<WakePage/>);
  await waitFor(() => expect(button("Настроить").disabled).toBe(false));
  await user.click(button("Настроить"));
  expect(screen.getByText("Только точные совпадения с вашими словами.")).toBeTruthy();
  expect(button("Расширенный").disabled).toBe(true);
  expect(button("Исправлять похожие слова").disabled).toBe(false);
  expect(wakeVariants).not.toHaveBeenCalled();
});

it("previews forms, saves an exclusion and keeps the wake switch off", async () => {
  const user = userEvent.setup();
  vi.mocked(wakeVariants).mockResolvedValue([["джарвиз"], []]);
  vi.mocked(configureWake).mockResolvedValue({ ...initial, revision: 2 });
  render(<WakePage/>);
  await waitFor(() => expect(button("Настроить").disabled).toBe(false));
  await user.click(button("Настроить"));
  await user.click(await screen.findByText("джарвиз"));
  expect(wakeVariants).toHaveBeenCalledWith(initial.words, "balanced");
  expect(configureWake).toHaveBeenCalledWith(false, initial.words, {
    mode: "balanced", corrections: true, denoise: true, vad: true, sensitivity: 0, disabled: ["джарвиз"],
  });
});

it("probes a phrase without starting normal listening or connecting a helper", async () => {
  const user = userEvent.setup();
  vi.mocked(wakeVariants).mockResolvedValue([[], []]);
  vi.mocked(wakeProbe).mockResolvedValue("Jarvis");
  render(<WakePage/>);
  await waitFor(() => expect(button("Настроить").disabled).toBe(false));
  await user.click(button("Настроить"));
  await user.click(button("Проверить распознавание"));
  expect(await screen.findByText(/Распознано обращение «Jarvis»/)).toBeTruthy();
  expect(configureWake).not.toHaveBeenCalled();
  expect(reconnectWake).not.toHaveBeenCalled();
});

it.each([["next", "Следующий трек"], ["level", "Установить громкость музыки"]])("probes %s without performing any action", async (id, label) => {
  const user = userEvent.setup();
  vi.mocked(wakeVariants).mockResolvedValue([[], []]);
  vi.mocked(wakeProbe).mockResolvedValue("music:" + id);
  render(<WakePage/>);
  await screen.findByText("Ожидание выключено");
  await user.click(button("Настроить"));
  await user.click(button("Проверить распознавание"));
  expect(await screen.findByText(`Распознано «${label}». Команда не выполнялась.`)).toBeTruthy();
  expect(configureWake).not.toHaveBeenCalled();
  expect(reconnectWake).not.toHaveBeenCalled();
  expect(wakePreview).not.toHaveBeenCalled();
});

it("cancels an unfinished probe when leaving the page", async () => {
  const user = userEvent.setup();
  vi.mocked(wakeVariants).mockResolvedValue([[], []]);
  vi.mocked(wakeProbe).mockReturnValue(new Promise(() => {}));
  vi.mocked(cancelProbe).mockResolvedValue(undefined);
  const view = render(<WakePage/>);
  await waitFor(() => expect(button("Настроить").disabled).toBe(false));
  await user.click(button("Настроить"));
  await user.click(button("Проверить распознавание"));
  expect(button("Постоянное прослушивание").disabled).toBe(true);
  view.unmount();
  expect(cancelProbe).toHaveBeenCalledWith(vi.mocked(wakeProbe).mock.calls[0][0]);
});

it("can retry loading phrases without touching any voice settings", async () => {
  const user = userEvent.setup();
  vi.mocked(musicExamples).mockRejectedValueOnce("unavailable");
  render(<WakePage/>);
  expect(await screen.findByText("Не удалось загрузить примеры команд.")).toBeTruthy();
  await user.click(button("Повторить"));
  expect(await screen.findByText("Яндекс Музыка")).toBeTruthy();
  expect(configureWake).not.toHaveBeenCalled();
  expect(musicExamples).toHaveBeenCalledTimes(2);
});

it("preserves other music settings, supports B8 defaults and never starts listening while editing", async () => {
  const user = userEvent.setup();
  let revision = 0;
  vi.mocked(configureWake).mockImplementation(async (enabled, words, quality, music) =>
    ({ ...initial, enabled, words, quality, music, revision: ++revision }));
  render(<WakePage/>);
  await screen.findByText("Ожидание выключено");
  expect(button("Музыка и звук").getAttribute("aria-pressed")).toBe("true");
  await user.click(button("Шаг громкости 10%"));
  await user.click(screen.getByRole("option", { name: "20%" }));
  expect(configureWake).toHaveBeenCalledWith(false, initial.words, undefined,
    { enabled: true, step: 20, fallback: true, disabled: [], aliases: {} });
  await user.click(button("При максимуме прибавлять звук компьютера"));
  expect(screen.getByText(/меняют только громкость музыки/)).toBeTruthy();
  await user.click(screen.getByText("Звук компьютера"));
  await user.click(button("Выключить звук компьютера"));
  await user.click(button("Музыка и звук"));
  expect(configureWake).toHaveBeenLastCalledWith(false, initial.words, undefined,
    { enabled: false, step: 20, fallback: false, disabled: ["pc_mute"], aliases: {} });
  await user.click(button("Музыка и звук"));
  await user.click(button("Выключить звук компьютера"));
  expect(configureWake).toHaveBeenLastCalledWith(false, initial.words, undefined,
    { enabled: true, step: 20, fallback: false, disabled: [], aliases: {} });
  expect(reconnectWake).not.toHaveBeenCalled();
});

it("rejects built-in aliases, preserves existing phrases on edits and retains a failed draft", async () => {
  const user = userEvent.setup();
  const settings = { enabled: true, step: 5, fallback: false, disabled: ["pause"], aliases: { play: ["играй"] } };
  vi.mocked(wakeStatus).mockResolvedValue({ ...initial, music: settings });
  let revision = 0;
  vi.mocked(configureWake).mockImplementation(async (enabled, words, quality, music) =>
    ({ ...initial, enabled, words, quality, music, revision: ++revision }));
  render(<WakePage/>);
  await user.click(await screen.findByText("Яндекс Музыка"));
  await user.click(screen.getByText("Следующий трек"));
  const input = screen.getByRole<HTMLInputElement>("textbox", { name: "Своя фраза для команды «Следующий трек»" });
  await user.type(input, "Переключи трек{Enter}");
  expect(screen.getByText("Такая фраза уже есть в командах.")).toBeTruthy();
  expect(configureWake).not.toHaveBeenCalled();
  await user.clear(input);
  vi.mocked(configureWake).mockRejectedValueOnce("invalid_music");
  await user.type(input, "Листай   дальше{Enter}");
  expect(input.value).toBe("Листай   дальше");
  await user.keyboard("{Enter}");
  expect(configureWake).toHaveBeenLastCalledWith(false, initial.words, undefined,
    { ...settings, aliases: { play: ["играй"], next: ["Листай дальше"] } });
  await user.click(button("Удалить «Листай дальше»"));
  expect(configureWake).toHaveBeenLastCalledWith(false, initial.words, undefined, settings);
});

it("checks typed text against saved commands without using a microphone and clears stale results", async () => {
  await setLocale("en");
  const user = userEvent.setup();
  vi.mocked(wakePreview).mockResolvedValueOnce("level").mockResolvedValueOnce("pc_mute")
    .mockResolvedValueOnce("skydive").mockResolvedValueOnce("miss");
  render(<WakePage/>);
  await screen.findByText("Voice commands");
  const input = screen.getByRole("searchbox", { name: "Phrase to check" });
  for (const [phrase, result] of [
    ["громкость музыки на 30 процентов", "Match — Set music volume."],
    ["выключи звук на компьютере", "Match — Mute computer."],
    ["Jarvis", "Match — Activate Skydive."],
    ["нет", "No enabled command matches."],
  ]) {
    await user.type(input, phrase + "{Enter}");
    expect(await screen.findByText(result)).toBeTruthy();
    expect(wakePreview).toHaveBeenLastCalledWith(phrase);
    await user.clear(input);
    expect(screen.queryByText(result)).toBeNull();
  }
  expect(configureWake).not.toHaveBeenCalled();
  expect(reconnectWake).not.toHaveBeenCalled();
  expect(wakeProbe).not.toHaveBeenCalled();
});
