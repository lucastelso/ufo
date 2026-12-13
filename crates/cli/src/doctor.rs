//! `ufoctl doctor`: checks the system and the daemon for common problems. It works without a
//! running daemon and only reads world-readable files.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use zbus::Connection;

use crate::proxy::{ManagerProxy, SystemdManagerProxy, SystemdUnitProxy};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    Info,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: String,
    pub level: Level,
    pub summary: String,
    pub hint: Option<String>,
}

fn check(name: &str, level: Level, summary: impl Into<String>, hint: Option<&str>) -> Check {
    Check {
        name: name.to_owned(),
        level,
        summary: summary.into(),
        hint: hint.map(str::to_owned),
    }
}

/// Filesystem roots, injectable for tests.
#[derive(Debug, Clone)]
pub struct Roots {
    pub sys: PathBuf,
    pub lib_dirs: Vec<PathBuf>,
}

impl Default for Roots {
    fn default() -> Self {
        Self {
            sys: PathBuf::from("/sys"),
            lib_dirs: [
                "/usr/lib64",
                "/lib64",
                "/usr/lib/x86_64-linux-gnu",
                "/usr/lib",
            ]
            .into_iter()
            .map(PathBuf::from)
            .collect(),
        }
    }
}

fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

pub async fn run(
    daemon: Option<&Connection>,
    system: Option<&Connection>,
    roots: &Roots,
) -> Vec<Check> {
    let mut checks = vec![daemon_check(daemon).await];
    checks.extend(g_key_check(daemon).await);
    checks.extend(module_checks(roots));
    checks.push(platform_profile_check(roots));
    checks.push(cpu_floor_check(roots));
    checks.push(nvml_check(roots));
    checks.extend(service_checks(system).await);
    checks
}

async fn daemon_check(daemon: Option<&Connection>) -> Check {
    let Some(connection) = daemon else {
        return check(
            "daemon",
            Level::Fail,
            "no D-Bus connection",
            Some("is the D-Bus system bus running?"),
        );
    };
    let state = match ManagerProxy::new(connection).await {
        Ok(manager) => manager.get_state().await,
        Err(error) => Err(error),
    };
    match state {
        Ok(state) if state.observe_only => check(
            "daemon",
            Level::Warn,
            format!(
                "ufod is running but observe-only: {}",
                state.observe_only_reasons.join("; ")
            ),
            Some("it reports readings but refuses changes until these are resolved"),
        ),
        Ok(_) => check(
            "daemon",
            Level::Ok,
            "ufod is running and may control the hardware",
            None,
        ),
        Err(error) => check(
            "daemon",
            Level::Fail,
            format!("ufod is not reachable: {error}"),
            Some("start it with `sudo systemctl enable --now ufod`"),
        ),
    }
}

/// Nothing to say without a daemon, or with one from before the G key.
async fn g_key_check(daemon: Option<&Connection>) -> Option<Check> {
    let manager = ManagerProxy::new(daemon?).await.ok()?;
    let key = manager.get_g_key().await.ok()?;
    let broken = key.enabled && !key.problem.is_empty();
    Some(check(
        "G key",
        if broken { Level::Warn } else { Level::Info },
        crate::format::g_key(&key),
        broken.then_some("restart the daemon with `sudo systemctl restart ufod`"),
    ))
}

fn module_checks(roots: &Roots) -> Vec<Check> {
    let loaded = |module: &str| roots.sys.join("module").join(module).exists();
    let mut checks = Vec::new();
    for (module, purpose, missing) in [
        (
            "alienware_wmi",
            "platform profiles, G-Mode and fan boost",
            Level::Warn,
        ),
        ("intel_rapl_msr", "CPU power limits", Level::Warn),
        ("nvidia", "GPU power and clock control", Level::Info),
    ] {
        checks.push(if loaded(module) {
            check(
                &format!("module {module}"),
                Level::Ok,
                format!("loaded ({purpose})"),
                None,
            )
        } else {
            check(
                &format!("module {module}"),
                missing,
                format!("not loaded: no {purpose}"),
                None,
            )
        });
    }
    if loaded("acpi_call") {
        checks.push(check(
            "module acpi_call",
            Level::Warn,
            "loaded; AWCC uses it to run arbitrary ACPI methods, ufo does not need it",
            Some("after migrating from AWCC, remove it from /etc/modules-load.d and unload it"),
        ));
    }
    checks
}

