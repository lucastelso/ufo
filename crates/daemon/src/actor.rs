//! Hardware actor: one thread owns every HAL port and serves commands in order (ADR-002), so
//! hardware access is never concurrent and blocking sysfs/NVML I/O never stalls the runtime.

use std::collections::HashSet;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow};
use tokio::sync::{mpsc, oneshot};
use ufo_core::capabilities::Capabilities;
use ufo_core::gpu::GpuReading;
use ufo_core::hal::{HalError, Hardware};
use ufo_core::power::{CpuPowerState, EnergyReading, PowerSource, average_power};
use ufo_core::profile::ProfileSpec;
use ufo_core::thermal::{FanId, FanInfo, ThermalProfile};
use ufo_core::units::{Celsius, FanBoost, Percent, Rpm, Watts};

use crate::transaction::{self, ApplyError, GpuSupport, KnobSnapshot, StepFailure};

/// A command that takes longer than this means the hardware or a driver is stuck.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
/// Applying includes the settle delay and several verified writes.
const APPLY_TIMEOUT: Duration = Duration::from_secs(30);
const QUEUE_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct FanSnapshot {
    pub id: FanId,
    pub rpm: Option<Rpm>,
    /// RPM relative to the reported maximum, clamped to 100 % (G-Mode exceeds the maximum).
    pub percent: Option<Percent>,
    pub boost: Option<FanBoost>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GpuSnapshot {
    pub runtime_suspended: bool,
    /// Absent while the GPU sleeps: querying the driver would wake it.
    pub reading: Option<GpuReading>,
}

/// Everything read in one sampling tick. A field is `None` when its source is missing or
/// failed; failures are logged by the actor.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HardwareSnapshot {
    pub thermal_profile: Option<ThermalProfile>,
    pub power_source: Option<PowerSource>,
    pub turbo: Option<bool>,
    pub cpu_limits: Option<CpuPowerState>,
    pub cpu_temperature: Option<Celsius>,
    /// From the driver while the GPU is awake, otherwise from the embedded controller.
    pub gpu_temperature: Option<Celsius>,
    /// Average package power since the previous snapshot.
    pub cpu_power: Option<Watts>,
    pub fans: Vec<FanSnapshot>,
    pub gpu: Option<GpuSnapshot>,
}

enum Command {
    Snapshot(oneshot::Sender<HardwareSnapshot>),
    Capabilities(oneshot::Sender<Capabilities>),
    Capture {
        touched: ProfileSpec,
        reply: oneshot::Sender<KnobSnapshot>,
    },
    CaptureAll(oneshot::Sender<KnobSnapshot>),
    Apply {
        spec: ProfileSpec,
        rollback_to: KnobSnapshot,
        settle: Duration,
        reply: oneshot::Sender<Result<Vec<String>, ApplyError>>,
    },
    Restore {
        snapshot: KnobSnapshot,
        settle: Duration,
        reply: oneshot::Sender<Vec<StepFailure>>,
    },
}

#[derive(Debug, Clone)]
pub struct HardwareHandle {
    commands: mpsc::Sender<Command>,
}

impl HardwareHandle {
    /// Starts the actor thread. It stops when every handle has been dropped.
    pub fn spawn(hardware: Hardware) -> anyhow::Result<Self> {
        let (commands, receiver) = mpsc::channel(QUEUE_DEPTH);
        let actor = Actor::new(hardware);
        thread::Builder::new()
            .name("ufo-hardware".to_owned())
            .spawn(move || actor.run(receiver))
            .context("cannot start the hardware thread")?;
        Ok(Self { commands })
    }

    pub async fn snapshot(&self) -> anyhow::Result<HardwareSnapshot> {
        self.request(Command::Snapshot).await
    }

    pub async fn capabilities(&self) -> anyhow::Result<Capabilities> {
        self.request(Command::Capabilities).await
    }

    /// Current knob values, plus the GPU knobs `touched` changes.
    pub async fn capture(&self, touched: ProfileSpec) -> anyhow::Result<KnobSnapshot> {
        self.request(|reply| Command::Capture { touched, reply })
            .await
    }

    /// Every knob, as the firmware baseline.
    pub async fn capture_all(&self) -> anyhow::Result<KnobSnapshot> {
        self.request(Command::CaptureAll).await
    }

    /// Applies `spec` in transaction order, restoring `rollback_to` on failure.
    pub async fn apply(
        &self,
        spec: ProfileSpec,
        rollback_to: KnobSnapshot,
        settle: Duration,
    ) -> anyhow::Result<Result<Vec<String>, ApplyError>> {
        self.request_within(APPLY_TIMEOUT, |reply| Command::Apply {
            spec,
            rollback_to,
            settle,
            reply,
        })
        .await
    }

