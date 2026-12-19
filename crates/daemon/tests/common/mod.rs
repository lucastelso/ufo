//! Test harness shared by the integration test crates; each crate uses a subset of it.
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use ufo_core::boot::STARTUP_HOLD;
use ufo_core::dbus::{
    CapabilitiesDto, CurvePointDto, EventDto, FanCurveDto, FanEstimateDto, FanScaleDto, GKeyDto,
    LimitsDto, MetricDto, MetricValueDto, ProfileDto, ProfileSpecDto, SampleDto, SeriesDto,
    StateDto,
};
use ufo_core::safety::SafetyPolicy;
use ufo_daemon::actor::HardwareHandle;
use ufo_daemon::agents::{AgentDetector, AgentStatus};
use ufo_daemon::authz::{Action, Authorizer};
use ufo_daemon::control::ControlConfig;
use ufo_daemon::persist::StateFiles;
use ufo_daemon::status::Status;
use ufo_daemon::{Daemon, DaemonConfig, Services};
use ufo_hal::mock::MockHal;
use ufo_telemetry::{Store, Telemetry};
use zbus::connection::Builder;
use zbus::{Connection, Guid};

pub const BOOT_A: &str = "4f1c2b4e-0000-4000-8000-00000000000a";
pub const BOOT_B: &str = "4f1c2b4e-0000-4000-8000-00000000000b";
pub const BOOT_C: &str = "4f1c2b4e-0000-4000-8000-00000000000c";

#[zbus::proxy(
    interface = "io.github.lucastelso.Ufo1.Manager",
    default_service = "io.github.lucastelso.Ufo1",
    default_path = "/io/github/lucastelso/Ufo1"
)]
pub trait Manager {
    fn get_state(&self) -> zbus::Result<StateDto>;
    fn get_capabilities(&self) -> zbus::Result<CapabilitiesDto>;
    fn list_profiles(&self) -> zbus::Result<Vec<ProfileDto>>;
    fn get_limits(&self) -> zbus::Result<LimitsDto>;
    fn get_fan_estimates(&self) -> zbus::Result<Vec<FanEstimateDto>>;
    fn get_fan_scales(&self) -> zbus::Result<Vec<FanScaleDto>>;
    fn get_fan_curves(&self) -> zbus::Result<Vec<FanCurveDto>>;
    fn set_fan_curve(&self, fan: u8, sensor: &str, points: &[CurvePointDto]) -> zbus::Result<()>;
    fn apply_profile(&self, name: &str) -> zbus::Result<()>;
    #[zbus(name = "ToggleGMode")]
    fn toggle_gmode(&self) -> zbus::Result<()>;
    fn restore_firmware_defaults(&self) -> zbus::Result<()>;
    fn start_experiment(&self, spec: &ProfileSpecDto, timeout_s: u32) -> zbus::Result<String>;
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

pub struct Options {
    pub agents: Vec<AgentStatus>,
    /// Actions polkit would grant; every action by default.
    pub granted: BTreeSet<Action>,
    pub policy: SafetyPolicy,
    pub boot_id: &'static str,
    pub startup_hold: Duration,
    pub config: DaemonConfig,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            agents: Vec::new(),
            granted: [
                Action::ApplyProfile,
                Action::Tune,
                Action::Experiment,
                Action::ManageProfiles,
            ]
            .into_iter()
            .collect(),
            policy: SafetyPolicy::default(),
            boot_id: BOOT_A,
            startup_hold: STARTUP_HOLD,
            config: DaemonConfig::default(),
        }
    }
}

pub struct Harness {
    pub mock: MockHal,
    pub daemon: Daemon,
    pub client: Connection,
}

impl Harness {
    pub async fn manager(&self) -> ManagerProxy<'static> {
        ManagerProxy::new(&self.client).await.unwrap()
    }

    pub async fn telemetry(&self) -> TelemetryProxy<'static> {
        TelemetryProxy::new(&self.client).await.unwrap()
    }

    pub async fn events(&self) -> Vec<String> {
        self.telemetry()
            .await
            .events(0, 1000)
            .await
            .unwrap()
            .into_iter()
            .map(|e| format!("{}: {}", e.kind, e.detail))
            .collect()
    }
}

pub fn awccd(state: &str) -> AgentStatus {
    AgentStatus {
        unit: "awccd.service".to_owned(),
        installed: true,
        active_state: state.to_owned(),
        blocks_control: true,
    }
}

/// Starts a daemon on `mock` with its state in `state_dir`; call again with another boot id
/// to simulate a restart or a reboot.
pub async fn start(mock: &MockHal, state_dir: &Path, options: Options) -> Harness {
    let (server_socket, client_socket) = UnixStream::pair().unwrap();
    let guid = Guid::generate();
    let (server, client) = tokio::join!(
        async {
            Builder::unix_stream(server_socket)
                .server(guid)
                .p2p()
                .build()
                .await
        },
        async { Builder::unix_stream(client_socket).p2p().build().await },
    );
    let services = Services {
        hardware: HardwareHandle::spawn(mock.hardware()).unwrap(),
        telemetry: Telemetry::new(Store::open_in_memory().unwrap()),
        detector: AgentDetector::Fixed(Ok(options.agents)),
        authorizer: Authorizer::Fixed(options.granted),
        status: Status::new(false, None, true),
        control: ControlConfig {
            policy: options.policy,
            boot_id: options.boot_id.to_owned(),
            bios_version: Some("1.36.0".to_owned()),
            model: Some("Dell Inc. Dell G15 5530".to_owned()),
            files: StateFiles::new(state_dir),
            settle: Duration::ZERO,
            startup_hold: options.startup_hold,
        },
    };
    let daemon = Daemon::start(server.unwrap(), services, options.config)
        .await
        .unwrap();
    Harness {
        mock: mock.clone(),
        daemon,
        client: client.unwrap(),
    }
}

/// Name of the D-Bus error returned by a call.
pub fn error_name<T: std::fmt::Debug>(result: zbus::Result<T>) -> String {
    match result {
        Err(zbus::Error::MethodError(name, _, _)) => name.to_string(),
        other => panic!("expected a D-Bus error, got {other:?}"),
    }
}

pub async fn next<S: futures_util::Stream + Unpin>(stream: &mut S) -> S::Item {
    use futures_util::StreamExt;
    tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("signal not received in time")
        .unwrap()
}
