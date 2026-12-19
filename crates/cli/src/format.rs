//! Human-readable rendering of daemon data and errors.

use std::fmt::Write as _;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use ufo_core::dbus::client::{daemon_error, is_daemon_missing};
use ufo_core::dbus::{
    CapabilitiesDto, EventDto, FanCurveDto, GKeyDto, LimitsDto, ProfileDto, ProfileSpecDto,
    RaplLimitsDto, SampleDto, SeriesDto, StateDto,
};
use ufo_core::units::FanBoost;

use crate::scales::Scales;

pub fn watts(value: f64) -> String {
    if value.fract().abs() < 1e-9 {
        format!("{value:.0} W")
    } else {
        format!("{value:.1} W")
    }
}

pub fn fan_curves(curves: &[FanCurveDto]) -> String {
    let mut out = String::new();
    for curve in curves {
        let points: Vec<String> = curve
            .points
            .iter()
            .map(|p| format!("{} °C {} %", p.temperature_c, p.boost_percent))
            .collect();
        let origin = if curve.is_default { "default" } else { "yours" };
        let _ = writeln!(
            out,
            "fan {}  follows {} ({origin}): {}",
            curve.fan,
            curve.sensor,
            points.join(", ")
        );
    }
    out
}

pub fn g_key(key: &GKeyDto) -> String {
    match (key.enabled, key.available, key.problem.as_str()) {
        (_, false, _) => "this machine has no G key".to_owned(),
        (false, true, _) => "off: the G key does nothing in ufo".to_owned(),
        (true, true, "") => "on: the G key toggles G-Mode".to_owned(),
        (true, true, problem) => format!("on, but not working: {problem}"),
    }
}

/// Local wall-clock time of a Unix timestamp in milliseconds.
pub fn local_time(ts_ms: i64, pattern: &str) -> String {
    Timestamp::from_millisecond(ts_ms)
        .map(|ts| {
            ts.to_zoned_datetime(TimeZone::system())
                .strftime(pattern)
                .to_string()
        })
        .unwrap_or_else(|_| format!("{ts_ms} ms"))
}

pub fn date_time(ts_ms: i64) -> String {
    local_time(ts_ms, "%Y-%m-%d %H:%M:%S")
}

fn limits(limits: &RaplLimitsDto) -> String {
    match limits.pl2_w {
        Some(pl2) => format!("PL1 {} / PL2 {}", watts(limits.pl1_w), watts(pl2)),
        None => format!("PL1 {}", watts(limits.pl1_w)),
    }
}

/// Fan boosts show their percentage of the fan's scale next to the raw value.
pub fn describe_spec(spec: &ProfileSpecDto, scales: &Scales) -> String {
    let mut parts = Vec::new();
    if let Some(profile) = &spec.thermal_profile {
        parts.push(format!("profile {profile}"));
    }
    if let Some(cpu) = spec.cpu_limits {
        parts.push(format!(
            "PL1 {} / PL2 {}",
            watts(cpu.pl1_w),
            watts(cpu.pl2_w)
        ));
    }
    if let Some(turbo) = spec.turbo {
        parts.push(format!("turbo {}", if turbo { "on" } else { "off" }));
    }
    for fan in &spec.fan_boost {
        let percent = scales
            .of(fan.fan)
            .to_percent(FanBoost::new(fan.boost))
            .get();
        parts.push(format!("fan {} boost {} ({percent} %)", fan.fan, fan.boost));
    }
    if let Some(limit) = spec.gpu_power_limit_w {
        parts.push(format!("GPU {}", watts(limit)));
    }
    if let Some(range) = spec.gpu_locked_clocks {
        parts.push(format!(
            "GPU clocks {}–{} MHz",
            range.min_mhz, range.max_mhz
        ));
    }
    if parts.is_empty() {
        "no changes".to_owned()
    } else {
        parts.join(", ")
    }
}

/// One reading in display units, by metric key.
fn reading(key: &str, value: f64) -> String {
    if key.ends_with(".temp") {
        format!("{value:.1} °C")
    } else if key.ends_with(".power") {
        watts(value)
    } else if key.ends_with(".rpm") {
        format!("{value:.0} RPM")
    } else if key.ends_with(".pct") {
        format!("{value:.0} %")
    } else {
        format!("{value}")
    }
}

