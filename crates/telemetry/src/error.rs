use std::io;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum TelemetryError {
    #[error("timestamp {0} ms is before the Unix epoch")]
    NegativeTimestamp(i64),
    #[error("invalid metric key {0:?}: use 1-64 lowercase letters, digits, '_' and '.'")]
    InvalidMetricKey(String),
    #[error("unknown metric {0}")]
    UnknownMetric(String),
    #[error("unknown unit {0:?}")]
    UnknownUnit(String),
    #[error("value of {key} must be a finite number")]
    NonFiniteValue { key: String },
    #[error("unknown granularity {0:?}: expected raw, 1m, 5m, 15m or 1h")]
    UnknownGranularity(String),
    #[error("unknown event kind {0:?}")]
    UnknownEventKind(String),
    #[error("time range starts at {from} ms, after its end at {to} ms")]
    InvertedRange { from: i64, to: i64 },
    #[error(
        "{metric} has more than {limit} points in the requested range; use a coarser granularity"
    )]
    TooManyPoints { metric: String, limit: usize },
    #[error("telemetry database schema {found} is newer than the supported {supported}")]
    UnsupportedSchema { found: i64, supported: i64 },
    #[error("cannot prepare the telemetry database {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("telemetry database error: {0}")]
    Database(#[from] rusqlite::Error),
}
