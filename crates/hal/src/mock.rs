//! In-memory HAL with programmable failures, for tests of the daemon logic.
//!
//! All ports share one [`MockState`]; a test keeps the [`MockHal`] handle to inspect the
//! write log, inject failures and simulate external changes (firmware reverting a limit,
//! temperature rising, AC unplugged).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ufo_core::capabilities::CpuPowerCapabilities;
use ufo_core::gpu::{GpuCapabilities, GpuClockRange, GpuReading};
use ufo_core::hal::{
    CpuPowerControl, FanControl, GpuControl, HalError, Hardware, PowerSourceSensor,
    TemperatureSensors, ThermalProfileControl, TurboControl,
};
use ufo_core::power::{
    CpuPowerLimits, CpuPowerState, EnergyReading, PowerSource, RaplZoneLimits, WattRange,
};
use ufo_core::reconcile::Knob;
use ufo_core::thermal::{FanId, FanInfo, ThermalProfile};
use ufo_core::units::{Celsius, ClockMhz, FanBoost, Rpm, Watts};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MockWrite {
    ThermalProfile(ThermalProfile),
    FanBoost(FanId, FanBoost),
    CpuLimits(CpuPowerLimits),
    Turbo(bool),
    GpuPowerLimit(Watts),
    GpuLockClocks(GpuClockRange),
    GpuResetClocks,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockFan {
    pub info: FanInfo,
    pub rpm: Rpm,
    pub boost: FanBoost,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockGpu {
    pub capabilities: GpuCapabilities,
    pub reading: GpuReading,
    pub suspended: bool,
    pub power_limit_supported: bool,
    pub locked_clocks: Option<GpuClockRange>,
}

#[derive(Debug, Clone)]
struct Failure {
    error: HalError,
    persistent: bool,
}

#[derive(Debug, Clone)]
pub struct MockState {
    pub thermal_handler: String,
    pub thermal_choices: Vec<ThermalProfile>,
    pub thermal_profile: ThermalProfile,
    pub fans: Vec<MockFan>,
    pub cpu_capabilities: CpuPowerCapabilities,
    pub cpu_power: CpuPowerState,
    pub energy: EnergyReading,
    pub turbo: bool,
    pub cpu_temperature: Option<Celsius>,
    pub gpu_ec_temperature: Option<Celsius>,
    pub power_source: PowerSource,
    pub gpu: Option<MockGpu>,
    pub writes: Vec<MockWrite>,
    failures: BTreeMap<Knob, Failure>,
    ignored: BTreeSet<Knob>,
}

impl MockState {
    /// State mirroring the Dell G15 5530 inventory in G-Mode (`performance`).
    pub fn g15_5530() -> Self {
        let fan = |id: FanId, label: &str| MockFan {
            info: FanInfo {
                id,
                label: Some(label.to_owned()),
                max_rpm: Some(const { Rpm::new_const(4800) }),
                boost_writable: true,
            },
            rpm: const { Rpm::new_const(4991) },
            boost: FanBoost::new(100),
        };
        Self {
            thermal_handler: "alienware-wmi".to_owned(),
            thermal_choices: vec![
                ThermalProfile::LowPower,
                ThermalProfile::Quiet,
                ThermalProfile::Balanced,
                ThermalProfile::BalancedPerformance,
                ThermalProfile::Performance,
                ThermalProfile::Custom,
            ],
            thermal_profile: ThermalProfile::Performance,
            fans: vec![
                fan(const { FanId::new_const(1) }, "CPU Fan"),
                fan(const { FanId::new_const(2) }, "GPU Fan"),
            ],
            cpu_capabilities: CpuPowerCapabilities {
                msr: true,
                mmio: true,
                pl2: true,
                energy_counter: true,
            },
            cpu_power: CpuPowerState {
                msr: Some(RaplZoneLimits {
                    pl1: const { Watts::from_milliwatts_const(60_000) },
                    pl2: Some(const { Watts::from_milliwatts_const(80_000) }),
                }),
                mmio: Some(RaplZoneLimits {
                    pl1: const { Watts::from_milliwatts_const(116_000) },
                    pl2: Some(const { Watts::from_milliwatts_const(116_000) }),
                }),
            },
            energy: EnergyReading {
                microjoules: 0,
                max_range_microjoules: 262_143_328_850,
            },
            turbo: true,
            cpu_temperature: Some(const { Celsius::from_millidegrees_const(56_000) }),
            gpu_ec_temperature: Some(const { Celsius::from_millidegrees_const(44_000) }),
            power_source: PowerSource::Ac,
            gpu: Some(MockGpu {
                capabilities: GpuCapabilities {
                    name: "NVIDIA GeForce RTX 3050 6GB Laptop GPU".to_owned(),
                    power_limit_range: Some(
                        const {
                            WattRange::new_const(
                                Watts::from_milliwatts_const(1_000),
                                Watts::from_milliwatts_const(95_000),
                            )
                        },
                    ),
                    default_power_limit: Some(const { Watts::from_milliwatts_const(80_000) }),
                    max_graphics_clock: Some(const { ClockMhz::new_const(2100) }),
                    supports_locked_clocks: true,
                },
                reading: GpuReading {
                    power: Some(const { Watts::from_milliwatts_const(8_500) }),
                    temperature: Some(const { Celsius::from_millidegrees_const(44_000) }),
                    graphics_clock: Some(const { ClockMhz::new_const(210) }),
                    power_limit: Some(const { Watts::from_milliwatts_const(80_000) }),
                    enforced_power_limit: Some(const { Watts::from_milliwatts_const(85_000) }),
                },
                suspended: false,
                power_limit_supported: true,
                locked_clocks: None,
            }),
            writes: Vec::new(),
            failures: BTreeMap::new(),
            ignored: BTreeSet::new(),
        }
    }

    /// Records the attempt. `Ok(false)` means the hardware ignored the write, which the port
    /// reports as a read-back mismatch.
    fn attempt(&mut self, knob: Knob, write: MockWrite) -> Result<bool, HalError> {
        if let Some(failure) = self.failures.get(&knob).cloned() {
            if !failure.persistent {
                self.failures.remove(&knob);
            }
            return Err(failure.error);
        }
        self.writes.push(write);
        Ok(!self.ignored.contains(&knob))
    }

    fn fan_mut(&mut self, fan: FanId) -> Result<&mut MockFan, HalError> {
        self.fans
            .iter_mut()
            .find(|f| f.info.id == fan)
            .ok_or_else(|| HalError::NotFound(format!("mock fan {fan}")))
    }
}

fn ignored(knob: Knob, written: impl Display, read: impl Display) -> HalError {
    HalError::ReadbackMismatch {
        knob: knob.to_string(),
        written: written.to_string(),
        read: read.to_string(),
    }
}

#[derive(Debug, Clone)]
pub struct MockHal {
    state: Arc<Mutex<MockState>>,
}

impl MockHal {
    pub fn new(state: MockState) -> Self {
        Self {
            state: Arc::new(Mutex::new(state)),
        }
    }

    pub fn g15_5530() -> Self {
        Self::new(MockState::g15_5530())
    }

    /// Hardware ports backed by this mock. The GPU port exists only if the state has a GPU.
    pub fn hardware(&self) -> Hardware {
        let (handler, has_gpu) = {
            let state = self.lock();
            (state.thermal_handler.clone(), state.gpu.is_some())
        };
        Hardware {
            thermal: Some(Box::new(MockThermal {
                hal: self.clone(),
                handler,
            })),
            fans: Some(Box::new(MockFans(self.clone()))),
            cpu_power: Some(Box::new(MockCpu(self.clone()))),
            turbo: Some(Box::new(MockTurbo(self.clone()))),
            temperatures: Some(Box::new(MockTemperatures(self.clone()))),
            power_source: Some(Box::new(MockPowerSource(self.clone()))),
            gpu: has_gpu.then(|| Box::new(MockGpuPort(self.clone())) as Box<dyn GpuControl>),
        }
    }

    pub fn with_state<R>(&self, f: impl FnOnce(&mut MockState) -> R) -> R {
        f(&mut self.lock())
    }

    pub fn writes(&self) -> Vec<MockWrite> {
        self.lock().writes.clone()
    }

    pub fn clear_writes(&self) {
        self.lock().writes.clear();
    }

    pub fn fail_once(&self, knob: Knob, error: HalError) {
        self.lock().failures.insert(
            knob,
            Failure {
                error,
                persistent: false,
            },
        );
    }

    pub fn fail_always(&self, knob: Knob, error: HalError) {
        self.lock().failures.insert(
            knob,
            Failure {
                error,
                persistent: true,
            },
        );
    }

    pub fn clear_failures(&self) {
        let mut state = self.lock();
        state.failures.clear();
        state.ignored.clear();
    }

    /// Writes to `knob` appear to succeed but do not change the value, like firmware that
    /// silently refuses a setting.
    pub fn ignore_writes(&self, knob: Knob) {
        self.lock().ignored.insert(knob);
    }

    fn lock(&self) -> MutexGuard<'_, MockState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug)]
struct MockThermal {
    hal: MockHal,
    handler: String,
}

impl ThermalProfileControl for MockThermal {
    fn handler_name(&self) -> &str {
        &self.handler
    }

    fn choices(&self) -> Result<Vec<ThermalProfile>, HalError> {
        Ok(self.hal.lock().thermal_choices.clone())
    }

    fn current(&self) -> Result<ThermalProfile, HalError> {
        Ok(self.hal.lock().thermal_profile)
    }

    fn set(&mut self, profile: ThermalProfile) -> Result<(), HalError> {
        let mut state = self.hal.lock();
        if !state.thermal_choices.contains(&profile) {
            return Err(HalError::NotSupported(format!("mock profile {profile}")));
        }
        if !state.attempt(Knob::ThermalProfile, MockWrite::ThermalProfile(profile))? {
            return Err(ignored(
                Knob::ThermalProfile,
                profile,
                state.thermal_profile,
            ));
        }
        state.thermal_profile = profile;
        Ok(())
    }
}

#[derive(Debug)]
struct MockFans(MockHal);

impl FanControl for MockFans {
    fn fans(&self) -> Vec<FanInfo> {
        self.0.lock().fans.iter().map(|f| f.info.clone()).collect()
    }

    fn rpm(&self, fan: FanId) -> Result<Rpm, HalError> {
        Ok(self.0.lock().fan_mut(fan)?.rpm)
    }

    fn boost(&self, fan: FanId) -> Result<FanBoost, HalError> {
        Ok(self.0.lock().fan_mut(fan)?.boost)
    }

    fn set_boost(&mut self, fan: FanId, boost: FanBoost) -> Result<(), HalError> {
        let mut state = self.0.lock();
        let current = {
            let entry = state.fan_mut(fan)?;
            if !entry.info.boost_writable {
                return Err(HalError::NotSupported(format!("mock boost for fan {fan}")));
            }
            entry.boost
        };
        let knob = Knob::FanBoost(fan);
        if !state.attempt(knob, MockWrite::FanBoost(fan, boost))? {
            return Err(ignored(knob, boost, current));
        }
        state.fan_mut(fan)?.boost = boost;
        Ok(())
    }
}

#[derive(Debug)]
struct MockCpu(MockHal);

impl CpuPowerControl for MockCpu {
    fn capabilities(&self) -> CpuPowerCapabilities {
        self.0.lock().cpu_capabilities
    }

    fn limits(&self) -> Result<CpuPowerState, HalError> {
        Ok(self.0.lock().cpu_power)
    }

    fn set_limits(&mut self, limits: CpuPowerLimits) -> Result<(), HalError> {
        let mut state = self.0.lock();
        if !state.cpu_capabilities.msr {
            return Err(HalError::NotSupported("mock RAPL MSR".to_owned()));
        }
        if !state.attempt(Knob::CpuLimits, MockWrite::CpuLimits(limits))? {
            let read = state
                .cpu_power
                .msr
                .map_or_else(|| "nothing".to_owned(), |z| z.pl1.to_string());
            return Err(ignored(Knob::CpuLimits, limits, read));
        }
        let pl2 = state.cpu_capabilities.pl2.then_some(limits.pl2());
        state.cpu_power.msr = Some(RaplZoneLimits {
            pl1: limits.pl1(),
            pl2,
        });
        Ok(())
    }

    fn energy(&self) -> Result<EnergyReading, HalError> {
        Ok(self.0.lock().energy)
    }
}

#[derive(Debug)]
struct MockTurbo(MockHal);

impl TurboControl for MockTurbo {
    fn enabled(&self) -> Result<bool, HalError> {
        Ok(self.0.lock().turbo)
    }

    fn set_enabled(&mut self, enabled: bool) -> Result<(), HalError> {
        let mut state = self.0.lock();
        if !state.attempt(Knob::Turbo, MockWrite::Turbo(enabled))? {
            return Err(ignored(Knob::Turbo, enabled, state.turbo));
        }
        state.turbo = enabled;
        Ok(())
    }
}

#[derive(Debug)]
struct MockTemperatures(MockHal);

fn sensor(value: Option<Celsius>, name: &str) -> Result<Celsius, HalError> {
    value.ok_or_else(|| HalError::Io {
        source_name: format!("mock {name} temperature"),
        message: "sensor unavailable".to_owned(),
    })
}

impl TemperatureSensors for MockTemperatures {
    fn cpu(&self) -> Result<Celsius, HalError> {
        sensor(self.0.lock().cpu_temperature, "CPU")
    }

    fn gpu_ec(&self) -> Result<Celsius, HalError> {
        sensor(self.0.lock().gpu_ec_temperature, "GPU")
    }
}

#[derive(Debug)]
struct MockPowerSource(MockHal);

impl PowerSourceSensor for MockPowerSource {
    fn power_source(&self) -> Result<PowerSource, HalError> {
        Ok(self.0.lock().power_source)
    }
}

#[derive(Debug)]
struct MockGpuPort(MockHal);

impl MockGpuPort {
    fn with_awake_gpu<R>(
        &self,
        f: impl FnOnce(&mut MockState) -> Result<R, HalError>,
    ) -> Result<R, HalError> {
        let mut state = self.0.lock();
        match &state.gpu {
            None => Err(HalError::NotFound("mock GPU".to_owned())),
            Some(gpu) if gpu.suspended => Err(HalError::Suspended("mock GPU".to_owned())),
            Some(_) => f(&mut state),
        }
    }
}

impl GpuControl for MockGpuPort {
    fn capabilities(&self) -> GpuCapabilities {
        self.0
            .lock()
            .gpu
            .as_ref()
            .map(|gpu| gpu.capabilities.clone())
            .unwrap_or_else(|| GpuCapabilities {
                name: String::new(),
                power_limit_range: None,
                default_power_limit: None,
                max_graphics_clock: None,
                supports_locked_clocks: false,
            })
    }

    fn is_runtime_suspended(&self) -> Result<bool, HalError> {
        self.0
            .lock()
            .gpu
            .as_ref()
            .map(|gpu| gpu.suspended)
            .ok_or_else(|| HalError::NotFound("mock GPU".to_owned()))
    }

    fn read(&self) -> Result<GpuReading, HalError> {
        self.with_awake_gpu(|state| Ok(state.gpu.as_ref().map(|g| g.reading).unwrap_or_default()))
    }

    fn set_power_limit(&mut self, limit: Watts) -> Result<(), HalError> {
        self.with_awake_gpu(|state| {
            if !state.gpu.as_ref().is_some_and(|g| g.power_limit_supported) {
                return Err(HalError::NotSupported("mock GPU power limit".to_owned()));
            }
            let knob = Knob::GpuPowerLimit;
            if !state.attempt(knob, MockWrite::GpuPowerLimit(limit))? {
                return Err(ignored(knob, limit, "unchanged"));
            }
            if let Some(gpu) = state.gpu.as_mut() {
                gpu.reading.power_limit = Some(limit);
                gpu.reading.enforced_power_limit = Some(limit);
            }
            Ok(())
        })
    }

    fn lock_clocks(&mut self, range: GpuClockRange) -> Result<(), HalError> {
        self.with_awake_gpu(|state| {
            if !state.attempt(Knob::GpuClocks, MockWrite::GpuLockClocks(range))? {
                return Err(ignored(Knob::GpuClocks, range, "unchanged"));
            }
            if let Some(gpu) = state.gpu.as_mut() {
                gpu.locked_clocks = Some(range);
            }
            Ok(())
        })
    }

    fn reset_clocks(&mut self) -> Result<(), HalError> {
        self.with_awake_gpu(|state| {
            if !state.attempt(Knob::GpuClocks, MockWrite::GpuResetClocks)? {
                return Err(ignored(Knob::GpuClocks, "reset", "unchanged"));
            }
            if let Some(gpu) = state.gpu.as_mut() {
                gpu.locked_clocks = None;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(watts: f64) -> Watts {
        Watts::from_watts(watts).unwrap()
    }

    #[test]
    fn writes_are_applied_and_logged_in_order() {
        let mock = MockHal::g15_5530();
        let mut hw = mock.hardware();
        let limits = CpuPowerLimits::new(w(35.0), w(45.0)).unwrap();
        hw.thermal
            .as_mut()
            .unwrap()
            .set(ThermalProfile::Custom)
            .unwrap();
        hw.cpu_power.as_mut().unwrap().set_limits(limits).unwrap();
        hw.fans
            .as_mut()
            .unwrap()
            .set_boost(FanId::new(1).unwrap(), FanBoost::new(150))
            .unwrap();
        hw.turbo.as_mut().unwrap().set_enabled(false).unwrap();
        assert_eq!(
            mock.writes(),
            vec![
                MockWrite::ThermalProfile(ThermalProfile::Custom),
                MockWrite::CpuLimits(limits),
                MockWrite::FanBoost(FanId::new(1).unwrap(), FanBoost::new(150)),
                MockWrite::Turbo(false),
            ]
        );
        assert_eq!(
            hw.cpu_power
                .as_ref()
                .unwrap()
                .limits()
                .unwrap()
                .msr
                .unwrap()
                .pl1,
            w(35.0)
        );
        assert_eq!(
            hw.capabilities().thermal_handler.as_deref(),
            Some("alienware-wmi")
        );
    }

    #[test]
    fn injected_failures() {
        let mock = MockHal::g15_5530();
        let mut hw = mock.hardware();
        let thermal = hw.thermal.as_mut().unwrap();
        mock.fail_once(Knob::ThermalProfile, HalError::Rejected("x".to_owned()));
        assert_eq!(
            thermal.set(ThermalProfile::Quiet),
            Err(HalError::Rejected("x".to_owned()))
        );
        thermal.set(ThermalProfile::Quiet).unwrap();

        mock.fail_always(Knob::Turbo, HalError::PermissionDenied("t".to_owned()));
        let turbo = hw.turbo.as_mut().unwrap();
        assert!(turbo.set_enabled(false).is_err());
        assert!(turbo.set_enabled(false).is_err());
        mock.clear_failures();
        turbo.set_enabled(false).unwrap();
    }

    #[test]
    fn ignored_writes_surface_as_readback_mismatch() {
        let mock = MockHal::g15_5530();
        let mut hw = mock.hardware();
        mock.ignore_writes(Knob::CpuLimits);
        let result = hw
            .cpu_power
            .as_mut()
            .unwrap()
            .set_limits(CpuPowerLimits::new(w(35.0), w(45.0)).unwrap());
        assert!(matches!(result, Err(HalError::ReadbackMismatch { .. })));
        assert_eq!(
            hw.cpu_power
                .as_ref()
                .unwrap()
                .limits()
                .unwrap()
                .msr
                .unwrap()
                .pl1,
            w(60.0)
        );
    }

    #[test]
    fn external_changes_are_visible_to_ports() {
        let mock = MockHal::g15_5530();
        let hw = mock.hardware();
        mock.with_state(|s| {
            s.thermal_profile = ThermalProfile::Balanced;
            s.cpu_temperature = None;
            s.power_source = PowerSource::Battery;
        });
        assert_eq!(
            hw.thermal.as_ref().unwrap().current().unwrap(),
            ThermalProfile::Balanced
        );
        assert!(hw.temperatures.as_ref().unwrap().cpu().is_err());
        assert_eq!(
            hw.power_source.as_ref().unwrap().power_source().unwrap(),
            PowerSource::Battery
        );
    }

    #[test]
    fn gpu_power_limit_support_and_suspension() {
        let mock = MockHal::g15_5530();
        let mut hw = mock.hardware();
        let gpu = hw.gpu.as_mut().unwrap();
        gpu.set_power_limit(w(60.0)).unwrap();
        let reading = gpu.read().unwrap();
        assert_eq!(reading.power_limit, Some(w(60.0)));
        assert_eq!(reading.enforced_power_limit, Some(w(60.0)));

        mock.with_state(|s| s.gpu.as_mut().unwrap().power_limit_supported = false);
        assert!(matches!(
            gpu.set_power_limit(w(50.0)),
            Err(HalError::NotSupported(_))
        ));
        let range =
            GpuClockRange::new(ClockMhz::new(210).unwrap(), ClockMhz::new(1200).unwrap()).unwrap();
        gpu.lock_clocks(range).unwrap();
        assert_eq!(
            mock.with_state(|s| s.gpu.as_ref().unwrap().locked_clocks),
            Some(range)
        );

        mock.with_state(|s| s.gpu.as_mut().unwrap().suspended = true);
        assert!(gpu.is_runtime_suspended().unwrap());
        assert!(matches!(gpu.read(), Err(HalError::Suspended(_))));
    }

    #[test]
    fn machine_without_gpu_has_no_gpu_port() {
        let mut state = MockState::g15_5530();
        state.gpu = None;
        assert!(MockHal::new(state).hardware().gpu.is_none());
    }
}
