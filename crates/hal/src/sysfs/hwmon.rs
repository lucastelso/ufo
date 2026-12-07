//! hwmon devices located by `name` (never by the volatile `hwmonN` index): fans and
//! temperatures.

use std::path::{Path, PathBuf};

use ufo_core::hal::{FanControl, HalError, TemperatureSensors};
use ufo_core::thermal::{FanId, FanInfo};
use ufo_core::units::{Celsius, FanBoost, Rpm};

use super::{SysfsRoot, list_dir, read_attr, read_parsed, write_attr};

/// Fan sources in order of preference. `alienware_wmi` is the only one with boost control;
/// `dell_smm` exposes `pwmN` too, but ufo never writes it: it would be a second firmware path
/// competing with WMAX for the same fans.
pub const FAN_SOURCES: [&str; 3] = ["alienware_wmi", "dell_smm", "dell_ddv"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HwmonDevice {
    pub name: String,
    pub path: PathBuf,
}

impl HwmonDevice {
    pub fn attr(&self, attribute: &str) -> PathBuf {
        self.path.join(attribute)
    }

    /// Channel numbers `N` for which `{prefix}N_{suffix}` exists, in ascending order.
    pub fn channels(&self, prefix: &str, suffix: &str) -> Vec<u8> {
        let mut channels: Vec<u8> = list_dir(&self.path)
            .iter()
            .filter_map(|file| channel_of(file, prefix, suffix))
            .collect();
        channels.sort_unstable();
        channels.dedup();
        channels
    }

    /// `{prefix}N_label`, or `None` when absent, empty or unreadable (`dell_smm` returns
    /// `EINVAL` for its fan labels).
    pub fn label(&self, prefix: &str, channel: u8) -> Option<String> {
        read_attr(&self.attr(&format!("{prefix}{channel}_label")))
            .ok()
            .filter(|label| !label.is_empty())
    }

    /// Input attribute of the temperature channel carrying `label`.
    pub fn temperature_labeled(&self, label: &str) -> Option<PathBuf> {
        self.channels("temp", "input")
            .into_iter()
            .find(|&channel| self.label("temp", channel).as_deref() == Some(label))
            .map(|channel| self.attr(&format!("temp{channel}_input")))
    }
}

fn channel_of(file: &str, prefix: &str, suffix: &str) -> Option<u8> {
    let digits = file
        .strip_prefix(prefix)?
        .strip_suffix(suffix)?
        .strip_suffix('_')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Every hwmon device that reports a `name`, sorted by name and path.
pub fn list_devices(root: &SysfsRoot) -> Vec<HwmonDevice> {
    let class = root.join("class/hwmon");
    let mut devices: Vec<HwmonDevice> = list_dir(&class)
        .into_iter()
        .filter_map(|entry| {
            let path = class.join(entry);
            let name = read_attr(&path.join("name")).ok()?;
            Some(HwmonDevice { name, path })
        })
        .collect();
    devices.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.path.cmp(&b.path)));
    devices
}

pub fn find_device<'a>(devices: &'a [HwmonDevice], name: &str) -> Option<&'a HwmonDevice> {
    devices.iter().find(|device| device.name == name)
}

#[derive(Debug)]
pub struct SysfsFans {
    device: HwmonDevice,
    fans: Vec<FanInfo>,
}

impl SysfsFans {
    /// Builds the port from a device exposing at least one `fanN_input`.
    pub fn from_device(device: HwmonDevice) -> Option<Self> {
        let fans: Vec<FanInfo> = device
            .channels("fan", "input")
            .into_iter()
            .filter_map(|channel| {
                let id = FanId::new(channel).ok()?;
                let max_rpm = read_parsed::<u32>(&device.attr(&format!("fan{channel}_max")))
                    .ok()
                    .filter(|&rpm| rpm > 0)
                    .and_then(|rpm| Rpm::new(rpm).ok());
                Some(FanInfo {
                    id,
                    label: device.label("fan", channel),
                    max_rpm,
                    boost_writable: device.attr(&format!("fan{channel}_boost")).exists(),
                })
            })
            .collect();
        if fans.is_empty() {
            return None;
        }
        Some(Self { device, fans })
    }

    /// Picks the preferred fan source, falling back to any device with fan inputs.
    pub fn select(devices: &[HwmonDevice]) -> Option<Self> {
        FAN_SOURCES
            .iter()
            .filter_map(|name| find_device(devices, name))
            .chain(devices.iter())
            .find_map(|device| Self::from_device(device.clone()))
    }

