//! Hardware control: profiles, experiments with a dead-man's switch, the thermal watchdog,
//! reconciliation of external changes, the learned firmware ceiling and boot restore.
//!
//! One async lock serializes every control operation. Authorization happens before taking it,
//! because polkit may wait for a password while the watchdog must keep running. Restoring
//! values ufo itself changed (rollback, watchdog, suspend, shutdown, crash recovery) is always
//! allowed; observe-only mode only refuses new changes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::hash::{BuildHasher, RandomState};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ufo_core::boot::{self, BOOT_STABILIZATION, BootDecision, BootSentinel, decide_boot_restore};
use ufo_core::capabilities::Capabilities;
use ufo_core::cooling::{FanCurve, FanDriver};
use ufo_core::dbus::{
    ActiveProfileDto, ExperimentDto, FanEstimateDto, LimitsDto, ProfileDto, ProfileSpecDto,
    WattRangeDto,
};
use ufo_core::experiment::{
    Experiment, ExperimentId, PersistedExperiment, RecoveryAction, RollbackReason, recovery_action,
};
use ufo_core::fan_curve::{FanLearner, FanScale};
use ufo_core::power::{CpuPowerLimits, PowerSource, power_matches};
use ufo_core::profile::{FactoryEnvelope, Profile, ProfileName, ProfileSpec};
use ufo_core::reconcile::{Knob, ReconcileConfig, ReconcileDecision, Reconciler};
use ufo_core::safety::{SafetyPolicy, ValidationContext};
use ufo_core::thermal::{FanBoostSetting, FanId, FanInfo, ThermalProfile};
use ufo_core::units::FanBoost;
use ufo_core::watchdog::{
    Sensor, ThermalReading, ThermalWatchdog, TripReason, WatchdogConfig, WatchdogTrip,
};
use ufo_telemetry::EventKind;

use crate::actor::HardwareSnapshot;
use crate::dbus::{ManagerIface, UfoError};
use crate::persist::{
    self, Baseline, DaemonSettings, FirmwareCeilings, LastMode, LastModeRecord, StateFiles,
};
use crate::profiles::{ProfileStore, is_reserved_name};
use crate::ratelimit::RateLimiter;
use crate::service::Inner;
use crate::transaction::KnobSnapshot;

#[derive(Debug, Clone)]
pub struct ControlConfig {
    pub policy: SafetyPolicy,
    /// `/proc/sys/kernel/random/boot_id` of the running boot.
    pub boot_id: String,
    pub bios_version: Option<String>,
    /// Machine model, which selects a reference fan curve.
    pub model: Option<String>,
    pub files: StateFiles,
    /// Wait after a platform-profile change, which the EC may follow by reprogramming limits.
    pub settle: Duration,
    /// How long a restored platform profile is held at startup and login.
    pub startup_hold: Duration,
}

/// Settings ufo applied and keeps reconciling.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Active {
    pub name: Option<ProfileName>,
    pub spec: ProfileSpec,
}

/// A fan following its curve.
#[derive(Debug, Default)]
struct Driven {
    driver: FanDriver,
    written: Option<(FanBoost, Instant)>,
}

struct Running {
    experiment: Experiment<KnobSnapshot>,
    /// Unique bus name of the caller that started it; it may confirm without polkit.
    owner: Option<String>,
    profile: Option<ProfileName>,
    spec: ProfileSpec,
    previous: Option<Active>,
    deadline_ms: i64,
}

/// Control state shown in `State`, copied out of the lock so reading it never waits.
#[derive(Debug, Clone, Default)]
pub(crate) struct ControlView {
    pub active: Option<ActiveProfileDto>,
    pub experiment: Option<ExperimentDto>,
    pub watchdog_armed: bool,
    pub cooldown_until: Option<Instant>,
    pub contended: Vec<String>,
}

