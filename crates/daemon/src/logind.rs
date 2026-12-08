//! logind integration (ADR-011): experiments are rolled back before suspend and the active
//! settings re-applied after resume. A delay inhibitor keeps the machine awake until the
//! rollback has finished.

use futures_util::StreamExt;
use zbus::{Connection, OwnedFd};

use crate::service::Daemon;

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Login1Manager {
    fn inhibit(&self, what: &str, who: &str, why: &str, mode: &str) -> zbus::Result<OwnedFd>;

    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

/// Follows `PrepareForSleep` until the bus connection closes.
pub async fn watch_sleep(daemon: Daemon, system: Connection) {
    if let Err(error) = follow(daemon, system).await {
        tracing::warn!("suspend handling unavailable: {error:#}");
    }
}

async fn follow(daemon: Daemon, system: Connection) -> anyhow::Result<()> {
    let manager = Login1ManagerProxy::new(&system).await?;
    let mut signals = manager.receive_prepare_for_sleep().await?;
    let mut inhibitor = inhibit(&manager).await;
    while let Some(signal) = signals.next().await {
        let start = signal.args()?.start;
        tracing::info!("{}", if start { "suspending" } else { "resumed" });
        daemon.on_prepare_for_sleep(start).await;
        if start {
            // Closing the descriptor releases the delay.
            drop(inhibitor.take());
        } else {
            inhibitor = inhibit(&manager).await;
        }
    }
    Ok(())
}

async fn inhibit(manager: &Login1ManagerProxy<'_>) -> Option<OwnedFd> {
    match manager
        .inhibit(
            "sleep",
            "ufod",
            "Roll back running experiments before suspend",
            "delay",
        )
        .await
    {
        Ok(fd) => Some(fd),
        Err(error) => {
            tracing::warn!(
                "no sleep inhibitor; a suspend may start before the rollback ends: {error}"
            );
            None
        }
    }
}
