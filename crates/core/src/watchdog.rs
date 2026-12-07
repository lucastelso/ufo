//! Thermal watchdog: aborts custom settings when a temperature stays critical.
//!
//! The watchdog is armed only while an experiment or a custom profile is applied; firmware
//! profiles are protected by the firmware itself. Time is passed in explicitly so the state
//! machine can be tested deterministically.

use std::time::{Duration, Instant};

use crate::safety::WatchdogPolicy;
use crate::units::{Celsius, TemperatureDelta};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sensor {
    Cpu,
    Gpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ThermalReading {
    pub cpu: Option<Celsius>,
    pub gpu: Option<Celsius>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TripReason {
    Overheat {
        temperature: Celsius,
    },
    /// A monitored sensor stopped reporting while custom settings were active.
    SensorUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchdogTrip {
    pub sensor: Sensor,
    pub reason: TripReason,
    pub sustained: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchdogConfig {
    pub cpu_critical: Celsius,
    pub gpu_critical: Celsius,
    pub sustain: Duration,
    /// A sustained-overheat timer only resets once the temperature drops below
    /// `critical - hysteresis`, so brief dips just under the threshold do not hide a problem.
    pub hysteresis: TemperatureDelta,
    pub cooldown: Duration,
    pub monitor_cpu: bool,
    pub monitor_gpu: bool,
}

impl WatchdogConfig {
    pub fn from_policy(policy: &WatchdogPolicy, monitor_cpu: bool, monitor_gpu: bool) -> Self {
        Self {
            cpu_critical: policy.cpu_critical_c,
            gpu_critical: policy.gpu_critical_c,
            sustain: Duration::from_secs(u64::from(policy.sustain_s)),
            hysteresis: policy.hysteresis_c,
            cooldown: Duration::from_secs(u64::from(policy.cooldown_s)),
            monitor_cpu,
            monitor_gpu,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct SensorTracker {
    above_since: Option<Instant>,
    missing_since: Option<Instant>,
}

impl SensorTracker {
    fn observe(
        &mut self,
        value: Option<Celsius>,
        critical: Celsius,
        release: Celsius,
        sustain: Duration,
        now: Instant,
    ) -> Option<(TripReason, Duration)> {
        match value {
            Some(temperature) => {
                self.missing_since = None;
                if temperature >= critical {
                    let since = *self.above_since.get_or_insert(now);
                    let held = now.saturating_duration_since(since);
                    if held >= sustain {
                        return Some((TripReason::Overheat { temperature }, held));
                    }
                } else if temperature < release {
                    self.above_since = None;
                }
                None
            }
            None => {
                let since = *self.missing_since.get_or_insert(now);
                let held = now.saturating_duration_since(since);
                (held >= sustain).then_some((TripReason::SensorUnavailable, held))
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ThermalWatchdog {
    config: WatchdogConfig,
    armed: bool,
    cpu: SensorTracker,
    gpu: SensorTracker,
    cooldown_until: Option<Instant>,
}

impl ThermalWatchdog {
    pub fn new(config: WatchdogConfig) -> Self {
        Self {
            config,
            armed: false,
            cpu: SensorTracker::default(),
            gpu: SensorTracker::default(),
            cooldown_until: None,
        }
    }

    pub fn config(&self) -> &WatchdogConfig {
        &self.config
    }

    pub fn is_armed(&self) -> bool {
        self.armed
    }

    pub fn arm(&mut self) {
        if !self.armed {
            self.armed = true;
            self.reset_trackers();
        }
    }

    pub fn disarm(&mut self) {
        self.armed = false;
        self.reset_trackers();
    }

    /// True while new experiments must be refused after a trip.
    pub fn in_cooldown(&self, now: Instant) -> bool {
        self.cooldown_until.is_some_and(|until| now < until)
    }

    /// Recovery condition: the cooldown elapsed and every monitored temperature is below the
    /// release threshold (`critical - hysteresis`).
    pub fn can_rearm(&self, reading: ThermalReading, now: Instant) -> bool {
        if self.in_cooldown(now) {
            return false;
        }
        let cool = |value: Option<Celsius>, critical: Celsius, monitored: bool| {
            !monitored || value.is_some_and(|t| t < critical.minus(self.config.hysteresis))
        };
        cool(
            reading.cpu,
            self.config.cpu_critical,
            self.config.monitor_cpu,
        ) && cool(
            reading.gpu,
            self.config.gpu_critical,
            self.config.monitor_gpu,
        )
    }

    /// Feeds one sample. Returns the trip that must abort the custom settings, if any; after a
    /// trip the watchdog disarms itself and enters cooldown.
    pub fn observe(&mut self, reading: ThermalReading, now: Instant) -> Option<WatchdogTrip> {
        if !self.armed {
            return None;
        }
        let config = self.config;
        let mut trip = None;
        if config.monitor_cpu {
            let release = config.cpu_critical.minus(config.hysteresis);
            if let Some((reason, sustained)) = self.cpu.observe(
                reading.cpu,
                config.cpu_critical,
                release,
                config.sustain,
                now,
            ) {
                trip = Some(WatchdogTrip {
                    sensor: Sensor::Cpu,
                    reason,
                    sustained,
                });
            }
        }
        if config.monitor_gpu {
            let release = config.gpu_critical.minus(config.hysteresis);
            let gpu_trip = self.gpu.observe(
                reading.gpu,
                config.gpu_critical,
                release,
                config.sustain,
                now,
            );
            if trip.is_none()
                && let Some((reason, sustained)) = gpu_trip
            {
                trip = Some(WatchdogTrip {
                    sensor: Sensor::Gpu,
                    reason,
                    sustained,
                });
            }
        }
        if trip.is_some() {
            self.armed = false;
            self.reset_trackers();
            self.cooldown_until = Some(now + config.cooldown);
        }
        trip
    }

    fn reset_trackers(&mut self) {
        self.cpu = SensorTracker::default();
        self.gpu = SensorTracker::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::SafetyPolicy;

    fn c(degrees: f64) -> Celsius {
        Celsius::from_degrees(degrees).unwrap()
    }

    fn reading(cpu: f64, gpu: f64) -> ThermalReading {
        ThermalReading {
            cpu: Some(c(cpu)),
            gpu: Some(c(gpu)),
        }
    }

    fn armed_watchdog() -> ThermalWatchdog {
        let config = WatchdogConfig::from_policy(&SafetyPolicy::default().watchdog, true, true);
        let mut watchdog = ThermalWatchdog::new(config);
        watchdog.arm();
        watchdog
    }

    /// Feeds one sample per second for `seconds` samples starting at `start`.
    fn feed(
        watchdog: &mut ThermalWatchdog,
        start: Instant,
        seconds: std::ops::Range<u64>,
        sample: ThermalReading,
    ) -> Option<(u64, WatchdogTrip)> {
        for second in seconds {
            if let Some(trip) = watchdog.observe(sample, start + Duration::from_secs(second)) {
                return Some((second, trip));
            }
        }
        None
    }

    #[test]
    fn trips_after_ten_sustained_seconds_at_the_cpu_threshold() {
        let mut watchdog = armed_watchdog();
        let t0 = Instant::now();
        let (second, trip) = feed(&mut watchdog, t0, 0..30, reading(95.0, 60.0)).unwrap();
        assert_eq!(second, 10);
        assert_eq!(trip.sensor, Sensor::Cpu);
        assert_eq!(
            trip.reason,
            TripReason::Overheat {
                temperature: c(95.0)
            }
        );
        assert_eq!(trip.sustained, Duration::from_secs(10));
    }

    #[test]
    fn does_not_trip_below_threshold_or_for_short_spikes() {
        let mut watchdog = armed_watchdog();
        let t0 = Instant::now();
        assert!(feed(&mut watchdog, t0, 0..120, reading(94.9, 85.9)).is_none());
        assert!(feed(&mut watchdog, t0, 120..129, reading(99.0, 60.0)).is_none());
        assert!(feed(&mut watchdog, t0, 129..140, reading(80.0, 60.0)).is_none());
        assert!(watchdog.is_armed());
    }

    #[test]
    fn dips_inside_the_hysteresis_band_do_not_reset_the_timer() {
        let mut watchdog = armed_watchdog();
        let t0 = Instant::now();
        assert!(feed(&mut watchdog, t0, 0..5, reading(96.0, 60.0)).is_none());
        assert!(feed(&mut watchdog, t0, 5..7, reading(93.0, 60.0)).is_none());
        let (second, _) = feed(&mut watchdog, t0, 7..20, reading(96.0, 60.0)).unwrap();
        assert_eq!(
            second, 10,
            "the timer started at t=0 survives a dip to 93 °C"
        );
    }

    #[test]
    fn dropping_below_the_release_threshold_resets_the_timer() {
        let mut watchdog = armed_watchdog();
        let t0 = Instant::now();
        assert!(feed(&mut watchdog, t0, 0..5, reading(96.0, 60.0)).is_none());
        assert!(feed(&mut watchdog, t0, 5..6, reading(91.0, 60.0)).is_none());
        let (second, _) = feed(&mut watchdog, t0, 6..30, reading(96.0, 60.0)).unwrap();
        assert_eq!(second, 16);
    }

    #[test]
    fn gpu_threshold_trips_independently() {
        let mut watchdog = armed_watchdog();
        let t0 = Instant::now();
        let (second, trip) = feed(&mut watchdog, t0, 0..30, reading(70.0, 86.0)).unwrap();
        assert_eq!(second, 10);
        assert_eq!(trip.sensor, Sensor::Gpu);
    }

    #[test]
    fn missing_sensor_while_armed_trips() {
        let mut watchdog = armed_watchdog();
        let t0 = Instant::now();
        let missing_gpu = ThermalReading {
            cpu: Some(c(60.0)),
            gpu: None,
        };
        let (second, trip) = feed(&mut watchdog, t0, 0..30, missing_gpu).unwrap();
        assert_eq!(second, 10);
        assert_eq!(trip.sensor, Sensor::Gpu);
        assert_eq!(trip.reason, TripReason::SensorUnavailable);
    }

    #[test]
    fn unmonitored_sensor_is_ignored() {
        let config = WatchdogConfig::from_policy(&SafetyPolicy::default().watchdog, true, false);
        let mut watchdog = ThermalWatchdog::new(config);
        watchdog.arm();
        let no_gpu = ThermalReading {
            cpu: Some(c(60.0)),
            gpu: None,
        };
        assert!(feed(&mut watchdog, Instant::now(), 0..60, no_gpu).is_none());
    }

    #[test]
    fn disarmed_watchdog_never_trips() {
        let mut watchdog = armed_watchdog();
        watchdog.disarm();
        assert!(feed(&mut watchdog, Instant::now(), 0..60, reading(100.0, 99.0)).is_none());
    }

    #[test]
    fn rearming_resets_previous_progress() {
        let mut watchdog = armed_watchdog();
        let t0 = Instant::now();
        assert!(feed(&mut watchdog, t0, 0..8, reading(96.0, 60.0)).is_none());
        watchdog.disarm();
        watchdog.arm();
        let (second, _) = feed(&mut watchdog, t0, 8..30, reading(96.0, 60.0)).unwrap();
        assert_eq!(second, 18);
    }

    #[test]
    fn trip_disarms_and_starts_cooldown_then_recovers() {
        let mut watchdog = armed_watchdog();
        let t0 = Instant::now();
        let (second, _) = feed(&mut watchdog, t0, 0..30, reading(97.0, 60.0)).unwrap();
        let tripped_at = t0 + Duration::from_secs(second);
        assert!(!watchdog.is_armed());
        assert!(
            watchdog
                .observe(reading(99.0, 60.0), tripped_at + Duration::from_secs(1))
                .is_none()
        );

        assert!(watchdog.in_cooldown(tripped_at + Duration::from_secs(59)));
        assert!(!watchdog.can_rearm(reading(70.0, 60.0), tripped_at + Duration::from_secs(59)));

        let after = tripped_at + Duration::from_secs(60);
        assert!(!watchdog.in_cooldown(after));
        assert!(
            !watchdog.can_rearm(reading(93.0, 60.0), after),
            "still inside the hysteresis band"
        );
        assert!(watchdog.can_rearm(reading(91.0, 60.0), after));
        assert!(!watchdog.can_rearm(
            ThermalReading {
                cpu: Some(c(70.0)),
                gpu: None
            },
            after
        ));

        watchdog.arm();
        assert!(feed(&mut watchdog, after, 0..5, reading(70.0, 60.0)).is_none());
        assert!(watchdog.is_armed());
    }
}
