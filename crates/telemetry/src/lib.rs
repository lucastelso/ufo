//! Time-series telemetry for ufo: in-memory ring buffer, SQLite storage, rollups and retention.
//!
//! Nothing here reads the clock; every operation takes its timestamp as a parameter.
#![forbid(unsafe_code)]

mod error;
mod metric;
mod ring;
mod store;
mod time;

pub use error::TelemetryError;
pub use metric::{Metric, MetricKey, Reading, Sample, Unit};
pub use ring::RingBuffer;
pub use store::Store;
pub use time::Timestamp;
