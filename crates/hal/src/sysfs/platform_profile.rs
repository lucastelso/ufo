//! `platform-profile` class handlers, located by `name`.
//!
//! The legacy `/sys/firmware/acpi/platform_profile` file aggregates every handler: it only
//! offers the intersection of their choices and a write reaches all of them. It is used only
//! on kernels without the class, where a single handler exists.

use std::path::PathBuf;

use serde::Serialize;
use ufo_core::hal::{HalError, ThermalProfileControl};
use ufo_core::thermal::ThermalProfile;

use super::{SysfsRoot, list_dir, read_attr, write_attr};

/// Handlers ufo prefers to control, in order. `alienware-wmi` is the only one on Dell
/// G-Series/Alienware laptops offering `custom` (manual fan boost) and G-Mode.
pub const PREFERRED_HANDLERS: [&str; 1] = ["alienware-wmi"];

pub const LEGACY_HANDLER: &str = "legacy";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlatformProfileHandler {
    pub name: String,
    pub profile: Option<String>,
    pub choices: Vec<String>,
    #[serde(skip)]
    dir: PathBuf,
}

pub fn list_handlers(root: &SysfsRoot) -> Vec<PlatformProfileHandler> {
    let class = root.join("class/platform-profile");
    list_dir(&class)
        .into_iter()
        .filter_map(|entry| {
            let dir = class.join(entry);
            let name = read_attr(&dir.join("name")).ok()?;
            Some(PlatformProfileHandler {
                name,
                profile: read_attr(&dir.join("profile")).ok(),
                choices: read_attr(&dir.join("choices"))
                    .map(|c| c.split_whitespace().map(str::to_owned).collect())
                    .unwrap_or_default(),
                dir,
            })
        })
        .collect()
}

/// Outcome of choosing which handler to control.
#[derive(Debug)]
pub enum HandlerSelection {
    Selected(SysfsPlatformProfile),
    /// Several handlers and none preferred: writing to an arbitrary one could fight the others.
    Ambiguous(Vec<String>),
    None,
}

pub fn select(root: &SysfsRoot, handlers: &[PlatformProfileHandler]) -> HandlerSelection {
    if let Some(handler) = PREFERRED_HANDLERS
        .iter()
        .find_map(|preferred| handlers.iter().find(|h| h.name == *preferred))
    {
        return HandlerSelection::Selected(SysfsPlatformProfile::class(handler));
    }
    match handlers {
        [only] => HandlerSelection::Selected(SysfsPlatformProfile::class(only)),
        [] => {
            let legacy = SysfsPlatformProfile::legacy(root);
            if legacy.profile.exists() {
                HandlerSelection::Selected(legacy)
            } else {
                HandlerSelection::None
            }
        }
        many => HandlerSelection::Ambiguous(many.iter().map(|h| h.name.clone()).collect()),
    }
}

#[derive(Debug)]
pub struct SysfsPlatformProfile {
    handler: String,
    profile: PathBuf,
    choices: PathBuf,
}

impl SysfsPlatformProfile {
    fn class(handler: &PlatformProfileHandler) -> Self {
        Self {
            handler: handler.name.clone(),
            profile: handler.dir.join("profile"),
            choices: handler.dir.join("choices"),
        }
    }

    fn legacy(root: &SysfsRoot) -> Self {
        Self {
            handler: LEGACY_HANDLER.to_owned(),
            profile: root.join("firmware/acpi/platform_profile"),
            choices: root.join("firmware/acpi/platform_profile_choices"),
        }
    }
}

impl ThermalProfileControl for SysfsPlatformProfile {
    fn handler_name(&self) -> &str {
        &self.handler
    }

    fn choices(&self) -> Result<Vec<ThermalProfile>, HalError> {
        let raw = read_attr(&self.choices)?;
        let (known, unknown) = ThermalProfile::parse_choices(&raw);
        if !unknown.is_empty() {
            tracing::warn!(handler = %self.handler, ?unknown, "ignoring unknown platform profiles");
        }
        Ok(known)
    }

    fn current(&self) -> Result<ThermalProfile, HalError> {
        let raw = read_attr(&self.profile)?;
        ThermalProfile::from_kernel_str(&raw).ok_or_else(|| HalError::Parse {
            source_name: self.profile.display().to_string(),
            value: raw,
        })
    }

