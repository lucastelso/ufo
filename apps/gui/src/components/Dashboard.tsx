import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, events } from "../api";
import type { CapabilitiesDto, LimitsDto, SampleDto, StateDto } from "../bindings";
import { boostPercent, celsius, errorText, rpm, value, watts } from "../format";
import { t } from "../i18n";
import { LiveControl } from "./LiveControl";
import type { Remember } from "./RememberMode";
import { type ChartSeries, type Threshold, TimeChart } from "./TimeChart";

type Range = "live" | "1h" | "6h" | "24h" | "7d";

/** Window and granularity of each range; rollups only contain complete buckets. */
const RANGES: Record<Range, { label: string; ms: number; granularity: string }> = {
  live: { label: "", ms: 300_000, granularity: "raw" },
  "1h": { label: "1 h", ms: 3_600_000, granularity: "raw" },
  "6h": { label: "6 h", ms: 21_600_000, granularity: "1m" },
  "24h": { label: "24 h", ms: 86_400_000, granularity: "5m" },
  "7d": { label: "7 d", ms: 604_800_000, granularity: "1h" },
};

interface Rows {
  x: number[];
  get: (key: string) => (number | null)[];
}

function fromSamples(samples: SampleDto[]): Rows {
  return {
    x: samples.map((s) => s.ts_ms),
    get: (key) => samples.map((s) => value(s, key)),
  };
}

/** Distance to the watchdog threshold below which a tile warns. */
const NEAR_LIMIT_C = 5;

interface Props extends Remember {
  state: StateDto | null;
  latest: SampleDto | null;
  capabilities: CapabilitiesDto | null;
  limits: LimitsDto | null;
  notify: (message: string, tone?: "good" | "warning" | "critical") => void;
  onDiagnostics: () => void;
}

