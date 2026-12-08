//! Time-series queries over raw samples and rollups.

use std::fmt;
use std::str::FromStr;

use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::error::TelemetryError;
use crate::metric::{Metric, MetricKey};
use crate::store::{HOUR_MS, MINUTE_MS, Store};
use crate::time::Timestamp;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Granularity {
    #[serde(rename = "raw")]
    Raw,
    #[serde(rename = "1m")]
    Minute,
    #[serde(rename = "5m")]
    FiveMinutes,
    #[serde(rename = "15m")]
    FifteenMinutes,
    #[serde(rename = "1h")]
    Hour,
}

impl Granularity {
    pub const ALL: [Granularity; 5] = [
        Granularity::Raw,
        Granularity::Minute,
        Granularity::FiveMinutes,
        Granularity::FifteenMinutes,
        Granularity::Hour,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Granularity::Raw => "raw",
            Granularity::Minute => "1m",
            Granularity::FiveMinutes => "5m",
            Granularity::FifteenMinutes => "15m",
            Granularity::Hour => "1h",
        }
    }

    /// Bucket width in milliseconds; raw samples have none.
    const fn width_ms(self) -> Option<i64> {
        match self {
            Granularity::Raw => None,
            Granularity::Minute => Some(MINUTE_MS),
            Granularity::FiveMinutes => Some(5 * MINUTE_MS),
            Granularity::FifteenMinutes => Some(15 * MINUTE_MS),
            Granularity::Hour => Some(HOUR_MS),
        }
    }

    const fn source(self) -> Source {
        match self {
            Granularity::Raw => Source::Table(RAW),
            Granularity::Minute => Source::Table(MINUTES),
            Granularity::Hour => Source::Table(HOURS),
            Granularity::FiveMinutes => Source::RegroupedMinutes {
                width_ms: 5 * MINUTE_MS,
            },
            Granularity::FifteenMinutes => Source::RegroupedMinutes {
                width_ms: 15 * MINUTE_MS,
            },
        }
    }
}

enum Source {
    Table(&'static str),
    RegroupedMinutes { width_ms: i64 },
}

impl FromStr for Granularity {
    type Err = TelemetryError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|g| g.as_str() == value)
            .ok_or_else(|| TelemetryError::UnknownGranularity(value.to_owned()))
    }
}

