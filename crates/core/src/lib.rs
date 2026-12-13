//! Pure domain layer of ufo: validated units, safety rules, HAL ports and state machines.
//!
//! This crate performs no I/O. Adapters in `ufo-hal` implement the ports in [`hal`]; the
//! daemon drives the state machines in [`watchdog`], [`experiment`], [`reconcile`], [`boot`]
//! and [`cooling`] with explicit timestamps.
#![forbid(unsafe_code)]

pub mod boot;
pub mod capabilities;
pub mod cooling;
#[cfg(feature = "dbus")]
pub mod dbus;
pub mod experiment;
pub mod fan_curve;
pub mod gpu;
pub mod hal;
pub mod power;
pub mod profile;
pub mod reconcile;
pub mod safety;
pub mod thermal;
pub mod units;
pub mod watchdog;
