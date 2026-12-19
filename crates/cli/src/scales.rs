//! Where 100 % lies for each fan, as the daemon reports it (ADR-020).

use std::collections::BTreeMap;

use ufo_core::fan_curve::FanScale;
use ufo_core::units::FanBoost;

use crate::proxy::ManagerProxy;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scales(BTreeMap<u8, FanScale>);

impl Scales {
    /// A daemon from before 0.7.0 has no scales: its percentages are of the kernel's 0 to 255.
    pub async fn fetch(manager: &ManagerProxy<'_>) -> Self {
        let scales = manager.get_fan_scales().await.unwrap_or_default();
        Self(
            scales
                .into_iter()
                .map(|s| (s.fan, FanScale::new(FanBoost::new(s.full_boost))))
                .collect(),
        )
    }

    pub fn of(&self, fan: u8) -> FanScale {
        self.0.get(&fan).copied().unwrap_or(FanScale::KERNEL)
    }
}

impl FromIterator<(u8, FanScale)> for Scales {
    fn from_iter<I: IntoIterator<Item = (u8, FanScale)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}
