//! Driver-independent guard for the GPU port.
//!
//! Any driver query (NVML) wakes a runtime-suspended discrete GPU, which defeats RTD3 and
//! drains the battery. [`GuardedGpu`] therefore checks the PCI `power/runtime_status` before
//! every driver call and fails closed when that state cannot be read. It opens the driver
//! session lazily, only once the GPU is awake, caches the capabilities reported by the
//! driver, and verifies power-limit writes by reading them back.

use std::cell::OnceCell;

use ufo_core::gpu::{GpuCapabilities, GpuClockRange, GpuReading};
use ufo_core::hal::{GpuControl, HalError};
use ufo_core::reconcile::Knob;
use ufo_core::units::Watts;

use crate::sysfs::pci::PciDisplayDevice;

/// An open session with a GPU driver, bound to one device.
pub(crate) trait GpuDriver: Send {
    /// Driver name and version, for diagnostics.
    fn describe(&self) -> String;
    fn capabilities(&self) -> Result<GpuCapabilities, HalError>;
    fn read(&self) -> Result<GpuReading, HalError>;
    /// Limit configured through the management API.
    fn power_limit(&self) -> Result<Watts, HalError>;
    fn set_power_limit(&mut self, limit: Watts) -> Result<(), HalError>;
    fn lock_clocks(&mut self, range: GpuClockRange) -> Result<(), HalError>;
    fn reset_clocks(&mut self) -> Result<(), HalError>;
}

pub(crate) trait GpuDriverOpener: Send {
    type Driver: GpuDriver;

    fn open(&self, device: &PciDisplayDevice) -> Result<Self::Driver, HalError>;
}

struct Session<D> {
    driver: D,
    capabilities: GpuCapabilities,
}

pub(crate) struct GuardedGpu<O: GpuDriverOpener> {
    device: PciDisplayDevice,
    opener: O,
    session: OnceCell<Session<O::Driver>>,
}

impl<O: GpuDriverOpener> GuardedGpu<O> {
    pub(crate) fn new(device: PciDisplayDevice, opener: O) -> Self {
        Self {
            device,
            opener,
            session: OnceCell::new(),
        }
    }

    pub(crate) fn address(&self) -> &str {
        &self.device.address
    }

    /// Opens the driver session now unless the GPU is suspended. Returns the driver
    /// description, or `None` when opening is deferred until the GPU wakes up.
    pub(crate) fn open_if_awake(&self) -> Result<Option<String>, HalError> {
        if self.device.is_runtime_suspended()? {
            return Ok(None);
        }
        Ok(Some(self.session()?.driver.describe()))
    }

    fn ensure_awake(&self) -> Result<(), HalError> {
        if self.device.is_runtime_suspended()? {
            return Err(HalError::Suspended(self.device.address.clone()));
        }
        Ok(())
    }

    fn session(&self) -> Result<&Session<O::Driver>, HalError> {
        self.ensure_awake()?;
        if let Some(session) = self.session.get() {
            return Ok(session);
        }
        let driver = self.opener.open(&self.device)?;
        let capabilities = driver.capabilities()?;
        tracing::info!(
            gpu = %self.device.address,
            driver = %driver.describe(),
            name = %capabilities.name,
            "GPU driver session opened"
        );
        Ok(self.session.get_or_init(|| Session {
            driver,
            capabilities,
        }))
    }

    fn driver_mut(&mut self) -> Result<&mut O::Driver, HalError> {
        self.session()?;
        self.session
            .get_mut()
            .map(|session| &mut session.driver)
            .ok_or_else(|| HalError::NotFound(self.device.address.clone()))
    }

    /// Capabilities known before the driver session is opened: identity only.
    fn pci_capabilities(&self) -> GpuCapabilities {
        let name = match self.device.device {
            Some(id) => format!(
                "PCI {:04x}:{id:04x} at {}",
                self.device.vendor, self.device.address
            ),
            None => format!("PCI {:04x} at {}", self.device.vendor, self.device.address),
        };
        GpuCapabilities {
            name,
            power_limit_range: None,
            default_power_limit: None,
            max_graphics_clock: None,
            supports_locked_clocks: false,
        }
    }
}

impl<O: GpuDriverOpener> GpuControl for GuardedGpu<O> {
    /// Driver-reported capabilities once the session is open; until then only the PCI
    /// identity, because querying the driver could wake the GPU.
    fn capabilities(&self) -> GpuCapabilities {
        self.session.get().map_or_else(
            || self.pci_capabilities(),
            |session| session.capabilities.clone(),
        )
    }

    fn is_runtime_suspended(&self) -> Result<bool, HalError> {
        self.device.is_runtime_suspended()
    }

    fn read(&self) -> Result<GpuReading, HalError> {
        self.session()?.driver.read()
    }

