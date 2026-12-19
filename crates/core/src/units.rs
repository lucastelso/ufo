//! Physical units as validated newtypes.
//!
//! Each type rejects physically implausible values at construction, so any value that reaches
//! the policy layer or the hardware has already been range-checked.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum UnitError {
    #[error("{unit} value {value} is outside the plausible range [{min}, {max}]")]
    OutOfRange {
        unit: &'static str,
        value: f64,
        min: f64,
        max: f64,
    },
    #[error("{unit} value must be a finite number")]
    NotFinite { unit: &'static str },
}

/// Number as written in configuration files: TOML distinguishes integers from floats.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(untagged)]
pub enum ConfigNumber {
    Int(i64),
    Float(f64),
}

impl ConfigNumber {
    fn as_f64(self) -> f64 {
        match self {
            ConfigNumber::Int(value) => value as f64,
            ConfigNumber::Float(value) => value,
        }
    }
}

fn check_finite_range(unit: &'static str, value: f64, min: f64, max: f64) -> Result<(), UnitError> {
    if !value.is_finite() {
        return Err(UnitError::NotFinite { unit });
    }
    if value < min || value > max {
        return Err(UnitError::OutOfRange {
            unit,
            value,
            min,
            max,
        });
    }
    Ok(())
}

/// Electrical power, stored as an exact number of milliwatts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "ConfigNumber", into = "f64")]
pub struct Watts(u32);

impl Watts {
    pub const MAX_MILLIWATTS: u32 = 1_000_000;
    pub const ZERO: Watts = Watts(0);
    const UNIT: &'static str = "power (W)";

    /// For compile-time constants only: an out-of-range value fails const evaluation.
    pub const fn from_milliwatts_const(milliwatts: u32) -> Self {
        assert!(milliwatts <= Self::MAX_MILLIWATTS, "power out of range");
        Self(milliwatts)
    }

    pub fn from_milliwatts(milliwatts: u32) -> Result<Self, UnitError> {
        if milliwatts > Self::MAX_MILLIWATTS {
            return Err(UnitError::OutOfRange {
                unit: Self::UNIT,
                value: f64::from(milliwatts) / 1000.0,
                min: 0.0,
                max: f64::from(Self::MAX_MILLIWATTS) / 1000.0,
            });
        }
        Ok(Self(milliwatts))
    }

    pub fn from_watts(watts: f64) -> Result<Self, UnitError> {
        let max = f64::from(Self::MAX_MILLIWATTS) / 1000.0;
        check_finite_range(Self::UNIT, watts, 0.0, max)?;
        Self::from_milliwatts((watts * 1000.0).round() as u32)
    }

    /// Converts a sysfs microwatt value, rounding to the nearest milliwatt.
    pub fn from_microwatts(microwatts: u64) -> Result<Self, UnitError> {
        let milliwatts = microwatts.saturating_add(500) / 1000;
        match u32::try_from(milliwatts) {
            Ok(milliwatts) => Self::from_milliwatts(milliwatts),
            Err(_) => Err(UnitError::OutOfRange {
                unit: Self::UNIT,
                value: microwatts as f64 / 1_000_000.0,
                min: 0.0,
                max: f64::from(Self::MAX_MILLIWATTS) / 1000.0,
            }),
        }
    }

    pub const fn as_milliwatts(self) -> u32 {
        self.0
    }

    pub fn as_microwatts(self) -> u64 {
        u64::from(self.0) * 1000
    }

    pub fn as_watts(self) -> f64 {
        f64::from(self.0) / 1000.0
    }

    pub fn abs_diff_milliwatts(self, other: Watts) -> u32 {
        self.0.abs_diff(other.0)
    }
}

impl TryFrom<ConfigNumber> for Watts {
    type Error = UnitError;

    fn try_from(value: ConfigNumber) -> Result<Self, Self::Error> {
        Self::from_watts(value.as_f64())
    }
}

impl From<Watts> for f64 {
    fn from(value: Watts) -> Self {
        value.as_watts()
    }
}

impl fmt::Display for Watts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} W", self.as_watts())
    }
}

/// Temperature, stored as an exact number of millidegrees Celsius (the hwmon unit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "ConfigNumber", into = "f64")]
pub struct Celsius(i32);

impl Celsius {
    pub const MIN_MILLIDEGREES: i32 = -50_000;
    pub const MAX_MILLIDEGREES: i32 = 150_000;
    const UNIT: &'static str = "temperature (°C)";

    /// For compile-time constants only: an out-of-range value fails const evaluation.
    pub const fn from_millidegrees_const(millidegrees: i32) -> Self {
        assert!(
            millidegrees >= Self::MIN_MILLIDEGREES && millidegrees <= Self::MAX_MILLIDEGREES,
            "temperature out of range"
        );
        Self(millidegrees)
    }

