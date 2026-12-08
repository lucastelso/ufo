//! Fixed-capacity buffer of the most recent samples, serving live views without touching the
//! database.

use std::collections::VecDeque;

use crate::metric::Sample;
use crate::time::Timestamp;

#[derive(Debug, Clone)]
pub struct RingBuffer {
    samples: VecDeque<Sample>,
    capacity: usize,
}

impl RingBuffer {
    /// One hour at 1 Hz.
    pub const DEFAULT_CAPACITY: usize = 3600;

    /// A capacity of zero is raised to one.
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            samples: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    pub fn push(&mut self, sample: Sample) {
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    /// Samples with `ts >= from`, oldest first.
    pub fn since(&self, from: Timestamp) -> impl Iterator<Item = &Sample> {
        self.samples.iter().filter(move |s| s.ts >= from)
    }

    pub fn latest(&self) -> Option<&Sample> {
        self.samples.back()
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }
}

impl Default for RingBuffer {
    fn default() -> Self {
        Self::new(Self::DEFAULT_CAPACITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(secs: i64) -> Sample {
        Sample::new(Timestamp::from_secs(secs).unwrap())
    }

    #[test]
    fn evicts_the_oldest_sample_when_full() {
        let mut ring = RingBuffer::new(3);
        for secs in 0..5 {
            ring.push(sample(secs));
        }
        assert_eq!(ring.len(), 3);
        let kept: Vec<i64> = ring
            .since(Timestamp::EPOCH)
            .map(|s| s.ts.as_millis() / 1000)
            .collect();
        assert_eq!(kept, vec![2, 3, 4]);
        assert_eq!(ring.latest().unwrap().ts, Timestamp::from_secs(4).unwrap());
    }

    #[test]
    fn since_filters_by_timestamp() {
        let mut ring = RingBuffer::default();
        assert!(ring.is_empty());
        assert_eq!(ring.capacity(), 3600);
        for secs in 0..10 {
            ring.push(sample(secs));
        }
        assert_eq!(ring.since(Timestamp::from_secs(7).unwrap()).count(), 3);
        assert_eq!(ring.since(Timestamp::from_secs(60).unwrap()).count(), 0);
    }

    #[test]
    fn zero_capacity_keeps_the_latest_sample() {
        let mut ring = RingBuffer::new(0);
        ring.push(sample(1));
        ring.push(sample(2));
        assert_eq!(ring.len(), 1);
        assert_eq!(ring.latest().unwrap().ts, Timestamp::from_secs(2).unwrap());
    }
}
