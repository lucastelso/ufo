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
    assert_eq!(policy.matches("<action id=").count(), 3);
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
        "StateDirectory=ufo",
    ] {
        assert!(
            unit.lines().any(|l| l.starts_with(line)),
            "ufod.service lacks {line}"
        );
    }
}