pub(crate) struct Control {
    policy: SafetyPolicy,
    boot_id: String,
    bios_key: String,
    files: StateFiles,
    settle: Duration,
    startup_hold: Duration,
    settings: DaemonSettings,
    profiles: ProfileStore,
    active: Option<Active>,
    /// The active mode came back at startup and the user has not chosen another since.
    restored: bool,
    experiment: Option<Running>,
    watchdog: ThermalWatchdog,
    reconciler: Reconciler,
    last_reconcile: Option<Instant>,
    last_power_source: Option<PowerSource>,
    ceilings: FirmwareCeilings,
    baseline: Option<KnobSnapshot>,
    /// Where turning G-Mode off goes, until the user chooses something else.
    gmode_return: Option<Active>,
    fan_learner: FanLearner,
    fans: Vec<FanInfo>,
    /// Curves the user changed; the other fans have the default one.
    curves: Vec<FanCurve>,
    /// Read at startup and taken once the scales are known.
    loaded_curves: cooling::LoadedCurves,
    /// Where 100 % lies for each fan.
    scales: BTreeMap<FanId, FanScale>,
    drivers: BTreeMap<FanId, Driven>,
    /// The note for `ufod --release-fans` is on disk.
    hold_noted: bool,
    rate: RateLimiter,
    reported_contended: BTreeSet<Knob>,
    /// End of the watchdog cooldown, for display; the watchdog itself enforces it.
    cooldown_until: Option<Instant>,
}

impl Control {
    pub(crate) fn new(config: ControlConfig) -> anyhow::Result<Self> {
        let profiles = ProfileStore::load(&config.files.profiles())?;
        let ceilings = persist::read_json(&config.files.firmware_ceilings())
            .unwrap_or_else(|error| {
                tracing::warn!("learned firmware ceilings ignored: {error:#}");
                None
            })
            .unwrap_or_default();
        let settings = persist::read_json(&config.files.settings())
            .unwrap_or_else(|error| {
                tracing::warn!("daemon settings ignored, using the defaults: {error:#}");
                None
            })
            .unwrap_or_default();
        let fan_measurements = persist::read_json(&config.files.fan_measurements())
            .unwrap_or_else(|error| {
                tracing::warn!("fan measurements ignored: {error:#}");
                None
            })
            .unwrap_or_default();
        let watchdog = ThermalWatchdog::new(WatchdogConfig::from_policy(
            &config.policy.watchdog,
            true,
            true,
        ));
        Ok(Self {
            reconciler: Reconciler::new(ReconcileConfig::from(&config.policy.reconcile)),
            policy: config.policy,
            boot_id: config.boot_id,
            bios_key: config.bios_version.unwrap_or_else(|| "unknown".to_owned()),
            fans: Vec::new(),
            curves: Vec::new(),
            loaded_curves: cooling::load_curves(&config.files.cooling_curves()),
            scales: BTreeMap::new(),
            drivers: BTreeMap::new(),
            hold_noted: config.files.fan_hold().exists(),
            files: config.files,
            settle: config.settle,
            startup_hold: config.startup_hold,
            settings,
            profiles,
            active: None,
            restored: false,
            experiment: None,
            watchdog,
            last_reconcile: None,
            last_power_source: None,
            ceilings,
            baseline: None,
            gmode_return: None,
            fan_learner: FanLearner::new(config.model.as_deref(), fan_measurements),
            rate: RateLimiter::default(),
            reported_contended: BTreeSet::new(),
            cooldown_until: None,
        })
    }

    pub(crate) fn settings(&self) -> DaemonSettings {
        self.settings
    }

    /// Settings being enforced: the experiment's while one runs, otherwise the active ones.
    fn desired(&self) -> Option<&ProfileSpec> {
        self.experiment
            .as_ref()
            .map(|r| &r.spec)
            .or(self.active.as_ref().map(|a| &a.spec))
    }

    /// The watchdog guards experiments and custom settings; firmware profiles protect
    /// themselves.
    fn sync_watchdog(&mut self) {
        let custom =
            self.experiment.is_some() || self.desired().is_some_and(|s| !s.is_firmware_only());
        if custom {
            self.watchdog.arm();
        } else {
            self.watchdog.disarm();
        }
    }

    /// What the firmware itself programs: the learned ceiling (or the boot baseline), the
    /// driver's default GPU limit and the turbo state found at boot.
    fn factory(&self, caps: &Capabilities) -> FactoryEnvelope {
        let baseline = self.baseline.as_ref();
        FactoryEnvelope {
            cpu_limits: self.ceiling().or(baseline.and_then(|b| b.cpu_limits)),
            gpu_power_limit: caps.gpu.as_ref().and_then(|g| g.default_power_limit),
            turbo: baseline.and_then(|b| b.turbo),
        }
    }

    fn ceiling(&self) -> Option<CpuPowerLimits> {
        self.ceilings.by_bios.get(&self.bios_key).copied()
    }

