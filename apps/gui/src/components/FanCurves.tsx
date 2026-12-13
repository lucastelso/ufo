import { type KeyboardEvent, type PointerEvent, useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { CurvePointDto, FanCurveDto, FanEstimateDto, FanInfoDto, LimitsDto, SampleDto } from "../bindings";
import { celsius, errorText, rpm, value } from "../format";
import { t } from "../i18n";
import { Help } from "./Help";

const WIDTH = 424;
const HEIGHT = 210;
const PLOT = { left: 40, right: 400, top: 12, bottom: 178 };
const MIN_C = 30;
const MAX_C = 100;
const MAX_POINTS = 8;
const BOOST_STEP = 5;
/** ufod runs the fans at full boost this close to the watchdog threshold. */
const FULL_BOOST_MARGIN_C = 5;

const SENSORS = ["cpu", "gpu", "hottest"] as const;

const x = (c: number) => PLOT.left + ((c - MIN_C) / (MAX_C - MIN_C)) * (PLOT.right - PLOT.left);
const y = (pct: number) => PLOT.bottom - (pct / 100) * (PLOT.bottom - PLOT.top);
const clamp = (v: number, low: number, high: number) => Math.min(high, Math.max(low, v));

/** The point moved to `to`, kept between its neighbours so that the curve never falls. */
function move(points: CurvePointDto[], index: number, to: CurvePointDto): CurvePointDto[] {
  const before = points[index - 1];
  const after = points[index + 1];
  return points.map((point, i) =>
    i !== index
      ? point
      : {
          temperature_c: clamp(Math.round(to.temperature_c), before ? before.temperature_c + 1 : MIN_C, after ? after.temperature_c - 1 : MAX_C),
          boost_percent: clamp(Math.round(to.boost_percent / BOOST_STEP) * BOOST_STEP, before?.boost_percent ?? 0, after?.boost_percent ?? 100),
        },
  );
}

/** A new point in the middle of the widest gap, on the line. */
function add(points: CurvePointDto[]): CurvePointDto[] {
  let widest = 0;
  for (let i = 1; i < points.length - 1; i++) {
    const gap = (at: number) => points[at + 1]!.temperature_c - points[at]!.temperature_c;
    if (gap(i) > gap(widest)) widest = i;
  }
  const [a, b] = [points[widest]!, points[widest + 1]!];
  if (b.temperature_c - a.temperature_c < 2) return points;
  const middle = {
    temperature_c: Math.round((a.temperature_c + b.temperature_c) / 2),
    boost_percent: Math.round((a.boost_percent + b.boost_percent) / 2 / BOOST_STEP) * BOOST_STEP,
  };
  return [...points.slice(0, widest + 1), middle, ...points.slice(widest + 1)];
}

function Editor({ fan, curve, color, speeds, limits, latest, disabled, onChange }: {
  fan: FanInfoDto;
  curve: FanCurveDto;
  color: string;
  /** Estimated RPM at each 5 % of boost. */
  speeds: (number | null)[];
  limits: LimitsDto;
  latest: SampleDto | null;
  disabled: boolean;
  onChange: (sensor: string, points: CurvePointDto[]) => void;
}) {
  const [points, setPoints] = useState(curve.points);
  const [selected, setSelected] = useState(0);
  const drag = useRef<number | null>(null);
  const timer = useRef<number | undefined>(undefined);
  const svg = useRef<SVGSVGElement>(null);

  useEffect(() => {
    setPoints(curve.points);
    setSelected((i) => Math.min(i, curve.points.length - 1));
  }, [curve]);
  useEffect(() => () => window.clearTimeout(timer.current), []);

  const commit = (next: CurvePointDto[]) => {
    window.clearTimeout(timer.current);
    if (JSON.stringify(next) !== JSON.stringify(curve.points)) onChange(curve.sensor, next);
  };
  const at = (event: PointerEvent): CurvePointDto => {
    const box = svg.current!.getBoundingClientRect();
    const px = ((event.clientX - box.left) / box.width) * WIDTH;
    const py = ((event.clientY - box.top) / box.height) * HEIGHT;
    return {
      temperature_c: MIN_C + ((px - PLOT.left) / (PLOT.right - PLOT.left)) * (MAX_C - MIN_C),
      boost_percent: ((PLOT.bottom - py) / (PLOT.bottom - PLOT.top)) * 100,
    };
  };
  const onKey = (event: KeyboardEvent, index: number) => {
    const step = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, BOOST_STEP], ArrowDown: [0, -BOOST_STEP] }[event.key];
    if (!step || disabled) return;
    event.preventDefault();
    const point = points[index]!;
    const next = move(points, index, { temperature_c: point.temperature_c + step[0]!, boost_percent: point.boost_percent + step[1]! });
    setPoints(next);
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => commit(next), 600);
  };

  const cpu = value(latest, "cpu.temp");
  const gpu = value(latest, "gpu.temp");
  const now = curve.sensor === "cpu" ? cpu : curve.sensor === "gpu" ? gpu : cpu == null || gpu == null ? null : Math.max(cpu, gpu);
  const critical = curve.sensor === "cpu" ? limits.cpu_critical_c : curve.sensor === "gpu" ? limits.gpu_critical_c : Math.min(limits.cpu_critical_c, limits.gpu_critical_c);
  const full = Math.min(MAX_C, critical - FULL_BOOST_MARGIN_C);
  const line = [
    `${PLOT.left},${y(points[0]!.boost_percent)}`,
    ...points.map((p) => `${x(p.temperature_c)},${y(p.boost_percent)}`),
    `${PLOT.right},${y(points.at(-1)!.boost_percent)}`,
  ].join(" ");
  const point = points[selected] ?? points[0]!;
  const speed = speeds[Math.round(point.boost_percent / BOOST_STEP)];
  const describe = (p: CurvePointDto) => `${p.temperature_c} °C → ${p.boost_percent === 0 ? t("curve.base") : `+${p.boost_percent}%`}`;
  const name = fan.label ?? `Fan ${fan.id}`;

  return (
    <div className="curve">
      <div className="curve-head">
        <strong>
          <i className="dot" style={{ background: `var(${color})` }} /> {name}
        </strong>
        <label>
          {t("curve.sensor")}
          <select value={curve.sensor} disabled={disabled} onChange={(e) => onChange(e.target.value, points)}>
            {SENSORS.map((sensor) => (
              <option key={sensor} value={sensor}>
                {t(`curve.sensor.${sensor}`)}
              </option>
            ))}
          </select>
        </label>
      </div>
      <svg
        ref={svg}
        viewBox={`0 0 ${WIDTH} ${HEIGHT}`}
        role="group"
        aria-label={t("curve.label", { fan: name })}
        onPointerMove={(event) => {
          if (drag.current != null) setPoints(move(points, drag.current, at(event)));
        }}
        onPointerUp={() => {
          if (drag.current == null) return;
          drag.current = null;
          commit(points);
        }}
        onPointerCancel={() => {
          drag.current = null;
          setPoints(curve.points);
        }}
      >
        <rect className="curve-full" x={x(full)} y={PLOT.top} width={PLOT.right - x(full)} height={PLOT.bottom - PLOT.top} />
        <text x={(x(full) + PLOT.right) / 2} y={PLOT.bottom - 6} textAnchor="middle">
          {t("curve.full")}
        </text>
        {[0, 25, 50, 75, 100].map((pct) => (
          <g key={pct}>
            <line className={pct === 0 ? "curve-base" : "curve-grid"} x1={PLOT.left} x2={PLOT.right} y1={y(pct)} y2={y(pct)} />
            <text x={PLOT.left - 6} y={y(pct) + 4} textAnchor="end">
              {pct === 0 ? "0" : `+${pct}%`}
            </text>
          </g>
        ))}
        {[30, 40, 50, 60, 70, 80, 90, 100].map((c) => (
          <text key={c} x={x(c)} y={PLOT.bottom + 18} textAnchor="middle">
            {c === 100 ? "100 °C" : c}
          </text>
        ))}
        {now != null && now >= MIN_C && now <= MAX_C && (
          <g>
            <line className="curve-now" x1={x(now)} x2={x(now)} y1={PLOT.top} y2={PLOT.bottom} />
            <text x={x(now) + (now > 85 ? -5 : 5)} y={PLOT.top + 11} textAnchor={now > 85 ? "end" : "start"}>
              {t("live.now", { value: celsius(now) })}
            </text>
          </g>
        )}
        <polyline className="curve-line" points={line} style={{ stroke: `var(${color})` }} />
        {points.map((p, i) => (
          <g
            key={i}
            className={`curve-point ${i === selected ? "selected" : ""}`}
            role="slider"
            tabIndex={disabled ? -1 : 0}
            aria-label={t("curve.point", { n: i + 1 })}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={p.boost_percent}
            aria-valuetext={describe(p)}
            aria-disabled={disabled}
            onFocus={() => setSelected(i)}
            onKeyDown={(event) => onKey(event, i)}
            onPointerDown={(event) => {
              if (disabled) return;
              svg.current?.setPointerCapture(event.pointerId);
              setSelected(i);
              drag.current = i;
            }}
          >
            <title>{describe(p)}</title>
            <circle className="curve-hit" cx={x(p.temperature_c)} cy={y(p.boost_percent)} r={16} />
            <circle cx={x(p.temperature_c)} cy={y(p.boost_percent)} r={i === selected ? 7 : 5.5} style={{ fill: `var(${color})` }} />
          </g>
        ))}
      </svg>
      <div className="curve-foot">
        <span className="num">
          {describe(point)}
          {speed != null && ` · ≈ ${rpm(speed)}`}
        </span>
        <span className="spacer" />
        <button disabled={disabled || points.length >= MAX_POINTS} onClick={() => commit(add(points))}>
          {t("curve.add")}
        </button>
        <button disabled={disabled || points.length <= 2} onClick={() => commit(points.filter((_, i) => i !== selected))}>
          {t("curve.remove")}
        </button>
        {!curve.is_default && (
          <button disabled={disabled} onClick={() => onChange(curve.sensor, [])}>
            {t("curve.reset")}
          </button>
        )}
      </div>
    </div>
  );
}

