//! The whole daemon against the mock HAL, an in-memory telemetry store and a peer-to-peer
//! D-Bus connection: no system bus, no root and no hardware needed.
#![cfg(test)]

use std::os::unix::net::UnixStream;
use std::time::Duration;

use tokio::sync::oneshot;
use ufo_core::dbus::{
    CapabilitiesDto, EventDto, MetricDto, MetricValueDto, SampleDto, SeriesDto, StateDto,
};
use ufo_core::power::PowerSource;
use ufo_core::thermal::ThermalProfile;
use ufo_daemon::actor::HardwareHandle;
use ufo_daemon::agents::{AgentDetector, AgentStatus};
use ufo_daemon::status::Status;
use ufo_daemon::{Daemon, DaemonConfig};
use ufo_hal::mock::MockHal;
use ufo_telemetry::{Store, Telemetry};
use zbus::connection::Builder;
use zbus::{Connection, Guid};

#[zbus::proxy(
    interface = "io.github.lucastelso.Ufo1.Manager",
    default_service = "io.github.lucastelso.Ufo1",
    default_path = "/io/github/lucastelso/Ufo1"
)]
trait Manager {
    fn get_state(&self) -> zbus::Result<StateDto>;
    fn get_capabilities(&self) -> zbus::Result<CapabilitiesDto>;
    #[zbus(signal)]
    fn state_changed(&self, state: StateDto) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "io.github.lucastelso.Ufo1.Telemetry",
    default_service = "io.github.lucastelso.Ufo1",
    default_path = "/io/github/lucastelso/Ufo1"
)]
trait Telemetry {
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

fn awccd(state: &str) -> AgentStatus {
    AgentStatus {
        unit: "awccd.service".to_owned(),
        active_state: state.to_owned(),
        blocks_control: true,
    }
}

struct Harness {
    mock: MockHal,
    daemon: Daemon,
    client: Connection,
}

async fn harness(agents: Vec<AgentStatus>, config: DaemonConfig) -> Harness {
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
    let (server, client) = (server.unwrap(), client.unwrap());

    let mock = MockHal::g15_5530();
    let daemon = Daemon::start(
        server,
        HardwareHandle::spawn(mock.hardware()).unwrap(),
        Telemetry::new(Store::open_in_memory().unwrap()),
        AgentDetector::Fixed(Ok(agents)),
        Status::new(false, None, true),
        config,
    )
    .await
    .unwrap();
    Harness {
        mock,
        daemon,
        client,
    }
}

#[tokio::test]
async fn state_reports_hardware_and_observe_only_reasons() {
    let h = harness(vec![awccd("active")], DaemonConfig::default()).await;
    h.daemon.sample_once().await.unwrap();
    let manager = ManagerProxy::new(&h.client).await.unwrap();

    let state = manager.get_state().await.unwrap();
    assert!(state.observe_only);
    assert_eq!(state.observe_only_reasons, vec!["awccd.service is active"]);
    assert_eq!(state.thermal_profile.as_deref(), Some("performance"));
    assert_eq!(state.power_source, "ac");
    assert_eq!(state.turbo, Some(true));
    let effective = state.cpu_effective.unwrap();
    assert_eq!((effective.pl1_w, effective.pl2_w), (60.0, Some(80.0)));
    assert_eq!(state.fan_boost.len(), 2);
    assert_eq!(state.gpu.unwrap().enforced_power_limit_w, Some(85.0));
    assert_eq!(state.agents.len(), 1);

    let caps = manager.get_capabilities().await.unwrap();
    assert_eq!(caps.thermal_handler.as_deref(), Some("alienware-wmi"));
    assert_eq!(caps.thermal_profiles.len(), 6);
    assert_eq!(caps.fans.len(), 2);
    assert_eq!(
        caps.gpu.unwrap().name,
        "NVIDIA GeForce RTX 3050 6GB Laptop GPU"
    );
}

#[tokio::test]
async fn control_is_allowed_without_blocking_agents() {
    let h = harness(vec![awccd("inactive")], DaemonConfig::default()).await;
    let state = ManagerProxy::new(&h.client)
        .await
        .unwrap()
        .get_state()
        .await
        .unwrap();
    assert!(!state.observe_only, "{:?}", state.observe_only_reasons);
}

#[tokio::test]
async fn samples_are_streamed_buffered_and_stored() {
    let h = harness(vec![], DaemonConfig::default()).await;
    let telemetry = TelemetryProxy::new(&h.client).await.unwrap();
    let mut samples = telemetry.receive_sample().await.unwrap();

    h.daemon.sample_once().await.unwrap();
    let signal = tokio::time::timeout(Duration::from_secs(5), futures_next(&mut samples))
        .await
        .unwrap();
    let args = signal.args().unwrap();
    let keys: Vec<&str> = args.values.iter().map(|v| v.key.as_str()).collect();
    assert!(
        keys.contains(&"cpu.temp") && keys.contains(&"fan.2.rpm"),
        "{keys:?}"
    );
    assert_eq!(
        (args.profile.as_str(), args.power_source.as_str()),
        ("performance", "ac")
    );

    // Raw samples are keyed by millisecond; production samples are a second apart.
    tokio::time::sleep(Duration::from_millis(5)).await;
    h.daemon.sample_once().await.unwrap();
    let recent = telemetry.recent(60).await.unwrap();
    assert_eq!(recent.len(), 2);

    assert!(h.daemon.flush().await.unwrap() > 0);
    let metrics = telemetry.list_metrics().await.unwrap();
    assert!(
        metrics
            .iter()
            .any(|m| m.key == "gpu.power" && m.unit == "watts")
    );
    let to = recent[1].ts_ms + 1;
    let series = telemetry.query(&["cpu.temp"], 0, to, "raw").await.unwrap();
    assert_eq!(series[0].points.len(), 2);
    assert_eq!(series[0].points[0].avg, 56.0);
}

#[tokio::test]
async fn invalid_queries_get_typed_errors() {
    let h = harness(vec![], DaemonConfig::default()).await;
    h.daemon.sample_once().await.unwrap();
    h.daemon.flush().await.unwrap();
    let telemetry = TelemetryProxy::new(&h.client).await.unwrap();
    let error_name = |result: zbus::Result<Vec<SeriesDto>>| match result {
        Err(zbus::Error::MethodError(name, _, _)) => name.to_string(),
        other => panic!("expected a method error, got {other:?}"),
    };
    assert_eq!(
        error_name(telemetry.query(&["cpu.temp"], 0, 10, "2m").await),
        "io.github.lucastelso.Ufo1.Error.InvalidArgs"
    );
    assert_eq!(
        error_name(telemetry.query(&["Bad Key"], 0, 10, "raw").await),
        "io.github.lucastelso.Ufo1.Error.InvalidArgs"
    );
    assert_eq!(
        error_name(telemetry.query(&["cpu.temp"], 10, 0, "raw").await),
        "io.github.lucastelso.Ufo1.Error.InvalidArgs"
    );
    assert_eq!(
        error_name(telemetry.query(&["gpu.clock"], 0, 10, "raw").await),
        "io.github.lucastelso.Ufo1.Error.NotFound"
    );
}

#[tokio::test]
async fn observed_changes_become_events_and_state_signals() {
    let h = harness(vec![], DaemonConfig::default()).await;
    let manager = ManagerProxy::new(&h.client).await.unwrap();
    let telemetry = TelemetryProxy::new(&h.client).await.unwrap();
    h.daemon.sample_once().await.unwrap();
    let mut changes = manager.receive_state_changed().await.unwrap();

    h.mock.with_state(|s| {
        s.thermal_profile = ThermalProfile::Balanced;
        s.power_source = PowerSource::Battery;
    });
    h.daemon.sample_once().await.unwrap();

    let signal = tokio::time::timeout(Duration::from_secs(5), futures_next(&mut changes))
        .await
        .unwrap();
    let state = signal.args().unwrap().state;
    assert_eq!(state.thermal_profile.as_deref(), Some("balanced"));
    assert_eq!(state.power_source, "battery");

    let kinds: Vec<String> = telemetry
        .events(0, 100)
        .await
        .unwrap()
        .into_iter()
        .map(|e| format!("{}: {}", e.kind, e.detail))
        .collect();
    assert_eq!(
        kinds[1..],
        [
            "thermal_profile_changed: performance → balanced",
            "power_source_changed: ac → battery"
        ]
    );
    assert!(kinds[0].starts_with("daemon_started: ufod "));
}

#[tokio::test]
async fn run_loop_samples_and_flushes_on_shutdown() {
    let config = DaemonConfig {
        sample_interval: Duration::from_millis(20),
        ..DaemonConfig::default()
    };
    let h = harness(vec![], config).await;
    let (stop, stopped) = oneshot::channel::<()>();
    let daemon = h.daemon.clone();
    let task = tokio::spawn(async move {
        daemon
            .run(async {
                let _ = stopped.await;
            })
            .await
    });
    tokio::time::sleep(Duration::from_millis(150)).await;
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();

    let telemetry = TelemetryProxy::new(&h.client).await.unwrap();
    let series = telemetry
        .query(&["cpu.temp"], 0, i64::MAX / 2, "raw")
        .await
        .unwrap();
    assert!(series[0].points.len() >= 3, "{}", series[0].points.len());
}

async fn futures_next<S: futures_util::Stream + Unpin>(stream: &mut S) -> S::Item {
    use futures_util::StreamExt;
    stream.next().await.unwrap()
}
