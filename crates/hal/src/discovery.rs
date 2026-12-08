//! Capability discovery: builds the [`Hardware`] ports available on this machine from sysfs.

use serde::Serialize;
use ufo_core::hal::Hardware;

use crate::sysfs::hwmon::{self, SysfsFans, SysfsTemperatures};
use crate::sysfs::pci::{self, PciDisplayDevice};
use crate::sysfs::platform_profile::{self, HandlerSelection, PlatformProfileHandler};
use crate::sysfs::power_supply::SysfsPowerSource;
use crate::sysfs::rapl::{self, RaplZone, SysfsRapl};
use crate::sysfs::turbo::SysfsTurbo;
use crate::sysfs::{SysfsRoot, read_attr};
use ufo_core::hal::ThermalProfileControl;

#[cfg(any(test, feature = "nvml"))]
use crate::gpu::{GpuDriverOpener, GuardedGpu};

/// What was found, for diagnostics (`ufoctl doctor`) and logs.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct DiscoveryReport {
    /// Machine model (`sys_vendor product_name`), for diagnostics.
    pub machine: Option<String>,
    /// Firmware power ceilings are learned per BIOS version, since an update may change them.
    pub bios_version: Option<String>,
    pub hwmon_devices: Vec<String>,
    pub fan_source: Option<String>,
    pub cpu_temperature_source: Option<String>,
    pub gpu_temperature_source: Option<String>,
    pub platform_profile_handlers: Vec<PlatformProfileHandler>,
    pub controlled_platform_profile: Option<String>,
    pub rapl_zones: Vec<RaplZone>,
    pub turbo_control: Option<String>,
    pub power_source: bool,
    pub display_devices: Vec<PciDisplayDevice>,
    pub gpu_control: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug)]
pub struct Discovery {
    pub hardware: Hardware,
    pub report: DiscoveryReport,
}

/// Discovers sysfs-backed ports. Never fails: a missing capability is a missing port, and
/// anything surprising is recorded in the report warnings. The GPU port needs the vendor
/// driver and is attached separately (see `Discovery::attach_nvml_gpu`), which keeps this
/// function free of driver side effects.
pub fn discover(root: &SysfsRoot) -> Discovery {
    let mut report = DiscoveryReport::default();
    let mut hardware = Hardware::default();

    let dmi = |attribute: &str| read_attr(&root.join("class/dmi/id").join(attribute)).ok();
    report.machine = match (dmi("sys_vendor"), dmi("product_name")) {
        (Some(vendor), Some(product)) => Some(format!("{vendor} {product}")),
        (vendor, product) => vendor.or(product),
    };
    report.bios_version = dmi("bios_version");

    let devices = hwmon::list_devices(root);
    report.hwmon_devices = devices.iter().map(|d| d.name.clone()).collect();

    if let Some(fans) = SysfsFans::select(&devices) {
        report.fan_source = Some(fans.source_name().to_owned());
        hardware.fans = Some(Box::new(fans));
    }
    match SysfsTemperatures::select(&devices) {
        Some(temperatures) => {
            report.cpu_temperature_source = Some(temperatures.cpu_source().display().to_string());
            report.gpu_temperature_source =
                temperatures.gpu_source().map(|p| p.display().to_string());
            hardware.temperatures = Some(Box::new(temperatures));
        }
        None => report.warnings.push(
            "no CPU temperature sensor found; the thermal watchdog cannot be armed".to_owned(),
        ),
    }

    report.platform_profile_handlers = platform_profile::list_handlers(root);
    match platform_profile::select(root, &report.platform_profile_handlers) {
        HandlerSelection::Selected(control) => {
            report.controlled_platform_profile = Some(control.handler_name().to_owned());
            hardware.thermal = Some(Box::new(control));
        }
        HandlerSelection::Ambiguous(names) => report.warnings.push(format!(
            "several platform-profile handlers ({}) and none is known; thermal profiles stay read-only",
            names.join(", ")
        )),
        HandlerSelection::None => {}
    }

    report.rapl_zones = rapl::list_package_zones(root);
    if let Some(rapl) = SysfsRapl::select(&report.rapl_zones) {
        match rapl.msr_zone() {
            Some(zone) if zone.enabled == Some(false) => report.warnings.push(format!(
                "RAPL zone {} is disabled; power limits may not be enforced",
                zone.id
            )),
            Some(_) => {}
            None => report
                .warnings
                .push("no RAPL MSR package zone; CPU power limits are read-only".to_owned()),
        }
        hardware.cpu_power = Some(Box::new(rapl));
    }

    if let Some(turbo) = SysfsTurbo::discover(root) {
        report.turbo_control = Some(turbo.source().display().to_string());
        hardware.turbo = Some(Box::new(turbo));
    }

    if let Some(power_source) = SysfsPowerSource::discover(root) {
        report.power_source = true;
        hardware.power_source = Some(Box::new(power_source));
    }

    report.display_devices = pci::display_devices(root);

    for warning in &report.warnings {
        tracing::warn!("hardware discovery: {warning}");
    }
    Discovery { hardware, report }
}

