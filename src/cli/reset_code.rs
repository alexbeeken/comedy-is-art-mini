//! `comedy reset-code`: replaces the owner's long code, prints the new one and deletes
//! all owner sessions. Stub; owned by the auth issue.

use crate::app::Config;
use crate::cli::CliResult;

pub fn run(_config: &Config) -> CliResult {
    Err("reset-code is not built yet".into())
}
