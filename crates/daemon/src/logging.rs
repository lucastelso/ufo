//! Logging to the journal when stderr is connected to it, to stderr otherwise. The level comes
//! from `UFOD_LOG` (`EnvFilter` syntax), `info` by default.

use std::os::unix::fs::MetadataExt;

use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

pub fn init() {
    let filter = || EnvFilter::try_from_env("UFOD_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    if stderr_is_journal()
        && let Ok(journald) = tracing_journald::layer()
    {
        tracing_subscriber::registry()
            .with(filter())
            .with(journald.with_syslog_identifier("ufod".to_owned()))
            .init();
        return;
    }
    tracing_subscriber::fmt().with_env_filter(filter()).init();
}

/// `JOURNAL_STREAM` is inherited by child processes, so it only proves that stderr is the
/// journal when its `device:inode` still matches stderr (systemd.exec(5)).
fn stderr_is_journal() -> bool {
    let Some(value) = std::env::var_os("JOURNAL_STREAM") else {
        return false;
    };
    journal_stream_matches(value.to_str(), std::fs::metadata("/proc/self/fd/2").ok())
}

fn journal_stream_matches(value: Option<&str>, stderr: Option<std::fs::Metadata>) -> bool {
    let parsed = value
        .and_then(|v| v.split_once(':'))
        .and_then(|(dev, ino)| Some((dev.parse::<u64>().ok()?, ino.parse::<u64>().ok()?)));
    match (parsed, stderr) {
        (Some((dev, ino)), Some(meta)) => meta.dev() == dev && meta.ino() == ino,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_stream_must_match_the_stderr_inode() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("stderr");
        std::fs::write(&file, "").unwrap();
        let meta = std::fs::metadata(&file).unwrap();
        let matching = format!("{}:{}", meta.dev(), meta.ino());
        assert!(journal_stream_matches(Some(&matching), Some(meta.clone())));
        let other = format!("{}:{}", meta.dev(), meta.ino() + 1);
        assert!(!journal_stream_matches(Some(&other), Some(meta.clone())));
        assert!(!journal_stream_matches(Some("garbage"), Some(meta)));
        assert!(!journal_stream_matches(Some(&matching), None));
    }
}
