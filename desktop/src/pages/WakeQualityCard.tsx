import { useEffect, useRef, useState } from "react";
import type { WakeQuality, WakeState } from "../bridge/wake";
import { cancelProbe, wakeProbe, wakeVariants } from "../bridge/wakeQuality";
import { Card, CardHead, Segmented, Switch } from "../components/Shell";
import { t } from "../i18n";
import { commandName } from "./wakeCommands";

const defaults: WakeQuality = { mode: "balanced", corrections: true, vad: true, denoise: true, sensitivity: 0, disabled: [] };

export function WakeQualityCard({ state, disabled, update, probing, setProbing }: {
  state: WakeState | null; disabled: boolean; update: (q: WakeQuality) => Promise<boolean>;
  probing: boolean; setProbing: (value: boolean) => void;
}) {
  const q = state?.quality ?? defaults;
  const [open, setOpen] = useState(false);
  const [groups, setGroups] = useState<string[][] | null>(null);
  const [retry, setRetry] = useState(0);
  const [result, setResult] = useState("");
  const [level, setLevel] = useState(q.sensitivity);
  const probe = useRef("");
  const key = JSON.stringify(state?.words ?? []);
  const modes = [
    { value: "balanced", label: t("Сбалансированный") },
    { value: "sensitive", label: t("Расширенный") },
  ];
  const features = [
    ["corrections", t("Исправлять похожие слова")],
    ["vad", t("Определять человеческую речь")],
    ["denoise", t("Подавлять фоновый шум")],
  ] as const;
  const useForms = q.corrections;
  useEffect(() => { setLevel(q.sensitivity); }, [q.sensitivity]);
  const settings = JSON.stringify([state?.quality, state?.music, state?.enabled]);
  useEffect(() => { setResult(""); }, [key, settings]);
  useEffect(() => {
    if (!open || !useForms || key === "[]") return;
    let live = true;
    setGroups(null);
    void wakeVariants(JSON.parse(key), q.mode).then(data => { if (live) setGroups(data); },
      () => { if (live) setGroups([]); });
    return () => { live = false; };
  }, [key, open, useForms, q.mode, retry]);
  useEffect(() => {
    function stop() {
      const token = probe.current;
      probe.current = "";
      if (token) void cancelProbe(token).catch(() => {});
    }
    function hidden() {
      if (document.hidden) { stop(); setProbing(false); setResult(""); }
    }
    document.addEventListener("visibilitychange", hidden);
    return () => { document.removeEventListener("visibilitychange", hidden); stop(); };
  }, [setProbing]);

  async function test() {
    if (probe.current) {
      const token = probe.current;
      probe.current = "";
      setProbing(false);
      setResult("");
      await cancelProbe(token).catch(() => {});
      return;
    }
    if (!state || state.enabled || disabled) return;
    const token = crypto.randomUUID();
    probe.current = token;
    setProbing(true);
    setResult("");
    try {
      const name = await wakeProbe(token);
      if (token !== probe.current) return;
      if (name?.startsWith("music:")) {
        const command = commandName(name.slice(6));
        setResult(command ? t("Распознано «{p0}». Команда не выполнялась.", { p0: command })
          : t("Неизвестная команда. Действий не было."));
      } else {
        setResult(name ? t("Распознано обращение «{p0}». Skydive не запускался.", { p0: name })
          : t("Совпадений нет. Скажите одну команду и сделайте паузу."));
      }
    } catch (e) {
      if (token !== probe.current) return;
      const code = e instanceof Error ? e.message : String(e);
      setResult(code === "model" ? t("Выберите локальную модель распознавания в разделе «Модели».")
        : code === "empty" ? t("Речь не обнаружена. Проверьте микрофон и чувствительность.")
        : code === "busy" ? t("Завершите диктовку или запись и повторите проверку.")
        : t("Проверка не удалась. Проверьте микрофон и локальную модель."));
    } finally {
      if (token === probe.current) { probe.current = ""; setProbing(false); }
    }
  }
  function change(patch: Partial<WakeQuality>) {
    setResult("");
    void update({ ...q, ...patch }).then(ok => { if (!ok) setLevel(q.sensitivity); });
  }
  return <Card pad="rows" className="wake-quality">
    <CardHead icon="mic" title={t("Качество распознавания")}
      sub={t("{p0} · чувствительность {p1}", { p0: modes.find(m => m.value === q.mode)?.label ?? "", p1: q.sensitivity ? String(q.sensitivity) : t("Авто") })}
      actions={<button type="button" className="btn" aria-expanded={open} disabled={probing}
        onClick={() => setOpen(!open)}>{open ? t("Свернуть") : t("Настроить")}</button>}/>
    {open && <>
      <div className="wake-row"><Segmented options={modes} value={q.mode} disabled={disabled || !useForms}
        onChange={mode => change({ mode: mode as WakeQuality["mode"] })}/></div>
      <div className="wake-note wake-explain">{!useForms ? t("Только точные совпадения с вашими словами.")
        : q.mode === "sensitive" ? t("Больше вариантов произношения. Чужой голос может вызвать Skydive.")
        : t("В длинной речи нужно обращение. Короткие имена проверяются точно.")}</div>
      {features.map(([id, label]) => <div className="wake-row" key={id}>
        <span>{label}</span>
        <Switch label={label} on={q[id]} disabled={disabled} onChange={value => change({ [id]: value })}/>
      </div>)}
      <label className="wake-row wake-level">
        <span>{t("Чувствительность микрофона")}</span>
        <input type="range" min="0" max="100" value={level} disabled={disabled}
          aria-label={t("Чувствительность микрофона")}
          onChange={e => setLevel(Number(e.target.value))}
          onBlur={() => { if (!disabled && level !== q.sensitivity) change({ sensitivity: level }); }}
          onPointerUp={e => { if (!disabled && Number(e.currentTarget.value) !== q.sensitivity) change({ sensitivity: Number(e.currentTarget.value) }); }}
          onKeyUp={() => { if (level !== q.sensitivity) change({ sensitivity: level }); }}/>
        <output>{level || t("Авто")}</output>
      </label>
      <div className="wake-note wake-explain">{t("Крайнее левое положение — авто. Настройки Windows и обычной диктовки не меняются.")}</div>
      {useForms && <div className="wake-forms">
        <strong>{t("Варианты ключевых слов")}</strong>
        <p className="wake-note">{t("Нажмите на вариант, чтобы исключить его из распознавания. Точное имя всегда остаётся активным.")}</p>
        {!groups ? t("Загрузка…") : !groups.length ?
          <button className="btn" type="button" onClick={() => setRetry(retry+1)}>{t("Повторить попытку")}</button>
          : state?.words.map((name,i) => <details key={name}>
            <summary>{name} <span className="wake-note">{groups[i]?.filter(v => !q.disabled.includes(v)).length || t("Только точное совпадение")}</span></summary>
            <div className="wake-row wake-words">
              {groups[i]?.length ? groups[i].map(v => {
                const off = q.disabled.includes(v);
                return <button className="btn" type="button" key={v} aria-pressed={!off} disabled={disabled}
                  onClick={() => change({ disabled: off ? q.disabled.filter(x => x !== v) : [...q.disabled, v] })}>{v}</button>;
              }) : <span className="wake-note">{t("Для коротких имён используйте точное произношение.")}</span>}
            </div>
          </details>)}
      </div>}
      <div className="wake-row wake-test">
        <div className="wake-status wake-note" role="status">
          {probing ? t("Скажите команду и сделайте паузу. Микрофон работает до 7 секунд.") :
            state?.enabled ? t("Для безопасной проверки сначала выключите постоянное прослушивание.") :
            result || t("Одна фраза с микрофона. Без выполнения команд и сохранения речи.")}
        </div>
        <button className="btn btn--primary" type="button" disabled={!probing && (disabled || state?.enabled)}
          onClick={() => void test()}>{probing ? t("Остановить проверку") : t("Проверить распознавание")}</button>
      </div>
    </>}
  </Card>;
}
