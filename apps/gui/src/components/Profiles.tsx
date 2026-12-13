import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import type { CapabilitiesDto, LimitsDto, ProfileDto, ProfileSpecDto, StateDto } from "../bindings";
import { describeSpec, errorText, statusLabel } from "../format";
import { t } from "../i18n";
import { GKey } from "./GKey";
import { Help } from "./Help";
import { type Remember, RememberMode } from "./RememberMode";
import { SettingsForm } from "./SettingsForm";

interface Props extends Remember {
  state: StateDto | null;
  capabilities: CapabilitiesDto | null;
  limits: LimitsDto | null;
  notify: (message: string, tone?: "good" | "warning" | "critical") => void;
}

export function Profiles({ state, capabilities, limits, remember, onRemember, notify }: Props) {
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
  const own = profiles.filter((p) => !p.builtin);

  return (
    <div className="stack">
      <section className="card">
        <h2>{t("profiles.title")}</h2>
        <p className="subtitle">{t("profiles.subtitle")}</p>
        <p className="flow">
          {t(remember ? "profiles.flow.remember" : "profiles.flow", { seconds: timeout })} <Help topic="help.status" />
        </p>
        <RememberMode remember={remember} onRemember={onRemember} disabled={busy || state?.observe_only} />
        <GKey notify={notify} />
        <table>
          <thead>
            <tr>
              <th>{t("profiles.name")}</th>
              <th>
                {t("profiles.status")}
                <Help topic="help.boot" />
              </th>
              <th>{t("profiles.settings")}</th>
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
                    {p.name === active && (
                      <span className="badge" style={{ marginLeft: 8 }}>
                        {t("profiles.active")}
                      </span>
                    )}
                  </td>
                  <td>
                    <span className="badge">{p.builtin ? t("profiles.firmware") : statusLabel(p.status)}</span>
                  </td>
                  <td className="muted">{describeSpec(p.spec)}</td>
                  <td>
                    <div className="actions">
                      {usable && (
                        <button
                          disabled={blocked}
                          onClick={() => run(() => api.applyProfile(p.name), t("profiles.applied", { name: p.name }))}
                        >
                          {t("profiles.apply")}
                        </button>
                      )}
                      {!p.builtin && (
                        <button disabled={blocked} onClick={() => run(() => api.tryProfile(p.name, timeout))}>
                          {t("profiles.try", { seconds: timeout })}
                        </button>
                      )}
                      {!p.builtin && p.status !== "draft" && !remember && (
                        <button
                          disabled={busy}
                          onClick={() =>
                            run(
                              () => api.setBootValidated(p.name, p.status !== "boot_validated"),
                              p.status === "boot_validated"
                                ? t("profiles.boot.disabled", { name: p.name })
                                : t("profiles.boot.enabled", { name: p.name }),
                            )
                          }
                        >
                          {p.status === "boot_validated" ? t("profiles.boot.off") : t("profiles.boot.on")}
                        </button>
                      )}
                      {!p.builtin && (
                        <button
                          className="danger"
                          disabled={busy}
                          onClick={() => run(() => api.deleteProfile(p.name), t("profiles.deleted", { name: p.name }))}
                        >
                          {t("profiles.delete")}
                        </button>
                      )}
                    </div>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
        {profiles.length > 0 && own.length === 0 && <p className="muted">{t("profiles.empty")}</p>}
        <div className="row" style={{ marginTop: 12 }}>
          <button disabled={busy} onClick={() => run(() => api.restoreDefaults(), t("profiles.restored"))}>
            {t("profiles.restore")}
          </button>
        </div>
      </section>
      {capabilities && limits && (
        <SettingsForm
          capabilities={capabilities}
          limits={limits}
          busy={blocked}
          onTry={(spec: ProfileSpecDto, timeoutS: number) => run(() => api.startExperiment(spec, timeoutS))}
          onSave={(name: string, spec: ProfileSpecDto) => run(() => api.saveProfile(name, spec), t("form.saved", { name }))}
        />
      )}
    </div>
  );
}
