//! `comedy reset-code`: replaces the owner's long code, prints the new one once and
//! deletes all owner sessions.

use crate::app::Config;
use crate::cli::{open_data, CliResult};
use crate::features::auth::reset_long_code;

pub fn run(config: &Config) -> CliResult {
    let db = open_data(config)?;
    let Some(code) = db.with(|c| reset_long_code(c))? else {
        return Err("there is no owner yet; finish setup in the browser first".into());
    };
    println!("New long code: {code}");
    println!("Save it in a password manager now. It is not stored and will not be shown again.");
    println!("The old code no longer works and every owner session has been signed out.");
    Ok(())
}