    /// Raises the learned ceiling to the firmware-programmed limits. Returns true when it grew.
    fn learn_ceiling(&mut self, observed: CpuPowerLimits) -> bool {
        let learned = match self.ceiling() {
            None => Some(observed),
            Some(current) => CpuPowerLimits::new(
                current.pl1().max(observed.pl1()),
                current.pl2().max(observed.pl2()),
            )
            .ok()
            .filter(|grown| *grown != current),
        };
        match learned {
            Some(ceiling) => {
                self.ceilings.by_bios.insert(self.bios_key.clone(), ceiling);
                if let Err(error) =
                    persist::write_json(&self.files.firmware_ceilings(), &self.ceilings)
                {
                    tracing::warn!("learned firmware ceiling not saved: {error:#}");
                }
                tracing::info!(
                    "firmware power ceiling for BIOS {}: {ceiling}",
                    self.bios_key
                );
                true
            }
            None => false,
        }
    }

    fn validate(&self, spec: &ProfileSpec, caps: &Capabilities) -> Result<ProfileSpec, UfoError> {
        let ctx = ValidationContext {
            capabilities: caps,
            firmware_ceiling: self.ceiling(),
        };
        self.policy
            .validate_spec(spec, &ctx)
            .map(|v| v.into_inner())
            .map_err(|e| UfoError::SafetyViolation(e.to_string()))
    }

    /// Firmware values for the knobs the current settings change and `next` leaves alone.
    fn cleanup_for(&self, next: &ProfileSpec) -> Option<KnobSnapshot> {
        let old = &self.active.as_ref()?.spec;
        let baseline = self.baseline.as_ref()?;
        let changed_fans: Vec<_> = old
            .fan_boost
            .iter()
            .filter(|f| !next.fan_boost.iter().any(|n| n.fan == f.fan))
            .map(|f| f.fan)
            .collect();
        let staying_custom = next.thermal_profile == Some(ThermalProfile::Custom);
        // Back at the profile of the baseline, its boosts are right for every fan, including the
        // ones a previous request already released.
        let back_to_baseline = old.thermal_profile == Some(ThermalProfile::Custom)
            && !staying_custom
            && next.thermal_profile.or(baseline.thermal_profile) == baseline.thermal_profile;
        let cleanup = KnobSnapshot {
            thermal_profile: baseline
                .thermal_profile
                .filter(|_| old.thermal_profile.is_some() && next.thermal_profile.is_none()),
            cpu_limits: baseline
                .cpu_limits
                .filter(|_| old.cpu_limits.is_some() && next.cpu_limits.is_none()),
            turbo: baseline
                .turbo
                .filter(|_| old.turbo.is_some() && next.turbo.is_none()),
            fan_boost: baseline
                .fan_boost
                .iter()
                .filter(|f| back_to_baseline || changed_fans.contains(&f.fan))
                .map(|f| FanBoostSetting {
                    fan: f.fan,
                    // The baseline boost belongs to the firmware profile of the boot (100, full
                    // speed, in G-Mode). Staying in `custom`, no boost is the automatic curve.
                    boost: if staying_custom {
                        self.policy.fans.custom_min_boost
                    } else {
                        f.boost
                    },
                })
                .collect(),
            gpu_power_limit: baseline
                .gpu_power_limit
                .filter(|_| old.gpu.power_limit.is_some() && next.gpu.power_limit.is_none()),
            reset_gpu_clocks: old.gpu.locked_clocks.is_some() && next.gpu.locked_clocks.is_none(),
        };
        (cleanup != KnobSnapshot::default()).then_some(cleanup)
    }

    /// The knobs a rollback must cover: `next` plus the GPU knobs the cleanup resets.
    fn capture_scope(&self, next: &ProfileSpec) -> ProfileSpec {
        let mut scope = next.clone();
        if let Some(old) = self.active.as_ref() {
            scope.gpu.power_limit = scope.gpu.power_limit.or(old.spec.gpu.power_limit);
            scope.gpu.locked_clocks = scope.gpu.locked_clocks.or(old.spec.gpu.locked_clocks);
        }
        scope
    }

    fn view(&self) -> ControlView {
        let active = self.active.as_ref().map(|a| ActiveProfileDto {
            name: a.name.as_ref().map(ToString::to_string).unwrap_or_default(),
            custom: !a.spec.is_firmware_only(),
            spec: ProfileSpecDto::from(&a.spec),
        });
        ControlView {
            active,
            experiment: self.experiment.as_ref().map(|r| ExperimentDto {
                id: r.experiment.id().to_string(),
                deadline_ms: r.deadline_ms,
                profile: r.profile.as_ref().map(ToString::to_string),
                spec: ProfileSpecDto::from(&r.spec),
            }),
            watchdog_armed: self.watchdog.is_armed(),
            cooldown_until: self.cooldown_until.filter(|until| *until > Instant::now()),
            contended: self
                .reconciler
                .contended_knobs()
                .iter()
                .map(ToString::to_string)
                .collect(),
        }
    }

