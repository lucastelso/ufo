use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Context;
use clap::{Parser, ValueEnum};
use ufo_core::dbus::BUS_NAME;
use ufo_daemon::actor::HardwareHandle;
use ufo_daemon::agents::AgentDetector;
use ufo_daemon::config::load_policy;
use ufo_daemon::status::Status;
use ufo_daemon::{Daemon, DaemonConfig, logging, notify};
use ufo_hal::{SysfsRoot, discover};
use ufo_telemetry::{Store, Telemetry};
use zbus::Connection;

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
}

fn main() -> ExitCode {
    let args = Args::parse();
    logging::init();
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
    let hardware = HardwareHandle::spawn(discovery.hardware)?;
    let telemetry = Telemetry::new(open_store(&args.state_dir)?);

    let connection = match args.bus {
        Bus::System => Connection::system().await,
        Bus::Session => Connection::session().await,
    }
    .context("cannot connect to the D-Bus bus")?;
    let detector = match args.bus {
        Bus::System => AgentDetector::Systemd(connection.clone()),
        Bus::Session => match Connection::system().await {
            Ok(system) => AgentDetector::Systemd(system),
            Err(error) => AgentDetector::Fixed(Err(format!(
                "no system bus to check for conflicting services: {error}"
            ))),
        },
    };
    let status = Status::new(args.observe_only, policy.error, running_as_root());

    let daemon = Daemon::start(
        connection.clone(),
        hardware,
        telemetry,
        detector,
        status,
        DaemonConfig::default(),
    )
    .await?;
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
