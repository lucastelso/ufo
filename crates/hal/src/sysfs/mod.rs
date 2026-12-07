//! Sysfs access: injectable root, attribute I/O and errno mapping.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use ufo_core::hal::HalError;

pub mod hwmon;
pub mod pci;
pub mod platform_profile;
pub mod power_supply;
pub mod rapl;
pub mod turbo;

/// Root of the sysfs tree. `/sys` in production; a temporary directory in tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SysfsRoot(PathBuf);

impl SysfsRoot {
    pub const DEFAULT: &'static str = "/sys";

    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn join(&self, relative: impl AsRef<Path>) -> PathBuf {
        self.0.join(relative)
    }
}

impl Default for SysfsRoot {
    fn default() -> Self {
        Self::new(Self::DEFAULT)
    }
}

/// Linux errno values (asm-generic), as reported by `io::Error::raw_os_error`.
mod errno {
    pub const EPERM: i32 = 1;
    pub const ENOENT: i32 = 2;
    pub const ENXIO: i32 = 6;
    pub const EACCES: i32 = 13;
    pub const ENODEV: i32 = 19;
    pub const EINVAL: i32 = 22;
    pub const ENODATA: i32 = 61;
    pub const EOPNOTSUPP: i32 = 95;
}

pub(crate) fn map_io_error(path: &Path, error: &io::Error) -> HalError {
    let source_name = path.display().to_string();
    match error.raw_os_error() {
        Some(errno::EPERM | errno::EACCES) => HalError::PermissionDenied(source_name),
        Some(errno::ENOENT | errno::ENODEV | errno::ENXIO) => HalError::NotFound(source_name),
        Some(errno::EINVAL) => HalError::Rejected(source_name),
        Some(errno::ENODATA | errno::EOPNOTSUPP) => HalError::NotSupported(source_name),
        _ => match error.kind() {
            io::ErrorKind::PermissionDenied => HalError::PermissionDenied(source_name),
            io::ErrorKind::NotFound => HalError::NotFound(source_name),
            _ => HalError::Io {
                source_name,
                message: error.to_string(),
            },
        },
    }
}

/// Reads an attribute, trimming the trailing newline sysfs appends.
pub(crate) fn read_attr(path: &Path) -> Result<String, HalError> {
    fs::read_to_string(path)
        .map(|value| value.trim().to_owned())
        .map_err(|e| map_io_error(path, &e))
}

pub(crate) fn read_parsed<T: FromStr>(path: &Path) -> Result<T, HalError> {
    let raw = read_attr(path)?;
    raw.parse().map_err(|_| HalError::Parse {
        source_name: path.display().to_string(),
        value: raw,
    })
}

/// Writes an attribute. The file must already exist: sysfs never creates attributes, and
/// refusing to create them keeps a typo from silently succeeding against a test fixture.
pub(crate) fn write_attr(path: &Path, value: &str) -> Result<(), HalError> {
    let mut file = OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .map_err(|e| map_io_error(path, &e))?;
    // Sysfs store callbacks see one write(2) per value, so the whole value goes in one buffer.
    file.write_all(format!("{value}\n").as_bytes())
        .map_err(|e| map_io_error(path, &e))?;
    tracing::debug!(path = %path.display(), value, "sysfs attribute written");
    Ok(())
}

/// Names of the entries of a directory, sorted; empty if it cannot be read.
pub(crate) fn list_dir(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(path)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errno_mapping() {
        let path = Path::new("/sys/x");
        let cases = [
            (
                errno::EACCES,
                HalError::PermissionDenied("/sys/x".to_owned()),
            ),
            (
                errno::EPERM,
                HalError::PermissionDenied("/sys/x".to_owned()),
            ),
            (errno::ENOENT, HalError::NotFound("/sys/x".to_owned())),
            (errno::ENODEV, HalError::NotFound("/sys/x".to_owned())),
            (errno::EINVAL, HalError::Rejected("/sys/x".to_owned())),
            (errno::ENODATA, HalError::NotSupported("/sys/x".to_owned())),
            (
                errno::EOPNOTSUPP,
                HalError::NotSupported("/sys/x".to_owned()),
            ),
        ];
        for (code, expected) in cases {
            assert_eq!(
                map_io_error(path, &io::Error::from_raw_os_error(code)),
                expected
            );
        }
        assert!(matches!(
            map_io_error(path, &io::Error::from_raw_os_error(5)),
            HalError::Io { .. }
        ));
    }

    #[test]
    fn read_and_write_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let attr = dir.path().join("value");
        fs::write(&attr, "100\n").unwrap();
        assert_eq!(read_attr(&attr).unwrap(), "100");
        write_attr(&attr, "45").unwrap();
        assert_eq!(read_parsed::<u32>(&attr).unwrap(), 45);
        assert!(matches!(
            read_parsed::<u32>(&dir.path().join("missing")),
            Err(HalError::NotFound(_))
        ));
    }

    #[test]
    fn write_never_creates_attributes() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("fan1_boost");
        assert!(matches!(
            write_attr(&missing, "1"),
            Err(HalError::NotFound(_))
        ));
        assert!(!missing.exists());
    }

    #[test]
    fn unparsable_values_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let attr = dir.path().join("value");
        fs::write(&attr, "abc\n").unwrap();
        assert_eq!(
            read_parsed::<u32>(&attr),
            Err(HalError::Parse {
                source_name: attr.display().to_string(),
                value: "abc".to_owned()
            })
        );
    }
}
