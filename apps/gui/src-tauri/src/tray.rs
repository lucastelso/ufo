//! Tray icon (ADR-018): closing the window leaves ufo in the tray, where the menu switches
//! profiles. Without a tray to live in, closing the window quits, so the app never runs
//! unreachable.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WebviewWindowBuilder};
use ts_rs::TS;
use ufo_core::dbus::client::ManagerProxy;
use ufo_core::dbus::{ProfileDto, StateDto};
use zbus::Connection;

use crate::bridge::{Bridge, UiError};
use crate::notify;

const ID: &str = "ufo";
const WINDOW: &str = "main";
const ICON: Image<'_> = tauri::include_image!("./icons/128x128.png");
const OPEN: &str = "open";
const QUIT: &str = "quit";
const PROFILE: &str = "profile:";
const HOST_TIMEOUT: Duration = Duration::from_millis(500);

/// Texts in the language of the interface, sent by the web view.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, TS)]
pub struct TrayLabels {
    pub tooltip: String,
    pub open: String,
    pub quit: String,
    pub manual: String,
    /// Shown the first time the window closes into the tray.
    pub hint: String,
    pub failed: String,
    /// With `{sensor}`, `{temp}` and `{seconds}`.
    pub watchdog: String,
    /// With `{sensor}`.
    pub watchdog_sensor: String,
}

impl Default for TrayLabels {
    fn default() -> Self {
        Self {
            tooltip: "Dell G-Series thermal control".to_owned(),
            open: "Open ufo".to_owned(),
            quit: "Quit".to_owned(),
            manual: "Manual settings".to_owned(),
            hint: "ufo is still running in the tray".to_owned(),
            failed: "The mode was not changed".to_owned(),
            watchdog: "Thermal watchdog: {sensor} at {temp} °C for {seconds} s".to_owned(),
            watchdog_sensor: "Thermal watchdog: the {sensor} sensor stopped reporting".to_owned(),
        }
    }
}

/// What the menu and the tooltip show.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Model {
    /// Profiles that can be applied, and whether each is the active one.
    profiles: Vec<(String, bool)>,
    tooltip: String,
    labels: TrayLabels,
}

impl Model {
    fn new(labels: TrayLabels, daemon: Option<(&StateDto, &[ProfileDto])>) -> Self {
        let Some((state, profiles)) = daemon else {
            return Self {
                profiles: Vec::new(),
                tooltip: labels.tooltip.clone(),
                labels,
            };
        };
        let active = match &state.active_profile {
            Some(active) if active.name.is_empty() => None,
            Some(active) => Some(active.name.as_str()),
            None => state.thermal_profile.as_deref(),
        };
        let mode = active.unwrap_or(&labels.manual);
        Self {
            profiles: profiles
                .iter()
                .filter(|p| p.builtin || p.status != "draft")
                .map(|p| (p.name.clone(), Some(p.name.as_str()) == active))
                .collect(),
            tooltip: format!("{} · {mode}", labels.tooltip),
            labels,
        }
    }
}

pub struct Tray {
    labels: Mutex<TrayLabels>,
    keep_open: AtomicBool,
    /// The window was closed into the tray, so losing the last window is not an exit.
    background: AtomicBool,
    /// What is on display; the lock also keeps refreshes in order.
    shown: tokio::sync::Mutex<Option<Model>>,
}

impl Default for Tray {
    fn default() -> Self {
        Self {
            labels: Mutex::default(),
            keep_open: AtomicBool::new(true),
            background: AtomicBool::new(false),
            shown: tokio::sync::Mutex::new(None),
        }
    }
}

impl Tray {
    fn labels(&self) -> TrayLabels {
        self.labels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn in_background(&self) -> bool {
        self.background.load(Ordering::SeqCst)
    }
}

/// A tray that cannot be created only costs the feature.
pub fn create(app: &AppHandle) {
    let result = menu(app, &Model::new(TrayLabels::default(), None)).and_then(|menu| {
        TrayIconBuilder::with_id(ID)
            .title("ufo")
            .tooltip(TrayLabels::default().tooltip)
            .icon(ICON)
            .menu(&menu)
            .show_menu_on_left_click(false)
            .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
            .on_tray_icon_event(|tray, event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    ..
                } = event
                {
                    show_window(tray.app_handle());
                }
            })
            .build(app)
    });
    if let Err(error) = result {
        eprintln!("ufo-gui: no tray icon: {error}");
    }
}