    pub fn source_name(&self) -> &str {
        &self.device.name
    }

    fn info(&self, fan: FanId) -> Result<&FanInfo, HalError> {
        self.fans
            .iter()
            .find(|info| info.id == fan)
            .ok_or_else(|| HalError::NotFound(format!("fan {fan} on {}", self.device.name)))
    }

    fn boost_path(&self, fan: FanId) -> Result<PathBuf, HalError> {
        if !self.info(fan)?.boost_writable {
            return Err(HalError::NotSupported(format!(
                "boost control for fan {fan} on {}",
                self.device.name
            )));
        }
        Ok(self.device.attr(&format!("fan{}_boost", fan.channel())))
    }
}

impl FanControl for SysfsFans {
    fn fans(&self) -> Vec<FanInfo> {
        self.fans.clone()
    }

    fn rpm(&self, fan: FanId) -> Result<Rpm, HalError> {
        self.info(fan)?;
        let path = self.device.attr(&format!("fan{}_input", fan.channel()));
        let raw: u32 = read_parsed(&path)?;
        Rpm::new(raw).map_err(|_| HalError::Parse {
            source_name: path.display().to_string(),
            value: raw.to_string(),
        })
    }

    fn boost(&self, fan: FanId) -> Result<FanBoost, HalError> {
        let path = self.boost_path(fan)?;
        read_parsed::<u8>(&path).map(FanBoost::new)
    }

