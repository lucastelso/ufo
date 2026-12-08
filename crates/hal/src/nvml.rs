//! NVIDIA GPU driver backed by NVML. `libnvidia-ml.so.1` is loaded at runtime, so machines
//! without the NVIDIA driver simply have no GPU port.
//!
//! This adapter only translates between NVML and the core types. The runtime-suspend guard,
//! the lazy session and the read-back live in [`crate::gpu`]; the choice between power limit
//! and locked clocks is made in `ufo_core::gpu`.

use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use nvml_wrapper::enums::device::{DeviceArchitecture, GpuLockedClocksSetting};
use nvml_wrapper::error::NvmlError;
use nvml_wrapper::{Device, Nvml};
use ufo_core::gpu::{GpuCapabilities, GpuClockRange, GpuReading};
use ufo_core::hal::HalError;
use ufo_core::power::WattRange;
use ufo_core::units::{Celsius, ClockMhz, Watts};

use crate::gpu::{GpuDriver, GpuDriverOpener};
use crate::sysfs::pci::PciDisplayDevice;

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct NvmlOpener;

impl GpuDriverOpener for NvmlOpener {
    type Driver = NvmlDriver;

    fn open(&self, device: &PciDisplayDevice) -> Result<NvmlDriver, HalError> {
        let nvml = Nvml::init().map_err(|e| map_error("NVML initialization", e))?;
        let driver = NvmlDriver {
            nvml,
            bus_id: device.address.clone(),
        };
        driver.device()?;
        Ok(driver)
    }
}

/// NVML session bound to one GPU. Device handles are looked up by PCI address on each call
/// because a `Device` borrows the `Nvml` instance it came from.
pub(crate) struct NvmlDriver {
    nvml: Nvml,
    bus_id: String,
}

impl NvmlDriver {
    fn device(&self) -> Result<Device<'_>, HalError> {
        self.nvml
            .device_by_pci_bus_id(self.bus_id.as_str())
            .map_err(|e| map_error(&format!("NVML device {}", self.bus_id), e))
    }
}

impl GpuDriver for NvmlDriver {
    fn describe(&self) -> String {
        let unknown = |_| "unknown".to_owned();
        format!(
            "NVML {} (driver {})",
            self.nvml.sys_nvml_version().unwrap_or_else(unknown),
            self.nvml.sys_driver_version().unwrap_or_else(unknown)
        )
    }

    fn capabilities(&self) -> Result<GpuCapabilities, HalError> {
        let device = self.device()?;
        let name = device.name().map_err(|e| map_error("GPU name", e))?;
        let power_limit_range = optional("power limit constraints", || {
            device.power_management_limit_constraints()
        })?
        .map(|c| -> Result<Option<WattRange>, HalError> {
            let min = watts("minimum power limit", c.min_limit)?;
            let max = watts("maximum power limit", c.max_limit)?;
            Ok(WattRange::new(min, max).ok())
        })
        .transpose()?
        .flatten();
        let default_power_limit = optional_watts("default power limit", || {
            device.power_management_limit_default()
        })?;
        let max_graphics_clock = optional("maximum graphics clock", || {
            device.max_clock_info(Clock::Graphics)
        })?
        .and_then(|mhz| ClockMhz::new(mhz).ok());
        let architecture = optional("architecture", || device.architecture())?;
        Ok(GpuCapabilities {
            name,
            power_limit_range,
            default_power_limit,
            max_graphics_clock,
            supports_locked_clocks: architecture.is_some_and(supports_locked_clocks),
        })
    }

    fn read(&self) -> Result<GpuReading, HalError> {
        let device = self.device()?;
        Ok(GpuReading {
            power: optional_watts("power usage", || device.power_usage())?,
            temperature: optional("temperature", || device.temperature(TemperatureSensor::Gpu))?
                .map(celsius)
                .transpose()?,
            graphics_clock: optional("graphics clock", || device.clock_info(Clock::Graphics))?
                .and_then(|mhz| ClockMhz::new(mhz).ok()),
            power_limit: optional_watts("power limit", || device.power_management_limit())?,
            enforced_power_limit: optional_watts("enforced power limit", || {
                device.enforced_power_limit()
            })?,
        })
    }

