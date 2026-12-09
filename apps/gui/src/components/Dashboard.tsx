import { useEffect, useMemo, useRef, useState } from "react";
import { api, events } from "../api";
import type { CapabilitiesDto, SampleDto, StateDto } from "../bindings";
import { celsius, errorText, rpm, value, watts } from "../format";
import { type ChartSeries, TimeChart } from "./TimeChart";

type Range = "live" | "1h" | "6h" | "24h" | "7d";

/** Window and granularity of each range; rollups only contain complete buckets. */
const RANGES: Record<Range, { label: string; ms: number; granularity: string }> = {
  live: { label: "Live", ms: 300_000, granularity: "raw" },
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

interface Props {
  state: StateDto | null;
  latest: SampleDto | null;
  capabilities: CapabilitiesDto | null;
  onError: (message: string) => void;
}

export function Dashboard({ state, latest, capabilities, onError }: Props) {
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
  const averaged = range === "live" || RANGES[range].granularity === "raw" ? "per second" : `${RANGES[range].granularity} averages`;

  return (
    <>
      <div className="tiles">
        <Tile label="CPU" color="--series-1" value={celsius(value(latest, "cpu.temp"))} detail={watts(value(latest, "cpu.power"))} />
        <Tile label="GPU" color="--series-2" value={celsius(value(latest, "gpu.temp"))} detail={state?.gpu?.runtime_suspended ? "asleep" : watts(value(latest, "gpu.power"))} />
        {fans.map((fan) => {
          const pct = value(latest, `fan.${fan.id}.pct`);
          return (
            <Tile
              key={fan.id}
              label={fan.label ?? `Fan ${fan.id}`}
              color={fan.color}
              value={rpm(value(latest, `fan.${fan.id}.rpm`))}
              detail={pct == null ? "" : `${pct}% of maximum`}
            />
          );
        })}
      </div>
      <div className="toolbar">
        <div className="segmented" role="group" aria-label="Time range">
          {(Object.keys(RANGES) as Range[]).map((key) => (
            <button key={key} className={range === key ? "active" : ""} onClick={() => setRange(key)}>
              {RANGES[key].label}
            </button>
          ))}
        </div>
        <span className="muted">{averaged}</span>
      </div>
      <div className="charts">
        <TimeChart title="Temperature" subtitle="°C" unit="°C" digits={1} x={rows.x} series={temperatures} />
        <TimeChart title="Power" subtitle="Watts; CPU power needs the daemon to run as root" unit="W" digits={1} x={rows.x} series={power} />
        {fanSeries.length > 0 && (
          <TimeChart title="Fans" subtitle="RPM" unit="RPM" digits={0} x={rows.x} series={fanSeries} />
        )}
      </div>
    </>
  );
}

function Tile({ label, color, value: shown, detail }: { label: string; color: string; value: string; detail: string }) {
  return (
    <div className="card tile">
      <div className="label">
        <i className="dot" style={{ background: `var(${color})` }} />
        {label}
      </div>
      <div className="value">{shown}</div>
      <div className="detail">{detail || " "}</div>
    </div>
  );
}
