//! Rollups (raw → 1 minute → 1 hour) and retention.
//!
//! Each level keeps a watermark: every bucket starting before it is final. A rollup
//! recomputes buckets from their source and replaces them, so running it again, or after a
//! watermark was rewound by late samples, yields the same rows.

use std::time::Duration;

use rusqlite::{Transaction, params};

use crate::error::TelemetryError;
use crate::store::{HOUR_MS, LEVEL_HOUR, LEVEL_MINUTE, MINUTE_MS, Store, set_watermark, watermark};
use crate::time::Timestamp;

const DAY: Duration = Duration::from_secs(86_400);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retention {
    pub raw: Duration,
    pub minute: Duration,
    pub hour: Duration,
    pub events: Duration,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            raw: DAY,
            minute: DAY * 30,
            hour: DAY * 365,
            events: DAY * 365,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RollupReport {
    pub minute_rows: usize,
    pub hour_rows: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PruneReport {
    pub raw: usize,
    pub minute: usize,
    pub hour: usize,
    pub events: usize,
}

const ROLLUP_MINUTES: &str = "
    INSERT OR REPLACE INTO samples_1m (metric_id, ts, avg, min, max, count)
    SELECT metric_id, ts - ts % ?4, avg(value), min(value), max(value), count(*)
    FROM samples_raw
    WHERE metric_id = ?1 AND ts >= ?2 AND ts < ?3
    GROUP BY ts - ts % ?4";

/// The hourly average is weighted by each minute's sample count.
const ROLLUP_HOURS: &str = "
    INSERT OR REPLACE INTO samples_1h (metric_id, ts, avg, min, max, count)
    SELECT metric_id, ts - ts % ?4, sum(avg * count) / sum(count), min(min), max(max), sum(count)
    FROM samples_1m
    WHERE metric_id = ?1 AND ts >= ?2 AND ts < ?3
    GROUP BY ts - ts % ?4";

impl Store {
    /// Aggregates every complete minute and every complete hour before `now`.
    pub fn rollup(&mut self, now: Timestamp) -> Result<RollupReport, TelemetryError> {
        let ids = self.metric_ids();
        let tx = self.conn.transaction()?;
        let minute_end = now.floor_to(MINUTE_MS);
        let minute_rows = roll(
            &tx,
            &ids,
            LEVEL_MINUTE,
            minute_end,
            ROLLUP_MINUTES,
            MINUTE_MS,
        )?;
        let hour_end = minute_end.floor_to(HOUR_MS);
        let hour_rows = roll(&tx, &ids, LEVEL_HOUR, hour_end, ROLLUP_HOURS, HOUR_MS)?;
        tx.commit()?;
        Ok(RollupReport {
            minute_rows,
            hour_rows,
        })
    }

    /// Deletes data older than the retention windows, then returns the freed pages to the
    /// filesystem. Raw samples and minutes are kept until they have been rolled up, however
    /// old they are.
    pub fn prune(
        &mut self,
        now: Timestamp,
        retention: &Retention,
    ) -> Result<PruneReport, TelemetryError> {
        let ids = self.metric_ids();
        let tx = self.conn.transaction()?;
        let raw_cutoff = now
            .saturating_sub(retention.raw)
            .min(watermark(&tx, LEVEL_MINUTE)?);
        let minute_cutoff = now
            .saturating_sub(retention.minute)
            .min(watermark(&tx, LEVEL_HOUR)?);
        let report = PruneReport {
            raw: delete_before(&tx, Table::Raw, &ids, raw_cutoff)?,
            minute: delete_before(&tx, Table::Minute, &ids, minute_cutoff)?,
            hour: delete_before(&tx, Table::Hour, &ids, now.saturating_sub(retention.hour))?,
            events: tx.execute(
                "DELETE FROM events WHERE ts < ?1",
                [now.saturating_sub(retention.events).as_millis()],
            )?,
        };
        tx.commit()?;
        self.conn.execute_batch("PRAGMA incremental_vacuum")?;
        Ok(report)
    }
}

/// A wall clock that moved backwards (`end` before the watermark) rewinds the watermark, so
/// buckets are recomputed once time passes them again.
fn roll(
    tx: &Transaction<'_>,
    metric_ids: &[i64],
    level: &str,
    end: Timestamp,
    sql: &str,
    width_ms: i64,
) -> Result<usize, TelemetryError> {
    let start = watermark(tx, level)?.min(end);
    let mut rows = 0;
    if start < end {
        let mut stmt = tx.prepare_cached(sql)?;
        for id in metric_ids {
            rows += stmt.execute(params![id, start.as_millis(), end.as_millis(), width_ms])?;
        }
    }
    set_watermark(tx, level, end)?;
    Ok(rows)
}

#[derive(Debug, Clone, Copy)]
enum Table {
    Raw,
    Minute,
    Hour,
}

/// Per-metric deletes use the `(metric_id, ts)` primary key instead of scanning the table.
fn delete_before(
    tx: &Transaction<'_>,
    table: Table,
    metric_ids: &[i64],
    cutoff: Timestamp,
) -> Result<usize, TelemetryError> {
    let sql = match table {
        Table::Raw => "DELETE FROM samples_raw WHERE metric_id = ?1 AND ts < ?2",
        Table::Minute => "DELETE FROM samples_1m WHERE metric_id = ?1 AND ts < ?2",
        Table::Hour => "DELETE FROM samples_1h WHERE metric_id = ?1 AND ts < ?2",
    };
    let mut stmt = tx.prepare_cached(sql)?;
    let mut deleted = 0;
    for id in metric_ids {
        deleted += stmt.execute(params![id, cutoff.as_millis()])?;
    }
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::metric::{Metric, Sample};
    use crate::store::tests::sample;

    type Row = (i64, f64, f64, f64, i64);

    fn rows(store: &Store, table: &str) -> Vec<Row> {
        let mut stmt = store
            .conn
            .prepare(&format!(
                "SELECT ts, avg, min, max, count FROM {table} ORDER BY metric_id, ts"
            ))
            .unwrap();
        stmt.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    }

    fn count(store: &Store, table: &str) -> i64 {
        store
            .conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    fn secs(secs: i64) -> Timestamp {
        Timestamp::from_secs(secs).unwrap()
    }

    fn temps(range: impl Iterator<Item = i64>) -> Vec<Sample> {
        range
            .map(|s| sample(s, &[(Metric::cpu_temperature(), s as f64)]))
            .collect()
    }

    #[test]
    fn complete_minutes_get_exact_aggregates() {
        let mut store = Store::open_in_memory().unwrap();
        store.insert(&temps(0..=120)).unwrap();

        let report = store.rollup(secs(125)).unwrap();
        assert_eq!(
            report,
            RollupReport {
                minute_rows: 2,
                hour_rows: 0
            }
        );
        assert_eq!(
            rows(&store, "samples_1m"),
            vec![(0, 29.5, 0.0, 59.0, 60), (60_000, 89.5, 60.0, 119.0, 60)],
            "the minute starting at 120 s is still open"
        );
    }

    #[test]
    fn rerunning_a_rollup_changes_nothing() {
        let mut store = Store::open_in_memory().unwrap();
        store.insert(&temps(0..7200)).unwrap();
        store.rollup(secs(7300)).unwrap();
        let minutes = rows(&store, "samples_1m");
        let hours = rows(&store, "samples_1h");
        assert_eq!((minutes.len(), hours.len()), (120, 2));

        assert_eq!(store.rollup(secs(7300)).unwrap(), RollupReport::default());
        store.conn.execute("DELETE FROM rollup_state", []).unwrap();
        store.rollup(secs(7300)).unwrap();
        assert_eq!(rows(&store, "samples_1m"), minutes);
        assert_eq!(rows(&store, "samples_1h"), hours);
    }

    #[test]
    fn hourly_average_is_weighted_by_sample_count() {
        let mut store = Store::open_in_memory().unwrap();
        let power = |s: i64, w: f64| sample(s, &[(Metric::cpu_power(), w)]);
        let mut samples: Vec<Sample> = (0..60).map(|s| power(s, 10.0)).collect();
        samples.extend((60..120).step_by(2).map(|s| power(s, 40.0)));
        store.insert(&samples).unwrap();

        store.rollup(secs(3600)).unwrap();
        assert_eq!(
            rows(&store, "samples_1h"),
            vec![(0, 20.0, 10.0, 40.0, 90)],
            "(60×10 + 30×40) / 90, not the mean of the minute averages (25)"
        );
    }

    #[test]
    fn late_samples_rewind_the_watermark() {
        let mut store = Store::open_in_memory().unwrap();
        store.insert(&temps(0..3600)).unwrap();
        store.rollup(secs(3700)).unwrap();

        store
            .insert(&[sample(3599, &[(Metric::cpu_temperature(), 9999.0)])])
            .unwrap();
        store.rollup(secs(3700)).unwrap();
        let last_minute = rows(&store, "samples_1m")[59];
        assert_eq!(last_minute.0, 3_540_000);
        assert_eq!(last_minute.3, 9999.0);
        assert_eq!(rows(&store, "samples_1h")[0].3, 9999.0);
    }

    #[test]
    fn clock_moving_backwards_rewinds_the_watermark() {
        let mut store = Store::open_in_memory().unwrap();
        store.insert(&temps(0..60)).unwrap();
        store.rollup(secs(600)).unwrap();
        store.rollup(secs(30)).unwrap();
        store.conn.execute("DELETE FROM samples_1m", []).unwrap();

        store.rollup(secs(90)).unwrap();
        assert_eq!(count(&store, "samples_1m"), 1);
    }

    #[test]
    fn retention_boundaries() {
        let mut store = Store::open_in_memory().unwrap();
        let retention = Retention::default();
        let now = secs(400 * 86_400);
        let raw_cutoff = now.saturating_sub(retention.raw).as_millis() / 1000;
        store
            .insert(&[
                sample(raw_cutoff - 1, &[(Metric::cpu_power(), 1.0)]),
                sample(raw_cutoff, &[(Metric::cpu_power(), 2.0)]),
            ])
            .unwrap();
        store.rollup(now).unwrap();
        let insert = |table: &str, ts: i64| {
            store
                .conn
                .execute(
                    &format!(
                        "INSERT INTO {table} (metric_id, ts, avg, min, max, count) \
                         VALUES (1, ?1, 0, 0, 0, 1)"
                    ),
                    [ts],
                )
                .unwrap();
        };
        let minute_cutoff = now.saturating_sub(retention.minute).as_millis();
        let hour_cutoff = now.saturating_sub(retention.hour).as_millis();
        insert("samples_1m", minute_cutoff - MINUTE_MS);
        insert("samples_1m", minute_cutoff);
        insert("samples_1h", hour_cutoff - HOUR_MS);
        insert("samples_1h", hour_cutoff);
        let before = (count(&store, "samples_1m"), count(&store, "samples_1h"));

        let report = store.prune(now, &retention).unwrap();
        assert_eq!(
            report,
            PruneReport {
                raw: 1,
                minute: 1,
                hour: 1,
                events: 0
            }
        );
        assert_eq!(
            count(&store, "samples_raw"),
            1,
            "the sample at the cutoff stays"
        );
        assert_eq!(count(&store, "samples_1m"), before.0 - 1);
        assert_eq!(count(&store, "samples_1h"), before.1 - 1);
    }

    #[test]
    fn data_not_yet_rolled_up_is_never_pruned() {
        let mut store = Store::open_in_memory().unwrap();
        store.insert(&temps(0..120)).unwrap();
        let now = secs(10 * 86_400);
        let report = store.prune(now, &Retention::default()).unwrap();
        assert_eq!(report.raw, 0);

        store.rollup(now).unwrap();
        let report = store.prune(now, &Retention::default()).unwrap();
        assert_eq!(report.raw, 120);
        assert_eq!(count(&store, "samples_1m"), 2);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]

        /// Hours built from minutes must equal hours computed directly from raw samples.
        #[test]
        fn hourly_rollup_matches_raw_aggregates(
            values in prop::collection::vec(prop::option::of(-50.0f64..150.0), 1..10_800)
        ) {
            let mut store = Store::open_in_memory().unwrap();
            let samples: Vec<Sample> = values
                .iter()
                .enumerate()
                .filter_map(|(s, v)| v.map(|v| sample(s as i64, &[(Metric::gpu_temperature(), v)])))
                .collect();
            store.insert(&samples).unwrap();
            store.rollup(secs(4 * 3600)).unwrap();

            let hours = rows(&store, "samples_1h");
            let mut expected = Vec::new();
            for hour in 0..3 {
                let in_hour: Vec<f64> = samples
                    .iter()
                    .filter(|s| s.ts.as_millis() / HOUR_MS == hour)
                    .map(|s| s.readings()[0].value)
                    .collect();
                if in_hour.is_empty() {
                    continue;
                }
                let n = in_hour.len() as f64;
                let min = in_hour.iter().copied().fold(f64::INFINITY, f64::min);
                let max = in_hour.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                expected.push((hour * HOUR_MS, in_hour.iter().sum::<f64>() / n, min, max, in_hour.len() as i64));
            }
            prop_assert_eq!(hours.len(), expected.len());
            for (got, want) in hours.iter().zip(&expected) {
                prop_assert_eq!((got.0, got.2, got.3, got.4), (want.0, want.2, want.3, want.4));
                prop_assert!((got.1 - want.1).abs() <= 1e-9 * want.1.abs().max(1.0));
            }
        }
    }
}
