//! Command-line flags describing hardware settings, and value parsers.
//!
//! Values are only parsed here; the daemon validates them against the safety policy and the
//! hardware.

use std::time::Duration;

use clap::Args;
use ufo_core::dbus::{ClockRangeDto, CpuLimitsDto, FanBoostDto, ProfileSpecDto};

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
