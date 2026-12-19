//! Fan curves (ADR-019): the boost of the fans left without one while ufo holds the `custom`
//! profile, and the way back to the firmware when ufod stops holding it.

use std::path::Path;

use serde::{Deserialize, Serialize};
use ufo_core::cooling::{CurvePoint, CurveSensor, FanCurve};
use ufo_core::dbus::{CurvePointDto, FanCurveDto, FanScaleDto};
use ufo_core::fan_curve::FanScale;
use ufo_core::hal::Hardware;
use ufo_core::thermal::{FanId, FanInfo};
use ufo_core::units::Percent;

use super::*;
use crate::persist::FanHold;
use crate::transaction;

/// A value the firmware refuses to keep is not written more often than this.
const REWRITE_INTERVAL: Duration = Duration::from_secs(5);

/// `cooling-curves.json` since ufod 0.7.0. The 0.6.0 file was the list alone, in percent of the
/// kernel's range.
#[derive(Debug, Serialize, Deserialize)]
struct CurvesFile {
    version: u32,
    curves: Vec<FanCurve>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum StoredCurves {
    Current(CurvesFile),
    Kernel(Vec<FanCurve>),
}

/// Curves read at startup, before the scales are known.
#[derive(Debug, Default)]
pub(super) enum LoadedCurves {
    #[default]
    None,
    Current(Vec<FanCurve>),
    Kernel(Vec<FanCurve>),
}

const CURVES_VERSION: u32 = 2;

fn save_curves(path: &Path, curves: &[FanCurve]) -> anyhow::Result<()> {
    persist::write_json(
        path,
        &CurvesFile {
            version: CURVES_VERSION,
            curves: curves.to_vec(),
        },
    )
}

impl Control {
    pub(super) fn scale(&self, fan: FanId) -> FanScale {
        self.scales.get(&fan).copied().unwrap_or(FanScale::KERNEL)
    }

    /// Where 100 % lies for each fan, from what the fans did so far (ADR-020).
    pub(super) fn refresh_scales(&mut self) {
        let scales: BTreeMap<FanId, FanScale> = self
            .fans
            .iter()
            .filter(|fan| fan.boost_writable)
            .map(|fan| (fan.id, self.fan_learner.scale(fan.id, fan.max_rpm)))
            .collect();
        for (fan, scale) in &scales {
            if self.scales.get(fan) != Some(scale) {
                tracing::info!(
                    "fan {fan} reaches full speed at a boost of {}",
                    scale.full()
                );
            }
        }
        self.scales = scales;
    }

    /// Takes the curves read at startup; those of ufod 0.6.0 are converted once the scales are
    /// known.
    pub(super) fn adopt_curves(&mut self, loaded: LoadedCurves) {
        self.curves = match loaded {
            LoadedCurves::None => Vec::new(),
            LoadedCurves::Current(curves) => curves,
            LoadedCurves::Kernel(curves) => {
                let converted: Vec<FanCurve> = curves
                    .iter()
                    .map(|curve| curve.rescaled_from_kernel(self.scale(curve.fan())))
                    .collect();
                match save_curves(&self.files.cooling_curves(), &converted) {
                    Ok(()) => tracing::info!("fan curves converted to the scale of each fan"),
                    Err(error) => tracing::warn!("converted fan curves not saved: {error:#}"),
                }
                converted
            }
        };
    }

    fn curve(&self, fan: &FanInfo) -> FanCurve {
        self.curves
            .iter()
            .find(|curve| curve.fan() == fan.id)
            .cloned()
            .unwrap_or_else(|| FanCurve::default_for(fan))
    }

    fn holds_custom(&self) -> bool {
        self.desired()
            .is_some_and(|spec| spec.thermal_profile == Some(ThermalProfile::Custom))
    }

