//! `ufod`: the privileged ufo daemon.
//!
//! A hardware actor owns the HAL ports, a 1 Hz sampler feeds telemetry and the `Sample`
//! signal, and the `io.github.lucastelso.Ufo1` D-Bus interfaces expose state, capabilities and
//! telemetry. The library form lets integration tests run the whole service against the mock
//! HAL over a peer-to-peer D-Bus connection.
#![forbid(unsafe_code)]

pub mod actor;
pub mod agents;
pub mod authz;
pub mod config;
pub mod control;
pub mod dbus;
pub mod logging;
pub mod logind;
pub mod notify;
pub mod persist;
pub mod profiles;
pub mod ratelimit;
pub mod sampling;
pub mod service;
pub mod status;
pub mod transaction;

pub use service::{Daemon, DaemonConfig, Services};
