//! Startup: watchdog sensors, crash recovery of experiments, the firmware baseline of the
//! boot and boot restore (ADR-010, ADR-011, ADR-016).

use std::path::PathBuf;

use super::*;

impl Inner {
    /// Startup: watchdog sensors, crash recovery, firmware baseline and boot restore.
    pub(crate) async fn initialize_control(&self) {
        let snapshot = self.hardware.snapshot().await.ok();
        let mut ctl = self.control.lock().await;
        let (cpu, gpu) = snapshot.as_ref().map_or((false, false), |s| {
            (s.cpu_temperature.is_some(), s.gpu_temperature.is_some())
        });
        if !cpu {
            tracing::warn!("no CPU temperature: the thermal watchdog cannot guard the CPU");
        }
        ctl.watchdog =
            ThermalWatchdog::new(WatchdogConfig::from_policy(&ctl.policy.watchdog, cpu, gpu));

        match self.hardware.capabilities().await {
            Ok(caps) => ctl.fans = caps.fans,
            Err(error) => tracing::warn!("no fans to drive: {error:#}"),
        }
        ctl.refresh_scales();
        let loaded = std::mem::take(&mut ctl.loaded_curves);
        ctl.adopt_curves(loaded);

        self.recover_experiment(&mut ctl).await;
        self.load_baseline(&mut ctl).await;
        if let Some(limits) = ctl.baseline.as_ref().and_then(|b| b.cpu_limits) {
            ctl.learn_ceiling(limits);
        }
        self.boot_restore(&mut ctl).await;
        self.update_view(&ctl);
    }

    async fn recover_experiment(&self, ctl: &mut Control) {
        let path = ctl.files.experiment();
        let persisted: PersistedExperiment<KnobSnapshot> = match persist::read_json(&path) {
            Ok(Some(persisted)) => persisted,
            Ok(None) => return,
            Err(error) => {
                tracing::error!("unreadable experiment snapshot left in place: {error:#}");
                return;
            }
        };
        let id = persisted.id;
        match recovery_action(&persisted.boot_id, &ctl.boot_id) {
            RecoveryAction::DiscardStale => {
                if let Err(error) = persist::remove(&path) {
                    tracing::warn!("{error:#}");
                }
                self.record_event(
                    EventKind::ExperimentEnded,
                    format!(
                        "{id} discarded: the machine rebooted, so the firmware already reset it"
                    ),
                )
                .await;
            }
            RecoveryAction::RollbackToSnapshot => {
                let failures = self
                    .hardware
                    .restore(persisted.snapshot, ctl.settle)
                    .await
                    .unwrap_or_else(|error| {
                        vec![crate::transaction::StepFailure {
                            knob: Knob::ThermalProfile,
                            error: ufo_core::hal::HalError::Io {
                                source_name: "hardware thread".to_owned(),
                                message: format!("{error:#}"),
                            },
                        }]
                    });
                if failures.is_empty() {
                    if let Err(error) = persist::remove(&path) {
                        tracing::warn!("{error:#}");
                    }
                    self.record_event(
                        EventKind::ExperimentEnded,
                        format!("{id} rolled back: {}", RollbackReason::DaemonRestart),
                    )
                    .await;
                } else {
                    let mut detail = String::new();
                    for failure in &failures {
                        let _ = write!(detail, "{failure}; ");
                    }
                    tracing::error!("experiment {id} could not be rolled back yet: {detail}");
                }
            }
        }
    }

    async fn load_baseline(&self, ctl: &mut Control) {
        let path = ctl.files.baseline();
        match persist::read_json::<Baseline>(&path) {
            Ok(Some(baseline)) if baseline.boot_id == ctl.boot_id => {
                ctl.baseline = Some(without_custom(baseline.snapshot));
                return;
            }
            Ok(_) => {}
            Err(error) => tracing::warn!("firmware baseline ignored: {error:#}"),
        }
        match self.hardware.capture_all().await {
            Ok(snapshot) => {
                let snapshot = without_custom(snapshot);
                let record = Baseline {
                    boot_id: ctl.boot_id.clone(),
                    snapshot: snapshot.clone(),
                };
                if let Err(error) = persist::write_json(&path, &record) {
                    tracing::warn!("firmware baseline not saved: {error:#}");
                }
                ctl.baseline = Some(snapshot);
            }
            Err(error) => tracing::warn!("firmware baseline not captured: {error:#}"),
        }
    }

