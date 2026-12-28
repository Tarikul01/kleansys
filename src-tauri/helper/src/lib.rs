//! The complete set of things KleanSys can do with administrator rights.
//!
//! The GUI never sends shell commands. It sends a list of [`PrivAction`]s, and
//! the elevated side checks each against the live system before it acts, so a
//! compromised GUI still cannot remove the running kernel or an arbitrary file.

#[cfg(unix)]
mod linux;
#[cfg(unix)]
pub mod packages;
pub mod query;
#[cfg(unix)]
pub mod sysfiles;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use linux::*;
#[cfg(windows)]
pub use windows::*;

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Prefix of machine-readable result lines in the helper's output.
pub const RESULT_PREFIX: &str = "::kleansys-result::";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceVerb {
    Start,
    Stop,
    Enable,
    Disable,
}

impl ServiceVerb {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Enable => "enable",
            Self::Disable => "disable",
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ActionResult {
    pub index: usize,
    pub ok: bool,
    pub message: String,
    /// Bytes freed, where only the elevated side can tell.
    #[serde(default)]
    pub freed: Option<u64>,
}

/// Keep only the entries at the positions in `keep`.
pub fn pick<T>(list: &mut Vec<T>, keep: &HashSet<usize>) {
    let mut index = 0;
    list.retain(|_| {
        index += 1;
        keep.contains(&(index - 1))
    });
}
