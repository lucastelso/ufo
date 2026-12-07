//! Pure domain layer of ufo: validated units, safety rules, HAL ports and state machines.
//!
//! This crate performs no I/O.
#![forbid(unsafe_code)]

pub mod capabilities;
pub mod experiment;
pub mod gpu;
pub mod hal;
pub mod power;
pub mod profile;
pub mod safety;
pub mod thermal;
pub mod units;
pub mod watchdog;