/// Compact one-line summary of a sample: CPU, GPU and fans.
pub fn sample_line(sample: &SampleDto) -> String {
    let value = |key: &str| sample.values.iter().find(|v| v.key == key).map(|v| v.value);
    let mut parts = Vec::new();
    for (label, prefix) in [("CPU", "cpu"), ("GPU", "gpu")] {
        let temp = value(&format!("{prefix}.temp")).map(|v| reading("x.temp", v));
        let power = value(&format!("{prefix}.power")).map(watts);
        let text: Vec<String> = temp.into_iter().chain(power).collect();
        if !text.is_empty() {
            parts.push(format!("{label} {}", text.join(" ")));
        }
    }
    let mut fans: Vec<(&str, f64)> = sample
        .values
        .iter()
        .filter(|v| v.key.starts_with("fan.") && v.key.ends_with(".rpm"))
        .map(|v| (v.key.as_str(), v.value))
        .collect();
    fans.sort_by(|a, b| a.0.cmp(b.0));
    for (key, rpm) in fans {
        let id = key.trim_start_matches("fan.").trim_end_matches(".rpm");
        let pct = value(&format!("fan.{id}.pct"))
            .map(|p| format!(" ({p:.0} %)"))
            .unwrap_or_default();
        parts.push(format!("fan {id} {rpm:.0} RPM{pct}"));
    }
    if parts.is_empty() {
        "no readings".to_owned()
    } else {
        parts.join(" · ")
    }
}

pub fn state(state: &StateDto, sample: Option<&SampleDto>, now_ms: i64) -> String {
    let mut out = String::new();
    let mut line = |label: &str, value: String| {
        let _ = writeln!(out, "{label:<12}{value}");
    };
    if state.observe_only {
        line("ufod", "observe-only".to_owned());
        for reason in &state.observe_only_reasons {
            line("", format!("• {reason}"));
        }
    } else {
        line("ufod", "control allowed".to_owned());
    }
    let mut profile = state
        .thermal_profile
        .clone()
        .unwrap_or_else(|| "unknown".to_owned());
    if let Some(active) = &state.active_profile {
        let name = if active.name.is_empty() {
            "unsaved settings"
        } else {
            active.name.as_str()
        };
        let kind = if active.custom { "custom" } else { "firmware" };
        let _ = write!(profile, " (ufo keeps {name}, {kind})");
    }
    line("profile", profile);
    line("power", state.power_source.to_uppercase());
    line(
        "turbo",
        match state.turbo {
            Some(true) => "on",
            Some(false) => "off",
            None => "unknown",
        }
        .to_owned(),
    );
    if let Some(effective) = &state.cpu_effective {
        let mut cpu = format!("{} effective", limits(effective));
        let detail: Vec<String> = [("MSR", &state.cpu_msr), ("MMIO", &state.cpu_mmio)]
            .into_iter()
            .filter_map(|(name, zone)| zone.as_ref().map(|z| format!("{name} {}", limits(z))))
            .collect();
        if !detail.is_empty() {
            let _ = write!(cpu, " ({})", detail.join(", "));
        }
        line("CPU limits", cpu);
    }
    if let Some(gpu) = &state.gpu {
        let text = if gpu.runtime_suspended {
            "asleep".to_owned()
        } else {
            let enforced = gpu
                .enforced_power_limit_w
                .map_or_else(|| "unknown".to_owned(), watts);
            let configured = gpu
                .power_limit_w
                .map_or_else(|| "not reported".to_owned(), watts);
            format!("limit {enforced} enforced, configured {configured}")
        };
        line("GPU", text);
    }
    if !state.fan_boost.is_empty() {
        let boosts: Vec<String> = state
            .fan_boost
            .iter()
            .map(|f| format!("fan {}: {}", f.fan, f.boost))
            .collect();
        line("fan boost", boosts.join(", "));
    }
    if let Some(sample) = sample {
        line("readings", sample_line(sample));
    }
    if let Some(experiment) = &state.experiment {
        let left = (experiment.deadline_ms - now_ms).max(0) / 1000;
        let profile = experiment
            .profile
            .as_ref()
            .map(|p| format!(" trying {p},"))
            .unwrap_or_default();
        line(
            "experiment",
            format!(
                "{}{profile} rolls back in {left} s unless confirmed",
                experiment.id
            ),
        );
    }
    let mut watchdog = if state.watchdog.armed {
        "armed"
    } else {
        "idle"
    }
    .to_owned();
    if state.watchdog.cooldown_s > 0 {
        let _ = write!(watchdog, ", cooldown {} s", state.watchdog.cooldown_s);
    }
    line("watchdog", watchdog);
    if !state.contended.is_empty() {
        line(
            "contended",
            format!(
                "{} (another agent keeps changing it)",
                state.contended.join(", ")
            ),
        );
    }
    let active: Vec<String> = state
        .agents
        .iter()
        .filter(|a| a.active_state == "active")
        .map(|a| {
            if a.blocks_control {
                format!("{} (blocks control)", a.unit)
            } else {
                a.unit.clone()
            }
        })
        .collect();
    if !active.is_empty() {
        line("services", active.join(", "));
    }
    out
}

