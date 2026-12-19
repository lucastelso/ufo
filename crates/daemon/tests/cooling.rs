//! Fan curves against the mock HAL, and the way back to the firmware once ufod is gone.
#![cfg(test)]

mod common;

use std::collections::BTreeSet;
use std::time::Duration;

use common::{BOOT_A, BOOT_B, Harness, Options, awccd, error_name, start};
use ufo_core::dbus::{CurvePointDto, FanBoostDto, ProfileSpecDto};
use ufo_core::thermal::ThermalProfile;
use ufo_core::units::Celsius;
use ufo_daemon::control::release_fans;
use ufo_daemon::persist::StateFiles;
use ufo_hal::mock::MockHal;

fn error(kind: &str) -> String {
    format!("io.github.lucastelso.Ufo1.Error.{kind}")
}

fn custom(boosts: &[(u8, u8)]) -> ProfileSpecDto {
    ProfileSpecDto {
        thermal_profile: Some("custom".to_owned()),
        fan_boost: boosts
            .iter()
            .map(|(fan, boost)| FanBoostDto {
                fan: *fan,
                boost: *boost,
            })
            .collect(),
        ..ProfileSpecDto::default()
    }
}

fn points(values: &[(u8, u8)]) -> Vec<CurvePointDto> {
    values
        .iter()
        .map(|(temperature_c, boost_percent)| CurvePointDto {
            temperature_c: *temperature_c,
            boost_percent: *boost_percent,
        })
        .collect()
}

fn boosts(mock: &MockHal) -> Vec<u8> {
    mock.with_state(|s| s.fans.iter().map(|f| f.boost.get()).collect())
}

/// One sample at these temperatures.
async fn sample(h: &Harness, cpu: Option<f64>, gpu: f64) {
    h.mock.with_state(|s| {
        s.cpu_temperature = cpu.map(|c| Celsius::from_degrees(c).unwrap());
        let gpu = Some(Celsius::from_degrees(gpu).unwrap());
        s.gpu_ec_temperature = gpu;
        if let Some(awake) = s.gpu.as_mut() {
            awake.reading.temperature = gpu;
        }
    });
    h.daemon.sample_once().await.unwrap();
}

async fn fresh(options: Options) -> (Harness, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let h = start(&MockHal::g15_5530(), dir.path(), options).await;
    (h, dir)
}

#[tokio::test]
async fn fans_without_a_boost_follow_their_curve_in_custom() {
    let (h, _dir) = fresh(Options::default()).await;
    let manager = h.manager().await;
    sample(&h, Some(80.0), 70.0).await;
    assert_eq!(boosts(&h.mock), vec![100, 100], "the firmware is in charge");

    manager.set_manual(&custom(&[(1, 51)]), 0).await.unwrap();
    sample(&h, Some(80.0), 70.0).await;
    assert_eq!(
        boosts(&h.mock),
        vec![51, 65],
        "the GPU fan gets the 65 % of its default curve at 70 °C, of a scale that ends at 100"
    );

    manager.set_manual(&custom(&[]), 0).await.unwrap();
    sample(&h, Some(80.0), 70.0).await;
    assert_eq!(boosts(&h.mock), vec![65, 65]);
    assert!(manager.get_state().await.unwrap().watchdog.armed);

    h.mock.with_state(|s| s.fans[1].boost = 0.into());
    h.mock.clear_writes();
    sample(&h, Some(80.0), 70.0).await;
    assert!(
        h.mock.writes().is_empty(),
        "the firmware gets time before ufod insists"
    );

    sample(&h, Some(91.0), 70.0).await;
    assert_eq!(boosts(&h.mock), vec![255, 255], "close to the watchdog");

    manager.apply_profile("performance").await.unwrap();
    sample(&h, Some(50.0), 50.0).await;
    assert_eq!(boosts(&h.mock), vec![100, 100], "back to the firmware");
}

