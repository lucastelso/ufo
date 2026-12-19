//! Commands invoked by the web view. Each forwards to ufod over D-Bus; the daemon validates
//! and authorizes everything, so these only translate types and errors.

use std::path::PathBuf;
use std::sync::Arc;

use tauri::{AppHandle, State};
use ufo_core::dbus::client::{ManagerProxy, TelemetryProxy};
use ufo_core::dbus::{
    CapabilitiesDto, CurvePointDto, EventDto, FanCurveDto, FanEstimateDto, FanScaleDto, GKeyDto,
    LimitsDto, ProfileDto, ProfileSpecDto, SampleDto, SeriesDto, StateDto,
};

use crate::bridge::{Bridge, DaemonStatus, ManualOutcome, UiError};
use crate::packagekit;
use crate::system::{self, SystemInfo};
use crate::tray;

type Bridged<'a> = State<'a, Arc<Bridge>>;
type Result<T> = std::result::Result<T, UiError>;

/// Whether the webkit workaround was applied at startup.
pub struct Workaround(pub bool);

async fn manager(bridge: &Bridge) -> Result<ManagerProxy<'static>> {
    Ok(ManagerProxy::new(&bridge.connection().await?).await?)
}

async fn telemetry(bridge: &Bridge) -> Result<TelemetryProxy<'static>> {
    Ok(TelemetryProxy::new(&bridge.connection().await?).await?)
}

#[tauri::command]
pub fn daemon_status(bridge: Bridged<'_>) -> DaemonStatus {
    bridge.status()
}

#[tauri::command]
pub fn system_info(workaround: State<'_, Workaround>) -> SystemInfo {
    system::system_info(workaround.0)
}

#[tauri::command]
pub async fn get_state(bridge: Bridged<'_>) -> Result<StateDto> {
    Ok(manager(&bridge).await?.get_state().await?)
}

#[tauri::command]
pub async fn get_capabilities(bridge: Bridged<'_>) -> Result<CapabilitiesDto> {
    Ok(manager(&bridge).await?.get_capabilities().await?)
}

#[tauri::command]
pub async fn get_limits(bridge: Bridged<'_>) -> Result<LimitsDto> {
    Ok(manager(&bridge).await?.get_limits().await?)
}

#[tauri::command]
pub async fn get_fan_estimates(bridge: Bridged<'_>) -> Result<Vec<FanEstimateDto>> {
    Ok(manager(&bridge).await?.get_fan_estimates().await?)
}

#[tauri::command]
pub async fn get_fan_scales(bridge: Bridged<'_>) -> Result<Vec<FanScaleDto>> {
    Ok(manager(&bridge).await?.get_fan_scales().await?)
}

#[tauri::command]
pub async fn get_fan_curves(bridge: Bridged<'_>) -> Result<Vec<FanCurveDto>> {
    Ok(manager(&bridge).await?.get_fan_curves().await?)
}

#[tauri::command]
pub async fn set_fan_curve(
    bridge: Bridged<'_>,
    fan: u8,
    sensor: String,
    points: Vec<CurvePointDto>,
) -> Result<()> {
    Ok(manager(&bridge)
        .await?
        .set_fan_curve(fan, &sensor, &points)
        .await?)
}

#[tauri::command]
pub async fn list_profiles(bridge: Bridged<'_>) -> Result<Vec<ProfileDto>> {
    Ok(manager(&bridge).await?.list_profiles().await?)
}

#[tauri::command]
pub async fn apply_profile(bridge: Bridged<'_>, name: String) -> Result<()> {
    Ok(manager(&bridge).await?.apply_profile(&name).await?)
}

#[tauri::command]
pub async fn toggle_gmode(bridge: Bridged<'_>) -> Result<()> {
    Ok(manager(&bridge).await?.toggle_gmode().await?)
}

#[tauri::command]
pub async fn restore_defaults(bridge: Bridged<'_>) -> Result<()> {
    Ok(manager(&bridge).await?.restore_firmware_defaults().await?)
}

