//! Discrete state changes (profiles, power source, experiments, watchdog, external
//! overrides), stored next to the time series so the UI can annotate charts.

use std::fmt;
use std::str::FromStr;

use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::error::TelemetryError;
use crate::store::Store;
use crate::time::Timestamp;

/// Event kinds. The string forms are stored in the database and must not change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    DaemonStarted,
    ProfileApplied,
    ThermalProfileChanged,
    PowerSourceChanged,
    ExperimentStarted,
    ExperimentEnded,
    WatchdogTripped,
    ExternalOverride,
    Contended,
    BootRestore,
}

impl EventKind {
    pub const ALL: [EventKind; 10] = [
        EventKind::DaemonStarted,
        EventKind::ProfileApplied,
        EventKind::ThermalProfileChanged,
        EventKind::PowerSourceChanged,
        EventKind::ExperimentStarted,
        EventKind::ExperimentEnded,
        EventKind::WatchdogTripped,
        EventKind::ExternalOverride,
        EventKind::Contended,
        EventKind::BootRestore,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            EventKind::DaemonStarted => "daemon_started",
            EventKind::ProfileApplied => "profile_applied",
            EventKind::ThermalProfileChanged => "thermal_profile_changed",
            EventKind::PowerSourceChanged => "power_source_changed",
            EventKind::ExperimentStarted => "experiment_started",
            EventKind::ExperimentEnded => "experiment_ended",
            EventKind::WatchdogTripped => "watchdog_tripped",
            EventKind::ExternalOverride => "external_override",
            EventKind::Contended => "contended",
            EventKind::BootRestore => "boot_restore",
        }
    }
}

impl FromStr for EventKind {
    type Err = TelemetryError;

    fn from_str(kind: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|k| k.as_str() == kind)
            .ok_or_else(|| TelemetryError::UnknownEventKind(kind.to_owned()))
    }
}

impl fmt::Display for EventKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub ts: Timestamp,
    pub kind: EventKind,
    pub detail: String,
}

impl Event {
    pub const MAX_DETAIL_BYTES: usize = 1024;

    /// Details longer than [`Self::MAX_DETAIL_BYTES`] are cut at a character boundary.
    pub fn new(ts: Timestamp, kind: EventKind, detail: impl Into<String>) -> Self {
        let mut detail = detail.into();
        if detail.len() > Self::MAX_DETAIL_BYTES {
            let end = detail.floor_char_boundary(Self::MAX_DETAIL_BYTES);
            detail.truncate(end);
        }
        Self { ts, kind, detail }
    }
}

impl Store {
    /// Events are rare and matter after a crash, so each one is committed immediately.
    pub fn record_event(&mut self, event: &Event) -> Result<(), TelemetryError> {
        self.conn.execute(
            "INSERT INTO events (ts, kind, detail) VALUES (?1, ?2, ?3)",
            params![event.ts.as_millis(), event.kind.as_str(), event.detail],
        )?;
        Ok(())
    }

    /// Events with `ts >= since`, oldest first (ties in insertion order), at most `limit`.
    pub fn events(&self, since: Timestamp, limit: usize) -> Result<Vec<Event>, TelemetryError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT ts, kind, detail FROM events WHERE ts >= ?1 ORDER BY ts, id LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![since.as_millis(), i64::try_from(limit).unwrap_or(i64::MAX)],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )?;
        rows.map(|row| {
            let (ts, kind, detail) = row?;
            Ok(Event {
                ts: Timestamp::from_millis(ts)?,
                kind: kind.parse()?,
                detail,
            })
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rollup::Retention;

    fn secs(secs: i64) -> Timestamp {
        Timestamp::from_secs(secs).unwrap()
    }

    #[test]
    fn kinds_round_trip_through_their_stored_names() {
        for kind in EventKind::ALL {
            assert_eq!(kind.as_str().parse::<EventKind>().unwrap(), kind);
        }
        assert!("reboot".parse::<EventKind>().is_err());
    }

    #[test]
    fn events_are_paged_by_time() {
        let mut store = Store::open_in_memory().unwrap();
        for (ts, kind, detail) in [
            (10, EventKind::DaemonStarted, "ufod 0.1.0"),
            (20, EventKind::ExperimentStarted, "pl1=35 W pl2=45 W"),
            (20, EventKind::ExperimentEnded, "rolled back: timeout"),
            (30, EventKind::WatchdogTripped, "cpu 96 °C for 10 s"),
        ] {
            store
                .record_event(&Event::new(secs(ts), kind, detail))
                .unwrap();
        }
        let page = store.events(secs(20), 2).unwrap();
        assert_eq!(
            page.iter().map(|e| e.kind).collect::<Vec<_>>(),
            vec![EventKind::ExperimentStarted, EventKind::ExperimentEnded]
        );
        assert_eq!(store.events(secs(0), 100).unwrap().len(), 4);
        assert_eq!(store.events(secs(31), 100).unwrap(), vec![]);
    }

    #[test]
    fn long_details_are_truncated_at_a_character_boundary() {
        let event = Event::new(secs(1), EventKind::ExternalOverride, "é".repeat(600));
        assert!(event.detail.len() <= Event::MAX_DETAIL_BYTES);
        assert_eq!(event.detail.chars().count(), 512);
    }

    #[test]
    fn old_events_are_pruned() {
        let mut store = Store::open_in_memory().unwrap();
        let now = secs(400 * 86_400);
        let cutoff = now.saturating_sub(Retention::default().events);
        store
            .record_event(&Event::new(
                Timestamp::from_millis(cutoff.as_millis() - 1).unwrap(),
                EventKind::BootRestore,
                "",
            ))
            .unwrap();
        store
            .record_event(&Event::new(cutoff, EventKind::BootRestore, ""))
            .unwrap();
        let report = store.prune(now, &Retention::default()).unwrap();
        assert_eq!(report.events, 1);
        assert_eq!(store.events(Timestamp::EPOCH, 10).unwrap().len(), 1);
    }
}
