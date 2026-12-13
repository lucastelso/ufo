//! Daemon state files under the state directory (`/var/lib/ufo`), written atomically: a
//! temporary file with mode 0600, `fsync`, `rename`, then `fsync` of the directory, so a crash
//! leaves either the old or the new contents.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use ufo_core::power::CpuPowerLimits;
use ufo_core::profile::{ProfileName, ProfileSpec};

use crate::transaction::KnobSnapshot;

pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path without a file name"))?;
    let temporary = dir.join(format!(".{name}.tmp"));
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(contents)?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    File::open(dir)?.sync_all()
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> anyhow::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .with_context(|| format!("invalid state file {}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
    }
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    write_atomic(path, &bytes).with_context(|| format!("cannot write {}", path.display()))
}

pub fn remove(path: &Path) -> anyhow::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("cannot remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// `/proc/sys/kernel/random/boot_id`, which changes on every boot.
pub fn read_boot_id(path: &Path) -> anyhow::Result<String> {
    Ok(fs::read_to_string(path)
        .with_context(|| format!("cannot read the boot id from {}", path.display()))?
        .trim()
        .to_owned())
}

/// Knob values the firmware had before ufo first wrote anything during a boot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Baseline {
    pub boot_id: String,
    pub snapshot: KnobSnapshot,
}

/// What the user last chose and kept, the candidate for boot restore. ufo 0.1.0 only wrote the
/// `Profile` form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LastMode {
    Profile { profile: ProfileName },
    Manual { manual: ProfileSpec },
}

/// [`LastMode`] as stored. 0.4.0 and earlier wrote and read the mode alone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LastModeRecord {
    #[serde(flatten)]
    pub mode: LastMode,
    /// Boot in which the user chose the mode, or it was restored.
    #[serde(default)]
    pub boot_id: Option<String>,
}

/// Choices about the daemon itself, changed over D-Bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonSettings {
    /// Restore the last mode at boot even when it is not a boot-validated profile.
    pub remember_mode: bool,
    /// Toggle G-Mode with the G key.
    pub g_key: bool,
}

impl Default for DaemonSettings {
    fn default() -> Self {
        Self {
            remember_mode: false,
            g_key: true,
        }
    }
}

/// Present while ufod holds the `custom` profile, for the cleanup after it stops.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanHold {
    pub boot_id: String,
    /// What hands the fans back to the firmware.
    pub release: KnobSnapshot,
}

/// Highest CPU limits the firmware itself programmed, per BIOS version (ADR-005).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FirmwareCeilings {
    pub by_bios: BTreeMap<String, CpuPowerLimits>,
}

#[derive(Debug, Clone)]
pub struct StateFiles {
    dir: PathBuf,
}

impl StateFiles {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn experiment(&self) -> PathBuf {
        self.dir.join("experiment.json")
    }

    pub fn boot_sentinel(&self) -> PathBuf {
        self.dir.join("boot-sentinel.json")
    }

    pub fn baseline(&self) -> PathBuf {
        self.dir.join("baseline.json")
    }

    /// The file name dates from when only profiles were remembered.
    pub fn last_mode(&self) -> PathBuf {
        self.dir.join("last-profile.json")
    }

    pub fn settings(&self) -> PathBuf {
        self.dir.join("settings.json")
    }

    pub fn firmware_ceilings(&self) -> PathBuf {
        self.dir.join("firmware-ceiling.json")
    }

    pub fn fan_measurements(&self) -> PathBuf {
        self.dir.join("fan-curves.json")
    }

    pub fn cooling_curves(&self) -> PathBuf {
        self.dir.join("cooling-curves.json")
    }

    pub fn fan_hold(&self) -> PathBuf {
        self.dir.join("fan-hold.json")
    }

    pub fn profiles(&self) -> PathBuf {
        self.dir.join("profiles")
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn atomic_writes_are_private_and_replace_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        write_json(&path, &vec![1, 2]).unwrap();
        write_json(&path, &vec![3]).unwrap();
        assert_eq!(read_json::<Vec<u8>>(&path).unwrap(), Some(vec![3]));
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let leftovers: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(leftovers.len(), 1, "no temporary file is left behind");
    }

    #[test]
    fn missing_files_read_as_none_and_corrupt_ones_as_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("experiment.json");
        assert_eq!(read_json::<Baseline>(&path).unwrap(), None);
        fs::write(&path, "{not json").unwrap();
        assert!(read_json::<Baseline>(&path).is_err());
        remove(&path).unwrap();
        remove(&path).unwrap();
    }

    #[test]
    fn last_mode_keeps_profiles_from_0_1_0_and_manual_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = StateFiles::new(dir.path()).last_mode();
        fs::write(&path, r#"{"profile": "low-power-cold"}"#).unwrap();
        assert_eq!(
            read_json::<LastModeRecord>(&path).unwrap(),
            Some(LastModeRecord {
                mode: LastMode::Profile {
                    profile: ProfileName::new("low-power-cold").unwrap()
                },
                boot_id: None,
            })
        );
        let manual = LastMode::Manual {
            manual: ProfileSpec {
                turbo: Some(false),
                ..ProfileSpec::default()
            },
        };
        let record = LastModeRecord {
            mode: manual.clone(),
            boot_id: Some("4f1c".to_owned()),
        };
        write_json(&path, &record).unwrap();
        assert_eq!(read_json::<LastModeRecord>(&path).unwrap(), Some(record));
        assert_eq!(
            read_json::<LastMode>(&path).unwrap(),
            Some(manual),
            "as 0.4.0 reads it"
        );
    }

    #[test]
    fn settings_from_0_4_0_keep_the_g_key_on() {
        let dir = tempfile::tempdir().unwrap();
        let path = StateFiles::new(dir.path()).settings();
        fs::write(&path, r#"{"remember_mode": true}"#).unwrap();
        assert_eq!(
            read_json::<DaemonSettings>(&path).unwrap(),
            Some(DaemonSettings {
                remember_mode: true,
                g_key: true
            })
        );
    }

    #[test]
    fn boot_id_is_trimmed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("boot_id");
        fs::write(&path, "4f1c2b4e-0000-4000-8000-000000000001\n").unwrap();
        assert_eq!(
            read_boot_id(&path).unwrap(),
            "4f1c2b4e-0000-4000-8000-000000000001"
        );
    }
}