    /// Where the fans go without ufod: the firmware profile of the boot.
    fn firmware_cooling(&self) -> KnobSnapshot {
        let baseline = self.baseline.clone().unwrap_or_default();
        KnobSnapshot {
            thermal_profile: baseline.thermal_profile.or(Some(ThermalProfile::Balanced)),
            fan_boost: baseline.fan_boost,
            ..KnobSnapshot::default()
        }
    }

    /// Keeps the note for [`release_fans`] in step with what ufod holds.
    fn sync_hold(&mut self, holds: bool) {
        if self.hold_noted == holds {
            return;
        }
        let path = self.files.fan_hold();
        let result = if holds {
            let hold = FanHold {
                boot_id: self.boot_id.clone(),
                release: self.firmware_cooling(),
            };
            persist::write_json(&path, &hold)
        } else {
            persist::remove(&path)
        };
        match result {
            Ok(()) => self.hold_noted = holds,
            Err(error) => tracing::warn!("{error:#}"),
        }
    }
}

impl Inner {
    /// Runs after every sample, with control allowed or not.
    pub(super) async fn drive_fans(
        &self,
        ctl: &mut Control,
        snapshot: &HardwareSnapshot,
        now: Instant,
    ) {
        let holds = ctl.holds_custom() && self.ensure_control_allowed().is_ok();
        ctl.sync_hold(holds);
        if !holds || snapshot.thermal_profile != Some(ThermalProfile::Custom) {
            ctl.drivers.clear();
            return;
        }
        let reading = ThermalReading {
            cpu: snapshot.cpu_temperature,
            gpu: snapshot.gpu_temperature,
        };
        let by_hand: Vec<FanId> = ctl
            .desired()
            .map(|spec| spec.fan_boost.iter().map(|f| f.fan).collect())
            .unwrap_or_default();
        let mut boosts = Vec::new();
        for fan in ctl.fans.clone() {
            if !fan.boost_writable || by_hand.contains(&fan.id) {
                ctl.drivers.remove(&fan.id);
                continue;
            }
            let curve = ctl.curve(&fan);
            let scale = ctl.scale(fan.id);
            let driven = ctl.drivers.entry(fan.id).or_default();
            let boost = driven
                .driver
                .next(&curve, scale, reading, &ctl.policy.watchdog, now)
                .max(ctl.policy.fans.custom_min_boost);
            let observed = snapshot
                .fans
                .iter()
                .find(|f| f.id == fan.id)
                .and_then(|f| f.boost);
            let just_written = driven.written.is_some_and(|(value, at)| {
                value == boost && now.saturating_duration_since(at) < REWRITE_INTERVAL
            });
            if observed != Some(boost) && !just_written {
                driven.written = Some((boost, now));
                boosts.push(FanBoostSetting { fan: fan.id, boost });
            }
        }
        if boosts.is_empty() {
            return;
        }
        let write = KnobSnapshot {
            fan_boost: boosts,
            ..KnobSnapshot::default()
        };
        match self.hardware.restore(write, Duration::ZERO).await {
            Ok(failures) => {
                for failure in failures {
                    tracing::warn!("fan curve not applied: {failure}");
                }
            }
            Err(error) => tracing::warn!("fan curve not applied: {error:#}"),
        }
    }

    pub(crate) async fn fan_scales(&self) -> Vec<FanScaleDto> {
        let ctl = self.control.lock().await;
        ctl.fans
            .iter()
            .filter(|fan| fan.boost_writable)
            .map(|fan| {
                let scale = ctl.scale(fan.id);
                FanScaleDto {
                    fan: fan.id.channel(),
                    full_boost: scale.full().get(),
                    rpm: ctl.fan_learner.estimates_on(fan.id, fan.max_rpm, scale),
                }
            })
            .collect()
    }

    pub(crate) async fn fan_curves(&self) -> Vec<FanCurveDto> {
        let ctl = self.control.lock().await;
        ctl.fans
            .iter()
            .filter(|fan| fan.boost_writable)
            .map(|fan| {
                let curve = ctl.curve(fan);
                FanCurveDto {
                    fan: fan.id.channel(),
                    sensor: curve.sensor().as_str().to_owned(),
                    points: curve
                        .points()
                        .iter()
                        .map(|p| CurvePointDto {
                            temperature_c: p.temperature_c,
                            boost_percent: p.boost.get(),
                        })
                        .collect(),
                    is_default: !ctl.curves.iter().any(|c| c.fan() == fan.id),
                }
            })
            .collect()
    }

