//! Full application identities and read-only runtime build metadata.
//! Build tools require an explicit repository/store and are feature-gated.
pub use anyhow::Result;
pub const UNKNOWN_VERSION: &str = "0.0.0+unknown";
mod metadata;
mod version;
pub use metadata::{Info, parse_build_number, resolve};
pub use version::{Bump, Core, Version, next, parse_tag};
#[cfg(feature = "build-tools")]
mod control;
#[cfg(feature = "build-tools")]
pub use control::Control;

#[cfg(feature = "build-tools")]
pub mod buildcounter;
#[cfg(feature = "build-tools")]
pub mod gitversion;