    fn set_power_limit(&mut self, limit: Watts) -> Result<(), HalError> {
        let driver = self.driver_mut()?;
        driver.set_power_limit(limit)?;
        match driver.power_limit() {
            Ok(read) if read == limit => Ok(()),
            Ok(read) => Err(HalError::ReadbackMismatch {
                knob: Knob::GpuPowerLimit.to_string(),
                written: limit.to_string(),
                read: read.to_string(),
            }),
            // The RTX 3050 Laptop reports its constraints but not the configured limit
            // ("Requested Power Limit: N/A"). Failing here would hide a write that may have
            // taken effect, so it is accepted unverified, like locked clocks.
            Err(HalError::NotSupported(reason)) => {
                tracing::warn!(%limit, %reason, "GPU power limit set but cannot be read back");
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    /// NVML has no getter for locked clocks, so this write cannot be read back.
    fn lock_clocks(&mut self, range: GpuClockRange) -> Result<(), HalError> {
        self.driver_mut()?.lock_clocks(range)
    }

    fn reset_clocks(&mut self) -> Result<(), HalError> {
        self.driver_mut()?.reset_clocks()
    }
}

/// Scriptable driver for tests of the guard and of discovery.
#[cfg(test)]
pub(crate) mod fake {
    use std::sync::{Arc, Mutex, MutexGuard};

    use super::*;
    use ufo_core::units::ClockMhz;

    #[derive(Debug, Default)]
    pub(crate) struct FakeState {
        pub opens: u32,
        pub open_error: Option<HalError>,
        pub driver_calls: Vec<&'static str>,
        pub power_limit: Option<Watts>,
        pub ignore_power_limit: bool,
        pub power_limit_unreadable: bool,
        pub locked_clocks: Option<GpuClockRange>,
    }

    #[derive(Debug, Clone, Default)]
    pub(crate) struct Fake(Arc<Mutex<FakeState>>);

    impl Fake {
        pub(crate) fn state(&self) -> MutexGuard<'_, FakeState> {
            self.0.lock().unwrap()
        }
    }

    impl GpuDriverOpener for Fake {
        type Driver = Fake;

        fn open(&self, _device: &PciDisplayDevice) -> Result<Fake, HalError> {
            let mut state = self.state();
            state.opens += 1;
            match state.open_error.take() {
                Some(error) => Err(error),
                None => Ok(self.clone()),
            }
        }
    }

    impl GpuDriver for Fake {
        fn describe(&self) -> String {
            "fake 1.0".to_owned()
        }

        fn capabilities(&self) -> Result<GpuCapabilities, HalError> {
            self.state().driver_calls.push("capabilities");
            Ok(GpuCapabilities {
                name: "Fake GPU".to_owned(),
                power_limit_range: None,
                default_power_limit: Some(Watts::from_milliwatts(80_000).unwrap()),
                max_graphics_clock: Some(ClockMhz::new(2100).unwrap()),
                supports_locked_clocks: true,
            })
        }

        fn read(&self) -> Result<GpuReading, HalError> {
            let mut state = self.state();
            state.driver_calls.push("read");
            Ok(GpuReading {
                power_limit: state.power_limit.filter(|_| !state.power_limit_unreadable),
                ..GpuReading::default()
            })
        }

        fn power_limit(&self) -> Result<Watts, HalError> {
            let mut state = self.state();
            state.driver_calls.push("power_limit");
            state
                .power_limit
                .filter(|_| !state.power_limit_unreadable)
                .ok_or_else(|| HalError::NotSupported("fake power limit".to_owned()))
        }

        fn set_power_limit(&mut self, limit: Watts) -> Result<(), HalError> {
            let mut state = self.state();
            state.driver_calls.push("set_power_limit");
            if !state.ignore_power_limit {
                state.power_limit = Some(limit);
            }
            Ok(())
        }

        fn lock_clocks(&mut self, range: GpuClockRange) -> Result<(), HalError> {
            let mut state = self.state();
            state.driver_calls.push("lock_clocks");
            state.locked_clocks = Some(range);
            Ok(())
        }

        fn reset_clocks(&mut self) -> Result<(), HalError> {
            let mut state = self.state();
            state.driver_calls.push("reset_clocks");
            state.locked_clocks = None;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::Fake;
    use super::*;
    use crate::fixtures::SysfsFixture;
    use crate::sysfs::pci::{self, NVIDIA_VENDOR_ID};
    use ufo_core::units::ClockMhz;

    const RUNTIME_STATUS: &str = "bus/pci/devices/0000:01:00.0/power/runtime_status";

    fn w(watts: u32) -> Watts {
        Watts::from_milliwatts(watts * 1000).unwrap()
    }

    fn clocks() -> GpuClockRange {
        GpuClockRange::new(ClockMhz::new(300).unwrap(), ClockMhz::new(1200).unwrap()).unwrap()
    }

    fn setup() -> (SysfsFixture, Fake, GuardedGpu<Fake>) {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let device = pci::display_devices(&fixture.root())
            .into_iter()
            .find(|d| d.vendor == NVIDIA_VENDOR_ID)
            .unwrap();
        let fake = Fake::default();
        fake.state().power_limit = Some(w(80));
        let gpu = GuardedGpu::new(device, fake.clone());
        (fixture, fake, gpu)
    }

    #[test]
    fn suspended_gpu_is_never_opened() {
        let (fixture, fake, mut gpu) = setup();
        fixture.write(RUNTIME_STATUS, "suspended").unwrap();

        assert_eq!(gpu.open_if_awake(), Ok(None));
        assert!(matches!(gpu.read(), Err(HalError::Suspended(_))));
        assert!(matches!(
            gpu.set_power_limit(w(60)),
            Err(HalError::Suspended(_))
        ));
        assert!(matches!(
            gpu.lock_clocks(clocks()),
            Err(HalError::Suspended(_))
        ));
        assert!(matches!(gpu.reset_clocks(), Err(HalError::Suspended(_))));
        assert!(gpu.is_runtime_suspended().unwrap());

        let caps = gpu.capabilities();
        assert_eq!(caps.name, "PCI 10de:25ec at 0000:01:00.0");
        assert!(caps.power_limit_range.is_none() && !caps.supports_locked_clocks);
        let state = fake.state();
        assert_eq!(state.opens, 0);
        assert!(state.driver_calls.is_empty());
    }

    #[test]
    fn session_opens_once_the_gpu_wakes_up_and_is_reused() {
        let (fixture, fake, gpu) = setup();
        fixture.write(RUNTIME_STATUS, "suspended").unwrap();
        assert!(gpu.read().is_err());

        fixture.write(RUNTIME_STATUS, "active").unwrap();
        assert_eq!(gpu.read().unwrap().power_limit, Some(w(80)));
        gpu.read().unwrap();
        assert_eq!(gpu.open_if_awake(), Ok(Some("fake 1.0".to_owned())));

        assert_eq!(fake.state().opens, 1);
        let caps = gpu.capabilities();
        assert_eq!(caps.name, "Fake GPU");
        assert!(caps.supports_locked_clocks);
        assert_eq!(gpu.address(), "0000:01:00.0");
    }

    #[test]
    fn open_session_is_not_used_while_suspended() {
        let (fixture, fake, mut gpu) = setup();
        gpu.read().unwrap();
        let calls_before = fake.state().driver_calls.len();

        fixture.write(RUNTIME_STATUS, "suspended").unwrap();
        assert!(matches!(gpu.read(), Err(HalError::Suspended(_))));
        assert!(gpu.set_power_limit(w(60)).is_err());
        assert_eq!(fake.state().driver_calls.len(), calls_before);
        assert_eq!(
            gpu.capabilities().name,
            "Fake GPU",
            "cached capabilities need no driver call"
        );
    }

    #[test]
    fn unknown_runtime_state_blocks_driver_access() {
        let (fixture, fake, gpu) = setup();
        std::fs::remove_file(fixture.path(RUNTIME_STATUS)).unwrap();
        assert!(matches!(gpu.read(), Err(HalError::NotFound(_))));
        assert!(gpu.open_if_awake().is_err());
        assert_eq!(fake.state().opens, 0);
    }

    #[test]
    fn failed_open_is_retried() {
        let (_fixture, fake, gpu) = setup();
        fake.state().open_error = Some(HalError::NotFound("libnvidia-ml.so.1".to_owned()));
        assert_eq!(
            gpu.read(),
            Err(HalError::NotFound("libnvidia-ml.so.1".to_owned()))
        );
        assert!(gpu.capabilities().name.starts_with("PCI "));
        gpu.read().unwrap();
        assert_eq!(fake.state().opens, 2);
    }

    #[test]
    fn power_limit_write_is_read_back() {
        let (_fixture, fake, mut gpu) = setup();
        gpu.set_power_limit(w(60)).unwrap();
        assert_eq!(fake.state().power_limit, Some(w(60)));

        fake.state().ignore_power_limit = true;
        assert_eq!(
            gpu.set_power_limit(w(50)),
            Err(HalError::ReadbackMismatch {
                knob: "gpu_power_limit".to_owned(),
                written: "50 W".to_owned(),
                read: "60 W".to_owned(),
            })
        );
    }

    #[test]
    fn unreadable_power_limit_is_accepted_unverified() {
        let (_fixture, fake, mut gpu) = setup();
        fake.state().power_limit_unreadable = true;
        assert_eq!(gpu.read().unwrap().power_limit, None);
        gpu.set_power_limit(w(60)).unwrap();
        let state = fake.state();
        assert_eq!(state.power_limit, Some(w(60)));
        assert!(
            state
                .driver_calls
                .ends_with(&["set_power_limit", "power_limit"])
        );
    }

    #[test]
    fn clock_writes_reach_the_driver() {
        let (_fixture, fake, mut gpu) = setup();
        gpu.lock_clocks(clocks()).unwrap();
        assert_eq!(fake.state().locked_clocks, Some(clocks()));
        gpu.reset_clocks().unwrap();
        assert_eq!(fake.state().locked_clocks, None);
    }
}