    /// Without points, the fan goes back to its default curve.
    pub(crate) async fn set_fan_curve(
        &self,
        fan: u8,
        sensor: &str,
        points: &[CurvePointDto],
    ) -> Result<(), UfoError> {
        let invalid = |error: &dyn std::fmt::Display| UfoError::InvalidArgs(error.to_string());
        let fan = FanId::new(fan).map_err(|e| invalid(&e))?;
        let curve = if points.is_empty() {
            None
        } else {
            let sensor = CurveSensor::parse(sensor).map_err(|e| invalid(&e))?;
            let points = points
                .iter()
                .map(|p| {
                    Ok(CurvePoint {
                        temperature_c: p.temperature_c,
                        boost: Percent::new(p.boost_percent).map_err(|e| invalid(&e))?,
                    })
                })
                .collect::<Result<Vec<_>, UfoError>>()?;
            Some(FanCurve::new(fan, sensor, points).map_err(|e| invalid(&e))?)
        };
        let mut ctl = self.control.lock().await;
        self.admit(&mut ctl)?;
        if !ctl.fans.iter().any(|f| f.id == fan && f.boost_writable) {
            return Err(UfoError::NotFound(format!("no fan {fan} with boost")));
        }
        let mut curves = ctl.curves.clone();
        curves.retain(|c| c.fan() != fan);
        curves.extend(curve);
        save_curves(&ctl.files.cooling_curves(), &curves)
            .map_err(|e| UfoError::Internal(format!("{e:#}")))?;
        ctl.curves = curves;
        // The next sample applies the new curve at once instead of easing into it.
        ctl.drivers.remove(&fan);
        tracing::info!("curve of fan {fan} changed");
        Ok(())
    }
}

/// `ufod --release-fans`, which systemd runs once ufod is gone for whatever reason. In the
/// `custom` profile nobody else raises the fans with the temperature, so a machine left in it by
/// ufod returns to the firmware profile. Returns whether it had to.
pub fn release_fans(
    files: &StateFiles,
    boot_id: &str,
    hardware: &mut Hardware,
    settle: Duration,
) -> anyhow::Result<bool> {
    let path = files.fan_hold();
    let Some(hold) = persist::read_json::<FanHold>(&path)? else {
        return Ok(false);
    };
    let profile = hardware.thermal.as_ref().and_then(|t| t.current().ok());
    // Another boot, or another program took over since.
    let stale = hold.boot_id != boot_id || profile.is_some_and(|p| p != ThermalProfile::Custom);
    if !stale {
        let failures = transaction::restore(hardware, &hold.release, settle);
        if !failures.is_empty() {
            anyhow::bail!(
                "the fans did not return to the firmware: {}",
                failures
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")
            );
        }
    }
    persist::remove(&path)?;
    Ok(!stale)
}

/// Curves the user drew, valid or not at all.
pub(super) fn load_curves(path: &Path) -> LoadedCurves {
    match persist::read_json::<StoredCurves>(path) {
        Ok(None) => LoadedCurves::None,
        Ok(Some(StoredCurves::Current(file))) if file.version == CURVES_VERSION => {
            LoadedCurves::Current(file.curves)
        }
        Ok(Some(StoredCurves::Current(file))) => {
            tracing::warn!(
                "fan curves of an unknown version {} ignored, using the default ones",
                file.version
            );
            LoadedCurves::None
        }
        Ok(Some(StoredCurves::Kernel(curves))) => LoadedCurves::Kernel(curves),
        Err(error) => {
            tracing::warn!("fan curves ignored, using the default ones: {error:#}");
            LoadedCurves::None
        }
    }
}
