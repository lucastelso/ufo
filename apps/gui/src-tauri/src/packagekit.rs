//! Installing the daemon package from the AppImage through PackageKit, which asks polkit for
//! authorization itself: no `pkexec` and no subprocess.

use std::path::Path;

use futures_util::StreamExt;
use zbus::{Connection, OwnedObjectPath};

use crate::bridge::UiError;

/// `PK_EXIT_ENUM_SUCCESS`.
const EXIT_SUCCESS: u32 = 1;

#[zbus::proxy(
    interface = "org.freedesktop.PackageKit",
    default_service = "org.freedesktop.PackageKit",
    default_path = "/org/freedesktop/PackageKit"
)]
trait PackageKit {
    fn create_transaction(&self) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "org.freedesktop.PackageKit.Transaction",
    default_service = "org.freedesktop.PackageKit"
)]
trait Transaction {
    fn set_hints(&self, hints: &[&str]) -> zbus::Result<()>;
    fn install_files(&self, transaction_flags: u64, full_paths: &[&str]) -> zbus::Result<()>;
    #[zbus(signal)]
    fn error_code(&self, code: u32, details: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn finished(&self, exit: u32, runtime: u32) -> zbus::Result<()>;
}

/// Accepts only an existing `.rpm` or `.deb` file of the ufo package.
pub fn validate_package(path: &Path) -> Result<(), UiError> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| UiError::new("InvalidArgs", "not a file"))?;
    let package = name.ends_with(".rpm") || name.ends_with(".deb");
    if !package || !name.starts_with("ufo") {
        return Err(UiError::new(
            "InvalidArgs",
            format!("{name} is not a ufo .rpm or .deb package"),
        ));
    }
    if !path.is_file() {
        return Err(UiError::new(
            "InvalidArgs",
            format!("{name} does not exist"),
        ));
    }
    Ok(())
}

pub async fn install_file(path: &Path) -> Result<(), UiError> {
    validate_package(path)?;
    let full_path = path
        .to_str()
        .ok_or_else(|| UiError::new("InvalidArgs", "the path is not valid UTF-8"))?;
    let system = Connection::system().await?;
    let transaction_path = PackageKitProxy::new(&system)
        .await?
        .create_transaction()
        .await?;
    let transaction = TransactionProxy::builder(&system)
        .path(transaction_path)
        .build()
        .await?;
    let mut errors = transaction.receive_error_code().await?;
    let mut finished = transaction.receive_finished().await?;
    // Interactive, so polkit may ask the user to authenticate.
    transaction.set_hints(&["interactive=true"]).await?;
    transaction.install_files(0, &[full_path]).await?;

    let mut last_error = None;
    loop {
        tokio::select! {
            Some(signal) = errors.next() => {
                if let Ok(args) = signal.args() {
                    last_error = Some(args.details.clone());
                }
            }
            Some(signal) = finished.next() => {
                let exit = signal.args().map(|a| a.exit).unwrap_or_default();
                return if exit == EXIT_SUCCESS {
                    Ok(())
                } else {
                    Err(UiError::new(
                        "InstallFailed",
                        last_error.unwrap_or_else(|| format!("PackageKit exit code {exit}")),
                    ))
                };
            }
            else => {
                return Err(UiError::new("InstallFailed", "PackageKit closed the transaction"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_existing_ufo_packages_are_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let rpm = dir.path().join("ufo-0.1.0-1.x86_64.rpm");
        std::fs::write(&rpm, "").unwrap();
        assert!(validate_package(&rpm).is_ok());
        assert!(validate_package(&dir.path().join("ufo_0.1.0_amd64.deb")).is_err());
        let other = dir.path().join("something.rpm");
        std::fs::write(&other, "").unwrap();
        assert!(validate_package(&other).is_err());
        let text = dir.path().join("ufo.txt");
        std::fs::write(&text, "").unwrap();
        assert!(validate_package(&text).is_err());
    }
}
