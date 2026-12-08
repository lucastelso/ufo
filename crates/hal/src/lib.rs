//! Hardware abstraction layer of ufo: adapters implementing the ports defined in `ufo-core`.
//!
//! Every sysfs adapter works below an injectable [`SysfsRoot`], so tests run against
//! simulated trees (`fixtures`) and the daemon logic can be tested with `mock::MockHal`, both
//! behind the `test-support` feature.
#![forbid(unsafe_code)]

pub mod discovery;
pub mod sysfs;

#[cfg(any(test, feature = "nvml"))]
mod gpu;
#[cfg(feature = "nvml")]
mod nvml;

#[cfg(any(test, feature = "test-support"))]
pub mod fixtures;
#[cfg(any(test, feature = "test-support"))]
pub mod mock;

pub use discovery::{Discovery, DiscoveryReport, discover};
pub use sysfs::SysfsRoot;
