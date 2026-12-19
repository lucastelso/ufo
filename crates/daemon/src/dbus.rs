//! D-Bus interfaces of `io.github.lucastelso.Ufo1` (contract in `docs/ARCHITECTURE.md`).
//!
//! Every argument is validated into domain types before use; nothing received is ever
//! interpreted as a command.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ufo_core::dbus::{
    CapabilitiesDto, CurvePointDto, EventDto, FanCurveDto, FanEstimateDto, FanScaleDto, GKeyDto,
    LimitsDto, MetricDto, MetricValueDto, ProfileDto, ProfileSpecDto, SampleDto, SeriesDto,
    StateDto,
};
use ufo_core::profile::ProfileSpec;
use ufo_telemetry::{Granularity, MetricKey, TelemetryError, Timestamp};
use zbus::message::Header;
use zbus::object_server::SignalEmitter;

use crate::authz::Action;
use crate::sampling::{event_dto, metric_dto, sample_dto, series_dto};
use crate::service::Inner;

const MAX_EVENTS: u32 = 1000;

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "io.github.lucastelso.Ufo1.Error")]
pub enum UfoError {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotAuthorized(String),
    SafetyViolation(String),
    Unsupported(String),
    ObserveOnly(String),
    Busy(String),
    NotFound(String),
    Hardware(String),
    Contended(String),
    InvalidArgs(String),
    Internal(String),
}

impl From<TelemetryError> for UfoError {
    fn from(error: TelemetryError) -> Self {
        match error {
            TelemetryError::UnknownMetric(_) => UfoError::NotFound(error.to_string()),
            TelemetryError::InvalidMetricKey(_)
            | TelemetryError::UnknownGranularity(_)
            | TelemetryError::InvertedRange { .. }
            | TelemetryError::TooManyPoints { .. }
            | TelemetryError::NegativeTimestamp(_) => UfoError::InvalidArgs(error.to_string()),
            _ => UfoError::Internal(error.to_string()),
        }
    }
}

fn internal(error: impl std::fmt::Display) -> UfoError {
    UfoError::Internal(error.to_string())
}

pub struct ManagerIface {
    pub(crate) inner: Arc<Inner>,
}

#[zbus::interface(name = "io.github.lucastelso.Ufo1.Manager")]
impl ManagerIface {
    async fn get_state(&self) -> (StateDto,) {
        (self.inner.state_dto(),)
    }

    async fn get_capabilities(&self) -> Result<(CapabilitiesDto,), UfoError> {
        let capabilities = self
            .inner
            .hardware
            .capabilities()
            .await
            .map_err(|e| UfoError::Hardware(format!("{e:#}")))?;
        Ok((CapabilitiesDto::from(&capabilities),))
    }

    async fn list_profiles(&self) -> Result<Vec<ProfileDto>, UfoError> {
        self.inner.list_profiles().await
    }

    /// Ranges a request must fit: hardware ∩ safety policy ∩ learned firmware ceiling.
    async fn get_limits(&self) -> Result<(LimitsDto,), UfoError> {
        Ok((self.inner.limits().await?,))
    }

    /// Speed each fan is expected to reach at every 5 % of boost, from 0 to 100 %.
    async fn get_fan_estimates(&self) -> Result<Vec<FanEstimateDto>, UfoError> {
        self.inner.fan_estimates().await
    }

    /// Where 100 % lies for every fan that takes a boost: the raw boost at which it reaches full
    /// speed, and the speed expected at every 5 % of that scale.
    async fn get_fan_scales(&self) -> Vec<FanScaleDto> {
        self.inner.fan_scales().await
    }

    /// Curve of every fan that takes a boost. In the `custom` profile, the ones without a boost
    /// of their own follow it.
    async fn get_fan_curves(&self) -> Vec<FanCurveDto> {
        self.inner.fan_curves().await
    }

    /// Changes the curve of one fan; without points, back to the default curve.
    async fn set_fan_curve(
        &self,
        #[zbus(header)] header: Header<'_>,
        fan: u8,
        sensor: String,
        points: Vec<CurvePointDto>,
    ) -> Result<(), UfoError> {
        self.authorize(&header, Action::Tune).await?;
        self.inner.set_fan_curve(fan, &sensor, &points).await
    }

    /// Applies a built-in or confirmed profile.
    async fn apply_profile(
        &self,
        #[zbus(header)] header: Header<'_>,
        name: String,
    ) -> Result<(), UfoError> {
        self.authorize(&header, Action::ApplyProfile).await?;
        self.inner.apply_profile(&name).await
    }

