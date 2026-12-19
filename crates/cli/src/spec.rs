//! Command-line flags describing hardware settings, and value parsers.
//!
//! Values are only parsed here; the daemon validates them against the safety policy and the
//! hardware.

use std::time::Duration;

use clap::Args;
use ufo_core::dbus::{ClockRangeDto, CpuLimitsDto, CurvePointDto, FanBoostDto, ProfileSpecDto};
use ufo_core::units::Percent;

use crate::scales::Scales;

#[derive(Debug, Clone, Default, PartialEq, Args)]
pub struct SpecArgs {
    /// Platform profile, by kernel name (quiet, balanced, performance, custom, …).
    #[arg(long, value_name = "PROFILE")]
    pub thermal: Option<String>,
    /// Sustained CPU package power limit (PL1), in watts.
    #[arg(long, value_name = "WATTS", requires = "pl2")]
    pub pl1: Option<f64>,
    /// Short-term CPU package power limit (PL2), in watts; at least PL1.
    #[arg(long, value_name = "WATTS", requires = "pl1")]
    pub pl2: Option<f64>,
    /// CPU Turbo Boost.
    #[arg(long, value_name = "on|off", value_parser = parse_on_off)]
    pub turbo: Option<bool>,
    /// GPU power limit, in watts.
    #[arg(long, value_name = "WATTS")]
    pub gpu_power: Option<f64>,
    /// GPU graphics clock range to lock, in MHz.
    #[arg(long, value_name = "MIN-MAX", value_parser = parse_clock_range)]
    pub gpu_clocks: Option<ClockRangeDto>,
    /// Raw fan boost (0–255) for one fan; repeat for several. Needs --thermal custom.
    #[arg(long = "fan-boost", value_name = "FAN=BOOST", value_parser = parse_fan_boost)]
    pub fan_boost: Vec<FanBoostDto>,
}

impl SpecArgs {
    pub fn to_dto(&self) -> ProfileSpecDto {
        ProfileSpecDto {
            thermal_profile: self.thermal.clone(),
            turbo: self.turbo,
            cpu_limits: self.pl1.zip(self.pl2).map(|(pl1, pl2)| CpuLimitsDto {
                pl1_w: pl1,
                pl2_w: pl2,
            }),
            gpu_power_limit_w: self.gpu_power,
            gpu_locked_clocks: self.gpu_clocks,
            fan_boost: self.fan_boost.clone(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.to_dto() == ProfileSpecDto::default()
    }
}

pub fn parse_on_off(value: &str) -> Result<bool, String> {
    match value.to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" | "1" => Ok(true),
        "off" | "false" | "no" | "0" => Ok(false),
        _ => Err(format!("expected on or off, got {value:?}")),
    }
}

pub fn parse_clock_range(value: &str) -> Result<ClockRangeDto, String> {
    let (min, max) = value
        .split_once('-')
        .ok_or_else(|| format!("expected MIN-MAX in MHz, got {value:?}"))?;
    let parse = |text: &str| {
        text.trim()
            .parse::<u32>()
            .map_err(|_| format!("{text:?} is not a whole number of MHz"))
    };
    Ok(ClockRangeDto {
        min_mhz: parse(min)?,
        max_mhz: parse(max)?,
    })
}

pub fn parse_fan_boost(value: &str) -> Result<FanBoostDto, String> {
    let (fan, boost) = value
        .split_once('=')
        .ok_or_else(|| format!("expected FAN=BOOST, got {value:?}"))?;
    Ok(FanBoostDto {
        fan: fan
            .trim()
            .parse()
            .map_err(|_| format!("{fan:?} is not a fan number"))?,
        boost: boost
            .trim()
            .parse()
            .map_err(|_| format!("{boost:?} is not a boost between 0 and 255"))?,
    })
}

/// One `--fan` of `ufoctl set`: a boost, or `None` to leave the fan on automatic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManualFan {
    pub fan: u8,
    pub boost: Option<u8>,
}

/// One `--fan` as typed: a percentage of the fan's scale, or `None` for automatic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanLevel {
    pub fan: u8,
    pub percent: Option<Percent>,
}

impl FanLevel {
    pub fn resolve(self, scales: &Scales) -> ManualFan {
        ManualFan {
            fan: self.fan,
            boost: self.percent.map(|p| scales.of(self.fan).to_boost(p).get()),
        }
    }
}

