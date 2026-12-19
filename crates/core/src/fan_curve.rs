//! Fan speed expected at each boost, learned from what the fans actually did, and the scale in
//! which people set a boost.
//!
//! The kernel documents boost as linear up to 255, but firmwares differ: the G15 5530 already
//! reaches full speed at 100. Estimates therefore come from measurements, with a reference
//! curve for machines measured beforehand until the daemon has its own. The same measurements
//! say where full speed starts, which becomes 100 % (ADR-020).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::thermal::FanId;
use crate::units::{FanBoost, Percent, Rpm};

/// Estimates are given for every boost step of this size, from 0 to 100 %.
pub const ESTIMATE_STEP_PERCENT: u8 = 5;

/// Fans take about 20 s to slow down from full speed.
const SETTLE: Duration = Duration::from_secs(30);

/// Weight of one sample against the learned speed.
const SMOOTHING: i64 = 16;

/// Learned speeds are written to disk again once they moved this far.
const SAVE_DRIFT_RPM: u32 = 100;

/// A measurement replaces the reference points this close to it.
const REFERENCE_REACH: u8 = 13;

/// `(raw boost, RPM)` measured on 2026-12-09 in the `custom` profile at 41 to 48 °C.
const G15_5530: &[(u8, u32)] = &[(0, 2300), (64, 4060), (100, 5000)];

fn reference(model: Option<&str>) -> &'static [(u8, u32)] {
    match model {
        Some(model) if model.contains("Dell G15 5530") => G15_5530,
        _ => &[],
    }
}

/// A fan counts as at full speed from this share of its fastest known speed, in per mille.
const FULL_SPEED_PER_MILLE: u32 = 980;

/// Where full speed starts is rounded up to a multiple of this raw boost, so that it does not
/// move with every measurement.
const SCALE_STEP: u8 = 5;

/// Boost in percent of what a fan can do (ADR-020): 0 % is no boost, 100 % the lowest boost at
/// which the fan already runs at full speed. More than that changes nothing, so it reads as
/// 100 % too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanScale {
    full: FanBoost,
}

impl FanScale {
    /// The range of the kernel interface, for a fan nothing is known about.
    pub const KERNEL: FanScale = FanScale {
        full: FanBoost::MAX,
    };

    /// For compile-time constants only: a value below one step fails const evaluation.
    pub const fn new_const(full: u8) -> Self {
        assert!(full >= SCALE_STEP, "a scale needs at least one step");
        Self {
            full: FanBoost::new(full),
        }
    }

    /// `full` below one step would make every percent the same boost.
    pub fn new(full: FanBoost) -> Self {
        Self {
            full: full.max(FanBoost::new(SCALE_STEP)),
        }
    }

    pub const fn full(self) -> FanBoost {
        self.full
    }

    pub fn to_boost(self, percent: Percent) -> FanBoost {
        let scaled = (u32::from(percent.get()) * u32::from(self.full.get()) + 50) / 100;
        FanBoost::new(u8::try_from(scaled).unwrap_or(u8::MAX))
    }

    pub fn to_percent(self, boost: FanBoost) -> Percent {
        Percent::ratio_clamped(u32::from(boost.get()), u32::from(self.full.get()))
            .unwrap_or(Percent::ZERO)
    }
}

/// Measured RPM per fan and raw boost.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FanMeasurements {
    #[serde(default)]
    pub fans: BTreeMap<FanId, BTreeMap<u8, u32>>,
}

#[derive(Debug)]
pub struct FanLearner {
    reference: &'static [(u8, u32)],
    measured: FanMeasurements,
    saved: FanMeasurements,
    steady: BTreeMap<FanId, (FanBoost, Instant)>,
}

impl FanLearner {
    pub fn new(model: Option<&str>, saved: FanMeasurements) -> Self {
        Self {
            reference: reference(model),
            measured: saved.clone(),
            saved,
            steady: BTreeMap::new(),
        }
    }

    /// Boost has no defined effect outside the `custom` platform profile, so nothing is learned
    /// there.
    pub fn leave_custom(&mut self) {
        self.steady.clear();
    }

    /// One sample in the `custom` profile; counted once the fan had time to settle.
    pub fn observe(&mut self, fan: FanId, boost: FanBoost, rpm: Rpm, now: Instant) {
        let (since_boost, since) = *self.steady.entry(fan).or_insert((boost, now));
        if since_boost != boost {
            self.steady.insert(fan, (boost, now));
            return;
        }
        if now.saturating_duration_since(since) < SETTLE {
            return;
        }
        let seen = i64::from(rpm.get());
        let speed = self
            .measured
            .fans
            .entry(fan)
            .or_default()
            .entry(boost.get())
            .or_insert(rpm.get());
        let current = i64::from(*speed);
        *speed = u32::try_from(current + (seen - current) / SMOOTHING).unwrap_or(*speed);
    }

