//! Conversion of hardware snapshots into telemetry samples and wire DTOs.

use ufo_core::dbus::{EventDto, MetricDto, MetricValueDto, PointDto, SampleDto, SeriesDto};
use ufo_core::units::Celsius;
use ufo_telemetry::{Event, Metric, Sample, Series, Timestamp};

use crate::actor::HardwareSnapshot;

fn celsius(value: Celsius) -> f64 {
    value.as_degrees()
}

/// Builds the telemetry sample for one tick. Missing readings are simply absent.
pub fn to_sample(ts: Timestamp, snapshot: &HardwareSnapshot) -> Sample {
    let mut sample = Sample::new(ts);
    sample.profile = snapshot.thermal_profile;
    sample.power_source = snapshot.power_source;
    let gpu_power = snapshot
        .gpu
        .as_ref()
        .and_then(|g| g.reading)
        .and_then(|r| r.power);
    let mut readings: Vec<(Metric, f64)> = Vec::new();
    readings.extend(
        snapshot
            .cpu_temperature
            .map(|t| (Metric::cpu_temperature(), celsius(t))),
    );
    readings.extend(
        snapshot
            .gpu_temperature
            .map(|t| (Metric::gpu_temperature(), celsius(t))),
    );
    readings.extend(
        snapshot
            .cpu_power
            .map(|w| (Metric::cpu_power(), w.as_watts())),
    );
    readings.extend(gpu_power.map(|w| (Metric::gpu_power(), w.as_watts())));
    for fan in &snapshot.fans {
        readings.extend(
            fan.rpm
                .map(|rpm| (Metric::fan_rpm(fan.id), f64::from(rpm.get()))),
        );
        readings.extend(
            fan.percent
                .map(|pct| (Metric::fan_percent(fan.id), f64::from(pct.get()))),
        );
    }
    for (metric, value) in readings {
        // Values come from validated newtypes, so they are always finite.
        if let Err(error) = sample.record(metric, value) {
            tracing::debug!(%error, "sample value dropped");
        }
    }
    sample
}

pub fn sample_dto(sample: &Sample) -> SampleDto {
    SampleDto {
        ts_ms: sample.ts.as_millis(),
        values: sample
            .readings()
            .iter()
            .map(|r| MetricValueDto {
                key: r.metric.key.to_string(),
                value: r.value,
            })
            .collect(),
        profile: sample
            .profile
            .map(|p| p.as_kernel_str().to_owned())
            .unwrap_or_default(),
        power_source: sample
            .power_source
            .map(|p| p.to_string())
            .unwrap_or_default(),
    }
}

pub fn series_dto(series: Series) -> SeriesDto {
    SeriesDto {
        key: series.metric.key.to_string(),
        unit: series.metric.unit.to_string(),
        granularity: series.granularity.to_string(),
        points: series
            .points
            .into_iter()
            .map(|p| PointDto {
                ts_ms: p.ts.as_millis(),
                avg: p.avg,
                min: p.min,
                max: p.max,
                count: p.count,
            })
            .collect(),
    }
}

pub fn event_dto(event: Event) -> EventDto {
    EventDto {
        ts_ms: event.ts.as_millis(),
        kind: event.kind.to_string(),
        detail: event.detail,
    }
}

pub fn metric_dto(metric: &Metric) -> MetricDto {
    MetricDto {
        key: metric.key.to_string(),
        unit: metric.unit.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::{FanSnapshot, GpuSnapshot};
    use ufo_core::gpu::GpuReading;
    use ufo_core::power::PowerSource;
    use ufo_core::thermal::{FanId, ThermalProfile};
    use ufo_core::units::{Percent, Rpm, Watts};

    #[test]
    fn snapshot_becomes_a_sample_with_the_contract_keys() {
        let snapshot = HardwareSnapshot {
            thermal_profile: Some(ThermalProfile::Balanced),
            power_source: Some(PowerSource::Battery),
            cpu_temperature: Some(Celsius::from_degrees(56.0).unwrap()),
            gpu_temperature: Some(Celsius::from_degrees(44.5).unwrap()),
            cpu_power: Some(Watts::from_watts(12.25).unwrap()),
            fans: vec![FanSnapshot {
                id: FanId::new(1).unwrap(),
                rpm: Some(Rpm::new(2400).unwrap()),
                percent: Some(Percent::new(50).unwrap()),
                boost: None,
            }],
            gpu: Some(GpuSnapshot {
                runtime_suspended: false,
                reading: Some(GpuReading {
                    power: Some(Watts::from_watts(8.5).unwrap()),
                    ..GpuReading::default()
                }),
            }),
            ..HardwareSnapshot::default()
        };
        let sample = to_sample(Timestamp::from_secs(10).unwrap(), &snapshot);
        let dto = sample_dto(&sample);
        let values: Vec<(&str, f64)> = dto
            .values
            .iter()
            .map(|v| (v.key.as_str(), v.value))
            .collect();
        assert_eq!(
            values,
            vec![
                ("cpu.temp", 56.0),
                ("gpu.temp", 44.5),
                ("cpu.power", 12.25),
                ("gpu.power", 8.5),
                ("fan.1.rpm", 2400.0),
                ("fan.1.pct", 50.0),
            ]
        );
        assert_eq!(
            (dto.ts_ms, dto.profile.as_str(), dto.power_source.as_str()),
            (10_000, "balanced", "battery")
        );
    }

    #[test]
    fn empty_snapshot_has_no_values_and_blank_state() {
        let sample = to_sample(Timestamp::EPOCH, &HardwareSnapshot::default());
        let dto = sample_dto(&sample);
        assert!(dto.values.is_empty());
        assert_eq!((dto.profile.as_str(), dto.power_source.as_str()), ("", ""));
    }
}
