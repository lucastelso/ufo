//! `ufoctl` commands against the real daemon running on the mock HAL, over a peer-to-peer
//! D-Bus connection.
#![cfg(test)]

use std::collections::BTreeSet;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use clap::Parser;
use ufo_cli::args::Cli;
use ufo_cli::commands::{Interaction, execute};
use ufo_cli::{doctor, format};
use ufo_core::dbus::GKeyDto;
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

struct Setup {
    mock: MockHal,
    daemon: Daemon,
    client: Connection,
    _state: tempfile::TempDir,
}

async fn setup(agents: Vec<AgentStatus>) -> Setup {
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
    let mock = MockHal::g15_5530();
    let state = tempfile::tempdir().unwrap();
    let services = Services {
        hardware: HardwareHandle::spawn(mock.hardware()).unwrap(),
        telemetry: Telemetry::new(Store::open_in_memory().unwrap()),
        detector: AgentDetector::Fixed(Ok(agents)),
        authorizer: Authorizer::Fixed(BTreeSet::from([
            Action::ApplyProfile,
            Action::Tune,
            Action::Experiment,
            Action::ManageProfiles,
        ])),
        status: Status::new(false, None, true),
        control: ControlConfig {
            policy: SafetyPolicy::default(),
            boot_id: "4f1c2b4e-0000-4000-8000-00000000000a".to_owned(),
            bios_version: Some("1.36.0".to_owned()),
            model: Some("Dell Inc. Dell G15 5530".to_owned()),
            files: StateFiles::new(state.path()),
            settle: Duration::ZERO,
            startup_hold: Duration::ZERO,
        },
    };
    let daemon = Daemon::start(server.unwrap(), services, DaemonConfig::default())
        .await
        .unwrap();
    Setup {
        mock,
        daemon,
        client: client.unwrap(),
        _state: state,
    }
}

/// Runs `ufoctl <args>` and returns (success, output).
async fn ufoctl(setup: &Setup, args: &[&str]) -> anyhow::Result<(bool, String)> {
    let cli = Cli::try_parse_from(std::iter::once("ufoctl").chain(args.iter().copied()))?;
    let mut out = Vec::new();
    let ok = execute(
        &cli.command,
        &setup.client,
        cli.json,
        Interaction::NoWait,
        &mut out,
    )
    .await?;
    Ok((ok, String::from_utf8(out)?))
}

async fn output(setup: &Setup, args: &[&str]) -> String {
    let (ok, text) = ufoctl(setup, args).await.unwrap();
    assert!(ok, "ufoctl {args:?} failed:\n{text}");
    text
}

fn awccd() -> AgentStatus {
    AgentStatus {
        unit: "awccd.service".to_owned(),
        installed: true,
        active_state: "active".to_owned(),
        blocks_control: true,
    }
}

#[tokio::test]
async fn status_and_caps_describe_the_machine() {
    let setup = setup(vec![awccd()]).await;
    setup.daemon.sample_once().await.unwrap();

    let status = output(&setup, &["status"]).await;
    for expected in [
        "ufod        observe-only",
        "• awccd.service is active",
        "profile     performance",
        "CPU limits  PL1 60 W / PL2 80 W effective",
        "readings    CPU 56.0 °C",
        "services    awccd.service (blocks control)",
    ] {
        assert!(
            status.contains(expected),
            "missing {expected:?} in\n{status}"
        );
    }

    let json: serde_json::Value =
        serde_json::from_str(&output(&setup, &["--json", "status"]).await).unwrap();
    assert_eq!(json["state"]["observe_only"], true);
    assert_eq!(json["sample"]["profile"], "performance");

    let caps = output(&setup, &["caps"]).await;
    for expected in [
        "profiles    low-power quiet balanced balanced-performance performance custom",
        "fan         1: CPU Fan, max 4800 RPM, boost control",
        "CPU         PL1 15 W–60 W, PL2 up to 80 W",
        "GPU         power 35 W–95 W",
    ] {
        assert!(caps.contains(expected), "missing {expected:?} in\n{caps}");
    }
}

#[tokio::test]
async fn refusals_name_the_reason() {
    let setup = setup(vec![awccd()]).await;
    let error = ufoctl(&setup, &["profile", "apply", "balanced"])
        .await
        .unwrap_err();
    assert_eq!(
        format::error(&error),
        "ObserveOnly: awccd.service is active (see `ufoctl doctor`)"
    );
}

