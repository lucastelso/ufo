//! The G key against the mock HAL: a socket stands in for the filtered keyboard.
#![cfg(test)]

mod common;

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Harness, Options, awccd, error_name, start};
use ufo_core::dbus::{FanBoostDto, GKeyDto, ProfileSpecDto};
use ufo_core::hal::HalError;
use ufo_core::thermal::ThermalProfile;
use ufo_daemon::gkey::{self, GKeySource};
use ufo_hal::gkey::KEY_PERFORMANCE;
use ufo_hal::mock::MockHal;

/// Keeps the writing end of the descriptor opened last.
#[derive(Clone, Default)]
struct FakeKey {
    missing: bool,
    denied: bool,
    keyboard: Arc<Mutex<Option<UnixStream>>>,
}

impl GKeySource for FakeKey {
    fn exists(&self) -> bool {
        !self.missing
    }

    fn open(&self) -> Result<File, HalError> {
        if self.denied {
            return Err(HalError::PermissionDenied("/dev/input/event2".to_owned()));
        }
        let (ours, theirs) = UnixStream::pair().unwrap();
        theirs.set_nonblocking(true).unwrap();
        *self.keyboard.lock().unwrap() = Some(ours);
        Ok(File::from(OwnedFd::from(theirs)))
    }
}

impl FakeKey {
    fn press(&self) {
        let mut events = Vec::new();
        for (kind, code, value) in [
            (1_u16, KEY_PERFORMANCE, 1_i32),
            (0, 0, 0),
            (1, KEY_PERFORMANCE, 0),
            (0, 0, 0),
        ] {
            events.extend([0; 16]);
            events.extend(kind.to_ne_bytes());
            events.extend(code.to_ne_bytes());
            events.extend(value.to_ne_bytes());
        }
        let keyboard = self.keyboard.lock().unwrap();
        keyboard.as_ref().unwrap().write_all(&events).unwrap();
    }
}

async fn listening(options: Options, key: FakeKey) -> (Harness, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let h = start(&MockHal::g15_5530(), dir.path(), options).await;
    tokio::spawn(gkey::watch(h.daemon.clone(), key));
    (h, dir)
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    for _ in 0..500 {
        if done().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what} did not happen");
}

async fn profile_becomes(h: &Harness, profile: ThermalProfile) {
    until(&format!("switching to {profile}"), async || {
        h.mock.with_state(|s| s.thermal_profile) == profile
    })
    .await;
}

async fn status_becomes(h: &Harness, expected: GKeyDto) {
    let manager = h.manager().await;
    until(&format!("{expected:?}"), async || {
        manager.get_g_key().await.unwrap() == expected
    })
    .await;
}

fn status(enabled: bool, available: bool, problem: &str) -> GKeyDto {
    GKeyDto {
        enabled,
        available,
        problem: problem.to_owned(),
    }
}

/// Longer than the debounce.
async fn pause() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

#[tokio::test]
async fn pressing_the_key_switches_g_mode_on_and_back() {
    let key = FakeKey::default();
    let (h, _dir) = listening(Options::default(), key.clone()).await;
    status_becomes(&h, status(true, true, "")).await;
    let manager = h.manager().await;
    let fans = ProfileSpecDto {
        thermal_profile: Some("custom".to_owned()),
        fan_boost: vec![FanBoostDto { fan: 1, boost: 128 }],
        ..ProfileSpecDto::default()
    };
    manager.set_manual(&fans, 0).await.unwrap();

    key.press();
    key.press();
    profile_becomes(&h, ThermalProfile::Performance).await;
    pause().await;
    assert_eq!(
        h.mock.with_state(|s| s.thermal_profile),
        ThermalProfile::Performance,
        "two quick presses count as one"
    );

    key.press();
    profile_becomes(&h, ThermalProfile::Custom).await;
    until("the manual settings", async || {
        let active = manager.get_state().await.unwrap().active_profile;
        active.is_some_and(|a| a.name.is_empty() && a.spec == fans)
    })
    .await;
}

#[tokio::test]
async fn the_switch_closes_the_keyboard() {
    let key = FakeKey::default();
    let (h, dir) = listening(Options::default(), key.clone()).await;
    status_becomes(&h, status(true, true, "")).await;
    let manager = h.manager().await;
    manager.set_g_key(false).await.unwrap();
    status_becomes(&h, status(false, true, "")).await;
    until("closing the keyboard", async || {
        let keyboard = key.keyboard.lock().unwrap();
        keyboard.as_ref().unwrap().write_all(&[0; 24]).is_err()
    })
    .await;

    let settings = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
    assert!(settings.contains("\"g_key\": false"), "{settings}");
    assert!(
        !manager.get_remember_mode().await.unwrap(),
        "untouched by the other switch"
    );

    manager.set_g_key(true).await.unwrap();
    until("listening again", async || {
        let keyboard = key.keyboard.lock().unwrap();
        keyboard.as_ref().unwrap().write_all(&[0; 24]).is_ok()
    })
    .await;
    h.mock
        .with_state(|s| s.thermal_profile = ThermalProfile::Quiet);
    key.press();
    profile_becomes(&h, ThermalProfile::Performance).await;
}

#[tokio::test]
async fn problems_are_reported() {
    let denied = FakeKey {
        denied: true,
        ..FakeKey::default()
    };
    let (h, _dir) = listening(Options::default(), denied).await;
    status_becomes(
        &h,
        status(true, true, "permission denied: /dev/input/event2"),
    )
    .await;

    let missing = FakeKey {
        missing: true,
        ..FakeKey::default()
    };
    let (h, _dir) = listening(Options::default(), missing).await;
    status_becomes(&h, status(true, false, "")).await;
}

#[tokio::test]
async fn observe_only_ignores_the_key_and_the_switch_needs_authorization() {
    let key = FakeKey::default();
    let options = Options {
        agents: vec![awccd("active")],
        granted: BTreeSet::new(),
        ..Options::default()
    };
    let (h, _dir) = listening(options, key.clone()).await;
    status_becomes(&h, status(true, true, "")).await;
    h.mock
        .with_state(|s| s.thermal_profile = ThermalProfile::Quiet);
    key.press();
    pause().await;
    assert!(h.mock.writes().is_empty());
    assert_eq!(
        error_name(h.manager().await.set_g_key(false).await),
        "io.github.lucastelso.Ufo1.Error.NotAuthorized"
    );
}
