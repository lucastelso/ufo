//! Command-line interface of `ufoctl`.

use std::time::Duration;

use clap::{Parser, Subcommand};

use ufo_core::cooling::CurveSensor;
use ufo_core::dbus::CurvePointDto;

use crate::spec::{ManualFan, SpecArgs, parse_curve_point, parse_fan_percent, parse_span};

/// Monitor and control thermal profiles, fans and power limits through the ufo daemon.
///
/// ufoctl never needs root: ufod checks every change with polkit.
#[derive(Debug, Parser)]
#[command(name = "ufoctl", version)]
pub struct Cli {
    /// Print JSON instead of text.
    #[arg(long, global = true)]
    pub json: bool,
    /// Talk to a development daemon on the session bus.
    #[arg(long, global = true)]
    pub session: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Current settings, readings and whether ufod may change anything.
    Status,
    /// Hardware capabilities and the ranges a request must fit.
    Caps,
    /// G-Mode, the firmware performance profile.
    Gmode {
        #[command(subcommand)]
        action: GmodeAction,
    },
    /// Profile changes, experiments, watchdog trips and external overrides.
    Events {
        /// How far back to look.
        #[arg(long, default_value = "24h", value_parser = parse_span)]
        since: Duration,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Boost by temperature of the fans left on automatic while ufo controls them.
    ///
    /// They follow it in the custom platform profile: with a boost on another fan, or with
    /// `ufoctl set --thermal custom`.
    Curve {
        #[command(subcommand)]
        action: CurveAction,
    },
    /// Built-in firmware profiles and your own.
    Profile {
        #[command(subcommand)]
        action: ProfileAction,
    },
    /// Change fans and power limits live, without a profile.
    ///
    /// Values are added to the settings in effect. Within the factory values (more fan, fewer
    /// watts, capped GPU clocks) they apply at once; beyond them they run as an experiment you
    /// confirm. They come back after a restart only with `ufoctl remember on`.
    Set {
        #[command(flatten)]
        spec: SpecArgs,
        /// Fan boost in percent, or `auto` to drop it; repeat for several fans. Selects the
        /// custom platform profile, where the fans without a boost follow their curve (see
        /// `ufoctl curve`).
        #[arg(long = "fan", value_name = "FAN=PERCENT|auto", value_parser = parse_fan_percent)]
        fans: Vec<ManualFan>,
        /// Return every setting to the firmware.
        #[arg(long, conflicts_with_all = ["thermal", "pl1", "pl2", "turbo", "gpu_power", "gpu_clocks", "fan_boost", "fans"])]
        auto: bool,
        /// Seconds before settings beyond the factory values roll back unless confirmed.
        #[arg(long)]
        timeout: Option<u32>,
        /// Return right away instead of asking for confirmation.
        #[arg(long)]
        no_wait: bool,
    },
    /// Try settings that roll back unless you confirm them in time.
    Experiment {
        #[command(subcommand)]
        action: ExperimentAction,
    },
    /// Temperatures, power and fan speeds.
    Telemetry {
        #[command(subcommand)]
        action: TelemetryAction,
    },
    /// Bring your last mode back after a restart: on, off, or show the current choice.
    ///
    /// Covers confirmed profiles and manual settings. Drafts, unconfirmed experiments and modes
    /// that overheated or hung a boot never come back. Firmware profiles and the ones you
    /// boot-validate are restored either way.
    Remember { value: Option<Toggle> },
    /// Return every setting to the value the firmware had before ufo changed it.
    RestoreDefaults,
    /// Check the system and the daemon for common problems.
    Doctor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Toggle {
    On,
    Off,
}

#[derive(Debug, Subcommand)]
pub enum GmodeAction {
    /// Switch G-Mode on, or back to the previous settings.
    Toggle,
    /// Let the G key of the keyboard toggle G-Mode: on, off, or show the current choice.
    Key { value: Option<Toggle> },
}

#[derive(Debug, Subcommand)]
pub enum CurveAction {
    /// The curve of every fan.
    Show,
    /// Draw the curve of a fan, for example `ufoctl curve set 1 60=0% 75=20% 85=40%`.
    Set {
        fan: u8,
        /// 2 to 8 points, in order: temperature in °C and boost in percent.
        #[arg(required = true, value_name = "TEMPERATURE=BOOST", value_parser = parse_curve_point)]
        points: Vec<CurvePointDto>,
        /// Temperature to follow; the current one if omitted.
        #[arg(long, value_enum)]
        sensor: Option<Sensor>,
    },
    /// Back to the default curve.
    Reset { fan: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Sensor {
    Cpu,
    Gpu,
    Hottest,
}

impl From<Sensor> for CurveSensor {
    fn from(sensor: Sensor) -> Self {
        match sensor {
            Sensor::Cpu => CurveSensor::Cpu,
            Sensor::Gpu => CurveSensor::Gpu,
            Sensor::Hottest => CurveSensor::Hottest,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum ProfileAction {
    List,
    Show {
        name: String,
    },
    /// Apply a built-in or confirmed profile.
    Apply {
        name: String,
    },
    /// Save a profile; it starts as a draft until a `profile try` is confirmed.
    Save {
        name: String,
        #[command(flatten)]
        spec: SpecArgs,
    },
    /// Try a saved profile as an experiment; confirming it marks the profile confirmed.
    Try {
        name: String,
        /// Seconds before an unconfirmed try rolls back (policy default if omitted).
        #[arg(long)]
        timeout: Option<u32>,
        /// Return right away instead of asking for confirmation.
        #[arg(long)]
        no_wait: bool,
    },
    Delete {
        name: String,
    },
    /// Allow (or with --off forbid) restoring a confirmed profile at boot.
    BootValidate {
        name: String,
        #[arg(long)]
        off: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ExperimentAction {
    /// Apply settings that roll back unless confirmed.
    Start {
        #[command(flatten)]
        spec: SpecArgs,
        /// Seconds before an unconfirmed experiment rolls back (policy default if omitted).
        #[arg(long)]
        timeout: Option<u32>,
        /// Return right away instead of asking for confirmation.
        #[arg(long)]
        no_wait: bool,
    },
    Confirm {
        id: String,
    },
    Revert {
        id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum TelemetryAction {
    /// Follow the live samples.
    Tail {
        /// Stop after this many samples.
        #[arg(long)]
        count: Option<u32>,
    },
    /// Aggregated history of one or more metrics.
    Query {
        /// Metric keys, such as cpu.temp or fan.1.rpm (see `telemetry metrics`).
        #[arg(required = true)]
        metrics: Vec<String>,
        #[arg(long, default_value = "1h", value_parser = parse_span)]
        since: Duration,
        /// raw, 1m, 5m, 15m or 1h.
        #[arg(long, default_value = "1m")]
        granularity: String,
    },
    /// Metrics recorded so far.
    Metrics,
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn power_limits_come_in_pairs() {
        assert!(Cli::try_parse_from(["ufoctl", "experiment", "start", "--pl1", "35"]).is_err());
        let cli = Cli::try_parse_from([
            "ufoctl",
            "--json",
            "experiment",
            "start",
            "--pl1",
            "35",
            "--pl2",
            "45",
            "--fan-boost",
            "1=200",
            "--fan-boost",
            "2=150",
            "--no-wait",
        ])
        .unwrap();
        assert!(cli.json);
        let Command::Experiment {
            action: ExperimentAction::Start { spec, no_wait, .. },
        } = cli.command
        else {
            panic!("unexpected command");
        };
        assert!(no_wait);
        assert_eq!(spec.fan_boost.len(), 2);
    }
}