    /// Records the active settings as the last mode. Called after every choice of the user and
    /// whenever the settings are dropped, never for changes made by other programs.
    fn store_last_mode(&mut self) {
        self.restored = false;
        self.gmode_return = None;
        let path = self.files.last_mode();
        let mode = self.active.as_ref().map(|active| match &active.name {
            Some(profile) => LastMode::Profile {
                profile: profile.clone(),
            },
            None => LastMode::Manual {
                manual: active.spec.clone(),
            },
        });
        let result = match mode {
            Some(mode) => {
                let boot_id = Some(self.boot_id.clone());
                persist::write_json(&path, &LastModeRecord { mode, boot_id })
            }
            None => persist::remove(&path),
        };
        if let Err(error) = result {
            tracing::warn!("last mode not saved: {error:#}");
        }
    }
}

fn new_experiment_id() -> ExperimentId {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    ExperimentId::new(RandomState::new().hash_one(nanos))
}

fn wall_clock_ms(after: Duration) -> i64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from((now + after).as_millis()).unwrap_or(i64::MAX)
}

/// Short human description of a spec, for events and logs.
pub(crate) fn describe(spec: &ProfileSpec) -> String {
    let mut parts = Vec::new();
    if let Some(profile) = spec.thermal_profile {
        parts.push(format!("profile {profile}"));
    }
    if let Some(limits) = spec.cpu_limits {
        parts.push(format!("PL1 {} / PL2 {}", limits.pl1(), limits.pl2()));
    }
    if let Some(turbo) = spec.turbo {
        parts.push(format!("turbo {}", if turbo { "on" } else { "off" }));
    }
    for fan in &spec.fan_boost {
        parts.push(format!("fan {} boost {}", fan.fan, fan.boost));
    }
    if let Some(limit) = spec.gpu.power_limit {
        parts.push(format!("GPU {limit}"));
    }
    if let Some(range) = spec.gpu.locked_clocks {
        parts.push(format!("GPU clocks {range}"));
    }
    if parts.is_empty() {
        "no changes".to_owned()
    } else {
        parts.join(", ")
    }
}

fn hardware_error(error: anyhow::Error) -> UfoError {
    UfoError::Hardware(format!("{error:#}"))
}

fn profile_name(name: &str) -> Result<ProfileName, UfoError> {
    ProfileName::new(name).map_err(|e| UfoError::InvalidArgs(e.to_string()))
}

mod cooling;
mod ops;
mod startup;
mod supervise;

pub use cooling::release_fans;

fn merge(into: &mut ProfileSpec, fix: &ProfileSpec) {
    into.thermal_profile = into.thermal_profile.or(fix.thermal_profile);
    into.cpu_limits = into.cpu_limits.or(fix.cpu_limits);
    into.turbo = into.turbo.or(fix.turbo);
    into.gpu.power_limit = into.gpu.power_limit.or(fix.gpu.power_limit);
    into.gpu.locked_clocks = into.gpu.locked_clocks.or(fix.gpu.locked_clocks);
    into.fan_boost.extend(fix.fan_boost.iter().copied());
}

impl Inner {
    fn ensure_control_allowed(&self) -> Result<(), UfoError> {
        let reasons = self.status().observe_only_reasons();
        if reasons.is_empty() {
            Ok(())
        } else {
            Err(UfoError::ObserveOnly(reasons.join("; ")))
        }
    }

    fn admit(&self, ctl: &mut Control) -> Result<(), UfoError> {
        self.ensure_control_allowed()?;
        if !ctl.rate.try_acquire(Instant::now()) {
            return Err(UfoError::Busy(
                "too many requests; try again in a few seconds".to_owned(),
            ));
        }
        Ok(())
    }

    fn update_view(&self, ctl: &Control) {
        *self.view_mut() = ctl.view();
    }

    async fn capabilities_or_error(&self) -> Result<Capabilities, UfoError> {
        self.hardware.capabilities().await.map_err(hardware_error)
    }