    /// Measurements that differ enough from the saved ones to be written again.
    pub fn take_unsaved(&mut self) -> Option<FanMeasurements> {
        let stale = self.measured.fans.iter().any(|(fan, points)| {
            points.iter().any(|(boost, rpm)| {
                self.saved
                    .fans
                    .get(fan)
                    .and_then(|saved| saved.get(boost))
                    .is_none_or(|saved| saved.abs_diff(*rpm) > SAVE_DRIFT_RPM)
            })
        });
        stale.then(|| {
            self.saved = self.measured.clone();
            self.measured.clone()
        })
    }

    /// The lowest boost at which the fan reaches full speed, as far as it is known.
    pub fn scale(&self, fan: FanId, max_rpm: Option<Rpm>) -> FanScale {
        let points = self.curve(fan, max_rpm);
        let Some(&(_, fastest)) = points.last() else {
            return FanScale::KERNEL;
        };
        let full_speed = |rpm: u32| {
            u64::from(rpm) * 1000 >= u64::from(fastest) * u64::from(FULL_SPEED_PER_MILLE)
        };
        let full = (0..=u8::MAX)
            .find(|boost| interpolate(&points, *boost).is_some_and(full_speed))
            .unwrap_or(u8::MAX);
        let rounded = u32::from(full).div_ceil(u32::from(SCALE_STEP)) * u32::from(SCALE_STEP);
        FanScale::new(FanBoost::new(u8::try_from(rounded).unwrap_or(u8::MAX)))
    }

    /// RPM expected at each step of [`ESTIMATE_STEP_PERCENT`] of `scale`; `None` below the lowest
    /// boost known for the fan.
    pub fn estimates_on(
        &self,
        fan: FanId,
        max_rpm: Option<Rpm>,
        scale: FanScale,
    ) -> Vec<Option<u32>> {
        let points = self.curve(fan, max_rpm);
        (0..=100)
            .step_by(usize::from(ESTIMATE_STEP_PERCENT))
            .map(|percent: u8| {
                interpolate(&points, scale.to_boost(Percent::new(percent).ok()?).get())
            })
            .collect()
    }

    /// RPM expected at each step of [`ESTIMATE_STEP_PERCENT`] of the kernel's range; `None` below
    /// the lowest boost known for the fan. Kept for clients from before [`FanScale`].
    pub fn estimates(&self, fan: FanId, max_rpm: Option<Rpm>) -> Vec<Option<u32>> {
        let points = self.curve(fan, max_rpm);
        (0..=100)
            .step_by(usize::from(ESTIMATE_STEP_PERCENT))
            .map(|percent: u8| {
                let boost = FanBoost::from_percent(Percent::new(percent).ok()?);
                interpolate(&points, boost.get())
            })
            .collect()
    }

    /// Known points by boost, never decreasing: more boost cannot slow a fan down, and the
    /// points may have been measured at different temperatures.
    fn curve(&self, fan: FanId, max_rpm: Option<Rpm>) -> Vec<(u8, u32)> {
        let measured = self.measured.fans.get(&fan);
        let near = |boost: u8| {
            measured
                .is_some_and(|points| points.keys().any(|b| b.abs_diff(boost) <= REFERENCE_REACH))
        };
        let mut points: BTreeMap<u8, u32> = self
            .reference
            .iter()
            .copied()
            .filter(|(boost, _)| !near(*boost))
            .collect();
        points.extend(measured.into_iter().flatten());
        if !points.is_empty()
            && let Some(max) = max_rpm
        {
            points.entry(u8::MAX).or_insert(max.get());
        }
        let mut fastest = 0;
        points
            .into_iter()
            .map(|(boost, rpm)| {
                fastest = rpm.max(fastest);
                (boost, fastest)
            })
            .collect()
    }
}

fn interpolate(points: &[(u8, u32)], boost: u8) -> Option<u32> {
    let above = points.iter().position(|(b, _)| *b >= boost);
    let Some(above) = above else {
        return points.last().map(|(_, rpm)| *rpm);
    };
    let (high_boost, high) = points[above];
    if high_boost == boost {
        return Some(high);
    }
    let (low_boost, low) = points[above.checked_sub(1)?];
    let span = u32::from(high_boost - low_boost);
    Some(low + (high - low) * u32::from(boost - low_boost) / span)
}

#[cfg(test)]
mod tests {
    use super::*;

    const G15: Option<&str> = Some("Dell Inc. Dell G15 5530");

    fn fan() -> FanId {
        FanId::new(1).unwrap()
    }

    fn rpm(value: u32) -> Rpm {
        Rpm::new(value).unwrap()
    }

    fn hold(learner: &mut FanLearner, boost: u8, speed: u32, from: Instant, seconds: u64) {
        for second in 0..=seconds {
            let now = from + Duration::from_secs(second);
            learner.observe(fan(), FanBoost::new(boost), rpm(speed), now);
        }
    }

