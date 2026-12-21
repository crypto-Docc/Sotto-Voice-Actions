import { useCallback, useEffect, useState } from "react";
import { readJournal, clearJournal, subscribeJournal, type WakeEntry, type JournalSnapshot } from "../bridge/wakeJournal";
import { Card, CardHead } from "../components/Shell";
import { t } from "../i18n";
import { commandName } from "./wakeCommands";

function describe(entry: WakeEntry): [string, string] {
  if (entry.kind.startsWith("music_")) {
    const command = commandName(entry.kind.slice(6));
    if (command) return [t("Команда"), command];
  }
  switch (entry.kind) {
    case "music_fallback": return [t("Громкость"), t("Музыка уже на максимуме. Громкость компьютера увеличена.")];
    case "music_unavailable": return [t("Ошибка"), t("Звук или проигрыватель недоступен.")];
    case "music_failed": return [t("Ошибка"), t("Не удалось выполнить команду управления звуком.")];
    case "music_unsupported": return [t("Ошибка"), t("Эта команда не поддерживается.")];
    case "music_ambiguous": return [t("Пропуск"), t("Несколько совпадений. Команда пропущена.")];
    case "music_busy": return [t("Пропуск"), t("Команда пропущена. Проверьте, завершён ли голосовой сеанс Skydive.")];
    case "music_repeat": return [t("Пропуск"), t("Повтор команды пропущен.")];
    case "off": return [t("Режим"), t("Ожидание выключено.")];
    case "starting": return [t("Режим"), t("Готовим микрофон.")];
    case "listening": return [t("Режим"), t("Ожидание голосовой команды")];
    case "paused": return [t("Пауза"), t("Ожидание приостановлено")];
    case "restored": return [t("Пауза"), t("Модуль автоматически проверит прошлый сеанс после подключения.")];
    case "clip": return [t("Сигнал"), t("Получена короткая реплика.")];
    case "long": return [t("Сигнал"), t("Проверяем длинную реплику по частям.")];
    case "busy": return [t("Пропуск"), t("Распознавание занято. Реплика пропущена.")];
    case "empty": return [t("Пропуск"), t("Речь не распознана.")];
    case "miss": return [t("Пропуск"), t("Речь распознана. Команда не совпала.")];
    case "matched": return [t("Команда"), t("Обращение распознано. Проверяем Skydive.")];
    case "interrupted": return [t("Пропуск"), t("Ожидание прервано. Команда отменена.")];
    case "model": return [t("Ошибка"), t("Выберите локальную модель в разделе «Модели».")];
    case "engine": return [t("Ошибка"), t("Сбой локального распознавания.")];
    case "timeout": return [t("Ошибка"), t("За 8 секунд модель не вернула результат.")];
    case "storage": return [t("Ошибка"), t("Не удалось сохранить настройку или блокировку.")];
    case "microphone": return [t("Ошибка"), t("Микрофон недоступен или перестал передавать звук.")];
    case "audio_mode": return [t("Ошибка"), t("Не удалось проверить микрофон из-за конфликта режимов COM.")];
    case "audio_com": return [t("Ошибка"), t("Не удалось подготовить проверку аудио в Windows.")];
    case "audio_enumerator": return [t("Ошибка"), t("Windows не предоставила список аудиоустройств.")];
    case "audio_worker": return [t("Ошибка"), t("Проверка прервана. Sotto повторит её автоматически.")];
    case "audio_device": return [t("Ошибка"), t("Не удалось проверить устройства записи.")];
    case "audio_read": return [t("Ошибка"), t("Windows не вернула состояние аудиосеанса.")];
    case "audio_shared": return [t("Ошибка"), t("У активного аудиосеанса несколько владельцев.")];
    case "audio_expired": return [t("Проверка"), t("Сеанс записи завершён. Повторяем проверку.")];
    case "audio_changed": return [t("Ошибка"), t("Во время проверки сменился процесс записи.")];
    case "audio_owner": return [t("Ошибка"), t("Не удалось определить владельца активной записи.")];
    case "active": return [t("Проверка"), t("Skydive использует микрофон.")];
    case "idle": return [t("Проверка"), t("Активный захват Skydive не обнаружен.")];
    case "inactive": return [t("Проверка"), t("Сеанс записи Skydive неактивен.")];
    case "before": return [t("Проверка"), t("Проверяю микрофон перед вызовом.")];
    case "blocked": return [t("Пауза"), t("Запрос не отправлен. Продолжаем проверку в фоне.")];
    case "skipped": return [t("Пропуск"), t("Началась диктовка или сменился режим. Запрос не отправлен.")];
    case "accepted": return [t("Запуск"), t("Вызов принят. Ожидаем ответа Skydive.")];
    case "helper_ready": return [t("Модуль"), t("Модуль микрофона Skydive подключён.")];
    case "helper_unavailable": return [t("Модуль"), t("Модуль недоступен. Нажмите «Подключить», чтобы повторить запрос Windows.")];
    case "mic_clicked": return [t("Микрофон"), t("Модуль отправил Ctrl+D один раз. Проверяем захват звука.")];
    case "mic_not_found": return [t("Проверка"), t("Не удалось подтвердить фокус панели или состояние значка. Ctrl+D не отправлено.")];
    case "mic_wait": return [t("Проверка"), t("Проверяем в Windows, использует ли Skydive микрофон.")];
    case "mic_on": return [t("Микрофон"), t("Skydive использует микрофон.")];
    case "mic_off": return [t("Микрофон"), t("Windows не обнаружила активного захвата звука в Skydive.")];
    case "retry_ready": return [t("Режим"), t("Ожидание возобновлено. Для вызова нужна новая фраза.")];
    case "mic_uncertain": return [t("Проверка"), t("Состояние микрофона неизвестно. Повторяем проверку в фоне.")];
    case "mic_manual": return [t("Микрофон"), t("Модуль Skydive не подключён. Обычная диктовка доступна.")];
    case "skydive_com_unavailable": return [t("Ошибка"), t("Служба запуска приложений недоступна.")];
    case "skydive_registration_unverified": return [t("Ошибка"), t("Не удалось проверить ярлык Skydive.")];
    case "skydive_not_registered": return [t("Ошибка"), t("В Windows нет зарегистрированного приложения Skydive.")];
    case "skydive_access_denied": return [t("Ошибка"), t("Windows запретила запуск Skydive.")];
    case "skydive_activation_failed": return [t("Ошибка"), t("Windows не смогла открыть Skydive.")];
    case "locked": return [t("Пауза"), t("Новый вызов недоступен до подтверждения от Windows.")];
    case "unlocked": return [t("Проверка"), t("Автоматическая проверка завершена. Блокировка снята.")];
    default: return [t("Событие"), t("Неизвестное событие.")];
  }
}

