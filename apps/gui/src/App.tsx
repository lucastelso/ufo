import { useCallback, useEffect, useRef, useState } from "react";
import { api, events, inTauri } from "./api";
import type { CapabilitiesDto, DaemonStatus, LimitsDto, SampleDto, StateDto } from "./bindings";
import { errorText, loadFanScales, reasonLabel, watts } from "./format";
import { type Key, type Language, type LanguageChoice, resolve, setLanguage, storeChoice, storedChoice, t } from "./i18n";
import { chooseTheme, storedTheme, type ThemeChoice, useTheme } from "./theme";
import logo from "../src-tauri/icons/128x128.png";
import { Dashboard } from "./components/Dashboard";
import { Diagnostics } from "./components/Diagnostics";
import { Events } from "./components/Events";
import { ExperimentBanner } from "./components/ExperimentBanner";
import { Help } from "./components/Help";
import { Profiles } from "./components/Profiles";
import { TrayChoice } from "./components/TrayChoice";

type Page = "dashboard" | "profiles" | "events" | "diagnostics";
type Tone = "good" | "warning" | "critical";

interface Toast {
  id: number;
  message: string;
  tone?: Tone;
}

const PAGES: Record<Page, Key> = {
  dashboard: "page.dashboard",
  profiles: "page.profiles",
  events: "page.events",
  diagnostics: "page.diagnostics",
};

let nextToast = 0;

function pageFromHash(): Page {
  const hash = window.location.hash.slice(1);
  return hash in PAGES ? (hash as Page) : "dashboard";
}

export function App({ systemLanguage }: { systemLanguage: Language }) {
  const [languageChoice, setLanguageChoice] = useState<LanguageChoice>(storedChoice);
  const language = resolve(languageChoice, systemLanguage);
  setLanguage(language);
  const chooseLanguage = (choice: LanguageChoice) => {
    storeChoice(choice);
    setLanguageChoice(choice);
  };

  const [themeChoice, setThemeChoice] = useState<ThemeChoice>(storedTheme);
  // Resolved with "auto", this is what the system asks for.
  const theme = useTheme();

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
  const [remember, setRemember] = useState<boolean | null>(null);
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
    api.getRememberMode().then(setRemember).catch(() => setRemember(null));
    // Percentages of fan boost are of each fan's own scale.
    void loadFanScales();
  }, []);

  useEffect(() => {
    api.daemonStatus().then(setStatus).catch(() => undefined);
    const stops = [
      events.daemon(setStatus),
      events.state(setState),
      events.sample(setLatest),
      events.experimentEnded((e) => {
        // A replaced experiment was superseded by newer settings on purpose.
        if (e.outcome === "rolled_back" && e.reason !== "replaced") {
          notify(t("toast.rolled_back", { reason: reasonLabel(e.reason) }), "warning");
        }
        refresh();
      }),
      events.watchdog((w) =>
        notify(
          w.temp_mc < 0
            ? t("toast.watchdog_sensor", { sensor: w.sensor.toUpperCase() })
            : t("toast.watchdog", { sensor: w.sensor.toUpperCase(), temp: (w.temp_mc / 1000).toFixed(0), seconds: w.sustained_s }),
          "critical",
        ),
      ),
      events.override((o) =>
        notify(t("toast.override", { knob: o.knob, agent: o.agent, observed: o.observed, expected: o.expected }), "warning"),
      ),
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

  const chooseRemember = async (value: boolean) => {
    try {
      await api.setRememberMode(value);
      setRemember(value);
      notify(t(value ? "remember.on" : "remember.off"), "good");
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
            {t(PAGES[key])}
          </button>
        ))}
        <span className="spacer" />
        <label className="preference">
          {t("theme.label")}
          <select
            value={themeChoice}
            onChange={(e) => {
              const next = e.target.value as ThemeChoice;
              chooseTheme(next);
              setThemeChoice(next);
            }}
          >
            <option value="auto">{themeChoice === "auto" ? t("theme.auto", { theme: t(`theme.${theme}`) }) : t("theme.system")}</option>
            <option value="light">{t("theme.light")}</option>
            <option value="dark">{t("theme.dark")}</option>
          </select>
        </label>
        <label className="preference">
          {t("language.label")}
          <select value={languageChoice} onChange={(e) => chooseLanguage(e.target.value as LanguageChoice)}>
            <option value="auto">{t("language.auto", { language: t(`language.${systemLanguage}`) })}</option>
            <option value="en">{t("language.en")}</option>
            <option value="pt-BR">{t("language.pt-BR")}</option>
          </select>
        </label>
        <TrayChoice language={language} />
        <span className="pill">
          <i className="dot" style={{ background: mode === "control" ? "var(--good)" : mode === "observe-only" ? "var(--warning)" : "var(--critical)" }} />
          {mode === "control" ? t("mode.control") : mode === "observe-only" ? t("mode.observe") : t("mode.unavailable")}
        </span>
      </nav>
      <main>
        {!inTauri && (
          <div className="banner info">
            <span className="grow">{t("demo.banner")}</span>
          </div>
        )}
        <header className="topbar">
          <h1>{t(PAGES[page])}</h1>
          {state && (
            <>
              <span className="pill">
                {t("top.profile")} <strong>{state.thermal_profile ?? "—"}</strong>
                <Help topic="help.platform_profile" />
              </span>
              <span className="pill">
                <strong>
                  {state.power_source === "ac" ? t("top.ac") : state.power_source === "battery" ? t("top.battery") : t("top.power_unknown")}
                </strong>
              </span>
              {state.cpu_effective && (
                <span className="pill">
                  {t("top.cpu_limits")} <strong>{watts(state.cpu_effective.pl1_w)}</strong> / <strong>{watts(state.cpu_effective.pl2_w)}</strong>
                </span>
              )}
              <button className={gmode ? "primary" : ""} disabled={mode !== "control"} onClick={toggleGmode}>
                {gmode ? t("gmode.on") : t("gmode.off")}
              </button>
            </>
          )}
        </header>
        {state?.experiment && <ExperimentBanner experiment={state.experiment} notify={notify} />}
        {state?.observe_only && page !== "diagnostics" && (
          <div className="banner warning">
            <span className="grow">
              {t("observe.banner", { reasons: state.observe_only_reasons.join("; ") })} <Help topic="help.observe" />
            </span>
            <button onClick={() => setPage("diagnostics")}>{t("action.details")}</button>
          </div>
        )}
        {page === "dashboard" && (
          <Dashboard
            state={state}
            latest={latest}
            capabilities={capabilities}
            limits={limits}
            remember={remember}
            onRemember={chooseRemember}
            notify={notify}
            onDiagnostics={() => setPage("diagnostics")}
          />
        )}
        {page === "profiles" && (
          <Profiles
            state={state}
            capabilities={capabilities}
            limits={limits}
            remember={remember}
            onRemember={chooseRemember}
            notify={notify}
          />
        )}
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
