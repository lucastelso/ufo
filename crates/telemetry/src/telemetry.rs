//! Facade driven by the daemon: each sample reaches the ring buffer at once and the database
//! in batches.

use std::collections::VecDeque;

use crate::error::TelemetryError;
use crate::metric::Sample;
use crate::ring::RingBuffer;
use crate::rollup::{PruneReport, Retention, RollupReport};
use crate::store::Store;
use crate::time::Timestamp;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MaintenanceReport {
    pub flushed: usize,
    pub rollup: RollupReport,
    pub pruned: PruneReport,
}

pub struct Telemetry {
    store: Store,
    ring: RingBuffer,
    pending: VecDeque<Sample>,
    max_pending: usize,
    dropped: u64,
    retention: Retention,
}

impl Telemetry {
    /// Ten minutes at 1 Hz: how long unsaved samples survive while the database fails.
    pub const DEFAULT_MAX_PENDING: usize = 600;

    pub fn new(store: Store) -> Self {
        Self {
            store,
            ring: RingBuffer::default(),
            pending: VecDeque::new(),
            max_pending: Self::DEFAULT_MAX_PENDING,
            dropped: 0,
            retention: Retention::default(),
        }
    }

    pub fn with_retention(mut self, retention: Retention) -> Self {
        self.retention = retention;
        self
    }

    pub fn with_ring_capacity(mut self, capacity: usize) -> Self {
        self.ring = RingBuffer::new(capacity);
        self
    }

    /// A limit of zero is raised to one.
    pub fn with_max_pending(mut self, max_pending: usize) -> Self {
        self.max_pending = max_pending.max(1);
        self
    }

    /// Queues the sample for the next flush. When the backlog is full the oldest unsaved
    /// sample is dropped, so a failing database cannot exhaust memory.
    pub fn record(&mut self, sample: Sample) {
        if !sample.readings().is_empty() {
            if self.pending.len() >= self.max_pending {
                self.pending.pop_front();
                self.dropped += 1;
                if self.dropped == 1 {
                    tracing::warn!(
                        max_pending = self.max_pending,
                        "telemetry backlog full; dropping the oldest unsaved samples"
                    );
                }
            }
            self.pending.push_back(sample.clone());
        }
        self.ring.push(sample);
    }

    /// Writes the backlog in one transaction. On failure it stays queued for the next flush.
    pub fn flush(&mut self) -> Result<usize, TelemetryError> {
        if self.pending.is_empty() {
            return Ok(0);
        }
        let written = self.store.insert(self.pending.make_contiguous())?;
        self.pending.clear();
        if self.dropped > 0 {
            tracing::warn!(
                dropped = self.dropped,
                "telemetry samples were lost while the database was unavailable"
            );
            self.dropped = 0;
        }
        Ok(written)
    }

    /// Flushes first, so the rollup sees every sample taken before `now`, then rolls up and
    /// prunes.
    pub fn maintain(&mut self, now: Timestamp) -> Result<MaintenanceReport, TelemetryError> {
        let flushed = self.flush()?;
        let rollup = self.store.rollup(now)?;
        let pruned = self.store.prune(now, &self.retention)?;
        Ok(MaintenanceReport {
            flushed,
            rollup,
            pruned,
        })
    }

    pub fn ring(&self) -> &RingBuffer {
        &self.ring
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }

    pub fn pending(&self) -> usize {
        self.pending.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metric::Metric;
    use crate::query::Granularity;
    use crate::store::tests::sample;

    fn power(secs: i64) -> Sample {
        sample(secs, &[(Metric::cpu_power(), secs as f64)])
    }

    fn stored_seconds(telemetry: &Telemetry) -> Vec<i64> {
        telemetry
            .store()
            .query(
                &[Metric::cpu_power().key],
                Timestamp::EPOCH,
                Timestamp::from_secs(3600).unwrap(),
                Granularity::Raw,
                3600,
            )
            .unwrap()[0]
            .points
            .iter()
            .map(|p| p.ts.as_millis() / 1000)
            .collect()
    }

    #[test]
    fn telemetry_can_move_to_a_worker_thread() {
        fn assert_send<T: Send>() {}
        assert_send::<Telemetry>();
    }

    #[test]
    fn samples_reach_the_ring_at_once_and_the_store_on_flush() {
        let mut telemetry = Telemetry::new(Store::open_in_memory().unwrap());
        telemetry.record(power(1));
        telemetry.record(power(2));
        telemetry.record(Sample::new(Timestamp::from_secs(3).unwrap()));
        assert_eq!(telemetry.ring().len(), 3);
        assert_eq!(telemetry.pending(), 2, "empty samples are not stored");
        assert!(telemetry.store().metrics().is_empty());

        assert_eq!(telemetry.flush().unwrap(), 2);
        assert_eq!(telemetry.flush().unwrap(), 0);
        assert_eq!(stored_seconds(&telemetry), vec![1, 2]);
    }

    #[test]
    fn backlog_is_bounded() {
        let mut telemetry = Telemetry::new(Store::open_in_memory().unwrap()).with_max_pending(3);
        for secs in 0..5 {
            telemetry.record(power(secs));
        }
        assert_eq!(telemetry.pending(), 3);
        telemetry.flush().unwrap();
        assert_eq!(stored_seconds(&telemetry), vec![2, 3, 4]);
    }

    #[test]
    fn failed_flush_keeps_the_backlog() {
        let mut telemetry = Telemetry::new(Store::open_in_memory().unwrap());
        telemetry.record(power(1));
        let conn = &telemetry.store_mut().conn;
        conn.pragma_update(None, "query_only", true).unwrap();
        assert!(telemetry.flush().is_err());
        assert_eq!(telemetry.pending(), 1);

        telemetry
            .store_mut()
            .conn
            .pragma_update(None, "query_only", false)
            .unwrap();
        assert_eq!(telemetry.flush().unwrap(), 1);
        assert_eq!(telemetry.pending(), 0);
    }

    #[test]
    fn maintenance_flushes_before_rolling_up() {
        let mut telemetry = Telemetry::new(Store::open_in_memory().unwrap()).with_ring_capacity(10);
        for secs in 0..60 {
            telemetry.record(power(secs));
        }
        assert_eq!(telemetry.ring().len(), 10);
        let report = telemetry
            .maintain(Timestamp::from_secs(61).unwrap())
            .unwrap();
        assert_eq!(report.flushed, 60);
        assert_eq!(report.rollup.minute_rows, 1);
        assert_eq!(report.pruned, PruneReport::default());
    }
}
