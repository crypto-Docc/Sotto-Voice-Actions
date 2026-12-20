// @vitest-environment happy-dom
import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { rustInvoke } from "../bridge/rustInvoke";
import { takeFolder, takeStart, takeReveal } from "../bridge/take";
import { NAV_GROUPS } from "../components/Shell";
import { setLocale } from "../i18n";
import TakePage from "./TakePage";

vi.mock("../bridge/rustInvoke", () => ({ rustInvoke: vi.fn() }));
const ipc = vi.mocked(rustInvoke);
const folder = "C:\\Example\\Skydive\\FL Studio\\Takes";
const button = (name: string) => screen.getByRole<HTMLButtonElement>("button", { name });

beforeEach(async () => {
  vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
  ipc.mockReset();
  await setLocale("ru");
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

it("blocks native recording actions outside Windows", async () => {
  vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux x86_64");
  for (const request of [takeFolder, takeStart, takeReveal]) {
    await expect(request()).rejects.toThrow("unsupported");
  }
  expect(ipc).not.toHaveBeenCalled();
});

it("places audio recording directly after voice activation only in the portable Windows menu", () => {
  const entries = (portable: boolean) => NAV_GROUPS(portable).flatMap(group => group.items.map(item => item.id));
  expect(entries(false)).not.toContain("take");
  const visible = entries(true);
  expect(visible).toContain("wake");
  expect(visible[visible.indexOf("wake") + 1]).toBe("take");
});

it("reads only the folder on entry, then uses independent parameterless actions", async () => {
  const user = userEvent.setup();
  ipc.mockResolvedValueOnce(folder);
  render(<TakePage/>);
  await screen.findByText(folder);
  expect(ipc.mock.calls).toEqual([["take_folder"]]);
  expect(screen.getByText(/без преобразования в текст/).textContent).toContain("Паузы");
  expect(screen.getByText(/3 секунды/)).toBeTruthy();
  expect(screen.getByText(/Стоп и сохранить/).textContent).toContain("60 секунд");
  expect(screen.getByText(/Запиши звук/).textContent).toContain("инструкция настроена");
  await user.click(button("Открыть папку"));
  expect(ipc.mock.calls).toEqual([["take_folder"], ["take_reveal"]]);
  await user.click(button("Начать запись"));
  expect(ipc.mock.calls).toEqual([["take_folder"], ["take_reveal"], ["take_start"]]);
  expect(screen.queryByText(/запись сохранена/i)).toBeNull();
});

it("does not submit a second request while the recorder is opening", async () => {
  const user = userEvent.setup();
  let finish!: () => void;
  const pending = new Promise<void>(resolve => { finish = resolve; });
  ipc.mockResolvedValueOnce(folder).mockReturnValueOnce(pending);
  render(<TakePage/>);
  await screen.findByText(folder);
  const start = button("Начать запись");
  await user.dblClick(start);
  expect(start.disabled).toBe(true);
  expect(ipc.mock.calls).toEqual([["take_folder"], ["take_start"]]);
  await act(async () => { finish(); await pending; });
  expect(start.disabled).toBe(false);
});

it.each([
  ["busy", "Запись уже запущена"],
  ["unavailable", "Не удалось открыть окно записи"],
  ["folder", "Папка записей недоступна"],
  ["private detail", "Не удалось открыть окно записи"],
])("handles %s without displaying native error details", async (code, message) => {
  const user = userEvent.setup();
  ipc.mockResolvedValueOnce(folder).mockRejectedValueOnce(code);
  render(<TakePage/>);
  await screen.findByText(folder);
  await user.click(button("Начать запись"));
  expect(screen.getByRole("alert").textContent).toContain(message);
  expect(screen.queryByText(/private detail/)).toBeNull();
  expect(button("Начать запись").disabled).toBe(false);
});

it("retries only the path lookup and keeps the actual path after a reveal failure", async () => {
  const user = userEvent.setup();
  const longPath = "D:\\" + "a".repeat(155) + "\\Takes";
  ipc.mockRejectedValueOnce("folder").mockResolvedValueOnce(longPath).mockRejectedValueOnce("folder");
  render(<TakePage/>);
  await screen.findByRole("alert");
  await user.click(button("Повторить попытку"));
  await screen.findByText(longPath);
  await user.click(button("Открыть папку"));
  expect(screen.getByRole("alert").textContent).toContain("Папка записей недоступна");
  expect(screen.getByText(longPath)).toBeTruthy();
  expect(ipc.mock.calls).toEqual([["take_folder"], ["take_folder"], ["take_reveal"]]);
});

it("shows English UI without translating the configured Russian trigger", async () => {
  await setLocale("en");
  ipc.mockResolvedValueOnce(folder);
  render(<TakePage/>);
  await screen.findByText(folder);
  expect(button("Start recording")).toBeTruthy();
  expect(button("Open folder")).toBeTruthy();
  expect(screen.getByText(/If Skydive/).textContent).toContain("Запиши звук");
});

it("only deletes a selected WAV after explicit confirmation", async () => {
  const user = userEvent.setup();
  const take = {name:"Take-20261220-163000-102-abcdef.wav",bytes:100000,modified:10};
  ipc.mockResolvedValueOnce(folder).mockResolvedValueOnce([take]).mockResolvedValueOnce(undefined);
  render(<TakePage/>);
  await screen.findByText(folder);
  await user.click(button("Показать записи"));
  await user.click(button("Удалить «" + take.name + "»"));
  await user.click(button("Отмена"));
  expect(ipc.mock.calls).toEqual([["take_folder"],["take_list"]]);
  await user.click(button("Удалить «" + take.name + "»"));
  await user.click(button("Удалить файл"));
  expect(ipc.mock.calls[2]).toEqual(["take_delete",take]);
  expect(screen.queryByText(take.name)).toBeNull();
});
