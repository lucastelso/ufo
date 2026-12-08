//! D-Bus proxies for the ufo daemon and for systemd.

use ufo_core::dbus::{
    CapabilitiesDto, EventDto, LimitsDto, MetricDto, MetricValueDto, ProfileDto, ProfileSpecDto,
    SampleDto, SeriesDto, StateDto,
};
use zbus::OwnedObjectPath;

#[zbus::proxy(
    interface = "io.github.lucastelso.Ufo1.Manager",
    default_service = "io.github.lucastelso.Ufo1",
    default_path = "/io/github/lucastelso/Ufo1"
)]
pub trait Manager {
    fn get_state(&self) -> zbus::Result<StateDto>;
    fn get_capabilities(&self) -> zbus::Result<CapabilitiesDto>;
    fn get_limits(&self) -> zbus::Result<LimitsDto>;
    fn list_profiles(&self) -> zbus::Result<Vec<ProfileDto>>;
    fn apply_profile(&self, name: &str) -> zbus::Result<()>;
    #[zbus(name = "ToggleGMode")]
    fn toggle_gmode(&self) -> zbus::Result<()>;
    fn restore_firmware_defaults(&self) -> zbus::Result<()>;
    fn start_experiment(&self, spec: &ProfileSpecDto, timeout_s: u32) -> zbus::Result<String>;
    fn try_profile(&self, name: &str, timeout_s: u32) -> zbus::Result<String>;
    fn confirm_experiment(&self, id: &str) -> zbus::Result<()>;
    fn revert_experiment(&self, id: &str) -> zbus::Result<()>;
    fn save_profile(&self, name: &str, spec: &ProfileSpecDto) -> zbus::Result<()>;
    fn delete_profile(&self, name: &str) -> zbus::Result<()>;
    fn set_boot_validated(&self, name: &str, value: bool) -> zbus::Result<()>;

    #[zbus(signal)]
    fn experiment_ended(&self, id: String, outcome: String, reason: String) -> zbus::Result<()>;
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

#[zbus::proxy(
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1"
)]
pub trait SystemdManager {
    fn get_unit(&self, name: &str) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "org.freedesktop.systemd1.Unit",
    default_service = "org.freedesktop.systemd1"
)]
pub trait SystemdUnit {
    #[zbus(property)]
    fn active_state(&self) -> zbus::Result<String>;
}
