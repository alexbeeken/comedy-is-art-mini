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

/// Applied migrations that are not among `known` (this build's own), in name order.
pub fn unknown_migrations<S: AsRef<str>>(
    conn: &Connection,
    known: &[S],
) -> rusqlite::Result<Vec<String>> {
    let mut st = conn.prepare("SELECT name FROM schema_migrations ORDER BY name")?;
    let applied = st
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(applied
        .into_iter()
        .filter(|a| !known.iter().any(|k| k.as_ref() == a))
        .collect())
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
    // A database a newer build has already changed is not ours to run: this build does
    // not know what those migrations mean (an older build would, for one, take a
    // sign-in that still owes its PIN for a finished one). Refuse to start, so a
    // downgrade fails loudly and `comedy-update`'s health check rolls it back.
    let unknown = unknown_migrations(conn, &names)?;
    if !unknown.is_empty() {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_SCHEMA),
            Some(format!(
                "this database was changed by a newer build (unknown migrations: {}); \
                 install that build again, or restore a backup taken before it",
                unknown.join(", ")
            )),
        ));
    }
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
