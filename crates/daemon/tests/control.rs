//! Control over D-Bus against the mock HAL: experiments and their rollback paths, the thermal
//! watchdog, reconciliation, crash recovery, boot restore, authorization and limits.
#![cfg(test)]

mod common;

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use common::{BOOT_A, BOOT_B, BOOT_C, Harness, Options, awccd, error_name, next, start};
use tokio::sync::oneshot;
use ufo_core::dbus::{CpuLimitsDto, FanBoostDto, ProfileSpecDto};
use ufo_core::hal::HalError;
use ufo_core::power::RaplZoneLimits;
use ufo_core::reconcile::Knob;
use ufo_core::safety::SafetyPolicy;
use ufo_core::thermal::ThermalProfile;
use ufo_core::units::{Celsius, Watts};
use ufo_daemon::authz::Action;
use ufo_hal::mock::{MockHal, MockState};

const BOOT_D: &str = "4f1c2b4e-0000-4000-8000-00000000000d";

fn error(kind: &str) -> String {
    format!("io.github.lucastelso.Ufo1.Error.{kind}")
}

fn cpu(pl1: f64, pl2: f64) -> ProfileSpecDto {
    ProfileSpecDto {
        cpu_limits: Some(CpuLimitsDto {
            pl1_w: pl1,
            pl2_w: pl2,
        }),
        ..ProfileSpecDto::default()
    }
}

fn msr(mock: &MockHal) -> (f64, Option<f64>) {
    mock.with_state(|s| {
        let zone = s.cpu_power.msr.unwrap();
        (zone.pl1.as_watts(), zone.pl2.map(|w| w.as_watts()))
    })
}

fn thermal(mock: &MockHal) -> ThermalProfile {
    mock.with_state(|s| s.thermal_profile)
}

/// The firmware resets everything on a reboot.
fn reboot(mock: &MockHal) {
    mock.with_state(|s| *s = MockState::g15_5530());
}

async fn fresh(options: Options) -> (Harness, tempfile::TempDir) {
    let state = tempfile::tempdir().unwrap();
    let h = start(&MockHal::g15_5530(), state.path(), options).await;
    (h, state)
}

fn has_event(events: &[String], needle: &str) -> bool {
    events.iter().any(|e| e.contains(needle))
}