    /// Applies `spec` with rollback to `snapshot`, then returns the knobs the previous settings
    /// changed and `spec` leaves alone to their firmware values (best effort).
    async fn transition(
        &self,
        ctl: &Control,
        spec: &ProfileSpec,
        snapshot: KnobSnapshot,
    ) -> Result<(), UfoError> {
        let notes = self
            .hardware
            .apply(spec.clone(), snapshot, ctl.settle)
            .await
            .map_err(hardware_error)?
            .map_err(|e| UfoError::Hardware(e.to_string()))?;
        for note in notes {
            tracing::info!("{note}");
        }
        if let Some(cleanup) = ctl.cleanup_for(spec) {
            match self.hardware.restore(cleanup, ctl.settle).await {
                Ok(failures) => {
                    for failure in failures {
                        tracing::warn!("firmware value not restored: {failure}");
                    }
                }
                Err(error) => tracing::warn!("firmware values not restored: {error:#}"),
            }
        }
        Ok(())
    }

    async fn apply_profile_locked(
        &self,
        ctl: &mut Control,
        name: &ProfileName,
    ) -> Result<(), UfoError> {
        if ctl.experiment.is_some() {
            return Err(UfoError::Busy(
                "an experiment is running; confirm or revert it first".to_owned(),
            ));
        }
        let caps = self.capabilities_or_error().await?;
        let (profile, _) = ctl
            .profiles
            .get(name, &caps)
            .ok_or_else(|| UfoError::NotFound(format!("no profile named {name}")))?;
        if profile.status() == ufo_core::profile::ProfileStatus::Draft {
            return Err(UfoError::Unsupported(format!(
                "{name} has never been confirmed; try it with TryProfile first"
            )));
        }
        let spec = ctl.validate(&profile.spec, &caps)?;
        if !spec.is_firmware_only() && ctl.watchdog.in_cooldown(Instant::now()) {
            return Err(UfoError::Busy(
                "the thermal watchdog tripped recently; custom settings are paused".to_owned(),
            ));
        }
        let snapshot = self
            .hardware
            .capture(ctl.capture_scope(&spec))
            .await
            .map_err(hardware_error)?;
        self.transition(ctl, &spec, snapshot).await?;
        ctl.active = Some(Active {
            name: Some(name.clone()),
            spec: spec.clone(),
        });
        ctl.store_last_mode();
        ctl.reconciler.reset();
        ctl.reported_contended.clear();
        ctl.sync_watchdog();
        self.update_view(ctl);
        self.record_event(
            EventKind::ProfileApplied,
            format!("{name}: {}", describe(&spec)),
        )
        .await;
        Ok(())
    }

    /// Applies validated settings that belong to no profile.
    async fn apply_manual_locked(
        &self,
        ctl: &mut Control,
        spec: ProfileSpec,
    ) -> Result<(), UfoError> {
        let snapshot = self
            .hardware
            .capture(ctl.capture_scope(&spec))
            .await
            .map_err(hardware_error)?;
        self.transition(ctl, &spec, snapshot).await?;
        let detail = format!("manual settings: {}", describe(&spec));
        ctl.active = Some(Active { name: None, spec });
        ctl.store_last_mode();
        ctl.reconciler.reset();
        ctl.reported_contended.clear();
        ctl.sync_watchdog();
        self.update_view(ctl);
        self.record_event(EventKind::ProfileApplied, detail).await;
        Ok(())
    }

