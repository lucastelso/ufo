// Synthetic backend used only outside Tauri, so the interface can be developed in a plain
// browser. Every screen shows a "demo data" banner in this mode; nothing here reaches ufod.

import type {
  CapabilitiesDto, CurvePointDto, FanCurveDto,
  LimitsDto,
  ProfileDto,
  ProfileSpecDto,
  SampleDto,
  SeriesDto,
  StateDto,
} from "./bindings";

type Handler = (payload: unknown) => void;

const listeners = new Map<string, Set<Handler>>();
let profile = "performance";
let manual: ProfileSpecDto | null = {
  thermal_profile: "custom",
  turbo: null,
  cpu_limits: { pl1_w: 45, pl2_w: 65 },
  gpu_power_limit_w: null,
  gpu_locked_clocks: null,
  fan_boost: [
    { fan: 1, boost: 64 },
    { fan: 2, boost: 38 },
  ],
};
let remember = false;
let gKey = true;
const DEFAULT_CURVES: FanCurveDto[] = [
  { fan: 1, sensor: "cpu", points: curve([60, 0], [70, 10], [80, 25], [87, 40], [90, 100]), is_default: true },
  { fan: 2, sensor: "gpu", points: curve([50, 0], [60, 10], [70, 25], [77, 40], [81, 100]), is_default: true },
];
let curves = DEFAULT_CURVES;

function curve(...points: [number, number][]): CurvePointDto[] {
  return points.map(([temperature_c, boost_percent]) => ({ temperature_c, boost_percent }));
}

function emit(event: string, payload: unknown): void {
  for (const handler of listeners.get(event) ?? []) handler(payload);
}

function isEmpty(spec: ProfileSpecDto): boolean {
  return (
    spec.thermal_profile == null &&
    spec.turbo == null &&
    spec.cpu_limits == null &&
    spec.gpu_power_limit_w == null &&
    spec.gpu_locked_clocks == null &&
    spec.fan_boost.length === 0
  );
}

function wave(t: number, base: number, amplitude: number, period: number): number {
  return base + amplitude * Math.sin((t / period) * 2 * Math.PI) + (Math.random() - 0.5) * amplitude * 0.3;
}

/** Estimated speed at each 5 % of the kernel's range: full speed from 40 %, like the G15 5530. */
const FAN_SPEEDS = Array.from({ length: 21 }, (_, i) => Math.min(5000, 2300 + 340 * i));
/** The same fan in its own scale, which ends where it reaches full speed (a raw boost of 100). */
const SCALE_SPEEDS = Array.from({ length: 21 }, (_, i) => 2300 + 135 * i);

function fanSpeed(fan: number, t: number): number {
  const raw = manual?.fan_boost.find((f) => f.fan === fan)?.boost;
  const speed = manual ? SCALE_SPEEDS[Math.min(20, Math.round((raw ?? 0) / 5))] : 5000;
  return Math.round(wave(t, speed ?? 5000, 25, 40 + fan * 7));
}

function sample(ts: number): SampleDto {
  const t = ts / 1000;
  const values = [
    ["cpu.temp", wave(t, 68, 9, 240)],
    ["gpu.temp", wave(t, 52, 4, 400)],
    ["cpu.power", wave(t, 24, 10, 180)],
    ["gpu.power", wave(t, 11, 4, 300)],
    ["fan.1.rpm", fanSpeed(1, t)],
    ["fan.2.rpm", fanSpeed(2, t)],
  ].map(([key, value]) => ({ key: key as string, value: Math.round((value as number) * 10) / 10 }));
  values.push({ key: "fan.1.pct", value: Math.min(100, Math.round(((values[4]?.value ?? 0) / 4800) * 100)) });
  values.push({ key: "fan.2.pct", value: Math.min(100, Math.round(((values[5]?.value ?? 0) / 4800) * 100)) });
  return { ts_ms: ts, values, profile, power_source: "ac" };
}

const state = (): StateDto => ({
  observe_only: false,
  observe_only_reasons: [],
  thermal_profile: manual?.thermal_profile ?? profile,
  power_source: "ac",
  turbo: true,
  cpu_msr: manual?.cpu_limits ? { pl1_w: manual.cpu_limits.pl1_w, pl2_w: manual.cpu_limits.pl2_w } : { pl1_w: 60, pl2_w: 80 },
  cpu_mmio: { pl1_w: 116, pl2_w: 116 },
  cpu_effective: manual?.cpu_limits ? { pl1_w: manual.cpu_limits.pl1_w, pl2_w: manual.cpu_limits.pl2_w } : { pl1_w: 60, pl2_w: 80 },
  fan_boost: [1, 2].map((fan) => ({ fan, boost: manual?.fan_boost.find((f) => f.fan === fan)?.boost ?? 100 })),
  gpu: { runtime_suspended: false, power_limit_w: null, enforced_power_limit_w: 85 },
  agents: [
    { unit: "thermald.service", installed: true, active_state: "active", blocks_control: false },
    { unit: "tuned-ppd.service", installed: true, active_state: "active", blocks_control: false },
    { unit: "power-profiles-daemon.service", installed: false, active_state: "inactive", blocks_control: false },
  ],
  active_profile: manual
    ? { name: "", custom: true, spec: manual }
    : {
        name: profile,
        custom: false,
        spec: { thermal_profile: profile, turbo: null, cpu_limits: null, gpu_power_limit_w: null, gpu_locked_clocks: null, fan_boost: [] },
      },
  experiment: null,
  watchdog: { armed: false, cooldown_s: 0 },
  contended: [],
});

