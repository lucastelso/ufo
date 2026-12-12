//! logind integration (ADR-011): experiments are rolled back before suspend and the active
//! settings re-applied after resume. A delay inhibitor keeps the machine awake until the
//! rollback has finished. New desktop sessions are reported too, because the desktop applies
//! its own power profile at login (ADR-016).

use futures_util::StreamExt;
use zbus::{Connection, OwnedFd, OwnedObjectPath};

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

    #[zbus(signal)]
    fn session_new(&self, session_id: String, object_path: OwnedObjectPath) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.login1.Session",
    default_service = "org.freedesktop.login1"
)]
trait Login1Session {
    #[zbus(property)]
    fn class(&self) -> zbus::Result<String>;
    #[zbus(property, name = "Type")]
    fn session_type(&self) -> zbus::Result<String>;
}

/// Follows suspend and new sessions until the bus connection closes.
pub async fn watch(daemon: Daemon, system: Connection) {
    let (sleep, sessions) = tokio::join!(
        follow_sleep(daemon.clone(), system.clone()),
        follow_sessions(daemon, system)
    );
    if let Err(error) = sleep {
        tracing::warn!("suspend handling unavailable: {error:#}");
    }
    if let Err(error) = sessions {
        tracing::warn!("logins are not noticed: {error:#}");
    }
}

async fn follow_sessions(daemon: Daemon, system: Connection) -> anyhow::Result<()> {
    let manager = Login1ManagerProxy::new(&system).await?;
    let mut sessions = manager.receive_session_new().await?;
    while let Some(signal) = sessions.next().await {
        let path = signal.args()?.object_path.clone();
        match is_desktop(&system, path).await {
            Ok(true) => daemon.on_user_session().await,
            Ok(false) => {}
            // Short sessions may be gone before their properties are read.
            Err(error) => tracing::debug!("new session ignored: {error}"),
        }
    }
    Ok(())
}

/// Leaves out the login screen, cron jobs and remote shells.
async fn is_desktop(system: &Connection, path: OwnedObjectPath) -> zbus::Result<bool> {
    let session = Login1SessionProxy::builder(system)
        .path(path)
        .build()
        .await?;
    Ok(session.class().await? == "user"
        && matches!(session.session_type().await?.as_str(), "wayland" | "x11"))
}

async fn follow_sleep(daemon: Daemon, system: Connection) -> anyhow::Result<()> {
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