fn platform_profile_check(roots: &Roots) -> Check {
    let class = roots.sys.join("class/platform-profile");
    let mut handlers: Vec<String> = fs::read_dir(&class)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| read(&e.path().join("name")))
                .collect()
        })
        .unwrap_or_default();
    handlers.sort();
    if handlers.iter().any(|h| h == "alienware-wmi") {
        check(
            "platform profile",
            Level::Ok,
            format!("handlers: {}", handlers.join(", ")),
            None,
        )
    } else if handlers.is_empty() {
        check(
            "platform profile",
            Level::Warn,
            "no platform-profile handler; thermal profiles cannot be changed",
            None,
        )
    } else {
        check(
            "platform profile",
            Level::Warn,
            format!("no alienware-wmi handler (found {})", handlers.join(", ")),
            Some("with several unknown handlers ufo keeps thermal profiles read-only"),
        )
    }
}

fn cpu_floor_check(roots: &Roots) -> Check {
    let path = roots
        .sys
        .join("devices/system/cpu/intel_pstate/min_perf_pct");
    match read(&path).and_then(|v| v.parse::<u8>().ok()) {
        Some(100) => check(
            "CPU frequency floor",
            Level::Warn,
            "intel_pstate min_perf_pct is 100: the CPU never slows down, even when idle",
            Some(
                "this usually comes from the tuned throughput-performance profile; a balanced \
                 tuned profile lowers idle temperatures and fan noise",
            ),
        ),
        Some(value) => check(
            "CPU frequency floor",
            Level::Ok,
            format!("min_perf_pct is {value}"),
            None,
        ),
        None => check(
            "CPU frequency floor",
            Level::Info,
            "intel_pstate is not in use",
            None,
        ),
    }
}

fn nvml_check(roots: &Roots) -> Check {
    match roots
        .lib_dirs
        .iter()
        .map(|dir| dir.join("libnvidia-ml.so.1"))
        .find(|path| path.exists())
    {
        Some(path) => check("NVML", Level::Ok, format!("{}", path.display()), None),
        None => check(
            "NVML",
            Level::Info,
            "libnvidia-ml.so.1 not found; GPU control is unavailable",
            None,
        ),
    }
}

/// Services that write to the same hardware, and what their being active means.
const NOT_INSTALLED: &str = "not installed";

const SERVICES: &[(&str, Level, &str, Option<&str>)] = &[
    (
        "awccd.service",
        Level::Fail,
        "AWCC daemon: ufod stays observe-only while it runs",
        Some("after migrating, run `sudo systemctl disable --now awccd`"),
    ),
    (
        "thermald.service",
        Level::Info,
        "may lower RAPL limits; ufod re-applies custom limits and reports contention",
        None,
    ),
    (
        "tuned.service",
        Level::Info,
        "tuning profiles may change turbo and the CPU frequency floor",
        None,
    ),
    (
        "tuned-ppd.service",
        Level::Info,
        "the desktop power slider changes the platform profile; ufod follows it",
        None,
    ),
    (
        "power-profiles-daemon.service",
        Level::Info,
        "the desktop power slider changes the platform profile; ufod follows it",
        None,
    ),
    (
        "nvidia-powerd.service",
        Level::Info,
        "Dynamic Boost: the GPU power limit may not be settable; locked clocks are the fallback",
        None,
    ),
];

/// systemd `ActiveState` of `unit`, or `not installed` when systemd has no such unit file.
async fn unit_state(connection: &Connection, unit: &str) -> zbus::Result<String> {
    let manager = SystemdManagerProxy::new(connection).await?;
    let path = manager.load_unit(unit).await?;
    let unit = SystemdUnitProxy::builder(connection)
        .path(path)
        .build()
        .await?;
    if unit.load_state().await? == "not-found" {
        return Ok(NOT_INSTALLED.to_owned());
    }
    unit.active_state().await
}

