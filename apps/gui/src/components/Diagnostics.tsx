import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, inTauri } from "../api";
import type { AgentDto, DaemonStatus, StateDto, SystemInfo } from "../bindings";
import { errorText } from "../format";
import { has, t } from "../i18n";
import { Help } from "./Help";

interface Props {
  status: DaemonStatus;
  state: StateDto | null;
  notify: (message: string, tone?: "good" | "warning" | "critical") => void;
}

export function Diagnostics({ status, state, notify }: Props) {
  const [system, setSystem] = useState<SystemInfo | null>(null);
  const [installing, setInstalling] = useState(false);

  useEffect(() => {
    api.systemInfo().then(setSystem).catch((e) => notify(errorText(e), "critical"));
  }, [notify]);

  const format = system?.package_format;
  const install = async () => {
    if (!inTauri) return;
    const path = await open({
      title: t("diag.choose"),
      multiple: false,
      directory: false,
      filters: [{ name: "ufo package", extensions: format ? [format] : ["rpm", "deb"] }],
    });
    if (typeof path !== "string") return;
    setInstalling(true);
    try {
      await api.installDaemonPackage(path);
      notify(t("diag.installed"), "good");
    } catch (e) {
      notify(errorText(e), "critical");
    } finally {
      setInstalling(false);
    }
  };

  const stateLabel = (agent: AgentDto) =>
    !agent.installed
      ? t("diag.state.missing")
      : agent.active_state === "active"
        ? t("diag.state.active")
        : agent.active_state === "inactive"
          ? t("diag.state.inactive")
          : agent.active_state;
  const agentText = (unit: string, part: "role" | "effect") => {
    const key = `agent.${unit}.${part}`;
    return has(key) ? t(key) : "";
  };

  return (
    <div className="stack">
      <section className="card">
        <h2>{t("diag.daemon")}</h2>
        {status.available ? (
          <p>
            {state?.observe_only ? t("diag.running_observe", { bus: status.bus }) : t("diag.running", { bus: status.bus })}
          </p>
        ) : (
          <p>{t("diag.unreachable", { bus: status.bus, error: status.error ? `: ${status.error}` : "." })}</p>
        )}
        {state?.observe_only && (
          <ul className="checks">
            {state.observe_only_reasons.map((reason) => (
              <li key={reason}>⚠ {reason}</li>
            ))}
          </ul>
        )}
        {!status.available && (
          <div className="banner info" style={{ marginTop: 12 }}>
            <span className="grow">
              {t("diag.needs_daemon")} {system?.appimage ? t("diag.appimage") : t("diag.install_package")}
              <br />
              <code>{format === "deb" ? "sudo apt install ./ufo_*.deb" : "sudo dnf install ./ufo-*.rpm"}</code>
            </span>
            {system?.appimage && (
              <button className="primary" disabled={installing} onClick={install}>
                {installing ? t("diag.installing") : t("diag.install")}
              </button>
            )}
          </div>
        )}
      </section>
      {state && state.agents.length > 0 && (
        <section className="card">
          <h2>
            {t("diag.services")}
            <Help topic="help.services" />
          </h2>
          <p className="subtitle">{t("diag.services.subtitle")}</p>
          <table>
            <thead>
              <tr>
                <th>{t("diag.service")}</th>
                <th>{t("diag.state")}</th>
                <th>{t("diag.role")}</th>
                <th>{t("diag.affects")}</th>
              </tr>
            </thead>
            <tbody>
              {state.agents.map((agent) => (
                <tr key={agent.unit} className={agent.installed ? "" : "muted"}>
                  <td>
                    <code>{agent.unit}</code>
                  </td>
                  <td>
                    <span className={`badge ${agent.installed && agent.active_state === "active" ? "on" : ""}`}>{stateLabel(agent)}</span>
                  </td>
                  <td>{agentText(agent.unit, "role")}</td>
                  <td>
                    {agent.blocks_control && agent.active_state === "active" ? (
                      <strong className="warn">{t("diag.blocks")}</strong>
                    ) : (
                      agentText(agent.unit, "effect")
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
      )}
      <section className="card">
        <h2>{t("diag.system")}</h2>
        <table>
          <tbody>
            <tr>
              <td>{t("diag.distribution")}</td>
              <td>{system?.distribution ?? "…"}</td>
            </tr>
            <tr>
              <td>{t("diag.format")}</td>
              <td>{format ?? t("diag.unknown")}</td>
            </tr>
            <tr>
              <td>{t("diag.appimage_row")}</td>
              <td>{system?.appimage ? t("diag.yes") : t("diag.no")}</td>
            </tr>
            <tr>
              <td>{t("diag.webkit")}</td>
              <td>{system?.webkit_workaround ? t("diag.webkit.on") : t("diag.off")}</td>
            </tr>
          </tbody>
        </table>
        <p className="muted">
          {t("diag.more")} <code>ufoctl doctor</code>
        </p>
      </section>
    </div>
  );
}
