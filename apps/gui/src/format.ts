import type { ProfileSpecDto, SampleDto } from "./bindings";

export function watts(value: number | null | undefined): string {
  if (value == null) return "—";
  return Number.isInteger(value) ? `${value} W` : `${value.toFixed(1)} W`;
}

export function celsius(value: number | null | undefined): string {
  return value == null ? "—" : `${value.toFixed(1)} °C`;
}

export function rpm(value: number | null | undefined): string {
  return value == null ? "—" : `${Math.round(value).toLocaleString()} RPM`;
}

export function clock(tsMs: number, withDate = false): string {
  const date = new Date(tsMs);
  return withDate
    ? date.toLocaleString([], { dateStyle: "short", timeStyle: "medium" })
    : date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

export function value(sample: SampleDto | null, key: string): number | null {
  return sample?.values.find((v) => v.key === key)?.value ?? null;
}

export function describeSpec(spec: ProfileSpecDto): string {
  const parts: string[] = [];
  if (spec.thermal_profile) parts.push(`profile ${spec.thermal_profile}`);
  if (spec.cpu_limits) parts.push(`PL1 ${watts(spec.cpu_limits.pl1_w)} / PL2 ${watts(spec.cpu_limits.pl2_w)}`);
  if (spec.turbo != null) parts.push(`turbo ${spec.turbo ? "on" : "off"}`);
  for (const fan of spec.fan_boost) parts.push(`fan ${fan.fan} boost ${fan.boost}`);
  if (spec.gpu_power_limit_w != null) parts.push(`GPU ${watts(spec.gpu_power_limit_w)}`);
  if (spec.gpu_locked_clocks) {
    parts.push(`GPU clocks ${spec.gpu_locked_clocks.min_mhz}–${spec.gpu_locked_clocks.max_mhz} MHz`);
  }
  return parts.length ? parts.join(", ") : "no changes";
}

export const statusLabel: Record<string, string> = {
  draft: "Draft",
  confirmed: "Confirmed",
  boot_validated: "Restored at boot",
};

export function errorText(error: unknown): string {
  if (error instanceof Error && "kind" in error) {
    const kind = String((error as { kind: string }).kind);
    const hint: Record<string, string> = {
      ObserveOnly: "ufod is observe-only; see Diagnostics.",
      NotAuthorized: "Authorization was not granted.",
      DaemonMissing: "ufod is not running.",
    };
    return `${error.message}${hint[kind] ? ` — ${hint[kind]}` : ""}`;
  }
  return String(error);
}
