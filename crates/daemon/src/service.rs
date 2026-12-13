//! The daemon service: wires the hardware actor, telemetry, control and the D-Bus interfaces,
//! and runs the periodic tasks.

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use tokio::time::{MissedTickBehavior, interval, interval_at};
use ufo_core::dbus::{OBJECT_PATH, StateDto, WatchdogDto};
use ufo_telemetry::{Event, EventKind, MaintenanceReport, Telemetry, Timestamp};
use zbus::Connection;
use zbus::object_server::SignalEmitter;

use crate::actor::{HardwareHandle, HardwareSnapshot};
use crate::agents::AgentDetector;
use crate::authz::Authorizer;
use crate::control::{Control, ControlConfig, ControlView};
use crate::dbus::{ManagerIface, TelemetryIface};
use crate::gkey::GKeyState;
use crate::notify;
use crate::sampling::{sample_dto, to_sample};
use crate::status::Status;

#[derive(Debug, Clone, Copy)]
pub struct DaemonConfig {
    pub sample_interval: Duration,
    pub flush_interval: Duration,
    pub maintenance_interval: Duration,
    pub agent_interval: Duration,
    pub max_query_points: usize,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            sample_interval: Duration::from_secs(1),
            flush_interval: Duration::from_secs(10),
            maintenance_interval: Duration::from_secs(60),
            agent_interval: Duration::from_secs(30),
            // A day of raw samples for one metric is 86 400 points.
            max_query_points: 20_000,
        }
    }
}

/// Everything the daemon is built from.
pub struct Services {
    pub hardware: HardwareHandle,
    pub telemetry: Telemetry,
    pub detector: AgentDetector,
    pub authorizer: Authorizer,
    pub status: Status,
    pub control: ControlConfig,
}

pub(crate) struct Inner {
    pub(crate) hardware: HardwareHandle,
    pub(crate) config: DaemonConfig,
    pub(crate) authorizer: Authorizer,
    pub(crate) control: tokio::sync::Mutex<Control>,
    pub(crate) g_key: GKeyState,
    telemetry: Arc<Mutex<Telemetry>>,
    status: RwLock<Status>,
    view: Mutex<ControlView>,
    detector: AgentDetector,
    connection: Connection,
    last_state: Mutex<Option<StateDto>>,
    last_sample: Mutex<Option<Instant>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inner {
    pub(crate) fn telemetry(&self) -> MutexGuard<'_, Telemetry> {
        lock(&self.telemetry)
    }

    pub(crate) fn status(&self) -> RwLockReadGuard<'_, Status> {
        self.status.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn status_mut(&self) -> RwLockWriteGuard<'_, Status> {
        self.status.write().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn view_mut(&self) -> MutexGuard<'_, ControlView> {
        lock(&self.view)
    }

    pub(crate) fn state_dto(&self) -> StateDto {
        let mut state = self.status().to_dto();
        let view = lock(&self.view).clone();
        let cooldown = view
            .cooldown_until
            .map(|until| until.saturating_duration_since(Instant::now()))
            .unwrap_or_default();
        state.active_profile = view.active;
        state.experiment = view.experiment;
        state.watchdog = WatchdogDto {
            armed: view.watchdog_armed,
            cooldown_s: u32::try_from(cooldown.as_secs()).unwrap_or(u32::MAX),
        };
        state.contended = view.contended;
        state
    }

    pub(crate) fn emitter(&self) -> anyhow::Result<SignalEmitter<'static>> {
        SignalEmitter::new(&self.connection, OBJECT_PATH).context("invalid object path")
    }

    /// Emits `StateChanged` when the state differs from the last one published.
    pub(crate) async fn publish_state(&self) {
        let state = self.state_dto();
        {
            let mut last = lock(&self.last_state);
            if last.as_ref() == Some(&state) {
                return;
            }
            *last = Some(state.clone());
        }
        let result = match self.emitter() {
            Ok(emitter) => ManagerIface::state_changed(&emitter, state)
                .await
                .context("cannot emit the StateChanged signal"),
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            tracing::warn!("state not published: {error:#}");
        }
    }

    /// Re-reads the hardware so `State` shows a change right away instead of after the next
    /// sample, then publishes it.
    pub(crate) async fn refresh_state(&self) {
        match self.hardware.snapshot().await {
            Ok(snapshot) => self.status_mut().snapshot = Some(snapshot),
            Err(error) => tracing::warn!("state not refreshed: {error:#}"),
        }
        self.publish_state().await;
    }

    /// Logs the event and stores it in the telemetry database right away.
    pub(crate) async fn record_event(&self, kind: EventKind, detail: String) {
        tracing::info!("event {kind}: {detail}");
        let telemetry = Arc::clone(&self.telemetry);
        let result = tokio::task::spawn_blocking(move || {
            let ts = Timestamp::from_system_time(SystemTime::now())?;
            lock(&telemetry)
                .store_mut()
                .record_event(&Event::new(ts, kind, detail))
        })
        .await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!("event not stored: {error}"),
            Err(error) => tracing::warn!("event task failed: {error}"),
        }
    }
}

