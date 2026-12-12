//! Connection to ufod: one bus connection for the whole session, the daemon's availability
//! and the forwarding of its signals to the web view as Tauri events.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::StreamExt;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::RwLock;
use ts_rs::TS;
use ufo_core::dbus::client::{ManagerProxy, TelemetryProxy, daemon_error, is_daemon_missing};
use ufo_core::dbus::{BUS_NAME, MetricValueDto, SampleDto};
use zbus::Connection;
use zbus::fdo::DBusProxy;

use crate::tray;

pub const EVENT_DAEMON: &str = "ufo://daemon";
pub const EVENT_SAMPLE: &str = "ufo://sample";
pub const EVENT_STATE: &str = "ufo://state";
pub const EVENT_EXPERIMENT_ENDED: &str = "ufo://experiment-ended";
pub const EVENT_WATCHDOG: &str = "ufo://watchdog";
pub const EVENT_OVERRIDE: &str = "ufo://override";

const RETRY: Duration = Duration::from_secs(3);

/// Error returned to the web view: the daemon's error kind when it refused, otherwise a
/// transport problem (`DaemonMissing`, `Bus`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct UiError {
    pub kind: String,
    pub message: String,
}

impl UiError {
    pub fn new(kind: &str, message: impl Into<String>) -> Self {
        Self {
            kind: kind.to_owned(),
            message: message.into(),
        }
    }
}

impl From<zbus::Error> for UiError {
    fn from(error: zbus::Error) -> Self {
        if let Some((kind, message)) = daemon_error(&error) {
            return Self { kind, message };
        }
        if is_daemon_missing(&error) {
            return Self::new("DaemonMissing", "ufod is not running");
        }
        Self::new("Bus", error.to_string())
    }
}

/// How ufod applied manual settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct ManualOutcome {
    /// `direct`, `experiment` or `released`.
    pub mode: String,
    /// Id of the experiment when `mode` is `experiment`, otherwise empty.
    pub experiment_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct DaemonStatus {
    pub available: bool,
    /// `system`, or `session` for a development daemon.
    pub bus: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
pub struct ExperimentEndedPayload {
    pub id: String,
    pub outcome: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, TS)]
pub struct WatchdogPayload {
    pub sensor: String,
    pub temp_mc: i32,
    pub sustained_s: u32,
}

#[derive(Debug, Clone, Serialize, TS)]
pub struct OverridePayload {
    pub knob: String,
    pub expected: String,
    pub observed: String,
    pub agent: String,
}

pub struct Bridge {
    session: bool,
    connection: RwLock<Option<Connection>>,
    status: Mutex<DaemonStatus>,
}

impl Bridge {
    /// `UFO_GUI_SESSION=1` talks to a development daemon on the session bus.
    pub fn new(session: bool) -> Self {
        Self {
            session,
            connection: RwLock::new(None),
            status: Mutex::new(DaemonStatus {
                available: false,
                bus: if session { "session" } else { "system" }.to_owned(),
                error: Some("connecting".to_owned()),
            }),
        }
    }

    pub async fn connection(&self) -> Result<Connection, UiError> {
        self.connection
            .read()
            .await
            .clone()
            .ok_or_else(|| UiError::new("DaemonMissing", "not connected to the D-Bus bus"))
    }

