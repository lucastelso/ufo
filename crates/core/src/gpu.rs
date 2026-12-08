//! GPU power and clock control targets and the fallback decision between them.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::power::WattRange;
use crate::units::{Celsius, ClockMhz, Watts};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GpuError {
    #[error("clock range minimum {min} is greater than its maximum {max}")]
    InvertedClockRange { min: ClockMhz, max: ClockMhz },
    #[error(
        "the GPU power limit is not supported on this device and no locked-clock range was \
         given as fallback"
    )]
    PowerLimitUnsupported,
}

/// Inclusive graphics clock range for NVML locked clocks. Invariant: `min <= max`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "GpuClockRangeRepr", into = "GpuClockRangeRepr")]
pub struct GpuClockRange {
    min: ClockMhz,
    max: ClockMhz,
}

impl GpuClockRange {
    pub fn new(min: ClockMhz, max: ClockMhz) -> Result<Self, GpuError> {
        if min > max {
            return Err(GpuError::InvertedClockRange { min, max });
        }
        Ok(Self { min, max })
    }

    pub const fn min(&self) -> ClockMhz {
        self.min
    }

    pub const fn max(&self) -> ClockMhz {
        self.max
    }
}

impl fmt::Display for GpuClockRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}, {}]", self.min, self.max)
    }
}

/// Serialized form of [`GpuClockRange`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GpuClockRangeRepr {
    pub min_mhz: ClockMhz,
    pub max_mhz: ClockMhz,
}

impl TryFrom<GpuClockRangeRepr> for GpuClockRange {
    type Error = GpuError;

    fn try_from(repr: GpuClockRangeRepr) -> Result<Self, Self::Error> {
        Self::new(repr.min_mhz, repr.max_mhz)
    }
}

impl From<GpuClockRange> for GpuClockRangeRepr {
    fn from(range: GpuClockRange) -> Self {
        Self {
            min_mhz: range.min,
            max_mhz: range.max,
        }
    }
}

/// Desired GPU state. Both mechanisms may be combined; locked clocks also act as the fallback
/// when the power limit is not supported (for example with NVIDIA Dynamic Boost active).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GpuTarget {
    #[serde(
        default,
        rename = "power_limit_w",
        skip_serializing_if = "Option::is_none"
    )]
    pub power_limit: Option<Watts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked_clocks: Option<GpuClockRange>,
}

impl GpuTarget {
    pub fn is_empty(&self) -> bool {
        self.power_limit.is_none() && self.locked_clocks.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuAction {
    SetPowerLimit(Watts),
    LockClocks(GpuClockRange),
}

/// Decides which GPU operations realise `target`.
///
/// There is no deterministic mapping from watts to clocks, so a power-only target on a device
/// without power-limit support is rejected instead of guessing a clock cap.
pub fn plan_gpu_actions(
    target: &GpuTarget,
    power_limit_supported: bool,
) -> Result<Vec<GpuAction>, GpuError> {
    let mut actions = Vec::with_capacity(2);
    if let Some(limit) = target.power_limit {
        if power_limit_supported {
            actions.push(GpuAction::SetPowerLimit(limit));
        } else if target.locked_clocks.is_none() {
            return Err(GpuError::PowerLimitUnsupported);
        }
    }
    if let Some(range) = target.locked_clocks {
        actions.push(GpuAction::LockClocks(range));
    }
    Ok(actions)
}

/// Static GPU capabilities reported by the driver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuCapabilities {
    pub name: String,
    pub power_limit_range: Option<WattRange>,
    pub default_power_limit: Option<Watts>,
    pub max_graphics_clock: Option<ClockMhz>,
    pub supports_locked_clocks: bool,
}

/// Instantaneous GPU readings; fields are `None` when the driver cannot report them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GpuReading {
    pub power: Option<Watts>,
    pub temperature: Option<Celsius>,
    pub graphics_clock: Option<ClockMhz>,
    /// Limit configured through the management API; this is what drift detection compares.
    pub power_limit: Option<Watts>,
    /// Limit the driver actually enforces. With NVIDIA Dynamic Boost it may exceed
    /// `power_limit` (80 W configured, 85 W enforced on the G15 5530).
    pub enforced_power_limit: Option<Watts>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mhz(value: u32) -> ClockMhz {
        ClockMhz::new(value).unwrap()
    }

    fn range(min: u32, max: u32) -> GpuClockRange {
        GpuClockRange::new(mhz(min), mhz(max)).unwrap()
    }

    #[test]
    fn clock_range_rejects_inverted_bounds() {
        assert!(GpuClockRange::new(mhz(1500), mhz(300)).is_err());
        assert!(toml::from_str::<GpuClockRange>("min_mhz = 1500\nmax_mhz = 300").is_err());
        let parsed: GpuClockRange = toml::from_str("min_mhz = 300\nmax_mhz = 1500").unwrap();
        assert_eq!(parsed, range(300, 1500));
    }

    #[test]
    fn power_limit_used_when_supported() {
        let target = GpuTarget {
            power_limit: Some(Watts::from_watts(60.0).unwrap()),
            locked_clocks: None,
        };
        assert_eq!(
            plan_gpu_actions(&target, true).unwrap(),
            vec![GpuAction::SetPowerLimit(Watts::from_watts(60.0).unwrap())]
        );
    }

    #[test]
    fn locked_clocks_are_the_fallback_when_power_limit_is_unsupported() {
        let target = GpuTarget {
            power_limit: Some(Watts::from_watts(60.0).unwrap()),
            locked_clocks: Some(range(300, 1200)),
        };
        assert_eq!(
            plan_gpu_actions(&target, false).unwrap(),
            vec![GpuAction::LockClocks(range(300, 1200))]
        );
        assert_eq!(
            plan_gpu_actions(&target, true).unwrap(),
            vec![
                GpuAction::SetPowerLimit(Watts::from_watts(60.0).unwrap()),
                GpuAction::LockClocks(range(300, 1200)),
            ]
        );
    }

    #[test]
    fn power_only_target_fails_without_support() {
        let target = GpuTarget {
            power_limit: Some(Watts::from_watts(60.0).unwrap()),
            locked_clocks: None,
        };
        assert_eq!(
            plan_gpu_actions(&target, false),
            Err(GpuError::PowerLimitUnsupported)
        );
        assert!(
            plan_gpu_actions(&GpuTarget::default(), false)
                .unwrap()
                .is_empty()
        );
    }
}
