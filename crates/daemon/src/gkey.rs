//! The G key (ADR-013): a press on the internal keyboard toggles G-Mode, as AWCC does. The
//! kernel filters the keyboard, so ufod sees that key and nothing else; with the switch off it
//! does not even keep the keyboard open.

use std::fs::File;
use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::sync::watch;
use ufo_core::dbus::GKeyDto;
use ufo_core::hal::HalError;
use ufo_hal::{SysfsRoot, gkey};

use crate::service::Daemon;

const DEBOUNCE: Duration = Duration::from_millis(300);
/// The keyboard gets its G key when udev applies the hardware database, which may be after ufod
/// starts.
const RETRY: Duration = Duration::from_secs(30);

pub trait GKeySource: Send + Sync + 'static {
    fn exists(&self) -> bool;
    /// A non-blocking descriptor that delivers the G key only.
    fn open(&self) -> Result<File, HalError>;
}

/// The keyboard of the laptop.
#[derive(Debug, Clone)]
pub struct InternalKeyboard {
    pub sysfs: SysfsRoot,
    pub dev: PathBuf,
}

impl GKeySource for InternalKeyboard {
    fn exists(&self) -> bool {
        gkey::find(&self.sysfs).is_some()
    }

    fn open(&self) -> Result<File, HalError> {
        gkey::open(&self.sysfs, &self.dev)
    }
}

/// The user's switch, and how listening goes.
pub(crate) struct GKeyState {
    enabled: watch::Sender<bool>,
    found: Mutex<Found>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Found {
    exists: bool,
    problem: String,
}

impl GKeyState {
    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            enabled: watch::Sender::new(enabled),
            found: Mutex::default(),
        }
    }

    fn found(&self) -> MutexGuard<'_, Found> {
        self.found.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn set_enabled(&self, value: bool) {
        self.enabled.send_replace(value);
    }

    pub(crate) fn to_dto(&self) -> GKeyDto {
        let found = self.found().clone();
        GKeyDto {
            enabled: *self.enabled.borrow(),
            available: found.exists,
            problem: found.problem,
        }
    }

    fn report(&self, exists: bool, problem: String) {
        let next = Found { exists, problem };
        let mut found = self.found();
        if *found != next {
            if !next.problem.is_empty() {
                tracing::warn!("the G key does not work: {}", next.problem);
            }
            *found = next;
        }
    }
}

/// Toggles G-Mode on every press of the G key, for as long as the daemon runs.
pub async fn watch(daemon: Daemon, source: impl GKeySource) {
    let state = daemon.g_key();
    let mut enabled = state.enabled.subscribe();
    loop {
        let exists = source.exists();
        let mut problem = String::new();
        if exists && *enabled.borrow_and_update() {
            let listened = match source.open() {
                Ok(device) => {
                    state.report(true, String::new());
                    tracing::info!("listening to the G key");
                    listen(&daemon, device, &mut enabled)
                        .await
                        .map_err(|e| e.to_string())
                }
                Err(error) => Err(error.to_string()),
            };
            match listened {
                Ok(()) => {
                    tracing::info!("no longer listening to the G key");
                    continue;
                }
                Err(error) => problem = error,
            }
        }
        state.report(exists, problem);
        tokio::select! {
            changed = enabled.changed() => if changed.is_err() { return },
            () = tokio::time::sleep(RETRY) => {}
        }
    }
}

/// Returns when the user turns the G key off.
async fn listen(
    daemon: &Daemon,
    device: File,
    enabled: &mut watch::Receiver<bool>,
) -> io::Result<()> {
    // SAFETY: the `File` owns an open descriptor and stays inside the `AsyncFd` until both drop.
    #[allow(unsafe_code)]
    let device = unsafe { AsyncFd::register_with_interest(device, Interest::READABLE) }?;
    let mut handled: Option<Instant> = None;
    loop {
        tokio::select! {
            changed = enabled.changed() => {
                if changed.is_err() || !*enabled.borrow_and_update() {
                    return Ok(());
                }
            }
            pressed = next_press(&device) => {
                // Switching takes over a second. Presses queued meanwhile are read right after
                // it and dropped here, so an impatient user does not end up where they started.
                if pressed? && handled.is_none_or(|at| at.elapsed() >= DEBOUNCE) {
                    daemon.on_g_key().await;
                    handled = Some(Instant::now());
                }
            }
        }
    }
}

/// Waits for events; true when they hold a press.
async fn next_press(device: &AsyncFd<File>) -> io::Result<bool> {
    let mut buffer = [0; gkey::EVENT_SIZE * 64];
    let read = device
        .async_io(Interest::READABLE, |mut device| device.read(&mut buffer))
        .await?;
    if read == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(gkey::pressed(&buffer[..read]))
}
