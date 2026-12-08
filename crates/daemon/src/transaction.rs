//! Ordered apply transaction with rollback (ADR-004).
//!
//! Writes go in a fixed order: platform profile, settle delay (the EC may reprogram limits on a
//! profile change), RAPL, turbo, fans, GPU. Each HAL write verifies itself by reading back; the
//! first failure restores the snapshot taken before the change. These functions run on the
//! hardware thread, so nothing else touches the hardware in between.

use std::fmt;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use ufo_core::gpu::{GpuAction, plan_gpu_actions};
use ufo_core::hal::{HalError, Hardware};
use ufo_core::power::{CpuPowerLimits, power_matches};
use ufo_core::profile::ProfileSpec;
use ufo_core::reconcile::Knob;
use ufo_core::thermal::{FanBoostSetting, ThermalProfile};
use ufo_core::units::Watts;

/// Knob values to restore on rollback. Also persisted for crash recovery (ADR-011).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct KnobSnapshot {
    pub thermal_profile: Option<ThermalProfile>,
    /// Limits programmed in the RAPL MSR zone.
    pub cpu_limits: Option<CpuPowerLimits>,
    pub turbo: Option<bool>,
    pub fan_boost: Vec<FanBoostSetting>,
    /// GPU power limit to restore; only set when the change touches it, because some GPUs
    /// cannot report their configured limit.
    pub gpu_power_limit: Option<Watts>,
    /// NVML cannot read locked clocks back, so a change that locks them is undone by a reset.
    pub reset_gpu_clocks: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepFailure {
    pub knob: Knob,
    pub error: HalError,
}

impl fmt::Display for StepFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.knob, self.error)
    }
}

fn join(failures: &[StepFailure]) -> String {
    failures
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyError {
    pub failed: StepFailure,
    /// Knobs the rollback could not restore; empty when the rollback was clean.
    pub rollback_failures: Vec<StepFailure>,
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.rollback_failures.is_empty() {
            write!(f, "{}; previous values restored", self.failed)
        } else {
            write!(
                f,
                "{}; rollback incomplete: {}",
                self.failed,
                join(&self.rollback_failures)
            )
        }
    }
}

impl std::error::Error for ApplyError {}

/// What the daemon learned about the GPU while applying settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuSupport {
    /// Cleared after the driver answers `NotSupported` to a power-limit write.
    pub power_limit: bool,
}

impl Default for GpuSupport {
    fn default() -> Self {
        Self { power_limit: true }
    }
}

fn missing(what: &str) -> HalError {
    HalError::NotSupported(what.to_owned())
}

fn current_cpu_limits(hardware: &Hardware) -> Option<CpuPowerLimits> {
    let msr = hardware.cpu_power.as_ref()?.limits().ok()?.msr?;
    // Zones without PL2 accept the pair and ignore PL2.
    CpuPowerLimits::new(msr.pl1, msr.pl2.unwrap_or(msr.pl1)).ok()
}

fn gpu_power_limit_to_restore(hardware: &Hardware) -> Option<Watts> {
    let gpu = hardware.gpu.as_ref()?;
    let configured = gpu
        .is_runtime_suspended()
        .ok()
        .filter(|suspended| !suspended)
        .and_then(|_| gpu.read().ok())
        .and_then(|reading| reading.power_limit);
    configured.or(gpu.capabilities().default_power_limit)
}

