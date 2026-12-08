//! D-Bus interfaces of `io.github.lucastelso.Ufo1` (contract in `docs/ARCHITECTURE.md`).
//!
//! Every argument is validated into domain types before use; nothing received is ever
//! interpreted as a command.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ufo_core::dbus::{
    CapabilitiesDto, EventDto, MetricDto, MetricValueDto, SampleDto, SeriesDto, StateDto,
};
use ufo_telemetry::{Granularity, MetricKey, TelemetryError, Timestamp};
use zbus::object_server::SignalEmitter;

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

    #[zbus(signal)]
    pub async fn state_changed(emitter: &SignalEmitter<'_>, state: StateDto) -> zbus::Result<()>;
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
