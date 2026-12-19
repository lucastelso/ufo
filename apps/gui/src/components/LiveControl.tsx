import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import type { CapabilitiesDto, FanScaleDto, FanInfoDto, LimitsDto, ProfileSpecDto, SampleDto, StateDto } from "../bindings";
import { SPEED_STEP, boostPercent, boostRaw, errorText, expectedRpm, fanSpeeds, loadFanScales, rpm, value, watts } from "../format";
import { t } from "../i18n";
import { Choice, Slider, Switch } from "./controls";
import { FanCurves } from "./FanCurves";
import { Help } from "./Help";
import { type Remember, RememberMode } from "./RememberMode";

type Tone = "good" | "warning" | "critical";

interface Props extends Remember {
  state: StateDto | null;
  capabilities: CapabilitiesDto | null;
  limits: LimitsDto | null;
  latest: SampleDto | null;
  notify: (message: string, tone?: Tone) => void;
  onDiagnostics: () => void;
}

/** What the sliders show. Every knob is either set or left to the firmware (`null`/0 %). */
interface Draft {
  /** Boost in percent per fan; 0 leaves the fan on automatic. */
  fans: Record<number, number>;
  /** With every fan on automatic, ufo's curves drive them instead of the firmware. */
  curves: boolean;
  cpu: { pl1: number; pl2: number } | null;
  gpuPower: number | null;
  gpuClockMax: number | null;
  turbo: boolean | null;
  /** Firmware profile kept from the settings in effect, unless the fans need `custom`. */
  baseProfile: string | null;
}

type Status = "applying" | "direct" | "experiment" | "released" | null;


const NAME = /^[a-z0-9][a-z0-9_-]{0,31}$/;
const CLOCK_MIN_MHZ = 300;

/** `curves` is the choice in effect, which a fan with a boost of its own hides in the spec. */
function fromSpec(spec: ProfileSpecDto | null | undefined, curves = false): Draft {
  const custom = spec?.thermal_profile === "custom";
  return {
    curves: custom && (curves || spec.fan_boost.length === 0),
    fans: Object.fromEntries((spec?.fan_boost ?? []).map((f) => [f.fan, boostPercent(f.boost, f.fan)])),
    cpu: spec?.cpu_limits ? { pl1: spec.cpu_limits.pl1_w, pl2: spec.cpu_limits.pl2_w } : null,
    gpuPower: spec?.gpu_power_limit_w ?? null,
    gpuClockMax: spec?.gpu_locked_clocks?.max_mhz ?? null,
    turbo: spec?.turbo ?? null,
    baseProfile: spec?.thermal_profile && spec.thermal_profile !== "custom" ? spec.thermal_profile : null,
  };
}

function toSpec(draft: Draft): ProfileSpecDto {
  const fan_boost = Object.entries(draft.fans)
    .filter(([, pct]) => pct > 0)
    .map(([fan, pct]) => ({ fan: Number(fan), boost: boostRaw(pct, Number(fan)) }))
    .sort((a, b) => a.fan - b.fan);
  return {
    thermal_profile: fan_boost.length > 0 || draft.curves ? "custom" : draft.baseProfile,
    turbo: draft.turbo,
    cpu_limits: draft.cpu ? { pl1_w: draft.cpu.pl1, pl2_w: draft.cpu.pl2 } : null,
    gpu_power_limit_w: draft.gpuPower,
    gpu_locked_clocks:
      draft.gpuClockMax == null ? null : { min_mhz: Math.min(CLOCK_MIN_MHZ, draft.gpuClockMax), max_mhz: draft.gpuClockMax },
    fan_boost,
  };
}

/** How much a fan would speed up or slow down, rounded because the estimate is. */
function fanChange(now: number | null, expected: number | null): string {
  if (now == null || expected == null) return "";
  const change = Math.round((expected - now) / 50) * 50;
  return change === 0 ? "" : ` → ${change > 0 ? "+" : "−"}${rpm(Math.abs(change))}`;
}

