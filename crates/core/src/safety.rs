//! Safety policy (`/etc/ufo/safety.toml`) and validation of requested hardware settings.
//!
//! Every request is checked against the most restrictive intersection of the hardware limits,
//! this policy and the power ceiling programmed by the firmware. Requests outside the allowed
//! range are rejected with the effective range in the error; nothing is clamped silently.

use std::collections::BTreeSet;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::capabilities::Capabilities;
use crate::gpu::GpuClockRange;
use crate::power::{CpuPowerLimits, WattRange};
use crate::profile::ProfileSpec;
use crate::thermal::{FanId, ThermalProfile};
use crate::units::{Celsius, ClockMhz, FanBoost, TemperatureDelta, Watts};

/// Lowest PL1 floor accepted from `safety.toml`, whatever the administrator configures.
pub const ABSOLUTE_PL1_FLOOR_MILLIWATTS: u32 = 5_000;
/// Lowest GPU power floor accepted from `safety.toml`.
pub const ABSOLUTE_GPU_POWER_FLOOR_MILLIWATTS: u32 = 5_000;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PolicyError {
    #[error("invalid safety policy file: {0}")]
    Parse(String),
    #[error("inconsistent safety policy: {0}")]
    Inconsistent(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SafetyViolation {
    #[error("PL1 {requested} is outside the allowed range {allowed}")]
    CpuPl1OutOfRange {
        requested: Watts,
        allowed: WattRange,
    },
    #[error("PL2 {requested} is outside the allowed range {allowed}")]
    CpuPl2OutOfRange {
        requested: Watts,
        allowed: WattRange,
    },
    #[error("GPU power limit {requested} is outside the allowed range {allowed}")]
    GpuPowerOutOfRange {
        requested: Watts,
        allowed: WattRange,
    },
    #[error("GPU locked-clock maximum {requested} is below the configured floor {floor}")]
    GpuClockBelowFloor {
        requested: ClockMhz,
        floor: ClockMhz,
    },
    #[error("GPU locked-clock maximum {requested} exceeds the hardware maximum {hardware_max}")]
    GpuClockAboveHardware {
        requested: ClockMhz,
        hardware_max: ClockMhz,
    },
    #[error("the allowed range for {0} is empty; check safety.toml against the hardware limits")]
    EmptyRange(&'static str),
    #[error("the firmware power ceiling is unknown; refusing CPU limit changes")]
    FirmwareCeilingUnknown,
    #[error("thermal profile {0} is not offered by this device")]
    UnsupportedThermalProfile(ThermalProfile),
    #[error("this device does not support {0}")]
    CapabilityMissing(&'static str),
    #[error("fan {0} does not exist on this device")]
    UnknownFan(FanId),
    #[error("fan {0} does not accept boost writes")]
    FanBoostNotWritable(FanId),
    #[error("fan {0} appears more than once")]
    DuplicateFan(FanId),
    #[error("boost {requested} for fan {fan} is below the configured minimum {minimum}")]
    FanBoostBelowMinimum {
        fan: FanId,
        requested: FanBoost,
        minimum: FanBoost,
    },
    #[error("manual fan boost requires the custom thermal profile")]
    FanBoostRequiresCustom,
    #[error("the profile does not change anything")]
    EmptyProfile,
    #[error("experiment timeout must be at least one second")]
    TimeoutZero,
    #[error("experiment timeout of {requested}s exceeds the maximum of {max}s")]
    TimeoutTooLong { requested: u32, max: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CpuSafety {
    pub pl1_min_w: Watts,
    pub pl1_max_w: Watts,
    pub pl2_max_w: Watts,
    /// When false, PL1/PL2 can never exceed what the firmware itself programmed.
    pub allow_above_factory: bool,
}

impl Default for CpuSafety {
    fn default() -> Self {
        Self {
            pl1_min_w: const { Watts::from_milliwatts_const(15_000) },
            pl1_max_w: const { Watts::from_milliwatts_const(120_000) },
            pl2_max_w: const { Watts::from_milliwatts_const(160_000) },
            allow_above_factory: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GpuSafety {
    pub power_min_w: Watts,
    pub power_max_w: Watts,
    /// Lowest locked-clock maximum accepted.
    pub clock_floor_mhz: ClockMhz,
}

impl Default for GpuSafety {
    fn default() -> Self {
        Self {
            power_min_w: const { Watts::from_milliwatts_const(35_000) },
            power_max_w: const { Watts::from_milliwatts_const(120_000) },
            clock_floor_mhz: const { ClockMhz::new_const(600) },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FanSafety {
    pub custom_min_boost: FanBoost,
    pub boost_requires_custom: bool,
}

impl Default for FanSafety {
    fn default() -> Self {
        Self {
            custom_min_boost: FanBoost::MIN,
            boost_requires_custom: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WatchdogPolicy {
    pub cpu_critical_c: Celsius,
    pub gpu_critical_c: Celsius,
    pub sustain_s: u32,
    pub hysteresis_c: TemperatureDelta,
    pub cooldown_s: u32,
}

impl Default for WatchdogPolicy {
    fn default() -> Self {
        Self {
            cpu_critical_c: const { Celsius::from_millidegrees_const(95_000) },
            gpu_critical_c: const { Celsius::from_millidegrees_const(86_000) },
            sustain_s: 10,
            hysteresis_c: const { TemperatureDelta::from_millidegrees_const(3_000) },
            cooldown_s: 60,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ExperimentPolicy {
    pub default_timeout_s: u32,
    pub max_timeout_s: u32,
}

impl Default for ExperimentPolicy {
    fn default() -> Self {
        Self {
            default_timeout_s: 30,
            max_timeout_s: 300,
        }
    }
}

impl ExperimentPolicy {
    /// Resolves the requested dead-man's-switch timeout, falling back to the default.
    pub fn timeout(&self, requested_s: Option<u32>) -> Result<Duration, SafetyViolation> {
        match requested_s {
            None => Ok(Duration::from_secs(u64::from(self.default_timeout_s))),
            Some(0) => Err(SafetyViolation::TimeoutZero),
            Some(seconds) if seconds > self.max_timeout_s => Err(SafetyViolation::TimeoutTooLong {
                requested: seconds,
                max: self.max_timeout_s,
            }),
            Some(seconds) => Ok(Duration::from_secs(u64::from(seconds))),
        }
    }
}

/// How the daemon reacts when another agent changes the platform profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileDriftPolicy {
    /// Accept the external change (desktop slider, tuned-ppd) and re-apply the other knobs.
    #[default]
    Follow,
    /// Restore the profile selected through ufo.
    Reassert,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ReconcilePolicy {
    pub interval_s: u32,
    pub max_reverts: u32,
    pub window_s: u32,
    pub platform_profile: ProfileDriftPolicy,
}

impl Default for ReconcilePolicy {
    fn default() -> Self {
        Self {
            interval_s: 5,
            max_reverts: 3,
            window_s: 300,
            platform_profile: ProfileDriftPolicy::Follow,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SafetyPolicy {
    pub cpu: CpuSafety,
    pub gpu: GpuSafety,
    pub fans: FanSafety,
    pub watchdog: WatchdogPolicy,
    pub experiment: ExperimentPolicy,
    pub reconcile: ReconcilePolicy,
}

/// Effective CPU limit bounds after intersecting policy, firmware ceiling and hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuBounds {
    pub pl1: WattRange,
    pub pl2_max: Watts,
}

/// Context needed to validate a profile against the running machine.
#[derive(Debug, Clone, Copy)]
pub struct ValidationContext<'a> {
    pub capabilities: &'a Capabilities,
    /// Highest PL1/PL2 programmed by the firmware itself (learned by the daemon).
    pub firmware_ceiling: Option<CpuPowerLimits>,
}

/// A profile spec that passed [`SafetyPolicy::validate_spec`]. Only this type is accepted by
/// the code paths that write to hardware.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedSpec(ProfileSpec);

impl ValidatedSpec {
    pub fn spec(&self) -> &ProfileSpec {
        &self.0
    }

    pub fn into_inner(self) -> ProfileSpec {
        self.0
    }
}

impl SafetyPolicy {
    pub fn from_toml_str(text: &str) -> Result<Self, PolicyError> {
        let policy: SafetyPolicy =
            toml::from_str(text).map_err(|e| PolicyError::Parse(e.to_string()))?;
        policy.check_consistency()?;
        Ok(policy)
    }

    /// Rejects policies that are internally contradictory or that would disable a guardrail.
    pub fn check_consistency(&self) -> Result<(), PolicyError> {
        let fail = |message: String| Err(PolicyError::Inconsistent(message));
        let cpu = &self.cpu;
        if cpu.pl1_min_w.as_milliwatts() < ABSOLUTE_PL1_FLOOR_MILLIWATTS {
            return fail(format!(
                "cpu.pl1_min_w ({}) is below the absolute floor of 5 W",
                cpu.pl1_min_w
            ));
        }
        if cpu.pl1_min_w > cpu.pl1_max_w {
            return fail(format!(
                "cpu.pl1_min_w ({}) is greater than cpu.pl1_max_w ({})",
                cpu.pl1_min_w, cpu.pl1_max_w
            ));
        }
        if cpu.pl1_min_w > cpu.pl2_max_w {
            return fail(format!(
                "cpu.pl1_min_w ({}) is greater than cpu.pl2_max_w ({})",
                cpu.pl1_min_w, cpu.pl2_max_w
            ));
        }
        let gpu = &self.gpu;
        if gpu.power_min_w.as_milliwatts() < ABSOLUTE_GPU_POWER_FLOOR_MILLIWATTS {
            return fail(format!(
                "gpu.power_min_w ({}) is below the absolute floor of 5 W",
                gpu.power_min_w
            ));
        }
        if gpu.power_min_w > gpu.power_max_w {
            return fail(format!(
                "gpu.power_min_w ({}) is greater than gpu.power_max_w ({})",
                gpu.power_min_w, gpu.power_max_w
            ));
        }
        let wd = &self.watchdog;
        let degrees = |c: Celsius| c.as_millidegrees() / 1000;
        if !(50..=105).contains(&degrees(wd.cpu_critical_c)) {
            return fail(format!(
                "watchdog.cpu_critical_c ({}) must be within 50–105 °C",
                wd.cpu_critical_c
            ));
        }
        if !(50..=100).contains(&degrees(wd.gpu_critical_c)) {
            return fail(format!(
                "watchdog.gpu_critical_c ({}) must be within 50–100 °C",
                wd.gpu_critical_c
            ));
        }
        if !(1..=300).contains(&wd.sustain_s) {
            return fail(format!(
                "watchdog.sustain_s ({}) must be within 1–300 s",
                wd.sustain_s
            ));
        }
        if wd.hysteresis_c.as_millidegrees() > 20_000 {
            return fail(format!(
                "watchdog.hysteresis_c ({}) must not exceed 20 °C",
                wd.hysteresis_c
            ));
        }
        if wd.cooldown_s > 3_600 {
            return fail(format!(
                "watchdog.cooldown_s ({}) must not exceed 3600 s",
                wd.cooldown_s
            ));
        }
        let exp = &self.experiment;
        if exp.default_timeout_s == 0 || exp.default_timeout_s > exp.max_timeout_s {
            return fail(format!(
                "experiment.default_timeout_s ({}) must be within 1 and experiment.max_timeout_s ({})",
                exp.default_timeout_s, exp.max_timeout_s
            ));
        }
        if exp.max_timeout_s > 3_600 {
            return fail(format!(
                "experiment.max_timeout_s ({}) must not exceed 3600 s",
                exp.max_timeout_s
            ));
        }
        let rec = &self.reconcile;
        if !(1..=3_600).contains(&rec.interval_s) {
            return fail(format!(
                "reconcile.interval_s ({}) must be within 1–3600 s",
                rec.interval_s
            ));
        }
        if rec.max_reverts == 0 {
            return fail("reconcile.max_reverts must be at least 1".to_owned());
        }
        if rec.window_s < rec.interval_s {
            return fail(format!(
                "reconcile.window_s ({}) must be at least reconcile.interval_s ({})",
                rec.window_s, rec.interval_s
            ));
        }
        Ok(())
    }

    pub fn cpu_bounds(
        &self,
        firmware_ceiling: Option<CpuPowerLimits>,
    ) -> Result<CpuBounds, SafetyViolation> {
        let mut pl1_max = self.cpu.pl1_max_w;
        let mut pl2_max = self.cpu.pl2_max_w;
        if !self.cpu.allow_above_factory {
            let ceiling = firmware_ceiling.ok_or(SafetyViolation::FirmwareCeilingUnknown)?;
            pl1_max = pl1_max.min(ceiling.pl1());
            pl2_max = pl2_max.min(ceiling.pl2());
        }
        let pl1 = WattRange::new(self.cpu.pl1_min_w, pl1_max)
            .map_err(|_| SafetyViolation::EmptyRange("CPU PL1"))?;
        if pl2_max < self.cpu.pl1_min_w {
            return Err(SafetyViolation::EmptyRange("CPU PL2"));
        }
        Ok(CpuBounds { pl1, pl2_max })
    }

    pub fn validate_cpu_limits(
        &self,
        requested: CpuPowerLimits,
        firmware_ceiling: Option<CpuPowerLimits>,
    ) -> Result<CpuPowerLimits, SafetyViolation> {
        let bounds = self.cpu_bounds(firmware_ceiling)?;
        if !bounds.pl1.contains(requested.pl1()) {
            return Err(SafetyViolation::CpuPl1OutOfRange {
                requested: requested.pl1(),
                allowed: bounds.pl1,
            });
        }
        if requested.pl2() > bounds.pl2_max {
            let allowed = WattRange::new(requested.pl1(), bounds.pl2_max)
                .map_err(|_| SafetyViolation::EmptyRange("CPU PL2"))?;
            return Err(SafetyViolation::CpuPl2OutOfRange {
                requested: requested.pl2(),
                allowed,
            });
        }
        Ok(requested)
    }

    pub fn gpu_power_bounds(
        &self,
        hardware: Option<WattRange>,
    ) -> Result<WattRange, SafetyViolation> {
        let hardware = hardware.ok_or(SafetyViolation::CapabilityMissing("GPU power limit"))?;
        let min = self.gpu.power_min_w.max(hardware.min());
        let max = self.gpu.power_max_w.min(hardware.max());
        WattRange::new(min, max).map_err(|_| SafetyViolation::EmptyRange("GPU power limit"))
    }

    pub fn validate_gpu_power(
        &self,
        requested: Watts,
        hardware: Option<WattRange>,
    ) -> Result<Watts, SafetyViolation> {
        let allowed = self.gpu_power_bounds(hardware)?;
        if !allowed.contains(requested) {
            return Err(SafetyViolation::GpuPowerOutOfRange { requested, allowed });
        }
        Ok(requested)
    }

    pub fn validate_gpu_clocks(
        &self,
        requested: GpuClockRange,
        hardware_max: Option<ClockMhz>,
    ) -> Result<GpuClockRange, SafetyViolation> {
        if requested.max() < self.gpu.clock_floor_mhz {
            return Err(SafetyViolation::GpuClockBelowFloor {
                requested: requested.max(),
                floor: self.gpu.clock_floor_mhz,
            });
        }
        if let Some(hardware_max) = hardware_max
            && requested.max() > hardware_max
        {
            return Err(SafetyViolation::GpuClockAboveHardware {
                requested: requested.max(),
                hardware_max,
            });
        }
        Ok(requested)
    }

    pub fn validate_spec(
        &self,
        spec: &ProfileSpec,
        ctx: &ValidationContext<'_>,
    ) -> Result<ValidatedSpec, SafetyViolation> {
        let caps = ctx.capabilities;
        if spec.is_empty() {
            return Err(SafetyViolation::EmptyProfile);
        }
        if let Some(profile) = spec.thermal_profile
            && !caps.supports_profile(profile)
        {
            return Err(SafetyViolation::UnsupportedThermalProfile(profile));
        }
        if let Some(limits) = spec.cpu_limits {
            if caps.cpu_power.is_none_or(|cpu| !cpu.msr) {
                return Err(SafetyViolation::CapabilityMissing("CPU power limits"));
            }
            self.validate_cpu_limits(limits, ctx.firmware_ceiling)?;
        }
        if spec.turbo.is_some() && !caps.turbo {
            return Err(SafetyViolation::CapabilityMissing("turbo boost control"));
        }
        self.validate_fans(spec, caps)?;
        if let Some(limit) = spec.gpu.power_limit {
            let gpu = caps
                .gpu
                .as_ref()
                .ok_or(SafetyViolation::CapabilityMissing("GPU control"))?;
            self.validate_gpu_power(limit, gpu.power_limit_range)?;
        }
        if let Some(range) = spec.gpu.locked_clocks {
            let gpu = caps
                .gpu
                .as_ref()
                .ok_or(SafetyViolation::CapabilityMissing("GPU control"))?;
            if !gpu.supports_locked_clocks {
                return Err(SafetyViolation::CapabilityMissing("GPU locked clocks"));
            }
            self.validate_gpu_clocks(range, gpu.max_graphics_clock)?;
        }
        Ok(ValidatedSpec(spec.clone()))
    }

    fn validate_fans(
        &self,
        spec: &ProfileSpec,
        caps: &Capabilities,
    ) -> Result<(), SafetyViolation> {
        if spec.fan_boost.is_empty() {
            return Ok(());
        }
        if self.fans.boost_requires_custom && spec.thermal_profile != Some(ThermalProfile::Custom) {
            return Err(SafetyViolation::FanBoostRequiresCustom);
        }
        let mut seen = BTreeSet::new();
        for setting in &spec.fan_boost {
            let fan = caps
                .fan(setting.fan)
                .ok_or(SafetyViolation::UnknownFan(setting.fan))?;
            if !fan.boost_writable {
                return Err(SafetyViolation::FanBoostNotWritable(setting.fan));
            }
            if !seen.insert(setting.fan) {
                return Err(SafetyViolation::DuplicateFan(setting.fan));
            }
            if setting.boost < self.fans.custom_min_boost {
                return Err(SafetyViolation::FanBoostBelowMinimum {
                    fan: setting.fan,
                    requested: setting.boost,
                    minimum: self.fans.custom_min_boost,
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::CpuPowerCapabilities;
    use crate::gpu::{GpuCapabilities, GpuTarget};
    use crate::thermal::{FanBoostSetting, FanInfo};
    use crate::units::Rpm;

    fn w(value: f64) -> Watts {
        Watts::from_watts(value).unwrap()
    }

    fn limits(pl1: f64, pl2: f64) -> CpuPowerLimits {
        CpuPowerLimits::new(w(pl1), w(pl2)).unwrap()
    }

    fn mhz(value: u32) -> ClockMhz {
        ClockMhz::new(value).unwrap()
    }

    fn fan(id: u8) -> FanId {
        FanId::new(id).unwrap()
    }

    /// Capabilities mirroring the Dell G15 5530 inventory.
    fn g15_capabilities() -> Capabilities {
        Capabilities {
            thermal_handler: Some("alienware-wmi".to_owned()),
            thermal_profiles: vec![
                ThermalProfile::LowPower,
                ThermalProfile::Quiet,
                ThermalProfile::Balanced,
                ThermalProfile::BalancedPerformance,
                ThermalProfile::Performance,
                ThermalProfile::Custom,
            ],
            fans: vec![
                FanInfo {
                    id: fan(1),
                    label: Some("CPU Fan".to_owned()),
                    max_rpm: Some(Rpm::new(4800).unwrap()),
                    boost_writable: true,
                },
                FanInfo {
                    id: fan(2),
                    label: Some("GPU Fan".to_owned()),
                    max_rpm: Some(Rpm::new(4800).unwrap()),
                    boost_writable: true,
                },
            ],
            cpu_power: Some(CpuPowerCapabilities {
                msr: true,
                mmio: true,
                pl2: true,
                energy_counter: true,
            }),
            turbo: true,
            gpu: Some(GpuCapabilities {
                name: "NVIDIA GeForce RTX 3050 6GB Laptop GPU".to_owned(),
                power_limit_range: Some(WattRange::new(w(1.0), w(95.0)).unwrap()),
                default_power_limit: Some(w(80.0)),
                max_graphics_clock: Some(mhz(2100)),
                supports_locked_clocks: true,
            }),
            power_source: true,
        }
    }

    fn ceiling() -> Option<CpuPowerLimits> {
        Some(limits(60.0, 80.0))
    }

    #[test]
    fn defaults_are_consistent() {
        let policy = SafetyPolicy::default();
        policy.check_consistency().unwrap();
        assert_eq!(policy.cpu.pl1_min_w, w(15.0));
        assert_eq!(policy.watchdog.cpu_critical_c.as_millidegrees(), 95_000);
        assert_eq!(policy.watchdog.gpu_critical_c.as_millidegrees(), 86_000);
        assert_eq!(policy.watchdog.sustain_s, 10);
        assert_eq!(policy.experiment.default_timeout_s, 30);
    }

    #[test]
    fn empty_file_yields_defaults() {
        assert_eq!(
            SafetyPolicy::from_toml_str("").unwrap(),
            SafetyPolicy::default()
        );
    }

    #[test]
    fn parses_documented_example() {
        let text = r#"
            [cpu]
            pl1_min_w = 15.0
            pl1_max_w = 120.0
            pl2_max_w = 160.0
            allow_above_factory = false

            [gpu]
            power_min_w = 35.0
            power_max_w = 120.0
            clock_floor_mhz = 600

            [watchdog]
            cpu_critical_c = 95
            gpu_critical_c = 86
            sustain_s = 10
            hysteresis_c = 3
            cooldown_s = 60

            [experiment]
            default_timeout_s = 30
            max_timeout_s = 300

            [reconcile]
            interval_s = 5
            max_reverts = 3
            window_s = 300
            platform_profile = "follow"
        "#;
        assert_eq!(
            SafetyPolicy::from_toml_str(text).unwrap(),
            SafetyPolicy::default()
        );
    }

    #[test]
    fn rejects_unknown_keys_and_invalid_values() {
        assert!(matches!(
            SafetyPolicy::from_toml_str("[cpu]\npl1_min = 10"),
            Err(PolicyError::Parse(_))
        ));
        assert!(matches!(
            SafetyPolicy::from_toml_str("[cpu]\npl1_min_w = -1"),
            Err(PolicyError::Parse(_))
        ));
        assert!(matches!(
            SafetyPolicy::from_toml_str("[reconcile]\nplatform_profile = \"fight\""),
            Err(PolicyError::Parse(_))
        ));
    }

    #[test]
    fn rejects_inconsistent_policies() {
        let cases = [
            "[cpu]\npl1_min_w = 4",
            "[cpu]\npl1_min_w = 50\npl1_max_w = 40",
            "[cpu]\npl1_min_w = 50\npl2_max_w = 40",
            "[gpu]\npower_min_w = 2",
            "[gpu]\npower_min_w = 100\npower_max_w = 90",
            "[watchdog]\ncpu_critical_c = 110",
            "[watchdog]\ngpu_critical_c = 40",
            "[watchdog]\nsustain_s = 0",
            "[watchdog]\nhysteresis_c = 25",
            "[experiment]\ndefault_timeout_s = 0",
            "[experiment]\ndefault_timeout_s = 400",
            "[reconcile]\nmax_reverts = 0",
            "[reconcile]\ninterval_s = 10\nwindow_s = 5",
        ];
        for case in cases {
            assert!(
                matches!(
                    SafetyPolicy::from_toml_str(case),
                    Err(PolicyError::Inconsistent(_))
                ),
                "{case:?} should be rejected"
            );
        }
    }

    #[test]
    fn pl1_below_floor_is_rejected() {
        let policy = SafetyPolicy::default();
        let err = policy
            .validate_cpu_limits(limits(10.0, 20.0), ceiling())
            .unwrap_err();
        assert_eq!(
            err,
            SafetyViolation::CpuPl1OutOfRange {
                requested: w(10.0),
                allowed: WattRange::new(w(15.0), w(60.0)).unwrap(),
            }
        );
    }

    #[test]
    fn firmware_ceiling_caps_limits_by_default() {
        let policy = SafetyPolicy::default();
        assert!(
            policy
                .validate_cpu_limits(limits(45.0, 60.0), ceiling())
                .is_ok()
        );
        assert!(
            policy
                .validate_cpu_limits(limits(60.0, 80.0), ceiling())
                .is_ok()
        );
        assert!(matches!(
            policy.validate_cpu_limits(limits(65.0, 80.0), ceiling()),
            Err(SafetyViolation::CpuPl1OutOfRange { .. })
        ));
        let err = policy
            .validate_cpu_limits(limits(45.0, 90.0), ceiling())
            .unwrap_err();
        assert_eq!(
            err,
            SafetyViolation::CpuPl2OutOfRange {
                requested: w(90.0),
                allowed: WattRange::new(w(45.0), w(80.0)).unwrap(),
            }
        );
    }

    #[test]
    fn unknown_ceiling_fails_closed_unless_above_factory_is_allowed() {
        let mut policy = SafetyPolicy::default();
        assert_eq!(
            policy.validate_cpu_limits(limits(45.0, 60.0), None),
            Err(SafetyViolation::FirmwareCeilingUnknown)
        );
        policy.cpu.allow_above_factory = true;
        assert!(
            policy
                .validate_cpu_limits(limits(100.0, 150.0), None)
                .is_ok()
        );
        assert!(matches!(
            policy.validate_cpu_limits(limits(100.0, 170.0), None),
            Err(SafetyViolation::CpuPl2OutOfRange { .. })
        ));
    }

    #[test]
    fn empty_intersection_is_reported() {
        let policy = SafetyPolicy::default();
        let tiny_ceiling = Some(limits(10.0, 12.0));
        assert_eq!(
            policy.cpu_bounds(tiny_ceiling),
            Err(SafetyViolation::EmptyRange("CPU PL1"))
        );
    }

    #[test]
    fn gpu_power_uses_intersection_with_hardware() {
        let policy = SafetyPolicy::default();
        let hardware = Some(WattRange::new(w(1.0), w(95.0)).unwrap());
        assert_eq!(
            policy.gpu_power_bounds(hardware).unwrap(),
            WattRange::new(w(35.0), w(95.0)).unwrap()
        );
        assert!(policy.validate_gpu_power(w(60.0), hardware).is_ok());
        assert!(matches!(
            policy.validate_gpu_power(w(20.0), hardware),
            Err(SafetyViolation::GpuPowerOutOfRange { .. })
        ));
        assert!(matches!(
            policy.validate_gpu_power(w(100.0), hardware),
            Err(SafetyViolation::GpuPowerOutOfRange { .. })
        ));
        assert_eq!(
            policy.validate_gpu_power(w(60.0), None),
            Err(SafetyViolation::CapabilityMissing("GPU power limit"))
        );
    }

    #[test]
    fn gpu_clock_floor_and_hardware_maximum() {
        let policy = SafetyPolicy::default();
        let range = |min, max| GpuClockRange::new(mhz(min), mhz(max)).unwrap();
        assert!(
            policy
                .validate_gpu_clocks(range(210, 1500), Some(mhz(2100)))
                .is_ok()
        );
        assert!(matches!(
            policy.validate_gpu_clocks(range(210, 500), Some(mhz(2100))),
            Err(SafetyViolation::GpuClockBelowFloor { .. })
        ));
        assert!(matches!(
            policy.validate_gpu_clocks(range(210, 2500), Some(mhz(2100))),
            Err(SafetyViolation::GpuClockAboveHardware { .. })
        ));
    }

    #[test]
    fn experiment_timeout_resolution() {
        let policy = ExperimentPolicy::default();
        assert_eq!(policy.timeout(None).unwrap(), Duration::from_secs(30));
        assert_eq!(policy.timeout(Some(120)).unwrap(), Duration::from_secs(120));
        assert_eq!(policy.timeout(Some(0)), Err(SafetyViolation::TimeoutZero));
        assert_eq!(
            policy.timeout(Some(301)),
            Err(SafetyViolation::TimeoutTooLong {
                requested: 301,
                max: 300
            })
        );
    }

    fn validate(spec: &ProfileSpec) -> Result<ValidatedSpec, SafetyViolation> {
        let caps = g15_capabilities();
        let ctx = ValidationContext {
            capabilities: &caps,
            firmware_ceiling: ceiling(),
        };
        SafetyPolicy::default().validate_spec(spec, &ctx)
    }

    #[test]
    fn full_custom_profile_is_accepted() {
        let spec = ProfileSpec {
            thermal_profile: Some(ThermalProfile::Custom),
            turbo: Some(false),
            cpu_limits: Some(limits(35.0, 45.0)),
            gpu: GpuTarget {
                power_limit: Some(w(50.0)),
                locked_clocks: Some(GpuClockRange::new(mhz(210), mhz(1500)).unwrap()),
            },
            fan_boost: vec![
                FanBoostSetting {
                    fan: fan(1),
                    boost: FanBoost::new(160),
                },
                FanBoostSetting {
                    fan: fan(2),
                    boost: FanBoost::new(160),
                },
            ],
        };
        assert_eq!(validate(&spec).unwrap().spec(), &spec);
    }

    #[test]
    fn spec_rejections() {
        let boost = |id| FanBoostSetting {
            fan: fan(id),
            boost: FanBoost::new(100),
        };
        assert_eq!(
            validate(&ProfileSpec::default()),
            Err(SafetyViolation::EmptyProfile)
        );
        assert_eq!(
            validate(&ProfileSpec {
                thermal_profile: Some(ThermalProfile::Cool),
                ..ProfileSpec::default()
            }),
            Err(SafetyViolation::UnsupportedThermalProfile(
                ThermalProfile::Cool
            ))
        );
        assert_eq!(
            validate(&ProfileSpec {
                thermal_profile: Some(ThermalProfile::Balanced),
                fan_boost: vec![boost(1)],
                ..ProfileSpec::default()
            }),
            Err(SafetyViolation::FanBoostRequiresCustom)
        );
        assert_eq!(
            validate(&ProfileSpec {
                thermal_profile: Some(ThermalProfile::Custom),
                fan_boost: vec![boost(3)],
                ..ProfileSpec::default()
            }),
            Err(SafetyViolation::UnknownFan(fan(3)))
        );
        assert_eq!(
            validate(&ProfileSpec {
                thermal_profile: Some(ThermalProfile::Custom),
                fan_boost: vec![boost(1), boost(1)],
                ..ProfileSpec::default()
            }),
            Err(SafetyViolation::DuplicateFan(fan(1)))
        );
        assert!(matches!(
            validate(&ProfileSpec {
                cpu_limits: Some(limits(70.0, 80.0)),
                ..ProfileSpec::default()
            }),
            Err(SafetyViolation::CpuPl1OutOfRange { .. })
        ));
    }

    #[test]
    fn missing_capabilities_are_rejected() {
        let caps = Capabilities::default();
        let ctx = ValidationContext {
            capabilities: &caps,
            firmware_ceiling: ceiling(),
        };
        let policy = SafetyPolicy::default();
        let cases = [
            (
                ProfileSpec {
                    cpu_limits: Some(limits(35.0, 45.0)),
                    ..ProfileSpec::default()
                },
                SafetyViolation::CapabilityMissing("CPU power limits"),
            ),
            (
                ProfileSpec {
                    turbo: Some(false),
                    ..ProfileSpec::default()
                },
                SafetyViolation::CapabilityMissing("turbo boost control"),
            ),
            (
                ProfileSpec {
                    gpu: GpuTarget {
                        power_limit: Some(w(50.0)),
                        locked_clocks: None,
                    },
                    ..ProfileSpec::default()
                },
                SafetyViolation::CapabilityMissing("GPU control"),
            ),
        ];
        for (spec, expected) in cases {
            assert_eq!(policy.validate_spec(&spec, &ctx), Err(expected));
        }
    }

    #[test]
    fn fan_minimum_boost_is_enforced() {
        let caps = g15_capabilities();
        let ctx = ValidationContext {
            capabilities: &caps,
            firmware_ceiling: ceiling(),
        };
        let mut policy = SafetyPolicy::default();
        policy.fans.custom_min_boost = FanBoost::new(64);
        let spec = ProfileSpec {
            thermal_profile: Some(ThermalProfile::Custom),
            fan_boost: vec![FanBoostSetting {
                fan: fan(1),
                boost: FanBoost::new(10),
            }],
            ..ProfileSpec::default()
        };
        assert_eq!(
            policy.validate_spec(&spec, &ctx),
            Err(SafetyViolation::FanBoostBelowMinimum {
                fan: fan(1),
                requested: FanBoost::new(10),
                minimum: FanBoost::new(64),
            })
        );
    }

    mod properties {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #[test]
            fn accepted_cpu_limits_respect_every_bound(
                pl1 in 1_000u32..200_000,
                extra in 0u32..100_000,
                ceil1 in 20_000u32..150_000,
                ceil_extra in 0u32..100_000,
            ) {
                let policy = SafetyPolicy::default();
                let requested = CpuPowerLimits::new(
                    Watts::from_milliwatts(pl1).unwrap(),
                    Watts::from_milliwatts(pl1 + extra).unwrap(),
                ).unwrap();
                let ceiling = CpuPowerLimits::new(
                    Watts::from_milliwatts(ceil1).unwrap(),
                    Watts::from_milliwatts(ceil1 + ceil_extra).unwrap(),
                ).unwrap();
                if let Ok(accepted) = policy.validate_cpu_limits(requested, Some(ceiling)) {
                    prop_assert!(accepted.pl1() >= policy.cpu.pl1_min_w);
                    prop_assert!(accepted.pl1() <= policy.cpu.pl1_max_w);
                    prop_assert!(accepted.pl1() <= ceiling.pl1());
                    prop_assert!(accepted.pl2() <= policy.cpu.pl2_max_w);
                    prop_assert!(accepted.pl2() <= ceiling.pl2());
                    prop_assert!(accepted.pl2() >= accepted.pl1());
                }
            }

            #[test]
            fn accepted_gpu_power_is_inside_both_ranges(
                requested in 0u32..200_000,
                hw_min in 0u32..60_000,
                hw_span in 0u32..100_000,
            ) {
                let policy = SafetyPolicy::default();
                let hardware = WattRange::new(
                    Watts::from_milliwatts(hw_min).unwrap(),
                    Watts::from_milliwatts(hw_min + hw_span).unwrap(),
                ).unwrap();
                let requested = Watts::from_milliwatts(requested).unwrap();
                if let Ok(accepted) = policy.validate_gpu_power(requested, Some(hardware)) {
                    prop_assert!(hardware.contains(accepted));
                    prop_assert!(accepted >= policy.gpu.power_min_w);
                    prop_assert!(accepted <= policy.gpu.power_max_w);
                }
            }
        }
    }
}