#[derive(Clone)]
pub struct Daemon {
    inner: Arc<Inner>,
}

impl Daemon {
    /// Exports the interfaces on `connection`, checks for conflicting services and runs the
    /// startup part of control (crash recovery, firmware baseline, boot restore). The caller
    /// requests the bus name afterwards, so clients never see the name before the objects
    /// exist.
    pub async fn start(
        connection: Connection,
        services: Services,
        config: DaemonConfig,
    ) -> anyhow::Result<Self> {
        let control = Control::new(services.control)?;
        let inner = Arc::new(Inner {
            hardware: services.hardware,
            config,
            authorizer: services.authorizer,
            g_key: GKeyState::new(control.settings().g_key),
            control: tokio::sync::Mutex::new(control),
            telemetry: Arc::new(Mutex::new(services.telemetry)),
            status: RwLock::new(services.status),
            view: Mutex::new(ControlView::default()),
            detector: services.detector,
            connection: connection.clone(),
            last_state: Mutex::new(None),
            last_sample: Mutex::new(None),
        });
        let server = connection.object_server();
        server
            .at(
                OBJECT_PATH,
                ManagerIface {
                    inner: Arc::clone(&inner),
                },
            )
            .await
            .context("cannot export the Manager interface")?;
        server
            .at(
                OBJECT_PATH,
                TelemetryIface {
                    inner: Arc::clone(&inner),
                },
            )
            .await
            .context("cannot export the Telemetry interface")?;
        let daemon = Self { inner };
        daemon
            .inner
            .record_event(
                EventKind::DaemonStarted,
                format!("ufod {}", env!("CARGO_PKG_VERSION")),
            )
            .await;
        daemon.refresh_agents().await;
        daemon.inner.initialize_control().await;
        daemon.inner.publish_state().await;
        Ok(daemon)
    }

    pub fn state(&self) -> StateDto {
        self.inner.state_dto()
    }

    /// Reads the hardware once, records the sample, runs the control tick (watchdog,
    /// experiment deadline, reconciliation) and emits the D-Bus signals.
    pub async fn sample_once(&self) -> anyhow::Result<()> {
        let snapshot = self.inner.hardware.snapshot().await?;
        let ts = Timestamp::from_system_time(SystemTime::now())?;
        let sample = to_sample(ts, &snapshot);
        let dto = sample_dto(&sample);
        let previous = self.inner.status_mut().snapshot.replace(snapshot.clone());
        if let Some(previous) = previous {
            self.record_observed_changes(&previous, &snapshot).await;
        }
        self.inner.telemetry().record(sample);
        *lock(&self.inner.last_sample) = Some(Instant::now());

        TelemetryIface::sample(
            &self.inner.emitter()?,
            dto.ts_ms,
            dto.values,
            &dto.profile,
            &dto.power_source,
        )
        .await
        .context("cannot emit the Sample signal")?;
        self.inner.control_tick(&snapshot).await;
        self.inner.publish_state().await;
        Ok(())
    }

    async fn record_observed_changes(&self, before: &HardwareSnapshot, after: &HardwareSnapshot) {
        if let (Some(from), Some(to)) = (before.thermal_profile, after.thermal_profile)
            && from != to
        {
            self.inner
                .record_event(EventKind::ThermalProfileChanged, format!("{from} → {to}"))
                .await;
        }
        if let (Some(from), Some(to)) = (before.power_source, after.power_source)
            && from != to
        {
            self.inner
                .record_event(EventKind::PowerSourceChanged, format!("{from} → {to}"))
                .await;
        }
    }

