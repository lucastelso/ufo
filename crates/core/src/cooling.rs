//! Software fan curves (ADR-019): the boost of every fan left without one in the `custom`
//! platform profile.
//!
//! In that profile the firmware only adds the boost to a base speed, and on the G15 5530 the
//! base was the same from 39 to 54 °C. Something has to watch the temperature, so ufod does.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::fan_curve::FanScale;
use crate::safety::WatchdogPolicy;
use crate::thermal::{FanId, FanInfo};
use crate::units::{Celsius, FanBoost, Percent, TemperatureDelta};
use crate::watchdog::ThermalReading;

pub const MIN_POINTS: usize = 2;
pub const MAX_POINTS: usize = 8;
const MIN_TEMPERATURE_C: u8 = 20;
const MAX_TEMPERATURE_C: u8 = 100;

/// A fan slows down only once the temperature is this far below what asked for its speed.
const HYSTERESIS_C: f64 = 3.0;
/// Weight of one 1 Hz reading: CPU temperatures jump by 10 °C within a second.
const SMOOTHING: f64 = 0.25;
/// The controller moves in steps of this size, so small changes do not reach the hardware.
const STEP_PERCENT: u8 = 5;
const RISE_INTERVAL: Duration = Duration::from_secs(2);
const FALL_INTERVAL: Duration = Duration::from_secs(10);
const FALL_PERCENT: u8 = 10;
/// Whatever the curve says, the fans run at full boost this close to the watchdog threshold.
const FULL_BOOST_MARGIN: TemperatureDelta =
    const { TemperatureDelta::from_millidegrees_const(5_000) };

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CurveError {
    #[error("a fan curve needs {MIN_POINTS} to {MAX_POINTS} points, not {0}")]
    PointCount(usize),
    #[error("{0} °C is outside {MIN_TEMPERATURE_C}–{MAX_TEMPERATURE_C} °C")]
    Temperature(u8),
    #[error("the temperatures of a fan curve must increase from point to point")]
    TemperatureOrder,
    #[error("a fan curve cannot slow the fan down as the temperature rises")]
    Falling,
    #[error("unknown sensor {0:?}: use cpu, gpu or hottest")]
    UnknownSensor(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CurveSensor {
    Cpu,
    Gpu,
    /// The higher of both.
    Hottest,
}

impl CurveSensor {
    pub const fn as_str(self) -> &'static str {
        match self {
            CurveSensor::Cpu => "cpu",
            CurveSensor::Gpu => "gpu",
            CurveSensor::Hottest => "hottest",
        }
    }

    pub fn parse(value: &str) -> Result<Self, CurveError> {
        [Self::Cpu, Self::Gpu, Self::Hottest]
            .into_iter()
            .find(|sensor| sensor.as_str() == value)
            .ok_or_else(|| CurveError::UnknownSensor(value.to_owned()))
    }

    /// `None` when a temperature the curve depends on is missing.
    fn read(self, reading: ThermalReading) -> Option<Celsius> {
        match self {
            CurveSensor::Cpu => reading.cpu,
            CurveSensor::Gpu => reading.gpu,
            // Some machines lack one; losing one that was there trips the watchdog.
            CurveSensor::Hottest => reading.cpu.max(reading.gpu),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurvePoint {
    pub temperature_c: u8,
    pub boost: Percent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawCurve")]
pub struct FanCurve {
    fan: FanId,
    sensor: CurveSensor,
    points: Vec<CurvePoint>,
}

#[derive(Deserialize)]
struct RawCurve {
    fan: FanId,
    sensor: CurveSensor,
    points: Vec<CurvePoint>,
}

impl TryFrom<RawCurve> for FanCurve {
    type Error = CurveError;

    fn try_from(raw: RawCurve) -> Result<Self, Self::Error> {
        Self::new(raw.fan, raw.sensor, raw.points)
    }
}

impl FanCurve {
    pub fn new(
        fan: FanId,
        sensor: CurveSensor,
        points: Vec<CurvePoint>,
    ) -> Result<Self, CurveError> {
        if !(MIN_POINTS..=MAX_POINTS).contains(&points.len()) {
            return Err(CurveError::PointCount(points.len()));
        }
        if let Some(point) = points
            .iter()
            .find(|p| !(MIN_TEMPERATURE_C..=MAX_TEMPERATURE_C).contains(&p.temperature_c))
        {
            return Err(CurveError::Temperature(point.temperature_c));
        }
        for pair in points.windows(2) {
            if pair[0].temperature_c >= pair[1].temperature_c {
                return Err(CurveError::TemperatureOrder);
            }
            if pair[0].boost > pair[1].boost {
                return Err(CurveError::Falling);
            }
        }
        Ok(Self {
            fan,
            sensor,
            points,
        })
    }

    /// The curve of a fan nobody configured: quiet at the temperatures of light use, full boost
    /// well before the watchdog. The label tells what the fan cools; without one it follows
    /// whatever is hotter.
    pub fn default_for(fan: &FanInfo) -> Self {
        const CPU: [(u8, u8); 4] = [(60, 0), (70, 25), (80, 65), (87, 100)];
        const GPU: [(u8, u8); 4] = [(50, 0), (60, 25), (70, 65), (77, 100)];
        let label = fan
            .label
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let (sensor, points) = if label.contains("cpu") {
            (CurveSensor::Cpu, CPU)
        } else if label.contains("gpu") || label.contains("video") {
            (CurveSensor::Gpu, GPU)
        } else {
            (CurveSensor::Hottest, CPU)
        };
        Self {
            fan: fan.id,
            sensor,
            points: points
                .into_iter()
                .filter_map(|(temperature_c, boost)| {
                    Some(CurvePoint {
                        temperature_c,
                        boost: Percent::new(boost).ok()?,
                    })
                })
                .collect(),
        }
    }

    pub const fn fan(&self) -> FanId {
        self.fan
    }

    pub const fn sensor(&self) -> CurveSensor {
        self.sensor
    }

    pub fn points(&self) -> &[CurvePoint] {
        &self.points
    }

    /// The same curve after a change of [`FanScale`]: ufod 0.6.0 stored percentages of the
    /// kernel's range. Rounded up, so the fan never gets less than it used to.
    pub fn rescaled_from_kernel(&self, scale: FanScale) -> Self {
        if scale == FanScale::KERNEL {
            return self.clone();
        }
        let full = u32::from(scale.full().get());
        let points = self
            .points
            .iter()
            .map(|point| {
                let raw = FanScale::KERNEL.to_boost(point.boost);
                let percent = (u32::from(raw.get()) * 100).div_ceil(full).min(100);
                CurvePoint {
                    boost: Percent::new(u8::try_from(percent).unwrap_or(Percent::MAX))
                        .unwrap_or(point.boost),
                    ..*point
                }
            })
            .collect();
        Self {
            points,
            ..self.clone()
        }
    }

    /// Boost in percent, interpolated between the points and flat beyond them.
    fn boost_at(&self, degrees: f64) -> f64 {
        let value = |p: &CurvePoint| (f64::from(p.temperature_c), f64::from(p.boost.get()));
        let mut below = None;
        for (temperature, boost) in self.points.iter().map(value) {
            if degrees < temperature {
                let Some((low, start)) = below else {
                    return boost;
                };
                return start + (boost - start) * (degrees - low) / (temperature - low);
            }
            below = Some((temperature, boost));
        }
        below.map_or(100.0, |(_, boost)| boost)
    }

    /// [`Self::boost_at`] rounded up to a step of the controller.
    fn step_at(&self, degrees: f64) -> u8 {
        let steps = (self.boost_at(degrees) / f64::from(STEP_PERCENT)).ceil();
        // Within 0 to 100 by construction; the cast saturates.
        (steps as u8).saturating_mul(STEP_PERCENT).min(Percent::MAX)
    }
}

/// Follows a [`FanCurve`] for one fan: up quickly, down slowly.
#[derive(Debug, Clone, Default)]
pub struct FanDriver {
    smoothed: Option<f64>,
    /// Boost in percent, and since when.
    current: Option<(u8, Instant)>,
}

impl FanDriver {
    /// The boost the fan should have after this reading. The curve is in percent of `scale`.
    pub fn next(
        &mut self,
        curve: &FanCurve,
        scale: FanScale,
        reading: ThermalReading,
        watchdog: &WatchdogPolicy,
        now: Instant,
    ) -> FanBoost {
        let (percent, guard) = match self.next_percent(curve, reading, watchdog, now) {
            Some(percent) => (percent, false),
            None => (Percent::MAX, true),
        };
        if self.current.is_none_or(|(current, _)| current != percent) {
            self.current = Some((percent, now));
        }
        // The guardrails never trust the learned scale: a wrong one must not weaken them.
        match Percent::new(percent) {
            Ok(percent) if !guard => scale.to_boost(percent),
            _ => FanBoost::MAX,
        }
    }

    /// `None` when a guardrail asks for full boost.
    fn next_percent(
        &mut self,
        curve: &FanCurve,
        reading: ThermalReading,
        watchdog: &WatchdogPolicy,
        now: Instant,
    ) -> Option<u8> {
        let Some(degrees) = curve.sensor.read(reading).map(Celsius::as_degrees) else {
            // Blind, so on the safe side.
            self.smoothed = None;
            return None;
        };
        let smoothed = self
            .smoothed
            .map_or(degrees, |before| before + (degrees - before) * SMOOTHING);
        self.smoothed = Some(smoothed);
        if near_critical(reading, watchdog) {
            return None;
        }
        let Some((current, since)) = self.current else {
            return Some(curve.step_at(smoothed));
        };
        let held = now.saturating_duration_since(since);
        let wanted = curve.step_at(smoothed);
        if wanted > current {
            return Some(if held >= RISE_INTERVAL {
                wanted
            } else {
                current
            });
        }
        let lower = curve.step_at(smoothed + HYSTERESIS_C);
        if lower < current && held >= FALL_INTERVAL {
            return Some(lower.max(current.saturating_sub(FALL_PERCENT)));
        }
        Some(current)
    }
}

/// Either sensor counts, whatever the curve follows: the fans share the heat pipes.
fn near_critical(reading: ThermalReading, watchdog: &WatchdogPolicy) -> bool {
    let near = |temperature: Option<Celsius>, critical: Celsius| {
        temperature.is_some_and(|t| t >= critical.minus(FULL_BOOST_MARGIN))
    };
    near(reading.cpu, watchdog.cpu_critical_c) || near(reading.gpu, watchdog.gpu_critical_c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fan(label: Option<&str>) -> FanInfo {
        FanInfo {
            id: FanId::new(1).unwrap(),
            label: label.map(str::to_owned),
            max_rpm: None,
            boost_writable: true,
        }
    }

    fn points(values: &[(u8, u8)]) -> Vec<CurvePoint> {
        values
            .iter()
            .map(|(temperature_c, boost)| CurvePoint {
                temperature_c: *temperature_c,
                boost: Percent::new(*boost).unwrap(),
            })
            .collect()
    }

    fn curve(values: &[(u8, u8)]) -> Result<FanCurve, CurveError> {
        FanCurve::new(FanId::new(1).unwrap(), CurveSensor::Cpu, points(values))
    }

    fn at(cpu: f64) -> ThermalReading {
        ThermalReading {
            cpu: Some(Celsius::from_degrees(cpu).unwrap()),
            gpu: Some(Celsius::from_degrees(45.0).unwrap()),
        }
    }

    struct Run {
        driver: FanDriver,
        curve: FanCurve,
        now: Instant,
    }

    /// The G15 5530: full speed from a raw boost of 100.
    const G15: FanScale = FanScale::new_const(100);

    impl Run {
        fn new(values: &[(u8, u8)]) -> Self {
            Self {
                driver: FanDriver::default(),
                curve: curve(values).unwrap(),
                now: Instant::now(),
            }
        }

        /// Feeds `reading` for `seconds` and returns the raw boost after them.
        fn raw(&mut self, reading: ThermalReading, seconds: u32) -> FanBoost {
            let mut last = FanBoost::MIN;
            for _ in 0..seconds {
                self.now += Duration::from_secs(1);
                last = self.driver.next(
                    &self.curve,
                    G15,
                    reading,
                    &WatchdogPolicy::default(),
                    self.now,
                );
            }
            last
        }

        /// The same, in percent of the scale.
        fn feed(&mut self, reading: ThermalReading, seconds: u32) -> u8 {
            G15.to_percent(self.raw(reading, seconds)).get()
        }
    }

    #[test]
    fn curves_are_validated() {
        assert_eq!(curve(&[(50, 0)]), Err(CurveError::PointCount(1)));
        assert_eq!(
            curve(&[(50, 10), (50, 20)]),
            Err(CurveError::TemperatureOrder)
        );
        assert_eq!(curve(&[(50, 30), (60, 20)]), Err(CurveError::Falling));
        assert_eq!(
            curve(&[(10, 0), (60, 20)]),
            Err(CurveError::Temperature(10))
        );
        assert!(curve(&[(50, 20), (60, 20)]).is_ok(), "flat is fine");
        assert!(CurveSensor::parse("ambient").is_err());
        let stored = |second: u8| {
            let curve = format!(
                "fan = 1\nsensor = \"cpu\"\npoints = [{{ temperature_c = 60, boost = 50 }}, \
                 {{ temperature_c = 70, boost = {second} }}]"
            );
            toml::from_str::<FanCurve>(&curve)
        };
        assert!(stored(60).is_ok());
        assert!(stored(0).is_err(), "a stored curve is checked too");
    }

    #[test]
    fn curves_of_ufod_0_6_are_rescaled_without_slowing_the_fan() {
        let old = curve(&[(50, 0), (60, 25), (68, 45), (71, 100)]).unwrap();
        let new = old.rescaled_from_kernel(G15);
        let boosts: Vec<u8> = new.points().iter().map(|p| p.boost.get()).collect();
        assert_eq!(boosts, [0, 64, 100, 100]);
        assert_eq!(
            FanCurve::new(new.fan(), new.sensor(), new.points().to_vec()),
            Ok(new.clone())
        );
        assert_eq!(old.rescaled_from_kernel(FanScale::KERNEL), old);
    }

    #[test]
    fn default_curves_are_valid_and_match_the_label() {
        for (label, sensor) in [
            (Some("CPU Fan"), CurveSensor::Cpu),
            (Some("GPU Fan"), CurveSensor::Gpu),
            (Some("Video Fan"), CurveSensor::Gpu),
            (None, CurveSensor::Hottest),
        ] {
            let default = FanCurve::default_for(&fan(label));
            assert_eq!(default.sensor(), sensor);
            assert_eq!(
                FanCurve::new(default.fan(), sensor, default.points().to_vec()),
                Ok(default.clone())
            );
            assert_eq!(default.boost_at(95.0), 100.0);
        }
    }

    #[test]
    fn boost_is_interpolated_and_flat_beyond_the_ends() {
        let curve = curve(&[(50, 10), (70, 30), (80, 100)]).unwrap();
        for (degrees, boost) in [
            (20.0, 10.0),
            (50.0, 10.0),
            (60.0, 20.0),
            (75.0, 65.0),
            (99.0, 100.0),
        ] {
            assert!((curve.boost_at(degrees) - boost).abs() < 1e-9, "{degrees}");
        }
        assert_eq!(curve.step_at(61.0), 25, "rounded up to a step");
    }

    #[test]
    fn fans_speed_up_at_once_and_slow_down_in_steps() {
        let mut run = Run::new(&[(50, 0), (90, 80)]);
        assert_eq!(run.feed(at(50.0), 1), 0);
        assert_eq!(run.feed(at(80.0), 30), 60);
        assert_eq!(run.feed(at(78.5), 60), 60, "within the hysteresis");
        assert_eq!(run.feed(at(50.0), 9), 50, "one step down");
        assert_eq!(run.feed(at(50.0), 2), 40, "and the next 10 s later");
        assert_eq!(
            run.feed(at(50.0), 60),
            10,
            "3 °C above 50 rounds up to a step"
        );
    }

    #[test]
    fn a_short_peak_barely_moves_the_fan() {
        let mut run = Run::new(&[(50, 0), (90, 80)]);
        run.feed(at(60.0), 30);
        assert!(run.feed(at(75.0), 1) <= 30);
    }

    #[test]
    fn the_curve_cannot_keep_the_fans_slow_when_it_gets_critical() {
        let mut run = Run::new(&[(50, 0), (60, 0)]);
        assert_eq!(run.feed(at(89.0), 30), 0);
        assert_eq!(
            run.raw(at(90.0), 1),
            FanBoost::MAX,
            "5 °C below the 95 °C threshold, whatever the scale says"
        );
        let gpu_hot = ThermalReading {
            gpu: Some(Celsius::from_degrees(82.0).unwrap()),
            ..at(50.0)
        };
        let mut run = Run::new(&[(50, 0), (60, 0)]);
        assert_eq!(run.feed(gpu_hot, 1), 100, "the other chip counts too");
    }

    #[test]
    fn a_missing_sensor_means_full_boost() {
        let mut run = Run::new(&[(50, 0), (90, 80)]);
        run.feed(at(50.0), 5);
        let blind = ThermalReading {
            cpu: None,
            ..at(50.0)
        };
        assert_eq!(run.raw(blind, 1), FanBoost::MAX);
        assert_eq!(run.feed(at(50.0), 5), 100, "and it comes down slowly");

        let mut run = Run::new(&[(50, 0), (90, 100)]);
        assert_eq!(run.raw(at(95.0), 1), FanBoost::MAX);
        let mut run = Run::new(&[(50, 0), (80, 100)]);
        assert_eq!(
            run.raw(at(85.0), 1),
            FanBoost::new(100),
            "the curve itself stops at full speed"
        );

        let only_cpu = ThermalReading {
            gpu: None,
            ..at(70.0)
        };
        assert_eq!(CurveSensor::Hottest.read(only_cpu), only_cpu.cpu);
        assert_eq!(CurveSensor::Hottest.read(ThermalReading::default()), None);
    }
}