/// Reads the current value of every knob, plus the GPU knobs `touched` changes.
pub fn capture(hardware: &Hardware, touched: &ProfileSpec) -> KnobSnapshot {
    let fan_boost = hardware
        .fans
        .as_ref()
        .map(|fans| {
            fans.fans()
                .into_iter()
                .filter(|info| info.boost_writable)
                .filter_map(|info| {
                    fans.boost(info.id).ok().map(|boost| FanBoostSetting {
                        fan: info.id,
                        boost,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    KnobSnapshot {
        thermal_profile: hardware.thermal.as_ref().and_then(|t| t.current().ok()),
        cpu_limits: current_cpu_limits(hardware),
        turbo: hardware.turbo.as_ref().and_then(|t| t.enabled().ok()),
        fan_boost,
        gpu_power_limit: touched
            .gpu
            .power_limit
            .and_then(|_| gpu_power_limit_to_restore(hardware)),
        reset_gpu_clocks: touched.gpu.locked_clocks.is_some(),
    }
}

/// Snapshot of every knob, including the GPU ones, as the firmware baseline.
pub fn capture_all(hardware: &Hardware) -> KnobSnapshot {
    let mut snapshot = capture(hardware, &ProfileSpec::default());
    if let Some(gpu) = &hardware.gpu {
        let caps = gpu.capabilities();
        if caps.power_limit_range.is_some() {
            snapshot.gpu_power_limit = gpu_power_limit_to_restore(hardware);
        }
        snapshot.reset_gpu_clocks = caps.supports_locked_clocks;
    }
    snapshot
}

fn set_thermal(
    hardware: &mut Hardware,
    profile: ThermalProfile,
    settle: Duration,
) -> Result<(), HalError> {
    let thermal = hardware
        .thermal
        .as_mut()
        .ok_or_else(|| missing("thermal profiles"))?;
    if thermal.current().ok() == Some(profile) {
        return Ok(());
    }
    thermal.set(profile)?;
    thread::sleep(settle);
    Ok(())
}

/// Applies `spec`; on the first failure restores `snapshot` and reports both outcomes.
/// Returns notes about fallbacks taken.
pub fn apply(
    hardware: &mut Hardware,
    spec: &ProfileSpec,
    snapshot: &KnobSnapshot,
    settle: Duration,
    gpu_support: &mut GpuSupport,
) -> Result<Vec<String>, ApplyError> {
    let mut notes = Vec::new();
    match apply_steps(hardware, spec, settle, gpu_support, &mut notes) {
        Ok(()) => Ok(notes),
        Err(failed) => {
            tracing::warn!("apply failed at {failed}; rolling back");
            let rollback_failures = restore(hardware, snapshot, settle);
            Err(ApplyError {
                failed,
                rollback_failures,
            })
        }
    }
}

fn apply_steps(
    hardware: &mut Hardware,
    spec: &ProfileSpec,
    settle: Duration,
    gpu_support: &mut GpuSupport,
    notes: &mut Vec<String>,
) -> Result<(), StepFailure> {
    let step = |knob: Knob| move |error: HalError| StepFailure { knob, error };
    if let Some(profile) = spec.thermal_profile {
        set_thermal(hardware, profile, settle).map_err(step(Knob::ThermalProfile))?;
    }
    if let Some(limits) = spec.cpu_limits {
        hardware
            .cpu_power
            .as_mut()
            .ok_or_else(|| missing("CPU power limits"))
            .and_then(|cpu| cpu.set_limits(limits))
            .map_err(step(Knob::CpuLimits))?;
    }
    if let Some(enabled) = spec.turbo {
        hardware
            .turbo
            .as_mut()
            .ok_or_else(|| missing("turbo"))
            .and_then(|turbo| turbo.set_enabled(enabled))
            .map_err(step(Knob::Turbo))?;
    }
    for setting in &spec.fan_boost {
        hardware
            .fans
            .as_mut()
            .ok_or_else(|| missing("fan control"))
            .and_then(|fans| fans.set_boost(setting.fan, setting.boost))
            .map_err(step(Knob::FanBoost(setting.fan)))?;
    }
    if spec.gpu.is_empty() {
        return Ok(());
    }
    let actions =
        plan_gpu_actions(&spec.gpu, gpu_support.power_limit).map_err(|e| StepFailure {
            knob: Knob::GpuPowerLimit,
            error: HalError::NotSupported(e.to_string()),
        })?;
    let gpu = hardware.gpu.as_mut().ok_or_else(|| StepFailure {
        knob: Knob::GpuPowerLimit,
        error: missing("GPU control"),
    })?;
    for action in actions {
        match action {
            GpuAction::SetPowerLimit(limit) => match gpu.set_power_limit(limit) {
                Ok(()) => {}
                // Dynamic Boost and VBIOS locks: fall back to locked clocks when given.
                Err(HalError::NotSupported(reason)) if spec.gpu.locked_clocks.is_some() => {
                    gpu_support.power_limit = false;
                    notes.push(format!(
                        "GPU power limit not supported ({reason}); locked clocks enforce the target"
                    ));
                }
                Err(error) => return Err(step(Knob::GpuPowerLimit)(error)),
            },
            GpuAction::LockClocks(range) => {
                gpu.lock_clocks(range).map_err(step(Knob::GpuClocks))?;
            }
        }
    }
    Ok(())
}

/// Writes back every snapshot value that differs from the hardware, continuing past failures.
/// Returns the knobs that could not be restored.
pub fn restore(
    hardware: &mut Hardware,
    snapshot: &KnobSnapshot,
    settle: Duration,
) -> Vec<StepFailure> {
    let mut failures = Vec::new();
    let mut record = |knob: Knob, result: Result<(), HalError>| {
        if let Err(error) = result {
            failures.push(StepFailure { knob, error });
        }
    };
    if let Some(profile) = snapshot.thermal_profile {
        record(Knob::ThermalProfile, set_thermal(hardware, profile, settle));
    }
    if let (Some(limits), Some(cpu)) = (snapshot.cpu_limits, hardware.cpu_power.as_mut()) {
        let unchanged = current_limits_match(cpu.limits().ok().and_then(|s| s.msr), limits);
        if !unchanged {
            record(Knob::CpuLimits, cpu.set_limits(limits));
        }
    }
    if let (Some(enabled), Some(turbo)) = (snapshot.turbo, hardware.turbo.as_mut())
        && turbo.enabled().ok() != Some(enabled)
    {
        record(Knob::Turbo, turbo.set_enabled(enabled));
    }
    if let Some(fans) = hardware.fans.as_mut() {
        for setting in &snapshot.fan_boost {
            if fans.boost(setting.fan).ok() != Some(setting.boost) {
                record(
                    Knob::FanBoost(setting.fan),
                    fans.set_boost(setting.fan, setting.boost),
                );
            }
        }
    }
    if let Some(gpu) = hardware.gpu.as_mut() {
        // NotSupported means the original change could not have happened either.
        let ignore_unsupported = |result: Result<(), HalError>| match result {
            Err(HalError::NotSupported(_)) => Ok(()),
            other => other,
        };
        if let Some(limit) = snapshot.gpu_power_limit {
            record(
                Knob::GpuPowerLimit,
                ignore_unsupported(gpu.set_power_limit(limit)),
            );
        }
        if snapshot.reset_gpu_clocks {
            record(Knob::GpuClocks, ignore_unsupported(gpu.reset_clocks()));
        }
    }
    failures
}

fn current_limits_match(
    current: Option<ufo_core::power::RaplZoneLimits>,
    wanted: CpuPowerLimits,
) -> bool {
    current.is_some_and(|zone| {
        power_matches(wanted.pl1(), zone.pl1)
            && zone.pl2.is_none_or(|pl2| power_matches(wanted.pl2(), pl2))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ufo_core::gpu::{GpuClockRange, GpuTarget};
    use ufo_core::thermal::FanId;
    use ufo_core::units::{ClockMhz, FanBoost};
    use ufo_hal::mock::{MockHal, MockWrite};

    fn w(watts: f64) -> Watts {
        Watts::from_watts(watts).unwrap()
    }

    fn limits(pl1: f64, pl2: f64) -> CpuPowerLimits {
        CpuPowerLimits::new(w(pl1), w(pl2)).unwrap()
    }

    fn clocks() -> GpuClockRange {
        GpuClockRange::new(ClockMhz::new(300).unwrap(), ClockMhz::new(1200).unwrap()).unwrap()
    }

    fn fan(id: u8) -> FanId {
        FanId::new(id).unwrap()
    }

    fn full_spec() -> ProfileSpec {
        ProfileSpec {
            thermal_profile: Some(ThermalProfile::Custom),
            turbo: Some(false),
            cpu_limits: Some(limits(35.0, 45.0)),
            gpu: GpuTarget {
                power_limit: Some(w(60.0)),
                locked_clocks: Some(clocks()),
            },
            fan_boost: vec![FanBoostSetting {
                fan: fan(1),
                boost: FanBoost::new(200),
            }],
        }
    }

    fn run(mock: &MockHal, spec: &ProfileSpec) -> (Result<Vec<String>, ApplyError>, KnobSnapshot) {
        let mut hardware = mock.hardware();
        let snapshot = capture(&hardware, spec);
        let result = apply(
            &mut hardware,
            spec,
            &snapshot,
            Duration::ZERO,
            &mut GpuSupport::default(),
        );
        (result, snapshot)
    }

    #[test]
    fn writes_follow_the_transaction_order() {
        let mock = MockHal::g15_5530();
        let (result, snapshot) = run(&mock, &full_spec());
        assert_eq!(result, Ok(vec![]));
        assert_eq!(
            mock.writes(),
            vec![
                MockWrite::ThermalProfile(ThermalProfile::Custom),
                MockWrite::CpuLimits(limits(35.0, 45.0)),
                MockWrite::Turbo(false),
                MockWrite::FanBoost(fan(1), FanBoost::new(200)),
                MockWrite::GpuPowerLimit(w(60.0)),
                MockWrite::GpuLockClocks(clocks()),
            ]
        );
        assert_eq!(snapshot.thermal_profile, Some(ThermalProfile::Performance));
        assert_eq!(snapshot.cpu_limits, Some(limits(60.0, 80.0)));
        assert_eq!(snapshot.gpu_power_limit, Some(w(80.0)));
        assert!(snapshot.reset_gpu_clocks);
    }

    #[test]
    fn a_failed_step_rolls_everything_back() {
        let mock = MockHal::g15_5530();
        mock.fail_once(
            Knob::Turbo,
            HalError::PermissionDenied("no_turbo".to_owned()),
        );
        let (result, _) = run(&mock, &full_spec());
        let error = result.unwrap_err();
        assert_eq!(error.failed.knob, Knob::Turbo);
        assert!(error.rollback_failures.is_empty(), "{error}");
        mock.with_state(|s| {
            assert_eq!(s.thermal_profile, ThermalProfile::Performance);
            assert_eq!(s.cpu_power.msr.unwrap().pl1, w(60.0));
            assert!(s.turbo);
        });
        assert!(error.to_string().contains("previous values restored"));
    }

    #[test]
    fn a_firmware_that_ignores_a_write_triggers_rollback() {
        let mock = MockHal::g15_5530();
        mock.ignore_writes(Knob::FanBoost(fan(1)));
        let (result, _) = run(&mock, &full_spec());
        let error = result.unwrap_err();
        assert!(matches!(
            error.failed.error,
            HalError::ReadbackMismatch { .. }
        ));
        mock.with_state(|s| assert_eq!(s.cpu_power.msr.unwrap().pl2, Some(w(80.0))));
    }

    #[test]
    fn unsupported_gpu_power_limit_falls_back_to_locked_clocks() {
        let mock = MockHal::g15_5530();
        mock.with_state(|s| s.gpu.as_mut().unwrap().power_limit_supported = false);
        let mut hardware = mock.hardware();
        let spec = ProfileSpec {
            gpu: full_spec().gpu,
            ..ProfileSpec::default()
        };
        let snapshot = capture(&hardware, &spec);
        let mut support = GpuSupport::default();
        let notes = apply(
            &mut hardware,
            &spec,
            &snapshot,
            Duration::ZERO,
            &mut support,
        )
        .unwrap();
        assert!(notes[0].contains("locked clocks enforce the target"));
        assert!(!support.power_limit);
        assert_eq!(mock.writes(), vec![MockWrite::GpuLockClocks(clocks())]);

        let power_only = ProfileSpec {
            gpu: GpuTarget {
                power_limit: Some(w(60.0)),
                locked_clocks: None,
            },
            ..ProfileSpec::default()
        };
        let error = apply(
            &mut hardware,
            &power_only,
            &snapshot,
            Duration::ZERO,
            &mut support,
        )
        .unwrap_err();
        assert_eq!(error.failed.knob, Knob::GpuPowerLimit);
    }

    #[test]
    fn restore_writes_only_what_changed() {
        let mock = MockHal::g15_5530();
        let mut hardware = mock.hardware();
        let snapshot = capture_all(&hardware);
        assert!(
            restore(
                &mut hardware,
                &KnobSnapshot {
                    gpu_power_limit: None,
                    reset_gpu_clocks: false,
                    ..snapshot.clone()
                },
                Duration::ZERO
            )
            .is_empty()
        );
        assert!(mock.writes().is_empty(), "{:?}", mock.writes());

        mock.with_state(|s| {
            s.turbo = false;
            s.fans[1].boost = FanBoost::new(0);
        });
        assert!(restore(&mut hardware, &snapshot, Duration::ZERO).is_empty());
        let writes = mock.writes();
        assert!(writes.contains(&MockWrite::Turbo(true)));
        assert!(writes.contains(&MockWrite::FanBoost(fan(2), FanBoost::new(100))));
        assert!(writes.contains(&MockWrite::GpuResetClocks));
        assert!(!writes.iter().any(|w| matches!(w, MockWrite::CpuLimits(_))));
    }

    #[test]
    fn restore_reports_every_failure_and_keeps_going() {
        let mock = MockHal::g15_5530();
        let mut hardware = mock.hardware();
        let mut snapshot = capture_all(&hardware);
        snapshot.turbo = Some(false);
        snapshot.thermal_profile = Some(ThermalProfile::Quiet);
        mock.fail_always(
            Knob::ThermalProfile,
            HalError::Rejected("profile".to_owned()),
        );
        let failures = restore(&mut hardware, &snapshot, Duration::ZERO);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].knob, Knob::ThermalProfile);
        mock.with_state(|s| assert!(!s.turbo, "later knobs are still restored"));
    }
}