#[tokio::test]
async fn remember_shows_and_changes_the_switch() {
    let setup = setup(Vec::new()).await;
    assert!(output(&setup, &["remember"]).await.starts_with("off"));
    output(&setup, &["remember", "on"]).await;
    assert!(output(&setup, &["remember"]).await.starts_with("on"));
    let json: serde_json::Value =
        serde_json::from_str(&output(&setup, &["--json", "remember"]).await).unwrap();
    assert_eq!(json["remember_mode"], true);
    output(&setup, &["remember", "off"]).await;
    assert!(output(&setup, &["remember"]).await.starts_with("off"));
}

#[tokio::test]
async fn a_profile_goes_from_draft_to_boot_validated() {
    let setup = setup(vec![]).await;
    output(
        &setup,
        &["profile", "save", "frio", "--pl1", "35", "--pl2", "45"],
    )
    .await;
    let list = output(&setup, &["profile", "list"]).await;
    assert!(
        list.lines().any(|l| l.starts_with("frio")
            && l.contains("draft")
            && l.contains("PL1 35 W / PL2 45 W")),
        "{list}"
    );
    assert!(list.contains("balanced              built-in"), "{list}");

    let tried = output(&setup, &["--json", "profile", "try", "frio", "--no-wait"]).await;
    let id = serde_json::from_str::<serde_json::Value>(&tried).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    output(&setup, &["experiment", "confirm", &id]).await;
    output(&setup, &["profile", "boot-validate", "frio"]).await;
    let shown = output(&setup, &["profile", "show", "frio"]).await;
    assert!(shown.contains("boot-validated"), "{shown}");

    output(&setup, &["profile", "apply", "quiet"]).await;
    output(&setup, &["profile", "apply", "frio"]).await;
    let status = output(&setup, &["status"]).await;
    assert!(status.contains("(ufo keeps frio, custom)"), "{status}");
}

#[tokio::test]
async fn experiments_report_how_to_keep_or_undo_them() {
    let setup = setup(vec![]).await;
    let text = output(
        &setup,
        &[
            "experiment",
            "start",
            "--pl1",
            "35",
            "--pl2",
            "45",
            "--turbo",
            "off",
            "--no-wait",
        ],
    )
    .await;
    assert!(
        text.starts_with("applied: PL1 35 W / PL2 45 W, turbo off\n"),
        "{text}"
    );
    let id = text
        .split("ufoctl experiment confirm ")
        .nth(1)
        .and_then(|rest| rest.split('`').next())
        .unwrap()
        .to_owned();
    assert!(setup.mock.with_state(|s| !s.turbo));

    let status = output(&setup, &["status"]).await;
    assert!(
        status.contains(&format!("experiment  {id} rolls back in")),
        "{status}"
    );
    output(&setup, &["experiment", "revert", &id]).await;
    assert!(setup.mock.with_state(|s| s.turbo));

    let empty = ufoctl(&setup, &["experiment", "start"]).await.unwrap_err();
    assert!(empty.to_string().contains("give at least one setting"));
}

#[tokio::test]
async fn set_changes_fans_and_power_live_and_auto_hands_them_back() {
    let setup = setup(vec![]).await;
    let fans = output(&setup, &["set", "--fan", "1=50%"]).await;
    assert_eq!(
        fans.trim(),
        "applied: profile custom, fan 1 boost 50 (50 %)",
        "half of the G15 5530's range, which ends at 100: {fans}"
    );
    assert_eq!(setup.mock.with_state(|s| s.fans[0].boost.get()), 50);
    let both = output(&setup, &["set", "--pl1", "30", "--pl2", "40"]).await;
    assert!(both.contains("PL1 30 W / PL2 40 W"), "{both}");
    assert!(both.contains("fan 1 boost 50"), "fans are kept: {both}");
    let status = output(&setup, &["status"]).await;
    assert!(status.contains("profile     custom"), "{status}");

    let released = output(&setup, &["set", "--auto"]).await;
    assert_eq!(
        released.trim(),
        "manual settings released; the firmware is in charge"
    );
    let status = output(&setup, &["status"]).await;
    assert!(status.contains("profile     performance"), "{status}");
    assert!(ufoctl(&setup, &["set"]).await.is_err(), "nothing to change");
}

