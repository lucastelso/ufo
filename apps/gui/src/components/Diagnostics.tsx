import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, inTauri } from "../api";
import type { DaemonStatus, StateDto, SystemInfo } from "../bindings";
import { errorText } from "../format";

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
      title: "Choose the ufo package",
      multiple: false,
      directory: false,
      filters: [{ name: "ufo package", extensions: format ? [format] : ["rpm", "deb"] }],
    });
    if (typeof path !== "string") return;
    setInstalling(true);
    try {
      await api.installDaemonPackage(path);
      notify("ufo installed; the daemon is starting", "good");
    } catch (e) {
      notify(errorText(e), "critical");
    } finally {
      setInstalling(false);
    }
  };

  return (
    <div className="stack">
      <section className="card">
        <h2>Daemon</h2>
        {status.available ? (
          <p>
            ufod is running on the {status.bus} bus
            {state?.observe_only ? ", but it is observe-only:" : " and may control the hardware."}
          </p>
        ) : (
          <p>
            ufod is not reachable on the {status.bus} bus{status.error ? `: ${status.error}` : "."}
          </p>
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
              The interface needs the ufo daemon, which runs as a system service.{" "}
              {system?.appimage
                ? "The AppImage cannot install services by itself: download the ufo package for your distribution, then install it here (your password is asked) or from a terminal."
                : "Install the ufo package for your distribution, then start the service."}
              <br />
              <code>{format === "deb" ? "sudo apt install ./ufo_*.deb" : "sudo dnf install ./ufo-*.rpm"}</code>
            </span>
            {system?.appimage && (
              <button className="primary" disabled={installing} onClick={install}>
                {installing ? "Installing…" : "Install package…"}
              </button>
            )}
          </div>
        )}
      </section>
      {state && state.agents.length > 0 && (
        <section className="card">
          <h2>Services that touch the same hardware</h2>
          <table>
            <tbody>
              {state.agents.map((agent) => (
                <tr key={agent.unit} className={agent.installed ? "" : "muted"}>
                  <td>{agent.unit}</td>
                  <td>{agent.installed ? agent.active_state : "not installed"}</td>
                  <td className="muted">{agent.blocks_control && agent.active_state === "active" ? "⚠ blocks ufod control" : ""}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
      )}
      <section className="card">
        <h2>System</h2>
        <table>
          <tbody>
            <tr>
              <td>Distribution</td>
              <td>{system?.distribution ?? "…"}</td>
            </tr>
            <tr>
              <td>Package format</td>
              <td>{format ?? "unknown"}</td>
            </tr>
            <tr>
              <td>Running from an AppImage</td>
              <td>{system?.appimage ? "yes" : "no"}</td>
            </tr>
            <tr>
              <td>WebKit DMA-BUF workaround</td>
              <td>{system?.webkit_workaround ? "on (Wayland with NVIDIA)" : "off"}</td>
            </tr>
          </tbody>
        </table>
        <p className="muted">More checks: <code>ufoctl doctor</code></p>
      </section>
    </div>
  );
}
