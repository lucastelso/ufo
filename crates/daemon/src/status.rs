//! Daemon status: why control is allowed or refused, and the latest hardware state.

use ufo_core::dbus::{AgentDto, FanBoostDto, GpuStateDto, RaplLimitsDto, StateDto, WatchdogDto};
use ufo_core::power::PowerSource;

use crate::actor::HardwareSnapshot;
use crate::agents::AgentStatus;

#[derive(Debug, Clone)]
pub struct Status {
    /// `--observe-only` on the command line.
    pub forced_observe_only: bool,
    /// An invalid `safety.toml`: the daemon fails closed.
    pub policy_error: Option<String>,
    pub running_as_root: bool,
    pub agents: Result<Vec<AgentStatus>, String>,
    pub snapshot: Option<HardwareSnapshot>,
}

impl Status {
    pub fn new(
        forced_observe_only: bool,
        policy_error: Option<String>,
        running_as_root: bool,
    ) -> Self {
        Self {
            forced_observe_only,
            policy_error,
            running_as_root,
            agents: Err("conflicting services not checked yet".to_owned()),
            snapshot: None,
        }
    }

    /// Every reason that forbids hardware writes; empty means control is allowed.
    pub fn observe_only_reasons(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        if self.forced_observe_only {
            reasons.push("started with --observe-only".to_owned());
        }
        if let Some(error) = &self.policy_error {
            reasons.push(format!("safety policy rejected: {error}"));
        }
        if !self.running_as_root {
            reasons.push("not running as root".to_owned());
        }
        match &self.agents {
            Ok(agents) => reasons.extend(
                agents
                    .iter()
                    .filter(|a| a.blocks())
                    .map(|a| format!("{} is {}", a.unit, a.active_state)),
            ),
            Err(error) => reasons.push(error.clone()),
        }
        reasons
    }

    pub fn is_observe_only(&self) -> bool {
        !self.observe_only_reasons().is_empty()
    }

    pub fn to_dto(&self) -> StateDto {
        let reasons = self.observe_only_reasons();
        let snapshot = self.snapshot.clone().unwrap_or_default();
        let limits = snapshot.cpu_limits.unwrap_or_default();
        StateDto {
            observe_only: !reasons.is_empty(),
            observe_only_reasons: reasons,
            thermal_profile: snapshot
                .thermal_profile
                .map(|p| p.as_kernel_str().to_owned()),
            power_source: snapshot
                .power_source
                .unwrap_or(PowerSource::Unknown)
                .to_string(),
            turbo: snapshot.turbo,
            cpu_msr: limits.msr.map(RaplLimitsDto::from),
            cpu_mmio: limits.mmio.map(RaplLimitsDto::from),
            cpu_effective: limits.effective().map(RaplLimitsDto::from),
            fan_boost: snapshot
                .fans
                .iter()
                .filter_map(|fan| {
                    fan.boost.map(|boost| FanBoostDto {
                        fan: fan.id.channel(),
                        boost: boost.get(),
                    })
                })
                .collect(),
            gpu: snapshot.gpu.as_ref().map(|gpu| GpuStateDto {
                runtime_suspended: gpu.runtime_suspended,
                power_limit_w: gpu
                    .reading
                    .and_then(|r| r.power_limit)
                    .map(|w| w.as_watts()),
                enforced_power_limit_w: gpu
                    .reading
                    .and_then(|r| r.enforced_power_limit)
                    .map(|w| w.as_watts()),
            }),
            agents: self
                .agents
                .as_ref()
                .map(|agents| agents.iter().map(AgentDto::from).collect())
                .unwrap_or_default(),
            active_profile: None,
            experiment: None,
            watchdog: WatchdogDto::default(),
            contended: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn awccd(state: &str) -> AgentStatus {
        AgentStatus {
            unit: "awccd.service".to_owned(),
            installed: true,
            active_state: state.to_owned(),
            blocks_control: true,
        }
    }

    #[test]
    fn control_requires_root_a_valid_policy_and_no_blocking_agent() {
        let mut status = Status::new(false, None, true);
        status.agents = Ok(vec![awccd("inactive")]);
        assert!(!status.is_observe_only());

        status.agents = Ok(vec![awccd("active")]);
        assert_eq!(
            status.observe_only_reasons(),
            vec!["awccd.service is active"]
        );

        let mut status = Status::new(true, Some("bad cpu section".to_owned()), false);
        status.agents = Err("cannot query systemd".to_owned());
        let reasons = status.observe_only_reasons();
        assert_eq!(reasons.len(), 4, "{reasons:?}");
        assert!(reasons[1].contains("bad cpu section"));
    }

    #[test]
    fn agents_are_unchecked_until_detection_runs() {
        let status = Status::new(false, None, true);
        assert!(
            status.is_observe_only(),
            "fails closed before the first check"
        );
        let dto = status.to_dto();
        assert!(dto.observe_only && dto.agents.is_empty());
        assert_eq!(dto.power_source, "unknown");
    }
}
