//! SQLite storage: schema migrations, the metric registry and batched sample writes.

use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::error::TelemetryError;
use crate::metric::{Metric, MetricKey, Sample, Unit};
use crate::time::Timestamp;

pub(crate) const MINUTE_MS: i64 = 60_000;
pub(crate) const HOUR_MS: i64 = 3_600_000;

/// Rollup levels, as stored in `rollup_state.level`.
pub(crate) const LEVEL_MINUTE: &str = "1m";
pub(crate) const LEVEL_HOUR: &str = "1h";

/// One entry per schema version; `PRAGMA user_version` records how many have been applied.
const MIGRATIONS: &[&str] = &[r"
    CREATE TABLE metrics (
        id   INTEGER PRIMARY KEY,
        key  TEXT NOT NULL UNIQUE,
        unit TEXT NOT NULL
    );
    CREATE TABLE samples_raw (
        metric_id INTEGER NOT NULL REFERENCES metrics (id),
        ts        INTEGER NOT NULL,
        value     REAL NOT NULL,
        PRIMARY KEY (metric_id, ts)
    ) WITHOUT ROWID;
    CREATE TABLE samples_1m (
        metric_id INTEGER NOT NULL REFERENCES metrics (id),
        ts        INTEGER NOT NULL,
        avg       REAL NOT NULL,
        min       REAL NOT NULL,
        max       REAL NOT NULL,
        count     INTEGER NOT NULL,
        PRIMARY KEY (metric_id, ts)
    ) WITHOUT ROWID;
    CREATE TABLE samples_1h (
        metric_id INTEGER NOT NULL REFERENCES metrics (id),
        ts        INTEGER NOT NULL,
        avg       REAL NOT NULL,
        min       REAL NOT NULL,
        max       REAL NOT NULL,
        count     INTEGER NOT NULL,
        PRIMARY KEY (metric_id, ts)
    ) WITHOUT ROWID;
    CREATE TABLE rollup_state (
        level     TEXT PRIMARY KEY,
        watermark INTEGER NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE events (
        id     INTEGER PRIMARY KEY,
        ts     INTEGER NOT NULL,
        kind   TEXT NOT NULL,
        detail TEXT NOT NULL
    );
    CREATE INDEX events_by_ts ON events (ts);
"];

pub struct Store {
    pub(crate) conn: Connection,
    /// Metric registry cache; mirrors the `metrics` table.
    pub(crate) metrics: HashMap<MetricKey, (i64, Unit)>,
}

impl Store {
    pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

    /// Opens the database at `path`, creating it with mode 0600 if needed. The `-wal` and
    /// `-shm` files inherit that mode from the database file.
    pub fn open(path: &Path) -> Result<Self, TelemetryError> {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .map_err(|source| TelemetryError::Io {
                path: path.to_owned(),
                source,
            })?;
        Self::init(Connection::open(path)?)
    }

    /// Volatile database for tests and for running without persistent state.
    pub fn open_in_memory() -> Result<Self, TelemetryError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self, TelemetryError> {
        let version = schema_version(&conn)?;
        if version > Self::SCHEMA_VERSION {
            return Err(TelemetryError::UnsupportedSchema {
                found: version,
                supported: Self::SCHEMA_VERSION,
            });
        }
        if version == 0 {
            // Only takes effect before the first table exists.
            conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        }
        // In-memory databases report `memory` and stay that way.
        conn.query_row("PRAGMA journal_mode = WAL", [], |row| {
            row.get::<_, String>(0)
        })?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;

        let tx = conn.transaction()?;
        for migration in MIGRATIONS
            .iter()
            .skip(usize::try_from(version).unwrap_or(usize::MAX))
        {
            tx.execute_batch(migration)?;
        }
        tx.pragma_update(None, "user_version", Self::SCHEMA_VERSION)?;
        tx.commit()?;

        let metrics = load_metrics(&conn)?;
        Ok(Self { conn, metrics })
    }

    /// Registered metrics, sorted by key.
    pub fn metrics(&self) -> Vec<Metric> {
        let mut metrics: Vec<Metric> = self
            .metrics
            .iter()
            .map(|(key, (_, unit))| Metric::new(key.clone(), *unit))
            .collect();
        metrics.sort_by(|a, b| a.key.cmp(&b.key));
        metrics
    }

    pub(crate) fn metric(&self, key: &MetricKey) -> Result<(i64, Metric), TelemetryError> {
        self.metrics
            .get(key)
            .map(|(id, unit)| (*id, Metric::new(key.clone(), *unit)))
            .ok_or_else(|| TelemetryError::UnknownMetric(key.to_string()))
    }

    pub(crate) fn metric_ids(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self.metrics.values().map(|(id, _)| *id).collect();
        ids.sort_unstable();
        ids
    }

    /// Writes a batch of samples in one transaction and returns how many values were stored.
    ///
    /// A value whose unit differs from the one its key was registered with is skipped and
    /// logged. Samples older than a rollup watermark rewind it, so the affected buckets are
    /// recomputed by the next rollup.
    pub fn insert(&mut self, samples: &[Sample]) -> Result<usize, TelemetryError> {
        self.register_metrics(samples)?;
        let tx = self.conn.transaction()?;
        let mut written = 0;
        {
            let mut insert = tx.prepare_cached(
                "INSERT OR REPLACE INTO samples_raw (metric_id, ts, value) VALUES (?1, ?2, ?3)",
            )?;
            for sample in samples {
                for reading in sample.readings() {
                    let Some((id, unit)) = self.metrics.get(&reading.metric.key) else {
                        continue;
                    };
                    if *unit != reading.metric.unit {
                        tracing::warn!(
                            metric = %reading.metric.key,
                            registered = %unit,
                            received = %reading.metric.unit,
                            "telemetry value dropped: unit mismatch"
                        );
                        continue;
                    }
                    insert.execute(params![id, sample.ts.as_millis(), reading.value])?;
                    written += 1;
                }
            }
        }
        if let Some(oldest) = samples.iter().map(|s| s.ts).min() {
            rewind_watermark(&tx, LEVEL_MINUTE, oldest.floor_to(MINUTE_MS))?;
            rewind_watermark(&tx, LEVEL_HOUR, oldest.floor_to(HOUR_MS))?;
        }
        tx.commit()?;
        Ok(written)
    }

    /// Registers unseen metrics in their own transaction, so the cache never holds an id that
    /// was rolled back.
    fn register_metrics(&mut self, samples: &[Sample]) -> Result<(), TelemetryError> {
        let mut seen = HashSet::new();
        let new: Vec<&Metric> = samples
            .iter()
            .flat_map(|s| s.readings())
            .map(|r| &r.metric)
            .filter(|m| !self.metrics.contains_key(&m.key) && seen.insert(&m.key))
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        let mut registered = Vec::with_capacity(new.len());
        for metric in new {
            tx.execute(
                "INSERT INTO metrics (key, unit) VALUES (?1, ?2)",
                params![metric.key.as_str(), metric.unit.as_str()],
            )?;
            registered.push((metric.key.clone(), (tx.last_insert_rowid(), metric.unit)));
        }
        tx.commit()?;
        self.metrics.extend(registered);
        Ok(())
    }
}

fn schema_version(conn: &Connection) -> Result<i64, TelemetryError> {
    Ok(conn.pragma_query_value(None, "user_version", |row| row.get(0))?)
}

fn load_metrics(conn: &Connection) -> Result<HashMap<MetricKey, (i64, Unit)>, TelemetryError> {
    let mut stmt = conn.prepare("SELECT id, key, unit FROM metrics")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut metrics = HashMap::new();
    for row in rows {
        let (id, key, unit) = row?;
        metrics.insert(MetricKey::new(key)?, (id, unit.parse()?));
    }
    Ok(metrics)
}

/// Every bucket starting before the watermark is final. Missing state means nothing has been
/// rolled up yet.
pub(crate) fn watermark(tx: &Transaction<'_>, level: &str) -> Result<Timestamp, TelemetryError> {
    let millis: Option<i64> = tx
        .query_row(
            "SELECT watermark FROM rollup_state WHERE level = ?1",
            [level],
            |row| row.get(0),
        )
        .optional()?;
    Timestamp::from_millis(millis.unwrap_or(0))
}

pub(crate) fn set_watermark(
    tx: &Transaction<'_>,
    level: &str,
    watermark: Timestamp,
) -> Result<(), TelemetryError> {
    tx.execute(
        "INSERT OR REPLACE INTO rollup_state (level, watermark) VALUES (?1, ?2)",
        params![level, watermark.as_millis()],
    )?;
    Ok(())
}

fn rewind_watermark(
    tx: &Transaction<'_>,
    level: &str,
    bucket: Timestamp,
) -> Result<(), TelemetryError> {
    tx.execute(
        "UPDATE rollup_state SET watermark = min(watermark, ?2) WHERE level = ?1",
        params![level, bucket.as_millis()],
    )?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use ufo_core::thermal::FanId;

    pub(crate) fn sample(secs: i64, readings: &[(Metric, f64)]) -> Sample {
        let mut sample = Sample::new(Timestamp::from_secs(secs).unwrap());
        for (metric, value) in readings {
            sample.record(metric.clone(), *value).unwrap();
        }
        sample
    }

    fn pragma(store: &Store, name: &str) -> String {
        store
            .conn
            .query_row(&format!("PRAGMA {name}"), [], |row| {
                row.get::<_, rusqlite::types::Value>(0)
            })
            .map(|v| match v {
                rusqlite::types::Value::Integer(i) => i.to_string(),
                rusqlite::types::Value::Text(t) => t,
                other => format!("{other:?}"),
            })
            .unwrap()
    }

    #[test]
    fn creates_a_private_wal_database_with_incremental_vacuum() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("telemetry.db");
        let store = Store::open(&path).unwrap();
        assert_eq!(pragma(&store, "journal_mode"), "wal");
        assert_eq!(pragma(&store, "synchronous"), "1", "NORMAL");
        assert_eq!(pragma(&store, "auto_vacuum"), "2", "INCREMENTAL");
        assert_eq!(pragma(&store, "user_version"), "1");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn reopening_keeps_data_and_registry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("telemetry.db");
        let fan = FanId::new(1).unwrap();
        {
            let mut store = Store::open(&path).unwrap();
            let written = store
                .insert(&[sample(
                    1,
                    &[
                        (Metric::cpu_temperature(), 56.0),
                        (Metric::fan_rpm(fan), 4800.0),
                    ],
                )])
                .unwrap();
            assert_eq!(written, 2);
        }
        let store = Store::open(&path).unwrap();
        let keys: Vec<String> = store.metrics().iter().map(|m| m.key.to_string()).collect();
        assert_eq!(keys, vec!["cpu.temp", "fan.1.rpm"]);
        let rows: i64 = store
            .conn
            .query_row("SELECT count(*) FROM samples_raw", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 2);
    }

    #[test]
    fn refuses_a_database_from_a_newer_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("telemetry.db");
        drop(Store::open(&path).unwrap());
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        assert!(matches!(
            Store::open(&path),
            Err(TelemetryError::UnsupportedSchema {
                found: 99,
                supported: 1
            })
        ));
    }

    #[test]
    fn unit_mismatch_drops_only_that_value() {
        let mut store = Store::open_in_memory().unwrap();
        store
            .insert(&[sample(1, &[(Metric::cpu_temperature(), 50.0)])])
            .unwrap();
        let wrong_unit = Metric::new(Metric::cpu_temperature().key, Unit::Watts);
        let written = store
            .insert(&[sample(2, &[(wrong_unit, 1.0), (Metric::cpu_power(), 30.0)])])
            .unwrap();
        assert_eq!(written, 1);
        assert_eq!(store.metrics().len(), 2);
    }

    #[test]
    fn duplicate_timestamps_keep_the_last_value() {
        let mut store = Store::open_in_memory().unwrap();
        store
            .insert(&[
                sample(1, &[(Metric::cpu_power(), 10.0)]),
                sample(1, &[(Metric::cpu_power(), 12.0)]),
            ])
            .unwrap();
        let value: f64 = store
            .conn
            .query_row("SELECT value FROM samples_raw", [], |r| r.get(0))
            .unwrap();
        assert_eq!(value, 12.0);
    }
}