function FanSlider({ fan, now, boost, curve, contended, disabled, onCommit }: {
  fan: FanInfoDto;
  now: number | null;
  boost: number;
  /** On automatic, the fan follows its curve: the boost in percent right now. */
  curve: number | null;
  contended: boolean;
  disabled: boolean;
  onCommit: (boost: number) => void;
}) {
  const speeds = fanSpeeds(fan.id);
  const slowest = speeds[0];
  const fastest = speeds.at(-1);
  // 100 % is full speed, unless the daemon is too old to know where that starts.
  const fullAt = fastest == null ? null : speeds.indexOf(fastest) * SPEED_STEP;
  // On automatic the speed follows the temperature, so there is nothing to estimate.
  const expected = (v: number) => (v > 0 ? expectedRpm(fan.id, v) : null);
  return (
    <Slider
      label={fan.label ?? `Fan ${fan.id}`}
      min={0}
      max={100}
      step={1}
      value={boost}
      disabled={disabled}
      display={(v) => {
        const setting = v > 0 ? t("live.fan.boost", { pct: v }) : curve == null ? t("live.fan.auto") : t("live.fan.curve", { pct: curve });
        const speed = expected(v);
        return speed == null ? setting : `${setting} · ≈ ${rpm(speed)}`;
      }}
      ends={
        slowest != null && fastest != null
          ? [t("live.fan.min", { value: rpm(slowest) }), t("live.fan.max", { value: rpm(fastest) })]
          : undefined
      }
      note={(v) => (
        <>
          {t("live.now", { value: rpm(now) })}
          {v !== boost && fanChange(now, expected(v))}
          {fullAt != null && fullAt > 0 && v > fullAt && ` · ${t("live.fan.full", { pct: fullAt })}`}
          {contended && <span className="warn"> · ⚠ {t("live.contended")}</span>}
        </>
      )}
      onCommit={onCommit}
    />
  );
}

