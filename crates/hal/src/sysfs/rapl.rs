//! Intel RAPL through the powercap class: package zones of the MSR (`intel-rapl:N`) and MMIO
//! (`intel-rapl-mmio:N`) interfaces.

use std::path::{Path, PathBuf};

use serde::Serialize;
use ufo_core::capabilities::CpuPowerCapabilities;
use ufo_core::hal::{CpuPowerControl, HalError};
use ufo_core::power::{
    CpuPowerLimits, CpuPowerState, EnergyReading, RaplInterface, RaplZoneLimits, power_matches,
};
use ufo_core::units::Watts;

use super::{SysfsRoot, list_dir, read_attr, read_parsed, write_attr};

const MAX_CONSTRAINTS: u8 = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RaplZone {
    /// Powercap entry name, for example `intel-rapl:0`.
    pub id: String,
    pub interface: RaplInterface,
    /// Zone `name`, for example `package-0`.
    pub name: String,
    pub enabled: Option<bool>,
    #[serde(skip)]
    dir: PathBuf,
    #[serde(skip)]
    pl1: Option<PathBuf>,
    #[serde(skip)]
    pl2: Option<PathBuf>,
}

fn zone_interface(entry: &str) -> Option<RaplInterface> {
    let (interface, index) = match entry.strip_prefix("intel-rapl-mmio:") {
        Some(index) => (RaplInterface::Mmio, index),
        None => (RaplInterface::Msr, entry.strip_prefix("intel-rapl:")?),
    };
    // Sub-zones (`intel-rapl:0:0`, core/uncore) carry no package limits.
    (!index.is_empty() && index.bytes().all(|b| b.is_ascii_digit())).then_some(interface)
}

/// Package zones of every RAPL interface. Constraints are matched by name (`long_term`,
/// `short_term`) rather than assumed to be `constraint_0`/`constraint_1`.
pub fn list_package_zones(root: &SysfsRoot) -> Vec<RaplZone> {
    let class = root.join("class/powercap");
    list_dir(&class)
        .into_iter()
        .filter_map(|id| {
            let interface = zone_interface(&id)?;
            let dir = class.join(&id);
            let name = read_attr(&dir.join("name")).ok()?;
            if !name.starts_with("package-") {
                return None;
            }
            let mut pl1 = None;
            let mut pl2 = None;
            for index in 0..MAX_CONSTRAINTS {
                let limit = dir.join(format!("constraint_{index}_power_limit_uw"));
                match read_attr(&dir.join(format!("constraint_{index}_name"))).as_deref() {
                    Ok("long_term") => pl1 = Some(limit),
                    Ok("short_term") => pl2 = Some(limit),
                    _ => {}
                }
            }
            let enabled = read_attr(&dir.join("enabled")).ok().map(|v| v == "1");
            Some(RaplZone {
                id,
                interface,
                name,
                enabled,
                dir,
                pl1,
                pl2,
            })
        })
        .collect()
}

/// Whether PL2 must be written before PL1 so that `PL2 >= PL1` holds after each write:
/// raising PL1 above the PL2 currently programmed requires raising PL2 first.
pub fn write_pl2_first(new_pl1: Watts, current_pl2: Option<Watts>) -> bool {
    current_pl2.is_some_and(|current| new_pl1 > current)
}

#[derive(Debug)]
pub struct SysfsRapl {
    msr: Option<RaplZone>,
    mmio: Option<RaplZone>,
}

impl SysfsRapl {
    /// Picks `package-0` (or the first package) of each interface that exposes PL1.
    pub fn select(zones: &[RaplZone]) -> Option<Self> {
        let pick = |interface: RaplInterface| {
            zones
                .iter()
                .filter(|zone| zone.interface == interface && zone.pl1.is_some())
                .min_by_key(|zone| (zone.name != "package-0", zone.id.clone()))
                .cloned()
        };
        let msr = pick(RaplInterface::Msr);
        let mmio = pick(RaplInterface::Mmio);
        (msr.is_some() || mmio.is_some()).then_some(Self { msr, mmio })
    }

    pub fn msr_zone(&self) -> Option<&RaplZone> {
        self.msr.as_ref()
    }

    fn energy_zone(&self) -> Option<&RaplZone> {
        self.msr.as_ref().or(self.mmio.as_ref())
    }
}

