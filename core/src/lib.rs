//! swift-mobile-core: performance-first Minecraft Java launcher core for mobile.
pub mod api;
pub mod download;
pub mod fabric;
pub mod error;
pub mod launch;
pub mod manifest;
pub mod mods;
pub mod options;
pub mod perf;

#[cfg(target_os = "android")]
mod jni_bridge;

pub use error::{Error, Result};
