import { useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import uPlot from "uplot";
import "uplot/dist/uPlot.min.css";
import { clock } from "../format";

export interface ChartSeries {
  label: string;
  /** CSS custom property holding the series color, e.g. `--series-1`. */
  color: string;
  values: (number | null)[];
}

interface Props {
  title: string;
  subtitle: string;
  unit: string;
  digits: number;
  /** Timestamps in Unix milliseconds. */
  x: number[];
  series: ChartSeries[];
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

const FONT = "12px system-ui, sans-serif";

/** Room on the right for the longest end label, so it is never clipped. */
function labelRoom(labels: string[]): number {
  const context = document.createElement("canvas").getContext("2d");
  if (!context) return 72;
  context.font = FONT;
  return Math.ceil(Math.max(0, ...labels.map((l) => context.measureText(l).width))) + 16;
}

/** Tick labels as precise as the tick spacing needs, so no two read the same. */
function axisTime(seconds: number, spanS: number, stepS: number): string {
  const date = new Date(seconds * 1000);
  if (spanS > 86_400) {
    return date.toLocaleString([], { day: "2-digit", month: "2-digit", hour: "2-digit", minute: "2-digit" });
  }
  return date.toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    ...(stepS < 60 ? { second: "2-digit" } : {}),
  });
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
        ctx.font = `${12 * ratio}px system-ui, sans-serif`;
        ctx.textBaseline = "middle";
        for (const label of placed) ctx.fillText(label.text, label.x + 8 * ratio, label.y);
        ctx.restore();
      },
    },
  };
}

export function TimeChart({ title, subtitle, unit, digits, x, series, height = 190 }: Props) {
  const container = useRef<HTMLDivElement>(null);
  const plot = useRef<uPlot | null>(null);
  const dark = useDarkMode();
  const [hover, setHover] = useState<{ idx: number; left: number; top: number } | null>(null);
  const labels = useMemo(() => series.map((s) => s.label), [series]);
  const labelKey = labels.join("|");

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
    const options: uPlot.Options = {
      width: element.clientWidth,
      height,
      padding: [12, labelRoom(labels), 0, 0],
      legend: { show: false },
      cursor: {
        drag: { x: false, y: false, setScale: false },
        points: { size: 8, width: 2, stroke: cssVar("--surface-1") },
      },
      scales: { x: { time: true } },
      axes: [
        {
          ...axis,
          values: (u, splits) => {
            const span = (u.scales.x?.max ?? 0) - (u.scales.x?.min ?? 0);
            const step = splits.length > 1 ? (splits[1] ?? 0) - (splits[0] ?? 0) : span;
            return splits.map((s) => axisTime(s, span, step));
          },
        },
        {
          ...axis,
          ticks: { show: false },
          size: 52,
          values: (_u, ticks) => ticks.map((t) => t.toLocaleString(undefined, { maximumFractionDigits: 1 })),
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
      plugins: [endLabels(labels)],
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
  }, [dark, labelKey, height]);

  useEffect(() => {
    plot.current?.setData(data);
  }, [data]);

  const format = (v: number | null | undefined) =>
    v == null ? "—" : `${v.toLocaleString(undefined, { maximumFractionDigits: digits, minimumFractionDigits: digits })} ${unit}`;
  const hoveredTs = hover ? x[hover.idx] : undefined;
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
        {hover && hoveredTs !== undefined && (
          <div
            className="toast"
            style={{
              position: "absolute",
              pointerEvents: "none",
              left: Math.min(hover.left + 70, (container.current?.clientWidth ?? 400) - 170),
              top: Math.max(0, hover.top - 10),
              padding: "6px 10px",
              boxShadow: "none",
              borderLeftWidth: 1,
            }}
          >
            <div className="muted">{clock(hoveredTs, x.length > 0 && (x.at(-1) ?? 0) - (x[0] ?? 0) > 86_400_000)}</div>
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
        <summary>Data table</summary>
        <table>
          <thead>
            <tr>
              <th>Time</th>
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
