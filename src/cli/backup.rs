//! `comedy backup <file>`: copies the live database to `<file>`.
//!
//! Uses `VACUUM INTO`, which reads a consistent snapshot inside one read transaction,
//! so it is safe while the server is running and needs no extra crate features. The
//! destination is created `0600` first; SQLite refuses to write into a non-empty file.

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use crate::app::Config;
use crate::cli::CliResult;
use crate::core::db::create_private_file;

pub fn run(config: &Config, dest: &str) -> CliResult {
    copy_db(&config.db_path(), Path::new(dest))?;
    println!("Backed up to {dest}");
    Ok(())
}

pub fn copy_db(src: &Path, dest: &Path) -> Result<(), Box<dyn std::error::Error>> {
    if !src.exists() {
        return Err(format!("no database at {}", src.display()).into());
    }
    if dest.exists() && std::fs::metadata(dest)?.len() > 0 {
        return Err(format!("{} already exists and is not empty", dest.display()).into());
    }
    let existed = dest.exists();
    create_private_file(dest).map_err(|e| format!("cannot create {}: {e}", dest.display()))?;
    let result = (|| -> rusqlite::Result<()> {
        let conn = Connection::open_with_flags(src, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        conn.execute("VACUUM INTO ?1", [dest.to_string_lossy().as_ref()])?;
        Ok(())
    })();
    if let Err(e) = result {
        if !existed {
            let _ = std::fs::remove_file(dest);
        }
        return Err(e.into());
    }
    Ok(())
}
