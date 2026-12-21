import { useCallback, useEffect, useRef, useState } from "react";
import { configureWake, onWake, reconnectWake, wakeStatus, type WakeState } from "../bridge/wake";
import { Icon } from "../components/Icon";
import { Card, CardHead, PageHeader, SectionLabel, Switch } from "../components/Shell";
import { t, useLocale } from "../i18n";
import "./WakePage.css";
import { WakeQualityCard } from "./WakeQualityCard";
import { WakeMusic } from "./WakeMusic";
import { WakeJournal } from "./WakeJournal";

function errorText(code: string) {
  switch (code) {
    case "invalid_words": return t("Добавьте от 1 до 16 разных фраз. В каждой должно быть не менее трёх букв и не более 48 символов. Допустимы буквы, цифры, пробел и дефис.");
    case "storage": return t("Изменение не сохранено. После перезапуска вернётся прежняя настройка микрофона.");
    case "model": return t("Выберите локальную модель распознавания в разделе «Модели».");
    case "busy": return t("Дождитесь окончания текущей операции и повторите попытку.");
    case "unsupported": return t("Голосовые команды недоступны в этой версии Sotto.");
    case "invalid_music": return t("Не удалось сохранить команды. Проверьте свои фразы.");
    case "microphone": return t("Проверьте подключение микрофона и доступ к нему.");
    case "engine": return t("Ошибка локального распознавания. Проверьте модель.");
    default: return t("Не удалось получить состояние голосовых команд.");
  }
}

function phaseText(state: WakeState | null) {
  if (!state) return t("Загрузка…");
  if (!state.enabled && state.phase !== "error") return t("Ожидание выключено");
  if (state.phase === "checking") return t("Проверяем…");
  if (state.phase === "monitoring" || state.blocked) return t("Ожидание приостановлено");
  switch (state.phase) {
    case "off": return t("Ожидание выключено");
    case "starting": return t("Включаем ожидание…");
    case "listening": return t("Ожидание голосовой команды");
    case "paused": return t("Ожидание приостановлено");
    case "locked": return t("Ожидание приостановлено");
    case "error": return errorText(state.issue);
  }
}

function returnStatus(state: WakeState) {
  if (!state.enabled || state.helper === "unavailable" || state.helper === "connecting" || state.helper === "off") {
    return state.blocked ? t("При включённом ожидании модуль сам проверит прошлый сеанс после подключения.") : null;
  }
  if (state.phase !== "monitoring" && state.phase !== "locked" && (!state.blocked || state.phase === "checking")) return null;
  switch (state.audio) {
    case "unchecked": return t("Проверяем в Windows, использует ли Skydive микрофон.");
    case "active": return t("Skydive использует микрофон. Завершите разговор голосовой командой в Skydive или вручную.");
    case "unknown": return t("Windows пока не подтвердила состояние микрофона. Новый вызов недоступен. Повторяем проверку в фоне.");
    case "idle":
    case "inactive": return t("Захват звука не обнаружен. Короткая пауза перед возвратом к ожиданию.");
  }
}

function phraseHint(word: string) {
  return t("В тишине достаточно слова «{p0}». В длинной фразе используйте обращение «Эй, {p0}» или «{p0}, включись».", { p0: word });
}

function listeningNotice() {
  return t("После включения ожидание запускается вместе с Sotto. Подтвердите запрос Windows (UAC) для SottoSkydiveMic.exe один раз за сеанс. Голос и экран могут передаваться OpenAI и расходовать лимиты.");
}

