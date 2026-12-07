//! CPU package power limits (Intel RAPL), power ranges, energy accounting and power source.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::units::Watts;

/// Largest difference accepted between a written power limit and its read-back value.
///
/// RAPL stores limits in hardware power units (commonly 1/8 W), so the kernel may report a
/// slightly different value than the one written.
pub const POWER_READBACK_TOLERANCE_MILLIWATTS: u32 = 250;

pub fn power_matches(expected: Watts, actual: Watts) -> bool {
    expected.abs_diff_milliwatts(actual) <= POWER_READBACK_TOLERANCE_MILLIWATTS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PowerLimitError {
    #[error("power limits must be greater than zero")]
    Zero,
    #[error("PL2 ({pl2}) must be greater than or equal to PL1 ({pl1})")]
    Pl2BelowPl1 { pl1: Watts, pl2: Watts },
    #[error("range minimum {min} is greater than its maximum {max}")]
    InvertedRange { min: Watts, max: Watts },
}

/// Sustained (PL1) and short-term (PL2) package power limits. Invariant: `0 < PL1 <= PL2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "CpuPowerLimitsRepr", into = "CpuPowerLimitsRepr")]
pub struct CpuPowerLimits {
    pl1: Watts,
    pl2: Watts,
}

impl CpuPowerLimits {
    pub fn new(pl1: Watts, pl2: Watts) -> Result<Self, PowerLimitError> {
        if pl1 == Watts::ZERO || pl2 == Watts::ZERO {
            return Err(PowerLimitError::Zero);
        }
        if pl2 < pl1 {
            return Err(PowerLimitError::Pl2BelowPl1 { pl1, pl2 });
        }
        Ok(Self { pl1, pl2 })
    }

    pub const fn pl1(&self) -> Watts {
        self.pl1
    }

    pub const fn pl2(&self) -> Watts {
        self.pl2
    }
}

impl fmt::Display for CpuPowerLimits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PL1 {} / PL2 {}", self.pl1, self.pl2)
    }
}

/// Serialized form of [`CpuPowerLimits`], with explicit units in the field names.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CpuPowerLimitsRepr {
    pub pl1_w: Watts,
    pub pl2_w: Watts,
}

impl TryFrom<CpuPowerLimitsRepr> for CpuPowerLimits {
    type Error = PowerLimitError;

    fn try_from(repr: CpuPowerLimitsRepr) -> Result<Self, Self::Error> {
        Self::new(repr.pl1_w, repr.pl2_w)
    }
}

impl From<CpuPowerLimits> for CpuPowerLimitsRepr {
    fn from(limits: CpuPowerLimits) -> Self {
        Self {
            pl1_w: limits.pl1,
            pl2_w: limits.pl2,
        }
    }
}

/// Inclusive power range. Invariant: `min <= max`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WattRange {
    min: Watts,
    max: Watts,
}

impl WattRange {
    /// For compile-time constants only: an inverted range fails const evaluation.
    pub const fn new_const(min: Watts, max: Watts) -> Self {
        assert!(
            min.as_milliwatts() <= max.as_milliwatts(),
            "inverted power range"
        );
        Self { min, max }
    }

    pub fn new(min: Watts, max: Watts) -> Result<Self, PowerLimitError> {
        if min > max {
            return Err(PowerLimitError::InvertedRange { min, max });
        }
        Ok(Self { min, max })
    }

    pub const fn min(&self) -> Watts {
        self.min
    }

    pub const fn max(&self) -> Watts {
        self.max
    }

    pub fn contains(&self, value: Watts) -> bool {
        self.min <= value && value <= self.max
    }
}

impl fmt::Display for WattRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}, {}]", self.min, self.max)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RaplInterface {
    /// `intel-rapl:N` zones, backed by `MSR_PKG_POWER_LIMIT`.
    Msr,
    /// `intel-rapl-mmio:N` zones, backed by the processor thermal device MMIO registers.
    Mmio,
}

/// Limits currently programmed into one RAPL interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RaplZoneLimits {
    pub pl1: Watts,
    pub pl2: Option<Watts>,
}

