//! Boot-time restore policy: only explicitly boot-validated profiles are restored, guarded by
//! a sentinel that detects boots that died shortly after a restore.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::profile::{Profile, ProfileName};

/// How long the system must stay up after a boot restore before the sentinel is cleared.
pub const BOOT_STABILIZATION: Duration = Duration::from_secs(120);

/// Written before restoring a profile at boot and removed after [`BOOT_STABILIZATION`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootSentinel {
    pub boot_id: String,
    pub profile: ProfileName,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootDecision {
    Restore(ProfileName),
    SkipObserveOnly,
    SkipNoProfile,
    SkipNotBootValidated(ProfileName),
    /// A sentinel from an earlier boot survived: that boot ended before the restored profile
    /// was considered stable.
    SkipPreviousBootFailed(ProfileName),
}

pub fn decide_boot_restore(
    last_active: Option<&Profile>,
    sentinel: Option<&BootSentinel>,
    current_boot_id: &str,
    observe_only: bool,
) -> BootDecision {
    if observe_only {
        return BootDecision::SkipObserveOnly;
    }
    if let Some(sentinel) = sentinel
        && sentinel.boot_id.trim() != current_boot_id.trim()
    {
        return BootDecision::SkipPreviousBootFailed(sentinel.profile.clone());
    }
    let Some(profile) = last_active else {
        return BootDecision::SkipNoProfile;
    };
    if !profile.is_boot_validated() {
        return BootDecision::SkipNotBootValidated(profile.name.clone());
    }
    BootDecision::Restore(profile.name.clone())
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

    #[test]
    fn experimental_and_merely_confirmed_profiles_are_never_restored() {
        let mut profile = custom_profile();
        assert_eq!(
            decide_boot_restore(Some(&profile), None, BOOT, false),
            BootDecision::SkipNotBootValidated(profile.name.clone())
        );
        profile.confirm();
        assert_eq!(
            decide_boot_restore(Some(&profile), None, BOOT, false),
            BootDecision::SkipNotBootValidated(profile.name.clone())
        );
    }

    #[test]
    fn boot_validated_profile_is_restored() {
        let mut profile = custom_profile();
        profile.confirm();
        profile.set_boot_validated(true).unwrap();
        assert_eq!(
            decide_boot_restore(Some(&profile), None, BOOT, false),
            BootDecision::Restore(profile.name.clone())
        );
        let firmware = Profile::firmware(ThermalProfile::Quiet).unwrap();
        assert_eq!(
            decide_boot_restore(Some(&firmware), None, BOOT, false),
            BootDecision::Restore(firmware.name.clone())
        );
    }

    #[test]
    fn stale_sentinel_blocks_the_restore() {
        let mut profile = custom_profile();
        profile.confirm();
        profile.set_boot_validated(true).unwrap();
        let sentinel = BootSentinel {
            boot_id: OTHER_BOOT.to_owned(),
            profile: profile.name.clone(),
        };
        assert_eq!(
            decide_boot_restore(Some(&profile), Some(&sentinel), BOOT, false),
            BootDecision::SkipPreviousBootFailed(profile.name.clone())
        );
        let same_boot = BootSentinel {
            boot_id: BOOT.to_owned(),
            profile: profile.name.clone(),
        };
        assert_eq!(
            decide_boot_restore(Some(&profile), Some(&same_boot), BOOT, false),
            BootDecision::Restore(profile.name.clone()),
            "a daemon restart within the same boot may restore again"
        );
    }

    #[test]
    fn observe_only_and_missing_profile() {
        let mut profile = custom_profile();
        profile.confirm();
        profile.set_boot_validated(true).unwrap();
        assert_eq!(
            decide_boot_restore(Some(&profile), None, BOOT, true),
            BootDecision::SkipObserveOnly
        );
        assert_eq!(
            decide_boot_restore(None, None, BOOT, false),
            BootDecision::SkipNoProfile
        );
    }
}