pub fn capabilities(caps: &CapabilitiesDto, limits: &LimitsDto) -> String {
    let mut out = String::new();
    let mut line = |label: &str, value: String| {
        let _ = writeln!(out, "{label:<12}{value}");
    };
    let handler = caps.thermal_handler.as_deref().unwrap_or("none");
    let profiles = if caps.thermal_profiles.is_empty() {
        "none".to_owned()
    } else {
        caps.thermal_profiles.join(" ")
    };
    line("profiles", format!("{profiles} (handler {handler})"));
    for fan in &caps.fans {
        let label = fan
            .label
            .clone()
            .unwrap_or_else(|| format!("fan {}", fan.id));
        let max = fan
            .max_rpm
            .map(|rpm| format!(", max {rpm} RPM"))
            .unwrap_or_default();
        let boost = if fan.boost_writable {
            ", boost control"
        } else {
            ""
        };
        line("fan", format!("{}: {label}{max}{boost}", fan.id));
    }
    if let Some(cpu) = caps.cpu_power {
        let mut zones = Vec::new();
        if cpu.msr {
            zones.push("MSR");
        }
        if cpu.mmio {
            zones.push("MMIO");
        }
        line(
            "CPU power",
            format!(
                "RAPL {}{}{}",
                zones.join(" + "),
                if cpu.pl2 { ", PL2" } else { "" },
                if cpu.energy_counter {
                    ", energy counter"
                } else {
                    ""
                }
            ),
        );
    }
    line(
        "turbo",
        if caps.turbo {
            "controllable"
        } else {
            "not controllable"
        }
        .to_owned(),
    );
    if let Some(gpu) = &caps.gpu {
        let mut text = gpu.name.clone();
        if let Some(range) = gpu.power_limit_range {
            let _ = write!(
                text,
                ", power {}–{}",
                watts(range.min_w),
                watts(range.max_w)
            );
        }
        if let Some(default) = gpu.default_power_limit_w {
            let _ = write!(text, " (default {})", watts(default));
        }
        if let Some(clock) = gpu.max_graphics_clock_mhz {
            let _ = write!(text, ", max clock {clock} MHz");
        }
        if gpu.supports_locked_clocks {
            text.push_str(", locked clocks");
        }
        line("GPU", text);
    }
    let _ = writeln!(
        out,
        "\nallowed ranges (hardware ∩ safety policy ∩ firmware ceiling)"
    );
    let mut line = |label: &str, value: String| {
        let _ = writeln!(out, "  {label:<12}{value}");
    };
    match (&limits.cpu_pl1, limits.cpu_pl2_max_w) {
        (Some(pl1), Some(pl2)) => line(
            "CPU",
            format!(
                "PL1 {}–{}, PL2 up to {}",
                watts(pl1.min_w),
                watts(pl1.max_w),
                watts(pl2)
            ),
        ),
        _ => line(
            "CPU",
            format!(
                "unavailable: {}",
                limits.cpu_unavailable.as_deref().unwrap_or("unknown")
            ),
        ),
    }
    if let Some(gpu) = limits.gpu_power {
        line(
            "GPU",
            format!("power {}–{}", watts(gpu.min_w), watts(gpu.max_w)),
        );
    }
    let clock_max = limits
        .gpu_clock_max_mhz
        .map(|m| format!(" and at most {m}"))
        .unwrap_or_default();
    line(
        "clocks",
        format!(
            "locked maximum at least {}{clock_max} MHz",
            limits.gpu_clock_floor_mhz
        ),
    );
    line(
        "fans",
        format!(
            "boost at least {}{}",
            limits.fan_min_boost,
            if limits.fan_boost_requires_custom {
                ", only with --thermal custom"
            } else {
                ""
            }
        ),
    );
    line(
        "experiment",
        format!(
            "{} s by default, at most {} s",
            limits.experiment_default_timeout_s, limits.experiment_max_timeout_s
        ),
    );
    out
}

pub fn profiles(profiles: &[ProfileDto], scales: &Scales) -> String {
    let mut out = format!("{:<22}{:<16}SETTINGS\n", "NAME", "STATUS");
    for profile in profiles {
        let status = if profile.builtin {
            "built-in".to_owned()
        } else {
            profile.status.replace('_', "-")
        };
        let _ = writeln!(
            out,
            "{:<22}{:<16}{}",
            profile.name,
            status,
            describe_spec(&profile.spec, scales)
        );
    }
    out
}