fn menu(app: &AppHandle, model: &Model) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::new(app)?;
    menu.append(&MenuItem::with_id(
        app,
        OPEN,
        &model.labels.open,
        true,
        None::<&str>,
    )?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    for (name, active) in &model.profiles {
        let id = format!("{PROFILE}{name}");
        menu.append(&CheckMenuItem::with_id(
            app,
            id,
            name,
            true,
            *active,
            None::<&str>,
        )?)?;
    }
    if !model.profiles.is_empty() {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }
    menu.append(&MenuItem::with_id(
        app,
        QUIT,
        &model.labels.quit,
        true,
        None::<&str>,
    )?)?;
    Ok(menu)
}

fn on_menu(app: &AppHandle, id: &str) {
    match id {
        OPEN => show_window(app),
        QUIT => app.exit(0),
        _ => {
            if let Some(name) = id.strip_prefix(PROFILE) {
                let (app, name) = (app.clone(), name.to_owned());
                tauri::async_runtime::spawn(async move { apply(&app, &name).await });
            }
        }
    }
}

async fn apply(app: &AppHandle, name: &str) {
    if let Err(error) = try_apply(app, name).await {
        let failed = app.state::<Tray>().labels().failed;
        notify::send(&failed, &error.message, false).await;
    }
    // Clicking toggled the check mark, whatever the outcome.
    *app.state::<Tray>().shown.lock().await = None;
    refresh(app).await;
}

async fn try_apply(app: &AppHandle, name: &str) -> Result<(), UiError> {
    let connection = app.state::<Arc<Bridge>>().connection().await?;
    let manager = ManagerProxy::new(&connection).await?;
    Ok(manager.apply_profile(name).await?)
}

/// Brings the menu and the tooltip up to date with the daemon.
pub async fn refresh(app: &AppHandle) {
    let tray = app.state::<Tray>();
    let mut shown = tray.shown.lock().await;
    let daemon = daemon_view(app).await.ok();
    let model = Model::new(
        tray.labels(),
        daemon.as_ref().map(|(s, p)| (s, p.as_slice())),
    );
    if shown.as_ref() == Some(&model) {
        return;
    }
    let Some(icon) = app.tray_by_id(ID) else {
        return;
    };
    let result = menu(app, &model)
        .and_then(|menu| icon.set_menu(Some(menu)))
        .and_then(|()| icon.set_tooltip(Some(&model.tooltip)));
    match result {
        Ok(()) => *shown = Some(model),
        Err(error) => eprintln!("ufo-gui: tray not updated: {error}"),
    }
}

async fn daemon_view(app: &AppHandle) -> Result<(StateDto, Vec<ProfileDto>), UiError> {
    let connection = app.state::<Arc<Bridge>>().connection().await?;
    let manager = ManagerProxy::new(&connection).await?;
    Ok((manager.get_state().await?, manager.list_profiles().await?))
}

/// Stores the choices of the interface and tells whether there is a tray to close into.
#[tauri::command]
pub async fn configure_tray(app: AppHandle, labels: TrayLabels, keep_open: bool) -> bool {
    let tray = app.state::<Tray>();
    *tray.labels.lock().unwrap_or_else(PoisonError::into_inner) = labels;
    tray.keep_open.store(keep_open, Ordering::SeqCst);
    refresh(&app).await;
    app.tray_by_id(ID).is_some() && host_available().await
}

/// Whether some desktop component displays tray icons. GNOME needs an extension for that.
async fn host_available() -> bool {
    let check = async {
        let connection = Connection::session().await?;
        let watcher = zbus::Proxy::new(
            &connection,
            "org.kde.StatusNotifierWatcher",
            "/StatusNotifierWatcher",
            "org.kde.StatusNotifierWatcher",
        )
        .await?;
        watcher
            .get_property::<bool>("IsStatusNotifierHostRegistered")
            .await
    };
    matches!(
        tokio::time::timeout(HOST_TIMEOUT, check).await,
        Ok(Ok(true))
    )
}

/// The window's close button. Destroying the window instead of hiding it frees the web view's
/// memory while ufo waits in the tray.
pub async fn close_window(app: &AppHandle) {
    let tray = app.state::<Tray>();
    let stay = tray.keep_open.load(Ordering::SeqCst)
        && app.tray_by_id(ID).is_some()
        && host_available().await;
    let window = app.get_webview_window(WINDOW);
    let Some(window) = window.filter(|_| stay) else {
        app.exit(0);
        return;
    };
    tray.background.store(true, Ordering::SeqCst);
    if let Err(error) = window.destroy() {
        eprintln!("ufo-gui: window not closed: {error}");
        return;
    }
    if first_time(app) {
        notify::send("ufo", &tray.labels().hint, false).await;
    }
}

