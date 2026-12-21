// @vitest-environment happy-dom
import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { clearJournal, readJournal, subscribeJournal, type JournalSnapshot } from "../bridge/wakeJournal";
import { setLocale } from "../i18n";
import { WakeJournal } from "./WakeJournal";

vi.mock("../bridge/wakeJournal", () => ({
  readJournal: vi.fn(), clearJournal: vi.fn(), subscribeJournal: vi.fn(),
}));

let push: (result: JournalSnapshot)=>void;
const stop=vi.fn();
const sample:JournalSnapshot={revision:3,entries:[
  {id:3,at:1700000000200,kind:"blocked",word:null},
  {id:2,at:1700000000100,kind:"matched",word:"Джарвис"},
  {id:1,at:1700000000000,kind:"miss",word:"unrelated text"},
]};
beforeEach(async()=>{
  vi.resetAllMocks();
  await setLocale("ru");
  vi.mocked(subscribeJournal).mockImplementation(callback=>{push=callback;return stop;});
});
afterEach(cleanup);
it("describes all music commands and skipped actions without exposing phrases", async () => {
  const ids = ["next", "previous", "play", "pause", "quieter", "louder", "mute", "unmute",
    "pc_quieter", "pc_louder", "pc_mute", "pc_unmute", "level", "fallback", "unavailable",
    "failed", "unsupported", "ambiguous", "busy", "repeat"];
  vi.mocked(readJournal).mockResolvedValue({ revision: 2, entries: ids.map((kind, id) =>
    ({ kind: "music_" + kind, id, at: 1700000000000, word: "hidden phrase" })) });
  render(<WakeJournal/>);
  expect(await screen.findAllByRole("listitem")).toHaveLength(ids.length);
  expect(screen.getByText("Установить громкость музыки")).toBeTruthy();
  expect(screen.getByText(/завершён ли голосовой сеанс Skydive/)).toBeTruthy();
  expect(screen.queryByText(/Неизвестное событие|hidden phrase/)).toBeNull();
});
it("uses the icon only at launch and Windows capture events for automatic recovery", async () => {
  const kinds = ["helper_ready", "helper_unavailable", "mic_clicked", "mic_not_found", "mic_wait",
    "mic_on", "mic_off", "retry_ready", "mic_uncertain", "mic_manual"];
  vi.mocked(readJournal).mockResolvedValue({ revision: 10, entries: kinds.map((kind, id) =>
    ({ kind, id, at: 1700000000000, word: "private" })) });
  render(<WakeJournal/>);
  const rows = await screen.findAllByRole("listitem");
  expect(rows.map(row => row.lastElementChild?.textContent)).toEqual([
    expect.stringContaining("Модуль микрофона"),
    expect.stringContaining("Подключить"),
    expect.stringContaining("отправил Ctrl+D один раз"),
    expect.stringMatching(/фокус панели или состояние значка.*Ctrl\+D не отправлено/),
    expect.stringContaining("Проверяем в Windows"),
    "Skydive использует микрофон.",
    expect.stringContaining("Windows не обнаружила активного захвата"),
    expect.stringContaining("Для вызова нужна новая фраза"),
    expect.stringContaining("Повторяем проверку в фоне"),
    expect.stringContaining("Обычная диктовка доступна"),
  ]);
  expect(screen.queryByText(/private/)).toBeNull();
});
it("describes automatic checks and a long utterance without prompting for manual confirmation", async () => {
  vi.mocked(readJournal).mockResolvedValue({ revision: 4, entries:
    ["restored", "locked", "blocked", "long"].map((kind, id) => ({ kind, id, at: 1700000000000, word: null })) });
  render(<WakeJournal/>);
  const rows = await screen.findAllByRole("listitem");
  expect(rows[0].textContent).toContain("автоматически проверит прошлый сеанс");
  expect(rows[1].textContent).toContain("до подтверждения от Windows");
  expect(rows[2].textContent).toContain("Продолжаем проверку в фоне");
  expect(rows[3].textContent).toContain("по частям");
  expect(screen.queryByText(/Проверьте|подтвердите|Сократите/)).toBeNull();
});
it("identifies Windows initialization, device and worker failures separately", async()=>{
  vi.mocked(readJournal).mockResolvedValue({revision:4,entries:
    ["audio_mode","audio_com","audio_enumerator","audio_worker"].map((kind,id)=>({kind,id,at:1700000000000,word:null}))});
  render(<WakeJournal/>);
  expect(await screen.findByText(/конфликта режимов COM/)).toBeTruthy();
  expect(screen.getByText(/подготовить проверку аудио/)).toBeTruthy();
  expect(screen.getByText(/список аудиоустройств/)).toBeTruthy();
  expect(screen.getByText(/Проверка прервана/)).toBeTruthy();
});
it("does not expose matched words, separates failures and rejects events from before a clear", async()=>{
  vi.mocked(readJournal).mockResolvedValue(sample);
  vi.mocked(clearJournal).mockResolvedValue({revision:4,entries:[]});
  const view=render(<WakeJournal/>);
  expect(await screen.findByText("Обращение распознано. Проверяем Skydive.")).toBeTruthy();
  expect(screen.queryByText(/unrelated text/)).toBeNull();
  expect(screen.getAllByRole("listitem")[0].textContent).toContain("Запрос не отправлен");
  await userEvent.setup().click(screen.getByRole("button",{name:"Очистить"}));
  act(()=>push(sample));
  expect(screen.getByText("Пока нет событий.")).toBeTruthy();
  expect(clearJournal).toHaveBeenCalledTimes(1);
  view.unmount();
  expect(stop).toHaveBeenCalledOnce();
});
it("uses an incoming snapshot even if the initial read is late",async()=>{
  let resolve!:(r:JournalSnapshot)=>void;
  vi.mocked(readJournal).mockReturnValue(new Promise(done=>{resolve=done;}));
  render(<WakeJournal/>);
  act(()=>push({revision:4,entries:[{id:4,at:1700000000300,kind:"accepted",word:null}]}));
  await act(async()=>{resolve(sample);});
  expect(screen.getByText(/Вызов принят/)).toBeTruthy();
  expect(screen.queryByText(/Запрос не отправлен/)).toBeNull();
});
it("retries the initial read without clearing events",async()=>{
  vi.mocked(readJournal).mockRejectedValueOnce("error").mockResolvedValueOnce(sample);
  render(<WakeJournal/>);
  await userEvent.setup().click(await screen.findByRole("button",{name:"Повторить"}));
  expect(await screen.findByText(/Обращение распознано/)).toBeTruthy();
  expect(screen.queryByText(/Джарвис/)).toBeNull();
  expect(clearJournal).not.toHaveBeenCalled();
});