    pub fn from_millidegrees(millidegrees: i32) -> Result<Self, UnitError> {
        if !(Self::MIN_MILLIDEGREES..=Self::MAX_MILLIDEGREES).contains(&millidegrees) {
            return Err(UnitError::OutOfRange {
                unit: Self::UNIT,
                value: f64::from(millidegrees) / 1000.0,
                min: f64::from(Self::MIN_MILLIDEGREES) / 1000.0,
                max: f64::from(Self::MAX_MILLIDEGREES) / 1000.0,
            });
        }
        Ok(Self(millidegrees))
    }

    pub fn from_degrees(degrees: f64) -> Result<Self, UnitError> {
        check_finite_range(
            Self::UNIT,
            degrees,
            f64::from(Self::MIN_MILLIDEGREES) / 1000.0,
            f64::from(Self::MAX_MILLIDEGREES) / 1000.0,
        )?;
        Self::from_millidegrees((degrees * 1000.0).round() as i32)
    }

    pub const fn as_millidegrees(self) -> i32 {
        self.0
    }

    pub fn as_degrees(self) -> f64 {
        f64::from(self.0) / 1000.0
    }

    /// Lowers the temperature by `delta`, saturating at the plausible minimum.
    pub fn minus(self, delta: TemperatureDelta) -> Celsius {
        let lowered = self.0.saturating_sub_unsigned(delta.as_millidegrees());
        Celsius(lowered.max(Self::MIN_MILLIDEGREES))
    }
}

impl TryFrom<ConfigNumber> for Celsius {
    type Error = UnitError;

    fn try_from(value: ConfigNumber) -> Result<Self, Self::Error> {
        Self::from_degrees(value.as_f64())
    }
}

impl From<Celsius> for f64 {
    fn from(value: Celsius) -> Self {
        value.as_degrees()
    }
}

impl fmt::Display for Celsius {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.1} °C", self.as_degrees())
    }
}

/// Non-negative temperature difference (for example a hysteresis band), in millidegrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "ConfigNumber", into = "f64")]
pub struct TemperatureDelta(u32);

impl TemperatureDelta {
    pub const MAX_MILLIDEGREES: u32 = 50_000;
    const UNIT: &'static str = "temperature difference (°C)";

    /// For compile-time constants only: an out-of-range value fails const evaluation.
    pub const fn from_millidegrees_const(millidegrees: u32) -> Self {
        assert!(
            millidegrees <= Self::MAX_MILLIDEGREES,
            "temperature difference out of range"
        );
        Self(millidegrees)
    }

    pub fn from_millidegrees(millidegrees: u32) -> Result<Self, UnitError> {
        if millidegrees > Self::MAX_MILLIDEGREES {
            return Err(UnitError::OutOfRange {
                unit: Self::UNIT,
                value: f64::from(millidegrees) / 1000.0,
                min: 0.0,
                max: f64::from(Self::MAX_MILLIDEGREES) / 1000.0,
            });
        }
        Ok(Self(millidegrees))
    }

    pub fn from_degrees(degrees: f64) -> Result<Self, UnitError> {
        check_finite_range(
            Self::UNIT,
            degrees,
            0.0,
            f64::from(Self::MAX_MILLIDEGREES) / 1000.0,
        )?;
        Self::from_millidegrees((degrees * 1000.0).round() as u32)
    }

    pub const fn as_millidegrees(self) -> u32 {
        self.0
    }

    pub fn as_degrees(self) -> f64 {
        f64::from(self.0) / 1000.0
    }
}

impl TryFrom<ConfigNumber> for TemperatureDelta {
    type Error = UnitError;

    fn try_from(value: ConfigNumber) -> Result<Self, Self::Error> {
        Self::from_degrees(value.as_f64())
    }
}

impl From<TemperatureDelta> for f64 {
    fn from(value: TemperatureDelta) -> Self {
        value.as_degrees()
    }
}

impl fmt::Display for TemperatureDelta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.1} °C", self.as_degrees())
    }
}

/// Fan speed in revolutions per minute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct Rpm(u32);

impl Rpm {
    pub const MAX: u32 = 30_000;

    /// For compile-time constants only: an out-of-range value fails const evaluation.
    pub const fn new_const(rpm: u32) -> Self {
        assert!(rpm <= Self::MAX, "fan speed out of range");
        Self(rpm)
    }

    pub fn new(rpm: u32) -> Result<Self, UnitError> {
        if rpm > Self::MAX {
            return Err(UnitError::OutOfRange {
                unit: "fan speed (RPM)",
                value: f64::from(rpm),
                min: 0.0,
                max: f64::from(Self::MAX),
            });
        }
        Ok(Self(rpm))
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for Rpm {
    type Error = UnitError;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<Rpm> for u32 {
    fn from(value: Rpm) -> Self {
        value.0
    }
}

impl fmt::Display for Rpm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} RPM", self.0)
    }
}

