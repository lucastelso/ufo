import { useEffect, useState } from "react";
import { api } from "../api";
import { type Language, t } from "../i18n";
import { Switch } from "./controls";

const STORAGE = "ufo.tray";

/** Whether closing the window leaves ufo in the tray. Also hands the tray its texts. */
export function TrayChoice({ language }: { language: Language }) {
  const [keep, setKeep] = useState(() => localStorage.getItem(STORAGE) !== "off");
  const [available, setAvailable] = useState(true);

  useEffect(() => {
    const labels = {
      tooltip: t("tray.tooltip"),
      open: t("tray.open"),
      quit: t("tray.quit"),
      manual: t("live.state.manual"),
      hint: t("tray.hint"),
      failed: t("tray.failed"),
      watchdog: t("toast.watchdog"),
      watchdog_sensor: t("toast.watchdog_sensor"),
    };
    api.configureTray(labels, keep).then(setAvailable).catch(() => setAvailable(false));
  }, [keep, language]);

  const choose = (value: boolean) => {
    if (value) localStorage.removeItem(STORAGE);
    else localStorage.setItem(STORAGE, "off");
    setKeep(value);
  };

  return (
    <div className="preference">
      <Switch label={t("tray.keep")} help="help.tray" checked={keep && available} disabled={!available} onChange={choose} />
      {!available && <span>{t("tray.unavailable")}</span>}
    </div>
  );
}