async fn service_checks(system: Option<&Connection>) -> Vec<Check> {
    let Some(connection) = system else {
        return vec![check(
            "services",
            Level::Info,
            "the system bus is not reachable; services were not checked",
            None,
        )];
    };
    let mut checks = Vec::new();
    match unit_state(connection, "ufod.service").await {
        Ok(state) if state == "active" => {
            checks.push(check("ufod.service", Level::Ok, "active", None))
        }
        Ok(state) if state == NOT_INSTALLED => checks.push(check(
            "ufod.service",
            Level::Warn,
            state,
            Some("install the ufo package for your distribution (docs/INSTALL.md)"),
        )),
        Ok(state) => checks.push(check(
            "ufod.service",
            Level::Warn,
            state,
            Some("enable it with `sudo systemctl enable --now ufod`"),
        )),
        Err(error) => {
            return vec![check(
                "services",
                Level::Info,
                format!("cannot query systemd: {error}"),
                None,
            )];
        }
    }
    for (unit, level, meaning, hint) in SERVICES {
        if let Ok(state) = unit_state(connection, unit).await
            && state == "active"
        {
            checks.push(check(unit, *level, format!("active: {meaning}"), *hint));
        }
    }
    checks
}

pub fn render(checks: &[Check]) -> String {
    let mut out = String::new();
    for c in checks {
        let tag = match c.level {
            Level::Ok => " ok ",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Fail => "FAIL",
        };
        let _ = writeln!(out, "[{tag}] {}: {}", c.name, c.summary);
        if let Some(hint) = &c.hint {
            let _ = writeln!(out, "       → {hint}");
        }
    }
    out
}

/// The run fails when any check fails.
pub fn passed(checks: &[Check]) -> bool {
    checks.iter().all(|c| c.level != Level::Fail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, value: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value).unwrap();
    }

    fn g15(root: &Path) -> Roots {
        for module in ["alienware_wmi", "intel_rapl_msr", "nvidia", "acpi_call"] {
            fs::create_dir_all(root.join("sys/module").join(module)).unwrap();
        }
        write(
            root,
            "sys/class/platform-profile/platform-profile-0/name",
            "alienware-wmi\n",
        );
        write(
            root,
            "sys/class/platform-profile/platform-profile-1/name",
            "dell-pc\n",
        );
        write(
            root,
            "sys/devices/system/cpu/intel_pstate/min_perf_pct",
            "100\n",
        );
        write(root, "lib64/libnvidia-ml.so.1", "");
        Roots {
            sys: root.join("sys"),
            lib_dirs: vec![root.join("lib64")],
        }
    }

    #[tokio::test]
    async fn the_dev_machine_gets_its_known_warnings() {
        let dir = tempfile::tempdir().unwrap();
        let checks = run(None, None, &g15(dir.path())).await;
        let level = |name: &str| checks.iter().find(|c| c.name == name).map(|c| c.level);
        assert_eq!(level("daemon"), Some(Level::Fail));
        assert_eq!(level("module alienware_wmi"), Some(Level::Ok));
        assert_eq!(level("module acpi_call"), Some(Level::Warn));
        assert_eq!(level("platform profile"), Some(Level::Ok));
        assert_eq!(level("CPU frequency floor"), Some(Level::Warn));
        assert_eq!(level("NVML"), Some(Level::Ok));
        assert_eq!(level("services"), Some(Level::Info));
        assert!(!passed(&checks));
        let text = render(&checks);
        assert!(text.contains("[warn] CPU frequency floor"), "{text}");
        assert!(
            text.contains("→ this usually comes from the tuned"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn a_bare_system_reports_what_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let roots = Roots {
            sys: dir.path().to_owned(),
            lib_dirs: vec![dir.path().to_owned()],
        };
        let checks = run(None, None, &roots).await;
        let level = |name: &str| checks.iter().find(|c| c.name == name).map(|c| c.level);
        assert_eq!(level("module intel_rapl_msr"), Some(Level::Warn));
        assert_eq!(level("module nvidia"), Some(Level::Info));
        assert_eq!(level("module acpi_call"), None);
        assert_eq!(level("platform profile"), Some(Level::Warn));
        assert_eq!(level("CPU frequency floor"), Some(Level::Info));
        assert_eq!(level("NVML"), Some(Level::Info));
    }
}
