import { useState } from "react";
import type { CapabilitiesDto, LimitsDto, ProfileSpecDto } from "../bindings";
import { boostRaw, describeSpec } from "../format";
import { t } from "../i18n";
import { Help } from "./Help";

interface Props {
  capabilities: CapabilitiesDto;
  limits: LimitsDto;
  busy: boolean;
  onTry: (spec: ProfileSpecDto, timeoutS: number) => void;
  onSave: (name: string, spec: ProfileSpecDto) => void;
}

const NAME = /^[a-z0-9][a-z0-9_-]{0,31}$/;

/** Builds a spec within the effective limits; ufod validates it again before applying. */
export function SettingsForm({ capabilities, limits, busy, onTry, onSave }: Props) {
  const pl1Range = limits.cpu_pl1;
  const [thermal, setThermal] = useState("");
  const [cpu, setCpu] = useState(false);
  const [pl1, setPl1] = useState(pl1Range ? Math.min(35, pl1Range.max_w) : 35);
  const [pl2, setPl2] = useState(limits.cpu_pl2_max_w ? Math.min(45, limits.cpu_pl2_max_w) : 45);
  const [turbo, setTurbo] = useState("");
  const [gpuPower, setGpuPower] = useState<number | null>(null);
  const [clocks, setClocks] = useState<{ min: number; max: number } | null>(null);
  /** Boost in percent per fan. */
  const [fans, setFans] = useState<Record<number, number>>({});
  const [timeout, setTimeout] = useState(limits.experiment_default_timeout_s);
  const [name, setName] = useState("");

  const fanControl = thermal === "custom" || !limits.fan_boost_requires_custom;
  const spec: ProfileSpecDto = {
    thermal_profile: thermal || null,
    turbo: turbo === "" ? null : turbo === "on",
    cpu_limits: cpu ? { pl1_w: pl1, pl2_w: pl2 } : null,
    gpu_power_limit_w: gpuPower,
    gpu_locked_clocks: clocks ? { min_mhz: clocks.min, max_mhz: clocks.max } : null,
    fan_boost: fanControl
      ? Object.entries(fans).map(([fan, pct]) => ({ fan: Number(fan), boost: boostRaw(pct, Number(fan)) }))
      : [],
  };
  const empty = describeSpec(spec) === t("spec.none");
  const pl2Max = limits.cpu_pl2_max_w ?? 0;

  return (
    <section className="card">
      <h2>{t("form.title")}</h2>
      <p className="subtitle">
        {t("form.subtitle")} <Help topic="help.experiment" />
      </p>
      <div className="form">
        <label htmlFor="thermal">
          {t("form.thermal")}
          <Help topic="help.platform_profile" />
        </label>
        <select id="thermal" value={thermal} onChange={(e) => setThermal(e.target.value)}>
          <option value="">{t("form.unchanged")}</option>
          {capabilities.thermal_profiles.map((p) => (
            <option key={p} value={p}>
              {p}
            </option>
          ))}
        </select>

        <label>
          <input type="checkbox" checked={cpu} disabled={!pl1Range} onChange={(e) => setCpu(e.target.checked)} /> {t("form.cpu")}
          <Help topic="help.pl1" />
        </label>
        <div className="row">
          {pl1Range ? (
            <>
              PL1
              <input type="number" disabled={!cpu} min={pl1Range.min_w} max={pl1Range.max_w} step={1} value={pl1} onChange={(e) => setPl1(Number(e.target.value))} />
              W PL2
              <input type="number" disabled={!cpu} min={pl1} max={pl2Max} step={1} value={pl2} onChange={(e) => setPl2(Number(e.target.value))} />
              W<span className="hint">{t("form.cpu.range", { min: pl1Range.min_w, max: pl1Range.max_w, pl2: pl2Max })}</span>
            </>
          ) : (
            <span className="hint">{limits.cpu_unavailable ?? t("form.not_available")}</span>
          )}
        </div>

        <label htmlFor="turbo">
          {t("form.turbo")}
          <Help topic="help.turbo" />
        </label>
        <select id="turbo" value={turbo} disabled={!capabilities.turbo} onChange={(e) => setTurbo(e.target.value)}>
          <option value="">{t("form.unchanged")}</option>
          <option value="on">{t("form.on")}</option>
          <option value="off">{t("form.off")}</option>
        </select>

        <label>
          <input
            type="checkbox"
            checked={gpuPower != null}
            disabled={!limits.gpu_power}
            onChange={(e) => setGpuPower(e.target.checked ? (limits.gpu_power?.min_w ?? 35) + 25 : null)}
          />{" "}
          {t("form.gpu_power")}
          <Help topic="help.gpu_power" />
        </label>
        <div className="row">
          {limits.gpu_power ? (
            <>
              <input type="number" disabled={gpuPower == null} min={limits.gpu_power.min_w} max={limits.gpu_power.max_w} value={gpuPower ?? ""} onChange={(e) => setGpuPower(Number(e.target.value))} />
              W<span className="hint">{t("form.gpu_power.range", { min: limits.gpu_power.min_w, max: limits.gpu_power.max_w })}</span>
            </>
          ) : (
            <span className="hint">{t("form.not_available")}</span>
          )}
        </div>

        <label>
          <input
            type="checkbox"
            checked={clocks != null}
            disabled={!capabilities.gpu?.supports_locked_clocks}
            onChange={(e) => setClocks(e.target.checked ? { min: 300, max: Math.max(limits.gpu_clock_floor_mhz, 1200) } : null)}
          />{" "}
          {t("form.gpu_clocks")}
          <Help topic="help.gpu_clock" />
        </label>
        <div className="row">
          {clocks ? (
            <>
              <input type="number" min={1} max={clocks.max} value={clocks.min} onChange={(e) => setClocks({ ...clocks, min: Number(e.target.value) })} />
              –
              <input type="number" min={limits.gpu_clock_floor_mhz} max={limits.gpu_clock_max_mhz ?? undefined} value={clocks.max} onChange={(e) => setClocks({ ...clocks, max: Number(e.target.value) })} />
              MHz<span className="hint">{t("form.gpu_clocks.range", { floor: limits.gpu_clock_floor_mhz })}</span>
            </>
          ) : (
            <span className="hint">{t("form.gpu_clocks.hint")}</span>
          )}
        </div>

        {capabilities.fans
          .filter((f) => f.boost_writable)
          .map((fan) => (
            <FanRow
              key={fan.id}
              label={t("form.fan", { fan: fan.label ?? `Fan ${fan.id}` })}
              enabled={fanControl}
              value={fans[fan.id]}
              onChange={(pct) => {
                const next = { ...fans };
                if (pct == null) delete next[fan.id];
                else next[fan.id] = pct;
                setFans(next);
              }}
            />
          ))}

        <label htmlFor="timeout">{t("form.timeout")}</label>
        <div className="row">
          <input id="timeout" type="number" min={1} max={limits.experiment_max_timeout_s} value={timeout} onChange={(e) => setTimeout(Number(e.target.value))} />
          {t("form.timeout.unit")}
        </div>
      </div>
      <p className="muted">{describeSpec(spec)}</p>
      <div className="row" style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
        <button className="primary" disabled={busy || empty} onClick={() => onTry(spec, timeout)}>
          {t("form.try", { seconds: timeout })}
        </button>
        <input aria-label={t("live.save.placeholder")} placeholder={t("live.save.placeholder")} value={name} onChange={(e) => setName(e.target.value.toLowerCase())} />
        <button disabled={busy || empty || !NAME.test(name)} onClick={() => onSave(name, spec)}>
          {t("form.save")}
        </button>
      </div>
    </section>
  );
}

function FanRow(props: { label: string; enabled: boolean; value: number | undefined; onChange: (pct: number | null) => void }) {
  return (
    <>
      <label>
        <input type="checkbox" disabled={!props.enabled} checked={props.value != null} onChange={(e) => props.onChange(e.target.checked ? 50 : null)} />{" "}
        {props.label}
        <Help topic="help.fan_boost" />
      </label>
      <div className="row">
        <input
          type="range"
          aria-label={props.label}
          min={0}
          max={100}
          step={1}
          disabled={props.value == null}
          value={props.value ?? 50}
          onChange={(e) => props.onChange(Number(e.target.value))}
        />
        <span className="hint">{props.enabled ? (props.value == null ? "—" : `+${props.value}%`) : t("form.fan.needs_custom")}</span>
      </div>
    </>
  );
}
