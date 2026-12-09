import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import type { CapabilitiesDto, LimitsDto, ProfileDto, ProfileSpecDto, StateDto } from "../bindings";
import { describeSpec, errorText, statusLabel } from "../format";
import { SettingsForm } from "./SettingsForm";

interface Props {
  state: StateDto | null;
  capabilities: CapabilitiesDto | null;
  limits: LimitsDto | null;
  notify: (message: string, tone?: "good" | "warning" | "critical") => void;
}

export function Profiles({ state, capabilities, limits, notify }: Props) {
  const [profiles, setProfiles] = useState<ProfileDto[]>([]);
  const [busy, setBusy] = useState(false);

  const reload = useCallback(() => {
    api.listProfiles().then(setProfiles).catch((e) => notify(errorText(e), "critical"));
  }, [notify]);

  useEffect(reload, [reload]);

  const run = async (action: () => Promise<unknown>, done?: string) => {
    setBusy(true);
    try {
      await action();
      if (done) notify(done, "good");
    } catch (e) {
      notify(errorText(e), "critical");
    } finally {
      setBusy(false);
      reload();
    }
  };

  const timeout = limits?.experiment_default_timeout_s ?? 30;
  const active = state?.active_profile?.name;
  const blocked = Boolean(state?.experiment) || busy;

  return (
    <div className="stack">
      <section className="card">
        <h2>Profiles</h2>
        <p className="subtitle">
          Firmware profiles apply directly. Your own profiles must survive a try before they can be applied, and only
          the ones you mark are restored at boot.
        </p>
        <table>
          <thead>
            <tr>
              <th>Name</th>
              <th>Status</th>
              <th>Settings</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {profiles.map((p) => {
              const usable = p.builtin || p.status !== "draft";
              return (
                <tr key={p.name}>
                  <td>
                    <strong>{p.name}</strong>
                    {p.name === active && <span className="badge" style={{ marginLeft: 8 }}>● active</span>}
                  </td>
                  <td>
                    <span className="badge">{p.builtin ? "Firmware" : (statusLabel[p.status] ?? p.status)}</span>
                  </td>
                  <td className="muted">{describeSpec(p.spec)}</td>
                  <td>
                    <div className="actions">
                      {usable && (
                        <button disabled={blocked} onClick={() => run(() => api.applyProfile(p.name), `${p.name} applied`)}>
                          Apply
                        </button>
                      )}
                      {!p.builtin && (
                        <button disabled={blocked} onClick={() => run(() => api.tryProfile(p.name, timeout))}>
                          Try
                        </button>
                      )}
                      {!p.builtin && p.status !== "draft" && (
                        <button
                          disabled={busy}
                          onClick={() =>
                            run(
                              () => api.setBootValidated(p.name, p.status !== "boot_validated"),
                              p.status === "boot_validated" ? `${p.name} will not be restored at boot` : `${p.name} will be restored at boot`,
                            )
                          }
                        >
                          {p.status === "boot_validated" ? "Don't restore at boot" : "Restore at boot"}
                        </button>
                      )}
                      {!p.builtin && (
                        <button className="danger" disabled={busy} onClick={() => run(() => api.deleteProfile(p.name), `${p.name} deleted`)}>
                          Delete
                        </button>
                      )}
                    </div>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
        <div className="row" style={{ marginTop: 12 }}>
          <button disabled={busy} onClick={() => run(() => api.restoreDefaults(), "Firmware values restored")}>
            Restore firmware values
          </button>
        </div>
      </section>
      {capabilities && limits && (
        <SettingsForm
          capabilities={capabilities}
          limits={limits}
          busy={blocked}
          onTry={(spec: ProfileSpecDto, timeoutS: number) => run(() => api.startExperiment(spec, timeoutS))}
          onSave={(name: string, spec: ProfileSpecDto) =>
            run(() => api.saveProfile(name, spec), `${name} saved as a draft; try it to confirm it`)
          }
        />
      )}
    </div>
  );
}
