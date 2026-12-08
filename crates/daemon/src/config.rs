//! Loading of `/etc/ufo/safety.toml`. A missing file means built-in defaults; an unreadable or
//! invalid file fails closed (observe-only) instead of silently running with other limits.

use std::fs;
use std::io;
use std::path::Path;

use ufo_core::safety::SafetyPolicy;

#[derive(Debug, Clone)]
pub struct LoadedPolicy {
    pub policy: SafetyPolicy,
    /// Set when the file exists but cannot be used; the daemon then stays observe-only.
    pub error: Option<String>,
}

pub fn load_policy(path: &Path) -> LoadedPolicy {
    let rejected = |error: String| {
        tracing::error!(
            "safety policy {} rejected, staying observe-only: {error}",
            path.display()
        );
        LoadedPolicy {
            policy: SafetyPolicy::default(),
            error: Some(format!("{}: {error}", path.display())),
        }
    };
    match fs::read_to_string(path) {
        Ok(text) => match SafetyPolicy::from_toml_str(&text) {
            Ok(policy) => {
                tracing::info!("safety policy loaded from {}", path.display());
                LoadedPolicy {
                    policy,
                    error: None,
                }
            }
            Err(error) => rejected(error.to_string()),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            tracing::info!(
                "no safety policy at {}; using built-in defaults",
                path.display()
            );
            LoadedPolicy {
                policy: SafetyPolicy::default(),
                error: None,
            }
        }
        Err(error) => rejected(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_uses_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = load_policy(&dir.path().join("safety.toml"));
        assert!(loaded.error.is_none());
        assert_eq!(loaded.policy, SafetyPolicy::default());
    }

    #[test]
    fn valid_file_is_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("safety.toml");
        fs::write(&path, "[watchdog]\ncpu_critical_c = 90\n").unwrap();
        let loaded = load_policy(&path);
        assert!(loaded.error.is_none());
        assert_eq!(
            loaded.policy.watchdog.cpu_critical_c.as_millidegrees(),
            90_000
        );
    }

    #[test]
    fn invalid_or_inconsistent_files_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("safety.toml");
        for text in [
            "[cpu]\npl1_min_w = \"low\"\n",
            "[cpu]\npl1_min_w = 2\n",
            "[nope]\n",
        ] {
            fs::write(&path, text).unwrap();
            let loaded = load_policy(&path);
            assert!(loaded.error.is_some(), "{text}");
            assert_eq!(loaded.policy, SafetyPolicy::default());
        }
    }
}
