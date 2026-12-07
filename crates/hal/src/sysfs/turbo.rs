//! CPU turbo boost toggle: `intel_pstate/no_turbo` (inverted) or `cpufreq/boost`.

use std::path::{Path, PathBuf};

use ufo_core::hal::{HalError, TurboControl};

use super::{SysfsRoot, read_attr, write_attr};

#[derive(Debug)]
pub struct SysfsTurbo {
    path: PathBuf,
    /// `no_turbo` stores the opposite of "turbo enabled".
    inverted: bool,
}

impl SysfsTurbo {
    pub fn discover(root: &SysfsRoot) -> Option<Self> {
        let no_turbo = root.join("devices/system/cpu/intel_pstate/no_turbo");
        if no_turbo.exists() {
            return Some(Self {
                path: no_turbo,
                inverted: true,
            });
        }
        let boost = root.join("devices/system/cpu/cpufreq/boost");
        boost.exists().then_some(Self {
            path: boost,
            inverted: false,
        })
    }

    pub fn source(&self) -> &Path {
        &self.path
    }

    fn read_flag(&self) -> Result<bool, HalError> {
        match read_attr(&self.path)?.as_str() {
            "0" => Ok(false),
            "1" => Ok(true),
            other => Err(HalError::Parse {
                source_name: self.path.display().to_string(),
                value: other.to_owned(),
            }),
        }
    }
}

impl TurboControl for SysfsTurbo {
    fn enabled(&self) -> Result<bool, HalError> {
        Ok(self.read_flag()? != self.inverted)
    }

    fn set_enabled(&mut self, enabled: bool) -> Result<(), HalError> {
        let flag = enabled != self.inverted;
        write_attr(&self.path, if flag { "1" } else { "0" })?;
        if self.read_flag()? != flag {
            return Err(HalError::ReadbackMismatch {
                knob: self.path.display().to_string(),
                written: u8::from(flag).to_string(),
                read: u8::from(!flag).to_string(),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::SysfsFixture;

    #[test]
    fn intel_no_turbo_is_inverted() {
        let fixture = SysfsFixture::g15_5530().unwrap();
        let mut turbo = SysfsTurbo::discover(&fixture.root()).unwrap();
        assert!(turbo.enabled().unwrap());
        turbo.set_enabled(false).unwrap();
        assert_eq!(
            fixture
                .read("devices/system/cpu/intel_pstate/no_turbo")
                .unwrap(),
            "1"
        );
        assert!(!turbo.enabled().unwrap());
        turbo.set_enabled(true).unwrap();
        assert_eq!(
            fixture
                .read("devices/system/cpu/intel_pstate/no_turbo")
                .unwrap(),
            "0"
        );
    }

    #[test]
    fn cpufreq_boost_is_direct() {
        let fixture = SysfsFixture::empty().unwrap();
        fixture
            .write("devices/system/cpu/cpufreq/boost", "1")
            .unwrap();
        let mut turbo = SysfsTurbo::discover(&fixture.root()).unwrap();
        assert!(turbo.enabled().unwrap());
        turbo.set_enabled(false).unwrap();
        assert_eq!(
            fixture.read("devices/system/cpu/cpufreq/boost").unwrap(),
            "0"
        );
    }

    #[test]
    fn unexpected_values_and_absence() {
        let fixture = SysfsFixture::empty().unwrap();
        assert!(SysfsTurbo::discover(&fixture.root()).is_none());
        fixture
            .write("devices/system/cpu/intel_pstate/no_turbo", "2")
            .unwrap();
        let turbo = SysfsTurbo::discover(&fixture.root()).unwrap();
        assert!(matches!(turbo.enabled(), Err(HalError::Parse { .. })));
    }
}
