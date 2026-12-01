//! `comedy backup <file>`: copies the database with SQLite's online backup.
//! Stub; owned by the deploy issue.

use crate::app::Config;
use crate::cli::CliResult;

pub fn run(_config: &Config, _dest: &str) -> CliResult {
    Err("backup is not built yet".into())
}
