//! The files under packaging/ must agree with the code: bus name, interfaces, polkit actions
//! and the default safety policy.
#![cfg(test)]

use std::fs;
use std::path::PathBuf;

use ufo_core::dbus::{BUS_NAME, MANAGER_INTERFACE, TELEMETRY_INTERFACE};
use ufo_core::safety::SafetyPolicy;
use ufo_daemon::authz::Action;

fn packaging(relative: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packaging")
        .join(relative);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn the_shipped_safety_policy_is_the_built_in_default() {
    let shipped = SafetyPolicy::from_toml_str(&packaging("config/safety.toml")).unwrap();
    assert_eq!(shipped, SafetyPolicy::default());
}

#[test]
fn polkit_defines_every_action_with_the_documented_defaults() {
    let policy = packaging("polkit/io.github.lucastelso.ufo.policy");
    for (action, allow_active) in [
        (Action::ApplyProfile, "yes"),
        (Action::Tune, "yes"),
        (Action::Experiment, "auth_admin_keep"),
        (Action::ManageProfiles, "auth_admin_keep"),
    ] {
        let start = policy
            .find(&format!("<action id=\"{}\">", action.id()))
            .unwrap_or_else(|| panic!("{} missing", action.id()));
        let block = &policy[start..start + policy[start..].find("</action>").unwrap()];
        assert!(
            block.contains(&format!("<allow_active>{allow_active}</allow_active>")),
            "{}",
            action.id()
        );
        assert!(block.contains("<allow_any>auth_admin</allow_any>"));
        assert!(block.contains("<allow_inactive>auth_admin</allow_inactive>"));
    }
    assert_eq!(policy.matches("<action id=").count(), 4);
}

#[test]
fn the_bus_policy_lets_only_root_own_the_name_and_anyone_call_it() {
    let conf = packaging("polkit/io.github.lucastelso.Ufo1.conf");
    let root = &conf[conf.find("<policy user=\"root\">").unwrap()..];
    assert!(root.contains(&format!("<allow own=\"{BUS_NAME}\"/>")));
    assert_eq!(conf.matches("<allow own=").count(), 1);
    for interface in [MANAGER_INTERFACE, TELEMETRY_INTERFACE] {
        assert!(
            conf.contains(&format!("send_interface=\"{interface}\"")),
            "{interface}"
        );
    }
}

#[test]
fn activation_starts_the_hardened_unit() {
    let activation = packaging("polkit/io.github.lucastelso.Ufo1.service");
    assert!(activation.contains(&format!("Name={BUS_NAME}\n")));
    assert!(activation.contains("SystemdService=ufod.service\n"));

    let unit = packaging("systemd/ufod.service");
    for line in [
        &format!("BusName={BUS_NAME}"),
        "Type=notify",
        "WatchdogSec=",
        "ProtectSystem=strict",
        "ProtectHome=yes",
        "PrivateTmp=yes",
        "NoNewPrivileges=yes",
        "PrivateNetwork=yes",
        "DevicePolicy=closed",
        "ExecStopPost=-/usr/bin/ufod --release-fans",
        "StateDirectory=ufo",
    ] {
        assert!(
            unit.lines().any(|l| l.starts_with(line)),
            "ufod.service lacks {line}"
        );
    }
}

/// The daemon looks for this code, and may open no input device but the internal keyboard.
#[test]
fn the_g_key_gets_its_code_and_its_device() {
    let hwdb = packaging("udev/61-ufo-gkey.hwdb");
    assert!(hwdb.contains(&format!(
        "\n KEYBOARD_KEY_68=!{}\n",
        ufo_hal::gkey::KEY_PERFORMANCE
    )));
    let unit = packaging("systemd/ufod.service");
    let devices: Vec<&str> = unit
        .lines()
        .filter_map(|line| line.strip_prefix("DeviceAllow="))
        .collect();
    assert_eq!(
        devices,
        [
            "char-nvidia rw",
            "/dev/input/by-path/platform-i8042-serio-0-event-kbd r"
        ]
    );
}

/// Menus show the generic name under "ufo", the only hint of what the app is for.
#[test]
fn the_application_menu_names_the_supported_laptops() {
    let entry = packaging("desktop/io.github.lucastelso.ufo.desktop");
    for key in [
        "GenericName=",
        "GenericName[pt_BR]=",
        "Comment=",
        "Comment[pt_BR]=",
    ] {
        let line = entry.lines().find(|l| l.starts_with(key)).unwrap();
        assert!(line.contains("Dell G-Series"), "{line}");
    }
}

/// packaging/bump-version.sh changes them together.
#[test]
fn every_manifest_has_the_same_version() {
    for manifest in ["src-tauri/tauri.conf.json", "package.json"] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/gui")
            .join(manifest);
        let json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"), "{manifest}");
    }
}

/// Every system file and binary must ship in both the .rpm and the .deb.
#[test]
fn rpm_and_deb_ship_the_same_files() {
    let manifest: toml::Table = toml::from_str(
        &fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap(),
    )
    .unwrap();
    let metadata = &manifest["package"]["metadata"];
    let deb: Vec<String> = metadata["deb"]["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|asset| asset[0].as_str().unwrap().to_owned())
        .collect();
    let rpm: Vec<String> = metadata["generate-rpm"]["assets"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|asset| {
            asset
                .get("source")
                .and_then(|s| s.as_str())
                .map(str::to_owned)
        })
        .collect();

    let mut required: Vec<String> = ["ufod", "ufoctl", "ufo-gui"]
        .iter()
        .map(|bin| format!("target/release/{bin}"))
        .collect();
    for dir in ["systemd", "polkit", "config", "desktop", "udev"] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../packaging")
            .join(dir);
        for entry in fs::read_dir(path).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            required.push(format!("../../packaging/{dir}/{name}"));
        }
    }
    for file in &required {
        assert!(deb.contains(file), "the .deb lacks {file}");
        assert!(rpm.contains(file), "the .rpm lacks {file}");
    }
}
