//! User and firmware profiles, and their validation lifecycle.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::gpu::GpuTarget;
use crate::power::CpuPowerLimits;
use crate::thermal::{FanBoostSetting, ThermalProfile};
use crate::units::Watts;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProfileError {
    #[error(
        "invalid profile name {0:?}: use 1 to 32 characters from [a-z0-9_-], starting with a \
         letter or digit"
    )]
    InvalidName(String),
    #[error("profile {0} must be confirmed before it can be validated for boot")]
    NotConfirmed(ProfileName),
    #[error("invalid profile file: {0}")]
    Parse(String),
}

/// Profile identifier, safe to use as a file name: `^[a-z0-9][a-z0-9_-]{0,31}$`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProfileName(String);

impl ProfileName {
    pub const MAX_LEN: usize = 32;

    pub fn new(name: impl Into<String>) -> Result<Self, ProfileError> {
        let name = name.into();
        let bytes = name.as_bytes();
        let valid_first = bytes
            .first()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
        let valid_rest = bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_');
        if !valid_first || !valid_rest || bytes.len() > Self::MAX_LEN {
            return Err(ProfileError::InvalidName(name));
        }
        Ok(Self(name))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ProfileName {
    type Error = ProfileError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<ProfileName> for String {
    fn from(value: ProfileName) -> Self {
        value.0
    }
}

impl fmt::Display for ProfileName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Hardware knobs a profile sets. `None` or empty means "leave unchanged".
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal_profile: Option<ThermalProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turbo: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_limits: Option<CpuPowerLimits>,
    #[serde(default, skip_serializing_if = "GpuTarget::is_empty")]
    pub gpu: GpuTarget,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fan_boost: Vec<FanBoostSetting>,
}

impl ProfileSpec {
    pub fn is_empty(&self) -> bool {
        self.thermal_profile.is_none()
            && self.cpu_limits.is_none()
            && self.turbo.is_none()
            && self.fan_boost.is_empty()
            && self.gpu.is_empty()
    }

    /// True when the spec only selects a firmware-defined profile. Anything else is a custom
    /// configuration, which arms the thermal watchdog.
    pub fn is_firmware_only(&self) -> bool {
        matches!(self.thermal_profile, Some(p) if p != ThermalProfile::Custom)
            && self.cpu_limits.is_none()
            && self.turbo.is_none()
            && self.fan_boost.is_empty()
            && self.gpu.is_empty()
    }
}

/// Values the firmware itself programs. Settings at or below them can only lower power or add
/// cooling, so they are applied without an experiment (ADR-015).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FactoryEnvelope {
    /// Highest CPU limits the firmware programmed.
    pub cpu_limits: Option<CpuPowerLimits>,
    /// Default GPU power limit reported by the driver.
    pub gpu_power_limit: Option<Watts>,
    /// Turbo state the firmware left.
    pub turbo: Option<bool>,
}

impl ProfileSpec {
    /// True when every knob stays within `factory`. Fan boost only adds to the firmware curve
    /// and locked clocks only cap the GPU, so both always qualify; a knob whose factory value is
    /// unknown never does.
    pub fn within_factory(&self, factory: &FactoryEnvelope) -> bool {
        let cpu = self.cpu_limits.is_none_or(|limits| {
            factory
                .cpu_limits
                .is_some_and(|f| limits.pl1() <= f.pl1() && limits.pl2() <= f.pl2())
        });
        let gpu = self
            .gpu
            .power_limit
            .is_none_or(|limit| factory.gpu_power_limit.is_some_and(|f| limit <= f));
        let turbo = match self.turbo {
            None | Some(false) => true,
            Some(true) => factory.turbo == Some(true),
        };
        cpu && gpu && turbo
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileStatus {
    /// Created or modified, never confirmed in an experiment.
    #[default]
    Draft,
    /// Survived an experiment and was explicitly confirmed by the user.
    Confirmed,
    /// Confirmed and explicitly allowed to be restored at boot.
    BootValidated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: ProfileName,
    #[serde(default)]
    status: ProfileStatus,
    pub spec: ProfileSpec,
}

impl Profile {
    pub fn new(name: ProfileName, spec: ProfileSpec) -> Self {
        Self {
            name,
            status: ProfileStatus::Draft,
            spec,
        }
    }

    /// Built-in profile that only selects a firmware thermal profile. Firmware profiles are
    /// considered safe to restore at boot; `custom` is not offered as a built-in because it
    /// only makes sense together with explicit fan settings.
    pub fn firmware(profile: ThermalProfile) -> Option<Self> {
        if profile == ThermalProfile::Custom {
            return None;
        }
        let name = ProfileName::new(profile.as_kernel_str()).ok()?;
        Some(Self {
            name,
            status: ProfileStatus::BootValidated,
            spec: ProfileSpec {
                thermal_profile: Some(profile),
                ..ProfileSpec::default()
            },
        })
    }

    pub const fn status(&self) -> ProfileStatus {
        self.status
    }

    pub fn is_boot_validated(&self) -> bool {
        self.status == ProfileStatus::BootValidated
    }

    /// Replacing the knobs invalidates any previous confirmation.
    pub fn update_spec(&mut self, spec: ProfileSpec) {
        if spec != self.spec {
            self.spec = spec;
            self.status = ProfileStatus::Draft;
        }
    }

    pub fn confirm(&mut self) {
        if self.status == ProfileStatus::Draft {
            self.status = ProfileStatus::Confirmed;
        }
    }

    pub fn set_boot_validated(&mut self, validated: bool) -> Result<(), ProfileError> {
        match (validated, self.status) {
            (true, ProfileStatus::Draft) => Err(ProfileError::NotConfirmed(self.name.clone())),
            (true, _) => {
                self.status = ProfileStatus::BootValidated;
                Ok(())
            }
            (false, ProfileStatus::BootValidated) => {
                self.status = ProfileStatus::Confirmed;
                Ok(())
            }
            (false, _) => Ok(()),
        }
    }

    pub fn from_toml_str(text: &str) -> Result<Self, ProfileError> {
        toml::from_str(text).map_err(|e| ProfileError::Parse(e.to_string()))
    }

    pub fn to_toml_string(&self) -> Result<String, ProfileError> {
        toml::to_string(self).map_err(|e| ProfileError::Parse(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::GpuClockRange;
    use crate::thermal::FanId;
    use crate::units::{ClockMhz, FanBoost, Watts};

    fn name(value: &str) -> ProfileName {
        ProfileName::new(value).unwrap()
    }

    fn full_spec() -> ProfileSpec {
        ProfileSpec {
            thermal_profile: Some(ThermalProfile::Custom),
            cpu_limits: Some(
                CpuPowerLimits::new(
                    Watts::from_watts(35.0).unwrap(),
                    Watts::from_watts(45.0).unwrap(),
                )
                .unwrap(),
            ),
            turbo: Some(false),
            fan_boost: vec![FanBoostSetting {
                fan: FanId::new(1).unwrap(),
                boost: FanBoost::new(128),
            }],
            gpu: GpuTarget {
                power_limit: Some(Watts::from_watts(50.0).unwrap()),
                locked_clocks: Some(
                    GpuClockRange::new(ClockMhz::new(210).unwrap(), ClockMhz::new(1500).unwrap())
                        .unwrap(),
                ),
            },
        }
    }

    fn factory() -> FactoryEnvelope {
        FactoryEnvelope {
            cpu_limits: Some(
                CpuPowerLimits::new(
                    Watts::from_watts(60.0).unwrap(),
                    Watts::from_watts(80.0).unwrap(),
                )
                .unwrap(),
            ),
            gpu_power_limit: Some(Watts::from_watts(60.0).unwrap()),
            turbo: Some(true),
        }
    }

    fn cpu(pl1: f64, pl2: f64) -> Option<CpuPowerLimits> {
        Some(
            CpuPowerLimits::new(
                Watts::from_watts(pl1).unwrap(),
                Watts::from_watts(pl2).unwrap(),
            )
            .unwrap(),
        )
    }

    #[test]
    fn lower_power_more_cooling_and_capped_clocks_stay_within_factory() {
        assert!(full_spec().within_factory(&factory()));
        assert!(ProfileSpec::default().within_factory(&FactoryEnvelope::default()));
        let at_factory = ProfileSpec {
            cpu_limits: cpu(60.0, 80.0),
            turbo: Some(true),
            ..ProfileSpec::default()
        };
        assert!(at_factory.within_factory(&factory()));
        let fans_only = ProfileSpec {
            gpu: GpuTarget::default(),
            cpu_limits: None,
            turbo: None,
            ..full_spec()
        };
        assert!(fans_only.within_factory(&FactoryEnvelope::default()));
    }

    #[test]
    fn anything_above_factory_is_not_within() {
        let pl1_above = ProfileSpec {
            cpu_limits: cpu(61.0, 80.0),
            ..ProfileSpec::default()
        };
        let pl2_above = ProfileSpec {
            cpu_limits: cpu(40.0, 81.0),
            ..ProfileSpec::default()
        };
        let gpu_above = ProfileSpec {
            gpu: GpuTarget {
                power_limit: Some(Watts::from_watts(61.0).unwrap()),
                locked_clocks: None,
            },
            ..ProfileSpec::default()
        };
        for spec in [pl1_above, pl2_above, gpu_above] {
            assert!(!spec.within_factory(&factory()), "{spec:?}");
        }
        let turbo_on = ProfileSpec {
            turbo: Some(true),
            ..ProfileSpec::default()
        };
        let firmware_without_turbo = FactoryEnvelope {
            turbo: Some(false),
            ..factory()
        };
        assert!(!turbo_on.within_factory(&firmware_without_turbo));
    }

    #[test]
    fn unknown_factory_values_are_not_within() {
        let mut spec = full_spec();
        spec.gpu.power_limit = None;
        let no_cpu = FactoryEnvelope {
            cpu_limits: None,
            ..factory()
        };
        assert!(!spec.within_factory(&no_cpu));
        let gpu_only = ProfileSpec {
            gpu: full_spec().gpu,
            ..ProfileSpec::default()
        };
        let no_gpu = FactoryEnvelope {
            gpu_power_limit: None,
            ..factory()
        };
        assert!(!gpu_only.within_factory(&no_gpu));
        let turbo_on = ProfileSpec {
            turbo: Some(true),
            ..ProfileSpec::default()
        };
        assert!(!turbo_on.within_factory(&FactoryEnvelope::default()));
    }

    #[test]
    fn profile_names_are_file_name_safe() {
        assert!(ProfileName::new("silencioso").is_ok());
        assert!(ProfileName::new("balanced-performance").is_ok());
        assert!(ProfileName::new("perfil_2").is_ok());
        for bad in [
            "",
            "-x",
            "_x",
            "Upper",
            "a b",
            "../etc",
            "a/b",
            "ação",
            &"a".repeat(33),
        ] {
            assert!(ProfileName::new(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn status_lifecycle() {
        let mut profile = Profile::new(name("teste"), full_spec());
        assert_eq!(profile.status(), ProfileStatus::Draft);
        assert_eq!(
            profile.set_boot_validated(true),
            Err(ProfileError::NotConfirmed(name("teste")))
        );
        profile.confirm();
        assert_eq!(profile.status(), ProfileStatus::Confirmed);
        profile.set_boot_validated(true).unwrap();
        assert!(profile.is_boot_validated());
        profile.confirm();
        assert!(profile.is_boot_validated());
        profile.set_boot_validated(false).unwrap();
        assert_eq!(profile.status(), ProfileStatus::Confirmed);
    }

    #[test]
    fn changing_the_spec_requires_reconfirmation() {
        let mut profile = Profile::new(name("teste"), full_spec());
        profile.confirm();
        profile.set_boot_validated(true).unwrap();
        profile.update_spec(full_spec());
        assert!(
            profile.is_boot_validated(),
            "identical spec keeps the status"
        );
        profile.update_spec(ProfileSpec {
            turbo: Some(true),
            ..full_spec()
        });
        assert_eq!(profile.status(), ProfileStatus::Draft);
    }

    #[test]
    fn firmware_only_detection() {
        let firmware = Profile::firmware(ThermalProfile::Quiet).unwrap();
        assert!(firmware.spec.is_firmware_only());
        assert!(firmware.is_boot_validated());
        assert_eq!(firmware.name.as_str(), "quiet");
        assert!(Profile::firmware(ThermalProfile::Custom).is_none());
        assert!(!full_spec().is_firmware_only());
        assert!(
            !ProfileSpec {
                thermal_profile: Some(ThermalProfile::Custom),
                ..ProfileSpec::default()
            }
            .is_firmware_only()
        );
        assert!(ProfileSpec::default().is_empty());
    }

    #[test]
    fn toml_round_trip_and_strictness() {
        let mut profile = Profile::new(name("silencioso"), full_spec());
        profile.confirm();
        let text = profile.to_toml_string().unwrap();
        assert_eq!(Profile::from_toml_str(&text).unwrap(), profile);

        let invalid_limits = "name = \"x\"\n[spec.cpu_limits]\npl1_w = 50\npl2_w = 40\n";
        assert!(Profile::from_toml_str(invalid_limits).is_err());
        let unknown_field = "name = \"x\"\n[spec]\nvoltage_offset_mv = -100\n";
        assert!(Profile::from_toml_str(unknown_field).is_err());
        let bad_name = "name = \"../../etc/passwd\"\n[spec]\n";
        assert!(Profile::from_toml_str(bad_name).is_err());
    }
}