    fn power_limit(&self) -> Result<Watts, HalError> {
        let milliwatts = self
            .device()?
            .power_management_limit()
            .map_err(|e| map_error("power limit", e))?;
        watts("power limit", milliwatts)
    }

    fn set_power_limit(&mut self, limit: Watts) -> Result<(), HalError> {
        self.device()?
            .set_power_management_limit(limit.as_milliwatts())
            .map_err(|e| map_error("set power limit", e))?;
        tracing::debug!(gpu = %self.bus_id, %limit, "NVML power limit set");
        Ok(())
    }

    fn lock_clocks(&mut self, range: GpuClockRange) -> Result<(), HalError> {
        self.device()?
            .set_gpu_locked_clocks(GpuLockedClocksSetting::Numeric {
                min_clock_mhz: range.min().get(),
                max_clock_mhz: range.max().get(),
            })
            .map_err(|e| map_error("lock graphics clocks", e))?;
        tracing::debug!(gpu = %self.bus_id, %range, "NVML graphics clocks locked");
        Ok(())
    }

    fn reset_clocks(&mut self) -> Result<(), HalError> {
        self.device()?
            .reset_gpu_locked_clocks()
            .map_err(|e| map_error("reset graphics clocks", e))?;
        tracing::debug!(gpu = %self.bus_id, "NVML graphics clocks reset");
        Ok(())
    }
}

/// `nvmlDeviceSetGpuLockedClocks` requires Volta or newer.
fn supports_locked_clocks(architecture: DeviceArchitecture) -> bool {
    matches!(
        architecture,
        DeviceArchitecture::Volta
            | DeviceArchitecture::Turing
            | DeviceArchitecture::Ampere
            | DeviceArchitecture::Ada
            | DeviceArchitecture::Hopper
            | DeviceArchitecture::Blackwell
    )
}

/// Runs an NVML query whose absence on this device is not an error.
fn optional<T>(
    context: &str,
    query: impl FnOnce() -> Result<T, NvmlError>,
) -> Result<Option<T>, HalError> {
    match query() {
        Ok(value) => Ok(Some(value)),
        Err(NvmlError::NotSupported) => Ok(None),
        Err(error) => Err(map_error(context, error)),
    }
}

fn optional_watts(
    context: &str,
    query: impl FnOnce() -> Result<u32, NvmlError>,
) -> Result<Option<Watts>, HalError> {
    optional(context, query)?
        .map(|milliwatts| watts(context, milliwatts))
        .transpose()
}

fn implausible(context: &str, value: u32) -> HalError {
    HalError::Parse {
        source_name: format!("NVML {context}"),
        value: value.to_string(),
    }
}

fn watts(context: &str, milliwatts: u32) -> Result<Watts, HalError> {
    Watts::from_milliwatts(milliwatts).map_err(|_| implausible(context, milliwatts))
}

fn celsius(degrees: u32) -> Result<Celsius, HalError> {
    i32::try_from(degrees)
        .ok()
        .and_then(|d| d.checked_mul(1000))
        .and_then(|millidegrees| Celsius::from_millidegrees(millidegrees).ok())
        .ok_or_else(|| implausible("temperature", degrees))
}