#[tokio::test]
async fn unconfirmed_experiments_roll_back_at_the_deadline() {
    let (h, state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    let mut ended = manager.receive_experiment_ended().await.unwrap();

    let id = manager.start_experiment(&cpu(35.0, 45.0), 1).await.unwrap();
    assert_eq!(msr(&h.mock), (35.0, Some(45.0)));
    assert!(state.path().join("experiment.json").exists());
    let running = manager.get_state().await.unwrap();
    assert_eq!(running.experiment.unwrap().id, id);
    assert!(running.watchdog.armed);

    tokio::time::sleep(Duration::from_millis(1100)).await;
    h.daemon.sample_once().await.unwrap();
    let signal = next(&mut ended).await;
    let args = signal.args().unwrap();
    assert_eq!(
        (
            args.id.as_str(),
            args.outcome.as_str(),
            args.reason.as_str()
        ),
        (id.as_str(), "rolled_back", "timeout")
    );
    assert_eq!(msr(&h.mock), (60.0, Some(80.0)));
    assert!(!state.path().join("experiment.json").exists());
    let after = manager.get_state().await.unwrap();
    assert!(after.experiment.is_none() && !after.watchdog.armed);
}

#[tokio::test]
async fn confirmed_settings_are_kept_and_reconciled() {
    let (h, _state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    let id = manager
        .start_experiment(&cpu(35.0, 45.0), 30)
        .await
        .unwrap();
    manager.confirm_experiment(&id).await.unwrap();
    let active = manager.get_state().await.unwrap().active_profile.unwrap();
    assert!(active.custom && active.name.is_empty());

    let mut overrides = manager.receive_external_override().await.unwrap();
    h.mock.with_state(|s| {
        s.cpu_power.msr = Some(RaplZoneLimits {
            pl1: Watts::from_watts(60.0).unwrap(),
            pl2: Some(Watts::from_watts(80.0).unwrap()),
        });
    });
    h.daemon.sample_once().await.unwrap();
    let signal = next(&mut overrides).await;
    let args = signal.args().unwrap();
    assert_eq!(
        (args.knob.as_str(), args.agent.as_str()),
        ("cpu_limits", "firmware")
    );
    assert_eq!(msr(&h.mock), (35.0, Some(45.0)), "re-applied");
    assert!(has_event(
        &h.events().await,
        "external_override: cpu_limits: expected 35 W / 45 W, observed 60 W / 80 W"
    ));
}

#[tokio::test]
async fn the_watchdog_aborts_overheating_settings() {
    let mut policy = SafetyPolicy::default();
    policy.watchdog.sustain_s = 1;
    let (h, dir) = fresh(Options {
        policy,
        ..Options::default()
    })
    .await;
    let manager = h.manager().await;
    manager.set_manual(&live_fans(110), 0).await.unwrap();
    let last_mode = dir.path().join("last-profile.json");
    assert!(last_mode.exists());
    let spec = ProfileSpecDto {
        thermal_profile: Some("custom".to_owned()),
        fan_boost: vec![FanBoostDto { fan: 1, boost: 200 }],
        ..cpu(35.0, 45.0)
    };
    manager.start_experiment(&spec, 30).await.unwrap();
    let mut trips = manager.receive_watchdog_tripped().await.unwrap();

    h.mock
        .with_state(|s| s.cpu_temperature = Some(Celsius::from_degrees(97.0).unwrap()));
    h.daemon.sample_once().await.unwrap();
    tokio::time::sleep(Duration::from_millis(1050)).await;
    h.daemon.sample_once().await.unwrap();

    let signal = next(&mut trips).await;
    let args = signal.args().unwrap();
    assert_eq!((args.sensor.as_str(), args.temp_mc), ("cpu", 97_000));
    assert_eq!(thermal(&h.mock), ThermalProfile::Balanced);
    assert_eq!(msr(&h.mock), (60.0, Some(80.0)));
    assert_eq!(h.mock.with_state(|s| s.fans[0].boost.get()), 100);
    let state = manager.get_state().await.unwrap();
    assert!(state.experiment.is_none() && state.active_profile.is_none());
    assert!(state.watchdog.cooldown_s > 0);
    assert!(!last_mode.exists(), "it must not come back at boot");
    let events = h.events().await;
    assert!(has_event(&events, "rolled back: watchdog"));
    assert!(has_event(&events, "watchdog_tripped: cpu at 97.0 °C"));

    assert_eq!(
        error_name(manager.start_experiment(&cpu(35.0, 45.0), 30).await),
        error("Busy"),
        "experiments wait for the cooldown"
    );
    manager
        .apply_profile("quiet")
        .await
        .expect("firmware profiles stay available");
}

#[tokio::test]
async fn a_restart_in_the_same_boot_rolls_back_a_pending_experiment() {
    let mock = MockHal::g15_5530();
    let state = tempfile::tempdir().unwrap();
    let crashed = start(&mock, state.path(), Options::default()).await;
    crashed
        .manager()
        .await
        .start_experiment(&cpu(35.0, 45.0), 30)
        .await
        .unwrap();
    assert_eq!(msr(&mock), (35.0, Some(45.0)));

    let restarted = start(&mock, state.path(), Options::default()).await;
    assert_eq!(msr(&mock), (60.0, Some(80.0)));
    assert!(!state.path().join("experiment.json").exists());
    assert!(has_event(
        &restarted.events().await,
        "rolled back: daemon_restart"
    ));
}

#[tokio::test]
async fn a_pending_experiment_from_an_earlier_boot_is_discarded() {
    let mock = MockHal::g15_5530();
    let state = tempfile::tempdir().unwrap();
    let crashed = start(&mock, state.path(), Options::default()).await;
    crashed
        .manager()
        .await
        .start_experiment(&cpu(35.0, 45.0), 30)
        .await
        .unwrap();
    reboot(&mock);
    mock.clear_writes();

    let next_boot = start(
        &mock,
        state.path(),
        Options {
            boot_id: BOOT_B,
            ..Options::default()
        },
    )
    .await;
    assert!(
        mock.writes().is_empty(),
        "nothing to restore after a reboot"
    );
    assert!(!state.path().join("experiment.json").exists());
    assert!(has_event(&next_boot.events().await, "discarded"));
}

async fn boot(mock: &MockHal, state: &Path, boot_id: &'static str) -> Harness {
    reboot(mock);
    start(
        mock,
        state,
        Options {
            boot_id,
            ..Options::default()
        },
    )
    .await
}

#[tokio::test]
async fn only_boot_validated_profiles_come_back_and_never_after_a_failed_boot() {
    let mock = MockHal::g15_5530();
    let state = tempfile::tempdir().unwrap();
    let h = start(&mock, state.path(), Options::default()).await;
    let manager = h.manager().await;
    manager
        .save_profile("frio", &cpu(35.0, 45.0))
        .await
        .unwrap();
    let frio = |profiles: Vec<ufo_core::dbus::ProfileDto>| {
        profiles.into_iter().find(|p| p.name == "frio").unwrap()
    };
    assert_eq!(frio(manager.list_profiles().await.unwrap()).status, "draft");
    assert_eq!(
        error_name(manager.apply_profile("frio").await),
        error("Unsupported"),
        "drafts must be tried first"
    );
    let id = manager.try_profile("frio", 30).await.unwrap();
    manager.confirm_experiment(&id).await.unwrap();
    assert_eq!(
        frio(manager.list_profiles().await.unwrap()).status,
        "confirmed"
    );

    let h = boot(&mock, state.path(), BOOT_B).await;
    assert_eq!(msr(&mock), (60.0, Some(80.0)));
    assert!(has_event(
        &h.events().await,
        "frio not restored: it is not validated for boot"
    ));
    h.manager()
        .await
        .set_boot_validated("frio", true)
        .await
        .unwrap();

    let h = boot(&mock, state.path(), BOOT_C).await;
    assert_eq!(msr(&mock), (35.0, Some(45.0)));
    assert!(has_event(&h.events().await, "restored frio"));
    assert!(state.path().join("boot-sentinel.json").exists());

    // That boot died before the restore was considered stable.
    let h = boot(&mock, state.path(), BOOT_D).await;
    assert_eq!(msr(&mock), (60.0, Some(80.0)));
    assert!(has_event(
        &h.events().await,
        "frio not restored: the previous boot ended"
    ));
    let h = boot(&mock, state.path(), BOOT_A).await;
    assert_eq!(
        msr(&mock),
        (60.0, Some(80.0)),
        "and not on later boots either"
    );
    drop(h);
}

#[tokio::test]
async fn observe_only_and_missing_authorization_refuse_changes() {
    let (h, _state) = fresh(Options {
        agents: vec![awccd("active")],
        ..Options::default()
    })
    .await;
    assert_eq!(
        error_name(h.manager().await.apply_profile("balanced").await),
        error("ObserveOnly")
    );

    let (h, _state) = fresh(Options {
        granted: BTreeSet::new(),
        ..Options::default()
    })
    .await;
    let manager = h.manager().await;
    assert_eq!(
        error_name(manager.apply_profile("balanced").await),
        error("NotAuthorized")
    );
    assert_eq!(
        error_name(manager.start_experiment(&cpu(35.0, 45.0), 30).await),
        error("NotAuthorized")
    );
    assert_eq!(
        error_name(manager.revert_experiment("0000000000000001").await),
        error("NotFound"),
        "reverting needs no authorization"
    );
    assert!(h.mock.writes().is_empty());
}

#[tokio::test]
async fn requests_are_validated_against_the_effective_limits() {
    let (h, _state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    let limits = manager.get_limits().await.unwrap();
    let pl1 = limits.cpu_pl1.unwrap();
    assert_eq!(
        (pl1.min_w, pl1.max_w),
        (15.0, 60.0),
        "capped by the firmware ceiling"
    );
    assert_eq!(limits.cpu_pl2_max_w, Some(80.0));
    let gpu = limits.gpu_power.unwrap();
    assert_eq!((gpu.min_w, gpu.max_w), (35.0, 95.0));

    assert_eq!(
        error_name(manager.start_experiment(&cpu(70.0, 90.0), 30).await),
        error("SafetyViolation")
    );
    let bad_profile = ProfileSpecDto {
        thermal_profile: Some("turbo".to_owned()),
        ..ProfileSpecDto::default()
    };
    assert_eq!(
        error_name(manager.start_experiment(&bad_profile, 30).await),
        error("InvalidArgs")
    );
    let fans_without_custom = ProfileSpecDto {
        fan_boost: vec![FanBoostDto { fan: 1, boost: 200 }],
        ..ProfileSpecDto::default()
    };
    assert_eq!(
        error_name(manager.start_experiment(&fans_without_custom, 30).await),
        error("SafetyViolation")
    );
    assert_eq!(
        error_name(manager.start_experiment(&cpu(35.0, 45.0), 3600).await),
        error("SafetyViolation"),
        "timeout above the policy maximum"
    );
    assert!(h.mock.writes().is_empty());
}

#[tokio::test]
async fn profiles_switch_cleanly_and_firmware_defaults_come_back() {
    let (h, _state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    manager.toggle_gmode().await.unwrap();
    assert_eq!(thermal(&h.mock), ThermalProfile::Balanced, "G-Mode off");
    assert_eq!(
        manager
            .get_state()
            .await
            .unwrap()
            .thermal_profile
            .as_deref(),
        Some("balanced"),
        "the state reflects the change without waiting for a sample"
    );
    manager.toggle_gmode().await.unwrap();
    assert_eq!(thermal(&h.mock), ThermalProfile::Performance, "G-Mode on");

    let custom = ProfileSpecDto {
        turbo: Some(false),
        ..cpu(35.0, 45.0)
    };
    let id = manager.start_experiment(&custom, 30).await.unwrap();
    manager.confirm_experiment(&id).await.unwrap();
    manager.apply_profile("quiet").await.unwrap();
    assert_eq!(thermal(&h.mock), ThermalProfile::Quiet);
    assert_eq!(
        msr(&h.mock),
        (60.0, Some(80.0)),
        "knobs the new profile leaves alone return to the firmware values"
    );
    assert!(h.mock.with_state(|s| s.turbo));

    manager.restore_firmware_defaults().await.unwrap();
    assert_eq!(thermal(&h.mock), ThermalProfile::Performance);
    assert!(manager.get_state().await.unwrap().active_profile.is_none());
}

#[tokio::test]
async fn suspend_rolls_back_and_resume_reapplies() {
    let (h, _state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    manager
        .start_experiment(&cpu(35.0, 45.0), 30)
        .await
        .unwrap();
    h.daemon.on_prepare_for_sleep(true).await;
    assert_eq!(msr(&h.mock), (60.0, Some(80.0)));
    assert!(has_event(&h.events().await, "rolled back: suspend"));

    let id = manager
        .start_experiment(&cpu(35.0, 45.0), 30)
        .await
        .unwrap();
    manager.confirm_experiment(&id).await.unwrap();
    h.daemon.on_prepare_for_sleep(true).await;
    reboot(&h.mock);
    h.daemon.on_prepare_for_sleep(false).await;
    assert_eq!(
        msr(&h.mock),
        (35.0, Some(45.0)),
        "confirmed settings survive a suspend"
    );
}

#[tokio::test]
async fn an_incomplete_rollback_blocks_new_experiments_until_defaults_are_restored() {
    let (h, state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    let id = manager
        .start_experiment(&cpu(35.0, 45.0), 30)
        .await
        .unwrap();
    h.mock.fail_always(
        Knob::CpuLimits,
        HalError::LockedByFirmware("constraint_0_power_limit_uw".to_owned()),
    );
    manager.revert_experiment(&id).await.unwrap();
    assert!(
        state.path().join("experiment.json").exists(),
        "kept for recovery"
    );
    assert_eq!(
        error_name(manager.start_experiment(&cpu(40.0, 50.0), 30).await),
        error("Busy")
    );

    h.mock.clear_failures();
    manager.restore_firmware_defaults().await.unwrap();
    assert_eq!(msr(&h.mock), (60.0, Some(80.0)));
    assert!(!state.path().join("experiment.json").exists());
    manager
        .start_experiment(&cpu(40.0, 50.0), 30)
        .await
        .unwrap();
}

#[tokio::test]
async fn bursts_of_changes_are_rate_limited() {
    let (h, _state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    for _ in 0..6 {
        manager.apply_profile("balanced").await.unwrap();
    }
    assert_eq!(
        error_name(manager.apply_profile("balanced").await),
        error("Busy")
    );
}

#[tokio::test]
async fn stopping_the_daemon_rolls_back_a_running_experiment() {
    let (h, state) = fresh(Options::default()).await;
    h.manager()
        .await
        .start_experiment(&cpu(35.0, 45.0), 30)
        .await
        .unwrap();
    let (stop, stopped) = oneshot::channel::<()>();
    let daemon = h.daemon.clone();
    let task = tokio::spawn(async move {
        daemon
            .run(async {
                let _ = stopped.await;
            })
            .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
    assert_eq!(msr(&h.mock), (60.0, Some(80.0)));
    assert!(!state.path().join("experiment.json").exists());
}

fn fan_boost(mock: &MockHal) -> Vec<u8> {
    mock.with_state(|s| s.fans.iter().map(|f| f.boost.get()).collect())
}

fn gpu_limit(mock: &MockHal) -> Option<f64> {
    mock.with_state(|s| {
        s.gpu
            .as_ref()
            .and_then(|g| g.reading.power_limit)
            .map(|w| w.as_watts())
    })
}

fn live_fans(boost: u8) -> ProfileSpecDto {
    ProfileSpecDto {
        thermal_profile: Some("custom".to_owned()),
        fan_boost: vec![FanBoostDto { fan: 1, boost }, FanBoostDto { fan: 2, boost }],
        ..ProfileSpecDto::default()
    }
}

#[tokio::test]
async fn manual_settings_within_the_factory_values_apply_at_once() {
    let (h, _state) = fresh(Options::default()).await;
    let manager = h.manager().await;

    let (mode, id) = manager.set_manual(&live_fans(128), 0).await.unwrap();
    assert_eq!((mode.as_str(), id.as_str()), ("direct", ""));
    assert_eq!(thermal(&h.mock), ThermalProfile::Custom);
    assert_eq!(fan_boost(&h.mock), vec![128, 128]);
    let state = manager.get_state().await.unwrap();
    assert!(state.experiment.is_none() && state.watchdog.armed);
    let active = state.active_profile.unwrap();
    assert!(active.name.is_empty() && active.custom);
    assert_eq!(active.spec, live_fans(128));

    let both = ProfileSpecDto {
        cpu_limits: cpu(30.0, 45.0).cpu_limits,
        ..live_fans(200)
    };
    let (mode, _) = manager.set_manual(&both, 0).await.unwrap();
    assert_eq!(mode, "direct");
    assert_eq!(fan_boost(&h.mock), vec![200, 200]);
    assert_eq!(msr(&h.mock), (30.0, Some(45.0)));

    let (mode, _) = manager.set_manual(&cpu(30.0, 45.0), 0).await.unwrap();
    assert_eq!(mode, "direct");
    assert_eq!(
        thermal(&h.mock),
        ThermalProfile::Performance,
        "dropping the fans returns the profile to the firmware value"
    );
    assert_eq!(msr(&h.mock), (30.0, Some(45.0)));
    assert!(has_event(&h.events().await, "manual settings: "));
}

#[tokio::test]
async fn an_empty_manual_request_releases_everything_to_the_firmware() {
    let (h, _state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    let both = ProfileSpecDto {
        cpu_limits: cpu(30.0, 45.0).cpu_limits,
        ..live_fans(200)
    };
    manager.set_manual(&both, 0).await.unwrap();

    let (mode, _) = manager
        .set_manual(&ProfileSpecDto::default(), 0)
        .await
        .unwrap();
    assert_eq!(mode, "released");
    assert_eq!(thermal(&h.mock), ThermalProfile::Performance);
    assert_eq!(msr(&h.mock), (60.0, Some(80.0)));
    assert_eq!(fan_boost(&h.mock), vec![100, 100]);
    let state = manager.get_state().await.unwrap();
    assert!(state.active_profile.is_none() && !state.watchdog.armed);
}

#[tokio::test]
async fn manual_settings_above_the_factory_values_need_an_experiment() {
    let (h, state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    let above = ProfileSpecDto {
        gpu_power_limit_w: Some(90.0),
        ..ProfileSpecDto::default()
    };
    let (mode, id) = manager.set_manual(&above, 30).await.unwrap();
    assert_eq!(mode, "experiment");
    assert!(state.path().join("experiment.json").exists());
    assert_eq!(gpu_limit(&h.mock), Some(90.0));
    assert_eq!(
        manager.get_state().await.unwrap().experiment.unwrap().id,
        id
    );

    let mut ended = manager.receive_experiment_ended().await.unwrap();
    let (mode, _) = manager.set_manual(&live_fans(150), 0).await.unwrap();
    assert_eq!(
        mode, "direct",
        "a new request within the factory values replaces it"
    );
    let args = next(&mut ended).await;
    let args = args.args().unwrap();
    assert_eq!(
        (args.id.as_str(), args.reason.as_str()),
        (id.as_str(), "replaced")
    );
    assert_eq!(
        gpu_limit(&h.mock),
        Some(80.0),
        "the experiment was rolled back"
    );
    assert_eq!(fan_boost(&h.mock), vec![150, 150]);
    assert!(!state.path().join("experiment.json").exists());

    let (h, _state) = fresh(Options {
        granted: [Action::Tune].into_iter().collect(),
        ..Options::default()
    })
    .await;
    let manager = h.manager().await;
    assert_eq!(
        error_name(manager.set_manual(&above, 30).await),
        error("NotAuthorized")
    );
    assert_eq!(
        manager.set_manual(&live_fans(90), 0).await.unwrap().0,
        "direct"
    );
}

#[tokio::test]
async fn manual_settings_are_refused_while_a_profile_is_tried_and_not_restored_by_default() {
    let (h, state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    manager
        .save_profile("frio", &cpu(35.0, 45.0))
        .await
        .unwrap();
    let id = manager.try_profile("frio", 30).await.unwrap();
    assert_eq!(
        error_name(manager.set_manual(&live_fans(128), 0).await),
        error("Busy")
    );
    manager.revert_experiment(&id).await.unwrap();

    manager.set_manual(&live_fans(128), 0).await.unwrap();
    let mock = h.mock.clone();
    drop(manager);
    let h = boot(&mock, state.path(), BOOT_B).await;
    let after = h.manager().await.get_state().await.unwrap();
    assert!(after.active_profile.is_none());
    assert_eq!(thermal(&h.mock), ThermalProfile::Performance);
    assert_eq!(fan_boost(&h.mock), vec![100, 100]);
}

async fn remembering(options: Options) -> (Harness, tempfile::TempDir) {
    let (h, state) = fresh(options).await;
    let manager = h.manager().await;
    assert!(
        !manager.get_remember_mode().await.unwrap(),
        "off by default"
    );
    manager.set_remember_mode(true).await.unwrap();
    assert!(manager.get_remember_mode().await.unwrap());
    (h, state)
}

/// What tuned does at startup and the desktop at login.
async fn another_program_selects(h: &Harness, profile: ThermalProfile) {
    h.mock.with_state(|s| s.thermal_profile = profile);
    h.daemon.sample_once().await.unwrap();
}

#[tokio::test]
async fn the_last_mode_comes_back_when_the_user_asked_to_remember_it() {
    let (h, state) = remembering(Options::default()).await;
    let manager = h.manager().await;
    manager.set_manual(&live_fans(128), 0).await.unwrap();

    let h = boot(&h.mock, state.path(), BOOT_B).await;
    let manager = h.manager().await;
    assert!(manager.get_remember_mode().await.unwrap());
    assert_eq!(thermal(&h.mock), ThermalProfile::Custom);
    assert_eq!(fan_boost(&h.mock), vec![128, 128]);
    let after = manager.get_state().await.unwrap();
    assert_eq!(after.active_profile.unwrap().name, "");
    assert!(after.watchdog.armed);
    assert!(has_event(&h.events().await, "restored manual settings"));

    manager
        .save_profile("frio", &cpu(35.0, 45.0))
        .await
        .unwrap();
    let id = manager.try_profile("frio", 30).await.unwrap();
    manager.confirm_experiment(&id).await.unwrap();
    h.daemon.run(async {}).await.unwrap();
    let h = boot(&h.mock, state.path(), BOOT_C).await;
    assert_eq!(msr(&h.mock), (35.0, Some(45.0)), "confirmed is enough");

    // Edited since: a draft again, which nobody has confirmed.
    h.manager()
        .await
        .save_profile("frio", &cpu(40.0, 50.0))
        .await
        .unwrap();
    h.daemon.run(async {}).await.unwrap();
    let h = boot(&h.mock, state.path(), BOOT_D).await;
    assert_eq!(msr(&h.mock), (60.0, Some(80.0)));

    h.manager().await.set_remember_mode(false).await.unwrap();
    h.manager()
        .await
        .set_manual(&live_fans(128), 0)
        .await
        .unwrap();
    let h = boot(&h.mock, state.path(), BOOT_A).await;
    assert_eq!(fan_boost(&h.mock), vec![100, 100]);
    assert!(has_event(
        &h.events().await,
        "manual settings not restored: \"remember my mode\" is off"
    ));
}

#[tokio::test]
async fn an_unconfirmed_experiment_is_not_remembered() {
    let (h, state) = remembering(Options::default()).await;
    let manager = h.manager().await;
    manager.apply_profile("quiet").await.unwrap();
    manager
        .start_experiment(&cpu(35.0, 45.0), 30)
        .await
        .unwrap();
    let h = boot(&h.mock, state.path(), BOOT_B).await;
    assert_eq!(msr(&h.mock), (60.0, Some(80.0)));
    assert_eq!(
        thermal(&h.mock),
        ThermalProfile::Quiet,
        "the mode kept before the experiment is"
    );
}

#[tokio::test]
async fn a_restored_mode_is_held_at_startup_and_login_but_not_against_the_user() {
    let (h, state) = remembering(Options::default()).await;
    let manager = h.manager().await;
    manager.set_manual(&live_fans(128), 0).await.unwrap();

    let h = boot(&h.mock, state.path(), BOOT_B).await;
    another_program_selects(&h, ThermalProfile::Performance).await;
    assert_eq!(thermal(&h.mock), ThermalProfile::Custom);
    assert_eq!(fan_boost(&h.mock), vec![128, 128]);
    h.daemon.run(async {}).await.unwrap();

    reboot(&h.mock);
    let expired = || Options {
        boot_id: BOOT_C,
        startup_hold: Duration::ZERO,
        ..Options::default()
    };
    let h = start(&h.mock, state.path(), expired()).await;
    another_program_selects(&h, ThermalProfile::Performance).await;
    assert_eq!(
        thermal(&h.mock),
        ThermalProfile::Performance,
        "afterwards the desktop slider is followed"
    );
    h.daemon.run(async {}).await.unwrap();

    // Choosing something else ends the hold, and a later login does not bring it back.
    let h = boot(&h.mock, state.path(), BOOT_D).await;
    h.manager().await.apply_profile("quiet").await.unwrap();
    h.daemon.on_user_session().await;
    another_program_selects(&h, ThermalProfile::Performance).await;
    assert_eq!(thermal(&h.mock), ThermalProfile::Performance);
    h.daemon.run(async {}).await.unwrap();

    // Long after the boot, the login renews the hold.
    reboot(&h.mock);
    let short = Options {
        startup_hold: Duration::from_millis(500),
        ..Options::default()
    };
    let h = start(&h.mock, state.path(), short).await;
    tokio::time::sleep(Duration::from_millis(550)).await;
    h.daemon.on_user_session().await;
    another_program_selects(&h, ThermalProfile::Performance).await;
    assert_eq!(thermal(&h.mock), ThermalProfile::Quiet);
}

#[tokio::test]
async fn a_clean_stop_right_after_a_restore_is_not_a_failed_boot() {
    let (h, state) = remembering(Options::default()).await;
    h.manager()
        .await
        .set_manual(&live_fans(128), 0)
        .await
        .unwrap();
    let h = boot(&h.mock, state.path(), BOOT_B).await;
    let sentinel = state.path().join("boot-sentinel.json");
    assert!(sentinel.exists());
    h.daemon.run(async {}).await.unwrap();
    assert!(!sentinel.exists());
    let h = boot(&h.mock, state.path(), BOOT_C).await;
    assert_eq!(fan_boost(&h.mock), vec![128, 128]);

    // This one hangs instead.
    let h = boot(&h.mock, state.path(), BOOT_D).await;
    assert_eq!(fan_boost(&h.mock), vec![100, 100]);
    assert!(has_event(
        &h.events().await,
        "manual settings not restored: the previous boot ended"
    ));
}

#[tokio::test]
async fn remembering_needs_authorization() {
    let (h, _state) = fresh(Options {
        granted: [Action::ApplyProfile, Action::Tune].into_iter().collect(),
        ..Options::default()
    })
    .await;
    let manager = h.manager().await;
    assert_eq!(
        error_name(manager.set_remember_mode(true).await),
        error("NotAuthorized")
    );
    assert!(!manager.get_remember_mode().await.unwrap());
}

#[tokio::test]
async fn a_fan_back_at_auto_follows_the_curve_instead_of_the_g_mode_boost() {
    let (h, _state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    manager.set_manual(&live_fans(128), 0).await.unwrap();
    let only_the_first = ProfileSpecDto {
        fan_boost: vec![FanBoostDto { fan: 1, boost: 128 }],
        ..live_fans(128)
    };
    manager.set_manual(&only_the_first, 0).await.unwrap();
    assert_eq!(fan_boost(&h.mock), vec![128, 0]);
    manager
        .set_manual(&ProfileSpecDto::default(), 0)
        .await
        .unwrap();
    assert_eq!(thermal(&h.mock), ThermalProfile::Performance);
    assert_eq!(
        fan_boost(&h.mock),
        vec![100, 100],
        "G-Mode gets its boost back on every fan"
    );
}

#[tokio::test]
async fn fan_estimates_cover_the_whole_slider() {
    let (h, _state) = fresh(Options::default()).await;
    let estimates = h.manager().await.get_fan_estimates().await.unwrap();
    assert_eq!(
        estimates.iter().map(|e| e.fan).collect::<Vec<_>>(),
        vec![1, 2]
    );
    for estimate in estimates {
        assert_eq!(estimate.rpm.len(), 21);
        assert_eq!(estimate.rpm[0], Some(2300));
        assert_eq!(estimate.rpm[20], Some(5000));
    }
}

#[tokio::test]
async fn leaving_g_mode_returns_to_the_settings_from_before() {
    let (h, _state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    let active = async || manager.get_state().await.unwrap().active_profile.unwrap();

    manager.set_manual(&live_fans(128), 0).await.unwrap();
    manager.toggle_gmode().await.unwrap();
    assert_eq!(thermal(&h.mock), ThermalProfile::Performance);
    manager.toggle_gmode().await.unwrap();
    assert_eq!(fan_boost(&h.mock), vec![128, 128]);
    assert_eq!(active().await.spec, live_fans(128));

    // The desktop slider moves G-Mode away; ufo still calls the active profile "performance".
    manager.apply_profile("performance").await.unwrap();
    another_program_selects(&h, ThermalProfile::Quiet).await;
    manager.toggle_gmode().await.unwrap();
    assert_eq!(thermal(&h.mock), ThermalProfile::Performance);
    manager.toggle_gmode().await.unwrap();
    assert_eq!(thermal(&h.mock), ThermalProfile::Quiet);
}

#[tokio::test]
async fn leaving_g_mode_falls_back_to_balanced() {
    let (h, _state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    manager
        .save_profile("frio", &cpu(35.0, 45.0))
        .await
        .unwrap();
    let id = manager.try_profile("frio", 30).await.unwrap();
    manager.confirm_experiment(&id).await.unwrap();
    h.mock
        .with_state(|s| s.thermal_profile = ThermalProfile::Quiet);
    manager.toggle_gmode().await.unwrap();
    manager.delete_profile("frio").await.unwrap();
    manager.toggle_gmode().await.unwrap();
    assert_eq!(
        thermal(&h.mock),
        ThermalProfile::Balanced,
        "the profile from before is gone"
    );
}

#[tokio::test]
async fn a_restart_of_the_daemon_keeps_the_mode_in_force() {
    let (h, state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    manager.set_manual(&live_fans(128), 0).await.unwrap();
    h.daemon.run(async {}).await.unwrap();

    // Same boot: the hardware still has the settings, which need the watchdog.
    let h = start(&h.mock, state.path(), Options::default()).await;
    let after = h.manager().await.get_state().await.unwrap();
    assert!(after.watchdog.armed);
    assert_eq!(after.active_profile.unwrap().spec, live_fans(128));
    assert_eq!(fan_boost(&h.mock), vec![128, 128]);
}

#[tokio::test]
async fn settings_that_cannot_be_resumed_are_released() {
    let (h, state) = fresh(Options::default()).await;
    let manager = h.manager().await;
    manager
        .save_profile("frio", &cpu(35.0, 45.0))
        .await
        .unwrap();
    let id = manager.try_profile("frio", 30).await.unwrap();
    manager.confirm_experiment(&id).await.unwrap();
    manager
        .save_profile("frio", &cpu(40.0, 50.0))
        .await
        .unwrap();
    let h = start(&h.mock, state.path(), Options::default()).await;
    assert_eq!(msr(&h.mock), (60.0, Some(80.0)));
    assert!(has_event(&h.events().await, "firmware values restored"));
    let h = start(&h.mock, state.path(), Options::default()).await;
    assert!(!has_event(&h.events().await, "firmware values restored"));
}