    fn set(&mut self, profile: ThermalProfile) -> Result<(), HalError> {
        if !self.choices()?.contains(&profile) {
            return Err(HalError::NotSupported(format!(
                "profile {profile} on handler {}",
                self.handler
            )));
        }
        write_attr(&self.profile, profile.as_kernel_str())?;
        let read = self.current()?;
        if read != profile {
            return Err(HalError::ReadbackMismatch {
                knob: self.profile.display().to_string(),
                written: profile.to_string(),
                read: read.to_string(),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::SysfsFixture;

    fn selected(fixture: &SysfsFixture) -> SysfsPlatformProfile {
        let root = fixture.root();
        match select(&root, &list_handlers(&root)) {
            HandlerSelection::Selected(control) => control,
            other => panic!("expected a selected handler, got {other:?}"),
        }
    }

    #[test]
    fn lists_both_g15_handlers() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let handlers = list_handlers(&fixture.root());
        let names: Vec<&str> = handlers.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, vec!["alienware-wmi", "dell-pc"]);
        assert_eq!(
            handlers[1].choices,
            vec!["cool", "quiet", "balanced", "performance"]
        );
    }

    #[test]
    fn prefers_alienware_wmi_over_dell_pc() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let control = selected(&fixture);
        assert_eq!(control.handler_name(), "alienware-wmi");
        assert_eq!(control.current().unwrap(), ThermalProfile::Performance);
        assert!(control.choices().unwrap().contains(&ThermalProfile::Custom));
    }

    #[test]
    fn set_writes_only_the_selected_handler() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let mut control = selected(&fixture);
        control.set(ThermalProfile::Custom).unwrap();
        assert_eq!(control.current().unwrap(), ThermalProfile::Custom);
        let handlers = list_handlers(&fixture.root());
        assert_eq!(
            handlers[1].profile.as_deref(),
            Some("performance"),
            "dell-pc untouched"
        );
        assert_eq!(
            fixture.read("firmware/acpi/platform_profile").unwrap(),
            "performance"
        );
    }

    #[test]
    fn unsupported_profiles_are_refused_before_writing() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let mut control = selected(&fixture);
        assert!(matches!(
            control.set(ThermalProfile::Cool),
            Err(HalError::NotSupported(_))
        ));
        assert_eq!(control.current().unwrap(), ThermalProfile::Performance);
    }

    #[test]
    fn single_unknown_handler_is_used() {
        let fixture = SysfsFixture::empty().unwrap();
        fixture
            .add_platform_profile(
                0,
                "platform/thinkpad_acpi",
                "thinkpad-acpi",
                "low-power balanced performance",
                "balanced",
            )
            .unwrap();
        assert_eq!(selected(&fixture).handler_name(), "thinkpad-acpi");
    }

    #[test]
    fn several_unknown_handlers_are_ambiguous() {
        let fixture = SysfsFixture::empty().unwrap();
        fixture
            .add_platform_profile(0, "platform/a", "vendor-a", "balanced", "balanced")
            .unwrap();
        fixture
            .add_platform_profile(1, "platform/b", "vendor-b", "balanced", "balanced")
            .unwrap();
        let root = fixture.root();
        assert!(matches!(
            select(&root, &list_handlers(&root)),
            HandlerSelection::Ambiguous(names) if names == vec!["vendor-a", "vendor-b"]
        ));
    }

    #[test]
    fn legacy_file_is_used_without_the_class() {
        let fixture = SysfsFixture::empty().unwrap();
        fixture
            .write("firmware/acpi/platform_profile", "balanced")
            .unwrap();
        fixture
            .write(
                "firmware/acpi/platform_profile_choices",
                "low-power balanced performance",
            )
            .unwrap();
        let mut control = selected(&fixture);
        assert_eq!(control.handler_name(), LEGACY_HANDLER);
        control.set(ThermalProfile::LowPower).unwrap();
        assert_eq!(
            fixture.read("firmware/acpi/platform_profile").unwrap(),
            "low-power"
        );
    }

    #[test]
    fn nothing_selected_without_class_or_legacy_file() {
        let empty = SysfsFixture::empty().unwrap();
        assert!(matches!(select(&empty.root(), &[]), HandlerSelection::None));
    }
}
