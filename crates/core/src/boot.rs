//! Boot-time restore policy: the last mode comes back only when it is explicitly
//! boot-validated or the user turned on "remember my mode", guarded by a sentinel that detects
//! boots that died shortly after a restore.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::profile::{Profile, ProfileName, ProfileStatus};

/// How long the system must stay up after a boot restore before the sentinel is cleared.
pub const BOOT_STABILIZATION: Duration = Duration::from_secs(120);

/// How long a restored platform profile is held against other programs after the restore and
/// after each login: tuned and the desktop apply their own profile at those moments without the
/// user asking for it.
pub const STARTUP_HOLD: Duration = Duration::from_secs(60);

/// Written before restoring a mode at boot and removed after [`BOOT_STABILIZATION`] or a clean
/// stop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootSentinel {
    pub boot_id: String,
    /// `None` for manual settings.
    #[serde(default)]
    pub profile: Option<ProfileName>,
}

/// What the user last chose and kept.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LastMode<'a> {
    Profile(&'a Profile),
    /// Settings without a profile, from live control or a confirmed experiment.
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootDecision {
    Restore,
    /// ufod restarted while the mode was in force: the machine still runs it, so ufod takes it
    /// up again, whatever the rules for a boot say.
    Resume,
    /// ufod restarted, but the mode that was in force can no longer be applied. Nothing may stay
    /// programmed without the watchdog, so the firmware values come back.
    Release,
    SkipObserveOnly,
    SkipNoMode,
    /// Neither boot-validated nor covered by "remember my mode".
    SkipNotAllowed,
    /// A sentinel from an earlier boot survived: that boot ended before the restored mode was
    /// considered stable.
    SkipPreviousBootFailed(Option<ProfileName>),
}

/// `remember` is the user's explicit "remember my mode" switch. It never covers drafts, which
/// nobody has confirmed. `in_force` tells that the last mode was chosen during this very boot.
pub fn decide_boot_restore(
    last: Option<LastMode<'_>>,
    remember: bool,
    sentinel: Option<&BootSentinel>,
    current_boot_id: &str,
    in_force: bool,
    observe_only: bool,
) -> BootDecision {
    if observe_only {
        return BootDecision::SkipObserveOnly;
    }
    if in_force {
        return match last {
            Some(LastMode::Profile(profile)) if profile.status() == ProfileStatus::Draft => {
                BootDecision::Release
            }
            Some(_) => BootDecision::Resume,
            None => BootDecision::Release,
        };
    }
    if let Some(sentinel) = sentinel
        && sentinel.boot_id.trim() != current_boot_id.trim()
    {
        return BootDecision::SkipPreviousBootFailed(sentinel.profile.clone());
    }
    let allowed = match last {
        None => return BootDecision::SkipNoMode,
        Some(LastMode::Profile(profile)) => match profile.status() {
            ProfileStatus::BootValidated => true,
            ProfileStatus::Confirmed => remember,
            ProfileStatus::Draft => false,
        },
        Some(LastMode::Manual) => remember,
    };
    if allowed {
        BootDecision::Restore
    } else {
        BootDecision::SkipNotAllowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::CpuPowerLimits;
    use crate::profile::ProfileSpec;
    use crate::thermal::ThermalProfile;
    use crate::units::Watts;

    const BOOT: &str = "4f1c2b4e-0000-4000-8000-000000000001";
    const OTHER_BOOT: &str = "4f1c2b4e-0000-4000-8000-000000000002";

    fn custom_profile() -> Profile {
        Profile::new(
            ProfileName::new("frio").unwrap(),
            ProfileSpec {
                cpu_limits: Some(
                    CpuPowerLimits::new(
                        Watts::from_watts(35.0).unwrap(),
                        Watts::from_watts(45.0).unwrap(),
                    )
                    .unwrap(),
                ),
                ..ProfileSpec::default()
            },
        )
    }

    fn decide(last: Option<LastMode<'_>>, remember: bool) -> BootDecision {
        decide_boot_restore(last, remember, None, BOOT, false, false)
    }

    #[test]
    fn drafts_are_never_restored() {
        let draft = custom_profile();
        for remember in [false, true] {
            assert_eq!(
                decide(Some(LastMode::Profile(&draft)), remember),
                BootDecision::SkipNotAllowed
            );
        }
    }

    #[test]
    fn confirmed_profiles_and_manual_settings_need_the_switch() {
        let mut confirmed = custom_profile();
        confirmed.confirm();
        for last in [LastMode::Profile(&confirmed), LastMode::Manual] {
            assert_eq!(decide(Some(last), false), BootDecision::SkipNotAllowed);
            assert_eq!(decide(Some(last), true), BootDecision::Restore);
        }
    }

    #[test]
    fn boot_validated_profile_is_restored_without_the_switch() {
        let mut profile = custom_profile();
        profile.confirm();
        profile.set_boot_validated(true).unwrap();
        assert_eq!(
            decide(Some(LastMode::Profile(&profile)), false),
            BootDecision::Restore
        );
        let firmware = Profile::firmware(ThermalProfile::Quiet).unwrap();
        assert_eq!(
            decide(Some(LastMode::Profile(&firmware)), false),
            BootDecision::Restore
        );
    }

    #[test]
    fn stale_sentinel_blocks_the_restore() {
        let mut profile = custom_profile();
        profile.confirm();
        let last = Some(LastMode::Profile(&profile));
        let sentinel = |boot: &str| BootSentinel {
            boot_id: boot.to_owned(),
            profile: Some(profile.name.clone()),
        };
        assert_eq!(
            decide_boot_restore(last, true, Some(&sentinel(OTHER_BOOT)), BOOT, false, false),
            BootDecision::SkipPreviousBootFailed(Some(profile.name.clone()))
        );
        assert_eq!(
            decide_boot_restore(last, true, Some(&sentinel(BOOT)), BOOT, false, false),
            BootDecision::Restore,
            "a daemon restart within the same boot may restore again"
        );
    }

    #[test]
    fn a_mode_in_force_outlives_a_restart_of_the_daemon() {
        fn resume(last: Option<LastMode<'_>>) -> BootDecision {
            decide_boot_restore(last, false, None, BOOT, true, false)
        }
        let mut profile = custom_profile();
        assert_eq!(
            resume(Some(LastMode::Profile(&profile))),
            BootDecision::Release,
            "edited since, so nobody has confirmed it"
        );
        profile.confirm();
        assert_eq!(
            resume(Some(LastMode::Profile(&profile))),
            BootDecision::Resume
        );
        assert_eq!(resume(Some(LastMode::Manual)), BootDecision::Resume);
        assert_eq!(resume(None), BootDecision::Release);
    }

    #[test]
    fn observe_only_and_missing_mode() {
        assert_eq!(
            decide_boot_restore(Some(LastMode::Manual), true, None, BOOT, true, true),
            BootDecision::SkipObserveOnly
        );
        assert_eq!(decide(None, true), BootDecision::SkipNoMode);
    }

    #[test]
    fn sentinels_parse_with_and_without_a_profile() {
        let old: BootSentinel = toml::from_str("boot_id = \"x\"\nprofile = \"frio\"").unwrap();
        assert_eq!(old.profile, Some(ProfileName::new("frio").unwrap()));
        let manual: BootSentinel = toml::from_str("boot_id = \"x\"").unwrap();
        assert_eq!(manual.profile, None);
    }
}