    /// Restores `snapshot`, returning the knobs that could not be restored.
    pub async fn restore(
        &self,
        snapshot: KnobSnapshot,
        settle: Duration,
    ) -> anyhow::Result<Vec<StepFailure>> {
        self.request_within(APPLY_TIMEOUT, |reply| Command::Restore {
            snapshot,
            settle,
            reply,
        })
        .await
    }

    async fn request<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<T>) -> Command,
    ) -> anyhow::Result<T> {
        self.request_within(COMMAND_TIMEOUT, command).await
    }

    async fn request_within<T>(
        &self,
        timeout: Duration,
        command: impl FnOnce(oneshot::Sender<T>) -> Command,
    ) -> anyhow::Result<T> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(command(reply))
            .await
            .map_err(|_| anyhow!("the hardware thread has stopped"))?;
        tokio::time::timeout(timeout, response)
            .await
            .context("the hardware thread did not answer in time")?
            .map_err(|_| anyhow!("the hardware thread dropped the request"))
    }
}

struct Actor {
    hardware: Hardware,
    fans: Vec<FanInfo>,
    last_energy: Option<(EnergyReading, Instant)>,
    gpu_support: GpuSupport,
    /// Failures already reported at warn level; repeats go to debug to keep the journal quiet
    /// at 1 Hz.
    reported: HashSet<String>,
}

impl Actor {
    fn new(hardware: Hardware) -> Self {
        let fans = hardware
            .fans
            .as_ref()
            .map(|fans| fans.fans())
            .unwrap_or_default();
        Self {
            hardware,
            fans,
            last_energy: None,
            gpu_support: GpuSupport::default(),
            reported: HashSet::new(),
        }
    }

    fn run(mut self, mut commands: mpsc::Receiver<Command>) {
        while let Some(command) = commands.blocking_recv() {
            match command {
                Command::Snapshot(reply) => {
                    let _ = reply.send(self.snapshot());
                }
                Command::Capabilities(reply) => {
                    let _ = reply.send(self.hardware.capabilities());
                }
                Command::Capture { touched, reply } => {
                    let _ = reply.send(transaction::capture(&self.hardware, &touched));
                }
                Command::CaptureAll(reply) => {
                    let _ = reply.send(transaction::capture_all(&self.hardware));
                }
                Command::Apply {
                    spec,
                    rollback_to,
                    settle,
                    reply,
                } => {
                    let result = transaction::apply(
                        &mut self.hardware,
                        &spec,
                        &rollback_to,
                        settle,
                        &mut self.gpu_support,
                    );
                    let _ = reply.send(result);
                }
                Command::Restore {
                    snapshot,
                    settle,
                    reply,
                } => {
                    let _ = reply.send(transaction::restore(&mut self.hardware, &snapshot, settle));
                }
            }
        }
        tracing::debug!("hardware thread stopped");
    }

