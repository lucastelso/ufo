//! D-Bus operations. The caller has already checked authorization, so nothing here waits for
//! polkit while holding the control lock.

use super::*;

/// How `SetManual` applied a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ManualOutcome {
    Direct,
    Experiment(ExperimentId),
    Released,
}

impl ManualOutcome {
    /// `(mode, experiment id)` as sent over D-Bus.
    pub(crate) fn to_wire(self) -> (String, String) {
        match self {
            ManualOutcome::Direct => ("direct".to_owned(), String::new()),
            ManualOutcome::Experiment(id) => ("experiment".to_owned(), id.to_string()),
            ManualOutcome::Released => ("released".to_owned(), String::new()),
        }
    }
}

impl Inner {
    pub(crate) async fn list_profiles(&self) -> Result<Vec<ProfileDto>, UfoError> {
        let caps = self.capabilities_or_error().await?;
        let ctl = self.control.lock().await;
        Ok(ctl
            .profiles
            .list(&caps)
            .iter()
            .map(|(profile, builtin)| ProfileDto::new(profile, *builtin))
            .collect())
    }

    pub(crate) async fn fan_estimates(&self) -> Result<Vec<FanEstimateDto>, UfoError> {
        let caps = self.capabilities_or_error().await?;
        let ctl = self.control.lock().await;
        Ok(caps
            .fans
            .iter()
            .filter(|fan| fan.boost_writable)
            .map(|fan| FanEstimateDto {
                fan: fan.id.channel(),
                rpm: ctl.fan_learner.estimates(fan.id, fan.max_rpm),
            })
            .collect())
    }

    pub(crate) async fn limits(&self) -> Result<LimitsDto, UfoError> {
        let caps = self.capabilities_or_error().await?;
        let ctl = self.control.lock().await;
        let policy = &ctl.policy;
        let cpu = if caps.cpu_power.is_some_and(|cpu| cpu.msr) {
            policy.cpu_bounds(ctl.ceiling()).map_err(|e| e.to_string())
        } else {
            Err("this machine has no RAPL MSR zone".to_owned())
        };
        let gpu = caps.gpu.as_ref();
        Ok(LimitsDto {
            cpu_pl1: cpu.as_ref().ok().map(|b| WattRangeDto::from(b.pl1)),
            cpu_pl2_max_w: cpu.as_ref().ok().map(|b| b.pl2_max.as_watts()),
            cpu_unavailable: cpu.err(),
            gpu_power: gpu
                .and_then(|g| policy.gpu_power_bounds(g.power_limit_range).ok())
                .map(WattRangeDto::from),
            gpu_clock_floor_mhz: policy.gpu.clock_floor_mhz.get(),
            gpu_clock_max_mhz: gpu.and_then(|g| g.max_graphics_clock).map(|c| c.get()),
            fan_min_boost: policy.fans.custom_min_boost.get(),
            fan_boost_requires_custom: policy.fans.boost_requires_custom,
            experiment_default_timeout_s: policy.experiment.default_timeout_s,
            experiment_max_timeout_s: policy.experiment.max_timeout_s,
            cpu_critical_c: policy.watchdog.cpu_critical_c.as_degrees(),
            gpu_critical_c: policy.watchdog.gpu_critical_c.as_degrees(),
        })
    }

    pub(crate) async fn apply_profile(&self, name: &str) -> Result<(), UfoError> {
        let name = profile_name(name)?;
        let mut ctl = self.control.lock().await;
        self.admit(&mut ctl)?;
        self.apply_profile_locked(&mut ctl, &name).await?;
        drop(ctl);
        self.refresh_state().await;
        Ok(())
    }

