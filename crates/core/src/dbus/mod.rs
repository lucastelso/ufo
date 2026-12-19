//! Wire types of the `io.github.lucastelso.Ufo1` D-Bus API, shared by the daemon and its
//! clients.
//!
//! They are kept apart from the domain types so the file formats (TOML profiles, the safety
//! policy) and the bus contract can evolve independently. Physical values travel as plain
//! numbers in fixed units (W, °C, MHz, RPM, %); `Option<T>` travels as an array of zero or one
//! element. The daemon converts every value it receives back into validated newtypes before
//! using it.

use serde::{Deserialize, Serialize};
use zbus::Type;

use crate::capabilities::{Capabilities, CpuPowerCapabilities};
use crate::gpu::{GpuCapabilities, GpuClockRange, GpuTarget};
use crate::power::{CpuPowerLimits, RaplZoneLimits, WattRange};
use crate::profile::{Profile, ProfileSpec, ProfileStatus};
use crate::thermal::{FanBoostSetting, FanId, FanInfo, ThermalProfile};
use crate::units::{ClockMhz, FanBoost, Watts};

#[cfg(feature = "dbus-client")]
pub mod client;

pub const BUS_NAME: &str = "io.github.lucastelso.Ufo1";
pub const OBJECT_PATH: &str = "/io/github/lucastelso/Ufo1";
pub const MANAGER_INTERFACE: &str = "io.github.lucastelso.Ufo1.Manager";
pub const TELEMETRY_INTERFACE: &str = "io.github.lucastelso.Ufo1.Telemetry";
pub const ERROR_PREFIX: &str = "io.github.lucastelso.Ufo1.Error";