    #[zbus(name = "ToggleGMode")]
    async fn toggle_gmode(&self, #[zbus(header)] header: Header<'_>) -> Result<(), UfoError> {
        self.authorize(&header, Action::ApplyProfile).await?;
        self.inner.toggle_gmode().await
    }

    async fn restore_firmware_defaults(
        &self,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), UfoError> {
        self.authorize(&header, Action::ApplyProfile).await?;
        self.inner.restore_firmware_defaults().await
    }

    /// Applies `spec` until confirmed; without confirmation it is rolled back after
    /// `timeout_s` seconds (0 for the policy default). Returns the experiment id.
    async fn start_experiment(
        &self,
        #[zbus(header)] header: Header<'_>,
        spec: ProfileSpecDto,
        timeout_s: u32,
    ) -> Result<String, UfoError> {
        let spec = ProfileSpec::try_from(spec).map_err(|e| UfoError::InvalidArgs(e.to_string()))?;
        self.authorize(&header, Action::Experiment).await?;
        self.inner
            .start_experiment(spec, timeout_s, sender(&header))
            .await
    }

    /// Replaces the manual settings with `spec`, the complete set of knobs to keep. Within the
    /// factory values it applies at once; beyond them it starts an experiment rolled back after
    /// `timeout_s` (0 for the default); an empty spec returns every knob to the firmware.
    /// Returns `(mode, experiment_id)` with mode `direct`, `experiment` or `released`.
    async fn set_manual(
        &self,
        #[zbus(header)] header: Header<'_>,
        spec: ProfileSpecDto,
        timeout_s: u32,
    ) -> Result<(String, String), UfoError> {
        let spec = ProfileSpec::try_from(spec).map_err(|e| UfoError::InvalidArgs(e.to_string()))?;
        self.authorize(&header, Action::Tune).await?;
        let experiment = self.inner.manual_needs_experiment(&spec).await;
        if experiment {
            self.authorize(&header, Action::Experiment).await?;
        }
        let outcome = self
            .inner
            .set_manual(spec, timeout_s, sender(&header), experiment)
            .await?;
        Ok(outcome.to_wire())
    }

    /// Runs a saved profile as an experiment; confirming it marks the profile confirmed.
    async fn try_profile(
        &self,
        #[zbus(header)] header: Header<'_>,
        name: String,
        timeout_s: u32,
    ) -> Result<String, UfoError> {
        self.authorize(&header, Action::Experiment).await?;
        self.inner
            .try_profile(&name, timeout_s, sender(&header))
            .await
    }

    /// The caller that started the experiment may confirm it; anyone else needs the
    /// experiment action.
    async fn confirm_experiment(
        &self,
        #[zbus(header)] header: Header<'_>,
        id: String,
    ) -> Result<(), UfoError> {
        let owner = self.inner.experiment_owner(&id).await?;
        if owner.is_none() || owner != sender(&header) {
            self.authorize(&header, Action::Experiment).await?;
        }
        self.inner.confirm_experiment(&id).await
    }

    /// Open to every caller: reverting only restores the previous values.
    async fn revert_experiment(&self, id: String) -> Result<(), UfoError> {
        self.inner.revert_experiment(&id).await
    }

    async fn save_profile(
        &self,
        #[zbus(header)] header: Header<'_>,
        name: String,
        spec: ProfileSpecDto,
    ) -> Result<(), UfoError> {
        let spec = ProfileSpec::try_from(spec).map_err(|e| UfoError::InvalidArgs(e.to_string()))?;
        self.authorize(&header, Action::ManageProfiles).await?;
        self.inner.save_profile(&name, spec).await
    }

    async fn delete_profile(
        &self,
        #[zbus(header)] header: Header<'_>,
        name: String,
    ) -> Result<(), UfoError> {
        self.authorize(&header, Action::ManageProfiles).await?;
        self.inner.delete_profile(&name).await
    }

    async fn set_boot_validated(
        &self,
        #[zbus(header)] header: Header<'_>,
        name: String,
        value: bool,
    ) -> Result<(), UfoError> {
        self.authorize(&header, Action::ManageProfiles).await?;
        self.inner.set_boot_validated(&name, value).await
    }

    async fn get_remember_mode(&self) -> bool {
        self.inner.remember_mode().await
    }

    /// Whether the last mode comes back at boot without being a boot-validated profile.
    async fn set_remember_mode(
        &self,
        #[zbus(header)] header: Header<'_>,
        value: bool,
    ) -> Result<(), UfoError> {
        self.authorize(&header, Action::ManageProfiles).await?;
        self.inner.set_remember_mode(value).await
    }

    #[zbus(name = "GetGKey")]
    async fn get_g_key(&self) -> (GKeyDto,) {
        (self.inner.g_key.to_dto(),)
    }