function useWake(probing = false) {
  useLocale();
  const [state, setState] = useState<WakeState | null>(null);
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const current = useRef<WakeState | null>(null);
  const running = useRef(false);
  const accept = useCallback((next: WakeState) => {
    if (current.current && next.revision <= current.current.revision) return;
    current.current = next;
    setState(next);
    setError("");
  }, []);

  useEffect(() => {
    let active = true;
    const receive = (next: WakeState) => { if (active) accept(next); };
    const unsubscribe = onWake(receive);
    void wakeStatus().then(receive, reason => {
      if (active && !current.current) setError(reason instanceof Error ? reason.message : String(reason));
    });
    return () => { active = false; unsubscribe(); };
  }, [accept]);

  async function run(request: () => Promise<WakeState>) {
    const snapshot = current.current;
    if (running.current || snapshot !== state || snapshot?.phase === "checking") return false;
    running.current = true;
    setPending(true);
    setError("");
    try {
      const result = await request();
      accept(result);
      return result.issue !== "storage";
    } catch (reason) {
      if (current.current === snapshot) setError(reason instanceof Error ? reason.message : String(reason));
      return false;
    } finally {
      running.current = false;
      setPending(false);
    }
  }

  const busy = probing || pending || state?.phase === "checking";
  const monitoring = state?.phase === "monitoring";
  const disabled = !state || busy || monitoring || state.helper === "connecting";
  const toggle = <Switch label={t("Постоянное прослушивание")} on={state?.enabled ?? false}
    disabled={disabled && !(monitoring && state?.enabled && !pending)} onChange={enabled => {
      if (state) void run(() => configureWake(enabled, state.words));
    }}/>;
  const feedback = error && <div className="wake-error" role="alert">
    {errorText(error)}
    {!state && <button type="button" className="btn" disabled={busy}
      onClick={() => void run(wakeStatus)}>{t("Повторить")}</button>}
  </div>;
  const canReconnect = state?.enabled && state.helper === "unavailable";
  const status = <div className="wake-row wake-note">
    <div className="wake-status" role="status">
      <div>{phaseText(state)}</div>
      {state?.helper === "connecting" && <div>{t("Ожидаем разрешения Windows…")}</div>}
      {canReconnect && <div>{t("Модуль Skydive не подключён. Обычная диктовка доступна.")}</div>}
    </div>
    {state?.helper === "connected" && <span>{state.enabled
      ? t("Модуль подключён")
      : t("Модуль подключён. Повторное разрешение не нужно.")}</span>}
    {canReconnect && <button type="button" className="btn" disabled={disabled}
      onClick={() => void run(reconnectWake)}>{t("Подключить")}</button>}
  </div>;
  return { state, disabled, run, toggle, status, feedback };
}

const firstWakeWord = "Джарвис"; // i18n-ignore: the configured speech token is independent of UI language

function wordError(word: string, words: string[]) {
  if (words.length >= 16) return t("Можно добавить не больше 16 слов или фраз.");
  if (word.startsWith("-") || word.endsWith("-")) return t("Дефис можно ставить только внутри фразы.");
  if ([...word].length > 48 || !/^[\p{L}\p{Nd} -]+$/u.test(word) ||
      (word.match(/\p{L}/gu)?.length ?? 0) < 3) return errorText("invalid_words");
  const normalized = (text: string) => text.toLowerCase().replace(/ё/g, "е"); // i18n-ignore: Russian spelling
  if (words.some(saved => normalized(saved) === normalized(word))) {
    return t("Это слово или фраза уже есть в списке.");
  }
  return "";
}