const clock = new Intl.DateTimeFormat("ru-RU", {hour:"2-digit",minute:"2-digit",second:"2-digit",hourCycle:"h23"});
export function WakeJournal() {
  const [snapshot,setSnapshot] = useState<JournalSnapshot | null>(null);
  const [failed,setFailed] = useState(false);
  const [busy,setBusy] = useState(false);
  const accept = useCallback((next:JournalSnapshot) => {
    setSnapshot(current => !current || next.revision > current.revision ? next : current);
    setFailed(false);
  },[]);
  useEffect(() => {
    let active = true;
    const receive = (next:JournalSnapshot) => { if (active) accept(next); };
    const stop = subscribeJournal(receive);
    void readJournal().then(receive,()=>{ if (active) setFailed(true); });
    return () => {active=false;stop();};
  },[accept]);
  async function update() {
    if (busy) return;
    setBusy(true);
    try { accept(await (failed ? readJournal() : clearJournal())); }
    catch { setFailed(true); }
    finally {setBusy(false);}
  }
  return <Card pad="rows" className="wake-journal">
    <CardHead title={t("Журнал команд")}
      sub={t("До 50 событий в памяти в пределах срока истории. Без аудио и текста. При выходе журнал очищается.")}
      actions={<button type="button" className="btn btn--ghost" disabled={busy || (!failed && !snapshot?.entries.length)}
        onClick={()=>void update()}>{failed ? t("Повторить") : t("Очистить")}</button>}/>
    {failed && <div className="wake-error" role="alert">{t("Журнал временно недоступен.")}</div>}
    {!failed && !snapshot?.entries.length && <div className="wake-note" role="status">
      {snapshot ? t("Пока нет событий.") : t("Загрузка…")}
    </div>}
    {!!snapshot?.entries.length && <ol className="wake-events" aria-label={t("Журнал команд")} tabIndex={0}>
      {snapshot.entries.map(entry=>{
        const [category,message]=describe(entry);
        const tone=["matched","accepted","helper_ready","retry_ready","mic_on"].includes(entry.kind)
          ? "ok" : category===t("Ошибка") ? "err" : "dim";
        return <li key={entry.id}>
          <time dateTime={new Date(entry.at).toISOString()}>{clock.format(entry.at)}</time>
          <span data-tone={tone}>{category}</span>
          <span>{message}</span>
        </li>;
      })}
    </ol>}
  </Card>;
}
