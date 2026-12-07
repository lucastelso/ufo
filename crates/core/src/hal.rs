//! Hardware ports implemented by `ufo-hal` (sysfs, NVML) and by the mock HAL used in tests.
//!
//! The traits are synchronous: the daemon owns every port from a single hardware thread, so
//! calls are serialized and never run concurrently.

use std::fmt;

use crate::capabilities::{Capabilities, CpuPowerCapabilities};
use crate::gpu::{GpuCapabilities, GpuClockRange, GpuReading};
use crate::power::{CpuPowerLimits, CpuPowerState, EnergyReading, PowerSource};
use crate::thermal::{FanId, FanInfo, ThermalProfile};
use crate::units::{Celsius, FanBoost, Rpm, Watts};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HalError {
    #[error("not supported: {0}")]
    NotSupported(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("locked by firmware: {0}")]
    LockedByFirmware(String),
    #[error("rejected by the driver: {0}")]
    Rejected(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("device is runtime-suspended: {0}")]
    Suspended(String),
    #[error("read-back mismatch on {knob}: wrote {written}, read {read}")]
    ReadbackMismatch {
        knob: String,
        written: String,
        read: String,
    },
    #[error("unexpected value {value:?} in {source_name}")]
    Parse { source_name: String, value: String },
    #[error("I/O error on {source_name}: {message}")]
    Io {
        source_name: String,
        message: String,
    },
}

pub trait ThermalProfileControl: Send {
    /// Name of the `platform-profile` handler (for example `alienware-wmi`).
    fn handler_name(&self) -> &str;
    fn choices(&self) -> Result<Vec<ThermalProfile>, HalError>;
    fn current(&self) -> Result<ThermalProfile, HalError>;
    fn set(&mut self, profile: ThermalProfile) -> Result<(), HalError>;
}

pub trait FanControl: Send {
    fn fans(&self) -> Vec<FanInfo>;
    fn rpm(&self, fan: FanId) -> Result<Rpm, HalError>;
    fn boost(&self, fan: FanId) -> Result<FanBoost, HalError>;
    fn set_boost(&mut self, fan: FanId, boost: FanBoost) -> Result<(), HalError>;
}

pub trait CpuPowerControl: Send {
    fn capabilities(&self) -> CpuPowerCapabilities;
    /// Limits programmed in every RAPL interface present.
    fn limits(&self) -> Result<CpuPowerState, HalError>;
    /// Writes PL1/PL2 to the MSR interface and verifies them by reading back.
    fn set_limits(&mut self, limits: CpuPowerLimits) -> Result<(), HalError>;
    fn energy(&self) -> Result<EnergyReading, HalError>;
}

pub trait TurboControl: Send {
    fn enabled(&self) -> Result<bool, HalError>;
    fn set_enabled(&mut self, enabled: bool) -> Result<(), HalError>;
}

pub trait TemperatureSensors: Send {
    fn cpu(&self) -> Result<Celsius, HalError>;
    /// GPU temperature as reported by the embedded controller; available even while the
    /// discrete GPU is runtime-suspended.
    fn gpu_ec(&self) -> Result<Celsius, HalError>;
}

pub trait PowerSourceSensor: Send {
    fn power_source(&self) -> Result<PowerSource, HalError>;
}

pub trait GpuControl: Send {
    fn capabilities(&self) -> GpuCapabilities;
    /// Must be checked before any driver query: querying a suspended GPU wakes it up.
    fn is_runtime_suspended(&self) -> Result<bool, HalError>;
    fn read(&self) -> Result<GpuReading, HalError>;
    fn set_power_limit(&mut self, limit: Watts) -> Result<(), HalError>;
    fn lock_clocks(&mut self, range: GpuClockRange) -> Result<(), HalError>;
    fn reset_clocks(&mut self) -> Result<(), HalError>;
}

/// Hardware ports discovered on this machine. A missing port means the capability is absent.
#[derive(Default)]
pub struct Hardware {
    pub thermal: Option<Box<dyn ThermalProfileControl>>,
    pub fans: Option<Box<dyn FanControl>>,
    pub cpu_power: Option<Box<dyn CpuPowerControl>>,
    pub turbo: Option<Box<dyn TurboControl>>,
    pub temperatures: Option<Box<dyn TemperatureSensors>>,
    pub power_source: Option<Box<dyn PowerSourceSensor>>,
    pub gpu: Option<Box<dyn GpuControl>>,
}

impl Hardware {
    pub fn capabilities(&self) -> Capabilities {
        let (thermal_handler, thermal_profiles) = match &self.thermal {
            Some(thermal) => (
                Some(thermal.handler_name().to_owned()),
                thermal.choices().unwrap_or_default(),
            ),
            None => (None, Vec::new()),
        };
        Capabilities {
            thermal_handler,
            thermal_profiles,
            fans: self
                .fans
                .as_ref()
                .map(|fans| fans.fans())
                .unwrap_or_default(),
            cpu_power: self.cpu_power.as_ref().map(|cpu| cpu.capabilities()),
            turbo: self.turbo.is_some(),
            gpu: self.gpu.as_ref().map(|gpu| gpu.capabilities()),
            power_source: self.power_source.is_some(),
        }
    }
}

impl fmt::Debug for Hardware {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hardware")
            .field(
                "thermal",
                &self.thermal.as_ref().map(|t| t.handler_name().to_owned()),
            )
            .field("fans", &self.fans.is_some())
            .field("cpu_power", &self.cpu_power.is_some())
            .field("turbo", &self.turbo.is_some())
            .field("temperatures", &self.temperatures.is_some())
            .field("power_source", &self.power_source.is_some())
            .field("gpu", &self.gpu.is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedThermal;

    impl ThermalProfileControl for FixedThermal {
        fn handler_name(&self) -> &str {
            "alienware-wmi"
        }

        fn choices(&self) -> Result<Vec<ThermalProfile>, HalError> {
            Ok(vec![ThermalProfile::Quiet, ThermalProfile::Balanced])
        }

        fn current(&self) -> Result<ThermalProfile, HalError> {
            Ok(ThermalProfile::Balanced)
        }

        fn set(&mut self, _profile: ThermalProfile) -> Result<(), HalError> {
            Err(HalError::PermissionDenied("test".to_owned()))
        }
    }

    #[test]
    fn capabilities_reflect_present_ports() {
        let empty = Hardware::default().capabilities();
        assert_eq!(empty, Capabilities::default());

        let hardware = Hardware {
            thermal: Some(Box::new(FixedThermal)),
            ..Hardware::default()
        };
        let caps = hardware.capabilities();
        assert_eq!(caps.thermal_handler.as_deref(), Some("alienware-wmi"));
        assert_eq!(
            caps.thermal_profiles,
            vec![ThermalProfile::Quiet, ThermalProfile::Balanced]
        );
        assert!(!caps.turbo);
        assert!(format!("{hardware:?}").contains("alienware-wmi"));
    }

    #[test]
    fn hardware_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<Hardware>();
    }
}
