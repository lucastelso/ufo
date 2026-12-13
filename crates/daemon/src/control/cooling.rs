//! Fan curves (ADR-019): the boost of the fans left without one while ufo holds the `custom`
//! profile, and the way back to the firmware when ufod stops holding it.

use std::path::Path;

use ufo_core::cooling::{CurvePoint, CurveSensor, FanCurve};
use ufo_core::dbus::{CurvePointDto, FanCurveDto};
use ufo_core::hal::Hardware;
use ufo_core::thermal::{FanId, FanInfo};
use ufo_core::units::Percent;

use super::*;
use crate::persist::FanHold;
use crate::transaction;

/// A value the firmware refuses to keep is not written more often than this.
const REWRITE_INTERVAL: Duration = Duration::from_secs(5);

impl Control {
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
        match baseline.thermal_profile {
            Some(profile) if profile != ThermalProfile::Custom => KnobSnapshot {
                thermal_profile: Some(profile),
                fan_boost: baseline.fan_boost,
                ..KnobSnapshot::default()
            },
            _ => KnobSnapshot {
                thermal_profile: Some(ThermalProfile::Balanced),
                ..KnobSnapshot::default()
            },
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
            let driven = ctl.drivers.entry(fan.id).or_default();
            let boost = driven
                .driver
                .next(&curve, reading, &ctl.policy.watchdog, now)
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
        persist::write_json(&ctl.files.cooling_curves(), &curves)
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
pub(super) fn load_curves(path: &Path) -> Vec<FanCurve> {
    persist::read_json(path)
        .unwrap_or_else(|error| {
            tracing::warn!("fan curves ignored, using the default ones: {error:#}");
            None
        })
        .unwrap_or_default()
}