/** Curves of the fans on automatic. Absent with a daemon from before 0.6.0. */
export function FanCurves({ fans, estimates, limits, latest, disabled, notify }: {
  fans: FanInfoDto[];
  estimates: FanEstimateDto[];
  limits: LimitsDto;
  latest: SampleDto | null;
  disabled: boolean;
  notify: (message: string, tone?: "good" | "warning" | "critical") => void;
}) {
  const [curves, setCurves] = useState<FanCurveDto[]>([]);
  const load = useCallback(() => {
    api.getFanCurves().then(setCurves).catch(() => setCurves([]));
  }, []);
  useEffect(load, [load]);
  if (curves.length === 0) return null;

  const change = async (fan: number, sensor: string, points: CurvePointDto[]) => {
    try {
      await api.setFanCurve(fan, sensor, points);
    } catch (e) {
      notify(errorText(e), "critical");
    }
    load();
  };
  return (
    <details className="curves">
      <summary>
        {t("curve.title")} <Help topic="help.fan_curve" />
      </summary>
      <p className="subtitle">{t("curve.subtitle")}</p>
      <div className="curves-grid">
        {fans.map((fan, i) => {
          const curve = curves.find((c) => c.fan === fan.id);
          return (
            curve && (
              <Editor
                key={fan.id}
                fan={fan}
                curve={curve}
                color={i === 0 ? "--series-1" : "--series-2"}
                speeds={estimates.find((e) => e.fan === fan.id)?.rpm ?? []}
                limits={limits}
                latest={latest}
                disabled={disabled}
                onChange={(sensor, points) => change(fan.id, sensor, points)}
              />
            )
          );
        })}
      </div>
    </details>
  );
}
