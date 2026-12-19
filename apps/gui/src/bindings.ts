// Generated from the Rust types by `UFO_UPDATE_BINDINGS=1 cargo test -p ufo-gui`.
// Do not edit.

export type RaplLimitsDto = { pl1_w: number, pl2_w: number | null, };

export type WattRangeDto = { min_w: number, max_w: number, };

export type FanBoostDto = { fan: number, boost: number, };

export type GpuStateDto = { runtime_suspended: boolean, power_limit_w: number | null, enforced_power_limit_w: number | null, };

export type AgentDto = { unit: string, 
/**
 * False when systemd has no such unit file; such a unit can never interfere.
 */
installed: boolean, 
/**
 * systemd `ActiveState` (`active`, `inactive`, …).
 */
active_state: string, 
/**
 * While active, this agent forces the daemon into observe-only mode.
 */
blocks_control: boolean, };

export type ActiveProfileDto = { 
/**
 * Empty for manual settings and confirmed ad-hoc experiments.
 */
name: string, custom: boolean, 
/**
 * Knobs ufo keeps applied.
 */
spec: ProfileSpecDto, };

export type ExperimentDto = { id: string, deadline_ms: number, 
/**
 * Profile being tried, if the experiment came from `TryProfile`.
 */
profile: string | null, spec: ProfileSpecDto, };

export type WatchdogDto = { armed: boolean, 
/**
 * Seconds left before new experiments and custom profiles are accepted again.
 */
cooldown_s: number, };

export type StateDto = { observe_only: boolean, observe_only_reasons: Array<string>, 
/**
 * Kernel name of the current platform profile.
 */
thermal_profile: string | null, 
/**
 * `ac`, `battery` or `unknown`.
 */
power_source: string, turbo: boolean | null, cpu_msr: RaplLimitsDto | null, cpu_mmio: RaplLimitsDto | null, cpu_effective: RaplLimitsDto | null, fan_boost: Array<FanBoostDto>, gpu: GpuStateDto | null, agents: Array<AgentDto>, 
/**
 * Settings ufo applied and maintains; `None` while the firmware is in charge.
 */
active_profile: ActiveProfileDto | null, experiment: ExperimentDto | null, watchdog: WatchdogDto, 
/**
 * Knobs that another agent keeps reverting; ufo stopped re-applying them.
 */
contended: Array<string>, };

export type FanInfoDto = { id: number, label: string | null, max_rpm: number | null, boost_writable: boolean, };

export type FanEstimateDto = { fan: number, 
/**
 * RPM at each 5 % of boost, from 0 to 100 %; `None` where nothing has been measured.
 */
rpm: Array<number | null>, };

export type FanScaleDto = { fan: number, 
/**
 * Raw boost from which the fan runs at full speed: 100 %.
 */
full_boost: number, 
/**
 * RPM at each 5 % of the scale, from 0 to 100 %; `None` where nothing has been measured.
 */
rpm: Array<number | null>, };

export type CurvePointDto = { temperature_c: number, boost_percent: number, };

export type FanCurveDto = { fan: number, 
/**
 * `cpu`, `gpu` or `hottest`.
 */
sensor: string, points: Array<CurvePointDto>, 
/**
 * The user has not changed it.
 */
is_default: boolean, };

export type GKeyDto = { 
/**
 * The user wants it to toggle G-Mode.
 */
enabled: boolean, 
/**
 * The internal keyboard has one.
 */
available: boolean, 
/**
 * Why ufod cannot listen to it; empty when all is well.
 */
problem: string, };

export type CpuPowerCapabilitiesDto = { msr: boolean, mmio: boolean, pl2: boolean, energy_counter: boolean, };

export type GpuCapabilitiesDto = { name: string, power_limit_range: WattRangeDto | null, default_power_limit_w: number | null, max_graphics_clock_mhz: number | null, supports_locked_clocks: boolean, };

export type CapabilitiesDto = { thermal_handler: string | null, 
/**
 * Kernel names of the profiles the handler offers.
 */
thermal_profiles: Array<string>, fans: Array<FanInfoDto>, cpu_power: CpuPowerCapabilitiesDto | null, turbo: boolean, gpu: GpuCapabilitiesDto | null, power_source: boolean, };

export type CpuLimitsDto = { pl1_w: number, pl2_w: number, };

export type ClockRangeDto = { min_mhz: number, max_mhz: number, };

export type ProfileSpecDto = { 
/**
 * Kernel name of a platform profile.
 */
thermal_profile: string | null, turbo: boolean | null, cpu_limits: CpuLimitsDto | null, gpu_power_limit_w: number | null, gpu_locked_clocks: ClockRangeDto | null, fan_boost: Array<FanBoostDto>, };

export type ProfileDto = { name: string, 
/**
 * `draft`, `confirmed` or `boot_validated`.
 */
status: string, 
/**
 * Built-in firmware profiles cannot be edited or deleted.
 */
builtin: boolean, spec: ProfileSpecDto, };

export type LimitsDto = { cpu_pl1: WattRangeDto | null, cpu_pl2_max_w: number | null, 
/**
 * Why CPU limits cannot be changed, when the ranges are absent.
 */
cpu_unavailable: string | null, gpu_power: WattRangeDto | null, gpu_clock_floor_mhz: number, gpu_clock_max_mhz: number | null, fan_min_boost: number, fan_boost_requires_custom: boolean, experiment_default_timeout_s: number, experiment_max_timeout_s: number, 
/**
 * Thermal watchdog thresholds, in °C.
 */
cpu_critical_c: number, gpu_critical_c: number, };

export type MetricValueDto = { key: string, value: number, };

export type SampleDto = { ts_ms: number, values: Array<MetricValueDto>, profile: string, power_source: string, };

export type MetricDto = { key: string, unit: string, };

export type PointDto = { ts_ms: number, avg: number, min: number, max: number, count: number, };

export type SeriesDto = { key: string, unit: string, granularity: string, points: Array<PointDto>, };

export type EventDto = { ts_ms: number, kind: string, detail: string, };

export type UiError = { kind: string, message: string, };

export type DaemonStatus = { available: boolean, 
/**
 * `system`, or `session` for a development daemon.
 */
bus: string, error: string | null, };

export type ManualOutcome = { 
/**
 * `direct`, `experiment` or `released`.
 */
mode: string, 
/**
 * Id of the experiment when `mode` is `experiment`, otherwise empty.
 */
experiment_id: string, };

export type ExperimentEndedPayload = { id: string, outcome: string, reason: string, };

export type WatchdogPayload = { sensor: string, temp_mc: number, sustained_s: number, };

export type OverridePayload = { knob: string, expected: string, observed: string, agent: string, };

export type PackageFormat = "rpm" | "deb";

export type SystemInfo = { distribution: string, package_format: PackageFormat | null, 
/**
 * Running from an AppImage, which cannot install the daemon by itself.
 */
appimage: boolean, webkit_workaround: boolean, 
/**
 * Interface language from the system locale: `pt-BR` or `en`.
 */
language: string, };

export type TrayLabels = { tooltip: string, open: string, quit: string, manual: string, 
/**
 * Shown the first time the window closes into the tray.
 */
hint: string, failed: string, 
/**
 * With `{sensor}`, `{temp}` and `{seconds}`.
 */
watchdog: string, 
/**
 * With `{sensor}`.
 */
watchdog_sensor: string, };
