//! Reconciliation of desired settings against values reverted by firmware or other agents.
//!
//! Each drift observation is a "revert". Re-application backs off exponentially, and a knob
//! reverted more than `max_reverts` times inside `window` is marked contended: the daemon
//! stops fighting and reports which knob is being overridden.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::time::{Duration, Instant};

use crate::safety::{ProfileDriftPolicy, ReconcilePolicy};
use crate::thermal::FanId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Knob {
    ThermalProfile,
    CpuLimits,
    Turbo,
    FanBoost(FanId),
    GpuPowerLimit,
    GpuClocks,
}

impl fmt::Display for Knob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Knob::ThermalProfile => f.write_str("thermal_profile"),
            Knob::CpuLimits => f.write_str("cpu_limits"),
            Knob::Turbo => f.write_str("turbo"),
            Knob::FanBoost(fan) => write!(f, "fan_boost.{fan}"),
            Knob::GpuPowerLimit => f.write_str("gpu_power_limit"),
            Knob::GpuClocks => f.write_str("gpu_clocks"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconcileDecision {
    /// Write the desired value again now.
    Reapply,
    /// Still backing off; do nothing until `until`.
    Wait { until: Instant },
    /// Adopt the externally selected value (platform profile with the `follow` policy).
    Follow,
    /// Too many reverts: stop re-applying and report the contention.
    Contended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconcileConfig {
    pub base_backoff: Duration,
    pub max_backoff: Duration,
    pub max_reverts: u32,
    pub window: Duration,
    pub platform_profile: ProfileDriftPolicy,
}

impl From<&ReconcilePolicy> for ReconcileConfig {
    fn from(policy: &ReconcilePolicy) -> Self {
        let window = Duration::from_secs(u64::from(policy.window_s));
        Self {
            base_backoff: Duration::from_secs(u64::from(policy.interval_s)),
            max_backoff: window,
            max_reverts: policy.max_reverts,
            window,
            platform_profile: policy.platform_profile,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct KnobState {
    reverts: VecDeque<Instant>,
    next_attempt: Option<Instant>,
    backoff: Option<Duration>,
    contended: bool,
}

#[derive(Debug, Clone)]
pub struct Reconciler {
    config: ReconcileConfig,
    knobs: BTreeMap<Knob, KnobState>,
    hold_until: Option<Instant>,
}

impl Reconciler {
    pub fn new(config: ReconcileConfig) -> Self {
        Self {
            config,
            knobs: BTreeMap::new(),
            hold_until: None,
        }
    }

    /// Until then, platform profile changes are re-applied even with the `follow` policy: at
    /// startup and login they come from services applying defaults, not from the user.
    pub fn hold_profile_until(&mut self, until: Instant) {
        self.hold_until = Some(until);
    }

    /// Called when the observed value of `knob` differs from the desired one.
    pub fn on_drift(&mut self, knob: Knob, now: Instant) -> ReconcileDecision {
        if knob == Knob::ThermalProfile
            && self.config.platform_profile == ProfileDriftPolicy::Follow
            && self.hold_until.is_none_or(|until| now >= until)
        {
            return ReconcileDecision::Follow;
        }
        let config = self.config;
        let state = self.knobs.entry(knob).or_default();
        if state.contended {
            return ReconcileDecision::Contended;
        }
        while state
            .reverts
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) > config.window)
        {
            state.reverts.pop_front();
        }
        if state.reverts.is_empty() {
            state.backoff = None;
            state.next_attempt = None;
        }
        if let Some(next) = state.next_attempt
            && now < next
        {
            return ReconcileDecision::Wait { until: next };
        }
        state.reverts.push_back(now);
        if state.reverts.len() > usize::try_from(config.max_reverts).unwrap_or(usize::MAX) {
            state.contended = true;
            return ReconcileDecision::Contended;
        }
        let backoff = state
            .backoff
            .map_or(config.base_backoff, |previous| previous.saturating_mul(2))
            .min(config.max_backoff);
        state.backoff = Some(backoff);
        state.next_attempt = Some(now + backoff);
        ReconcileDecision::Reapply
    }

    pub fn is_contended(&self, knob: Knob) -> bool {
        self.knobs.get(&knob).is_some_and(|state| state.contended)
    }

    pub fn contended_knobs(&self) -> Vec<Knob> {
        self.knobs
            .iter()
            .filter(|(_, state)| state.contended)
            .map(|(knob, _)| *knob)
            .collect()
    }

    /// Forgets all history and any hold, for example when the user applies a profile again.
    pub fn reset(&mut self) {
        self.knobs.clear();
        self.hold_until = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::SafetyPolicy;

    fn reconciler(platform_profile: ProfileDriftPolicy) -> Reconciler {
        let mut policy = SafetyPolicy::default().reconcile;
        policy.platform_profile = platform_profile;
        Reconciler::new(ReconcileConfig::from(&policy))
    }

    fn at(t0: Instant, seconds: u64) -> Instant {
        t0 + Duration::from_secs(seconds)
    }

    #[test]
    fn first_drift_is_reapplied_immediately_then_backs_off() {
        let mut r = reconciler(ProfileDriftPolicy::Follow);
        let t0 = Instant::now();
        assert_eq!(r.on_drift(Knob::CpuLimits, t0), ReconcileDecision::Reapply);
        assert_eq!(
            r.on_drift(Knob::CpuLimits, at(t0, 1)),
            ReconcileDecision::Wait { until: at(t0, 5) }
        );
        assert_eq!(
            r.on_drift(Knob::CpuLimits, at(t0, 5)),
            ReconcileDecision::Reapply
        );
        assert_eq!(
            r.on_drift(Knob::CpuLimits, at(t0, 6)),
            ReconcileDecision::Wait { until: at(t0, 15) }
        );
    }

    #[test]
    fn repeated_reverts_mark_the_knob_contended() {
        let mut r = reconciler(ProfileDriftPolicy::Follow);
        let t0 = Instant::now();
        assert_eq!(
            r.on_drift(Knob::CpuLimits, at(t0, 0)),
            ReconcileDecision::Reapply
        );
        assert_eq!(
            r.on_drift(Knob::CpuLimits, at(t0, 5)),
            ReconcileDecision::Reapply
        );
        assert_eq!(
            r.on_drift(Knob::CpuLimits, at(t0, 15)),
            ReconcileDecision::Reapply
        );
        assert_eq!(
            r.on_drift(Knob::CpuLimits, at(t0, 35)),
            ReconcileDecision::Contended
        );
        assert!(r.is_contended(Knob::CpuLimits));
        assert_eq!(
            r.on_drift(Knob::CpuLimits, at(t0, 1_000)),
            ReconcileDecision::Contended
        );
        assert_eq!(r.contended_knobs(), vec![Knob::CpuLimits]);
        assert!(!r.is_contended(Knob::Turbo));
    }

    #[test]
    fn reverts_outside_the_window_are_forgotten() {
        let mut r = reconciler(ProfileDriftPolicy::Follow);
        let t0 = Instant::now();
        for second in [0, 400, 800, 1_200, 1_600] {
            assert_eq!(
                r.on_drift(Knob::Turbo, at(t0, second)),
                ReconcileDecision::Reapply
            );
        }
        assert!(!r.is_contended(Knob::Turbo));
    }

    #[test]
    fn knobs_are_tracked_independently() {
        let mut r = reconciler(ProfileDriftPolicy::Follow);
        let t0 = Instant::now();
        let fan1 = Knob::FanBoost(FanId::new(1).unwrap());
        let fan2 = Knob::FanBoost(FanId::new(2).unwrap());
        assert_eq!(r.on_drift(fan1, t0), ReconcileDecision::Reapply);
        assert_eq!(r.on_drift(fan2, t0), ReconcileDecision::Reapply);
        assert_eq!(fan1.to_string(), "fan_boost.1");
    }

    #[test]
    fn platform_profile_follows_external_changes_by_default() {
        let mut r = reconciler(ProfileDriftPolicy::Follow);
        let t0 = Instant::now();
        for second in 0..10 {
            assert_eq!(
                r.on_drift(Knob::ThermalProfile, at(t0, second)),
                ReconcileDecision::Follow
            );
        }
        assert!(!r.is_contended(Knob::ThermalProfile));
    }

    #[test]
    fn platform_profile_can_be_reasserted() {
        let mut r = reconciler(ProfileDriftPolicy::Reassert);
        assert_eq!(
            r.on_drift(Knob::ThermalProfile, Instant::now()),
            ReconcileDecision::Reapply
        );
    }

    #[test]
    fn reset_clears_contention() {
        let mut r = reconciler(ProfileDriftPolicy::Follow);
        let t0 = Instant::now();
        for second in [0, 5, 15, 35] {
            r.on_drift(Knob::GpuPowerLimit, at(t0, second));
        }
        assert!(r.is_contended(Knob::GpuPowerLimit));
        r.reset();
        assert_eq!(
            r.on_drift(Knob::GpuPowerLimit, at(t0, 40)),
            ReconcileDecision::Reapply
        );
    }

    #[test]
    fn backoff_is_capped() {
        let config = ReconcileConfig {
            base_backoff: Duration::from_secs(5),
            max_backoff: Duration::from_secs(12),
            max_reverts: 100,
            window: Duration::from_secs(10_000),
            platform_profile: ProfileDriftPolicy::Follow,
        };
        let mut r = Reconciler::new(config);
        let t0 = Instant::now();
        assert_eq!(
            r.on_drift(Knob::Turbo, at(t0, 0)),
            ReconcileDecision::Reapply
        );
        assert_eq!(
            r.on_drift(Knob::Turbo, at(t0, 5)),
            ReconcileDecision::Reapply
        );
        assert_eq!(
            r.on_drift(Knob::Turbo, at(t0, 15)),
            ReconcileDecision::Reapply
        );
        assert_eq!(
            r.on_drift(Knob::Turbo, at(t0, 16)),
            ReconcileDecision::Wait { until: at(t0, 27) }
        );
    }

    #[test]
    fn a_held_profile_is_reapplied_and_followed_again_afterwards() {
        let mut r = reconciler(ProfileDriftPolicy::Follow);
        let t0 = Instant::now();
        r.hold_profile_until(at(t0, 60));
        assert_eq!(
            r.on_drift(Knob::ThermalProfile, at(t0, 1)),
            ReconcileDecision::Reapply
        );
        assert_eq!(
            r.on_drift(Knob::ThermalProfile, at(t0, 60)),
            ReconcileDecision::Follow
        );
        r.hold_profile_until(at(t0, 120));
        r.reset();
        assert_eq!(
            r.on_drift(Knob::ThermalProfile, at(t0, 61)),
            ReconcileDecision::Follow,
            "a new choice by the user ends the hold"
        );
    }
}
