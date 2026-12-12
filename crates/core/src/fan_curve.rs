//! Fan speed expected at each boost, learned from what the fans actually did.
//!
//! The kernel documents boost as linear up to 255, but firmwares differ: the G15 5530 already
//! reaches full speed at 100. Estimates therefore come from measurements, with a reference
//! curve for machines measured beforehand until the daemon has its own.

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

    /// RPM expected at each step of [`ESTIMATE_STEP_PERCENT`]; `None` below the lowest boost
    /// known for the fan.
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