#[tokio::test]
async fn gmode_and_firmware_defaults() {
    let setup = setup(vec![]).await;
    assert_eq!(
        output(&setup, &["gmode", "toggle"]).await,
        "G-Mode off (balanced)\n"
    );
    assert_eq!(output(&setup, &["gmode", "toggle"]).await, "G-Mode on\n");
    output(&setup, &["restore-defaults"]).await;
}

#[tokio::test]
async fn fan_curves_are_shown_drawn_and_reset() {
    let setup = setup(vec![]).await;
    let show = async || output(&setup, &["curve", "show"]).await;
    let default = show().await;
    assert!(
        default.contains("fan 2  follows gpu (default): 50 °C 0 %, 60 °C 25 %"),
        "{default}"
    );
    output(&setup, &["curve", "set", "2", "40=10%", "80=50"]).await;
    assert!(
        show()
            .await
            .contains("fan 2  follows gpu (yours): 40 °C 10 %, 80 °C 50 %")
    );
    output(
        &setup,
        &["curve", "set", "2", "40=10", "80=50", "--sensor", "hottest"],
    )
    .await;
    assert!(show().await.contains("fan 2  follows hottest"));
    for bad in [["80=50", "40=10"], ["40=50", "80=10"], ["40=10", "80=warm"]] {
        assert!(
            ufoctl(&setup, &["curve", "set", "2", bad[0], bad[1]])
                .await
                .is_err(),
            "{bad:?}"
        );
    }
    output(&setup, &["curve", "reset", "2"]).await;
    assert_eq!(show().await, default);
}

#[tokio::test]
async fn the_g_key_can_be_turned_off() {
    let setup = setup(vec![]).await;
    assert_eq!(
        output(&setup, &["gmode", "key"]).await,
        "this machine has no G key\n",
        "nothing watches a keyboard in this test"
    );
    output(&setup, &["gmode", "key", "off"]).await;
    let json: serde_json::Value =
        serde_json::from_str(&output(&setup, &["--json", "gmode", "key"]).await).unwrap();
    assert_eq!(json["enabled"], false);
    output(&setup, &["gmode", "key", "on"]).await;

    let key = |enabled, problem: &str| GKeyDto {
        enabled,
        available: true,
        problem: problem.to_owned(),
    };
    assert!(format::g_key(&key(true, "")).starts_with("on: "));
    assert!(format::g_key(&key(false, "")).starts_with("off: "));
    assert_eq!(
        format::g_key(&key(true, "permission denied")),
        "on, but not working: permission denied"
    );
}

#[tokio::test]
async fn telemetry_events_and_tail() {
    let setup = setup(vec![]).await;
    setup.daemon.sample_once().await.unwrap();
    setup.daemon.flush().await.unwrap();

    let series = output(
        &setup,
        &["telemetry", "query", "cpu.temp", "--granularity", "raw"],
    )
    .await;
    assert!(series.starts_with("cpu.temp (celsius, raw)\n"), "{series}");
    assert!(series.contains("56.00"), "{series}");
    let metrics = output(&setup, &["telemetry", "metrics"]).await;
    assert!(metrics.contains("fan.1.rpm       rpm"), "{metrics}");
    let events = output(&setup, &["events"]).await;
    assert!(events.contains("daemon_started"), "{events}");

    let daemon = setup.daemon.clone();
    let sampler = tokio::spawn(async move {
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            daemon.sample_once().await.unwrap();
        }
    });
    let tail = output(&setup, &["--json", "telemetry", "tail", "--count", "2"]).await;
    sampler.abort();
    let lines: Vec<serde_json::Value> = tail
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["profile"], "performance");
}

#[tokio::test]
async fn doctor_sees_a_running_daemon() {
    let setup = setup(vec![]).await;
    let dir = tempfile::tempdir().unwrap();
    let roots = doctor::Roots {
        sys: dir.path().to_owned(),
        lib_dirs: vec![],
    };
    let checks = doctor::run(Some(&setup.client), None, &roots).await;
    assert_eq!(checks[0].name, "daemon");
    assert_eq!(checks[0].level, doctor::Level::Ok, "{:?}", checks[0]);
    assert!(doctor::passed(&checks));
}
