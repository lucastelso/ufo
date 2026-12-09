//! Process and system checks done before the window opens.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use serde::Serialize;
use ts_rs::TS;

pub fn running_as_root() -> bool {
    // /proc/self is owned by the effective user of the process.
    fs::metadata("/proc/self").is_ok_and(|meta| meta.uid() == 0)
}

/// WebKitGTK renders a white or flickering window on Wayland with the NVIDIA driver unless
/// its DMA-BUF renderer is disabled. A value the user already set wins.
pub fn webkit_workaround_needed(
    variable: impl Fn(&str) -> Option<String>,
    nvidia_loaded: bool,
) -> bool {
    if variable("WEBKIT_DISABLE_DMABUF_RENDERER").is_some() || !nvidia_loaded {
        return false;
    }
    variable("WAYLAND_DISPLAY").is_some()
        || variable("XDG_SESSION_TYPE").is_some_and(|session| session == "wayland")
}

/// Must run first in `main`, while the process is still single-threaded.
#[allow(unsafe_code)]
pub fn apply_webkit_workaround() -> bool {
    let nvidia = Path::new("/sys/module/nvidia").exists();
    if !webkit_workaround_needed(|name| std::env::var(name).ok(), nvidia) {
        return false;
    }
    // SAFETY: called at the start of `main` before any other thread exists, so nothing can
    // read or write the environment concurrently.
    unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
    true
}

/// Package format of the running distribution, from `/etc/os-release`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum PackageFormat {
    Rpm,
    Deb,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
pub struct SystemInfo {
    pub distribution: String,
    pub package_format: Option<PackageFormat>,
    /// Running from an AppImage, which cannot install the daemon by itself.
    pub appimage: bool,
    pub webkit_workaround: bool,
    /// Interface language from the system locale: `pt-BR` or `en`.
    pub language: String,
}

fn os_release_field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, value)| value.trim_matches('"'))
}

pub fn package_format(os_release: &str) -> Option<PackageFormat> {
    let ids: Vec<&str> = ["ID", "ID_LIKE"]
        .into_iter()
        .filter_map(|key| os_release_field(os_release, key))
        .flat_map(str::split_whitespace)
        .collect();
    let any = |names: &[&str]| ids.iter().any(|id| names.contains(id));
    if any(&["fedora", "rhel", "centos", "suse", "opensuse", "mageia"]) {
        Some(PackageFormat::Rpm)
    } else if any(&["debian", "ubuntu"]) {
        Some(PackageFormat::Deb)
    } else {
        None
    }
}

/// `pt-BR` when the message locale is Portuguese, `en` otherwise. Follows gettext: `LANGUAGE`
/// (its first entry), then `LC_ALL`, `LC_MESSAGES` and `LANG`.
pub fn ui_language(env: impl Fn(&str) -> Option<String>) -> String {
    let locale = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(&env)
        .map(|value| {
            value
                .split(':')
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned()
        })
        .find(|value| !value.is_empty());
    match locale {
        Some(locale) if locale.to_ascii_lowercase().starts_with("pt") => "pt-BR".to_owned(),
        _ => "en".to_owned(),
    }
}

pub fn system_info(webkit_workaround: bool) -> SystemInfo {
    let os_release = fs::read_to_string("/etc/os-release").unwrap_or_default();
    SystemInfo {
        distribution: os_release_field(&os_release, "PRETTY_NAME")
            .unwrap_or("unknown")
            .to_owned(),
        package_format: package_format(&os_release),
        appimage: std::env::var_os("APPIMAGE").is_some(),
        webkit_workaround,
        language: ui_language(|name| std::env::var(name).ok()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn workaround_only_for_nvidia_on_wayland_unless_already_set() {
        assert!(webkit_workaround_needed(
            env(&[("WAYLAND_DISPLAY", "wayland-0")]),
            true
        ));
        assert!(webkit_workaround_needed(
            env(&[("XDG_SESSION_TYPE", "wayland")]),
            true
        ));
        assert!(!webkit_workaround_needed(
            env(&[("WAYLAND_DISPLAY", "wayland-0")]),
            false
        ));
        assert!(!webkit_workaround_needed(
            env(&[("XDG_SESSION_TYPE", "x11")]),
            true
        ));
        assert!(!webkit_workaround_needed(
            env(&[
                ("WAYLAND_DISPLAY", "wayland-0"),
                ("WEBKIT_DISABLE_DMABUF_RENDERER", "0")
            ]),
            true
        ));
    }

    #[test]
    fn the_language_follows_the_message_locale() {
        assert_eq!(ui_language(env(&[("LANG", "pt_BR.UTF-8")])), "pt-BR");
        assert_eq!(ui_language(env(&[("LANG", "pt_PT.UTF-8")])), "pt-BR");
        assert_eq!(ui_language(env(&[("LANG", "en_US.UTF-8")])), "en");
        assert_eq!(
            ui_language(env(&[
                ("LANG", "en_US.UTF-8"),
                ("LC_MESSAGES", "pt_BR.UTF-8")
            ])),
            "pt-BR"
        );
        assert_eq!(
            ui_language(env(&[("LANGUAGE", "pt_BR:en"), ("LC_ALL", "C")])),
            "pt-BR"
        );
        assert_eq!(
            ui_language(env(&[("LANGUAGE", ""), ("LANG", "de_DE.UTF-8")])),
            "en"
        );
        assert_eq!(ui_language(env(&[])), "en");
    }

    #[test]
    fn package_format_follows_the_distribution_family() {
        assert_eq!(
            package_format("NAME=\"Fedora Linux\"\nID=fedora\n"),
            Some(PackageFormat::Rpm)
        );
        assert_eq!(
            package_format("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"),
            Some(PackageFormat::Deb)
        );
        assert_eq!(package_format("ID=arch\n"), None);
    }
}