export function LiveControl({ state, capabilities, limits, latest, remember, onRemember, notify, onDiagnostics }: Props) {
  const seed = state?.experiment ? state.experiment.spec : (state?.active_profile?.spec ?? null);
  const seedKey = JSON.stringify(seed);
  const [draft, setDraft] = useState<Draft>(() => fromSpec(seed));
  const [status, setStatus] = useState<Status>(null);
  const [name, setName] = useState("");
  const applying = useRef(false);
  const [scales, setScales] = useState<FanScaleDto[]>([]);
  const scalesKey = JSON.stringify(scales.map((s) => s.full_boost));

  // Follow changes made elsewhere (a profile, the CLI, the watchdog), but not mid-request. A new
  // scale changes the percentages of the same settings.
  useEffect(() => {
    if (!applying.current) setDraft((before) => fromSpec(seed, before.curves));
  }, [seedKey, scalesKey]);

  // ufod refines the scales and estimates as it watches the fans.
  useEffect(() => {
    loadFanScales().then(setScales);
  }, [seedKey]);

  useEffect(() => {
    if (status !== "direct" && status !== "released") return;
    const timer = window.setTimeout(() => setStatus(null), 4000);
    return () => window.clearTimeout(timer);
  }, [status]);

  const trial = Boolean(state?.experiment?.profile);
  const locked = !state || state.observe_only || trial || status === "applying";
  const contended = useMemo(() => new Set(state?.contended ?? []), [state?.contended]);

  const apply = async (next: Draft) => {
    setDraft(next);
    setStatus("applying");
    applying.current = true;
    try {
      const outcome = await api.setManual(toSpec(next), 0);
      setStatus(outcome.mode as Status);
    } catch (e) {
      notify(errorText(e), "critical");
      setDraft(fromSpec(seed));
      setStatus(null);
    } finally {
      applying.current = false;
    }
  };

  const save = async () => {
    try {
      await api.saveProfile(name, toSpec(draft));
      notify(t("live.saved", { name }), "good");
      setName("");
    } catch (e) {
      notify(errorText(e), "critical");
    }
  };

  if (!capabilities || !limits) return null;

  const fans = capabilities.fans.filter((f) => f.boost_writable);
  const pl1Range = limits.cpu_pl1;
  const pl2Max = limits.cpu_pl2_max_w ?? pl1Range?.max_w ?? 0;
  const gpuDefault = capabilities.gpu?.default_power_limit_w ?? null;
  const clockMax = limits.gpu_clock_max_mhz ?? capabilities.gpu?.max_graphics_clock_mhz ?? 2100;
  const spec = toSpec(draft);
  const empty = spec.thermal_profile == null && spec.cpu_limits == null && spec.turbo == null && spec.fan_boost.length === 0 && spec.gpu_power_limit_w == null && spec.gpu_locked_clocks == null;

  const headline = state?.experiment
    ? t("live.state.experiment")
    : state?.active_profile
      ? state.active_profile.name
        ? t("live.state.profile", { name: state.active_profile.name })
        : t("live.state.manual")
      : t("live.state.firmware");
  const statusText: Record<Exclude<Status, null>, string> = {
    applying: t("live.applying"),
    direct: `✓ ${t("live.applied")}`,
    experiment: t("live.experiment"),
    released: `✓ ${t("live.released")}`,
  };

  return (
    <section className="card live">
      <div className="live-head">
        <div>
          <h2>{t("live.title")}</h2>
          <p className="subtitle">
            {t("live.subtitle")} <Help topic="help.factory" />
          </p>
        </div>
        <div className="live-state">
          <span className="pill">
            <strong>{headline}</strong>
          </span>
          {status && (
            <span className={`live-status ${status}`} role="status">
              {statusText[status]}
            </span>
          )}
        </div>
      </div>

      {state?.observe_only && (
        <div className="banner warning compact">
          <span className="grow">
            {t("live.observe")} <Help topic="help.observe" />
          </span>
          <button onClick={onDiagnostics}>{t("action.details")}</button>
        </div>
      )}
      {trial && <div className="banner warning compact">{t("live.profile_trial")}</div>}

      <div className="live-grid">
        <div className="live-group">
          <h3>
            {t("live.fans")}
            <Help topic="help.fan_boost" />
          </h3>
          {fans.length === 0 && <p className="muted">{t("live.unavailable")}</p>}
          {fans.map((fan) => (
            <FanSlider
              key={fan.id}
              fan={fan}
              now={value(latest, `fan.${fan.id}.rpm`)}
              boost={draft.fans[fan.id] ?? 0}
              curve={spec.thermal_profile === "custom" ? boostPercent(state?.fan_boost.find((f) => f.fan === fan.id)?.boost ?? 0, fan.id) : null}
              contended={contended.has(`fan_boost.${fan.id}`)}
              disabled={locked}
              onCommit={(v) => apply({ ...draft, fans: { ...draft.fans, [fan.id]: v } })}
            />
          ))}
          {fans.length > 0 && (
            <>
              <Switch
                label={t("live.curves")}
                help="help.fan_curve"
                checked={spec.thermal_profile === "custom"}
                disabled={locked || spec.fan_boost.length > 0}
                onChange={(curves) => apply({ ...draft, curves })}
              />
              <p className="hint">{t("live.fan.note")}</p>
            </>
          )}
        </div>

        <div className="live-group">
          <h3>{t("live.cpu")}</h3>
          {pl1Range ? (
            <>
              <Switch
                label={t("live.cpu.limit")}
                checked={draft.cpu != null}
                disabled={locked}
                onChange={(on) => apply({ ...draft, cpu: on ? { pl1: pl1Range.max_w, pl2: pl2Max } : null })}
              />
              <Slider
                label={t("live.pl1")}
                help="help.pl1"
                min={pl1Range.min_w}
                max={pl1Range.max_w}
                value={draft.cpu?.pl1 ?? pl1Range.max_w}
                disabled={locked || draft.cpu == null}
                display={watts}
                onCommit={(pl1) => apply({ ...draft, cpu: { pl1, pl2: Math.max(pl1, draft.cpu?.pl2 ?? pl2Max) } })}
              />
              <Slider
                label={t("live.pl2")}
                help="help.pl2"
                min={pl1Range.min_w}
                max={pl2Max}
                value={draft.cpu?.pl2 ?? pl2Max}
                disabled={locked || draft.cpu == null}
                display={watts}
                onCommit={(pl2) => {
                  const pl1 = Math.min(draft.cpu?.pl1 ?? pl1Range.max_w, pl2);
                  apply({ ...draft, cpu: { pl1, pl2: Math.max(pl1, pl2) } });
                }}
              />
              <p className="hint">
                {t("live.cpu.firmware", { pl1: watts(pl1Range.max_w), pl2: watts(pl2Max) })} ·{" "}
                {t("live.now", { value: watts(value(latest, "cpu.power")) })}
                {contended.has("cpu_limits") && <span className="warn"> · ⚠ {t("live.contended")}</span>}
              </p>
            </>
          ) : (
            <p className="muted">{limits.cpu_unavailable ?? t("live.unavailable")}</p>
          )}
          {capabilities.turbo && (
            <Choice
              label={t("live.turbo")}
              help="help.turbo"
              value={draft.turbo == null ? "firmware" : draft.turbo ? "on" : "off"}
              disabled={locked}
              options={[
                { value: "firmware", label: t("live.turbo.firmware") },
                { value: "on", label: t("live.turbo.on") },
                { value: "off", label: t("live.turbo.off") },
              ]}
              onChange={(choice) => apply({ ...draft, turbo: choice === "firmware" ? null : choice === "on" })}
            />
          )}
        </div>

        <div className="live-group">
          <h3>{t("live.gpu")}</h3>
          {!capabilities.gpu && <p className="muted">{t("live.unavailable")}</p>}
          {limits.gpu_power && (
            <>
              <Switch
                label={t("live.gpu.power.limit")}
                help="help.gpu_power"
                checked={draft.gpuPower != null}
                disabled={locked}
                onChange={(on) => apply({ ...draft, gpuPower: on ? Math.min(gpuDefault ?? limits.gpu_power!.max_w, limits.gpu_power!.max_w) : null })}
              />
              <Slider
                label={t("live.gpu.power")}
                min={limits.gpu_power.min_w}
                max={limits.gpu_power.max_w}
                value={draft.gpuPower ?? gpuDefault ?? limits.gpu_power.max_w}
                disabled={locked || draft.gpuPower == null}
                display={watts}
                note={
                  <>
                    {gpuDefault != null && t("live.gpu.default", { watts: watts(gpuDefault) })}
                    {gpuDefault != null && (draft.gpuPower ?? 0) > gpuDefault && <span className="warn"> · {t("live.gpu.above")}</span>}
                    {" · "}
                    {t("live.now", { value: state?.gpu?.runtime_suspended ? t("tile.asleep") : watts(value(latest, "gpu.power")) })}
                  </>
                }
                onCommit={(w) => apply({ ...draft, gpuPower: w })}
              />
            </>
          )}
          {capabilities.gpu?.supports_locked_clocks && (
            <>
              <Switch
                label={t("live.gpu.clock.limit")}
                help="help.gpu_clock"
                checked={draft.gpuClockMax != null}
                disabled={locked}
                onChange={(on) => apply({ ...draft, gpuClockMax: on ? clockMax : null })}
              />
              <Slider
                label={t("live.gpu.clock")}
                min={limits.gpu_clock_floor_mhz}
                max={clockMax}
                step={15}
                value={draft.gpuClockMax ?? clockMax}
                disabled={locked || draft.gpuClockMax == null}
                display={(v) => `${v} MHz`}
                onCommit={(mhz) => apply({ ...draft, gpuClockMax: mhz })}
              />
            </>
          )}
        </div>
      </div>

      <FanCurves
        fans={fans}
        scales={scales}
        limits={limits}
        latest={latest}
        disabled={!state || state.observe_only}
        notify={notify}
      />

      <div className="live-actions">
        <button disabled={locked || !state?.active_profile} onClick={() => apply(fromSpec(null))}>
          {t("live.firmware")}
        </button>
        <RememberMode remember={remember} onRemember={onRemember} disabled={!state || state.observe_only} />
        <span className="spacer" />
        <input
          aria-label={t("live.save.placeholder")}
          placeholder={t("live.save.placeholder")}
          value={name}
          onChange={(e) => setName(e.target.value.toLowerCase())}
        />
        <button disabled={empty || !NAME.test(name)} onClick={save}>
          {t("live.save")}
        </button>
      </div>
    </section>
  );
}
