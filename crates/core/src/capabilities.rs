//! Capabilities discovered on the running machine.

use serde::{Deserialize, Serialize};

use crate::gpu::GpuCapabilities;
use crate::thermal::{FanId, FanInfo, ThermalProfile};

/// RAPL interfaces available for the CPU package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CpuPowerCapabilities {
    pub msr: bool,
    pub mmio: bool,
    pub pl2: bool,
    pub energy_counter: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Capabilities {
    /// Name of the `platform-profile` handler controlled by ufo (for example `alienware-wmi`).
    pub thermal_handler: Option<String>,
    /// Choices offered by that handler; empty when thermal profiles are unsupported.
    pub thermal_profiles: Vec<ThermalProfile>,
    pub fans: Vec<FanInfo>,
    pub cpu_power: Option<CpuPowerCapabilities>,
    pub turbo: bool,
    pub gpu: Option<GpuCapabilities>,
    pub power_source: bool,
}

impl Capabilities {
    pub fn supports_profile(&self, profile: ThermalProfile) -> bool {
        self.thermal_profiles.contains(&profile)
    }

    pub fn fan(&self, id: FanId) -> Option<&FanInfo> {
        self.fans.iter().find(|fan| fan.id == id)
    }
}