const capabilities: CapabilitiesDto = {
  thermal_handler: "alienware-wmi",
  thermal_profiles: ["low-power", "quiet", "balanced", "balanced-performance", "performance", "custom"],
  fans: [
    { id: 1, label: "CPU Fan", max_rpm: 4800, boost_writable: true },
    { id: 2, label: "GPU Fan", max_rpm: 4800, boost_writable: true },
  ],
  cpu_power: { msr: true, mmio: true, pl2: true, energy_counter: true },
  turbo: true,
  gpu: {
    name: "NVIDIA GeForce RTX 3050 6GB Laptop GPU (demo)",
    power_limit_range: { min_w: 1, max_w: 95 },
    default_power_limit_w: 80,
    max_graphics_clock_mhz: 2100,
    supports_locked_clocks: true,
  },
  power_source: true,
};

const limits: LimitsDto = {
  cpu_pl1: { min_w: 15, max_w: 60 },
  cpu_pl2_max_w: 80,
  cpu_unavailable: null,
  gpu_power: { min_w: 35, max_w: 95 },
  gpu_clock_floor_mhz: 600,
  gpu_clock_max_mhz: 2100,
  fan_min_boost: 0,
  fan_boost_requires_custom: true,
  experiment_default_timeout_s: 30,
  experiment_max_timeout_s: 300,
  cpu_critical_c: 95,
  gpu_critical_c: 86,
};

const builtin = (name: string): ProfileDto => ({
  name,
  status: "boot_validated",
  builtin: true,
  spec: { thermal_profile: name, turbo: null, cpu_limits: null, gpu_power_limit_w: null, gpu_locked_clocks: null, fan_boost: [] },
});

function series(metrics: string[], from: number, to: number, granularity: string): SeriesDto[] {
  const step = { raw: 1000, "1m": 60_000, "5m": 300_000, "15m": 900_000, "1h": 3_600_000 }[granularity] ?? 60_000;
  return metrics.map((key) => {
    const points = [];
    for (let ts = from - (from % step); ts < to; ts += step) {
      const value = sample(ts).values.find((v) => v.key === key)?.value ?? 0;
      points.push({ ts_ms: ts, avg: value, min: value * 0.92, max: value * 1.08, count: step / 1000 });
    }
    return { key, unit: "", granularity, points };
  });
}

export const demo = {
  async call<T>(command: string, args: Record<string, unknown>): Promise<T> {
    const answers: Record<string, () => unknown> = {
      daemon_status: () => ({ available: true, bus: "demo", error: null }),
      system_info: () => ({
        distribution: "demo",
        package_format: "rpm",
        appimage: false,
        webkit_workaround: false,
        language: navigator.language.toLowerCase().startsWith("pt") ? "pt-BR" : "en",
      }),
      get_state: state,
      get_capabilities: () => capabilities,
      get_limits: () => limits,
      get_fan_estimates: () =>
        [1, 2].map((fan) => ({ fan, rpm: FAN_SPEEDS })),
      get_fan_scales: () => [1, 2].map((fan) => ({ fan, full_boost: 100, rpm: SCALE_SPEEDS })),
      get_fan_curves: () => curves,
      set_fan_curve: () => {
        const points = args.points as CurvePointDto[];
        curves = curves.map((c, i) =>
          c.fan !== args.fan ? c : points.length > 0 ? { ...c, sensor: String(args.sensor), points, is_default: false } : DEFAULT_CURVES[i]!,
        );
      },
      list_profiles: () => ["quiet", "balanced", "performance"].map(builtin),
      apply_profile: () => {
        profile = String(args.name);
        manual = null;
        emit("ufo://state", state());
      },
      set_manual: () => {
        const spec = args.spec as ProfileSpecDto;
        manual = isEmpty(spec) ? null : spec;
        emit("ufo://state", state());
        return { mode: manual ? "direct" : "released", experiment_id: "" };
      },
      restore_defaults: () => {
        manual = null;
        profile = "performance";
        emit("ufo://state", state());
      },
      save_profile: () => undefined,
      get_remember_mode: () => remember,
      configure_tray: () => true,
      set_remember_mode: () => {
        remember = Boolean(args.value);
      },
      get_g_key: () => ({ enabled: gKey, available: true, problem: "" }),
      set_g_key: () => {
        gKey = Boolean(args.value);
      },
      toggle_gmode: () => {
        profile = profile === "performance" ? "balanced" : "performance";
        manual = null;
        emit("ufo://state", state());
      },
      recent: () => {
        const now = Date.now();
        const seconds = Number(args.seconds);
        return Array.from({ length: seconds }, (_, i) => sample(now - (seconds - i) * 1000));
      },
      query: () => series(args.metrics as string[], Number(args.from), Number(args.to), String(args.granularity)),
      events: () => [
        { ts_ms: Date.now() - 600_000, kind: "daemon_started", detail: "ufod (demo)" },
        { ts_ms: Date.now() - 300_000, kind: "thermal_profile_changed", detail: "balanced → performance" },
        { ts_ms: Date.now() - 60_000, kind: "profile_applied", detail: "manual settings: profile custom, fan 1 boost 128" },
      ],
    };
    const answer = answers[command];
    if (!answer) throw new Error(`${command} is not available in demo mode`);
    return answer() as T;
  },

  subscribe(event: string, handler: Handler): () => void {
    let set = listeners.get(event);
    if (!set) {
      set = new Set();
      listeners.set(event, set);
    }
    set.add(handler);
    return () => set?.delete(handler);
  },
};

setInterval(() => {
  for (const handler of listeners.get("ufo://sample") ?? []) handler(sample(Date.now()));
}, 1000);