export function Dashboard({ state, latest, capabilities, limits, remember, onRemember, notify, onDiagnostics }: Props) {
  const onError = useCallback((message: string) => notify(message, "critical"), [notify]);
  const [range, setRange] = useState<Range>("live");
  const [rows, setRows] = useState<Rows>({ x: [], get: () => [] });
  const buffer = useRef<SampleDto[]>([]);

  const fans = useMemo(
    () => (capabilities?.fans ?? []).map((fan, i) => ({ ...fan, color: i === 0 ? "--series-1" : "--series-2" })),
    [capabilities],
  );

  useEffect(() => {
    if (range !== "live") return;
    let cancelled = false;
    const commit = () => {
      if (!document.hidden) setRows(fromSamples([...buffer.current]));
    };
    api
      .recent(RANGES.live.ms / 1000)
      .then((samples) => {
        if (cancelled) return;
        buffer.current = samples;
        commit();
      })
      .catch((e) => onError(errorText(e)));
    const stop = events.sample((sample) => {
      buffer.current.push(sample);
      const cutoff = sample.ts_ms - RANGES.live.ms;
      while ((buffer.current[0]?.ts_ms ?? cutoff) < cutoff) buffer.current.shift();
      commit();
    });
    document.addEventListener("visibilitychange", commit);
    return () => {
      cancelled = true;
      stop();
      document.removeEventListener("visibilitychange", commit);
    };
  }, [range, onError]);

  useEffect(() => {
    if (range === "live") return;
    const { ms, granularity } = RANGES[range];
    const keys = ["cpu.temp", "gpu.temp", "cpu.power", "gpu.power", ...fans.map((f) => `fan.${f.id}.rpm`)];
    const now = Date.now();
    api
      .query(keys, now - ms, now + 1, granularity)
      .then((series) => {
        const byKey = new Map(series.map((s) => [s.key, new Map(s.points.map((p) => [p.ts_ms, p.avg]))]));
        const x = [...new Set(series.flatMap((s) => s.points.map((p) => p.ts_ms)))].sort((a, b) => a - b);
        setRows({ x, get: (key) => x.map((ts) => byKey.get(key)?.get(ts) ?? null) });
      })
      .catch((e) => onError(errorText(e)));
  }, [range, fans, onError]);

  const temperatures: ChartSeries[] = useMemo(
    () => [
      { label: "CPU", color: "--series-1", values: rows.get("cpu.temp") },
      { label: "GPU", color: "--series-2", values: rows.get("gpu.temp") },
    ],
    [rows],
  );
  const power: ChartSeries[] = useMemo(
    () => [
      { label: "CPU", color: "--series-1", values: rows.get("cpu.power") },
      { label: "GPU", color: "--series-2", values: rows.get("gpu.power") },
    ],
    [rows],
  );
  const fanSeries: ChartSeries[] = useMemo(
    () =>
      fans.map((fan) => ({
        label: fan.label ?? `Fan ${fan.id}`,
        color: fan.color,
        values: rows.get(`fan.${fan.id}.rpm`),
      })),
    [rows, fans],
  );
  const averaged =
    range === "live" || RANGES[range].granularity === "raw"
      ? t("range.per_second")
      : t("range.averages", { granularity: RANGES[range].granularity });
  const temperatureLines: Threshold[] = useMemo(
    () =>
      limits
        ? [
            { value: limits.cpu_critical_c, label: `${t("chart.watchdog", { name: "CPU" })} ${limits.cpu_critical_c} °C` },
            { value: limits.gpu_critical_c, label: `${t("chart.watchdog", { name: "GPU" })} ${limits.gpu_critical_c} °C` },
          ]
        : [],
    [limits],
  );
  const pl1 = state?.cpu_effective?.pl1_w ?? null;
  const powerLines: Threshold[] = useMemo(
    () => (pl1 == null ? [] : [{ value: pl1, label: `${t("chart.pl1")} ${watts(pl1)}` }]),
    [pl1],
  );
  const near = (key: string, limit: number | undefined) => {
    const reading = value(latest, key);
    return reading != null && limit != null && reading >= limit - NEAR_LIMIT_C ? t("tile.near_limit", { limit }) : null;
  };
  const customFans = state?.thermal_profile === "custom";

  return (
    <>
      <div className="tiles">
        <Tile
          label={t("tile.cpu")}
          color="--series-1"
          value={celsius(value(latest, "cpu.temp"))}
          detail={pl1 == null ? watts(value(latest, "cpu.power")) : t("tile.limit", { power: watts(value(latest, "cpu.power")), limit: watts(pl1) })}
          warning={near("cpu.temp", limits?.cpu_critical_c)}
        />
        <Tile
          label={t("tile.gpu")}
          color="--series-2"
          value={celsius(value(latest, "gpu.temp"))}
          detail={state?.gpu?.runtime_suspended ? t("tile.asleep") : watts(value(latest, "gpu.power"))}
          warning={near("gpu.temp", limits?.gpu_critical_c)}
        />
        {fans.map((fan) => {
          const pct = value(latest, `fan.${fan.id}.pct`);
          const boost = state?.fan_boost.find((f) => f.fan === fan.id)?.boost;
          const mode = !customFans || boost == null ? t("tile.auto") : boost > 0 ? t("tile.boost", { pct: boostPercent(boost, fan.id) }) : t("curve.base");
          return (
            <Tile
              key={fan.id}
              label={fan.label ?? `Fan ${fan.id}`}
              color={fan.color}
              value={rpm(value(latest, `fan.${fan.id}.rpm`))}
              detail={pct == null ? mode : `${t("tile.of_max", { pct })} · ${mode}`}
            />
          );
        })}
      </div>
      <LiveControl
        state={state}
        capabilities={capabilities}
        limits={limits}
        latest={latest}
        remember={remember}
        onRemember={onRemember}
        notify={notify}
        onDiagnostics={onDiagnostics}
      />
      <div className="toolbar">
        <div className="segmented" role="group" aria-label={t("range.label")}>
          {(Object.keys(RANGES) as Range[]).map((key) => (
            <button key={key} className={range === key ? "active" : ""} onClick={() => setRange(key)}>
              {key === "live" ? t("range.live") : RANGES[key].label}
            </button>
          ))}
        </div>
        <span className="muted">{averaged}</span>
      </div>
      <div className="charts">
        <TimeChart
          title={t("chart.temperature")}
          subtitle={t("chart.temperature.subtitle")}
          unit="°C"
          digits={1}
          x={rows.x}
          series={temperatures}
          thresholds={temperatureLines}
        />
        <TimeChart
          title={t("chart.power")}
          subtitle={t("chart.power.subtitle")}
          unit="W"
          digits={1}
          x={rows.x}
          series={power}
          thresholds={powerLines}
        />
        {fanSeries.length > 0 && (
          <TimeChart title={t("chart.fans")} subtitle={t("chart.fans.subtitle")} unit="RPM" digits={0} x={rows.x} series={fanSeries} />
        )}
      </div>
    </>
  );
}

function Tile(props: { label: string; color: string; value: string; detail: string; warning?: string | null }) {
  return (
    <div className={`card tile${props.warning ? " near" : ""}`}>
      <div className="label">
        <i className="dot" style={{ background: `var(${props.color})` }} />
        {props.label}
      </div>
      <div className="value">{props.value}</div>
      <div className="detail">{props.detail || "\u00a0"}</div>
      {props.warning && <div className="tile-warning">{props.warning}</div>}
    </div>
  );
}
