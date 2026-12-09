import { useEffect, useState } from "react";
import { api } from "../api";
import type { ExperimentDto } from "../bindings";
import { errorText } from "../format";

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
        notify("Settings kept", "good");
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
        <strong>Trying new settings{experiment.profile ? ` (${experiment.profile})` : ""}.</strong> They roll back
        automatically unless you keep them; the thermal watchdog is armed.
      </span>
      <button className="primary" disabled={busy} onClick={() => act(true)}>
        Keep
      </button>
      <button disabled={busy} onClick={() => act(false)}>
        Revert now
      </button>
    </div>
  );
}
