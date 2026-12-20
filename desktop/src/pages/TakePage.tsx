import { useEffect, useState } from "react";
import { TakeLibrary } from "./TakeLibrary";
import { takeFolder, takeReveal, takeStart } from "../bridge/take";
import { Icon } from "../components/Icon";
import { Card, CardHead, PageHeader } from "../components/Shell";
import { t } from "../i18n";
import "./TakePage.css";

function errorText(reason: string) {
  switch (reason) {
    case "busy": return t("Запись уже запущена. Завершите её в окне записи.");
    case "folder": return t("Папка записей недоступна. Проверьте права доступа к ней.");
    default: return t("Не удалось открыть окно записи. Попробуйте ещё раз.");
  }
}

export default function TakePage() {
  const [folder, setFolder] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const [pending, setPending] = useState<"start" | "reveal" | null>(null);
  const [error, setError] = useState<{ action: "start" | "reveal"; code: string } | null>(null);

  useEffect(() => {
    let current = true;
    void takeFolder().then(
      path => { if (current) setFolder(path); },
      () => { if (current) setFolder(""); },
    );
    return () => { current = false; };
  }, [revision]);

  async function run(action: "start" | "reveal") {
    if (pending) return;
    setError(null);
    setPending(action);
    try {
      if (action === "start") await takeStart();
      else await takeReveal();
    } catch (reason) {
      setError({ action, code: reason instanceof Error ? reason.message : String(reason) });
    } finally {
      setPending(null);
    }
  }

  return <div className="page take-page">
    <PageHeader title={t("Запись звука")} sub={t("Звук сохраняется в WAV без преобразования в текст. Паузы остаются в записи.")}/>
    <div className="card-stack">
      <Card pad="rows">
        <CardHead icon="mic" title={t("Микрофон Windows по умолчанию")}
          sub={t("Запись начнётся через 3 секунды после запуска.")}
          actions={<button type="button" className="btn btn--primary" disabled={!!pending}
            onClick={() => void run("start")}>
            <Icon name="play" size={13} aria-hidden="true"/>{t("Начать запись")}
          </button>}/>
        <div className="take-limit">
          <Icon name="clock" size={15} aria-hidden="true"/>
          <span>{t("В окне записи нажмите «Стоп и сохранить». Через 60 секунд запись остановится автоматически.")}</span>
        </div>
        {error?.action === "start" && <div role="alert">{errorText(error.code)}</div>}
      </Card>
      <Card pad="rows">
        <CardHead icon="folder" title={t("Папка записей")} actions={folder === ""
          ? <button type="button" className="btn" onClick={() => { setFolder(null); setRevision(v => v + 1); }}>
            {t("Повторить попытку")}
          </button>
          : <button type="button" className="btn" disabled={!folder || !!pending}
            onClick={() => void run("reveal")}>{t("Открыть папку")}</button>}/>
        {folder === "" ? <div role="alert">{errorText("folder")}</div> :
          <div className="take-path" role="status">{folder ?? t("Загрузка…")}</div>}
        {error?.action === "reveal" && <div role="alert">{errorText("folder")}</div>}
      </Card>
      {folder && <TakeLibrary key={folder}/>}
      <div className="take-hint">
        <Icon name="info" size={15} aria-hidden="true"/>
        <span>{t("Если Skydive уже запущен и инструкция настроена, скажите ему «Запиши звук».")}</span>
      </div>
    </div>
  </div>;
}
