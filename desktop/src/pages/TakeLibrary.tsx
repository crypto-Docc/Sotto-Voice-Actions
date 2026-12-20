import { useState } from "react";
import { listTakes, deleteTake, type TakeInfo } from "../bridge/take";
import { Card, CardHead } from "../components/Shell";
import { Modal } from "../components/Modal";
import { t } from "../i18n";

export function TakeLibrary() {
  const [takes, setTakes] = useState<TakeInfo[] | null>(null);
  const [selected, setSelected] = useState<TakeInfo | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  async function update(remove?: TakeInfo) {
    if (busy) return;
    setBusy(true);
    setError(false);
    try {
      if (remove) {
        await deleteTake(remove);
        setSelected(null);
        setTakes(current => current?.filter(take => take.name !== remove.name) ?? null);
      } else setTakes(await listTakes());
    } catch {
      setSelected(null);
      setError(true);
    } finally { setBusy(false); }
  }
  return <Card pad="rows" className="take-library">
    <CardHead title={t("Сохранённые дубли")}
      sub={t("Вы сами удаляете WAV. Срок хранения истории на них не распространяется.")}
      actions={<button className="btn" type="button" disabled={busy} onClick={() => void update()}>
        {takes ? t("Обновить список") : t("Показать записи")}</button>}/>
    {error && <div role="alert">{t("Не удалось получить доступ к записи. Проверьте папку и обновите список.")}</div>}
    {takes && (takes.length ? <ul>{takes.map(take => <li key={take.name}>
      <span>{take.name}</span><small>{t("{p0} МБ", { p0: (take.bytes / 1048576).toFixed(1) })}</small>
      <button type="button" className="btn btn--ghost" disabled={busy} aria-label={t("Удалить «{p0}»", { p0: take.name })}
        onClick={() => setSelected(take)}>{t("Удалить")}</button>
    </li>)}</ul> : <p role="status">{t("В папке пока нет дублей Sotto.")}</p>)}
    {selected && <Modal title={t("Удалить запись безвозвратно?")} busy={busy} onClose={() => setSelected(null)}>
      <div className="modal__body"><p>{selected.name}</p>
        <p>{t("Если проект FL Studio использует этот WAV, он потеряет исходный звук. Копии файла в других папках сохранятся.")}</p></div>
      <div className="modal__foot">
        <button type="button" className="btn" disabled={busy} onClick={() => setSelected(null)}>{t("Отмена")}</button>
        <button type="button" className="btn btn--danger" disabled={busy} onClick={() => void update(selected)}>{t("Удалить файл")}</button>
      </div>
    </Modal>}
  </Card>;
}