impl fmt::Display for Granularity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One bucket (or one raw sample, with `avg = min = max` and `count = 1`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    /// Bucket start.
    pub ts: Timestamp,
    pub avg: f64,
    pub min: f64,
    pub max: f64,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Series {
    pub metric: Metric,
    pub granularity: Granularity,
    pub points: Vec<Point>,
}

const RAW: &str = "
    SELECT ts, value, value, value, 1 FROM samples_raw
    WHERE metric_id = ?1 AND ts >= ?2 AND ts < ?3 ORDER BY ts LIMIT ?4";
const MINUTES: &str = "
    SELECT ts, avg, min, max, count FROM samples_1m
    WHERE metric_id = ?1 AND ts >= ?2 AND ts < ?3 ORDER BY ts LIMIT ?4";
const HOURS: &str = "
    SELECT ts, avg, min, max, count FROM samples_1h
    WHERE metric_id = ?1 AND ts >= ?2 AND ts < ?3 ORDER BY ts LIMIT ?4";
/// 5- and 15-minute buckets, built from minutes with count-weighted averages.
const REGROUPED_MINUTES: &str = "
    SELECT ts - ts % ?5 AS bucket, sum(avg * count) / sum(count), min(min), max(max), sum(count)
    FROM samples_1m
    WHERE metric_id = ?1 AND ts >= ?2 AND ts < ?3
    GROUP BY bucket ORDER BY bucket LIMIT ?4";

impl Store {
    /// Points of each metric whose bucket overlaps `[from, to)`, oldest first.
    ///
    /// Buckets are aligned to the Unix epoch and only complete buckets exist in the rollups,
    /// so recent data is served by `raw` (or by the ring buffer). A series with more than
    /// `max_points` points is an error rather than being truncated.
    pub fn query(
        &self,
        keys: &[MetricKey],
        from: Timestamp,
        to: Timestamp,
        granularity: Granularity,
        max_points: usize,
    ) -> Result<Vec<Series>, TelemetryError> {
        if from > to {
            return Err(TelemetryError::InvertedRange {
                from: from.as_millis(),
                to: to.as_millis(),
            });
        }
        let start = granularity
            .width_ms()
            .map_or(from, |width| from.floor_to(width));
        let limit = i64::try_from(max_points.saturating_add(1)).unwrap_or(i64::MAX);
        keys.iter()
            .map(|key| {
                let (id, metric) = self.metric(key)?;
                let window = (id, start.as_millis(), to.as_millis(), limit);
                let rows: Vec<PointRow> = match granularity.source() {
                    Source::Table(sql) => {
                        let mut stmt = self.conn.prepare_cached(sql)?;
                        stmt.query_map(params![window.0, window.1, window.2, window.3], point_row)?
                            .collect::<Result<_, _>>()?
                    }
                    Source::RegroupedMinutes { width_ms } => {
                        let mut stmt = self.conn.prepare_cached(REGROUPED_MINUTES)?;
                        stmt.query_map(
                            params![window.0, window.1, window.2, window.3, width_ms],
                            point_row,
                        )?
                        .collect::<Result<_, _>>()?
                    }
                };
                if rows.len() > max_points {
                    return Err(TelemetryError::TooManyPoints {
                        metric: key.to_string(),
                        limit: max_points,
                    });
                }
                let points = rows
                    .into_iter()
                    .map(|(ts, avg, min, max, count)| {
                        Ok(Point {
                            ts: Timestamp::from_millis(ts)?,
                            avg,
                            min,
                            max,
                            count: u64::try_from(count).unwrap_or(0),
                        })
                    })
                    .collect::<Result<Vec<_>, TelemetryError>>()?;
                Ok(Series {
                    metric,
                    granularity,
                    points,
                })
            })
            .collect()
    }
}

type PointRow = (i64, f64, f64, f64, i64);

fn point_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PointRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metric::Sample;
    use crate::store::tests::sample;

    fn secs(secs: i64) -> Timestamp {
        Timestamp::from_secs(secs).unwrap()
    }

    fn cpu() -> Vec<MetricKey> {
        vec![Metric::cpu_power().key]
    }

    /// Two hours of CPU power: value = minute index, one sample per second.
    fn store_with_two_hours() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        let samples: Vec<Sample> = (0..7200)
            .map(|s| sample(s, &[(Metric::cpu_power(), (s / 60) as f64)]))
            .collect();
        store.insert(&samples).unwrap();
        store.rollup(secs(7200)).unwrap();
        store
    }

    #[test]
    fn granularities_parse_from_their_names() {
        for granularity in Granularity::ALL {
            assert_eq!(
                granularity.as_str().parse::<Granularity>().unwrap(),
                granularity
            );
        }
        assert!("2m".parse::<Granularity>().is_err());
    }

    #[test]
    fn raw_range_is_half_open() {
        let store = store_with_two_hours();
        let series = store
            .query(&cpu(), secs(10), secs(20), Granularity::Raw, 100)
            .unwrap();
        let points = &series[0].points;
        assert_eq!(points.len(), 10);
        assert_eq!(points[0].ts, secs(10));
        assert_eq!(points[9].ts, secs(19));
        assert_eq!(points[0].count, 1);
        assert_eq!(series[0].metric, Metric::cpu_power());
    }

    #[test]
    fn rollup_levels_are_served_from_their_tables() {
        let store = store_with_two_hours();
        let minutes = store
            .query(&cpu(), secs(0), secs(7200), Granularity::Minute, 1000)
            .unwrap();
        assert_eq!(minutes[0].points.len(), 120);
        assert_eq!(minutes[0].points[3].avg, 3.0);
        let hours = store
            .query(&cpu(), secs(0), secs(7200), Granularity::Hour, 10)
            .unwrap();
        let hour = hours[0].points[1];
        assert_eq!(
            (hour.min, hour.max, hour.avg, hour.count),
            (60.0, 119.0, 89.5, 3600)
        );
    }

    #[test]
    fn five_and_fifteen_minute_buckets_regroup_minutes() {
        let store = store_with_two_hours();
        let five = store
            .query(&cpu(), secs(0), secs(3600), Granularity::FiveMinutes, 100)
            .unwrap();
        assert_eq!(five[0].points.len(), 12);
        let second = five[0].points[1];
        assert_eq!(second.ts, secs(300));
        assert_eq!(
            (second.avg, second.min, second.max, second.count),
            (7.0, 5.0, 9.0, 300)
        );
        let fifteen = store
            .query(
                &cpu(),
                secs(0),
                secs(3600),
                Granularity::FifteenMinutes,
                100,
            )
            .unwrap();
        assert_eq!(fifteen[0].points.len(), 4);
        assert_eq!(fifteen[0].points[0].avg, 7.0);
    }

    #[test]
    fn the_bucket_containing_from_is_included_whole() {
        let store = store_with_two_hours();
        let five = store
            .query(&cpu(), secs(420), secs(600), Granularity::FiveMinutes, 100)
            .unwrap();
        let first = five[0].points[0];
        assert_eq!(first.ts, secs(300));
        assert_eq!(first.count, 300);
    }

    #[test]
    fn too_many_points_is_an_error() {
        let store = store_with_two_hours();
        assert!(
            store
                .query(&cpu(), secs(0), secs(60), Granularity::Raw, 60)
                .is_ok()
        );
        assert!(matches!(
            store.query(&cpu(), secs(0), secs(61), Granularity::Raw, 60),
            Err(TelemetryError::TooManyPoints { limit: 60, .. })
        ));
    }

    #[test]
    fn invalid_requests_are_rejected() {
        let store = store_with_two_hours();
        assert!(matches!(
            store.query(&cpu(), secs(10), secs(5), Granularity::Raw, 10),
            Err(TelemetryError::InvertedRange { .. })
        ));
        assert!(matches!(
            store.query(
                &[Metric::gpu_power().key],
                secs(0),
                secs(5),
                Granularity::Raw,
                10
            ),
            Err(TelemetryError::UnknownMetric(_))
        ));
        assert!(
            store
                .query(&cpu(), secs(5), secs(5), Granularity::Raw, 10)
                .unwrap()[0]
                .points
                .is_empty()
        );
    }
}
