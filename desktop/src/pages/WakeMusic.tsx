import { useEffect, useState } from "react";
import { musicExamples, wakePreview, type Music, type WakeState } from "../bridge/wake";
import { CustomSelect } from "../components/CustomSelect";
import { Card, CardHead, Switch } from "../components/Shell";
import { t } from "../i18n";
import { commandName, commandNames, player, computer, type Command } from "./wakeCommands";

const defaults: Music = { enabled: true, step: 10, fallback: true, disabled: [], aliases: {} };
const steps = Array.from({ length: 20 }, (_, i) => ({ value: i + 1, label: (i + 1) + "%" }));
type Examples = Record<string, string[]>;

function previewLabel(id: string) {
  if (id === "skydive") return t("Активация Skydive");
  return commandName(id);
}

function PhrasePreview({ disabled }: { disabled: boolean }) {
  const [text, setText] = useState("");
  const [checking, setChecking] = useState(false);
  const [result, setResult] = useState("");
  async function preview() {
    if (!text.trim() || checking || disabled) return;
    setChecking(true);
    setResult("");
    try {
      const name = previewLabel(await wakePreview(text.trim()));
      setResult(name ? t("Совпадение — {p0}.", { p0: name }) : t("Нет совпадения с включёнными командами."));
    } catch {
      setResult(t("Не удалось проверить фразу. Повторите попытку."));
    } finally {
      setChecking(false);
    }
  }
  return <Card pad="rows">
    <CardHead icon="test" title={t("Проверка фразы")}
      sub={t("Введите фразу. Sotto сверит её с сохранёнными настройками без выполнения команды и доступа к микрофону.")}/>
    <form className="wake-row wake-add" onSubmit={event => { event.preventDefault(); void preview(); }}>
      <input className="field" type="search" disabled={disabled || checking} value={text}
        placeholder={t("Фраза для проверки")} aria-label={t("Фраза для проверки")}
        onChange={event => { setText(event.target.value); setResult(""); }}/>
      <button className="btn" disabled={disabled || checking || !text.trim()} type="submit">
        {checking ? t("Проверяем…") : t("Проверить фразу")}
      </button>
    </form>
    {result && <div className="wake-note wake-explain" role="status">{result}</div>}
  </Card>;
}

function CommandRow({ id, label, examples, music, disabled, save }: {
  id: Command; label: string; examples: Examples; music: Music; disabled: boolean;
  save: (patch: Partial<Music>) => Promise<boolean>;
}) {
  const [draft, setDraft] = useState("");
  const [error, setError] = useState("");
  const phrase = draft.trim().replace(/\s+/g, " ");
  const on = !music.disabled.includes(id);
  const aliases = music.aliases[id] ?? [];
  const builtIn = examples[id] ?? [];

  async function changeAliases(next: string[]) {
    const updated = { ...music.aliases };
    if (next.length) updated[id] = next;
    else delete updated[id];
    setError("");
    if (!await save({ aliases: updated })) {
      setError(t("Фразы не сохранены. Проверьте написание и повторы."));
      return;
    }
    if (next.length > aliases.length) setDraft("");
  }

  function add() {
    if (disabled || !phrase) return;
    if (aliases.length >= 32 || [...phrase].length > 64 || (phrase.match(/\p{L}/gu)?.length ?? 0) < 3) {
      setError(t("До 32 фраз на команду. В каждой от трёх букв и до 64 символов."));
      return;
    }
    if ([...Object.values(examples), ...Object.values(music.aliases)].some(list =>
      list.some(value => value.toLowerCase() === phrase.toLowerCase()))) {
      setError(t("Такая фраза уже есть в командах."));
      return;
    }
    void changeAliases([...aliases, phrase]);
  }

  return <div className="wake-command">
    <details>
      <summary>{label}
        <span className="wake-note">{[builtIn[0], aliases[0]].filter(Boolean).join(" · ")}</span>
      </summary>
      {builtIn.length > 0 && <p className="wake-note">{builtIn.join(" · ")}</p>}
      {!!aliases.length && <div className="wake-row wake-words">
        {aliases.map(alias => <button type="button" key={alias} className="btn" disabled={disabled}
          aria-label={t("Удалить «{p0}»", { p0: alias })}
          onClick={() => void changeAliases(aliases.filter(value => value !== alias))}>
          <span>{alias}</span><span aria-hidden="true">×</span>
        </button>)}
      </div>}
      <form className="wake-row wake-add" onSubmit={event => { event.preventDefault(); add(); }}>
        <input className="field" aria-label={t("Своя фраза для команды «{p0}»", { p0: label })}
          placeholder={t("Своя фраза")} value={draft} disabled={disabled}
          onChange={event => { setDraft(event.target.value); setError(""); }}/>
        <button className="btn" type="submit" disabled={disabled || !phrase}>{t("Добавить фразу")}</button>
      </form>
      {error && <div className="wake-error" role="alert">{error}</div>}
    </details>
    <Switch label={label} on={on} disabled={disabled}
      onChange={enabled => void save({ disabled: enabled ? music.disabled.filter(x => x !== id) : [...music.disabled, id] })}/>
  </div>;
}