    async fn start_experiment_locked(
        &self,
        ctl: &mut Control,
        spec: ProfileSpec,
        profile: Option<ProfileName>,
        timeout_s: u32,
        owner: Option<String>,
    ) -> Result<ExperimentId, UfoError> {
        if ctl.experiment.is_some() {
            return Err(UfoError::Busy(
                "an experiment is already running".to_owned(),
            ));
        }
        // Its snapshot holds the original values; a new experiment would overwrite it.
        if ctl.files.experiment().exists() {
            return Err(UfoError::Busy(
                "an earlier experiment was not fully rolled back; restore the firmware defaults \
                 first"
                    .to_owned(),
            ));
        }
        let now = Instant::now();
        if ctl.watchdog.in_cooldown(now) {
            return Err(UfoError::Busy(
                "the thermal watchdog tripped recently; experiments are paused".to_owned(),
            ));
        }
        let caps = self.capabilities_or_error().await?;
        let spec = ctl.validate(&spec, &caps)?;
        let timeout = ctl
            .policy
            .experiment
            .timeout((timeout_s > 0).then_some(timeout_s))
            .map_err(|e| UfoError::SafetyViolation(e.to_string()))?;

        let snapshot = self
            .hardware
            .capture(ctl.capture_scope(&spec))
            .await
            .map_err(hardware_error)?;
        let id = new_experiment_id();
        // Written before touching the hardware, so a crash at any later point rolls back.
        persist::write_json(
            &ctl.files.experiment(),
            &PersistedExperiment {
                id,
                boot_id: ctl.boot_id.clone(),
                snapshot: snapshot.clone(),
            },
        )
        .map_err(|e| UfoError::Internal(format!("{e:#}")))?;
        if let Err(error) = self.transition(ctl, &spec, snapshot.clone()).await {
            if let Err(e) = persist::remove(&ctl.files.experiment()) {
                tracing::warn!("{e:#}");
            }
            return Err(error);
        }

        let deadline_ms = wall_clock_ms(timeout);
        ctl.experiment = Some(Running {
            experiment: Experiment::start(id, snapshot, now, timeout),
            owner,
            profile: profile.clone(),
            spec: spec.clone(),
            previous: ctl.active.clone(),
            deadline_ms,
        });
        ctl.reconciler.reset();
        ctl.sync_watchdog();
        self.update_view(ctl);
        let label =
            profile.map_or_else(|| describe(&spec), |p| format!("{p}: {}", describe(&spec)));
        self.record_event(
            EventKind::ExperimentStarted,
            format!("{id} for {}s: {label}", timeout.as_secs()),
        )
        .await;
        if let Ok(emitter) = self.emitter() {
            let _ = ManagerIface::experiment_started(&emitter, &id.to_string(), deadline_ms).await;
        }
        Ok(id)
    }

    /// Rolls the running experiment back to its snapshot.
    async fn end_experiment(&self, ctl: &mut Control, reason: RollbackReason) {
        let Some(mut running) = ctl.experiment.take() else {
            return;
        };
        // Already finished when the deadline expired.
        let _ = running.experiment.abort(reason);
        let id = running.experiment.id();
        let failures = match self
            .hardware
            .restore(running.experiment.snapshot().clone(), ctl.settle)
            .await
        {
            Ok(failures) => failures.iter().map(ToString::to_string).collect(),
            Err(error) => vec![format!("{error:#}")],
        };
        ctl.active = running.previous.take();
        // NVML cannot read GPU knobs back, so the previous settings' GPU part is re-applied.
        if let Some(previous) = ctl.active.as_ref().filter(|a| !a.spec.gpu.is_empty()) {
            let gpu_only = ProfileSpec {
                gpu: previous.spec.gpu,
                ..ProfileSpec::default()
            };
            if let Ok(snapshot) = self.hardware.capture(gpu_only.clone()).await
                && let Ok(Err(error)) = self.hardware.apply(gpu_only, snapshot, ctl.settle).await
            {
                tracing::warn!("previous GPU settings not re-applied: {error}");
            }
        }
        if failures.is_empty() {
            if let Err(error) = persist::remove(&ctl.files.experiment()) {
                tracing::warn!("{error:#}");
            }
        } else {
            tracing::error!(
                "experiment {id} rollback incomplete, keeping its snapshot for recovery: {}",
                failures.join("; ")
            );
        }
        ctl.reconciler.reset();
        ctl.sync_watchdog();
        self.update_view(ctl);
        let detail = if failures.is_empty() {
            format!("{id} rolled back: {reason}")
        } else {
            format!(
                "{id} rolled back ({reason}) with failures: {}",
                failures.join("; ")
            )
        };
        self.record_event(EventKind::ExperimentEnded, detail).await;
        if let Ok(emitter) = self.emitter() {
            let _ = ManagerIface::experiment_ended(
                &emitter,
                &id.to_string(),
                "rolled_back",
                &reason.to_string(),
            )
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ufo_core::units::Watts;

    fn w(watts: f64) -> Watts {
        Watts::from_watts(watts).unwrap()
    }

    fn limits(pl1: f64, pl2: f64) -> CpuPowerLimits {
        CpuPowerLimits::new(w(pl1), w(pl2)).unwrap()
    }

    #[test]
    fn descriptions_list_the_changed_knobs() {
        let spec = ProfileSpec {
            cpu_limits: Some(limits(35.0, 45.0)),
            turbo: Some(false),
            ..ProfileSpec::default()
        };
        assert_eq!(describe(&spec), "PL1 35 W / PL2 45 W, turbo off");
        assert_eq!(describe(&ProfileSpec::default()), "no changes");
    }
}
