//! Profiles: built-in firmware profiles plus user profiles stored as TOML files (ADR-010).

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use ufo_core::capabilities::Capabilities;
use ufo_core::profile::{Profile, ProfileName};
use ufo_core::thermal::ThermalProfile;

use crate::persist::write_atomic;

/// Bounds the disk space an authorized but misbehaving client can consume.
pub const MAX_USER_PROFILES: usize = 64;

/// Kernel profile names are reserved for the built-ins, `custom` included.
pub fn is_reserved_name(name: &ProfileName) -> bool {
    ThermalProfile::from_kernel_str(name.as_str()).is_some()
}

/// Built-ins for the firmware profiles this machine offers.
pub fn builtins(capabilities: &Capabilities) -> Vec<Profile> {
    capabilities
        .thermal_profiles
        .iter()
        .filter_map(|p| Profile::firmware(*p))
        .collect()
}

#[derive(Debug)]
pub struct ProfileStore {
    dir: PathBuf,
    user: BTreeMap<ProfileName, Profile>,
}

impl ProfileStore {
    /// Loads every `<name>.toml`. Invalid files are skipped and logged rather than blocking
    /// the daemon.
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
        let mut user = BTreeMap::new();
        let entries =
            fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            match load_file(&path) {
                Ok(profile) => {
                    user.insert(profile.name.clone(), profile);
                }
                Err(error) => tracing::warn!("profile {} skipped: {error:#}", path.display()),
            }
        }
        Ok(Self {
            dir: dir.to_owned(),
            user,
        })
    }

    /// The named profile and whether it is a built-in.
    pub fn get(&self, name: &ProfileName, capabilities: &Capabilities) -> Option<(Profile, bool)> {
        if is_reserved_name(name) {
            return builtins(capabilities)
                .into_iter()
                .find(|p| &p.name == name)
                .map(|p| (p, true));
        }
        self.user.get(name).map(|p| (p.clone(), false))
    }

    pub fn list(&self, capabilities: &Capabilities) -> Vec<(Profile, bool)> {
        builtins(capabilities)
            .into_iter()
            .map(|p| (p, true))
            .chain(self.user.values().map(|p| (p.clone(), false)))
            .collect()
    }

    pub fn save(&mut self, profile: Profile) -> anyhow::Result<()> {
        if is_reserved_name(&profile.name) {
            bail!("{} is the name of a firmware profile", profile.name);
        }
        if !self.user.contains_key(&profile.name) && self.user.len() >= MAX_USER_PROFILES {
            bail!("at most {MAX_USER_PROFILES} profiles can be saved");
        }
        let path = self.path(&profile.name);
        write_atomic(&path, profile.to_toml_string()?.as_bytes())
            .with_context(|| format!("cannot write {}", path.display()))?;
        self.user.insert(profile.name.clone(), profile);
        Ok(())
    }

    /// Returns false when no such user profile exists.
    pub fn delete(&mut self, name: &ProfileName) -> anyhow::Result<bool> {
        if self.user.remove(name).is_none() {
            return Ok(false);
        }
        crate::persist::remove(&self.path(name))?;
        Ok(true)
    }

    fn path(&self, name: &ProfileName) -> PathBuf {
        // Profile names are restricted to [a-z0-9_-], so they are safe file names.
        self.dir.join(format!("{name}.toml"))
    }
}

fn load_file(path: &Path) -> anyhow::Result<Profile> {
    let text = fs::read_to_string(path)?;
    let profile = Profile::from_toml_str(&text)?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if profile.name.as_str() != stem || is_reserved_name(&profile.name) {
        bail!(
            "the profile name {} does not match its file name",
            profile.name
        );
    }
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ufo_core::power::CpuPowerLimits;
    use ufo_core::profile::{ProfileSpec, ProfileStatus};
    use ufo_core::units::Watts;

    fn caps() -> Capabilities {
        Capabilities {
            thermal_profiles: vec![
                ThermalProfile::Quiet,
                ThermalProfile::Balanced,
                ThermalProfile::Performance,
                ThermalProfile::Custom,
            ],
            ..Capabilities::default()
        }
    }

    fn name(text: &str) -> ProfileName {
        ProfileName::new(text).unwrap()
    }

    fn cool() -> Profile {
        Profile::new(
            name("frio"),
            ProfileSpec {
                cpu_limits: Some(
                    CpuPowerLimits::new(
                        Watts::from_watts(35.0).unwrap(),
                        Watts::from_watts(45.0).unwrap(),
                    )
                    .unwrap(),
                ),
                ..ProfileSpec::default()
            },
        )
    }

    #[test]
    fn builtins_cover_the_offered_firmware_profiles_except_custom() {
        let store = ProfileStore::load(tempfile::tempdir().unwrap().path()).unwrap();
        let names: Vec<String> = store
            .list(&caps())
            .iter()
            .map(|(p, builtin)| {
                assert!(builtin);
                p.name.to_string()
            })
            .collect();
        assert_eq!(names, vec!["quiet", "balanced", "performance"]);
        let (balanced, builtin) = store.get(&name("balanced"), &caps()).unwrap();
        assert!(builtin && balanced.is_boot_validated());
        assert!(store.get(&name("low-power"), &caps()).is_none());
    }

    #[test]
    fn user_profiles_persist_and_reserved_names_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProfileStore::load(dir.path()).unwrap();
        store.save(cool()).unwrap();
        let mut performance = cool();
        performance.name = name("performance");
        assert!(store.save(performance).is_err());

        let store = ProfileStore::load(dir.path()).unwrap();
        let (frio, builtin) = store.get(&name("frio"), &caps()).unwrap();
        assert!(!builtin);
        assert_eq!(frio.status(), ProfileStatus::Draft);
        assert_eq!(frio, cool());
    }

    #[test]
    fn invalid_or_renamed_files_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("broken.toml"), "name = ").unwrap();
        fs::write(
            dir.path().join("other.toml"),
            cool().to_toml_string().unwrap(),
        )
        .unwrap();
        let store = ProfileStore::load(dir.path()).unwrap();
        assert_eq!(store.list(&Capabilities::default()).len(), 0);
    }

    #[test]
    fn delete_removes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProfileStore::load(dir.path()).unwrap();
        store.save(cool()).unwrap();
        assert!(store.delete(&name("frio")).unwrap());
        assert!(!store.delete(&name("frio")).unwrap());
        assert!(!dir.path().join("frio.toml").exists());
    }
}