/// Integer percentage in `0..=100`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct Percent(u8);

impl Percent {
    pub const MAX: u8 = 100;
    pub const ZERO: Percent = Percent(0);

    pub fn new(percent: u8) -> Result<Self, UnitError> {
        if percent > Self::MAX {
            return Err(UnitError::OutOfRange {
                unit: "percentage (%)",
                value: f64::from(percent),
                min: 0.0,
                max: f64::from(Self::MAX),
            });
        }
        Ok(Self(percent))
    }

    /// `numerator / denominator` as a rounded percentage clamped to 100; `None` if the
    /// denominator is zero.
    pub fn ratio_clamped(numerator: u32, denominator: u32) -> Option<Self> {
        if denominator == 0 {
            return None;
        }
        let scaled =
            (u64::from(numerator) * 100 + u64::from(denominator) / 2) / u64::from(denominator);
        let clamped = scaled.min(u64::from(Self::MAX));
        u8::try_from(clamped).ok().map(Self)
    }

    pub const fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for Percent {
    type Error = UnitError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<Percent> for u8 {
    fn from(value: Percent) -> Self {
        value.0
    }
}

impl fmt::Display for Percent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}%", self.0)
    }
}

/// Clock frequency in MHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct ClockMhz(u32);

impl ClockMhz {
    pub const MIN: u32 = 1;
    pub const MAX: u32 = 10_000;

    /// For compile-time constants only: an out-of-range value fails const evaluation.
    pub const fn new_const(mhz: u32) -> Self {
        assert!(mhz >= Self::MIN && mhz <= Self::MAX, "clock out of range");
        Self(mhz)
    }

    pub fn new(mhz: u32) -> Result<Self, UnitError> {
        if !(Self::MIN..=Self::MAX).contains(&mhz) {
            return Err(UnitError::OutOfRange {
                unit: "clock (MHz)",
                value: f64::from(mhz),
                min: f64::from(Self::MIN),
                max: f64::from(Self::MAX),
            });
        }
        Ok(Self(mhz))
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for ClockMhz {
    type Error = UnitError;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<ClockMhz> for u32 {
    fn from(value: ClockMhz) -> Self {
        value.0
    }
}

impl fmt::Display for ClockMhz {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} MHz", self.0)
    }
}

/// Raw fan boost as defined by the `alienware-wmi` hwmon ABI (`fanN_boost`, 0–255).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "u8", into = "u8")]
pub struct FanBoost(u8);

impl FanBoost {
    pub const MIN: FanBoost = FanBoost(0);
    pub const MAX: FanBoost = FanBoost(u8::MAX);

    pub const fn new(raw: u8) -> Self {
        Self(raw)
    }

    pub const fn get(self) -> u8 {
        self.0
    }

    pub fn to_percent(self) -> Percent {
        Percent::ratio_clamped(u32::from(self.0), u32::from(u8::MAX)).unwrap_or(Percent(0))
    }

    pub fn from_percent(percent: Percent) -> Self {
        let scaled = (u32::from(percent.get()) * u32::from(u8::MAX) + 50) / 100;
        Self(u8::try_from(scaled).unwrap_or(u8::MAX))
    }
}

impl TryFrom<u32> for FanBoost {
    type Error = UnitError;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        u8::try_from(value)
            .map(Self)
            .map_err(|_| UnitError::OutOfRange {
                unit: "fan boost",
                value: f64::from(value),
                min: 0.0,
                max: f64::from(u8::MAX),
            })
    }
}

impl From<u8> for FanBoost {
    fn from(value: u8) -> Self {
        Self(value)
    }
}

impl From<FanBoost> for u8 {
    fn from(value: FanBoost) -> Self {
        value.0
    }
}