    async fn boot_restore(&self, ctl: &mut Control) {
        let caps = match self.hardware.capabilities().await {
            Ok(caps) => caps,
            Err(error) => {
                tracing::warn!("boot restore skipped: {error:#}");
                return;
            }
        };
        let record =
            persist::read_json::<LastModeRecord>(&ctl.files.last_mode()).unwrap_or_else(|error| {
                tracing::warn!("last mode ignored: {error:#}");
                None
            });
        let in_force = record
            .as_ref()
            .is_some_and(|r| r.boot_id.as_deref() == Some(ctl.boot_id.as_str()));
        let mode = record.map(|r| r.mode);
        let profile = match &mode {
            Some(LastMode::Profile { profile }) => {
                ctl.profiles.get(profile, &caps).map(|(profile, _)| profile)
            }
            _ => None,
        };
        let last = match &mode {
            Some(LastMode::Profile { .. }) => profile.as_ref().map(boot::LastMode::Profile),
            Some(LastMode::Manual { .. }) => Some(boot::LastMode::Manual),
            None => None,
        };
        let sentinel_path = ctl.files.boot_sentinel();
        let sentinel = persist::read_json::<BootSentinel>(&sentinel_path)
            .ok()
            .flatten();
        let observe_only = self.ensure_control_allowed().is_err();
        let decision = decide_boot_restore(
            last,
            ctl.settings.remember_mode,
            sentinel.as_ref(),
            &ctl.boot_id,
            in_force,
            observe_only,
        );
        match decision {
            BootDecision::Restore => {
                let Some(mode) = mode else { return };
                if self.restore_mode(ctl, mode, sentinel_path, &caps).await {
                    // Applying reset the reconciler, so the hold starts only now.
                    ctl.restored = true;
                    let until = Instant::now() + ctl.startup_hold;
                    ctl.reconciler.hold_profile_until(until);
                }
            }
            BootDecision::Resume => {
                let Some(mode) = mode else { return };
                if !self.restore_mode(ctl, mode, sentinel_path, &caps).await {
                    self.release_after_restart(ctl).await;
                }
            }
            BootDecision::Release => self.release_after_restart(ctl).await,
            BootDecision::SkipPreviousBootFailed(name) => {
                let _ = persist::remove(&sentinel_path);
                // Without this, the next boot would try the same mode again.
                ctl.store_last_mode();
                self.record_event(
                    EventKind::BootRestore,
                    format!(
                        "{} not restored: the previous boot ended within {}s of restoring it",
                        mode_label(name.as_ref()),
                        BOOT_STABILIZATION.as_secs()
                    ),
                )
                .await;
            }
            BootDecision::SkipNotAllowed => {
                let detail = match &mode {
                    Some(LastMode::Profile { profile }) => {
                        format!("{profile} not restored: it is not validated for boot")
                    }
                    _ => "manual settings not restored: \"remember my mode\" is off".to_owned(),
                };
                self.record_event(EventKind::BootRestore, detail).await;
            }
            BootDecision::SkipNoMode | BootDecision::SkipObserveOnly => {}
        }
    }

    async fn restore_mode(
        &self,
        ctl: &mut Control,
        mode: LastMode,
        sentinel_path: PathBuf,
        caps: &Capabilities,
    ) -> bool {
        let name = match &mode {
            LastMode::Profile { profile } => Some(profile.clone()),
            LastMode::Manual { .. } => None,
        };
        let label = mode_label(name.as_ref());
        let sentinel = BootSentinel {
            boot_id: ctl.boot_id.clone(),
            profile: name,
        };
        if let Err(error) = persist::write_json(&sentinel_path, &sentinel) {
            tracing::warn!("boot sentinel not written, skipping restore: {error:#}");
            return false;
        }
        let result = match mode {
            LastMode::Profile { profile } => self.apply_profile_locked(ctl, &profile).await,
            LastMode::Manual { manual } => match ctl.validate(&manual, caps) {
                Ok(spec) => self.apply_manual_locked(ctl, spec).await,
                Err(error) => Err(error),
            },
        };
        let detail = match &result {
            Ok(()) => format!("restored {label}"),
            Err(error) => format!("{label} not restored: {error}"),
        };
        self.record_event(EventKind::BootRestore, detail).await;
        if result.is_err() {
            let _ = persist::remove(&sentinel_path);
            return false;
        }
        let boot_id = ctl.boot_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(BOOT_STABILIZATION).await;
            let current = persist::read_json::<BootSentinel>(&sentinel_path)
                .ok()
                .flatten();
            if current.is_some_and(|s| s.boot_id == boot_id) {
                let _ = persist::remove(&sentinel_path);
                tracing::info!("boot restore considered stable");
            }
        });
        true
    }

    /// The settings of the previous ufod are still programmed but cannot be taken up again.
    async fn release_after_restart(&self, ctl: &mut Control) {
        let Some(baseline) = ctl.baseline.clone() else {
            return;
        };
        match self.hardware.restore(baseline, ctl.settle).await {
            Ok(failures) => {
                for failure in failures {
                    tracing::warn!("firmware value not restored: {failure}");
                }
            }
            Err(error) => tracing::warn!("firmware values not restored: {error:#}"),
        }
        ctl.store_last_mode();
        self.record_event(
            EventKind::ProfileApplied,
            "firmware values restored: the settings from before the restart of ufod are gone"
                .to_owned(),
        )
        .await;
    }
}

/// `custom` is never the firmware's own choice: some program, perhaps an earlier ufod, left it
/// there. Going back to it would leave the fans to nobody.
fn without_custom(mut snapshot: KnobSnapshot) -> KnobSnapshot {
    if snapshot.thermal_profile == Some(ThermalProfile::Custom) {
        snapshot.thermal_profile = Some(ThermalProfile::Balanced);
        snapshot.fan_boost.clear();
    }
    snapshot
}

fn mode_label(profile: Option<&ProfileName>) -> String {
    profile.map_or_else(|| "manual settings".to_owned(), ToString::to_string)
}
