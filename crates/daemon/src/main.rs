use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, ValueEnum};
use ufo_core::boot::STARTUP_HOLD;
use ufo_core::dbus::BUS_NAME;
use ufo_daemon::actor::HardwareHandle;
use ufo_daemon::agents::AgentDetector;
use ufo_daemon::authz::Authorizer;
use ufo_daemon::config::load_policy;
use ufo_daemon::control::{ControlConfig, release_fans};
use ufo_daemon::gkey::{self, InternalKeyboard};
use ufo_daemon::persist::{StateFiles, read_boot_id};
use ufo_daemon::status::Status;
use ufo_daemon::{Daemon, DaemonConfig, Services, logging, logind, notify};
use ufo_hal::{SysfsRoot, discover};
use ufo_telemetry::{Store, Telemetry};
use zbus::Connection;

const INPUT_DEVICES: &str = "/dev/input";
const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";
/// Delay after a platform-profile change before writing limits, in case the EC reprograms
/// them; to be tuned with the phase 0b measurements (E1).
const PROFILE_SETTLE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Bus {
    System,
    /// For development without root; conflicting services are still checked on the system bus.
    Session,
}

/// Thermal, fan and power control daemon for Dell G-Series / Alienware laptops.
#[derive(Debug, Parser)]
#[command(name = "ufod", version)]
struct Args {
    /// Bus on which to serve io.github.lucastelso.Ufo1.
    #[arg(long, value_enum, default_value_t = Bus::System)]
    bus: Bus,
    /// Never write to the hardware.
    #[arg(long)]
    observe_only: bool,
    /// Root of the sysfs tree (a simulated tree in development).
    #[arg(long, default_value = SysfsRoot::DEFAULT)]
    sysfs_root: PathBuf,
    /// Safety policy file.
    #[arg(long, default_value = "/etc/ufo/safety.toml")]
    config: PathBuf,
    /// Directory for the telemetry database and daemon state.
    #[arg(long, default_value = "/var/lib/ufo")]
    state_dir: PathBuf,
    /// Do not load the NVIDIA management library.
    #[arg(long)]
    no_nvml: bool,
    /// Return the fans to the firmware if a stopped ufod left them in the custom profile, and
    /// exit. systemd runs this after ufod ends.
    #[arg(long)]
    release_fans: bool,
}

fn main() -> ExitCode {
    let args = Args::parse();
    logging::init();
    if args.release_fans {
        return match release(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                tracing::error!("{error:#}");
                ExitCode::FAILURE
            }
        };
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            tracing::error!("cannot start the async runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

fn release(args: &Args) -> anyhow::Result<()> {
    let mut discovery = discover(&SysfsRoot::new(&args.sysfs_root));
    let released = release_fans(
        &StateFiles::new(&args.state_dir),
        &read_boot_id(Path::new(BOOT_ID))?,
        &mut discovery.hardware,
        PROFILE_SETTLE,
    )?;
    if released {
        tracing::info!("ufod is not running: the firmware controls the fans again");
    }
    Ok(())
}

async fn run(args: Args) -> anyhow::Result<()> {
    tracing::info!("ufod {} starting", env!("CARGO_PKG_VERSION"));
    let policy = load_policy(&args.config);

    let mut discovery = discover(&SysfsRoot::new(&args.sysfs_root));
    if !args.no_nvml {
        discovery.attach_nvml_gpu();
    }
    let report = &discovery.report;
    let none = || "none".to_owned();
    tracing::info!(
        "hardware: platform profile {}, fans {}, {} RAPL zone(s), turbo {}, GPU {}",
        report
            .controlled_platform_profile
            .clone()
            .unwrap_or_else(none),
        report.fan_source.clone().unwrap_or_else(none),
        report.rapl_zones.len(),
        report.turbo_control.clone().unwrap_or_else(none),
        report.gpu_control.clone().unwrap_or_else(none),
    );
    let bios_version = discovery.report.bios_version.clone();
    let model = discovery.report.machine.clone();
    let hardware = HardwareHandle::spawn(discovery.hardware)?;
    let telemetry = Telemetry::new(open_store(&args.state_dir)?);

    let connection = match args.bus {
        Bus::System => Connection::system().await,
        Bus::Session => Connection::session().await,
    }
    .context("cannot connect to the D-Bus bus")?;
    // systemd and logind live on the system bus even when serving on the session bus.
    let system = match args.bus {
        Bus::System => Ok(connection.clone()),
        Bus::Session => Connection::system().await,
    };
    let detector = match &system {
        Ok(system) => AgentDetector::Systemd(system.clone()),
        Err(error) => AgentDetector::Fixed(Err(format!(
            "no system bus to check for conflicting services: {error}"
        ))),
    };
    let authorizer = match args.bus {
        Bus::System => Authorizer::Polkit(connection.clone()),
        Bus::Session => {
            tracing::warn!("serving on the session bus: callers are not checked with polkit");
            Authorizer::SessionBus
        }
    };
    let control = ControlConfig {
        policy: policy.policy,
        boot_id: read_boot_id(Path::new(BOOT_ID))?,
        bios_version: bios_version.clone(),
        model,
        files: StateFiles::new(&args.state_dir),
        settle: PROFILE_SETTLE,
        startup_hold: STARTUP_HOLD,
    };
    let services = Services {
        hardware,
        telemetry,
        detector,
        authorizer,
        status: Status::new(args.observe_only, policy.error, running_as_root()),
        control,
    };

    let daemon = Daemon::start(connection.clone(), services, DaemonConfig::default()).await?;
    if let Ok(system) = system {
        tokio::spawn(logind::watch(daemon.clone(), system));
    }
    let keyboard = InternalKeyboard {
        sysfs: SysfsRoot::new(&args.sysfs_root),
        dev: PathBuf::from(INPUT_DEVICES),
    };
    tokio::spawn(gkey::watch(daemon.clone(), keyboard));
    connection
        .request_name(BUS_NAME)
        .await
        .with_context(|| format!("cannot own {BUS_NAME}; is another ufod running?"))?;
    let state = daemon.state();
    let mode = if state.observe_only {
        "observe-only"
    } else {
        "control allowed"
    };
    tracing::info!("ufod ready on the {:?} bus ({mode})", args.bus);
    notify::ready(mode);

    daemon.run(shutdown_signal()).await
}

/// The database lives in the state directory; if it cannot be opened, telemetry still works
/// in memory so monitoring and the watchdog keep running.
fn open_store(state_dir: &Path) -> anyhow::Result<Store> {
    let path = state_dir.join("telemetry.db");
    let opened = std::fs::create_dir_all(state_dir)
        .with_context(|| format!("cannot create {}", state_dir.display()))
        .and_then(|()| Store::open(&path).map_err(anyhow::Error::from));
    match opened {
        Ok(store) => {
            tracing::info!("telemetry database {}", path.display());
            Ok(store)
        }
        Err(error) => {
            tracing::error!(
                "telemetry database unavailable, keeping samples in memory only: {error:#}"
            );
            Ok(Store::open_in_memory()?)
        }
    }
}

fn running_as_root() -> bool {
    // /proc/self is owned by the effective user of the process.
    std::fs::metadata("/proc/self").is_ok_and(|meta| meta.uid() == 0)
}

async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
        Ok(mut terminate) => {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
        }
        Err(error) => {
            tracing::warn!("SIGTERM handler unavailable, stopping on Ctrl-C only: {error}");
            let _ = tokio::signal::ctrl_c().await;
        }
    }
    tracing::info!("shutdown requested");
}
