//! Firmware thermal profiles (kernel `platform-profile` class) and fans.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::units::{FanBoost, Percent, Rpm, UnitError};

/// Profiles defined by the kernel `platform-profile` ABI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThermalProfile {
    LowPower,
    Cool,
    Quiet,
    Balanced,
    BalancedPerformance,
    Performance,
    MaxPower,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown thermal profile {0:?}")]
pub struct UnknownThermalProfile(pub String);

impl ThermalProfile {
    pub const ALL: [ThermalProfile; 8] = [
        ThermalProfile::LowPower,
        ThermalProfile::Cool,
        ThermalProfile::Quiet,
        ThermalProfile::Balanced,
        ThermalProfile::BalancedPerformance,
        ThermalProfile::Performance,
        ThermalProfile::MaxPower,
        ThermalProfile::Custom,
    ];

    pub const fn as_kernel_str(self) -> &'static str {
        match self {
            ThermalProfile::LowPower => "low-power",
            ThermalProfile::Cool => "cool",
            ThermalProfile::Quiet => "quiet",
            ThermalProfile::Balanced => "balanced",
            ThermalProfile::BalancedPerformance => "balanced-performance",
            ThermalProfile::Performance => "performance",
            ThermalProfile::MaxPower => "max-power",
            ThermalProfile::Custom => "custom",
        }
    }

    pub fn from_kernel_str(value: &str) -> Option<Self> {
        let value = value.trim();
        Self::ALL.into_iter().find(|p| p.as_kernel_str() == value)
    }

    /// Parses a `choices` attribute (space separated). Returns the known profiles and the
    /// tokens that this build does not recognise.
    pub fn parse_choices(choices: &str) -> (Vec<Self>, Vec<String>) {
        let mut known = Vec::new();
        let mut unknown = Vec::new();
        for token in choices.split_whitespace() {
            match Self::from_kernel_str(token) {
                Some(profile) if !known.contains(&profile) => known.push(profile),
                Some(_) => {}
                None => unknown.push(token.to_owned()),
            }
        }
        (known, unknown)
    }
}

impl fmt::Display for ThermalProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_kernel_str())
    }
}

impl FromStr for ThermalProfile {
    type Err = UnknownThermalProfile;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::from_kernel_str(value).ok_or_else(|| UnknownThermalProfile(value.to_owned()))
    }
}

/// 1-based fan channel, as numbered by the hwmon device that controls it (`fanN_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct FanId(u8);

impl FanId {
    /// For compile-time constants only: channel 0 fails const evaluation.
    pub const fn new_const(channel: u8) -> Self {
        assert!(channel != 0, "fan channels are 1-based");
        Self(channel)
    }

    pub fn new(channel: u8) -> Result<Self, UnitError> {
        if channel == 0 {
            return Err(UnitError::OutOfRange {
                unit: "fan channel",
                value: 0.0,
                min: 1.0,
                max: f64::from(u8::MAX),
            });
        }
        Ok(Self(channel))
    }

    pub const fn channel(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for FanId {
    type Error = UnitError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<FanId> for u8 {
    fn from(value: FanId) -> Self {
        value.0
    }
}

impl fmt::Display for FanId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Static description of a fan discovered on the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanInfo {
    pub id: FanId,
    pub label: Option<String>,
    pub max_rpm: Option<Rpm>,
    pub boost_writable: bool,
}

/// Requested boost for one fan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FanBoostSetting {
    pub fan: FanId,
    pub boost: FanBoost,
}

/// Fan speed as a percentage of the reported maximum, clamped to 100.
///
/// Firmware may spin fans above `fanN_max` (the G15 5530 reads 4991 RPM against a 4800 RPM
/// maximum in G-Mode), so the ratio is clamped rather than rejected.
pub fn fan_percent(rpm: Rpm, max_rpm: Rpm) -> Option<Percent> {
    Percent::ratio_clamped(rpm.get(), max_rpm.get())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_strings_round_trip() {
        for profile in ThermalProfile::ALL {
            assert_eq!(
                ThermalProfile::from_kernel_str(profile.as_kernel_str()),
                Some(profile)
            );
            assert_eq!(profile.to_string().parse::<ThermalProfile>(), Ok(profile));
        }
        assert_eq!(
            ThermalProfile::from_kernel_str("performance\n"),
            Some(ThermalProfile::Performance)
        );
        assert!("turbo".parse::<ThermalProfile>().is_err());
    }

    #[test]
    fn parses_alienware_wmi_choices() {
        let (known, unknown) = ThermalProfile::parse_choices(
            "low-power quiet balanced balanced-performance performance custom\n",
        );
        assert_eq!(
            known,
            vec![
                ThermalProfile::LowPower,
                ThermalProfile::Quiet,
                ThermalProfile::Balanced,
                ThermalProfile::BalancedPerformance,
                ThermalProfile::Performance,
                ThermalProfile::Custom,
            ]
        );
        assert!(unknown.is_empty());
    }

    #[test]
    fn unknown_choices_are_reported_not_dropped_silently() {
        let (known, unknown) = ThermalProfile::parse_choices("quiet hyper balanced quiet");
        assert_eq!(known, vec![ThermalProfile::Quiet, ThermalProfile::Balanced]);
        assert_eq!(unknown, vec!["hyper".to_owned()]);
    }

    #[test]
    fn serde_uses_kernel_names() {
        #[derive(Serialize, Deserialize)]
        struct Doc {
            profile: ThermalProfile,
        }
        let doc: Doc = toml::from_str("profile = \"balanced-performance\"").unwrap();
        assert_eq!(doc.profile, ThermalProfile::BalancedPerformance);
        assert!(
            toml::to_string(&doc)
                .unwrap()
                .contains("balanced-performance")
        );
    }

    #[test]
    fn fan_id_is_one_based() {
        assert!(FanId::new(0).is_err());
        assert_eq!(FanId::new(2).unwrap().channel(), 2);
    }

    #[test]
    fn fan_percent_clamps_overspeed() {
        let max = Rpm::new(4800).unwrap();
        assert_eq!(
            fan_percent(Rpm::new(4991).unwrap(), max).unwrap().get(),
            100
        );
        assert_eq!(fan_percent(Rpm::new(2400).unwrap(), max).unwrap().get(), 50);
        assert!(fan_percent(Rpm::new(100).unwrap(), Rpm::new(0).unwrap()).is_none());
    }
}
