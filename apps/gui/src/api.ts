// Typed access to the Rust commands and events. Outside Tauri (a plain browser during
// frontend development) a demo backend answers instead, and the UI says so.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  CapabilitiesDto,
  CurvePointDto,
  DaemonStatus,
  EventDto,
  FanCurveDto,
  FanEstimateDto,
  FanScaleDto,
  ExperimentEndedPayload,
  GKeyDto,
  LimitsDto,
  ManualOutcome,
  OverridePayload,
  ProfileDto,
  ProfileSpecDto,
  SampleDto,
  SeriesDto,
  StateDto,
  SystemInfo,
  TrayLabels,
  UiError,
  WatchdogPayload,
} from "./bindings";
import { demo } from "./demo";

export const inTauri = "__TAURI_INTERNALS__" in window;

export class DaemonError extends Error {
  readonly kind: string;

  constructor(error: UiError) {
    super(error.message);
    this.kind = error.kind;
  }
}

function toError(error: unknown): DaemonError {
  if (typeof error === "object" && error !== null && "kind" in error && "message" in error) {
    return new DaemonError(error as UiError);
  }
  return new DaemonError({ kind: "Internal", message: String(error) });
}

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!inTauri) {
    return demo.call<T>(command, args ?? {});
  }
  try {
    return await invoke<T>(command, args);
  } catch (error) {
    throw toError(error);
  }
}

export const api = {
  daemonStatus: () => call<DaemonStatus>("daemon_status"),
  systemInfo: () => call<SystemInfo>("system_info"),
  getState: () => call<StateDto>("get_state"),
  getCapabilities: () => call<CapabilitiesDto>("get_capabilities"),
  getLimits: () => call<LimitsDto>("get_limits"),
  getFanEstimates: () => call<FanEstimateDto[]>("get_fan_estimates"),
  getFanScales: () => call<FanScaleDto[]>("get_fan_scales"),
  getFanCurves: () => call<FanCurveDto[]>("get_fan_curves"),
  /** Without points, the default curve comes back. */
  setFanCurve: (fan: number, sensor: string, points: CurvePointDto[]) => call<void>("set_fan_curve", { fan, sensor, points }),
  listProfiles: () => call<ProfileDto[]>("list_profiles"),
  applyProfile: (name: string) => call<void>("apply_profile", { name }),
  toggleGmode: () => call<void>("toggle_gmode"),
  restoreDefaults: () => call<void>("restore_defaults"),
  startExperiment: (spec: ProfileSpecDto, timeoutS: number) =>
    call<string>("start_experiment", { spec, timeoutS }),
  setManual: (spec: ProfileSpecDto, timeoutS: number) =>
    call<ManualOutcome>("set_manual", { spec, timeoutS }),
  tryProfile: (name: string, timeoutS: number) => call<string>("try_profile", { name, timeoutS }),
  confirmExperiment: (id: string) => call<void>("confirm_experiment", { id }),
  revertExperiment: (id: string) => call<void>("revert_experiment", { id }),
  saveProfile: (name: string, spec: ProfileSpecDto) => call<void>("save_profile", { name, spec }),
  deleteProfile: (name: string) => call<void>("delete_profile", { name }),
  setBootValidated: (name: string, value: boolean) =>
    call<void>("set_boot_validated", { name, value }),
  getRememberMode: () => call<boolean>("get_remember_mode"),
  setRememberMode: (value: boolean) => call<void>("set_remember_mode", { value }),
  getGKey: () => call<GKeyDto>("get_g_key"),
  setGKey: (value: boolean) => call<void>("set_g_key", { value }),
  recent: (seconds: number) => call<SampleDto[]>("recent", { seconds }),
  query: (metrics: string[], from: number, to: number, granularity: string) =>
    call<SeriesDto[]>("query", { metrics, from, to, granularity }),
  events: (since: number, limit: number) => call<EventDto[]>("events", { since, limit }),
  /** Resolves to whether the desktop has a tray to close into. */
  configureTray: (labels: TrayLabels, keepOpen: boolean) => call<boolean>("configure_tray", { labels, keepOpen }),
  installDaemonPackage: (path: string) => call<void>("install_daemon_package", { path }),
};

type Handler<T> = (payload: T) => void;

function subscribe<T>(event: string, handler: Handler<T>): () => void {
  if (!inTauri) {
    return demo.subscribe(event, handler as Handler<unknown>);
  }
  let active = true;
  let unlisten: (() => void) | undefined;
  void listen<T>(event, (e) => handler(e.payload)).then((stop) => {
    if (active) unlisten = stop;
    else stop();
  });
  return () => {
    active = false;
    unlisten?.();
  };
}

export const events = {
  daemon: (h: Handler<DaemonStatus>) => subscribe("ufo://daemon", h),
  sample: (h: Handler<SampleDto>) => subscribe("ufo://sample", h),
  state: (h: Handler<StateDto>) => subscribe("ufo://state", h),
  experimentEnded: (h: Handler<ExperimentEndedPayload>) => subscribe("ufo://experiment-ended", h),
  watchdog: (h: Handler<WatchdogPayload>) => subscribe("ufo://watchdog", h),
  override: (h: Handler<OverridePayload>) => subscribe("ufo://override", h),
};
