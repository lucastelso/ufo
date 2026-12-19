//! Supervision on every sample and around suspend: experiment deadlines, the thermal
//! watchdog, reconciliation of external changes, the fan curves and the learned firmware ceiling.

use super::*;

/// A knob whose observed value differs from the desired one.
struct Drift {
    knob: Knob,
    expected: String,
    observed: String,
    fix: ProfileSpec,
}

fn drifts(desired: &ProfileSpec, snapshot: &HardwareSnapshot) -> Vec<Drift> {
    let mut found = Vec::new();
    if let (Some(want), Some(have)) = (desired.thermal_profile, snapshot.thermal_profile)
        && want != have
    {
        found.push(Drift {
            knob: Knob::ThermalProfile,
            expected: want.to_string(),
            observed: have.to_string(),
            fix: ProfileSpec {
                thermal_profile: Some(want),
                ..ProfileSpec::default()
            },
        });
    }
    if let (Some(want), Some(msr)) = (
        desired.cpu_limits,
        snapshot.cpu_limits.and_then(|state| state.msr),
    ) && !(power_matches(want.pl1(), msr.pl1)
        && msr.pl2.is_none_or(|pl2| power_matches(want.pl2(), pl2)))
    {
        let observed_pl2 = msr.pl2.map_or_else(|| "-".to_owned(), |w| w.to_string());
        found.push(Drift {
            knob: Knob::CpuLimits,
            expected: format!("{} / {}", want.pl1(), want.pl2()),
            observed: format!("{} / {observed_pl2}", msr.pl1),
            fix: ProfileSpec {
                cpu_limits: Some(want),
                ..ProfileSpec::default()
            },
        });
    }
    if let (Some(want), Some(have)) = (desired.turbo, snapshot.turbo)
        && want != have
    {
        found.push(Drift {
            knob: Knob::Turbo,
            expected: want.to_string(),
            observed: have.to_string(),
            fix: ProfileSpec {
                turbo: Some(want),
                ..ProfileSpec::default()
            },
        });
    }
    for setting in &desired.fan_boost {
        let have = snapshot
            .fans
            .iter()
            .find(|f| f.id == setting.fan)
            .and_then(|f| f.boost);
        if let Some(have) = have
            && have != setting.boost
        {
            found.push(Drift {
                knob: Knob::FanBoost(setting.fan),
                expected: setting.boost.to_string(),
                observed: have.to_string(),
                fix: ProfileSpec {
                    fan_boost: vec![*setting],
                    ..ProfileSpec::default()
                },
            });
        }
    }
    // The configured GPU limit is only checked where the driver reports it.
    if let (Some(want), Some(have)) = (
        desired.gpu.power_limit,
        snapshot
            .gpu
            .as_ref()
            .and_then(|g| g.reading)
            .and_then(|r| r.power_limit),
    ) && !power_matches(want, have)
    {
        let mut fix = ProfileSpec::default();
        fix.gpu.power_limit = Some(want);
        found.push(Drift {
            knob: Knob::GpuPowerLimit,
            expected: want.to_string(),
            observed: have.to_string(),
            fix,
        });
    }
    found
}

/// Best guess at which active service changed a knob.
fn suspect(knob: Knob, active_units: &[String]) -> String {
    let candidates: &[&str] = match knob {
        Knob::ThermalProfile => &[
            "tuned-ppd.service",
            "power-profiles-daemon.service",
            "tuned.service",
        ],
        Knob::CpuLimits => &["thermald.service", "tuned.service"],
        Knob::Turbo => &["tuned.service"],
        Knob::GpuPowerLimit | Knob::GpuClocks => &["nvidia-powerd.service"],
        Knob::FanBoost(_) => &[],
    };
    candidates
        .iter()
        .find(|unit| active_units.iter().any(|u| u == *unit))
        .map_or_else(|| "firmware".to_owned(), |unit| (*unit).to_owned())
}

fn sensor_name(sensor: Sensor) -> &'static str {
    match sensor {
        Sensor::Cpu => "cpu",
        Sensor::Gpu => "gpu",
    }
}

