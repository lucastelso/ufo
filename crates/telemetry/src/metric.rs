//! Metric identities and 1 Hz samples.
//!
//! Metrics are open-ended (one pair per fan, for example), so they are identified by a
//! validated key and registered in the database on first use instead of being schema columns.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use ufo_core::power::PowerSource;
use ufo_core::thermal::{FanId, ThermalProfile};

use crate::error::TelemetryError;
use crate::time::Timestamp;

/// Dotted metric key such as `cpu.temp` or `fan.1.rpm`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct MetricKey(String);

impl MetricKey {
    pub const MAX_LEN: usize = 64;

    pub fn new(key: impl Into<String>) -> Result<Self, TelemetryError> {
        let key = key.into();
        let valid_segment = |segment: &str| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        if key.len() > Self::MAX_LEN || !key.split('.').all(valid_segment) {
            return Err(TelemetryError::InvalidMetricKey(key));
        }
        Ok(Self(key))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for MetricKey {
    type Err = TelemetryError;

    fn from_str(key: &str) -> Result<Self, Self::Err> {
        Self::new(key)
    }
}

impl TryFrom<String> for MetricKey {
    type Error = TelemetryError;

    fn try_from(key: String) -> Result<Self, Self::Error> {
        Self::new(key)
    }
}

impl From<MetricKey> for String {
    fn from(key: MetricKey) -> Self {
        key.0
    }
}

impl fmt::Display for MetricKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Unit of a metric's values. The string forms are stored in the database and must not change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Celsius,
    Watts,
    Rpm,
    Percent,
    Megahertz,
}

impl Unit {
    pub const fn as_str(self) -> &'static str {
        match self {
            Unit::Celsius => "celsius",
            Unit::Watts => "watts",
            Unit::Rpm => "rpm",
            Unit::Percent => "percent",
            Unit::Megahertz => "megahertz",
        }
    }
}

impl FromStr for Unit {
    type Err = TelemetryError;

    fn from_str(unit: &str) -> Result<Self, Self::Err> {
        [
            Unit::Celsius,
            Unit::Watts,
            Unit::Rpm,
            Unit::Percent,
            Unit::Megahertz,
        ]
        .into_iter()
        .find(|u| u.as_str() == unit)
        .ok_or_else(|| TelemetryError::UnknownUnit(unit.to_owned()))
    }
}

impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Metric {
    pub key: MetricKey,
    pub unit: Unit,
}

impl Metric {
    pub fn new(key: MetricKey, unit: Unit) -> Self {
        Self { key, unit }
    }

    fn known(key: &str, unit: Unit) -> Self {
        Self::new(MetricKey(key.to_owned()), unit)
    }

    pub fn cpu_temperature() -> Self {
        Self::known("cpu.temp", Unit::Celsius)
    }

    pub fn gpu_temperature() -> Self {
        Self::known("gpu.temp", Unit::Celsius)
    }

    pub fn cpu_power() -> Self {
        Self::known("cpu.power", Unit::Watts)
    }

    pub fn gpu_power() -> Self {
        Self::known("gpu.power", Unit::Watts)
    }

    pub fn fan_rpm(fan: FanId) -> Self {
        Self::known(&format!("fan.{fan}.rpm"), Unit::Rpm)
    }

    pub fn fan_percent(fan: FanId) -> Self {
        Self::known(&format!("fan.{fan}.pct"), Unit::Percent)
    }
}

impl fmt::Display for Metric {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.key, self.unit)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub metric: Metric,
    pub value: f64,
}

/// Everything measured in one sampling tick. Discrete state (profile, power source) travels
/// with the sample for live streaming; the store records its changes as events instead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub ts: Timestamp,
    pub profile: Option<ThermalProfile>,
    pub power_source: Option<PowerSource>,
    readings: Vec<Reading>,
}

impl Sample {
    pub fn new(ts: Timestamp) -> Self {
        Self {
            ts,
            profile: None,
            power_source: None,
            readings: Vec::new(),
        }
    }

    /// Records a value, replacing any earlier value of the same metric in this sample.
    pub fn record(&mut self, metric: Metric, value: f64) -> Result<(), TelemetryError> {
        if !value.is_finite() {
            return Err(TelemetryError::NonFiniteValue {
                key: metric.key.to_string(),
            });
        }
        match self
            .readings
            .iter_mut()
            .find(|r| r.metric.key == metric.key)
        {
            Some(reading) => *reading = Reading { metric, value },
            None => self.readings.push(Reading { metric, value }),
        }
        Ok(())
    }

    pub fn readings(&self) -> &[Reading] {
        &self.readings
    }

    pub fn value(&self, key: &MetricKey) -> Option<f64> {
        self.readings
            .iter()
            .find(|r| &r.metric.key == key)
            .map(|r| r.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_keys_are_validated() {
        for valid in ["cpu.temp", "fan.1.rpm", "gpu_clock", "a"] {
            assert_eq!(MetricKey::new(valid).unwrap().as_str(), valid);
        }
        for invalid in [
            "",
            "cpu..temp",
            ".cpu",
            "cpu.",
            "CPU.temp",
            "cpu temp",
            "cpu/temp",
        ] {
            assert!(MetricKey::new(invalid).is_err(), "{invalid:?}");
        }
        assert!(MetricKey::new("a".repeat(65)).is_err());
        assert!(MetricKey::new("a".repeat(64)).is_ok());
    }

    #[test]
    fn well_known_metrics_have_valid_keys() {
        let fan = FanId::new(2).unwrap();
        for metric in [
            Metric::cpu_temperature(),
            Metric::gpu_temperature(),
            Metric::cpu_power(),
            Metric::gpu_power(),
            Metric::fan_rpm(fan),
            Metric::fan_percent(fan),
        ] {
            assert_eq!(MetricKey::new(metric.key.as_str()).unwrap(), metric.key);
        }
        assert_eq!(Metric::fan_rpm(fan).key.as_str(), "fan.2.rpm");
        assert_eq!(Metric::fan_percent(fan).unit, Unit::Percent);
    }

    #[test]
    fn units_round_trip_through_their_stored_names() {
        for unit in [
            Unit::Celsius,
            Unit::Watts,
            Unit::Rpm,
            Unit::Percent,
            Unit::Megahertz,
        ] {
            assert_eq!(unit.as_str().parse::<Unit>().unwrap(), unit);
        }
        assert!("kelvin".parse::<Unit>().is_err());
    }

    #[test]
    fn samples_reject_non_finite_values_and_replace_duplicates() {
        let mut sample = Sample::new(Timestamp::from_secs(1).unwrap());
        sample.record(Metric::cpu_temperature(), 56.0).unwrap();
        sample.record(Metric::cpu_temperature(), 57.0).unwrap();
        assert!(sample.record(Metric::cpu_power(), f64::NAN).is_err());
        assert!(sample.record(Metric::cpu_power(), f64::INFINITY).is_err());
        assert_eq!(sample.readings().len(), 1);
        assert_eq!(sample.value(&Metric::cpu_temperature().key), Some(57.0));
        assert_eq!(sample.value(&Metric::cpu_power().key), None);
    }
}
