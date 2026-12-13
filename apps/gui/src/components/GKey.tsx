import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import type { GKeyDto } from "../bindings";
import { errorText } from "../format";
import { t } from "../i18n";
import { Switch } from "./controls";

/** Whether the G key of the keyboard toggles G-Mode. Absent without the key or with an old daemon. */
export function GKey({ notify }: { notify: (message: string, tone?: "good" | "critical") => void }) {
  const [key, setKey] = useState<GKeyDto | null>(null);
  const load = useCallback(() => {
    api.getGKey().then(setKey).catch(() => setKey(null));
  }, []);
  useEffect(load, [load]);
  if (!key?.available) return null;

  const choose = async (value: boolean) => {
    try {
      await api.setGKey(value);
      notify(t(value ? "gkey.on" : "gkey.off"), "good");
    } catch (e) {
      notify(errorText(e), "critical");
    }
    load();
  };
  return (
    <>
      <Switch label={t("gkey.label")} help="help.gkey" checked={key.enabled} onChange={choose} />
      {key.enabled && key.problem && <p className="subtitle">{t("gkey.problem", { problem: key.problem })}</p>}
    </>
  );
}
