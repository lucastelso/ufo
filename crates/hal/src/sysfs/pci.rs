//! PCI display controllers and their runtime power state.
//!
//! Driver queries (NVML) wake a runtime-suspended discrete GPU, so callers check
//! [`PciDisplayDevice::is_runtime_suspended`] first.

use std::path::{Path, PathBuf};

use serde::Serialize;
use ufo_core::hal::HalError;

use super::{SysfsRoot, list_dir, read_attr};

pub const NVIDIA_VENDOR_ID: u16 = 0x10de;
const DISPLAY_CONTROLLER_CLASS: u32 = 0x03;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PciDisplayDevice {
    pub address: String,
    pub vendor: u16,
    pub device: Option<u16>,
    #[serde(skip)]
    dir: PathBuf,
}

impl PciDisplayDevice {
    pub fn runtime_status(&self) -> Result<String, HalError> {
        read_attr(&self.dir.join("power/runtime_status"))
    }

    pub fn is_runtime_suspended(&self) -> Result<bool, HalError> {
        Ok(self.runtime_status()? == "suspended")
    }
}

fn read_hex(path: &Path) -> Option<u32> {
    let raw = read_attr(path).ok()?;
    u32::from_str_radix(raw.trim_start_matches("0x"), 16).ok()
}

pub fn display_devices(root: &SysfsRoot) -> Vec<PciDisplayDevice> {
    let bus = root.join("bus/pci/devices");
    list_dir(&bus)
        .into_iter()
        .filter_map(|address| {
            let dir = bus.join(&address);
            let class = read_hex(&dir.join("class"))?;
            if class >> 16 != DISPLAY_CONTROLLER_CLASS {
                return None;
            }
            let vendor = u16::try_from(read_hex(&dir.join("vendor"))?).ok()?;
            let device = read_hex(&dir.join("device")).and_then(|d| u16::try_from(d).ok());
            Some(PciDisplayDevice {
                address,
                vendor,
                device,
                dir,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::SysfsFixture;

    #[test]
    fn finds_display_controllers_only() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let devices = display_devices(&fixture.root());
        let found: Vec<(&str, u16)> = devices
            .iter()
            .map(|d| (d.address.as_str(), d.vendor))
            .collect();
        assert_eq!(
            found,
            vec![("0000:00:02.0", 0x8086), ("0000:01:00.0", NVIDIA_VENDOR_ID)]
        );
        assert_eq!(devices[1].device, Some(0x25ec));
    }

    #[test]
    fn runtime_status_is_read() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let nvidia = display_devices(&fixture.root())
            .into_iter()
            .find(|d| d.vendor == NVIDIA_VENDOR_ID)
            .unwrap();
        assert!(!nvidia.is_runtime_suspended().unwrap());
        fixture
            .write(
                "bus/pci/devices/0000:01:00.0/power/runtime_status",
                "suspended",
            )
            .unwrap();
        assert!(nvidia.is_runtime_suspended().unwrap());
    }
}