fn map_error(context: &str, error: NvmlError) -> HalError {
    let detail = format!("{context}: {error}");
    match error {
        // A symbol missing from the loaded library means this driver lacks the feature.
        NvmlError::NotSupported
        | NvmlError::FunctionNotFound
        | NvmlError::FailedToLoadSymbol(_) => HalError::NotSupported(detail),
        NvmlError::NoPermission => HalError::PermissionDenied(detail),
        NvmlError::InvalidArg => HalError::Rejected(detail),
        NvmlError::NotFound
        | NvmlError::GpuLost
        | NvmlError::DriverNotLoaded
        | NvmlError::LibraryNotFound
        | NvmlError::LibloadingError(_) => HalError::NotFound(detail),
        _ => HalError::Io {
            source_name: context.to_owned(),
            message: error.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::GuardedGpu;
    use crate::sysfs::SysfsRoot;
    use crate::sysfs::pci::{self, NVIDIA_VENDOR_ID};
    use ufo_core::hal::GpuControl;

    #[test]
    fn errors_map_to_hal_errors() {
        let cases = [
            (NvmlError::NotSupported, "NotSupported"),
            (NvmlError::FunctionNotFound, "NotSupported"),
            (
                NvmlError::FailedToLoadSymbol("nvmlDeviceSetGpuLockedClocks".to_owned()),
                "NotSupported",
            ),
            (NvmlError::NoPermission, "PermissionDenied"),
            (NvmlError::InvalidArg, "Rejected"),
            (NvmlError::NotFound, "NotFound"),
            (NvmlError::GpuLost, "NotFound"),
            (NvmlError::DriverNotLoaded, "NotFound"),
            (NvmlError::LibraryNotFound, "NotFound"),
            (NvmlError::Unknown, "Io"),
            (NvmlError::Timeout, "Io"),
        ];
        for (error, expected) in cases {
            let mapped = map_error("set power limit", error);
            let variant = format!("{mapped:?}");
            assert!(variant.starts_with(expected), "{variant}");
            assert!(mapped.to_string().contains("set power limit"), "{mapped}");
        }
    }

    #[test]
    fn unsupported_queries_are_absent_values() {
        assert_eq!(optional("x", || Ok(5)), Ok(Some(5)));
        assert_eq!(
            optional::<u32>("x", || Err(NvmlError::NotSupported)),
            Ok(None)
        );
        assert!(matches!(
            optional::<u32>("x", || Err(NvmlError::GpuLost)),
            Err(HalError::NotFound(_))
        ));
    }

    #[test]
    fn readings_are_validated() {
        assert_eq!(
            watts("power usage", 8_500).unwrap(),
            Watts::from_milliwatts(8_500).unwrap()
        );
        assert!(matches!(
            watts("power usage", u32::MAX),
            Err(HalError::Parse { .. })
        ));
        assert_eq!(celsius(44).unwrap().as_millidegrees(), 44_000);
        assert!(celsius(151).is_err());
        assert!(celsius(u32::MAX).is_err());
    }

    #[test]
    fn locked_clocks_need_volta_or_newer() {
        assert!(supports_locked_clocks(DeviceArchitecture::Ampere));
        assert!(supports_locked_clocks(DeviceArchitecture::Volta));
        assert!(!supports_locked_clocks(DeviceArchitecture::Pascal));
        assert!(!supports_locked_clocks(DeviceArchitecture::Unknown));
    }

    /// Queries (never writes) the NVIDIA GPU of the machine running the tests, and only if it
    /// is awake. Run with `cargo test -p ufo-hal -- --ignored --nocapture`.
    #[test]
    #[ignore = "queries the real NVIDIA GPU through NVML"]
    fn reads_the_running_gpu() {
        let Some(device) = pci::display_devices(&SysfsRoot::default())
            .into_iter()
            .find(|d| d.vendor == NVIDIA_VENDOR_ID)
        else {
            println!("no NVIDIA display controller");
            return;
        };
        let gpu = GuardedGpu::new(device, NvmlOpener);
        match gpu.open_if_awake() {
            Ok(Some(driver)) => println!("{} on {}", driver, gpu.address()),
            Ok(None) => {
                println!("{} is runtime-suspended; not waking it", gpu.address());
                return;
            }
            Err(error) => panic!("NVML unavailable: {error}"),
        }
        println!("{:#?}", gpu.capabilities());
        println!("{:#?}", gpu.read());
    }
}