#[tokio::test]
async fn a_lost_sensor_means_full_boost() {
    let (h, _dir) = fresh(Options::default()).await;
    h.manager().await.set_manual(&custom(&[]), 0).await.unwrap();
    sample(&h, None, 45.0).await;
    assert_eq!(boosts(&h.mock), vec![255, 0]);
}

#[tokio::test]
async fn curves_are_the_users_to_change() {
    let (h, dir) = fresh(Options::default()).await;
    let manager = h.manager().await;
    let before = manager.get_fan_curves().await.unwrap();
    assert_eq!(before.len(), 2);
    assert!(before.iter().all(|c| c.is_default));
    assert_eq!(
        (before[0].sensor.as_str(), before[1].sensor.as_str()),
        ("cpu", "gpu")
    );

    manager.set_manual(&custom(&[]), 0).await.unwrap();
    sample(&h, Some(50.0), 45.0).await;
    assert_eq!(boosts(&h.mock), vec![0, 0]);
    let drawn = points(&[(40, 20), (70, 60)]);
    manager.set_fan_curve(2, "hottest", &drawn).await.unwrap();
    sample(&h, Some(40.0), 35.0).await;
    assert_eq!(boosts(&h.mock), vec![0, 20], "right away");

    for (sensor, bad) in [
        ("cpu", points(&[(40, 20)])),
        ("cpu", points(&[(40, 20), (70, 10)])),
        ("cpu", points(&[(40, 20), (70, 101)])),
        ("ambient", drawn.clone()),
    ] {
        assert_eq!(
            error_name(manager.set_fan_curve(2, sensor, &bad).await),
            error("InvalidArgs")
        );
    }
    assert_eq!(
        error_name(manager.set_fan_curve(7, "cpu", &drawn).await),
        error("NotFound")
    );

    let h = start(
        &h.mock,
        dir.path(),
        Options {
            boot_id: BOOT_B,
            ..Options::default()
        },
    )
    .await;
    let manager = h.manager().await;
    let kept = manager.get_fan_curves().await.unwrap();
    assert!(kept[0].is_default && !kept[1].is_default);
    assert_eq!(
        (kept[1].sensor.as_str(), &kept[1].points),
        ("hottest", &drawn)
    );
    manager.set_fan_curve(2, "", &[]).await.unwrap();
    assert_eq!(manager.get_fan_curves().await.unwrap(), before);
}

#[tokio::test]
async fn changing_a_curve_needs_authorization() {
    let (h, _dir) = fresh(Options {
        granted: BTreeSet::new(),
        ..Options::default()
    })
    .await;
    let manager = h.manager().await;
    let flat = points(&[(40, 0), (70, 0)]);
    assert_eq!(
        error_name(manager.set_fan_curve(1, "cpu", &flat).await),
        error("NotAuthorized")
    );
}

fn release(h: &Harness, files: &StateFiles, boot_id: &str) -> bool {
    release_fans(files, boot_id, &mut h.mock.hardware(), Duration::ZERO).unwrap()
}

#[tokio::test]
async fn the_fans_return_to_the_firmware_when_ufod_is_gone() {
    let (h, dir) = fresh(Options::default()).await;
    let files = StateFiles::new(dir.path());
    let manager = h.manager().await;
    assert!(!release(&h, &files, BOOT_A), "ufod held nothing");

    manager.set_manual(&custom(&[(1, 51)]), 0).await.unwrap();
    sample(&h, Some(50.0), 45.0).await;
    assert!(release(&h, &files, BOOT_A));
    assert_eq!(
        h.mock.with_state(|s| s.thermal_profile),
        ThermalProfile::Performance
    );
    assert_eq!(boosts(&h.mock), vec![100, 100]);
    assert!(!release(&h, &files, BOOT_A), "once is enough");

    // systemd starts ufod again: the mode the user chose is taken up.
    let h = start(&h.mock, dir.path(), Options::default()).await;
    sample(&h, Some(50.0), 45.0).await;
    assert_eq!(
        h.mock.with_state(|s| s.thermal_profile),
        ThermalProfile::Custom
    );
    assert_eq!(boosts(&h.mock), vec![51, 0]);

    assert!(!release(&h, &files, BOOT_B), "a reboot already reset it");
    assert_eq!(
        h.mock.with_state(|s| s.thermal_profile),
        ThermalProfile::Custom
    );
}

