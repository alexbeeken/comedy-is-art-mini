//! One SQLite connection behind a mutex, plus the migration runner.
//!
//! Use it as `state.db.with(|conn| { ... })`. The closure runs synchronously while the
//! lock is held, so keep it short and never `.await` inside it.

use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension, Params, Row};
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "migrations/"]
struct Migrations;

#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);

impl Db {
    /// Opens (creating with mode 0600 if missing) the database file and runs migrations.
    pub fn open(path: &Path) -> Result<Db, Box<dyn std::error::Error>> {
        create_private_file(path).map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        Ok(Db::init(Connection::open(path)?)?)
    }

    /// A private in-memory database with the full schema (used by tests).
    pub fn open_in_memory() -> rusqlite::Result<Db> {
        Db::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Db> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // A checkpoint runs inside the commit that crosses the threshold and fsyncs the
        // database, so keep it small (about 1 MB) to keep each wait short.
        conn.pragma_update(None, "wal_autocheckpoint", 250)?;
        conn.pragma_update(None, "journal_size_limit", 8 * 1024 * 1024)?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        // 64 covers every distinct statement the app prepares (default is 16).
        conn.set_prepared_statement_cache_capacity(64);
        let db = Db(Arc::new(Mutex::new(conn)));
        db.with(|conn| {
            migrate(conn)?;
            conn.execute_batch("PRAGMA optimize = 0x10002;")
        })?;
        Ok(db)
    }

    /// Runs `f` with exclusive access to the connection.
    pub fn with<T>(&self, f: impl FnOnce(&mut Connection) -> T) -> T {
        let mut conn = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        f(&mut conn)
    }
}

/// `query_row` through the statement cache: for statements that run on every request.
pub fn one<T, P: Params>(
    conn: &Connection,
    sql: &str,
    params: P,
    f: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<T> {
    conn.prepare_cached(sql)?.query_row(params, f)
}

/// `execute` through the statement cache: for statements that run on every request.
pub fn run<P: Params>(conn: &Connection, sql: &str, params: P) -> rusqlite::Result<usize> {
    conn.prepare_cached(sql)?.execute(params)
}

/// Creates `path` with mode 0600 if it does not exist yet.
pub fn create_private_file(path: &Path) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path).map(|_| ())
}

/// True when the SQL text has nothing but `--` comments and whitespace.
pub fn is_comment_only(sql: &str) -> bool {
    sql.lines().all(|l| {
        let l = l.trim();
        l.is_empty() || l.starts_with("--")
    })
}

/// Applies every embedded `migrations/*.sql` file once, in filename order.
/// Comment-only files are skipped and not recorded, so a feature can fill its
/// reserved file later and have it applied then.
pub fn migrate(conn: &mut Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
           name TEXT PRIMARY KEY,
           applied_at TEXT NOT NULL
         ) STRICT;",
    )?;
    let mut names: Vec<_> = Migrations::iter().collect();
    names.sort();
    for name in names {
        let file = Migrations::get(&name).expect("embedded migration");
        let sql = String::from_utf8_lossy(&file.data);
        if is_comment_only(&sql) {
            continue;
        }
        let done: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM schema_migrations WHERE name = ?1",
                [&*name],
                |r| r.get(0),
            )
            .optional()?;
        if done.is_some() {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(&sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (name, applied_at) VALUES (?1, ?2)",
            (&*name, crate::core::time::now_utc()),
        )?;
        tx.commit()?;
    }
    Ok(())
}
