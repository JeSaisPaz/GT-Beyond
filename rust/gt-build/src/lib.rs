//! `gt-build`: prepares the game from the player's own disc copy, on their own PC.

pub mod build;
pub mod decrypt;
pub mod process;

pub use gtcore::{CoreError, Result};

// Builder protocol codes.
/// The disc files are missing, unsupported or damaged.
pub const E_BUILD_INPUT: &str = "E_BUILD_INPUT";
pub const E_BUILD_DISK_FULL: &str = "E_BUILD_DISK_FULL";
pub const E_BUILD_INTERNAL: &str = "E_BUILD_INTERNAL";
pub const E_BUILD_COMPILER: &str = "E_BUILD_COMPILER";
pub const E_BUILD_MEMORY: &str = "E_BUILD_MEMORY";
