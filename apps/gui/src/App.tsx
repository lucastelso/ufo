import { useCallback, useEffect, useRef, useState } from "react";
import { api, events, inTauri } from "./api";
import type { CapabilitiesDto, DaemonStatus, LimitsDto, SampleDto, StateDto } from "./bindings";
import { errorText, watts } from "./format";
import logo from "../src-tauri/icons/128x128.png";
import { Dashboard } from "./components/Dashboard";
import { Diagnostics } from "./components/Diagnostics";
import { Events } from "./components/Events";
import { ExperimentBanner } from "./components/ExperimentBanner";
import { Profiles } from "./components/Profiles";

type Page = "dashboard" | "profiles" | "events" | "diagnostics";
type Tone = "good" | "warning" | "critical";

interface Toast {
  id: number;
  message: string;
  tone?: Tone;
}

const PAGES: Record<Page, string> = {
  dashboard: "Dashboard",
  profiles: "Profiles",
  events: "Events",
  diagnostics: "Diagnostics",
};

let nextToast = 0;

function pageFromHash(): Page {
  const hash = window.location.hash.slice(1);
  return hash in PAGES ? (hash as Page) : "dashboard";
}

export function App() {
  const [page, setPageState] = useState<Page>(pageFromHash);
  const setPage = useCallback((next: Page) => {
    window.history.replaceState(null, "", `#${next}`);
    setPageState(next);
  }, []);
  const sentToDiagnostics = useRef(false);
  const [status, setStatus] = useState<DaemonStatus>({ available: false, bus: "system", error: "connecting" });
  const [state, setState] = useState<StateDto | null>(null);
  const [capabilities, setCapabilities] = useState<CapabilitiesDto | null>(null);
  const [limits, setLimits] = useState<LimitsDto | null>(null);
  const [latest, setLatest] = useState<SampleDto | null>(null);
  const [toasts, setToasts] = useState<Toast[]>([]);

  const notify = useCallback((message: string, tone?: Tone) => {
    const id = nextToast++;
    setToasts((all) => [...all.slice(-3), { id, message, tone }]);
    setTimeout(() => setToasts((all) => all.filter((t) => t.id !== id)), tone === "critical" ? 9000 : 5000);
  }, []);
  const onError = useCallback((message: string) => notify(message, "critical"), [notify]);

  const refresh = useCallback(() => {
    api.getState().then(setState).catch(() => setState(null));
    api
      .recent(5)
      .then((samples) => setLatest((current) => current ?? samples.at(-1) ?? null))
      .catch(() => undefined);
    api.getCapabilities().then(setCapabilities).catch(() => undefined);
    api.getLimits().then(setLimits).catch(() => undefined);
  }, []);

  useEffect(() => {
    api.daemonStatus().then(setStatus).catch(() => undefined);
    const stops = [
      events.daemon(setStatus),
      events.state(setState),
      events.sample(setLatest),
      events.experimentEnded((e) => {
        if (e.outcome === "rolled_back") notify(`Settings rolled back (${e.reason.replace("_", " ")})`, "warning");
        refresh();
      }),
      events.watchdog((w) =>
        notify(
          w.temp_mc < 0
            ? `Thermal watchdog: the ${w.sensor.toUpperCase()} sensor stopped reporting; back to firmware settings`
            : `Thermal watchdog: ${w.sensor.toUpperCase()} at ${(w.temp_mc / 1000).toFixed(0)} °C for ${w.sustained_s} s; back to firmware settings`,
          "critical",
        ),
      ),
      events.override((o) => notify(`${o.knob} was changed by ${o.agent} (${o.observed}); ufod is restoring ${o.expected}`, "warning")),
    ];
    return () => stops.forEach((stop) => stop());
  }, [notify, refresh]);

  // Without a daemon only Diagnostics is useful; go back once it appears.
  useEffect(() => {
    if (status.available) {
      refresh();
      if (sentToDiagnostics.current) {
        sentToDiagnostics.current = false;
        setPage("dashboard");
      }
    } else if (status.error !== "connecting") {
      sentToDiagnostics.current = true;
      setPage("diagnostics");
    }
  }, [status.available, status.error, refresh, setPage]);

  const toggleGmode = async () => {
    try {
      await api.toggleGmode();
      refresh();
    } catch (e) {
      notify(errorText(e), "critical");
    }
  };

  const gmode = state?.thermal_profile === "performance";
  const mode = !status.available ? "unavailable" : state?.observe_only ? "observe-only" : "control";

  return (
    <div className="app">
      <nav className="nav">
        <div className="brand">
          <img src={logo} alt="" />
          ufo
        </div>
        {(Object.keys(PAGES) as Page[]).map((key) => (
          <button key={key} className={page === key ? "active" : ""} onClick={() => setPage(key)}>
            {PAGES[key]}
          </button>
        ))}
        <span className="spacer" />
        <span className="pill">
          <i className="dot" style={{ background: mode === "control" ? "var(--good)" : mode === "observe-only" ? "var(--warning)" : "var(--critical)" }} />
          {mode === "control" ? "Control allowed" : mode === "observe-only" ? "Observe-only" : "Daemon unavailable"}
        </span>
      </nav>
      <main>
        {!inTauri && (
          <div className="banner info">
            <span className="grow">
              <strong>Demo data.</strong> This page is running outside the ufo application, so it shows synthetic
              readings and is not connected to ufod.
            </span>
          </div>
        )}
        <header className="topbar">
          <h1>{PAGES[page]}</h1>
          {state && (
            <>
              <span className="pill">
                profile <strong>{state.thermal_profile ?? "unknown"}</strong>
              </span>
              <span className="pill">
                <strong>{state.power_source === "ac" ? "AC" : state.power_source === "battery" ? "Battery" : "Power unknown"}</strong>
              </span>
              {state.cpu_effective && (
                <span className="pill">
                  CPU <strong>{watts(state.cpu_effective.pl1_w)}</strong> / <strong>{watts(state.cpu_effective.pl2_w)}</strong>
                </span>
              )}
              <button className={gmode ? "primary" : ""} disabled={mode !== "control"} onClick={toggleGmode}>
                G-Mode {gmode ? "on" : "off"}
              </button>
            </>
          )}
        </header>
        {state?.experiment && <ExperimentBanner experiment={state.experiment} notify={notify} />}
        {state?.observe_only && page !== "diagnostics" && (
          <div className="banner warning">
            <span className="grow">
              ufod is observe-only: {state.observe_only_reasons.join("; ")}.
            </span>
            <button onClick={() => setPage("diagnostics")}>Details</button>
          </div>
        )}
        {page === "dashboard" && <Dashboard state={state} latest={latest} capabilities={capabilities} onError={onError} />}
        {page === "profiles" && <Profiles state={state} capabilities={capabilities} limits={limits} notify={notify} />}
        {page === "events" && <Events onError={onError} />}
        {page === "diagnostics" && <Diagnostics status={status} state={state} notify={notify} />}
      </main>
      <div className="toasts" aria-live="polite">
        {toasts.map((toast) => (
          <div key={toast.id} className={`toast ${toast.tone ?? ""}`}>
            {toast.message}
          </div>
        ))}
      </div>
    </div>
  );
}
