//! AC/battery state from `power_supply` devices of type `Mains` (not by a fixed name).

use std::path::PathBuf;

use ufo_core::hal::{HalError, PowerSourceSensor};
use ufo_core::power::PowerSource;

use super::{SysfsRoot, list_dir, read_attr, read_parsed};

#[derive(Debug)]
pub struct SysfsPowerSource {
    online: Vec<PathBuf>,
}

impl SysfsPowerSource {
    pub fn discover(root: &SysfsRoot) -> Option<Self> {
        let class = root.join("class/power_supply");
        let online: Vec<PathBuf> = list_dir(&class)
            .into_iter()
            .map(|entry| class.join(entry))
            .filter(|dir| read_attr(&dir.join("type")).is_ok_and(|kind| kind == "Mains"))
            .map(|dir| dir.join("online"))
            .collect();
        (!online.is_empty()).then_some(Self { online })
    }
}

impl PowerSourceSensor for SysfsPowerSource {
    fn power_source(&self) -> Result<PowerSource, HalError> {
        let mut first_error = None;
        let mut any_read = false;
        for path in &self.online {
            match read_parsed::<u8>(path) {
                Ok(0) => any_read = true,
                Ok(_) => return Ok(PowerSource::Ac),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        match (any_read, first_error) {
            (true, _) => Ok(PowerSource::Battery),
            (false, Some(error)) => Err(error),
            (false, None) => Ok(PowerSource::Unknown),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::SysfsFixture;

    #[test]
    fn mains_supply_reports_ac_and_battery() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let sensor = SysfsPowerSource::discover(&fixture.root()).unwrap();
        assert_eq!(
            sensor.online.len(),
            1,
            "USB-C and battery supplies are ignored"
        );
        assert_eq!(sensor.power_source().unwrap(), PowerSource::Ac);
        fixture.write("class/power_supply/AC/online", "0").unwrap();
        assert_eq!(sensor.power_source().unwrap(), PowerSource::Battery);
    }

    #[test]
    fn no_mains_supply_means_no_port() {
        let fixture = SysfsFixture::empty().unwrap();
        fixture
            .add_power_supply("platform/BAT", "BAT1", &[("type", "Battery")])
            .unwrap();
        assert!(SysfsPowerSource::discover(&fixture.root()).is_none());
    }
}
