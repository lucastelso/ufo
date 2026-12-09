import { useEffect, useState } from "react";
import { api } from "../api";
import type { EventDto } from "../bindings";
import { clock, errorText } from "../format";

const LABELS: Record<string, string> = {
  daemon_started: "Daemon started",
  profile_applied: "Profile applied",
  thermal_profile_changed: "Platform profile changed",
  power_source_changed: "Power source changed",
  experiment_started: "Experiment started",
  experiment_ended: "Experiment ended",
  watchdog_tripped: "Thermal watchdog tripped",
  external_override: "Changed by another agent",
  contended: "Contended",
  boot_restore: "Boot restore",
};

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
      <h2>Events</h2>
      <p className="subtitle">Last 7 days, newest first.</p>
      {rows.length === 0 ? (
        <p className="muted">No events yet.</p>
      ) : (
        <table>
          <thead>
            <tr>
              <th>Time</th>
              <th>Event</th>
              <th>Details</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((event, i) => (
              <tr key={`${event.ts_ms}-${i}`}>
                <td className="num">{clock(event.ts_ms, true)}</td>
                <td>
                  {event.kind === "watchdog_tripped" ? "⚠ " : ""}
                  {LABELS[event.kind] ?? event.kind}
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