    /// Whether the G key of the keyboard toggles G-Mode.
    #[zbus(name = "SetGKey")]
    async fn set_g_key(
        &self,
        #[zbus(header)] header: Header<'_>,
        value: bool,
    ) -> Result<(), UfoError> {
        self.authorize(&header, Action::ManageProfiles).await?;
        self.inner.set_g_key(value).await
    }

    #[zbus(signal)]
    pub async fn state_changed(emitter: &SignalEmitter<'_>, state: StateDto) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn experiment_started(
        emitter: &SignalEmitter<'_>,
        id: &str,
        deadline_ms: i64,
    ) -> zbus::Result<()>;

    /// `outcome` is `confirmed` or `rolled_back`; `reason` explains a rollback.
    #[zbus(signal)]
    pub async fn experiment_ended(
        emitter: &SignalEmitter<'_>,
        id: &str,
        outcome: &str,
        reason: &str,
    ) -> zbus::Result<()>;

    /// `temp_mc` is -1 when the trip was caused by a sensor that stopped reporting.
    #[zbus(signal)]
    pub async fn watchdog_tripped(
        emitter: &SignalEmitter<'_>,
        sensor: &str,
        temp_mc: i32,
        sustained_s: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn external_override(
        emitter: &SignalEmitter<'_>,
        knob: &str,
        expected: &str,
        observed: &str,
        agent: &str,
    ) -> zbus::Result<()>;
}

impl ManagerIface {
    async fn authorize(&self, header: &Header<'_>, action: Action) -> Result<(), UfoError> {
        let result = self.inner.authorizer.check(header, action).await;
        if let Err(error) = &result {
            tracing::info!(
                "{} denied to {}: {error}",
                action.id(),
                sender(header).unwrap_or_else(|| "an unknown caller".to_owned())
            );
        }
        result
    }
}

fn sender(header: &Header<'_>) -> Option<String> {
    header.sender().map(ToString::to_string)
}

pub struct TelemetryIface {
    pub(crate) inner: Arc<Inner>,
}

#[zbus::interface(name = "io.github.lucastelso.Ufo1.Telemetry")]
impl TelemetryIface {
    /// Samples of the last `seconds` from the in-memory ring buffer.
    async fn recent(&self, seconds: u32) -> Result<Vec<SampleDto>, UfoError> {
        let now = Timestamp::from_system_time(SystemTime::now())?;
        let from = now.saturating_sub(Duration::from_secs(u64::from(seconds)));
        let telemetry = self.inner.telemetry();
        Ok(telemetry.ring().since(from).map(sample_dto).collect())
    }

    /// Series of `metrics` in `[from, to)` (Unix milliseconds) at `granularity` (`raw`, `1m`,
    /// `5m`, `15m` or `1h`).
    async fn query(
        &self,
        metrics: Vec<String>,
        from: i64,
        to: i64,
        granularity: String,
    ) -> Result<Vec<SeriesDto>, UfoError> {
        let keys = metrics
            .into_iter()
            .map(MetricKey::new)
            .collect::<Result<Vec<_>, _>>()?;
        let granularity: Granularity = granularity.parse()?;
        let (from, to) = (Timestamp::from_millis(from)?, Timestamp::from_millis(to)?);
        let inner = Arc::clone(&self.inner);
        let max_points = inner.config.max_query_points;
        let series = tokio::task::spawn_blocking(move || {
            inner
                .telemetry()
                .store()
                .query(&keys, from, to, granularity, max_points)
        })
        .await
        .map_err(internal)??;
        Ok(series.into_iter().map(series_dto).collect())
    }

    /// Events with a timestamp at or after `since` (Unix milliseconds), oldest first.
    async fn events(&self, since: i64, limit: u32) -> Result<Vec<EventDto>, UfoError> {
        let since = Timestamp::from_millis(since)?;
        let limit = usize::try_from(limit.min(MAX_EVENTS)).unwrap_or(0);
        let inner = Arc::clone(&self.inner);
        let events =
            tokio::task::spawn_blocking(move || inner.telemetry().store().events(since, limit))
                .await
                .map_err(internal)??;
        Ok(events.into_iter().map(event_dto).collect())
    }

    async fn list_metrics(&self) -> Vec<MetricDto> {
        self.inner
            .telemetry()
            .store()
            .metrics()
            .iter()
            .map(metric_dto)
            .collect()
    }

    #[zbus(signal)]
    pub async fn sample(
        emitter: &SignalEmitter<'_>,
        ts_ms: i64,
        values: Vec<MetricValueDto>,
        profile: &str,
        power_source: &str,
    ) -> zbus::Result<()>;
}