impl fmt::Display for FanBoost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn watts_conversions_are_exact() {
        let w = Watts::from_watts(45.25).unwrap();
        assert_eq!(w.as_milliwatts(), 45_250);
        assert_eq!(w.as_microwatts(), 45_250_000);
        assert_eq!(w.to_string(), "45.25 W");
        assert_eq!(
            Watts::from_microwatts(60_000_000).unwrap(),
            Watts::from_watts(60.0).unwrap()
        );
    }

    #[test]
    fn watts_microwatts_round_to_nearest_milliwatt() {
        assert_eq!(
            Watts::from_microwatts(45_299_499).unwrap().as_milliwatts(),
            45_299
        );
        assert_eq!(
            Watts::from_microwatts(45_299_500).unwrap().as_milliwatts(),
            45_300
        );
    }

    #[test]
    fn watts_rejects_implausible_values() {
        assert!(Watts::from_watts(-1.0).is_err());
        assert!(Watts::from_watts(1000.001).is_err());
        assert!(Watts::from_watts(f64::NAN).is_err());
        assert!(Watts::from_watts(f64::INFINITY).is_err());
        assert!(Watts::from_milliwatts(Watts::MAX_MILLIWATTS + 1).is_err());
        assert!(Watts::from_microwatts(u64::MAX).is_err());
        assert!(Watts::from_watts(0.0).is_ok());
    }

    #[test]
    fn celsius_conversions_and_bounds() {
        let t = Celsius::from_millidegrees(57_000).unwrap();
        assert_eq!(t.as_degrees(), 57.0);
        assert_eq!(t.to_string(), "57.0 °C");
        assert!(Celsius::from_millidegrees(150_001).is_err());
        assert!(Celsius::from_millidegrees(-50_001).is_err());
        assert_eq!(
            Celsius::from_degrees(95.0).unwrap().as_millidegrees(),
            95_000
        );
    }

    #[test]
    fn celsius_minus_saturates() {
        let delta = TemperatureDelta::from_degrees(3.0).unwrap();
        let t = Celsius::from_degrees(95.0).unwrap();
        assert_eq!(t.minus(delta).as_millidegrees(), 92_000);
        let floor = Celsius::from_millidegrees(Celsius::MIN_MILLIDEGREES).unwrap();
        assert_eq!(floor.minus(delta), floor);
    }

    #[test]
    fn percent_ratio_is_rounded_and_clamped() {
        assert_eq!(Percent::ratio_clamped(2400, 4800).unwrap().get(), 50);
        assert_eq!(Percent::ratio_clamped(4991, 4800).unwrap().get(), 100);
        assert_eq!(Percent::ratio_clamped(0, 4800).unwrap().get(), 0);
        assert!(Percent::ratio_clamped(10, 0).is_none());
        assert!(Percent::new(101).is_err());
    }

    #[test]
    fn fan_boost_percent_round_trip_endpoints() {
        assert_eq!(FanBoost::MAX.to_percent().get(), 100);
        assert_eq!(FanBoost::MIN.to_percent().get(), 0);
        assert_eq!(
            FanBoost::from_percent(Percent::new(100).unwrap()),
            FanBoost::MAX
        );
        assert_eq!(FanBoost::from_percent(Percent::new(50).unwrap()).get(), 128);
        assert!(FanBoost::try_from(256u32).is_err());
    }

    #[test]
    fn clock_and_rpm_bounds() {
        assert!(ClockMhz::new(0).is_err());
        assert!(ClockMhz::new(2100).is_ok());
        assert!(ClockMhz::new(10_001).is_err());
        assert!(Rpm::new(4991).is_ok());
        assert!(Rpm::new(30_001).is_err());
    }

    #[test]
    fn config_numbers_accept_integers_and_floats() {
        #[derive(Deserialize)]
        struct Doc {
            a: Watts,
            b: Watts,
            t: Celsius,
        }
        let doc: Doc = toml::from_str("a = 15\nb = 15.5\nt = 95").unwrap();
        assert_eq!(doc.a.as_milliwatts(), 15_000);
        assert_eq!(doc.b.as_milliwatts(), 15_500);
        assert_eq!(doc.t.as_millidegrees(), 95_000);
        assert!(toml::from_str::<Doc>("a = -5\nb = 1\nt = 1").is_err());
    }

    proptest! {
        #[test]
        fn watts_from_milliwatts_round_trips(mw in 0u32..=Watts::MAX_MILLIWATTS) {
            let w = Watts::from_milliwatts(mw).unwrap();
            prop_assert_eq!(Watts::from_microwatts(w.as_microwatts()).unwrap(), w);
            prop_assert_eq!(Watts::from_watts(w.as_watts()).unwrap(), w);
        }

        #[test]
        fn watts_never_exceed_maximum(value in proptest::num::f64::ANY) {
            if let Ok(w) = Watts::from_watts(value) {
                prop_assert!(w.as_milliwatts() <= Watts::MAX_MILLIWATTS);
            }
        }

        #[test]
        fn percent_ratio_never_exceeds_hundred(n in any::<u32>(), d in 1u32..) {
            prop_assert!(Percent::ratio_clamped(n, d).unwrap().get() <= 100);
        }

        #[test]
        fn fan_boost_percent_round_trip_is_close(raw in any::<u8>()) {
            let back = FanBoost::from_percent(FanBoost::new(raw).to_percent());
            prop_assert!(back.get().abs_diff(raw) <= 2);
        }
    }
}