    fn check<T>(&mut self, source: &'static str, result: Result<T, HalError>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                let key = format!("{source}: {error}");
                if self.reported.insert(key) {
                    tracing::warn!(
                        "{source} unavailable: {error} (repeats are logged at debug level)"
                    );
                } else {
                    tracing::debug!("{source} unavailable: {error}");
                }
                None
            }
        }
    }

    fn snapshot(&mut self) -> HardwareSnapshot {
        let thermal_profile = match self.hardware.thermal.as_ref().map(|t| t.current()) {
            Some(result) => self.check("thermal profile", result),
            None => None,
        };
        let power_source = match self
            .hardware
            .power_source
            .as_ref()
            .map(|p| p.power_source())
        {
            Some(result) => self.check("power source", result),
            None => None,
        };
        let turbo = match self.hardware.turbo.as_ref().map(|t| t.enabled()) {
            Some(result) => self.check("turbo", result),
            None => None,
        };
        let cpu_limits = match self.hardware.cpu_power.as_ref().map(|c| c.limits()) {
            Some(result) => self.check("RAPL limits", result),
            None => None,
        };
        let cpu_power = self.cpu_power();
        let (cpu_temperature, ec_gpu_temperature) = match self.hardware.temperatures.as_ref() {
            Some(sensors) => {
                let (cpu, gpu) = (sensors.cpu(), sensors.gpu_ec());
                (
                    self.check("CPU temperature", cpu),
                    self.check("EC GPU temperature", gpu),
                )
            }
            None => (None, None),
        };
        let fans = self.fan_snapshots();
        let gpu = self.gpu_snapshot();
        let gpu_temperature = gpu
            .as_ref()
            .and_then(|g| g.reading)
            .and_then(|r| r.temperature)
            .or(ec_gpu_temperature);
        HardwareSnapshot {
            thermal_profile,
            power_source,
            turbo,
            cpu_limits,
            cpu_temperature,
            gpu_temperature,
            cpu_power,
            fans,
            gpu,
        }
    }

    fn cpu_power(&mut self) -> Option<Watts> {
        let result = self.hardware.cpu_power.as_ref()?.energy();
        let reading = self.check("RAPL energy counter", result)?;
        let now = Instant::now();
        let previous = self.last_energy.replace((reading, now));
        let (before, at) = previous?;
        average_power(before, reading, now.saturating_duration_since(at))
    }

    fn fan_snapshots(&mut self) -> Vec<FanSnapshot> {
        let fans = self.fans.clone();
        let mut snapshots = Vec::with_capacity(fans.len());
        for info in fans {
            let Some(port) = self.hardware.fans.as_ref() else {
                break;
            };
            let (rpm, boost) = (port.rpm(info.id), port.boost(info.id));
            let rpm = self.check("fan speed", rpm);
            let boost = if info.boost_writable {
                self.check("fan boost", boost)
            } else {
                None
            };
            let percent = rpm
                .zip(info.max_rpm)
                .and_then(|(rpm, max)| Percent::ratio_clamped(rpm.get(), max.get()));
            snapshots.push(FanSnapshot {
                id: info.id,
                rpm,
                percent,
                boost,
            });
        }
        snapshots
    }

    fn gpu_snapshot(&mut self) -> Option<GpuSnapshot> {
        let suspended = self.hardware.gpu.as_ref()?.is_runtime_suspended();
        // Unknown power state: assume asleep rather than risk waking the GPU.
        let runtime_suspended = self
            .check("GPU runtime power state", suspended)
            .unwrap_or(true);
        let reading = if runtime_suspended {
            None
        } else {
            let result = self.hardware.gpu.as_ref()?.read();
            self.check("GPU readings", result)
        };
        Some(GpuSnapshot {
            runtime_suspended,
            reading,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ufo_hal::mock::MockHal;

    #[tokio::test]
    async fn snapshot_reads_every_port() {
        let mock = MockHal::g15_5530();
        let handle = HardwareHandle::spawn(mock.hardware()).unwrap();
        let snapshot = handle.snapshot().await.unwrap();
        assert_eq!(snapshot.thermal_profile, Some(ThermalProfile::Performance));
        assert_eq!(snapshot.power_source, Some(PowerSource::Ac));
        assert_eq!(snapshot.turbo, Some(true));
        assert_eq!(snapshot.cpu_temperature.unwrap().as_millidegrees(), 56_000);
        assert_eq!(snapshot.fans.len(), 2);
        assert_eq!(
            snapshot.fans[0].percent.unwrap().get(),
            100,
            "4991 RPM over a 4800 RPM maximum is clamped"
        );
        assert_eq!(snapshot.cpu_power, None, "power needs two energy readings");
        let gpu = snapshot.gpu.unwrap();
        assert!(!gpu.runtime_suspended);
        assert_eq!(
            snapshot.gpu_temperature,
            gpu.reading.unwrap().temperature,
            "the driver temperature wins while the GPU is awake"
        );
        assert_eq!(handle.capabilities().await.unwrap().fans.len(), 2);
    }

    #[tokio::test]
    async fn cpu_power_comes_from_energy_deltas() {
        let mock = MockHal::g15_5530();
        let handle = HardwareHandle::spawn(mock.hardware()).unwrap();
        handle.snapshot().await.unwrap();
        mock.with_state(|s| s.energy.microjoules += 30_000_000);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let power = handle.snapshot().await.unwrap().cpu_power.unwrap();
        assert!(power.as_watts() > 1.0, "{power}");
    }

    #[tokio::test]
    async fn suspended_gpu_falls_back_to_the_ec_temperature() {
        let mock = MockHal::g15_5530();
        mock.with_state(|s| {
            let gpu = s.gpu.as_mut().unwrap();
            gpu.suspended = true;
            gpu.reading.temperature = Some(Celsius::from_degrees(70.0).unwrap());
        });
        let handle = HardwareHandle::spawn(mock.hardware()).unwrap();
        let snapshot = handle.snapshot().await.unwrap();
        let gpu = snapshot.gpu.unwrap();
        assert!(gpu.runtime_suspended && gpu.reading.is_none());
        assert_eq!(snapshot.gpu_temperature.unwrap().as_millidegrees(), 44_000);
    }

    #[tokio::test]
    async fn failing_sensors_leave_gaps() {
        let mock = MockHal::g15_5530();
        mock.with_state(|s| s.cpu_temperature = None);
        let handle = HardwareHandle::spawn(mock.hardware()).unwrap();
        for _ in 0..2 {
            let snapshot = handle.snapshot().await.unwrap();
            assert_eq!(snapshot.cpu_temperature, None);
            assert!(snapshot.thermal_profile.is_some());
        }
    }
}
