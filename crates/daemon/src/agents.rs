//! Detection of services that write to the same hardware (ADR-007), through the systemd D-Bus
//! API rather than subprocesses.

use ufo_core::dbus::AgentDto;
use zbus::{Connection, OwnedObjectPath};

/// Known agents. Only those that write through side channels ufo cannot reconcile with block
/// control; the others are reconciled with backoff and reported.
const KNOWN_AGENTS: &[(&str, bool)] = &[
    // AWCC writes through acpi_call on demand and on the G key.
    ("awccd.service", true),
    ("thermald.service", false),
    ("tuned.service", false),
    ("tuned-ppd.service", false),
    ("power-profiles-daemon.service", false),
    ("nvidia-powerd.service", false),
];

const NO_SUCH_UNIT: &str = "org.freedesktop.systemd1.NoSuchUnit";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentStatus {
    pub unit: String,
    pub active_state: String,
    pub blocks_control: bool,
}

impl AgentStatus {
    pub fn is_active(&self) -> bool {
        matches!(
            self.active_state.as_str(),
            "active" | "activating" | "reloading"
        )
    }

    pub fn blocks(&self) -> bool {
        self.blocks_control && self.is_active()
    }
}

impl From<&AgentStatus> for AgentDto {
    fn from(agent: &AgentStatus) -> Self {
        Self {
            unit: agent.unit.clone(),
            active_state: agent.active_state.clone(),
            blocks_control: agent.blocks_control,
        }
    }
}

#[zbus::proxy(
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1"
)]
trait SystemdManager {
    fn get_unit(&self, name: &str) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "org.freedesktop.systemd1.Unit",
    default_service = "org.freedesktop.systemd1"
)]
trait SystemdUnit {
    #[zbus(property)]
    fn active_state(&self) -> zbus::Result<String>;
}

pub enum AgentDetector {
    /// Queries systemd on the system bus.
    Systemd(Connection),
    /// Fixed answer, for tests and development.
    Fixed(Result<Vec<AgentStatus>, String>),
}

impl AgentDetector {
    /// Current state of every known agent. An error means the state is unknown, which the
    /// daemon treats as a reason to stay observe-only.
    pub async fn detect(&self) -> Result<Vec<AgentStatus>, String> {
        match self {
            AgentDetector::Fixed(result) => result.clone(),
            AgentDetector::Systemd(connection) => query_systemd(connection)
                .await
                .map_err(|e| format!("cannot query systemd for conflicting services: {e}")),
        }
    }
}

async fn query_systemd(connection: &Connection) -> zbus::Result<Vec<AgentStatus>> {
    let manager = SystemdManagerProxy::new(connection).await?;
    let mut agents = Vec::with_capacity(KNOWN_AGENTS.len());
    for (unit, blocks_control) in KNOWN_AGENTS {
        let active_state = match manager.get_unit(unit).await {
            Ok(path) => {
                SystemdUnitProxy::builder(connection)
                    .path(path)
                    .build()
                    .await?
                    .active_state()
                    .await?
            }
            // Units that are not loaded are not running.
            Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == NO_SUCH_UNIT => {
                "inactive".to_owned()
            }
            Err(error) => return Err(error),
        };
        agents.push(AgentStatus {
            unit: (*unit).to_owned(),
            active_state,
            blocks_control: *blocks_control,
        });
    }
    Ok(agents)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(unit: &str, state: &str, blocks: bool) -> AgentStatus {
        AgentStatus {
            unit: unit.to_owned(),
            active_state: state.to_owned(),
            blocks_control: blocks,
        }
    }

    #[test]
    fn only_active_blocking_agents_block() {
        assert!(agent("awccd.service", "active", true).blocks());
        assert!(agent("awccd.service", "activating", true).blocks());
        assert!(!agent("awccd.service", "inactive", true).blocks());
        assert!(!agent("thermald.service", "active", false).blocks());
        assert!(agent("thermald.service", "active", false).is_active());
    }

    #[tokio::test]
    async fn fixed_detector_returns_its_answer() {
        let detector = AgentDetector::Fixed(Err("no systemd".to_owned()));
        assert!(detector.detect().await.is_err());
    }

    /// Queries the real systemd of the machine running the tests (read-only).
    /// Run with `cargo test -p ufo-daemon -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "queries the systemd of the machine running the tests"]
    async fn detects_agents_on_this_machine() {
        let connection = Connection::system().await.unwrap();
        let agents = AgentDetector::Systemd(connection).detect().await.unwrap();
        for agent in &agents {
            println!(
                "{} {} blocks={}",
                agent.unit,
                agent.active_state,
                agent.blocks()
            );
        }
        assert_eq!(agents.len(), KNOWN_AGENTS.len());
    }
}
