import { useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import uPlot from "uplot";
import "uplot/dist/uPlot.min.css";
import { clock, number } from "../format";
import { intlLocale, t } from "../i18n";

export interface ChartSeries {
  label: string;
  /** CSS custom property holding the series color, e.g. `--series-1`. */
  color: string;
  values: (number | null)[];
}

/** A horizontal reference line, such as a limit, labelled in place. */
export interface Threshold {
  value: number;
  label: string;
}

interface Props {
  title: string;
  subtitle: string;
  unit: string;
  digits: number;
  /** Timestamps in Unix milliseconds. */
  x: number[];
  series: ChartSeries[];
  thresholds?: Threshold[];
  height?: number;
}

const darkQuery = window.matchMedia("(prefers-color-scheme: dark)");

function useDarkMode(): boolean {
  return useSyncExternalStore(
    (notify) => {
      darkQuery.addEventListener("change", notify);
      return () => darkQuery.removeEventListener("change", notify);
    },
    () => darkQuery.matches,
  );
}

const FONT_PX = 12;
const FONT = `${FONT_PX}px system-ui, sans-serif`;
const DAY_S = 86_400;
/** Tick steps in seconds; uPlot picks the smallest that leaves `space` pixels between ticks. */
const INCRS = [1, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1_800, 3_600, 7_200, 10_800, 21_600, 43_200, DAY_S, 2 * DAY_S, 7 * DAY_S];

const measureContext = document.createElement("canvas").getContext("2d");

function textWidth(text: string): number {
  if (!measureContext) return text.length * 7;
  measureContext.font = FONT;
  return measureContext.measureText(text).width;
}

/** Room on the right for the longest end label, so it is never clipped. */
function labelRoom(labels: string[]): number {
  return Math.ceil(Math.max(0, ...labels.map(textWidth))) + 16;
}

function timeOfDay(date: Date, seconds: boolean): string {
  return date.toLocaleTimeString(intlLocale(), {
    hour: "2-digit",
    minute: "2-digit",
    ...(seconds ? { second: "2-digit" } : {}),
  });
}

function dayMonth(date: Date): string {
  return date.toLocaleDateString(intlLocale(), { day: "2-digit", month: "2-digit" });
}

/**
 * Tick labels: as precise as the step needs (seconds only below a minute), with the date on a
 * second line where the day changes, or on the first tick of a window longer than a few hours.
 */
function timeTicks(splits: number[], spanS: number): string[] {
  const step = splits.length > 1 ? (splits[1] ?? 0) - (splits[0] ?? 0) : spanS;
  return splits.map((s, i) => {
    const date = new Date(s * 1000);
    if (step >= DAY_S) return dayMonth(date);
    const time = timeOfDay(date, step < 60);
    const previous = i > 0 ? new Date((splits[i - 1] ?? s) * 1000) : null;
    const newDay = previous ? previous.toDateString() !== date.toDateString() : spanS >= 6 * 3_600;
    return newDay ? `${time}\n${dayMonth(date)}` : time;
  });
}

/** Minimum pixels between time ticks: the widest label plus breathing room. */
function timeSpace(spanS: number): number {
  const sample = timeOfDay(new Date(2000, 0, 1, 23, 59, 59), spanS < 600);
  return Math.ceil(Math.max(textWidth(sample), textWidth(dayMonth(new Date(2000, 11, 31))))) + 40;
}

function cssVar(name: string): string {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

/** Series names at the end of each line, in text ink, pushed apart when they would collide. */
function endLabels(labels: string[]): uPlot.Plugin {
  return {
    hooks: {
      draw: (u) => {
        const ctx = u.ctx;
        const ratio = window.devicePixelRatio || 1;
        const placed: { y: number; x: number; text: string }[] = [];
        labels.forEach((text, i) => {
          const values = u.data[i + 1] as (number | null)[] | undefined;
          if (!values) return;
          let idx = values.length - 1;
          while (idx >= 0 && values[idx] == null) idx--;
          if (idx < 0) return;
          const xValue = u.data[0][idx];
          const yValue = values[idx];
          if (xValue == null || yValue == null) return;
          placed.push({ x: u.valToPos(xValue, "x", true), y: u.valToPos(yValue, "y", true), text });
        });
        placed.sort((a, b) => a.y - b.y);
        const gap = 14 * ratio;
        for (let i = 1; i < placed.length; i++) {
          const previous = placed[i - 1];
          const current = placed[i];
          if (previous && current && current.y - previous.y < gap) current.y = previous.y + gap;
        }
        ctx.save();
        ctx.fillStyle = cssVar("--text-primary");
        ctx.font = `${FONT_PX * ratio}px system-ui, sans-serif`;
        ctx.textAlign = "left";
        ctx.textBaseline = "middle";
        for (const label of placed) ctx.fillText(label.text, label.x + 8 * ratio, label.y);
        ctx.restore();
      },
    },
  };
}

/** Dashed reference lines in secondary ink, each labelled just above its left end. */
function referenceLines(thresholds: { current: Threshold[] }): uPlot.Plugin {
  return {
    hooks: {
      drawAxes: (u) => {
        const ctx = u.ctx;
        const ratio = window.devicePixelRatio || 1;
        const { left, width } = u.bbox;
        ctx.save();
        ctx.strokeStyle = cssVar("--text-secondary");
        ctx.fillStyle = cssVar("--text-secondary");
        ctx.lineWidth = ratio;
        ctx.setLineDash([4 * ratio, 4 * ratio]);
        ctx.font = `${FONT_PX * ratio}px system-ui, sans-serif`;
        // uPlot leaves the y axis's right alignment on the context.
        ctx.textAlign = "left";
        ctx.textBaseline = "bottom";
        for (const threshold of thresholds.current) {
          const y = Math.round(u.valToPos(threshold.value, "y", true)) + 0.5;
          ctx.beginPath();
          ctx.moveTo(left, y);
          ctx.lineTo(left + width, y);
          ctx.stroke();
          ctx.fillText(threshold.label, left + 6 * ratio, y - 3 * ratio);
        }
        ctx.restore();
      },
    },
  };
}

export function TimeChart({ title, subtitle, unit, digits, x, series, thresholds = [], height = 190 }: Props) {
  const container = useRef<HTMLDivElement>(null);
  const plot = useRef<uPlot | null>(null);
  const lines = useRef<Threshold[]>(thresholds);
  const dark = useDarkMode();
  const [hover, setHover] = useState<{ idx: number; left: number; top: number } | null>(null);
  const labels = useMemo(() => series.map((s) => s.label), [series]);
  const labelKey = labels.join("|");
  const thresholdKey = thresholds.map((l) => `${l.label}=${l.value}`).join("|");
  lines.current = thresholds;

  const data = useMemo<uPlot.AlignedData>(
    () => [x.map((ms) => ms / 1000), ...series.map((s) => s.values)],
    [x, series],
  );

  // A layout effect: the chart measures its container and must exist in the first paint.
  useLayoutEffect(() => {
    const element = container.current;
    if (!element) return;
    const secondary = cssVar("--text-secondary");
    const axis = {
      stroke: secondary,
      grid: { stroke: cssVar("--gridline"), width: 1 },
      ticks: { stroke: cssVar("--baseline"), width: 1, size: 4 },
      font: FONT,
    };
    const yLabel = (v: number) => `${number(v, Math.abs(v) < 10 && !Number.isInteger(v) ? 1 : 0)} ${unit}`;
    const options: uPlot.Options = {
      width: element.clientWidth,
      height,
      padding: [12, labelRoom(labels), 0, 0],
      legend: { show: false },
      cursor: {
        drag: { x: false, y: false, setScale: false },
        points: { size: 8, width: 2, stroke: cssVar("--surface-1") },
      },
      scales: {
        x: { time: true },
        y: {
          range: (_u, min, max) => {
            const values = lines.current.map((l) => l.value);
            const low = Math.min(min ?? Infinity, ...values);
            const high = Math.max(max ?? -Infinity, ...values);
            if (!Number.isFinite(low) || !Number.isFinite(high)) return [0, 1];
            const pad = Math.max((high - low) * 0.08, high === low ? Math.abs(high) * 0.1 || 1 : 0);
            return [Math.max(0, low - pad), high + pad];
          },
        },
      },
      axes: [
        {
          ...axis,
          size: 44,
          space: (u) => timeSpace((u.scales.x?.max ?? 0) - (u.scales.x?.min ?? 0)),
          incrs: INCRS,
          values: (u, splits) => timeTicks(splits, (u.scales.x?.max ?? 0) - (u.scales.x?.min ?? 0)),
        },
        {
          ...axis,
          ticks: { show: false },
          space: 36,
          size: (_u, values) => Math.ceil(Math.max(0, ...(values ?? []).map((v) => textWidth(String(v))))) + 14,
          values: (_u, ticks) => ticks.map(yLabel),
        },
      ],
      series: [
        {},
        ...series.map((s) => ({
          label: s.label,
          stroke: cssVar(s.color),
          fill: undefined,
          width: 2,
          points: { show: false },
        })),
      ],
      hooks: {
        setCursor: [
          (u) => {
            const idx = u.cursor.idx;
            setHover(idx == null ? null : { idx, left: u.cursor.left ?? 0, top: u.cursor.top ?? 0 });
          },
        ],
      },
      plugins: [referenceLines(lines), endLabels(labels)],
    };
    const chart = new uPlot(options, data, element);
    plot.current = chart;
    const observer = new ResizeObserver(() => chart.setSize({ width: element.clientWidth, height }));
    observer.observe(element);
    return () => {
      observer.disconnect();
      chart.destroy();
      plot.current = null;
    };
    // Rebuilt only when the theme or the set of series changes; data updates go through setData.
  }, [dark, labelKey, height, unit]);

  useEffect(() => {
    plot.current?.setData(data);
  }, [data, thresholdKey]);

  const format = (v: number | null | undefined) => (v == null ? "—" : `${number(v, digits)} ${unit}`);
  const hoveredTs = hover ? x[hover.idx] : undefined;
  const multiDay = x.length > 0 && (x.at(-1) ?? 0) - (x[0] ?? 0) > DAY_S * 1000;
  const rows = x.slice(-12).map((ts, i) => ({ ts, index: x.length - Math.min(12, x.length) + i })).reverse();

  return (
    <section className="card">
      <h2>{title}</h2>
      <p className="subtitle">{subtitle}</p>
      {series.length > 1 && (
        <div className="legend">
          {series.map((s) => (
            <span key={s.label}>
              <i style={{ background: `var(${s.color})` }} />
              {s.label}
            </span>
          ))}
        </div>
      )}
      <div style={{ position: "relative" }}>
        <div ref={container} className="chart" />
        {x.length === 0 && <div className="chart-empty muted">{t("chart.no_data")}</div>}
        {hover && hoveredTs !== undefined && (
          <div
            className="toast chart-tip"
            style={{
              left: Math.min(hover.left + 70, (container.current?.clientWidth ?? 400) - 190),
              top: Math.max(0, hover.top - 10),
            }}
          >
            <div className="muted">{clock(hoveredTs, multiDay)}</div>
            {series.map((s) => (
              <div key={s.label}>
                <i className="dot" style={{ background: `var(${s.color})`, marginRight: 6 }} />
                {s.label}: <strong>{format(s.values[hover.idx])}</strong>
              </div>
            ))}
          </div>
        )}
      </div>
      <details className="data">
        <summary>{t("chart.table")}</summary>
        <table>
          <thead>
            <tr>
              <th>{t("chart.time")}</th>
              {series.map((s) => (
                <th key={s.label}>{s.label}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => (
              <tr key={row.ts}>
                <td className="num">{clock(row.ts, true)}</td>
                {series.map((s) => (
                  <td key={s.label} className="num">
                    {format(s.values[row.index])}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </details>
    </section>
  );
}
