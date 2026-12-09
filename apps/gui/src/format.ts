import type { ProfileSpecDto, SampleDto } from "./bindings";
import { has, intlLocale, t } from "./i18n";

export function number(value: number, digits = 0): string {
  return value.toLocaleString(intlLocale(), { maximumFractionDigits: digits, minimumFractionDigits: digits });
}

export function watts(value: number | null | undefined): string {
  if (value == null) return "—";
  return `${number(value, Number.isInteger(value) ? 0 : 1)} W`;
}

export function celsius(value: number | null | undefined): string {
  return value == null ? "—" : `${number(value, 1)} °C`;
}

export function rpm(value: number | null | undefined): string {
  return value == null ? "—" : `${number(Math.round(value))} RPM`;
}

export function clock(tsMs: number, withDate = false): string {
  const date = new Date(tsMs);
  return withDate
    ? date.toLocaleString(intlLocale(), { dateStyle: "short", timeStyle: "medium" })
    : date.toLocaleTimeString(intlLocale(), { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

export function value(sample: SampleDto | null, key: string): number | null {
  return sample?.values.find((v) => v.key === key)?.value ?? null;
}

/** Raw fan boost (0–255) as the percentage shown to people, and back. */
export function boostPercent(raw: number): number {
  return Math.round((raw * 100) / 255);
}

export function boostRaw(percent: number): number {
  return Math.min(255, Math.round((percent * 255) / 100));
}

export function describeSpec(spec: ProfileSpecDto): string {
  const parts: string[] = [];
  if (spec.thermal_profile) parts.push(t("spec.profile", { profile: spec.thermal_profile }));
  if (spec.cpu_limits) parts.push(`PL1 ${watts(spec.cpu_limits.pl1_w)} / PL2 ${watts(spec.cpu_limits.pl2_w)}`);
  if (spec.turbo != null) parts.push(t("spec.turbo", { state: spec.turbo ? t("form.on") : t("form.off") }));
  for (const fan of spec.fan_boost) parts.push(t("spec.fan", { fan: fan.fan, pct: boostPercent(fan.boost) }));
  if (spec.gpu_power_limit_w != null) parts.push(t("spec.gpu", { watts: watts(spec.gpu_power_limit_w) }));
  if (spec.gpu_locked_clocks) {
    parts.push(t("spec.gpu_clocks", { min: spec.gpu_locked_clocks.min_mhz, max: spec.gpu_locked_clocks.max_mhz }));
  }
  return parts.length ? parts.join(", ") : t("spec.none");
}

export function statusLabel(status: string): string {
  const key = `status.${status}`;
  return has(key) ? t(key) : status;
}

export function reasonLabel(reason: string): string {
  const key = `reason.${reason}`;
  return has(key) ? t(key) : reason.replace("_", " ");
}

/** Daemon messages stay in English; a translated hint explains the kind of error. */
export function errorText(error: unknown): string {
  if (error instanceof Error && "kind" in error) {
    const key = `error.${String((error as { kind: string }).kind)}`;
    return has(key) ? `${t(key)} (${error.message})` : error.message;
  }
  return String(error);
}