    #[test]
    fn the_reference_curve_saturates_where_the_firmware_does() {
        let learner = FanLearner::new(G15, FanMeasurements::default());
        let estimates = learner.estimates(fan(), Some(rpm(4800)));
        assert_eq!(estimates.len(), 21);
        assert_eq!(estimates[0], Some(2300));
        assert_eq!(estimates[5], Some(4060), "25 %");
        assert_eq!(estimates[8], Some(5000), "40 %");
        assert_eq!(estimates[20], Some(5000), "not the lower reported maximum");
    }

    #[test]
    fn full_speed_is_100_percent() {
        let learner = FanLearner::new(G15, FanMeasurements::default());
        let scale = learner.scale(fan(), Some(rpm(4800)));
        assert_eq!(scale.full(), FanBoost::new(100));
        let on_scale = learner.estimates_on(fan(), Some(rpm(4800)), scale);
        assert_eq!(on_scale.len(), 21);
        assert_eq!((on_scale[0], on_scale[20]), (Some(2300), Some(5000)));
        assert!(
            on_scale[19] < on_scale[20],
            "every step still speeds the fan up"
        );

        let percent = |value: u8| Percent::new(value).unwrap();
        assert_eq!(scale.to_boost(percent(50)), FanBoost::new(50));
        assert_eq!(
            scale.to_percent(FanBoost::new(179)),
            percent(100),
            "beyond full speed"
        );
        for value in 0..=100 {
            assert_eq!(
                scale.to_percent(scale.to_boost(percent(value))),
                percent(value)
            );
        }
        assert_eq!(FanScale::KERNEL.to_boost(percent(40)), FanBoost::new(102));
        assert_eq!(FanScale::new(FanBoost::new(0)).full(), FanBoost::new(5));
    }

    #[test]
    fn the_scale_follows_what_the_fans_do() {
        let unknown = FanLearner::new(Some("Dell G16"), FanMeasurements::default());
        assert_eq!(unknown.scale(fan(), Some(rpm(4800))), FanScale::KERNEL);

        let mut learner = FanLearner::new(Some("Dell G16"), FanMeasurements::default());
        let t0 = Instant::now();
        hold(&mut learner, 0, 2000, t0, 30);
        hold(&mut learner, 120, 4400, t0 + Duration::from_secs(31), 30);
        hold(&mut learner, 160, 4420, t0 + Duration::from_secs(62), 30);
        assert_eq!(
            learner.scale(fan(), None).full(),
            FanBoost::new(120),
            "4400 RPM is within 2 % of 4420"
        );
        assert_eq!(
            learner.scale(fan(), Some(rpm(6000))).full(),
            FanBoost::new(250),
            "a reported maximum nobody reached keeps the scale long"
        );
    }

    #[test]
    fn an_unknown_machine_has_no_estimate_until_it_is_measured() {
        let mut learner = FanLearner::new(Some("Dell G16"), FanMeasurements::default());
        assert!(
            learner
                .estimates(fan(), Some(rpm(4800)))
                .iter()
                .all(Option::is_none)
        );
        hold(&mut learner, 128, 3000, Instant::now(), 30);
        let estimates = learner.estimates(fan(), Some(rpm(4800)));
        assert_eq!(estimates[0], None, "below anything seen");
        assert_eq!(estimates[10], Some(3000));
        assert_eq!(estimates[20], Some(4800));
    }

    #[test]
    fn only_settled_speeds_count() {
        let mut learner = FanLearner::new(None, FanMeasurements::default());
        let t0 = Instant::now();
        hold(&mut learner, 0, 5000, t0, 29);
        assert!(learner.take_unsaved().is_none());
        // A new boost, and leaving the profile, start over.
        hold(&mut learner, 10, 5000, t0 + Duration::from_secs(30), 29);
        learner.leave_custom();
        hold(&mut learner, 10, 5000, t0 + Duration::from_secs(60), 29);
        assert!(learner.take_unsaved().is_none());
        hold(&mut learner, 10, 2500, t0 + Duration::from_secs(90), 0);
        assert!(learner.take_unsaved().is_some());
    }

    #[test]
    fn measurements_replace_nearby_reference_points_and_are_saved_sparingly() {
        let mut learner = FanLearner::new(G15, FanMeasurements::default());
        let t0 = Instant::now();
        hold(&mut learner, 102, 4300, t0, 30);
        let estimates = learner.estimates(fan(), Some(rpm(4800)));
        assert_eq!(
            estimates[8],
            Some(4300),
            "not the 5000 RPM of the reference"
        );
        assert!(learner.take_unsaved().is_some());
        hold(&mut learner, 102, 4350, t0 + Duration::from_secs(31), 60);
        assert!(learner.take_unsaved().is_none());
        hold(&mut learner, 102, 4600, t0 + Duration::from_secs(92), 60);
        assert!(learner.take_unsaved().is_some());
    }

    #[test]
    fn a_hot_idle_measurement_never_makes_the_curve_go_down() {
        let mut learner = FanLearner::new(G15, FanMeasurements::default());
        hold(&mut learner, 0, 4500, Instant::now(), 30);
        let estimates = learner.estimates(fan(), None);
        assert!(estimates.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(estimates[5], Some(4500));
    }
}
