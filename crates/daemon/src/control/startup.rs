//! Startup: watchdog sensors, crash recovery of experiments, the firmware baseline of the
//! boot and boot restore (ADR-010, ADR-011).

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
                ctl.baseline = Some(baseline.snapshot);
                return;
            }
            Ok(_) => {}
            Err(error) => tracing::warn!("firmware baseline ignored: {error:#}"),
        }
        match self.hardware.capture_all().await {
            Ok(snapshot) => {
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
        let last = persist::read_json::<LastProfile>(&ctl.files.last_profile())
            .ok()
            .flatten()
            .and_then(|last| ctl.profiles.get(&last.profile, &caps))
            .map(|(profile, _)| profile);
        let sentinel_path = ctl.files.boot_sentinel();
        let sentinel = persist::read_json::<BootSentinel>(&sentinel_path)
            .ok()
            .flatten();
        let observe_only = self.ensure_control_allowed().is_err();
        match decide_boot_restore(last.as_ref(), sentinel.as_ref(), &ctl.boot_id, observe_only) {
            BootDecision::Restore(name) => {
                let sentinel = BootSentinel {
                    boot_id: ctl.boot_id.clone(),
                    profile: name.clone(),
                };
                if let Err(error) = persist::write_json(&sentinel_path, &sentinel) {
                    tracing::warn!("boot sentinel not written, skipping restore: {error:#}");
                    return;
                }
                let result = self.apply_profile_locked(ctl, &name).await;
                let detail = match &result {
                    Ok(()) => format!("restored {name}"),
                    Err(error) => format!("{name} not restored: {error}"),
                };
                self.record_event(EventKind::BootRestore, detail).await;
                if result.is_err() {
                    let _ = persist::remove(&sentinel_path);
                    return;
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
            }
            BootDecision::SkipPreviousBootFailed(name) => {
                let _ = persist::remove(&sentinel_path);
                // Without this, the next boot would try the same profile again.
                ctl.remember_last_profile(None);
                self.record_event(
                    EventKind::BootRestore,
                    format!(
                        "{name} not restored: the previous boot ended within {}s of restoring it",
                        BOOT_STABILIZATION.as_secs()
                    ),
                )
                .await;
            }
            BootDecision::SkipNotBootValidated(name) => {
                self.record_event(
                    EventKind::BootRestore,
                    format!("{name} not restored: it is not validated for boot"),
                )
                .await;
            }
            BootDecision::SkipNoProfile | BootDecision::SkipObserveOnly => {}
        }
    }
}