export function WakeMusic({ state, disabled, update }: {
  state: WakeState | null; disabled: boolean; update: (music: Music) => Promise<boolean>;
}) {
  const music = state?.music ?? defaults;
  const [examples, setExamples] = useState<Examples | null>(null);
  const [retry, setRetry] = useState(0);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let active = true;
    setFailed(false);
    void musicExamples().then(data => { if (active) setExamples(data); },
      () => { if (active) setFailed(true); });
    return () => { active = false; };
  }, [retry]);
  const save = (patch: Partial<Music>) => update({ ...music, ...patch });
  const labels = commandNames();
  const groups = [
    { title: t("Яндекс Музыка"), ids: player,
      hint: t("Для точного уровня скажите «громкость музыки на 30 процентов».") },
    { title: t("Звук компьютера"), ids: computer,
      hint: t("Чтобы изменить общую громкость Windows, добавьте «на компьютере».") },
  ];
  return <>
    <Card pad="rows" className="wake-music">
      <CardHead icon="headphones" title={t("Музыка и звук")}
        sub={music.enabled ? t("Команды работают только при постоянном прослушивании. Скажите фразу отдельно, без имени.")
          : t("Команды музыки и звука выключены. Можно редактировать фразы и настройки.")}
        actions={<Switch label={t("Музыка и звук")} on={music.enabled} disabled={disabled}
          onChange={enabled => void save({ enabled })}/>}/>
      <div className="wake-row">
        <span>{t("Шаг громкости")}</span>
        <CustomSelect value={music.step} options={steps} disabled={disabled}
          ariaLabel={t("Шаг громкости")} onChange={step => void save({ step })}/>
      </div>
      <div className="wake-row">
        <div className="wake-status">{t("При максимуме прибавлять звук компьютера")}
          <div className="wake-note">{music.fallback
            ? t("Если Яндекс Музыка уже на 100%, «погромче» прибавит 2 п. п. в Windows. «Потише» уменьшает только громкость музыки.")
            : t("«Погромче» и «потише» меняют только громкость музыки.")}</div>
        </div>
        <Switch label={t("При максимуме прибавлять звук компьютера")}
          on={music.fallback} disabled={disabled} onChange={fallback => void save({ fallback })}/>
      </div>
      {failed ? <div className="wake-error" role="alert">
        {t("Не удалось загрузить примеры команд.")}
        <button type="button" className="btn" onClick={() => setRetry(retry + 1)}>{t("Повторить")}</button>
      </div> : !examples ? <div className="wake-row wake-note">{t("Загрузка…")}</div> :
        groups.map(({ title, ids, hint }) => <details className="wake-group" key={title}>
          <summary>{title}<span className="wake-note">{ids.map(id => examples[id]?.[0]).filter(Boolean).slice(0, 2).join(" · ")}</span></summary>
          <p className="wake-note">{hint} {t("Раскройте команду, чтобы увидеть примеры или добавить свою фразу.")}</p>
          {ids.map(id => <CommandRow key={id} id={id} label={labels[id]}
            examples={examples} music={music} disabled={disabled} save={save}/>)}
        </details>)}
    </Card>
    <PhrasePreview key={JSON.stringify([state?.words, state?.quality, music])} disabled={disabled}/>
  </>;
}