pub fn events(events: &[EventDto]) -> String {
    if events.is_empty() {
        return "no events\n".to_owned();
    }
    events
        .iter()
        .map(|e| format!("{}  {:<24}{}\n", date_time(e.ts_ms), e.kind, e.detail))
        .collect()
}

pub fn series(series: &[SeriesDto]) -> String {
    let mut out = String::new();
    for s in series {
        let _ = writeln!(out, "{} ({}, {})", s.key, s.unit, s.granularity);
        if s.points.is_empty() {
            out.push_str("  no data in this range\n");
        }
        for p in &s.points {
            if p.count == 1 {
                let _ = writeln!(out, "  {}  {:>10.2}", date_time(p.ts_ms), p.avg);
            } else {
                let _ = writeln!(
                    out,
                    "  {}  avg {:>8.2}  min {:>8.2}  max {:>8.2}  n {}",
                    date_time(p.ts_ms),
                    p.avg,
                    p.min,
                    p.max,
                    p.count
                );
            }
        }
    }
    out
}

/// Readable message for a failed call, naming the daemon's error kind.
pub fn error(error: &anyhow::Error) -> String {
    for cause in error.chain() {
        let Some(dbus) = cause.downcast_ref::<zbus::Error>() else {
            continue;
        };
        if let Some((kind, message)) = daemon_error(dbus) {
            let hint = match kind.as_str() {
                "NotAuthorized" => " (polkit did not grant the action)",
                "ObserveOnly" => " (see `ufoctl doctor`)",
                _ => "",
            };
            let message = if message.is_empty() {
                "no details".to_owned()
            } else {
                message
            };
            return format!("{kind}: {message}{hint}");
        }
        if is_daemon_missing(dbus) {
            return "ufod is not running (start it with `systemctl start ufod`, or see \
                    `ufoctl doctor`)"
                .to_owned();
        }
    }
    format!("{error:#}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ufo_core::dbus::{AgentDto, ExperimentDto, MetricValueDto, WatchdogDto};

    fn sample() -> SampleDto {
        let value = |key: &str, value: f64| MetricValueDto {
            key: key.to_owned(),
            value,
        };
        SampleDto {
            ts_ms: 0,
            values: vec![
                value("cpu.temp", 63.0),
                value("gpu.temp", 51.0),
                value("gpu.power", 8.44),
                value("fan.2.rpm", 5029.0),
                value("fan.1.rpm", 4991.0),
                value("fan.1.pct", 100.0),
            ],
            profile: "performance".to_owned(),
            power_source: "ac".to_owned(),
        }
    }

    #[test]
    fn samples_read_naturally() {
        assert_eq!(
            sample_line(&sample()),
            "CPU 63.0 °C · GPU 51.0 °C 8.4 W · fan 1 4991 RPM (100 %) · fan 2 5029 RPM"
        );
        assert_eq!(watts(60.0), "60 W");
        assert_eq!(watts(8.44), "8.4 W");
    }

    #[test]
    fn state_shows_reasons_experiment_and_blocking_services() {
        let state = StateDto {
            observe_only: true,
            observe_only_reasons: vec!["awccd.service is active".to_owned()],
            thermal_profile: Some("performance".to_owned()),
            power_source: "ac".to_owned(),
            turbo: Some(true),
            cpu_msr: Some(RaplLimitsDto {
                pl1_w: 50.0,
                pl2_w: Some(100.0),
            }),
            cpu_mmio: None,
            cpu_effective: Some(RaplLimitsDto {
                pl1_w: 50.0,
                pl2_w: Some(100.0),
            }),
            fan_boost: vec![],
            gpu: None,
            agents: vec![AgentDto {
                unit: "awccd.service".to_owned(),
                installed: true,
                active_state: "active".to_owned(),
                blocks_control: true,
            }],
            active_profile: None,
            experiment: Some(ExperimentDto {
                id: "00000000000000ab".to_owned(),
                deadline_ms: 30_000,
                profile: None,
                spec: ProfileSpecDto::default(),
            }),
            watchdog: WatchdogDto {
                armed: true,
                cooldown_s: 0,
            },
            contended: vec!["cpu_limits".to_owned()],
        };
        let text = super::state(&state, Some(&sample()), 7_000);
        for expected in [
            "ufod        observe-only",
            "• awccd.service is active",
            "CPU limits  PL1 50 W / PL2 100 W effective (MSR PL1 50 W / PL2 100 W)",
            "experiment  00000000000000ab rolls back in 23 s unless confirmed",
            "watchdog    armed",
            "contended   cpu_limits",
            "services    awccd.service (blocks control)",
            "readings    CPU 63.0 °C",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in\n{text}");
        }
    }
}
