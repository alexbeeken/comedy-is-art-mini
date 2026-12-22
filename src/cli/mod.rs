//! Command-line entry points. `src/main.rs` only dispatches here.
//!
//! - `comedy` / `comedy serve`: run the web app.
//! - `comedy reset-code`: see [`reset_code`] (lost password, lifted locks; owned by auth).
//! - `comedy backup <file>`: see [`backup`] (owned by the deploy issue).

pub mod backup;
pub mod reset_code;

use std::net::SocketAddr;
use std::path::Path;

use axum::serve::ListenerExt;

use crate::app::{self, AppState, Config};
use crate::core::db::{create_private_file, Db};

pub type CliResult = Result<(), Box<dyn std::error::Error>>;

/// Creates the data dir (0700), `secret.key` (0600, 32 random bytes) and opens the
/// database (0600), running migrations.
pub fn open_data(config: &Config) -> Result<Db, Box<dyn std::error::Error>> {
    create_private_dir(&config.data_dir)?;
    ensure_secret_key(&config.secret_key_path())?;
    Db::open(&config.db_path())
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
}

fn ensure_secret_key(path: &Path) -> std::io::Result<()> {
    create_private_file(path)?;
    if std::fs::metadata(path)?.len() == 0 {
        let mut key = [0u8; 32];
        rand::fill(&mut key);
        std::fs::write(path, key)?;
    }
    Ok(())
}

/// `comedy serve`: opens the data, runs startup hooks and serves until SIGINT/SIGTERM.
pub fn serve(config: Config) -> CliResult {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        let db = open_data(&config)?;
        let bind = config.bind.clone();
        let state = AppState::new(db, config);
        app::startup(&state);
        let listener = tokio::net::TcpListener::bind(&bind).await?;
        println!(
            "Comedy is Art listening on http://{bind}, public URL {}/",
            state.config.public_url
        );
        let optimize_db = state.db.clone();
        tokio::spawn(async move {
            // Once a day: let SQLite refresh planner statistics. The lock is held briefly.
            let day = std::time::Duration::from_secs(24 * 60 * 60);
            let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + day, day);
            loop {
                tick.tick().await;
                let _ = optimize_db.with(|conn| conn.execute_batch("PRAGMA optimize;"));
            }
        });
        let listener = listener.tap_io(|tcp| {
            let _ = tcp.set_nodelay(true);
        });
        axum::serve(
            listener,
            app::router(state).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(shutdown_signal())
        .await?;
        Ok(())
    })
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
}