    /// G-Mode is the firmware `performance` profile; turning it off returns to the settings that
    /// were active before, or to `balanced`.
    pub(crate) async fn toggle_gmode(&self) -> Result<(), UfoError> {
        let mut ctl = self.control.lock().await;
        self.admit(&mut ctl)?;
        let current = self
            .hardware
            .capture(ProfileSpec::default())
            .await
            .map_err(hardware_error)?
            .thermal_profile;
        if current == Some(ThermalProfile::Performance) {
            self.leave_gmode(&mut ctl).await?;
        } else {
            let before = match &ctl.active {
                Some(active) if !active.spec.is_firmware_only() => Some(active.clone()),
                // The desktop slider may have moved it away from the profile ufo applied.
                _ => current.map(firmware_mode).transpose()?,
            };
            let performance = builtin_name(ThermalProfile::Performance)?;
            self.apply_profile_locked(&mut ctl, &performance).await?;
            ctl.gmode_return = before;
        }
        drop(ctl);
        self.refresh_state().await;
        Ok(())
    }

    async fn leave_gmode(&self, ctl: &mut Control) -> Result<(), UfoError> {
        if let Some(before) = ctl.gmode_return.clone() {
            let returned = match &before.name {
                Some(name) => self.apply_profile_locked(ctl, name).await,
                None => self.reapply_manual_locked(ctl, &before.spec).await,
            };
            match returned {
                // Nothing was tried yet: the same request works once the experiment ends.
                Ok(()) | Err(UfoError::Busy(_)) => return returned,
                Err(error) => {
                    tracing::warn!("settings from before G-Mode not applied: {error}");
                }
            }
        }
        let balanced = builtin_name(ThermalProfile::Balanced)?;
        self.apply_profile_locked(ctl, &balanced).await
    }

    /// Puts back manual settings the user had kept, checked again against the limits.
    async fn reapply_manual_locked(
        &self,
        ctl: &mut Control,
        spec: &ProfileSpec,
    ) -> Result<(), UfoError> {
        if ctl.experiment.is_some() {
            return Err(UfoError::Busy(
                "an experiment is running; confirm or revert it first".to_owned(),
            ));
        }
        let caps = self.capabilities_or_error().await?;
        let spec = ctl.validate(spec, &caps)?;
        self.apply_manual_locked(ctl, spec).await
    }

