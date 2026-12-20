import { useEffect, useRef, useState } from "react";
import { trackUiEvent } from "../../bridge/telemetry";
import type { ConfigChanged } from "./controls";
import { TelemetryExplanation, useTelemetryAnswer } from "./TelemetryControl";
import { t } from "../../i18n";
import { Card } from "../../components/Shell";
import { Icon } from "../../components/Icon";


/** Lazy-loaded one-time notice shown after the first successful dictation when
 *  no explicit decision is stored yet. */
export default function TelemetryConsentBanner({ onConfigChanged, onDismiss }: { onConfigChanged: ConfigChanged; onDismiss: () => void }) {
  const [dialog, setDialog] = useState<"details" | null>(null);
  const shown = useRef(false);
  useEffect(() => {
    const trackVisible = () => {
      if (shown.current || document.visibilityState !== "visible") return;
      shown.current = true;
      trackUiEvent({ type: "telemetry_notice_shown" });
    };
    trackVisible();
    document.addEventListener("visibilitychange", trackVisible);
    return () => document.removeEventListener("visibilitychange", trackVisible);
  }, []);
  const { busy, failure, save, clearError } = useTelemetryAnswer(onConfigChanged, "first_dictation");
  return <Card pad="rows" className="window-banner window-banner--stacked telemetry-consent">
    <div className="window-banner__copy" role="status">
      <strong>{t("Обезличенная аналитика помогает развивать Sotto")}</strong>
      <p>{t("Телеметрия выключена. Обезличенные события показывают, какие модели тормозят, где ломается вставка и какие функции нужны — без голоса, текста, файлов и ключей.")}</p>
      {!dialog && failure}
    </div>
    <div className="window-banner__actions telemetry-consent__actions">
      <button className="btn btn--ghost" type="button" disabled={busy} onClick={() => {
        clearError();
        trackUiEvent({ type: "telemetry_details_opened" });
        setDialog("details");
      }}>{t("Что отправляется")}</button>
      <div className="telemetry-consent__choices">
        <button className="btn btn--ghost" type="button" disabled={busy} onClick={() => { clearError(); void save(false); }}>{t("Не отправлять")}</button>
        <button className="btn btn--primary" type="button" disabled={busy} onClick={() => void save(true)}>{t("Включить")}</button>
      </div>
    </div>
    <button className="btn btn--ghost btn--icon window-banner__close" type="button" disabled={busy} aria-label={t("Закрыть подсказку")} onClick={() => {
      trackUiEvent({ type: "telemetry_notice_dismissed" });
      onDismiss();
    }}><Icon name="x" size={14}/></button>
    {dialog === "details" && <TelemetryExplanation busy={busy} failure={failure} confirmLabel={t("Включить")}
      onEnable={() => void save(true).then((saved) => { if (saved) setDialog(null); })}
      onClose={() => { setDialog(null); clearError(); }}/>}
  </Card>;
}