/// `FAN=PERCENT` (`1=50%`, `1=50`) or `FAN=auto`.
pub fn parse_fan_percent(value: &str) -> Result<FanLevel, String> {
    let (fan, level) = value
        .split_once('=')
        .ok_or_else(|| format!("expected FAN=PERCENT or FAN=auto, got {value:?}"))?;
    let fan = fan
        .trim()
        .parse()
        .map_err(|_| format!("{fan:?} is not a fan number"))?;
    let level = level.trim();
    if level.eq_ignore_ascii_case("auto") {
        return Ok(FanLevel { fan, percent: None });
    }
    let percent = level
        .strip_suffix('%')
        .unwrap_or(level)
        .trim()
        .parse::<u8>()
        .ok()
        .and_then(|p| Percent::new(p).ok())
        .ok_or_else(|| format!("{level:?} is not a percentage between 0 and 100"))?;
    Ok(FanLevel {
        fan,
        percent: Some(percent),
    })
}

/// `TEMPERATURE=BOOST`: `75=20%` or `75=20`. The daemon checks the curve as a whole.
pub fn parse_curve_point(value: &str) -> Result<CurvePointDto, String> {
    let point = value.split_once('=').and_then(|(temperature, boost)| {
        let boost = boost.trim();
        Some(CurvePointDto {
            temperature_c: temperature.trim().parse().ok()?,
            boost_percent: boost
                .strip_suffix('%')
                .unwrap_or(boost)
                .trim()
                .parse()
                .ok()?,
        })
    });
    point.ok_or_else(|| format!("expected TEMPERATURE=BOOST like 75=20%, got {value:?}"))
}

/// The manual settings after `ufoctl set`: `given` and `fans` on top of `current`. Fan boost
/// needs the custom platform profile, so it is selected with the first fan and dropped with the
/// last one unless a profile was given explicitly.
pub fn merge_manual(
    current: &ProfileSpecDto,
    given: &ProfileSpecDto,
    fans: &[ManualFan],
) -> ProfileSpecDto {
    let mut spec = current.clone();
    if given.thermal_profile.is_some() {
        spec.thermal_profile.clone_from(&given.thermal_profile);
    }
    spec.turbo = given.turbo.or(spec.turbo);
    spec.cpu_limits = given.cpu_limits.or(spec.cpu_limits);
    spec.gpu_power_limit_w = given.gpu_power_limit_w.or(spec.gpu_power_limit_w);
    spec.gpu_locked_clocks = given.gpu_locked_clocks.or(spec.gpu_locked_clocks);
    let had_fans = !spec.fan_boost.is_empty();
    let requested = given.fan_boost.iter().map(|f| ManualFan {
        fan: f.fan,
        boost: Some(f.boost),
    });
    for ManualFan { fan, boost } in requested.chain(fans.iter().copied()) {
        spec.fan_boost.retain(|f| f.fan != fan);
        if let Some(boost) = boost {
            spec.fan_boost.push(FanBoostDto { fan, boost });
        }
    }
    spec.fan_boost.sort_by_key(|f| f.fan);
    if given.thermal_profile.is_none() {
        if !spec.fan_boost.is_empty() {
            spec.thermal_profile = Some("custom".to_owned());
        } else if had_fans && spec.thermal_profile.as_deref() == Some("custom") {
            spec.thermal_profile = None;
        }
    }
    spec
}