    pub fn status(&self) -> DaemonStatus {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set_status(&self, app: &AppHandle, available: bool, error: Option<String>) {
        let status = {
            let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
            status.available = available;
            status.error = error;
            status.clone()
        };
        let _ = app.emit(EVENT_DAEMON, status);
    }

    async fn connect(&self) -> zbus::Result<Connection> {
        if self.session {
            Connection::session().await
        } else {
            Connection::system().await
        }
    }
}

/// Connects to the bus (retrying), forwards the daemon's signals and follows the daemon
/// starting and stopping. Runs for the lifetime of the application.
pub async fn supervise(app: AppHandle, bridge: Arc<Bridge>) {
    let connection = loop {
        match bridge.connect().await {
            Ok(connection) => break connection,
            Err(error) => {
                bridge.set_status(&app, false, Some(format!("no D-Bus bus: {error}")));
                tokio::time::sleep(RETRY).await;
            }
        }
    };
    *bridge.connection.write().await = Some(connection.clone());

    if let Err(error) = forward_signals(&app, &connection).await {
        bridge.set_status(
            &app,
            false,
            Some(format!("cannot subscribe to ufod: {error}")),
        );
    }
    check_daemon(&app, &bridge, &connection).await;
    tray::refresh(&app).await;
    if let Err(error) = follow_owner(&app, &bridge, &connection).await {
        bridge.set_status(&app, false, Some(format!("cannot follow ufod: {error}")));
    }
}

async fn check_daemon(app: &AppHandle, bridge: &Bridge, connection: &Connection) {
    // Calling the daemon also starts it through D-Bus activation when it is installed.
    let result = match ManagerProxy::new(connection).await {
        Ok(manager) => manager.get_state().await.map(|_| ()),
        Err(error) => Err(error),
    };
    match result {
        Ok(()) => bridge.set_status(app, true, None),
        Err(error) => bridge.set_status(app, false, Some(UiError::from(error).message)),
    }
}

async fn follow_owner(
    app: &AppHandle,
    bridge: &Bridge,
    connection: &Connection,
) -> zbus::Result<()> {
    let dbus = DBusProxy::new(connection).await?;
    let mut changes = dbus.receive_name_owner_changed().await?;
    while let Some(change) = changes.next().await {
        let Ok(args) = change.args() else {
            continue;
        };
        if args.name().as_str() != BUS_NAME {
            continue;
        }
        if args.new_owner().is_some() {
            check_daemon(app, bridge, connection).await;
        } else {
            bridge.set_status(app, false, Some("ufod stopped".to_owned()));
        }
        tray::refresh(app).await;
    }
    Ok(())
}

async fn forward_signals(app: &AppHandle, connection: &Connection) -> zbus::Result<()> {
    let manager = ManagerProxy::new(connection).await?;
    let telemetry = TelemetryProxy::new(connection).await?;

    let mut samples = telemetry.receive_sample().await?;
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(signal) = samples.next().await {
            if let Ok(args) = signal.args() {
                let sample = SampleDto {
                    ts_ms: args.ts_ms,
                    values: args
                        .values
                        .iter()
                        .map(|v| MetricValueDto {
                            key: v.key.clone(),
                            value: v.value,
                        })
                        .collect(),
                    profile: args.profile.clone(),
                    power_source: args.power_source.clone(),
                };
                let _ = handle.emit(EVENT_SAMPLE, sample);
            }
        }
    });

    let mut states = manager.receive_state_changed().await?;
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(signal) = states.next().await {
            if let Ok(args) = signal.args() {
                let _ = handle.emit(EVENT_STATE, args.state.clone());
                tray::refresh(&handle).await;
            }
        }
    });

    let mut ended = manager.receive_experiment_ended().await?;
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(signal) = ended.next().await {
            if let Ok(args) = signal.args() {
                let payload = ExperimentEndedPayload {
                    id: args.id.clone(),
                    outcome: args.outcome.clone(),
                    reason: args.reason.clone(),
                };
                let _ = handle.emit(EVENT_EXPERIMENT_ENDED, payload);
            }
        }
    });

    let mut trips = manager.receive_watchdog_tripped().await?;
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(signal) = trips.next().await {
            if let Ok(args) = signal.args() {
                let payload = WatchdogPayload {
                    sensor: args.sensor.clone(),
                    temp_mc: args.temp_mc,
                    sustained_s: args.sustained_s,
                };
                let _ = handle.emit(EVENT_WATCHDOG, payload);
                tray::watchdog_tripped(&handle, &args.sensor, args.temp_mc, args.sustained_s).await;
            }
        }
    });

    let mut overrides = manager.receive_external_override().await?;
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(signal) = overrides.next().await {
            if let Ok(args) = signal.args() {
                let payload = OverridePayload {
                    knob: args.knob.clone(),
                    expected: args.expected.clone(),
                    observed: args.observed.clone(),
                    agent: args.agent.clone(),
                };
                let _ = handle.emit(EVENT_OVERRIDE, payload);
            }
        }
    });
    Ok(())
}