fn read_watts(path: &Path) -> Result<Watts, HalError> {
    let microwatts: u64 = read_parsed(path)?;
    Watts::from_microwatts(microwatts).map_err(|_| HalError::Parse {
        source_name: path.display().to_string(),
        value: microwatts.to_string(),
    })
}

fn read_zone(zone: &RaplZone) -> Result<RaplZoneLimits, HalError> {
    let pl1_path = zone
        .pl1
        .as_ref()
        .ok_or_else(|| HalError::NotSupported(format!("PL1 on {}", zone.id)))?;
    let pl2 = zone.pl2.as_deref().map(read_watts).transpose()?;
    Ok(RaplZoneLimits {
        pl1: read_watts(pl1_path)?,
        pl2,
    })
}

fn write_watts(path: &Path, value: Watts) -> Result<(), HalError> {
    write_attr(path, &value.as_microwatts().to_string())
}

fn check_readback(path: &Path, written: Watts, read: Option<Watts>) -> Result<(), HalError> {
    match read {
        Some(read) if power_matches(written, read) => Ok(()),
        other => Err(HalError::ReadbackMismatch {
            knob: path.display().to_string(),
            written: written.to_string(),
            read: other.map_or_else(|| "nothing".to_owned(), |w| w.to_string()),
        }),
    }
}

impl CpuPowerControl for SysfsRapl {
    fn capabilities(&self) -> CpuPowerCapabilities {
        CpuPowerCapabilities {
            msr: self.msr.is_some(),
            mmio: self.mmio.is_some(),
            pl2: self.msr.as_ref().is_some_and(|zone| zone.pl2.is_some()),
            energy_counter: self
                .energy_zone()
                .is_some_and(|zone| zone.dir.join("energy_uj").exists()),
        }
    }

    fn limits(&self) -> Result<CpuPowerState, HalError> {
        let msr = self.msr.as_ref().map(read_zone).transpose()?;
        let mmio = match &self.mmio {
            Some(zone) => match read_zone(zone) {
                Ok(limits) => Some(limits),
                Err(error) => {
                    tracing::warn!(zone = %zone.id, %error, "cannot read MMIO RAPL limits");
                    None
                }
            },
            None => None,
        };
        Ok(CpuPowerState { msr, mmio })
    }

    fn set_limits(&mut self, limits: CpuPowerLimits) -> Result<(), HalError> {
        let zone = self
            .msr
            .as_ref()
            .ok_or_else(|| HalError::NotSupported("RAPL MSR package limits".to_owned()))?;
        let pl1_path = zone
            .pl1
            .as_ref()
            .ok_or_else(|| HalError::NotSupported(format!("PL1 on {}", zone.id)))?;
        let current = read_zone(zone)?;
        match &zone.pl2 {
            Some(pl2_path) if write_pl2_first(limits.pl1(), current.pl2) => {
                write_watts(pl2_path, limits.pl2())?;
                write_watts(pl1_path, limits.pl1())?;
            }
            Some(pl2_path) => {
                write_watts(pl1_path, limits.pl1())?;
                write_watts(pl2_path, limits.pl2())?;
            }
            None => write_watts(pl1_path, limits.pl1())?,
        }
        let after = read_zone(zone)?;
        check_readback(pl1_path, limits.pl1(), Some(after.pl1))?;
        if let Some(pl2_path) = &zone.pl2 {
            check_readback(pl2_path, limits.pl2(), after.pl2)?;
        }
        Ok(())
    }