export function WakePage() {
  const [probing, setProbing] = useState(false);
  const { state, disabled, run, toggle, status, feedback } = useWake(probing);
  const [draft, setDraft] = useState("");
  const [invalid, setInvalid] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const words = state?.words ?? [];
  const word = draft.trim().replace(/\s+/g, " ");
  const validation = invalid ? wordError(word, words) : "";
  const monitoring = state?.phase === "monitoring";
  const afterCall = state && returnStatus(state);

  async function add() {
    if (!state || disabled) return;
    if (wordError(word, words)) {
      setInvalid(true);
      input.current?.focus();
      return;
    }
    if (await run(() => configureWake(state.enabled, [...words, word]))) {
      setDraft(value => value === draft ? "" : value);
      setInvalid(false);
    }
  }

  return (
    <div className="page wake-page">
      <PageHeader title={t("Голосовые команды")}
        sub={t("Одно прослушивание для Skydive, Яндекс Музыки и звука компьютера. Фразы распознаются локально. Может сработать и чужой голос.")}/>
      <div className="card-stack card-stack--rows">
        <Card pad="rows">
          <CardHead icon="mic" title={t("Постоянное прослушивание")}
            sub={listeningNotice()}
            actions={toggle}/>
          {status}
          {feedback}
        </Card>
        <WakeQualityCard state={state} disabled={disabled} probing={probing} setProbing={setProbing}
          update={q => state ? run(() => configureWake(state.enabled, state.words, q)) : Promise.resolve(false)}/>
        <SectionLabel>{t("Команды")}</SectionLabel>
        <Card pad="rows">
          <CardHead icon="play" title={t("Активация Skydive")} sub={phraseHint(words[0] ?? firstWakeWord)}/>
          <div className="wake-row wake-words">
            {words.map(saved => <button type="button" className="btn" key={saved}
              aria-label={t("Удалить «{p0}»", { p0: saved })} disabled={disabled || words.length === 1}
              onClick={() => {
                if (state) void run(() => configureWake(state.enabled, words.filter(item => item !== saved)));
              }}>
              <span>{saved}</span><span aria-hidden="true">×</span>
            </button>)}
          </div>
          <form className="wake-row wake-add" onSubmit={event => { event.preventDefault(); void add(); }}>
            <input className="field" ref={input} value={draft} disabled={disabled}
              placeholder={t("Ещё одно ключевое слово")} aria-label={t("Ещё одно ключевое слово")}
              aria-invalid={!!validation} aria-describedby={validation ? "wake-validation" : undefined}
              onChange={event => { setDraft(event.target.value); setInvalid(false); }}/>
            <button className="btn" type="submit" disabled={disabled}>{t("Добавить")}</button>
          </form>
          {validation && <div className="wake-error" role="alert" id="wake-validation">{validation}</div>}
          <div className="wake-note wake-explain">{t("Модуль отправит Ctrl+D один раз, только если панель Skydive в фокусе, значок показывает выключенный микрофон и захвата звука нет.")}</div>
        </Card>
        <WakeMusic state={state} disabled={disabled}
          update={music => state ? run(() => configureWake(state.enabled, state.words, undefined, music)) : Promise.resolve(false)}/>
        <SectionLabel>{t("После разговора")}</SectionLabel>
        <Card pad="rows">
          <CardHead icon="shield" title={t("Возврат к ожиданию")}
            sub={t("Когда Windows подтвердит, что Skydive больше не использует микрофон, Sotto снова начнёт ждать фразу. Панель можно свернуть.")}/>
          <div className="wake-status wake-note" role="status">
            {afterCall && <div className="wake-row">{afterCall}</div>}
            {monitoring && state?.audio === "active" && <div>{t("Выключение ожидания не выключает микрофон Skydive.")}</div>}
            {!monitoring && state?.issue === "launch" && <div>{t("Не удалось отправить запрос на запуск Skydive.")}</div>}
            {state?.blocked && state.issue === "storage" && <div className="wake-error">{errorText("storage")}</div>}
          </div>
        </Card>
        <WakeJournal/>
      </div>
    </div>
  );
}

export function WakeIntroduction() {
  const { state, toggle, status, feedback } = useWake();
  return <>
    <div className="onboarding__grid">
      <Card pad="rows">
        <Icon name="mic" size={26}/>
        <h2>{t("Включите ожидание")}</h2>
        <p>{t("Sotto слушает микрофон даже в трее и может откликнуться на чужой голос. После проверок она сама отправит Ctrl+D в Skydive.")}</p>
      </Card>
      <Card pad="rows">
        <Icon name="play" size={26}/>
        <h2 className="wake-example">{t("Скажите «{p0}»", { p0: state?.words[0] ?? firstWakeWord })}</h2>
        <p>{phraseHint(state?.words[0] ?? firstWakeWord)}</p>
      </Card>
      <Card pad="rows">
        <Icon name="shield" size={26}/>
        <h2>{t("После разговора")}</h2>
        <p>{t("Когда Windows подтвердит, что Skydive больше не использует микрофон, Sotto снова начнёт ждать фразу. Панель можно свернуть.")}</p>
      </Card>
    </div>
    <Card pad="rows" className="wake-intro">
      <CardHead title={t("Постоянное прослушивание")}
        sub={listeningNotice()}
        actions={toggle}/>
      {state && (state.enabled || state.blocked || state.phase === "error" || state.helper === "connected") && status}
      {feedback}
    </Card>
  </>;
}
