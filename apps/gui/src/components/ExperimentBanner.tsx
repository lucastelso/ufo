import { useEffect, useState } from "react";
import { api } from "../api";
import type { ExperimentDto } from "../bindings";
import { errorText } from "../format";
import { t } from "../i18n";
import { Help } from "./Help";

interface Props {
  experiment: ExperimentDto;
  notify: (message: string, tone?: "good" | "warning" | "critical") => void;
}

export function ExperimentBanner({ experiment, notify }: Props) {
  const [now, setNow] = useState(Date.now());
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 250);
    return () => clearInterval(timer);
  }, []);

  const left = Math.max(0, Math.ceil((experiment.deadline_ms - now) / 1000));
  const act = async (keep: boolean) => {
    setBusy(true);
    try {
      if (keep) {
        await api.confirmExperiment(experiment.id);
        notify(t("experiment.kept"), "good");
      } else {
        await api.revertExperiment(experiment.id);
      }
    } catch (e) {
      notify(errorText(e), "critical");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="banner warning" role="alert">
      <span className="countdown">{left} s</span>
      <span className="grow">
        <strong>{t("experiment.title", { profile: experiment.profile ? ` (${experiment.profile})` : "" })}</strong>{" "}
        {t("experiment.body")} <Help topic="help.experiment" />
      </span>
      <button className="primary" disabled={busy} onClick={() => act(true)}>
        {t("experiment.keep")}
      </button>
      <button disabled={busy} onClick={() => act(false)}>
        {t("experiment.revert")}
      </button>
    </div>
  );
}
