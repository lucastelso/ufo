//! Time-series telemetry for ufo: in-memory ring buffer, SQLite storage, rollups and retention.
//!
//! The daemon drives a [`Telemetry`]: samples go to the [`RingBuffer`] for live views and to
//! the [`Store`] in batches; periodic maintenance rolls raw samples up into 1-minute and
//! 1-hour aggregates and enforces retention. Nothing here reads the clock; every operation
//! takes its timestamp as a parameter.
#![forbid(unsafe_code)]

mod error;
mod event;
mod metric;
mod query;
mod ring;
mod rollup;
mod store;
mod telemetry;
mod time;

pub use error::TelemetryError;
pub use event::{Event, EventKind};
pub use metric::{Metric, MetricKey, Reading, Sample, Unit};
pub use query::{Granularity, Point, Series};
pub use ring::RingBuffer;
pub use rollup::{PruneReport, Retention, RollupReport};
pub use store::Store;
pub use telemetry::{MaintenanceReport, Telemetry};
pub use time::Timestamp;
