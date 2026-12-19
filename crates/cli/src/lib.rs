//! `ufoctl`: unprivileged command-line client of the ufo daemon.
//!
//! Commands talk to ufod over D-Bus and write to any `Write`, so the integration tests run
//! them against the real daemon (on the mock HAL) over a peer-to-peer connection.
#![forbid(unsafe_code)]

pub mod args;
pub mod commands;
pub mod doctor;
pub mod format;
pub mod proxy;
pub mod scales;
pub mod spec;
