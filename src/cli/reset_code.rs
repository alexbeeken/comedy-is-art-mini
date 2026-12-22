//! `comedy reset-code`: for a lost password or a locked-out owner. Removes the password,
//! lifts the password and PIN locks, signs every owner session out and prints a
//! one-time recovery code. Signing in with it leads straight to choosing a new password.

use crate::app::Config;
use crate::cli::{open_data, CliResult};
use crate::features::auth::reset_long_code;

pub fn run(config: &Config) -> CliResult {
    let db = open_data(config)?;
    let Some(code) = db.with(|c| reset_long_code(c))? else {
        return Err("there is no owner yet; finish setup in the browser first".into());
    };
    println!("Recovery code: {code}");
    println!("Enter it in the sign-in page's password field, then choose a new password.");
    println!(
        "It is not stored and will not be shown again; it stops working once a password is set."
    );
    println!("The old password no longer works, the password and PIN locks are lifted,");
    println!("and every owner session has been signed out. Passkeys and the PIN are kept.");
    Ok(())
}
