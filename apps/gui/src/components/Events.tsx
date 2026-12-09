import { useEffect, useState } from "react";
import { api } from "../api";
import type { EventDto } from "../bindings";
import { clock, errorText } from "../format";
import { has, t } from "../i18n";

function label(kind: string): string {
  const key = `event.${kind}`;
  return has(key) ? t(key) : kind;
}

export function Events({ onError }: { onError: (message: string) => void }) {
  const [rows, setRows] = useState<EventDto[]>([]);

  useEffect(() => {
    const load = () => {
      if (document.hidden) return;
      api
        .events(Date.now() - 7 * 86_400_000, 500)
        .then((events) => setRows(events.reverse()))
        .catch((e) => onError(errorText(e)));
    };
    load();
    const timer = setInterval(load, 10_000);
    return () => clearInterval(timer);
  }, [onError]);

  return (
    <section className="card">
      <h2>{t("events.title")}</h2>
      <p className="subtitle">{t("events.subtitle")}</p>
      {rows.length === 0 ? (
        <p className="muted">{t("events.empty")}</p>
      ) : (
        <table>
          <thead>
            <tr>
              <th>{t("events.time")}</th>
              <th>{t("events.event")}</th>
              <th>{t("events.details")}</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((event, i) => (
              <tr key={`${event.ts_ms}-${i}`}>
                <td className="num">{clock(event.ts_ms, true)}</td>
                <td>
                  {event.kind === "watchdog_tripped" ? "⚠ " : ""}
                  {label(event.kind)}
                </td>
                <td className="muted">{event.detail}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