/// Durations such as `90s`, `15m`, `2h` or `7d`.
pub fn parse_span(value: &str) -> Result<Duration, String> {
    let value = value.trim();
    let split = value
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(split);
    let number: u64 = number
        .parse()
        .map_err(|_| format!("expected a duration such as 15m, got {value:?}"))?;
    let seconds = match unit {
        "s" => 1,
        "m" | "" => 60,
        "h" => 3_600,
        "d" => 86_400,
        _ => return Err(format!("unknown unit {unit:?}; use s, m, h or d")),
    };
    Ok(Duration::from_secs(number.saturating_mul(seconds)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ufo_core::fan_curve::FanScale;
    use ufo_core::units::FanBoost;

    #[test]
    fn flags_become_a_spec() {
        let args = SpecArgs {
            thermal: Some("custom".to_owned()),
            pl1: Some(35.0),
            pl2: Some(45.0),
            turbo: Some(false),
            gpu_power: Some(60.0),
            gpu_clocks: Some(parse_clock_range("300-1200").unwrap()),
            fan_boost: vec![parse_fan_boost("1=200").unwrap()],
        };
        let dto = args.to_dto();
        assert_eq!(
            dto.cpu_limits,
            Some(CpuLimitsDto {
                pl1_w: 35.0,
                pl2_w: 45.0
            })
        );
        assert_eq!(dto.fan_boost, vec![FanBoostDto { fan: 1, boost: 200 }]);
        assert!(!args.is_empty());
        assert!(SpecArgs::default().is_empty());
    }

    #[test]
    fn fans_are_set_in_percent_of_their_scale_or_handed_back() {
        let g15: Scales = [(1, FanScale::new(FanBoost::new(100)))]
            .into_iter()
            .collect();
        let resolved = |value: &str| parse_fan_percent(value).map(|level| level.resolve(&g15));
        assert_eq!(
            resolved("1=50%"),
            Ok(ManualFan {
                fan: 1,
                boost: Some(50)
            })
        );
        assert_eq!(
            resolved("2=100"),
            Ok(ManualFan {
                fan: 2,
                boost: Some(255)
            }),
            "a fan without a known scale"
        );
        assert_eq!(
            resolved("2=AUTO"),
            Ok(ManualFan {
                fan: 2,
                boost: None
            })
        );
        assert!(parse_fan_percent("1=101%").is_err());
        assert!(parse_fan_percent("1").is_err());
    }

    #[test]
    fn manual_settings_merge_and_follow_the_fans_with_the_custom_profile() {
        let cpu = ProfileSpecDto {
            cpu_limits: Some(CpuLimitsDto {
                pl1_w: 35.0,
                pl2_w: 45.0,
            }),
            ..ProfileSpecDto::default()
        };
        let fan = |fan, boost| ManualFan {
            fan,
            boost: Some(boost),
        };
        let with_fans = merge_manual(&cpu, &ProfileSpecDto::default(), &[fan(2, 50), fan(1, 20)]);
        assert_eq!(with_fans.thermal_profile.as_deref(), Some("custom"));
        assert_eq!(with_fans.cpu_limits, cpu.cpu_limits, "kept");
        assert_eq!(
            with_fans.fan_boost,
            vec![
                FanBoostDto { fan: 1, boost: 20 },
                FanBoostDto { fan: 2, boost: 50 }
            ]
        );

        let one_back = merge_manual(
            &with_fans,
            &ProfileSpecDto::default(),
            &[ManualFan {
                fan: 1,
                boost: None,
            }],
        );
        assert_eq!(one_back.fan_boost, vec![FanBoostDto { fan: 2, boost: 50 }]);
        assert_eq!(one_back.thermal_profile.as_deref(), Some("custom"));

        let all_back = merge_manual(
            &one_back,
            &ProfileSpecDto::default(),
            &[ManualFan {
                fan: 2,
                boost: None,
            }],
        );
        assert!(all_back.fan_boost.is_empty());
        assert_eq!(
            all_back.thermal_profile, None,
            "custom only served the fans"
        );
        assert_eq!(all_back.cpu_limits, cpu.cpu_limits);

        let lower = merge_manual(
            &cpu,
            &ProfileSpecDto {
                cpu_limits: Some(CpuLimitsDto {
                    pl1_w: 25.0,
                    pl2_w: 30.0,
                }),
                ..ProfileSpecDto::default()
            },
            &[],
        );
        assert_eq!(lower.cpu_limits.map(|c| c.pl1_w), Some(25.0));
        assert_eq!(lower.thermal_profile, None);
    }

    #[test]
    fn values_are_parsed_strictly() {
        assert_eq!(parse_on_off("OFF"), Ok(false));
        assert!(parse_on_off("maybe").is_err());
        assert!(parse_clock_range("1200").is_err());
        assert!(parse_clock_range("a-b").is_err());
        assert!(parse_fan_boost("1=256").is_err());
        assert!(parse_fan_boost("x=1").is_err());
        assert_eq!(parse_span("90s"), Ok(Duration::from_secs(90)));
        assert_eq!(parse_span("2h"), Ok(Duration::from_secs(7_200)));
        assert_eq!(parse_span("15"), Ok(Duration::from_secs(900)));
        assert!(parse_span("1w").is_err());
        assert!(parse_span("h").is_err());
    }
}
