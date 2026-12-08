//! Wall-clock timestamps. Telemetry never reads the clock: callers pass time in, which keeps
//! rollups, retention and queries deterministic under test.

use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::TelemetryError;

/// Milliseconds since the Unix epoch. Never negative, so bucket arithmetic (`ts - ts % width`)
/// always rounds down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "i64")]
pub struct Timestamp(i64);

impl Timestamp {
    pub const EPOCH: Timestamp = Timestamp(0);

    pub fn from_millis(millis: i64) -> Result<Self, TelemetryError> {
        if millis < 0 {
            return Err(TelemetryError::NegativeTimestamp(millis));
        }
        Ok(Self(millis))
    }

    pub fn from_secs(secs: i64) -> Result<Self, TelemetryError> {
        Self::from_millis(secs.saturating_mul(1000))
    }

    pub fn from_system_time(time: SystemTime) -> Result<Self, TelemetryError> {
        match time.duration_since(UNIX_EPOCH) {
            Ok(elapsed) => Self::from_millis(duration_millis(elapsed)),
            Err(before) => Err(TelemetryError::NegativeTimestamp(
                duration_millis(before.duration()).saturating_neg(),
            )),
        }
    }

    pub const fn as_millis(self) -> i64 {
        self.0
    }

    pub fn saturating_sub(self, duration: Duration) -> Timestamp {
        Timestamp(self.0.saturating_sub(duration_millis(duration)).max(0))
    }

    pub fn saturating_add(self, duration: Duration) -> Timestamp {
        Timestamp(self.0.saturating_add(duration_millis(duration)))
    }

    /// Start of the epoch-aligned bucket of width `width_ms` containing `self`.
    pub(crate) fn floor_to(self, width_ms: i64) -> Timestamp {
        Timestamp(self.0 - self.0 % width_ms)
    }
}

pub(crate) fn duration_millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

impl TryFrom<i64> for Timestamp {
    type Error = TelemetryError;

    fn try_from(millis: i64) -> Result<Self, Self::Error> {
        Self::from_millis(millis)
    }
}

impl From<Timestamp> for i64 {
    fn from(ts: Timestamp) -> Self {
        ts.0
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ms", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_times_before_the_epoch() {
        assert!(Timestamp::from_millis(-1).is_err());
        assert!(Timestamp::from_system_time(UNIX_EPOCH - Duration::from_secs(1)).is_err());
        assert_eq!(
            Timestamp::from_system_time(UNIX_EPOCH + Duration::from_millis(1500))
                .unwrap()
                .as_millis(),
            1500
        );
        assert_eq!(i64::from(Timestamp::try_from(42).unwrap()), 42);
        assert!(Timestamp::try_from(-5).is_err());
    }

    #[test]
    fn arithmetic_saturates_at_the_epoch() {
        let ts = Timestamp::from_secs(10).unwrap();
        assert_eq!(ts.saturating_sub(Duration::from_secs(60)), Timestamp::EPOCH);
        assert_eq!(
            ts.saturating_add(Duration::from_secs(5)).as_millis(),
            15_000
        );
        let ts = Timestamp::from_millis(125_999).unwrap();
        assert_eq!(ts.floor_to(60_000).as_millis(), 120_000);
    }
}