    fn energy(&self) -> Result<EnergyReading, HalError> {
        let zone = self
            .energy_zone()
            .ok_or_else(|| HalError::NotSupported("RAPL energy counter".to_owned()))?;
        Ok(EnergyReading {
            microjoules: read_parsed(&zone.dir.join("energy_uj"))?,
            max_range_microjoules: read_parsed(&zone.dir.join("max_energy_range_uj"))?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::SysfsFixture;

    fn w(watts: f64) -> Watts {
        Watts::from_watts(watts).unwrap()
    }

    fn g15() -> (SysfsFixture, SysfsRapl) {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let rapl = SysfsRapl::select(&list_package_zones(&fixture.root())).unwrap();
        (fixture, rapl)
    }

    #[test]
    fn zone_name_parsing() {
        assert_eq!(zone_interface("intel-rapl:0"), Some(RaplInterface::Msr));
        assert_eq!(
            zone_interface("intel-rapl-mmio:0"),
            Some(RaplInterface::Mmio)
        );
        assert_eq!(zone_interface("intel-rapl:0:0"), None);
        assert_eq!(zone_interface("intel-rapl"), None);
        assert_eq!(zone_interface("intel-rapl-mmio"), None);
        assert_eq!(zone_interface("dtpm"), None);
    }

    #[test]
    fn only_package_zones_are_listed() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let zones = list_package_zones(&fixture.root());
        let ids: Vec<&str> = zones.iter().map(|z| z.id.as_str()).collect();
        assert_eq!(ids, vec!["intel-rapl-mmio:0", "intel-rapl:0"]);
        assert!(
            zones
                .iter()
                .all(|z| z.name == "package-0" && z.enabled == Some(true))
        );
    }

    #[test]
    fn reads_both_interfaces_like_the_g15() {
        let (_fixture, rapl) = g15();
        let state = rapl.limits().unwrap();
        assert_eq!(state.msr.unwrap().pl1, w(60.0));
        assert_eq!(state.msr.unwrap().pl2, Some(w(80.0)));
        assert_eq!(state.mmio.unwrap().pl1, w(116.0));
        assert_eq!(state.effective().unwrap().pl1, w(60.0));
        let caps = rapl.capabilities();
        assert!(caps.msr && caps.mmio && caps.pl2 && caps.energy_counter);
    }

    #[test]
    fn lowering_limits_writes_microwatts_to_msr_only() {
        let (fixture, mut rapl) = g15();
        rapl.set_limits(CpuPowerLimits::new(w(35.0), w(45.0)).unwrap())
            .unwrap();
        assert_eq!(
            fixture
                .read("class/powercap/intel-rapl:0/constraint_0_power_limit_uw")
                .unwrap(),
            "35000000"
        );
        assert_eq!(
            fixture
                .read("class/powercap/intel-rapl:0/constraint_1_power_limit_uw")
                .unwrap(),
            "45000000"
        );
        assert_eq!(
            fixture
                .read("class/powercap/intel-rapl-mmio:0/constraint_0_power_limit_uw")
                .unwrap(),
            "116000000"
        );
    }

    #[test]
    fn raising_limits_round_trips() {
        let (_fixture, mut rapl) = g15();
        let target = CpuPowerLimits::new(w(90.0), w(100.0)).unwrap();
        rapl.set_limits(target).unwrap();
        let msr = rapl.limits().unwrap().msr.unwrap();
        assert_eq!((msr.pl1, msr.pl2), (w(90.0), Some(w(100.0))));
    }

    #[test]
    fn write_order_keeps_pl2_above_pl1() {
        assert!(
            !write_pl2_first(w(35.0), Some(w(80.0))),
            "lowering: PL1 first"
        );
        assert!(!write_pl2_first(w(80.0), Some(w(80.0))));
        assert!(
            write_pl2_first(w(90.0), Some(w(80.0))),
            "raising above PL2: PL2 first"
        );
        assert!(!write_pl2_first(w(90.0), None));
    }

    #[test]
    fn energy_counter_is_read_from_the_msr_zone() {
        let (_fixture, rapl) = g15();
        let energy = rapl.energy().unwrap();
        assert_eq!(energy.microjoules, 98_765_432_100);
        assert_eq!(energy.max_range_microjoules, 262_143_328_850);
    }

    #[test]
    fn mmio_only_machine_cannot_write_limits() {
        let fixture = SysfsFixture::empty().unwrap();
        fixture
            .add_powercap_zone(
                "intel-rapl-mmio/intel-rapl-mmio:0",
                &[
                    ("name", "package-0"),
                    ("constraint_0_name", "long_term"),
                    ("constraint_0_power_limit_uw", "50000000"),
                ],
            )
            .unwrap();
        let mut rapl = SysfsRapl::select(&list_package_zones(&fixture.root())).unwrap();
        assert!(!rapl.capabilities().msr);
        assert!(matches!(
            rapl.set_limits(CpuPowerLimits::new(w(30.0), w(40.0)).unwrap()),
            Err(HalError::NotSupported(_))
        ));
        assert_eq!(rapl.limits().unwrap().effective().unwrap().pl1, w(50.0));
    }

    #[test]
    fn no_rapl_means_no_port() {
        let fixture = SysfsFixture::empty().unwrap();
        assert!(SysfsRapl::select(&list_package_zones(&fixture.root())).is_none());
    }
}