impl Discovery {
    /// Attaches the NVML-backed GPU port for the first NVIDIA display controller. The NVML
    /// session opens now only if the GPU is awake; a runtime-suspended GPU is left asleep and
    /// the session opens on first use after it wakes. Without a usable NVML, the GPU port is
    /// absent and the reason is recorded as a warning.
    #[cfg(feature = "nvml")]
    pub fn attach_nvml_gpu(&mut self) {
        self.attach_gpu(
            crate::sysfs::pci::NVIDIA_VENDOR_ID,
            crate::nvml::NvmlOpener,
            "NVML",
        );
    }

    #[cfg(any(test, feature = "nvml"))]
    fn attach_gpu<O>(&mut self, vendor: u16, opener: O, driver_name: &str)
    where
        O: GpuDriverOpener + 'static,
    {
        let Some(device) = self
            .report
            .display_devices
            .iter()
            .find(|d| d.vendor == vendor)
            .cloned()
        else {
            return;
        };
        let gpu = GuardedGpu::new(device, opener);
        let address = gpu.address().to_owned();
        match gpu.open_if_awake() {
            Ok(opened) => {
                self.report.gpu_control = Some(match opened {
                    Some(driver) => format!("{driver} on {address}"),
                    None => format!("{driver_name} on {address} (deferred: runtime-suspended)"),
                });
                self.hardware.gpu = Some(Box::new(gpu));
            }
            Err(error) => {
                let warning = format!(
                    "GPU {address} found but {driver_name} is unusable ({error}); GPU control \
                     and GPU power readings are disabled"
                );
                tracing::warn!("hardware discovery: {warning}");
                self.report.warnings.push(warning);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{G15HwmonIndices, SysfsFixture};
    use crate::gpu::fake::Fake;
    use crate::sysfs::pci::NVIDIA_VENDOR_ID;
    use ufo_core::hal::HalError;
    use ufo_core::thermal::ThermalProfile;

    const GPU_RUNTIME_STATUS: &str = "bus/pci/devices/0000:01:00.0/power/runtime_status";

    #[test]
    fn discovers_every_g15_capability() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let discovery = discover(&fixture.root());
        let caps = discovery.hardware.capabilities();
        assert_eq!(caps.thermal_handler.as_deref(), Some("alienware-wmi"));
        assert_eq!(caps.thermal_profiles.len(), 6);
        assert!(caps.supports_profile(ThermalProfile::Custom));
        assert_eq!(caps.fans.len(), 2);
        assert!(caps.fans.iter().all(|f| f.boost_writable));
        let cpu = caps.cpu_power.unwrap();
        assert!(cpu.msr && cpu.mmio && cpu.pl2 && cpu.energy_counter);
        assert!(caps.turbo);
        assert!(caps.power_source);
        assert!(
            caps.gpu.is_none(),
            "the GPU port comes from the NVML adapter"
        );

        let report = &discovery.report;
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(report.fan_source.as_deref(), Some("alienware_wmi"));
        assert_eq!(
            report.controlled_platform_profile.as_deref(),
            Some("alienware-wmi")
        );
        assert_eq!(report.platform_profile_handlers.len(), 2);
        assert_eq!(report.rapl_zones.len(), 2);
        assert_eq!(report.display_devices.len(), 2);
        assert!(report.hwmon_devices.contains(&"dell_smm".to_owned()));
        assert_eq!(report.machine.as_deref(), Some("Dell Inc. Dell G15 5530"));
        assert_eq!(report.bios_version.as_deref(), Some("1.36.0"));
    }

    #[test]
    fn discovery_is_independent_of_hwmon_indices() {
        let shuffled = G15HwmonIndices {
            ac: 3,
            bat: 2,
            alienware_wmi: 11,
            dell_ddv: 0,
            dell_smm: 5,
            coretemp: 1,
        };
        let default_fixture = SysfsFixture::g15_5530().unwrap();
        let shuffled_fixture = SysfsFixture::g15_5530_with_hwmon_indices(shuffled).unwrap();
        let a = discover(&default_fixture.root());
        let b = discover(&shuffled_fixture.root());
        let caps = a.hardware.capabilities();
        assert_eq!(
            caps.thermal_profiles.len(),
            6,
            "fixture must still exist while comparing"
        );
        assert_eq!(caps, b.hardware.capabilities());
        let b_temps = b.hardware.temperatures.as_ref().unwrap();
        assert_eq!(b_temps.cpu().unwrap().as_millidegrees(), 56_000);
    }

    #[test]
    fn empty_tree_has_no_ports() {
        let fixture = SysfsFixture::empty().unwrap();
        let discovery = discover(&fixture.root());
        assert_eq!(
            discovery.hardware.capabilities(),
            ufo_core::capabilities::Capabilities::default()
        );
        assert_eq!(
            discovery.report.warnings.len(),
            1,
            "only the missing temperature sensor"
        );
    }

    #[test]
    fn disabled_msr_zone_is_reported() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        fixture
            .write("class/powercap/intel-rapl:0/enabled", "0")
            .unwrap();
        let discovery = discover(&fixture.root());
        assert!(
            discovery
                .report
                .warnings
                .iter()
                .any(|w| w.contains("intel-rapl:0 is disabled"))
        );
    }

    #[test]
    fn gpu_port_is_attached_when_the_driver_opens() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let mut discovery = discover(&fixture.root());
        let fake = Fake::default();
        discovery.attach_gpu(NVIDIA_VENDOR_ID, fake.clone(), "fake");
        assert_eq!(
            discovery.report.gpu_control.as_deref(),
            Some("fake 1.0 on 0000:01:00.0")
        );
        assert_eq!(fake.state().opens, 1);
        let caps = discovery.hardware.capabilities().gpu.unwrap();
        assert_eq!(caps.name, "Fake GPU");
    }

