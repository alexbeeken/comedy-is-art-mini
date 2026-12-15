//! `comedy backup`: online copy of a live database.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use comedy_is_art::app::Config;
use comedy_is_art::cli::{self, backup};
use rusqlite::Connection;

const INSERT: &str = "INSERT INTO pitches (day, col, text, created_at, updated_at) \
     VALUES ('2026-12-01', 'ideas', ?1, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')";

fn config(dir: &Path) -> Config {
    Config {
        data_dir: dir.to_path_buf(),
        bind: "127.0.0.1:0".into(),
        public_url: "http://localhost:8087".into(),
        android_certs: Vec::new(),
    }
}

fn pitches(path: &Path) -> i64 {
    Connection::open(path)
        .unwrap()
        .query_row("SELECT count(*) FROM pitches", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn backup_of_a_live_database_restores_with_the_same_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = config(&tmp.path().join("data"));
    // Keep the database open (WAL mode) the way a running server would.
    let db = cli::open_data(&cfg).unwrap();
    db.with(|c| {
        for i in 0..25 {
            c.execute(INSERT, [format!("note {i}")]).unwrap();
        }
    });
    assert_eq!(pitches(&cfg.db_path()), 25);

    let dest = tmp.path().join("backup.db");
    backup::run(&cfg, dest.to_str().unwrap()).unwrap();
    let mode = std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    // Writes after the backup do not appear in it, and the live db is unharmed.
    db.with(|c| c.execute(INSERT, ["late"]).unwrap());
    assert_eq!(pitches(&dest), 25);
    assert_eq!(pitches(&cfg.db_path()), 26);

    // Restore: drop the backup in as a fresh data dir and open it with the app.
    let restored = config(&tmp.path().join("restored"));
    std::fs::create_dir_all(&restored.data_dir).unwrap();
    std::fs::copy(&dest, restored.db_path()).unwrap();
    let db2 = cli::open_data(&restored).unwrap();
    let n: i64 = db2
        .with(|c| c.query_row("SELECT count(*) FROM pitches", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(n, 25);
}

#[test]
fn backup_refuses_to_overwrite_and_needs_a_database() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = config(&tmp.path().join("data"));
    let dest = tmp.path().join("b.db");
    assert!(backup::run(&cfg, dest.to_str().unwrap()).is_err());
    assert!(!dest.exists(), "no stray file when the source is missing");

    cli::open_data(&cfg).unwrap();
    backup::run(&cfg, dest.to_str().unwrap()).unwrap();
    assert!(backup::run(&cfg, dest.to_str().unwrap()).is_err());
}