#[tokio::test]
async fn what_another_program_chose_is_left_alone() {
    let (h, dir) = fresh(Options::default()).await;
    let files = StateFiles::new(dir.path());
    h.manager().await.set_manual(&custom(&[]), 0).await.unwrap();
    sample(&h, Some(50.0), 45.0).await;
    h.mock
        .with_state(|s| s.thermal_profile = ThermalProfile::Quiet);
    assert!(!release(&h, &files, BOOT_A));
    assert_eq!(
        h.mock.with_state(|s| s.thermal_profile),
        ThermalProfile::Quiet
    );

    // With AWCC in charge, `custom` is not ufo's.
    let (h, dir) = fresh(Options {
        agents: vec![awccd("active")],
        ..Options::default()
    })
    .await;
    h.mock
        .with_state(|s| s.thermal_profile = ThermalProfile::Custom);
    sample(&h, Some(95.0), 45.0).await;
    assert!(h.mock.writes().is_empty());
    assert!(!release(&h, &StateFiles::new(dir.path()), BOOT_A));
}

#[tokio::test]
async fn a_machine_found_in_custom_goes_back_to_balanced() {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockHal::g15_5530();
    mock.with_state(|s| s.thermal_profile = ThermalProfile::Custom);
    let h = start(&mock, dir.path(), Options::default()).await;
    let manager = h.manager().await;
    manager.set_manual(&custom(&[(1, 51)]), 0).await.unwrap();
    manager
        .set_manual(&ProfileSpecDto::default(), 0)
        .await
        .unwrap();
    assert_eq!(
        mock.with_state(|s| s.thermal_profile),
        ThermalProfile::Balanced
    );
}

#[tokio::test]
async fn full_speed_is_100_percent() {
    let (h, _dir) = fresh(Options::default()).await;
    let scales = h.manager().await.get_fan_scales().await.unwrap();
    assert_eq!(scales.len(), 2);
    for scale in scales {
        assert_eq!(
            scale.full_boost, 100,
            "where the G15 5530 reaches full speed"
        );
        assert_eq!(scale.rpm.len(), 21);
        assert_eq!((scale.rpm[0], scale.rpm[20]), (Some(2300), Some(5000)));
    }
}

#[tokio::test]
async fn curves_of_ufod_0_6_keep_their_speeds() {
    let dir = tempfile::tempdir().unwrap();
    // 0.6.0 stored percentages of the kernel's 0 to 255.
    std::fs::write(
        dir.path().join("cooling-curves.json"),
        r#"[{"fan":2,"sensor":"gpu","points":[{"temperature_c":50,"boost":0},{"temperature_c":60,"boost":25},{"temperature_c":68,"boost":45},{"temperature_c":71,"boost":100}]}]"#,
    )
    .unwrap();
    let h = start(&MockHal::g15_5530(), dir.path(), Options::default()).await;
    let manager = h.manager().await;
    let curve = &manager.get_fan_curves().await.unwrap()[1];
    let percents: Vec<u8> = curve.points.iter().map(|p| p.boost_percent).collect();
    assert_eq!(percents, [0, 64, 100, 100]);
    let saved = std::fs::read_to_string(dir.path().join("cooling-curves.json")).unwrap();
    assert!(saved.contains("\"version\": 2"), "{saved}");

    manager.set_manual(&custom(&[]), 0).await.unwrap();
    sample(&h, Some(50.0), 60.0).await;
    assert_eq!(
        boosts(&h.mock),
        vec![0, 65],
        "at least the 64 that 25 % of 255 gave, in steps of 5 %"
    );
}