    #[test]
    fn suspended_gpu_gets_a_deferred_port() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        fixture.write(GPU_RUNTIME_STATUS, "suspended").unwrap();
        let mut discovery = discover(&fixture.root());
        let fake = Fake::default();
        discovery.attach_gpu(NVIDIA_VENDOR_ID, fake.clone(), "fake");
        assert_eq!(
            discovery.report.gpu_control.as_deref(),
            Some("fake on 0000:01:00.0 (deferred: runtime-suspended)")
        );
        assert!(discovery.hardware.gpu.is_some());
        assert_eq!(fake.state().opens, 0);
    }

    #[test]
    fn unusable_driver_leaves_no_gpu_port() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let mut discovery = discover(&fixture.root());
        let fake = Fake::default();
        fake.state().open_error = Some(HalError::NotFound("libnvidia-ml.so.1".to_owned()));
        discovery.attach_gpu(NVIDIA_VENDOR_ID, fake, "fake");
        assert!(discovery.hardware.gpu.is_none());
        assert!(discovery.report.gpu_control.is_none());
        assert!(
            discovery.report.warnings[0].contains("libnvidia-ml.so.1"),
            "{:?}",
            discovery.report.warnings
        );
    }

    #[test]
    fn no_matching_display_controller_means_no_gpu_port() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let mut discovery = discover(&fixture.root());
        let fake = Fake::default();
        discovery.attach_gpu(0x1002, fake.clone(), "fake");
        assert!(discovery.hardware.gpu.is_none());
        assert!(discovery.report.warnings.is_empty());
        assert_eq!(fake.state().opens, 0);
    }

    /// Reads (never writes) the sysfs of the machine running the tests. Run with
    /// `cargo test -p ufo-hal -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads the real /sys of the machine running the tests"]
    fn discovers_the_running_machine() {
        #[cfg_attr(not(feature = "nvml"), allow(unused_mut))]
        let mut discovery = discover(&SysfsRoot::default());
        #[cfg(feature = "nvml")]
        discovery.attach_nvml_gpu();
        println!("{:#?}", discovery.report);
        let hw = &discovery.hardware;
        println!("{:#?}", hw.capabilities());
        if let Some(thermal) = &hw.thermal {
            println!("profile: {:?}", thermal.current());
        }
        if let Some(fans) = &hw.fans {
            for fan in fans.fans() {
                println!(
                    "fan {}: {:?} rpm, boost {:?}",
                    fan.id,
                    fans.rpm(fan.id),
                    fans.boost(fan.id)
                );
            }
        }
        if let Some(temps) = &hw.temperatures {
            println!("cpu {:?}, gpu (EC) {:?}", temps.cpu(), temps.gpu_ec());
        }
        if let Some(cpu) = &hw.cpu_power {
            let limits = cpu.limits();
            println!("rapl {limits:?}");
            println!("effective {:?}", limits.map(|l| l.effective()));
            println!("energy {:?}", cpu.energy());
        }
        if let Some(turbo) = &hw.turbo {
            println!("turbo enabled: {:?}", turbo.enabled());
        }
        if let Some(source) = &hw.power_source {
            println!("power source: {:?}", source.power_source());
        }
        if let Some(gpu) = &hw.gpu {
            println!("gpu suspended: {:?}", gpu.is_runtime_suspended());
            println!("gpu {:?}", gpu.read());
        }
        for device in &discovery.report.display_devices {
            println!(
                "{} {:04x}: {:?}",
                device.address,
                device.vendor,
                device.runtime_status()
            );
        }
    }
}