    /// Checks for conflicting services; an unknown answer keeps the daemon observe-only.
    pub async fn refresh_agents(&self) {
        let agents = self.inner.detector.detect().await;
        if let Err(error) = &agents {
            tracing::warn!("{error}; staying observe-only");
        }
        let changed = {
            let mut status = self.inner.status_mut();
            let was = status.observe_only_reasons();
            status.agents = agents;
            let now = status.observe_only_reasons();
            (was != now).then_some(now)
        };
        if let Some(reasons) = changed {
            if reasons.is_empty() {
                tracing::info!("hardware control allowed");
            } else {
                tracing::info!("observe-only: {}", reasons.join("; "));
            }
        }
        self.inner.publish_state().await;
    }

    pub(crate) fn g_key(&self) -> &GKeyState {
        &self.inner.g_key
    }

    /// The G key was pressed. Whoever presses it sits at the machine, so polkit is not asked.
    pub(crate) async fn on_g_key(&self) {
        match self.inner.toggle_gmode().await {
            Ok(()) => tracing::info!("G-Mode toggled with the G key"),
            Err(error) => tracing::warn!("G key ignored: {error}"),
        }
    }

    /// A desktop session started; see [`Inner::on_user_session`].
    pub async fn on_user_session(&self) {
        self.inner.on_user_session().await;
    }

    /// logind `PrepareForSleep`: experiments are rolled back before suspending, and the
    /// active settings are re-applied after resuming.
    pub async fn on_prepare_for_sleep(&self, start: bool) {
        self.inner.on_prepare_for_sleep(start).await;
        self.inner.refresh_state().await;
    }

    pub async fn flush(&self) -> anyhow::Result<usize> {
        let inner = Arc::clone(&self.inner);
        Ok(tokio::task::spawn_blocking(move || inner.telemetry().flush()).await??)
    }

    pub async fn maintain(&self) -> anyhow::Result<MaintenanceReport> {
        let inner = Arc::clone(&self.inner);
        let now = Timestamp::from_system_time(SystemTime::now())?;
        Ok(tokio::task::spawn_blocking(move || inner.telemetry().maintain(now)).await??)
    }

    /// True while samples keep arriving; the systemd watchdog is only fed in that case, so a
    /// stuck hardware thread gets the daemon restarted.
    fn is_healthy(&self) -> bool {
        let limit = self.inner.config.sample_interval * 3;
        lock(&self.inner.last_sample).is_some_and(|at| at.elapsed() <= limit)
    }

    /// Runs the periodic tasks until `shutdown` completes, then rolls back any experiment and
    /// flushes telemetry.
    pub async fn run(&self, shutdown: impl Future<Output = ()>) -> anyhow::Result<()> {
        let config = self.inner.config;
        let later = |period: Duration| {
            let mut timer = interval_at(tokio::time::Instant::now() + period, period);
            timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
            timer
        };
        let mut sample = interval(config.sample_interval);
        sample.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut flush = later(config.flush_interval);
        let mut maintenance = later(config.maintenance_interval);
        let mut agents = later(config.agent_interval);
        let watchdog_period = notify::watchdog_period();
        let mut watchdog = later(watchdog_period.unwrap_or(Duration::from_secs(3600)));
        tokio::pin!(shutdown);

        loop {
            tokio::select! {
                () = &mut shutdown => break,
                _ = sample.tick() => {
                    if let Err(error) = self.sample_once().await {
                        tracing::warn!("sampling failed: {error:#}");
                    }
                }
                _ = flush.tick() => {
                    if let Err(error) = self.flush().await {
                        tracing::warn!("telemetry flush failed; samples stay queued: {error:#}");
                    }
                }
                _ = maintenance.tick() => match self.maintain().await {
                    Ok(report) => tracing::debug!(?report, "telemetry maintenance"),
                    Err(error) => tracing::warn!("telemetry maintenance failed: {error:#}"),
                },
                _ = agents.tick() => self.refresh_agents().await,
                _ = watchdog.tick(), if watchdog_period.is_some() => {
                    if self.is_healthy() {
                        notify::watchdog();
                    } else {
                        tracing::warn!("no recent sample; withholding the systemd watchdog ping");
                    }
                }
            }
        }

        notify::stopping();
        self.inner.shutdown_control().await;
        match self.flush().await {
            Ok(written) => tracing::info!("stopping; {written} telemetry values flushed"),
            Err(error) => tracing::warn!("final telemetry flush failed: {error:#}"),
        }
        Ok(())
    }
}