    fn set_boost(&mut self, fan: FanId, boost: FanBoost) -> Result<(), HalError> {
        let path = self.boost_path(fan)?;
        write_attr(&path, &boost.get().to_string())?;
        let read = read_parsed::<u8>(&path)?;
        if read != boost.get() {
            return Err(HalError::ReadbackMismatch {
                knob: path.display().to_string(),
                written: boost.to_string(),
                read: read.to_string(),
            });
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct SysfsTemperatures {
    cpu: PathBuf,
    gpu_ec: Option<PathBuf>,
}

impl SysfsTemperatures {
    /// CPU: `coretemp` "Package id 0", then AMD `k10temp` "Tctl", then the EC "CPU" sensor.
    /// GPU: the EC "GPU" sensor (`alienware_wmi`), then `dell_ddv` "Video".
    pub fn select(devices: &[HwmonDevice]) -> Option<Self> {
        let labeled = |device: &str, label: &str| {
            find_device(devices, device).and_then(|d| d.temperature_labeled(label))
        };
        let cpu = labeled("coretemp", "Package id 0")
            .or_else(|| labeled("k10temp", "Tctl"))
            .or_else(|| labeled("alienware_wmi", "CPU"))?;
        let gpu_ec = labeled("alienware_wmi", "GPU").or_else(|| labeled("dell_ddv", "Video"));
        Some(Self { cpu, gpu_ec })
    }

    pub fn cpu_source(&self) -> &PathBuf {
        &self.cpu
    }

    pub fn gpu_source(&self) -> Option<&PathBuf> {
        self.gpu_ec.as_ref()
    }
}

fn read_temperature(path: &Path) -> Result<Celsius, HalError> {
    let millidegrees: i32 = read_parsed(path)?;
    Celsius::from_millidegrees(millidegrees).map_err(|_| HalError::Parse {
        source_name: path.display().to_string(),
        value: millidegrees.to_string(),
    })
}

impl TemperatureSensors for SysfsTemperatures {
    fn cpu(&self) -> Result<Celsius, HalError> {
        read_temperature(&self.cpu)
    }

    fn gpu_ec(&self) -> Result<Celsius, HalError> {
        match &self.gpu_ec {
            Some(path) => read_temperature(path),
            None => Err(HalError::NotSupported(
                "EC GPU temperature sensor".to_owned(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{G15HwmonIndices, SysfsFixture};

    fn fan(id: u8) -> FanId {
        FanId::new(id).unwrap()
    }

    #[test]
    fn channel_parsing() {
        assert_eq!(channel_of("fan1_input", "fan", "input"), Some(1));
        assert_eq!(channel_of("temp33_input", "temp", "input"), Some(33));
        assert_eq!(channel_of("fan1_boost", "fan", "input"), None);
        assert_eq!(channel_of("fan_input", "fan", "input"), None);
        assert_eq!(channel_of("pwm1_auto_channels_temp", "temp", "input"), None);
        assert_eq!(channel_of("fanx_input", "fan", "input"), None);
    }

    #[test]
    fn devices_are_found_by_name_whatever_their_index() {
        for indices in [
            G15HwmonIndices::default(),
            G15HwmonIndices {
                ac: 9,
                bat: 8,
                alienware_wmi: 0,
                dell_ddv: 2,
                dell_smm: 1,
                coretemp: 3,
            },
        ] {
            let fixture = SysfsFixture::g15_5530_with_hwmon_indices(indices).unwrap();
            let devices = list_devices(&fixture.root());
            let aw = find_device(&devices, "alienware_wmi").unwrap();
            assert!(aw.path.ends_with(format!("hwmon{}", indices.alienware_wmi)));
            let fans = SysfsFans::select(&devices).unwrap();
            assert_eq!(fans.source_name(), "alienware_wmi");
        }
    }

    #[test]
    fn alienware_fans_mirror_the_g15_inventory() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let fans = SysfsFans::select(&list_devices(&fixture.root())).unwrap();
        let info = fans.fans();
        assert_eq!(info.len(), 2);
        assert_eq!(info[0].label.as_deref(), Some("CPU Fan"));
        assert_eq!(info[1].label.as_deref(), Some("GPU Fan"));
        assert_eq!(info[0].max_rpm, Some(Rpm::new(4800).unwrap()));
        assert!(info.iter().all(|f| f.boost_writable));
        assert_eq!(fans.rpm(fan(1)).unwrap().get(), 4991);
        assert_eq!(fans.boost(fan(2)).unwrap(), FanBoost::new(100));
        assert!(matches!(fans.rpm(fan(3)), Err(HalError::NotFound(_))));
    }

    #[test]
    fn boost_write_is_read_back() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let devices = list_devices(&fixture.root());
        let mut fans = SysfsFans::select(&devices).unwrap();
        fans.set_boost(fan(1), FanBoost::new(128)).unwrap();
        let aw = find_device(&devices, "alienware_wmi").unwrap();
        assert_eq!(read_attr(&aw.attr("fan1_boost")).unwrap(), "128");
        assert_eq!(fans.boost(fan(1)).unwrap(), FanBoost::new(128));
    }

    #[test]
    fn read_only_sources_refuse_boost() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let devices = list_devices(&fixture.root());
        let smm = find_device(&devices, "dell_smm").unwrap().clone();
        let mut fans = SysfsFans::from_device(smm).unwrap();
        assert!(fans.fans().iter().all(|f| !f.boost_writable));
        assert_eq!(
            fans.fans()[0].label,
            None,
            "unreadable dell_smm labels become None"
        );
        assert!(matches!(
            fans.set_boost(fan(1), FanBoost::new(10)),
            Err(HalError::NotSupported(_))
        ));
        assert_eq!(fans.rpm(fan(2)).unwrap().get(), 4991);
    }

    #[test]
    fn falls_back_to_dell_smm_without_alienware_wmi() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        fixture.remove_hwmon("alienware_wmi").unwrap();
        let fans = SysfsFans::select(&list_devices(&fixture.root())).unwrap();
        assert_eq!(fans.source_name(), "dell_smm");
    }

    #[test]
    fn temperatures_prefer_coretemp_package_and_ec_gpu() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let temps = SysfsTemperatures::select(&list_devices(&fixture.root())).unwrap();
        assert_eq!(temps.cpu().unwrap().as_millidegrees(), 56_000);
        assert_eq!(temps.gpu_ec().unwrap().as_millidegrees(), 44_000);
        assert!(temps.cpu_source().to_string_lossy().contains("hwmon11"));
    }

    #[test]
    fn temperatures_fall_back_to_the_ec() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        fixture.remove_hwmon("coretemp").unwrap();
        let temps = SysfsTemperatures::select(&list_devices(&fixture.root())).unwrap();
        assert_eq!(temps.cpu().unwrap().as_millidegrees(), 57_000);
    }

    #[test]
    fn write_permission_errors_are_mapped() {
        if crate::fixtures::running_as_root() {
            return;
        }
        let fixture = SysfsFixture::g15_5530().unwrap();
        let devices = list_devices(&fixture.root());
        let aw = find_device(&devices, "alienware_wmi").unwrap();
        fixture.make_read_only(&aw.attr("fan1_boost")).unwrap();
        let mut fans = SysfsFans::select(&devices).unwrap();
        assert!(matches!(
            fans.set_boost(fan(1), FanBoost::new(1)),
            Err(HalError::PermissionDenied(_))
        ));
    }
}