/// True once per user, remembered by a marker file.
fn first_time(app: &AppHandle) -> bool {
    let Ok(dir) = app.path().app_config_dir() else {
        return false;
    };
    let marker = dir.join("tray-hint-shown");
    !marker.exists()
        && std::fs::create_dir_all(&dir).is_ok()
        && std::fs::write(&marker, b"").is_ok()
}

/// Opens the window again, or brings it to the front.
pub fn show_window(app: &AppHandle) {
    let result = match app.get_webview_window(WINDOW) {
        Some(window) => window
            .unminimize()
            .and_then(|()| window.show())
            .and_then(|()| window.set_focus()),
        None => create_window(app),
    };
    match result {
        Ok(()) => app
            .state::<Tray>()
            .background
            .store(false, Ordering::SeqCst),
        Err(error) => eprintln!("ufo-gui: window not opened: {error}"),
    }
}

fn create_window(app: &AppHandle) -> tauri::Result<()> {
    match app.config().app.windows.iter().find(|w| w.label == WINDOW) {
        Some(config) => WebviewWindowBuilder::from_config(app, config)?
            .build()
            .map(|_| ()),
        None => Err(tauri::Error::WebviewNotFound),
    }
}

/// The interface shows watchdog trips itself while it is open.
pub async fn watchdog_tripped(app: &AppHandle, sensor: &str, temp_mc: i32, seconds: u32) {
    if app.get_webview_window(WINDOW).is_some() {
        return;
    }
    let labels = app.state::<Tray>().labels();
    let template = if temp_mc < 0 {
        labels.watchdog_sensor
    } else {
        labels.watchdog
    };
    let text = template
        .replace("{sensor}", &sensor.to_uppercase())
        .replace("{temp}", &(temp_mc / 1000).to_string())
        .replace("{seconds}", &seconds.to_string());
    notify::send("ufo", &text, true).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use ufo_core::dbus::{ActiveProfileDto, ProfileSpecDto, WatchdogDto};

    fn profile(name: &str, status: &str, builtin: bool) -> ProfileDto {
        ProfileDto {
            name: name.to_owned(),
            status: status.to_owned(),
            builtin,
            spec: ProfileSpecDto::default(),
        }
    }

    fn state(thermal: &str, active: Option<&str>) -> StateDto {
        StateDto {
            observe_only: false,
            observe_only_reasons: Vec::new(),
            thermal_profile: Some(thermal.to_owned()),
            power_source: "ac".to_owned(),
            turbo: None,
            cpu_msr: None,
            cpu_mmio: None,
            cpu_effective: None,
            fan_boost: Vec::new(),
            gpu: None,
            agents: Vec::new(),
            active_profile: active.map(|name| ActiveProfileDto {
                name: name.to_owned(),
                custom: true,
                spec: ProfileSpecDto::default(),
            }),
            experiment: None,
            watchdog: WatchdogDto::default(),
            contended: Vec::new(),
        }
    }

    fn model(thermal: &str, active: Option<&str>) -> Model {
        let profiles = [
            profile("quiet", "boot_validated", true),
            profile("cool", "confirmed", false),
            profile("untried", "draft", false),
        ];
        Model::new(
            TrayLabels::default(),
            Some((&state(thermal, active), &profiles)),
        )
    }

    fn checked(model: &Model) -> Vec<&str> {
        model
            .profiles
            .iter()
            .filter(|(_, active)| *active)
            .map(|(name, _)| name.as_str())
            .collect()
    }

    #[test]
    fn the_menu_offers_applicable_profiles_and_marks_the_active_one() {
        let own = model("custom", Some("cool"));
        assert_eq!(own.profiles.len(), 2, "drafts cannot be applied");
        assert_eq!(checked(&own), ["cool"]);
        assert_eq!(own.tooltip, "Dell G-Series thermal control · cool");
        assert_eq!(checked(&model("quiet", None)), ["quiet"]);
    }

    #[test]
    fn manual_settings_mark_no_profile() {
        let manual = model("quiet", Some(""));
        assert!(checked(&manual).is_empty());
        assert!(manual.tooltip.ends_with("Manual settings"));
    }

    #[test]
    fn without_a_daemon_only_the_app_itself_is_offered() {
        let model = Model::new(TrayLabels::default(), None);
        assert!(model.profiles.is_empty());
        assert_eq!(model.tooltip, "Dell G-Series thermal control");
    }
}