fn watts(value: Watts) -> f64 {
    value.as_watts()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RaplLimitsDto {
    pub pl1_w: f64,
    pub pl2_w: Option<f64>,
}

impl From<RaplZoneLimits> for RaplLimitsDto {
    fn from(limits: RaplZoneLimits) -> Self {
        Self {
            pl1_w: watts(limits.pl1),
            pl2_w: limits.pl2.map(watts),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct WattRangeDto {
    pub min_w: f64,
    pub max_w: f64,
}

impl From<WattRange> for WattRangeDto {
    fn from(range: WattRange) -> Self {
        Self {
            min_w: watts(range.min()),
            max_w: watts(range.max()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct FanBoostDto {
    pub fan: u8,
    pub boost: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct GpuStateDto {
    pub runtime_suspended: bool,
    pub power_limit_w: Option<f64>,
    pub enforced_power_limit_w: Option<f64>,
}

/// A service that may write to the same hardware as ufo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AgentDto {
    pub unit: String,
    /// False when systemd has no such unit file; such a unit can never interfere.
    pub installed: bool,
    /// systemd `ActiveState` (`active`, `inactive`, …).
    pub active_state: String,
    /// While active, this agent forces the daemon into observe-only mode.
    pub blocks_control: bool,
}

/// Slow-changing daemon and hardware state. Fast readings (temperatures, power, RPM) travel in
/// the telemetry `Sample` signal instead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct StateDto {
    pub observe_only: bool,
    pub observe_only_reasons: Vec<String>,
    /// Kernel name of the current platform profile.
    pub thermal_profile: Option<String>,
    /// `ac`, `battery` or `unknown`.
    pub power_source: String,
    pub turbo: Option<bool>,
    pub cpu_msr: Option<RaplLimitsDto>,
    pub cpu_mmio: Option<RaplLimitsDto>,
    pub cpu_effective: Option<RaplLimitsDto>,
    pub fan_boost: Vec<FanBoostDto>,
    pub gpu: Option<GpuStateDto>,
    pub agents: Vec<AgentDto>,
    /// Settings ufo applied and maintains; `None` while the firmware is in charge.
    pub active_profile: Option<ActiveProfileDto>,
    pub experiment: Option<ExperimentDto>,
    pub watchdog: WatchdogDto,
    /// Knobs that another agent keeps reverting; ufo stopped re-applying them.
    pub contended: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ActiveProfileDto {
    /// Empty for manual settings and confirmed ad-hoc experiments.
    pub name: String,
    pub custom: bool,
    /// Knobs ufo keeps applied.
    pub spec: ProfileSpecDto,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ExperimentDto {
    pub id: String,
    pub deadline_ms: i64,
    /// Profile being tried, if the experiment came from `TryProfile`.
    pub profile: Option<String>,
    pub spec: ProfileSpecDto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct WatchdogDto {
    pub armed: bool,
    /// Seconds left before new experiments and custom profiles are accepted again.
    pub cooldown_s: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct FanInfoDto {
    pub id: u8,
    pub label: Option<String>,
    pub max_rpm: Option<u32>,
    pub boost_writable: bool,
}

/// The G key of the keyboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct GKeyDto {
    /// The user wants it to toggle G-Mode.
    pub enabled: bool,
    /// The internal keyboard has one.
    pub available: bool,
    /// Why ufod cannot listen to it; empty when all is well.
    pub problem: String,
}

/// Where 100 % lies for a fan (ADR-020).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct FanScaleDto {
    pub fan: u8,
    /// Raw boost from which the fan runs at full speed: 100 %.
    pub full_boost: u8,
    /// RPM at each 5 % of the scale, from 0 to 100 %; `None` where nothing has been measured.
    pub rpm: Vec<Option<u32>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CurvePointDto {
    pub temperature_c: u8,
    pub boost_percent: u8,
}

/// Boost by temperature of a fan left on automatic in the `custom` profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct FanCurveDto {
    pub fan: u8,
    /// `cpu`, `gpu` or `hottest`.
    pub sensor: String,
    pub points: Vec<CurvePointDto>,
    /// The user has not changed it.
    pub is_default: bool,
}

/// Speed a fan is expected to reach, in the `custom` profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct FanEstimateDto {
    pub fan: u8,
    /// RPM at each 5 % of boost, from 0 to 100 %; `None` where nothing has been measured.
    pub rpm: Vec<Option<u32>>,
}

impl From<&FanInfo> for FanInfoDto {
    fn from(fan: &FanInfo) -> Self {
        Self {
            id: fan.id.channel(),
            label: fan.label.clone(),
            max_rpm: fan.max_rpm.map(|rpm| rpm.get()),
            boost_writable: fan.boost_writable,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CpuPowerCapabilitiesDto {
    pub msr: bool,
    pub mmio: bool,
    pub pl2: bool,
    pub energy_counter: bool,
}

impl From<CpuPowerCapabilities> for CpuPowerCapabilitiesDto {
    fn from(cpu: CpuPowerCapabilities) -> Self {
        Self {
            msr: cpu.msr,
            mmio: cpu.mmio,
            pl2: cpu.pl2,
            energy_counter: cpu.energy_counter,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct GpuCapabilitiesDto {
    pub name: String,
    pub power_limit_range: Option<WattRangeDto>,
    pub default_power_limit_w: Option<f64>,
    pub max_graphics_clock_mhz: Option<u32>,
    pub supports_locked_clocks: bool,
}

impl From<&GpuCapabilities> for GpuCapabilitiesDto {
    fn from(gpu: &GpuCapabilities) -> Self {
        Self {
            name: gpu.name.clone(),
            power_limit_range: gpu.power_limit_range.map(WattRangeDto::from),
            default_power_limit_w: gpu.default_power_limit.map(watts),
            max_graphics_clock_mhz: gpu.max_graphics_clock.map(|mhz| mhz.get()),
            supports_locked_clocks: gpu.supports_locked_clocks,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CapabilitiesDto {
    pub thermal_handler: Option<String>,
    /// Kernel names of the profiles the handler offers.
    pub thermal_profiles: Vec<String>,
    pub fans: Vec<FanInfoDto>,
    pub cpu_power: Option<CpuPowerCapabilitiesDto>,
    pub turbo: bool,
    pub gpu: Option<GpuCapabilitiesDto>,
    pub power_source: bool,
}

impl From<&Capabilities> for CapabilitiesDto {
    fn from(caps: &Capabilities) -> Self {
        Self {
            thermal_handler: caps.thermal_handler.clone(),
            thermal_profiles: caps
                .thermal_profiles
                .iter()
                .map(|p| p.as_kernel_str().to_owned())
                .collect(),
            fans: caps.fans.iter().map(FanInfoDto::from).collect(),
            cpu_power: caps.cpu_power.map(CpuPowerCapabilitiesDto::from),
            turbo: caps.turbo,
            gpu: caps.gpu.as_ref().map(GpuCapabilitiesDto::from),
            power_source: caps.power_source,
        }
    }
}

/// A value received over D-Bus that does not form a valid domain value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct DtoError(pub String);

fn invalid(error: impl std::fmt::Display) -> DtoError {
    DtoError(error.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CpuLimitsDto {
    pub pl1_w: f64,
    pub pl2_w: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ClockRangeDto {
    pub min_mhz: u32,
    pub max_mhz: u32,
}

/// Knobs of a profile. Absent values and an empty fan list mean "leave unchanged".
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ProfileSpecDto {
    /// Kernel name of a platform profile.
    pub thermal_profile: Option<String>,
    pub turbo: Option<bool>,
    pub cpu_limits: Option<CpuLimitsDto>,
    pub gpu_power_limit_w: Option<f64>,
    pub gpu_locked_clocks: Option<ClockRangeDto>,
    pub fan_boost: Vec<FanBoostDto>,
}

impl From<&ProfileSpec> for ProfileSpecDto {
    fn from(spec: &ProfileSpec) -> Self {
        Self {
            thermal_profile: spec.thermal_profile.map(|p| p.as_kernel_str().to_owned()),
            turbo: spec.turbo,
            cpu_limits: spec.cpu_limits.map(|l| CpuLimitsDto {
                pl1_w: watts(l.pl1()),
                pl2_w: watts(l.pl2()),
            }),
            gpu_power_limit_w: spec.gpu.power_limit.map(watts),
            gpu_locked_clocks: spec.gpu.locked_clocks.map(|r| ClockRangeDto {
                min_mhz: r.min().get(),
                max_mhz: r.max().get(),
            }),
            fan_boost: spec
                .fan_boost
                .iter()
                .map(|f| FanBoostDto {
                    fan: f.fan.channel(),
                    boost: f.boost.get(),
                })
                .collect(),
        }
    }
}

/// Converts every value into its validated newtype; this is where malformed input from the bus
/// stops. Policy limits are checked afterwards by the daemon.
impl TryFrom<ProfileSpecDto> for ProfileSpec {
    type Error = DtoError;

    fn try_from(dto: ProfileSpecDto) -> Result<Self, Self::Error> {
        let thermal_profile = dto
            .thermal_profile
            .map(|name| {
                ThermalProfile::from_kernel_str(&name)
                    .ok_or_else(|| DtoError(format!("unknown thermal profile {name:?}")))
            })
            .transpose()?;
        let cpu_limits = dto
            .cpu_limits
            .map(|l| {
                let pl1 = Watts::from_watts(l.pl1_w).map_err(invalid)?;
                let pl2 = Watts::from_watts(l.pl2_w).map_err(invalid)?;
                CpuPowerLimits::new(pl1, pl2).map_err(invalid)
            })
            .transpose()?;
        let power_limit = dto
            .gpu_power_limit_w
            .map(|w| Watts::from_watts(w).map_err(invalid))
            .transpose()?;
        let locked_clocks = dto
            .gpu_locked_clocks
            .map(|r| {
                let min = ClockMhz::new(r.min_mhz).map_err(invalid)?;
                let max = ClockMhz::new(r.max_mhz).map_err(invalid)?;
                GpuClockRange::new(min, max).map_err(invalid)
            })
            .transpose()?;
        let fan_boost = dto
            .fan_boost
            .into_iter()
            .map(|f| {
                Ok(FanBoostSetting {
                    fan: FanId::new(f.fan).map_err(invalid)?,
                    boost: FanBoost::new(f.boost),
                })
            })
            .collect::<Result<Vec<_>, DtoError>>()?;
        Ok(ProfileSpec {
            thermal_profile,
            turbo: dto.turbo,
            cpu_limits,
            gpu: GpuTarget {
                power_limit,
                locked_clocks,
            },
            fan_boost,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ProfileDto {
    pub name: String,
    /// `draft`, `confirmed` or `boot_validated`.
    pub status: String,
    /// Built-in firmware profiles cannot be edited or deleted.
    pub builtin: bool,
    pub spec: ProfileSpecDto,
}

impl ProfileDto {
    pub fn new(profile: &Profile, builtin: bool) -> Self {
        Self {
            name: profile.name.to_string(),
            status: match profile.status() {
                ProfileStatus::Draft => "draft",
                ProfileStatus::Confirmed => "confirmed",
                ProfileStatus::BootValidated => "boot_validated",
            }
            .to_owned(),
            builtin,
            spec: ProfileSpecDto::from(&profile.spec),
        }
    }
}

/// Ranges a request must fit: the intersection of hardware, safety policy and firmware ceiling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct LimitsDto {
    pub cpu_pl1: Option<WattRangeDto>,
    pub cpu_pl2_max_w: Option<f64>,
    /// Why CPU limits cannot be changed, when the ranges are absent.
    pub cpu_unavailable: Option<String>,
    pub gpu_power: Option<WattRangeDto>,
    pub gpu_clock_floor_mhz: u32,
    pub gpu_clock_max_mhz: Option<u32>,
    pub fan_min_boost: u8,
    pub fan_boost_requires_custom: bool,
    pub experiment_default_timeout_s: u32,
    pub experiment_max_timeout_s: u32,
    /// Thermal watchdog thresholds, in °C.
    pub cpu_critical_c: f64,
    pub gpu_critical_c: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct MetricValueDto {
    pub key: String,
    pub value: f64,
}

/// One sampling tick, as in the `Sample` signal. Unknown profile or power source is `""`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SampleDto {
    pub ts_ms: i64,
    pub values: Vec<MetricValueDto>,
    pub profile: String,
    pub power_source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct MetricDto {
    pub key: String,
    pub unit: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PointDto {
    pub ts_ms: i64,
    pub avg: f64,
    pub min: f64,
    pub max: f64,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SeriesDto {
    pub key: String,
    pub unit: String,
    pub granularity: String,
    pub points: Vec<PointDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct EventDto {
    pub ts_ms: i64,
    pub kind: String,
    pub detail: String,
}

#[cfg(test)]
mod tests {
    use zbus::wire::{Endian, serialized::Context, to_bytes};

    use super::*;
    use crate::gpu::GpuCapabilities;
    use crate::thermal::{FanId, ThermalProfile};
    use crate::units::{ClockMhz, Rpm};

    fn round_trip<T>(value: &T) -> T
    where
        T: Serialize + for<'de> Deserialize<'de> + Type,
    {
        let ctxt = Context::new(Endian::Little, 0);
        let encoded = to_bytes(ctxt, value).unwrap();
        encoded.deserialize().unwrap().0
    }

    fn g15_capabilities() -> Capabilities {
        Capabilities {
            thermal_handler: Some("alienware-wmi".to_owned()),
            thermal_profiles: vec![ThermalProfile::Balanced, ThermalProfile::Performance],
            fans: vec![FanInfo {
                id: FanId::new(1).unwrap(),
                label: Some("CPU Fan".to_owned()),
                max_rpm: Some(Rpm::new(4800).unwrap()),
                boost_writable: true,
            }],
            cpu_power: Some(CpuPowerCapabilities {
                msr: true,
                mmio: true,
                pl2: true,
                energy_counter: true,
            }),
            turbo: true,
            gpu: Some(GpuCapabilities {
                name: "NVIDIA GeForce RTX 3050 6GB Laptop GPU".to_owned(),
                power_limit_range: Some(
                    WattRange::new(
                        Watts::from_watts(1.0).unwrap(),
                        Watts::from_watts(95.0).unwrap(),
                    )
                    .unwrap(),
                ),
                default_power_limit: Some(Watts::from_watts(80.0).unwrap()),
                max_graphics_clock: Some(ClockMhz::new(2100).unwrap()),
                supports_locked_clocks: true,
            }),
            power_source: true,
        }
    }

    #[test]
    fn capabilities_survive_the_wire() {
        let dto = CapabilitiesDto::from(&g15_capabilities());
        assert_eq!(dto.thermal_profiles, vec!["balanced", "performance"]);
        let gpu = dto.gpu.as_ref().unwrap();
        assert_eq!(
            gpu.power_limit_range,
            Some(WattRangeDto {
                min_w: 1.0,
                max_w: 95.0
            })
        );
        assert_eq!(round_trip(&dto), dto);
        assert_eq!(
            round_trip(&CapabilitiesDto::from(&Capabilities::default())),
            CapabilitiesDto::from(&Capabilities::default())
        );
    }

    #[test]
    fn state_with_absent_values_survives_the_wire() {
        let state = StateDto {
            observe_only: true,
            observe_only_reasons: vec!["awccd.service is active".to_owned()],
            thermal_profile: None,
            power_source: "ac".to_owned(),
            turbo: Some(true),
            cpu_msr: Some(RaplLimitsDto {
                pl1_w: 60.0,
                pl2_w: Some(80.0),
            }),
            cpu_mmio: None,
            cpu_effective: Some(RaplLimitsDto {
                pl1_w: 60.0,
                pl2_w: None,
            }),
            fan_boost: vec![FanBoostDto { fan: 1, boost: 100 }],
            gpu: Some(GpuStateDto {
                runtime_suspended: false,
                power_limit_w: None,
                enforced_power_limit_w: Some(85.0),
            }),
            agents: vec![AgentDto {
                unit: "awccd.service".to_owned(),
                installed: true,
                active_state: "active".to_owned(),
                blocks_control: true,
            }],
            active_profile: None,
            experiment: Some(ExperimentDto {
                id: "00000000000000ab".to_owned(),
                deadline_ms: 1_000,
                profile: None,
                spec: ProfileSpecDto::default(),
            }),
            watchdog: WatchdogDto::default(),
            contended: vec!["cpu_limits".to_owned()],
        };
        assert_eq!(round_trip(&state), state);
    }

    #[test]
    fn profile_specs_are_validated_on_the_way_in() {
        let dto = ProfileSpecDto {
            thermal_profile: Some("custom".to_owned()),
            turbo: Some(false),
            cpu_limits: Some(CpuLimitsDto {
                pl1_w: 35.0,
                pl2_w: 45.0,
            }),
            gpu_power_limit_w: Some(60.0),
            gpu_locked_clocks: Some(ClockRangeDto {
                min_mhz: 300,
                max_mhz: 1200,
            }),
            fan_boost: vec![FanBoostDto { fan: 1, boost: 200 }],
        };
        let spec = ProfileSpec::try_from(round_trip(&dto)).unwrap();
        assert_eq!(spec.thermal_profile, Some(ThermalProfile::Custom));
        assert_eq!(ProfileSpecDto::from(&spec), dto);

        let rejected = [
            ProfileSpecDto {
                thermal_profile: Some("turbo".to_owned()),
                ..ProfileSpecDto::default()
            },
            ProfileSpecDto {
                cpu_limits: Some(CpuLimitsDto {
                    pl1_w: 45.0,
                    pl2_w: 35.0,
                }),
                ..ProfileSpecDto::default()
            },
            ProfileSpecDto {
                gpu_power_limit_w: Some(f64::NAN),
                ..ProfileSpecDto::default()
            },
            ProfileSpecDto {
                gpu_locked_clocks: Some(ClockRangeDto {
                    min_mhz: 1200,
                    max_mhz: 300,
                }),
                ..ProfileSpecDto::default()
            },
            ProfileSpecDto {
                fan_boost: vec![FanBoostDto { fan: 0, boost: 1 }],
                ..ProfileSpecDto::default()
            },
        ];
        for dto in rejected {
            assert!(ProfileSpec::try_from(dto.clone()).is_err(), "{dto:?}");
        }
    }

    #[test]
    fn signatures_stay_within_the_dbus_limit() {
        for signature in [
            StateDto::SIGNATURE.to_string(),
            ProfileDto::SIGNATURE.to_string(),
            LimitsDto::SIGNATURE.to_string(),
            CapabilitiesDto::SIGNATURE.to_string(),
            SampleDto::SIGNATURE.to_string(),
            SeriesDto::SIGNATURE.to_string(),
        ] {
            assert!(signature.len() <= 255, "{signature}");
        }
        assert_eq!(SampleDto::SIGNATURE.to_string(), "(xa(sd)ss)");
    }
}