fn learn_fans(ctl: &mut Control, snapshot: &HardwareSnapshot, now: Instant) {
    if snapshot.thermal_profile != Some(ThermalProfile::Custom) {
        ctl.fan_learner.leave_custom();
        return;
    }
    for fan in &snapshot.fans {
        if let (Some(boost), Some(rpm)) = (fan.boost, fan.rpm) {
            ctl.fan_learner.observe(fan.id, boost, rpm, now);
        }
    }
    if let Some(measurements) = ctl.fan_learner.take_unsaved() {
        if let Err(error) = persist::write_json(&ctl.files.fan_measurements(), &measurements) {
            tracing::warn!("fan measurements not saved: {error:#}");
        }
        ctl.refresh_scales();
    }
}

impl Inner {
    async fn handle_trip(&self, ctl: &mut Control, trip: WatchdogTrip) {
        let (temperature, detail) = match trip.reason {
            TripReason::Overheat { temperature } => (
                temperature.as_millidegrees(),
                format!(
                    "{} at {temperature} for {}s",
                    sensor_name(trip.sensor),
                    trip.sustained.as_secs()
                ),
            ),
            TripReason::SensorUnavailable => (
                -1,
                format!(
                    "{} sensor unavailable for {}s",
                    sensor_name(trip.sensor),
                    trip.sustained.as_secs()
                ),
            ),
        };
        tracing::error!("thermal watchdog tripped: {detail}; returning to firmware settings");
        if ctl.experiment.is_some() {
            self.end_experiment(ctl, RollbackReason::Watchdog).await;
        }
        if let Some(baseline) = ctl.baseline.clone() {
            match self.hardware.restore(baseline, ctl.settle).await {
                Ok(failures) => {
                    for failure in failures {
                        tracing::error!("firmware value not restored after the trip: {failure}");
                    }
                }
                Err(error) => tracing::error!("firmware values not restored: {error:#}"),
            }
        }
        let balanced = ProfileSpec {
            thermal_profile: Some(ThermalProfile::Balanced),
            ..ProfileSpec::default()
        };
        if let Ok(snapshot) = self.hardware.capture(balanced.clone()).await
            && let Ok(Err(error)) = self.hardware.apply(balanced, snapshot, ctl.settle).await
        {
            tracing::error!("balanced profile not applied after the trip: {error}");
        }
        ctl.cooldown_until =
            Some(Instant::now() + Duration::from_secs(u64::from(ctl.policy.watchdog.cooldown_s)));
        ctl.active = None;
        // A mode that overheated must not come back on the next boot.
        ctl.store_last_mode();
        ctl.reconciler.reset();
        ctl.sync_watchdog();
        self.update_view(ctl);
        self.record_event(EventKind::WatchdogTripped, detail).await;
        if let Ok(emitter) = self.emitter() {
            let sustained = u32::try_from(trip.sustained.as_secs()).unwrap_or(u32::MAX);
            let _ = ManagerIface::watchdog_tripped(
                &emitter,
                sensor_name(trip.sensor),
                temperature,
                sustained,
            )
            .await;
        }
    }