/// Limits read from every RAPL interface present on the package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CpuPowerState {
    pub msr: Option<RaplZoneLimits>,
    pub mmio: Option<RaplZoneLimits>,
}

impl CpuPowerState {
    /// Limits actually enforced: the package honours the most restrictive value programmed in
    /// either interface.
    pub fn effective(&self) -> Option<RaplZoneLimits> {
        match (self.msr, self.mmio) {
            (Some(msr), Some(mmio)) => Some(RaplZoneLimits {
                pl1: msr.pl1.min(mmio.pl1),
                pl2: min_present(msr.pl2, mmio.pl2),
            }),
            (Some(only), None) | (None, Some(only)) => Some(only),
            (None, None) => None,
        }
    }
}

fn min_present(a: Option<Watts>, b: Option<Watts>) -> Option<Watts> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

/// Raw RAPL energy counter (`energy_uj`) and its wraparound point (`max_energy_range_uj`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnergyReading {
    pub microjoules: u64,
    pub max_range_microjoules: u64,
}

/// Average power between two energy readings taken `elapsed` apart.
///
/// Returns `None` when the interval is empty, the counters are inconsistent or the result is
/// physically implausible (for example after a counter reset).
pub fn average_power(
    previous: EnergyReading,
    current: EnergyReading,
    elapsed: Duration,
) -> Option<Watts> {
    let elapsed_us = elapsed.as_micros();
    if elapsed_us == 0 {
        return None;
    }
    let delta_uj = if current.microjoules >= previous.microjoules {
        current.microjoules - previous.microjoules
    } else {
        // The counter wrapped around max_energy_range_uj.
        current
            .max_range_microjoules
            .checked_sub(previous.microjoules)?
            .checked_add(current.microjoules)?
    };
    let milliwatts = u128::from(delta_uj) * 1000 / elapsed_us;
    Watts::from_milliwatts(u32::try_from(milliwatts).ok()?).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerSource {
    Ac,
    Battery,
    Unknown,
}

impl fmt::Display for PowerSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PowerSource::Ac => "ac",
            PowerSource::Battery => "battery",
            PowerSource::Unknown => "unknown",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn w(watts: f64) -> Watts {
        Watts::from_watts(watts).unwrap()
    }

    #[test]
    fn pl2_must_not_be_below_pl1() {
        assert!(CpuPowerLimits::new(w(45.0), w(60.0)).is_ok());
        assert!(CpuPowerLimits::new(w(45.0), w(45.0)).is_ok());
        assert_eq!(
            CpuPowerLimits::new(w(60.0), w(45.0)),
            Err(PowerLimitError::Pl2BelowPl1 {
                pl1: w(60.0),
                pl2: w(45.0)
            })
        );
    }

    #[test]
    fn zero_limits_are_rejected() {
        assert_eq!(
            CpuPowerLimits::new(Watts::ZERO, w(10.0)),
            Err(PowerLimitError::Zero)
        );
        assert_eq!(
            CpuPowerLimits::new(w(10.0), Watts::ZERO),
            Err(PowerLimitError::Zero)
        );
    }

    #[test]
    fn cpu_limits_deserialization_enforces_invariant() {
        let ok: CpuPowerLimits = toml::from_str("pl1_w = 45\npl2_w = 60.5").unwrap();
        assert_eq!(ok.pl2(), w(60.5));
        assert!(toml::from_str::<CpuPowerLimits>("pl1_w = 60\npl2_w = 45").is_err());
        assert!(toml::from_str::<CpuPowerLimits>("pl1_w = 60\npl2_w = 70\nextra = 1").is_err());
        let text = toml::to_string(&ok).unwrap();
        assert_eq!(toml::from_str::<CpuPowerLimits>(&text).unwrap(), ok);
    }

    #[test]
    fn effective_limit_is_minimum_of_interfaces() {
        // Values observed on the Dell G15 5530 (MSR 60/80 W, MMIO 116/116 W).
        let state = CpuPowerState {
            msr: Some(RaplZoneLimits {
                pl1: w(60.0),
                pl2: Some(w(80.0)),
            }),
            mmio: Some(RaplZoneLimits {
                pl1: w(116.0),
                pl2: Some(w(116.0)),
            }),
        };
        let effective = state.effective().unwrap();
        assert_eq!(effective.pl1, w(60.0));
        assert_eq!(effective.pl2, Some(w(80.0)));

        let mmio_clamped = CpuPowerState {
            mmio: Some(RaplZoneLimits {
                pl1: w(30.0),
                pl2: None,
            }),
            ..state
        };
        let effective = mmio_clamped.effective().unwrap();
        assert_eq!(effective.pl1, w(30.0));
        assert_eq!(effective.pl2, Some(w(80.0)));
        assert_eq!(CpuPowerState::default().effective(), None);
    }

    #[test]
    fn readback_tolerance_accepts_rapl_rounding() {
        assert!(power_matches(w(45.3), w(45.25)));
        assert!(!power_matches(w(45.0), w(46.0)));
    }

    #[test]
    fn average_power_simple_and_wraparound() {
        let max = 262_143_328_850;
        let a = EnergyReading {
            microjoules: 1_000_000,
            max_range_microjoules: max,
        };
        let b = EnergyReading {
            microjoules: 46_000_000,
            max_range_microjoules: max,
        };
        assert_eq!(average_power(a, b, Duration::from_secs(1)), Some(w(45.0)));

        let before_wrap = EnergyReading {
            microjoules: max - 10_000_000,
            max_range_microjoules: max,
        };
        let after_wrap = EnergyReading {
            microjoules: 20_000_000,
            max_range_microjoules: max,
        };
        assert_eq!(
            average_power(before_wrap, after_wrap, Duration::from_secs(1)),
            Some(w(30.0))
        );
    }

    #[test]
    fn average_power_rejects_degenerate_input() {
        let a = EnergyReading {
            microjoules: 10,
            max_range_microjoules: 100,
        };
        assert_eq!(average_power(a, a, Duration::ZERO), None);
        let inconsistent = EnergyReading {
            microjoules: 500,
            max_range_microjoules: 100,
        };
        assert_eq!(average_power(inconsistent, a, Duration::from_secs(1)), None);
        let huge = EnergyReading {
            microjoules: 99_000_000_000,
            max_range_microjoules: u64::MAX,
        };
        assert_eq!(average_power(a, huge, Duration::from_secs(1)), None);
    }

    proptest! {
        #[test]
        fn constructed_limits_always_satisfy_invariant(a in 1u32..=Watts::MAX_MILLIWATTS, b in 1u32..=Watts::MAX_MILLIWATTS) {
            let pl1 = Watts::from_milliwatts(a).unwrap();
            let pl2 = Watts::from_milliwatts(b).unwrap();
            match CpuPowerLimits::new(pl1, pl2) {
                Ok(limits) => prop_assert!(limits.pl1() <= limits.pl2()),
                Err(PowerLimitError::Pl2BelowPl1 { .. }) => prop_assert!(pl2 < pl1),
                Err(other) => prop_assert!(false, "unexpected error {other}"),
            }
        }

        #[test]
        fn effective_never_exceeds_either_interface(m1 in 1u32..200_000, m2 in 1u32..200_000, x1 in 1u32..200_000, x2 in 1u32..200_000) {
            let zone = |pl1: u32, pl2: u32| RaplZoneLimits {
                pl1: Watts::from_milliwatts(pl1).unwrap(),
                pl2: Some(Watts::from_milliwatts(pl2).unwrap()),
            };
            let state = CpuPowerState { msr: Some(zone(m1, m2)), mmio: Some(zone(x1, x2)) };
            let effective = state.effective().unwrap();
            prop_assert!(effective.pl1.as_milliwatts() <= m1.min(x1));
            prop_assert_eq!(effective.pl2.unwrap().as_milliwatts(), m2.min(x2));
        }
    }
}