    pub(crate) async fn restore_firmware_defaults(&self) -> Result<(), UfoError> {
        let mut ctl = self.control.lock().await;
        self.admit(&mut ctl)?;
        if ctl.experiment.is_some() {
            self.end_experiment(&mut ctl, RollbackReason::UserRevert)
                .await;
        }
        let baseline = ctl
            .baseline
            .clone()
            .ok_or_else(|| UfoError::Unsupported("the firmware baseline is unknown".to_owned()))?;
        let failures = self
            .hardware
            .restore(baseline, ctl.settle)
            .await
            .map_err(hardware_error)?;
        if failures.is_empty()
            && let Err(error) = persist::remove(&ctl.files.experiment())
        {
            tracing::warn!("{error:#}");
        }
        ctl.active = None;
        ctl.store_last_mode();
        ctl.reconciler.reset();
        ctl.reported_contended.clear();
        ctl.sync_watchdog();
        self.update_view(&ctl);
        drop(ctl);
        let detail = if failures.is_empty() {
            "firmware defaults restored".to_owned()
        } else {
            format!(
                "firmware defaults partially restored: {}",
                failures
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        };
        self.record_event(EventKind::ProfileApplied, detail.clone())
            .await;
        self.refresh_state().await;
        if failures.is_empty() {
            Ok(())
        } else {
            Err(UfoError::Hardware(detail))
        }
    }

    /// True when `spec` goes beyond the factory values and therefore needs an experiment. Only
    /// a hint for authorization; `set_manual` decides again under the lock.
    pub(crate) async fn manual_needs_experiment(&self, spec: &ProfileSpec) -> bool {
        let Ok(caps) = self.capabilities_or_error().await else {
            return true;
        };
        let ctl = self.control.lock().await;
        !spec.within_factory(&ctl.factory(&caps))
    }

    /// Replaces the manual settings with `spec`: applied directly within the factory values,
    /// as an experiment beyond them, and released back to the firmware when empty. A running
    /// ad-hoc experiment is rolled back first, so its snapshot never mixes two requests.
    pub(crate) async fn set_manual(
        &self,
        spec: ProfileSpec,
        timeout_s: u32,
        owner: Option<String>,
        experiment_authorized: bool,
    ) -> Result<ManualOutcome, UfoError> {
        let caps = self.capabilities_or_error().await?;
        let mut ctl = self.control.lock().await;
        self.admit(&mut ctl)?;
        if let Some(running) = ctl.experiment.as_ref()
            && let Some(name) = &running.profile
        {
            return Err(UfoError::Busy(format!(
                "profile {name} is being tried; keep or revert it first"
            )));
        }
        let spec = if spec.is_empty() {
            spec
        } else {
            ctl.validate(&spec, &caps)?
        };
        let direct = spec.within_factory(&ctl.factory(&caps));
        if !direct && !experiment_authorized {
            return Err(UfoError::NotAuthorized(
                "these settings go beyond the factory values and need the experiment \
                 authorization; try again"
                    .to_owned(),
            ));
        }
        if !spec.is_empty() && !spec.is_firmware_only() && ctl.watchdog.in_cooldown(Instant::now())
        {
            return Err(UfoError::Busy(
                "the thermal watchdog tripped recently; custom settings are paused".to_owned(),
            ));
        }
        if ctl.experiment.is_some() {
            self.end_experiment(&mut ctl, RollbackReason::Replaced)
                .await;
        }
        let outcome = if spec.is_empty() {
            self.release_manual(&mut ctl).await?;
            ManualOutcome::Released
        } else if direct {
            self.apply_manual_locked(&mut ctl, spec).await?;
            ManualOutcome::Direct
        } else {
            let id = self
                .start_experiment_locked(&mut ctl, spec, None, timeout_s, owner)
                .await?;
            ManualOutcome::Experiment(id)
        };
        drop(ctl);
        self.refresh_state().await;
        Ok(outcome)
    }

    /// Returns the knobs the current settings changed to their firmware values.
    async fn release_manual(&self, ctl: &mut Control) -> Result<(), UfoError> {
        if ctl.active.is_none() {
            return Ok(());
        }
        if let Some(cleanup) = ctl.cleanup_for(&ProfileSpec::default()) {
            let failures = self
                .hardware
                .restore(cleanup, ctl.settle)
                .await
                .map_err(hardware_error)?;
            if !failures.is_empty() {
                return Err(UfoError::Hardware(format!(
                    "firmware values partially restored: {}",
                    failures
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; ")
                )));
            }
        } else if ctl.baseline.is_none() {
            return Err(UfoError::Unsupported(
                "the firmware baseline is unknown".to_owned(),
            ));
        }
        ctl.active = None;
        ctl.store_last_mode();
        ctl.reconciler.reset();
        ctl.reported_contended.clear();
        ctl.sync_watchdog();
        self.update_view(ctl);
        self.record_event(
            EventKind::ProfileApplied,
            "manual settings released to the firmware".to_owned(),
        )
        .await;
        Ok(())
    }

    pub(crate) async fn start_experiment(
        &self,
        spec: ProfileSpec,
        timeout_s: u32,
        owner: Option<String>,
    ) -> Result<String, UfoError> {
        let mut ctl = self.control.lock().await;
        self.admit(&mut ctl)?;
        let id = self
            .start_experiment_locked(&mut ctl, spec, None, timeout_s, owner)
            .await?;
        drop(ctl);
        self.refresh_state().await;
        Ok(id.to_string())
    }

    pub(crate) async fn try_profile(
        &self,
        name: &str,
        timeout_s: u32,
        owner: Option<String>,
    ) -> Result<String, UfoError> {
        let name = profile_name(name)?;
        let mut ctl = self.control.lock().await;
        self.admit(&mut ctl)?;
        let caps = self.capabilities_or_error().await?;
        let (profile, builtin) = ctl
            .profiles
            .get(&name, &caps)
            .ok_or_else(|| UfoError::NotFound(format!("no profile named {name}")))?;
        if builtin {
            return Err(UfoError::Unsupported(format!(
                "{name} is a firmware profile; apply it directly"
            )));
        }
        let id = self
            .start_experiment_locked(&mut ctl, profile.spec, Some(name), timeout_s, owner)
            .await?;
        drop(ctl);
        self.refresh_state().await;
        Ok(id.to_string())
    }

    /// `Some(owner)` of the running experiment with this id.
    pub(crate) async fn experiment_owner(&self, id: &str) -> Result<Option<String>, UfoError> {
        let id = ExperimentId::parse(id).map_err(|e| UfoError::InvalidArgs(e.to_string()))?;
        let ctl = self.control.lock().await;
        match ctl.experiment.as_ref() {
            Some(running) if running.experiment.id() == id => Ok(running.owner.clone()),
            _ => Err(UfoError::NotFound(format!("no running experiment {id}"))),
        }
    }

    pub(crate) async fn confirm_experiment(&self, id: &str) -> Result<(), UfoError> {
        let id = ExperimentId::parse(id).map_err(|e| UfoError::InvalidArgs(e.to_string()))?;
        let mut ctl = self.control.lock().await;
        let Some(running) = ctl.experiment.as_mut().filter(|r| r.experiment.id() == id) else {
            return Err(UfoError::NotFound(format!("no running experiment {id}")));
        };
        if let Err(error) = running.experiment.confirm(Instant::now()) {
            self.end_experiment(&mut ctl, RollbackReason::Timeout).await;
            drop(ctl);
            self.refresh_state().await;
            return Err(UfoError::NotFound(format!("experiment {id}: {error}")));
        }
        let Some(running) = ctl.experiment.take() else {
            return Err(UfoError::Internal("experiment vanished".to_owned()));
        };
        if let Err(error) = persist::remove(&ctl.files.experiment()) {
            tracing::warn!("{error:#}");
        }
        if let Some(name) = &running.profile {
            let caps = self.capabilities_or_error().await?;
            if let Some((mut profile, false)) = ctl.profiles.get(name, &caps) {
                profile.confirm();
                if let Err(error) = ctl.profiles.save(profile) {
                    tracing::warn!("profile {name} not marked confirmed: {error:#}");
                }
            }
        }
        ctl.active = Some(Active {
            name: running.profile.clone(),
            spec: running.spec.clone(),
        });
        ctl.store_last_mode();
        ctl.reconciler.reset();
        ctl.sync_watchdog();
        self.update_view(&ctl);
        drop(ctl);
        self.record_event(EventKind::ExperimentEnded, format!("{id} confirmed"))
            .await;
        if let Ok(emitter) = self.emitter() {
            let _ =
                ManagerIface::experiment_ended(&emitter, &id.to_string(), "confirmed", "").await;
        }
        self.refresh_state().await;
        Ok(())
    }

    /// Always allowed: reverting only restores what was there before.
    pub(crate) async fn revert_experiment(&self, id: &str) -> Result<(), UfoError> {
        let id = ExperimentId::parse(id).map_err(|e| UfoError::InvalidArgs(e.to_string()))?;
        let mut ctl = self.control.lock().await;
        if !ctl
            .experiment
            .as_ref()
            .is_some_and(|r| r.experiment.id() == id)
        {
            return Err(UfoError::NotFound(format!("no running experiment {id}")));
        }
        self.end_experiment(&mut ctl, RollbackReason::UserRevert)
            .await;
        drop(ctl);
        self.refresh_state().await;
        Ok(())
    }

    pub(crate) async fn save_profile(&self, name: &str, spec: ProfileSpec) -> Result<(), UfoError> {
        let name = profile_name(name)?;
        if is_reserved_name(&name) {
            return Err(UfoError::InvalidArgs(format!(
                "{name} is the name of a firmware profile"
            )));
        }
        let caps = self.capabilities_or_error().await?;
        let mut ctl = self.control.lock().await;
        self.admit(&mut ctl)?;
        let spec = ctl.validate(&spec, &caps)?;
        let profile = match ctl.profiles.get(&name, &caps) {
            Some((mut existing, _)) => {
                existing.update_spec(spec);
                existing
            }
            None => Profile::new(name.clone(), spec),
        };
        ctl.profiles
            .save(profile)
            .map_err(|e| UfoError::Internal(format!("{e:#}")))?;
        drop(ctl);
        tracing::info!("profile {name} saved");
        Ok(())
    }

    pub(crate) async fn delete_profile(&self, name: &str) -> Result<(), UfoError> {
        let name = profile_name(name)?;
        if is_reserved_name(&name) {
            return Err(UfoError::Unsupported(format!(
                "{name} is a built-in firmware profile"
            )));
        }
        let mut ctl = self.control.lock().await;
        self.admit(&mut ctl)?;
        let deleted = ctl
            .profiles
            .delete(&name)
            .map_err(|e| UfoError::Internal(format!("{e:#}")))?;
        if !deleted {
            return Err(UfoError::NotFound(format!("no profile named {name}")));
        }
        if let Some(active) = ctl
            .active
            .as_mut()
            .filter(|a| a.name.as_ref() == Some(&name))
        {
            active.name = None;
            ctl.store_last_mode();
        }
        self.update_view(&ctl);
        drop(ctl);
        self.refresh_state().await;
        Ok(())
    }

    pub(crate) async fn set_boot_validated(&self, name: &str, value: bool) -> Result<(), UfoError> {
        let name = profile_name(name)?;
        if is_reserved_name(&name) {
            return Err(UfoError::Unsupported(format!(
                "{name} is a firmware profile and always restorable at boot"
            )));
        }
        let caps = self.capabilities_or_error().await?;
        let mut ctl = self.control.lock().await;
        self.admit(&mut ctl)?;
        let (mut profile, _) = ctl
            .profiles
            .get(&name, &caps)
            .ok_or_else(|| UfoError::NotFound(format!("no profile named {name}")))?;
        profile
            .set_boot_validated(value)
            .map_err(|e| UfoError::Unsupported(e.to_string()))?;
        ctl.profiles
            .save(profile)
            .map_err(|e| UfoError::Internal(format!("{e:#}")))?;
        Ok(())
    }

    pub(crate) async fn remember_mode(&self) -> bool {
        self.control.lock().await.settings.remember_mode
    }

    /// The user's explicit permission to restore the last mode at boot (ADR-016).
    pub(crate) async fn set_remember_mode(&self, value: bool) -> Result<(), UfoError> {
        let mut ctl = self.control.lock().await;
        self.admit(&mut ctl)?;
        let settings = DaemonSettings {
            remember_mode: value,
            ..ctl.settings
        };
        ctl.change_settings(settings)?;
        tracing::info!("remember my mode: {}", if value { "on" } else { "off" });
        Ok(())
    }

    pub(crate) async fn set_g_key(&self, value: bool) -> Result<(), UfoError> {
        let mut ctl = self.control.lock().await;
        // Needs no `admit`: it changes nothing in the hardware.
        let settings = DaemonSettings {
            g_key: value,
            ..ctl.settings
        };
        ctl.change_settings(settings)?;
        self.g_key.set_enabled(value);
        tracing::info!("G key: {}", if value { "on" } else { "off" });
        Ok(())
    }
}

impl Control {
    fn change_settings(&mut self, settings: DaemonSettings) -> Result<(), UfoError> {
        persist::write_json(&self.files.settings(), &settings)
            .map_err(|e| UfoError::Internal(format!("{e:#}")))?;
        self.settings = settings;
        Ok(())
    }
}

fn builtin_name(profile: ThermalProfile) -> Result<ProfileName, UfoError> {
    ProfileName::new(profile.as_kernel_str()).map_err(|e| UfoError::Internal(e.to_string()))
}

fn firmware_mode(profile: ThermalProfile) -> Result<Active, UfoError> {
    Ok(Active {
        name: Some(builtin_name(profile)?),
        spec: ProfileSpec {
            thermal_profile: Some(profile),
            ..ProfileSpec::default()
        },
    })
}