    async fn reconcile(&self, ctl: &mut Control, snapshot: &HardwareSnapshot, now: Instant) {
        let power_changed = matches!(
            (ctl.last_power_source, snapshot.power_source),
            (Some(before), Some(after)) if before != after
        );
        if snapshot.power_source.is_some() {
            ctl.last_power_source = snapshot.power_source;
        }
        let Some(desired) = ctl.desired().cloned() else {
            return;
        };
        let interval = Duration::from_secs(u64::from(ctl.policy.reconcile.interval_s));
        let due = power_changed
            || ctl
                .last_reconcile
                .is_none_or(|last| now.saturating_duration_since(last) >= interval);
        if !due {
            return;
        }
        ctl.last_reconcile = Some(now);

        let active_units: Vec<String> = self
            .status()
            .agents
            .as_ref()
            .map(|agents| {
                agents
                    .iter()
                    .filter(|a| a.is_active())
                    .map(|a| a.unit.clone())
                    .collect()
            })
            .unwrap_or_default();
        let mut fixes = ProfileSpec::default();
        for drift in drifts(&desired, snapshot) {
            let agent = suspect(drift.knob, &active_units);
            match ctl.reconciler.on_drift(drift.knob, now) {
                ReconcileDecision::Wait { .. } => continue,
                ReconcileDecision::Contended => {
                    if ctl.reported_contended.insert(drift.knob) {
                        tracing::warn!(
                            "{} keeps being changed by {agent}; no longer re-applying it",
                            drift.knob
                        );
                        self.record_event(
                            EventKind::Contended,
                            format!("{} contended by {agent}", drift.knob),
                        )
                        .await;
                    }
                    continue;
                }
                ReconcileDecision::Follow => {
                    if let Some(observed) = snapshot.thermal_profile {
                        if let Some(running) = ctl.experiment.as_mut() {
                            running.spec.thermal_profile = Some(observed);
                        } else if let Some(active) = ctl.active.as_mut() {
                            active.spec.thermal_profile = Some(observed);
                            ctl.restored = false;
                        }
                    }
                }
                ReconcileDecision::Reapply => merge(&mut fixes, &drift.fix),
            }
            tracing::info!(
                "{} changed externally ({} → {}, likely {agent})",
                drift.knob,
                drift.expected,
                drift.observed
            );
            self.record_event(
                EventKind::ExternalOverride,
                format!(
                    "{}: expected {}, observed {} ({agent})",
                    drift.knob, drift.expected, drift.observed
                ),
            )
            .await;
            if let Ok(emitter) = self.emitter() {
                let _ = ManagerIface::external_override(
                    &emitter,
                    &drift.knob.to_string(),
                    &drift.expected,
                    &drift.observed,
                    &agent,
                )
                .await;
            }
        }
        if !fixes.is_empty() {
            match self.hardware.capture(fixes.clone()).await {
                Ok(snapshot) => match self.hardware.apply(fixes, snapshot, ctl.settle).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => tracing::warn!("re-apply failed: {error}"),
                    Err(error) => tracing::warn!("re-apply failed: {error:#}"),
                },
                Err(error) => tracing::warn!("re-apply failed: {error:#}"),
            }
        }
        ctl.sync_watchdog();
    }

    /// Runs after every sample: ceiling learning, experiment deadline, watchdog and
    /// reconciliation.
    pub(crate) async fn control_tick(&self, snapshot: &HardwareSnapshot) {
        let now = Instant::now();
        let mut ctl = self.control.lock().await;
        if ctl.desired().is_none_or(|spec| spec.cpu_limits.is_none())
            && let Some(msr) = snapshot.cpu_limits.and_then(|s| s.msr)
            && let Ok(observed) = CpuPowerLimits::new(msr.pl1, msr.pl2.unwrap_or(msr.pl1))
        {
            ctl.learn_ceiling(observed);
        }
        learn_fans(&mut ctl, snapshot, now);
        let expired = ctl
            .experiment
            .as_mut()
            .is_some_and(|running| running.experiment.tick(now).is_some());
        if expired {
            self.end_experiment(&mut ctl, RollbackReason::Timeout).await;
        }
        let reading = ThermalReading {
            cpu: snapshot.cpu_temperature,
            gpu: snapshot.gpu_temperature,
        };
        if let Some(trip) = ctl.watchdog.observe(reading, now) {
            self.handle_trip(&mut ctl, trip).await;
        }
        if self.ensure_control_allowed().is_ok() {
            self.reconcile(&mut ctl, snapshot, now).await;
        }
        self.drive_fans(&mut ctl, snapshot, now).await;
        self.update_view(&ctl);
    }

    pub(crate) async fn on_prepare_for_sleep(&self, start: bool) {
        let mut ctl = self.control.lock().await;
        if start {
            if ctl.experiment.is_some() {
                self.end_experiment(&mut ctl, RollbackReason::Suspend).await;
            }
        } else {
            ctl.reconciler.reset();
            ctl.last_reconcile = None;
            if let Some(spec) = ctl.desired().cloned()
                && self.ensure_control_allowed().is_ok()
            {
                let result = match self.hardware.capture(spec.clone()).await {
                    Ok(snapshot) => self
                        .hardware
                        .apply(spec, snapshot, ctl.settle)
                        .await
                        .map_err(|e| format!("{e:#}"))
                        .and_then(|r| r.map_err(|e| e.to_string())),
                    Err(error) => Err(format!("{error:#}")),
                };
                match result {
                    Ok(_) => tracing::info!("settings re-applied after resume"),
                    Err(error) => tracing::warn!("settings not re-applied after resume: {error}"),
                }
            }
        }
        self.update_view(&ctl);
    }

    /// The desktop applies its own power profile at login; a mode restored at boot is held
    /// against that, like against the services that start along with ufod.
    pub(crate) async fn on_user_session(&self) {
        let mut ctl = self.control.lock().await;
        if ctl.restored {
            let until = Instant::now() + ctl.startup_hold;
            ctl.reconciler.hold_profile_until(until);
            tracing::info!("desktop session started; holding the restored mode");
        }
    }

    pub(crate) async fn shutdown_control(&self) {
        let mut ctl = self.control.lock().await;
        if ctl.experiment.is_some() {
            self.end_experiment(&mut ctl, RollbackReason::Shutdown)
                .await;
        }
        // Stopping in order proves the restored mode did not hang the machine, however soon
        // after the boot it happens.
        let sentinel = ctl.files.boot_sentinel();
        if let Ok(Some(found)) = persist::read_json::<BootSentinel>(&sentinel)
            && found.boot_id == ctl.boot_id
            && let Err(error) = persist::remove(&sentinel)
        {
            tracing::warn!("{error:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::FanSnapshot;
    use ufo_core::power::{CpuPowerState, RaplZoneLimits};
    use ufo_core::thermal::{FanBoostSetting, FanId};
    use ufo_core::units::{FanBoost, Watts};

    fn w(watts: f64) -> Watts {
        Watts::from_watts(watts).unwrap()
    }

    fn limits(pl1: f64, pl2: f64) -> CpuPowerLimits {
        CpuPowerLimits::new(w(pl1), w(pl2)).unwrap()
    }

    #[test]
    fn drift_is_detected_per_knob_within_rapl_tolerance() {
        let desired = ProfileSpec {
            thermal_profile: Some(ThermalProfile::Custom),
            cpu_limits: Some(limits(35.0, 45.0)),
            turbo: Some(false),
            fan_boost: vec![FanBoostSetting {
                fan: FanId::new(1).unwrap(),
                boost: FanBoost::new(200),
            }],
            ..ProfileSpec::default()
        };
        let mut snapshot = HardwareSnapshot {
            thermal_profile: Some(ThermalProfile::Custom),
            cpu_limits: Some(CpuPowerState {
                msr: Some(RaplZoneLimits {
                    pl1: Watts::from_milliwatts(35_125).unwrap(),
                    pl2: Some(w(45.0)),
                }),
                mmio: None,
            }),
            turbo: Some(false),
            fans: vec![FanSnapshot {
                id: FanId::new(1).unwrap(),
                rpm: None,
                percent: None,
                boost: Some(FanBoost::new(200)),
            }],
            ..HardwareSnapshot::default()
        };
        assert!(drifts(&desired, &snapshot).is_empty());

        snapshot.thermal_profile = Some(ThermalProfile::Balanced);
        snapshot.turbo = Some(true);
        snapshot.fans[0].boost = Some(FanBoost::new(0));
        snapshot.cpu_limits = Some(CpuPowerState {
            msr: Some(RaplZoneLimits {
                pl1: w(60.0),
                pl2: Some(w(80.0)),
            }),
            mmio: None,
        });
        let knobs: Vec<Knob> = drifts(&desired, &snapshot).iter().map(|d| d.knob).collect();
        assert_eq!(
            knobs,
            vec![
                Knob::ThermalProfile,
                Knob::CpuLimits,
                Knob::Turbo,
                Knob::FanBoost(FanId::new(1).unwrap())
            ]
        );
    }

    #[test]
    fn suspects_are_active_agents_or_the_firmware() {
        let active = vec![
            "thermald.service".to_owned(),
            "tuned-ppd.service".to_owned(),
        ];
        assert_eq!(suspect(Knob::CpuLimits, &active), "thermald.service");
        assert_eq!(suspect(Knob::ThermalProfile, &active), "tuned-ppd.service");
        assert_eq!(suspect(Knob::GpuPowerLimit, &active), "firmware");
    }
}
