//! Client proxies for the daemon's interfaces and readable messages for its errors.

use zbus::Error;

use super::{
    CapabilitiesDto, CurvePointDto, ERROR_PREFIX, EventDto, FanCurveDto, FanEstimateDto,
    FanScaleDto, GKeyDto, LimitsDto, MetricDto, MetricValueDto, ProfileDto, ProfileSpecDto,
    SampleDto, SeriesDto, StateDto,
};

#[zbus::proxy(
    interface = "io.github.lucastelso.Ufo1.Manager",
    default_service = "io.github.lucastelso.Ufo1",
    default_path = "/io/github/lucastelso/Ufo1"
)]
pub trait Manager {
    fn get_state(&self) -> zbus::Result<StateDto>;
    fn get_capabilities(&self) -> zbus::Result<CapabilitiesDto>;
    fn get_limits(&self) -> zbus::Result<LimitsDto>;
    fn get_fan_estimates(&self) -> zbus::Result<Vec<FanEstimateDto>>;
    fn get_fan_scales(&self) -> zbus::Result<Vec<FanScaleDto>>;
    fn get_fan_curves(&self) -> zbus::Result<Vec<FanCurveDto>>;
    fn set_fan_curve(&self, fan: u8, sensor: &str, points: &[CurvePointDto]) -> zbus::Result<()>;
    fn list_profiles(&self) -> zbus::Result<Vec<ProfileDto>>;
    fn apply_profile(&self, name: &str) -> zbus::Result<()>;
    #[zbus(name = "ToggleGMode")]
    fn toggle_gmode(&self) -> zbus::Result<()>;
    fn restore_firmware_defaults(&self) -> zbus::Result<()>;
    fn start_experiment(&self, spec: &ProfileSpecDto, timeout_s: u32) -> zbus::Result<String>;
    /// Returns `(mode, experiment_id)`; mode is `direct`, `experiment` or `released`.
    fn set_manual(&self, spec: &ProfileSpecDto, timeout_s: u32) -> zbus::Result<(String, String)>;
    fn try_profile(&self, name: &str, timeout_s: u32) -> zbus::Result<String>;
    fn confirm_experiment(&self, id: &str) -> zbus::Result<()>;
    fn revert_experiment(&self, id: &str) -> zbus::Result<()>;
    fn save_profile(&self, name: &str, spec: &ProfileSpecDto) -> zbus::Result<()>;
    fn delete_profile(&self, name: &str) -> zbus::Result<()>;
    fn set_boot_validated(&self, name: &str, value: bool) -> zbus::Result<()>;
    fn get_remember_mode(&self) -> zbus::Result<bool>;
    fn set_remember_mode(&self, value: bool) -> zbus::Result<()>;
    #[zbus(name = "GetGKey")]
    fn get_g_key(&self) -> zbus::Result<GKeyDto>;
    #[zbus(name = "SetGKey")]
    fn set_g_key(&self, value: bool) -> zbus::Result<()>;

    #[zbus(signal)]
    fn state_changed(&self, state: StateDto) -> zbus::Result<()>;
    #[zbus(signal)]
    fn experiment_started(&self, id: String, deadline_ms: i64) -> zbus::Result<()>;
    #[zbus(signal)]
    fn experiment_ended(&self, id: String, outcome: String, reason: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn watchdog_tripped(&self, sensor: String, temp_mc: i32, sustained_s: u32) -> zbus::Result<()>;
    #[zbus(signal)]
    fn external_override(
        &self,
        knob: String,
        expected: String,
        observed: String,
        agent: String,
    ) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "io.github.lucastelso.Ufo1.Telemetry",
    default_service = "io.github.lucastelso.Ufo1",
    default_path = "/io/github/lucastelso/Ufo1"
)]
pub trait Telemetry {
    fn recent(&self, seconds: u32) -> zbus::Result<Vec<SampleDto>>;
    fn query(
        &self,
        metrics: &[&str],
        from: i64,
        to: i64,
        granularity: &str,
    ) -> zbus::Result<Vec<SeriesDto>>;
    fn events(&self, since: i64, limit: u32) -> zbus::Result<Vec<EventDto>>;
    fn list_metrics(&self) -> zbus::Result<Vec<MetricDto>>;

    #[zbus(signal)]
    fn sample(
        &self,
        ts_ms: i64,
        values: Vec<MetricValueDto>,
        profile: String,
        power_source: String,
    ) -> zbus::Result<()>;
}

/// The daemon's error kind (`ObserveOnly`, `SafetyViolation`, …) and message, or `None` for
/// errors that did not come from the daemon.
pub fn daemon_error(error: &Error) -> Option<(String, String)> {
    match error {
        Error::MethodError(name, message, _) => {
            let kind = name
                .as_str()
                .strip_prefix(ERROR_PREFIX)?
                .trim_start_matches('.')
                .to_owned();
            Some((kind, message.clone().unwrap_or_default()))
        }
        _ => None,
    }
}

/// True when no daemon owns the bus name.
pub fn is_daemon_missing(error: &Error) -> bool {
    matches!(
        error,
        Error::FDO(fdo) if matches!(
            **fdo,
            zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_)
        )
    )
}