#[tauri::command]
pub async fn start_experiment(
    bridge: Bridged<'_>,
    spec: ProfileSpecDto,
    timeout_s: u32,
) -> Result<String> {
    Ok(manager(&bridge)
        .await?
        .start_experiment(&spec, timeout_s)
        .await?)
}

#[tauri::command]
pub async fn set_manual(
    bridge: Bridged<'_>,
    spec: ProfileSpecDto,
    timeout_s: u32,
) -> Result<ManualOutcome> {
    let (mode, experiment_id) = manager(&bridge).await?.set_manual(&spec, timeout_s).await?;
    Ok(ManualOutcome {
        mode,
        experiment_id,
    })
}

#[tauri::command]
pub async fn try_profile(bridge: Bridged<'_>, name: String, timeout_s: u32) -> Result<String> {
    Ok(manager(&bridge)
        .await?
        .try_profile(&name, timeout_s)
        .await?)
}

#[tauri::command]
pub async fn confirm_experiment(bridge: Bridged<'_>, id: String) -> Result<()> {
    Ok(manager(&bridge).await?.confirm_experiment(&id).await?)
}

#[tauri::command]
pub async fn revert_experiment(bridge: Bridged<'_>, id: String) -> Result<()> {
    Ok(manager(&bridge).await?.revert_experiment(&id).await?)
}

#[tauri::command]
pub async fn save_profile(
    app: AppHandle,
    bridge: Bridged<'_>,
    name: String,
    spec: ProfileSpecDto,
) -> Result<()> {
    manager(&bridge).await?.save_profile(&name, &spec).await?;
    tray::refresh(&app).await;
    Ok(())
}

#[tauri::command]
pub async fn delete_profile(app: AppHandle, bridge: Bridged<'_>, name: String) -> Result<()> {
    manager(&bridge).await?.delete_profile(&name).await?;
    tray::refresh(&app).await;
    Ok(())
}

#[tauri::command]
pub async fn set_boot_validated(bridge: Bridged<'_>, name: String, value: bool) -> Result<()> {
    Ok(manager(&bridge)
        .await?
        .set_boot_validated(&name, value)
        .await?)
}

#[tauri::command]
pub async fn get_remember_mode(bridge: Bridged<'_>) -> Result<bool> {
    Ok(manager(&bridge).await?.get_remember_mode().await?)
}

#[tauri::command]
pub async fn set_remember_mode(bridge: Bridged<'_>, value: bool) -> Result<()> {
    Ok(manager(&bridge).await?.set_remember_mode(value).await?)
}

#[tauri::command]
pub async fn get_g_key(bridge: Bridged<'_>) -> Result<GKeyDto> {
    Ok(manager(&bridge).await?.get_g_key().await?)
}

#[tauri::command]
pub async fn set_g_key(bridge: Bridged<'_>, value: bool) -> Result<()> {
    Ok(manager(&bridge).await?.set_g_key(value).await?)
}

#[tauri::command]
pub async fn recent(bridge: Bridged<'_>, seconds: u32) -> Result<Vec<SampleDto>> {
    Ok(telemetry(&bridge).await?.recent(seconds).await?)
}

#[tauri::command]
pub async fn query(
    bridge: Bridged<'_>,
    metrics: Vec<String>,
    from: i64,
    to: i64,
    granularity: String,
) -> Result<Vec<SeriesDto>> {
    let keys: Vec<&str> = metrics.iter().map(String::as_str).collect();
    Ok(telemetry(&bridge)
        .await?
        .query(&keys, from, to, &granularity)
        .await?)
}

#[tauri::command]
pub async fn events(bridge: Bridged<'_>, since: i64, limit: u32) -> Result<Vec<EventDto>> {
    Ok(telemetry(&bridge).await?.events(since, limit).await?)
}

/// Installs a ufo `.rpm` or `.deb` chosen by the user, through PackageKit.
#[tauri::command]
pub async fn install_daemon_package(path: String) -> Result<()> {
    packagekit::install_file(&PathBuf::from(path)).await
}
