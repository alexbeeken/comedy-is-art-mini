//! Load check (issue #85): fills a database with about three years of heavy use
//! (`tests/fixtures/load.sql`) and reports response bytes and server time for each main
//! page. Ignored by default because it is slow in debug builds. Run it with
//!
//!   cargo test --release --test load -- --ignored --nocapture
//!
//! Set `COMEDY_LOAD_DB=/some/dir/comedy.db` to also write the filled database there
//! (for browsing it: `COMEDY_DATA_DIR=/some/dir cargo run`).

use std::time::{Duration, Instant};

use comedy_is_art::core::testing::TestApp;

const FIXTURE: &str = include_str!("fixtures/load.sql");

/// The pages measured, with the most expensive lists in the app.
const PAGES: &[&str] = &[
    "/",
    "/ideas",
    "/standup/board",
    "/sketch/board",
    "/inspiration/questions",
    "/standup/archive",
    "/sketch/archive",
    "/calendar",
    "/tape",
    "/standup/sets",
    "/sketch/shows",
    "/sketch/portfolio",
    "/sketch/guests",
    "/sketch/scripts/421/comments",
    "/api/timer",
    "/api/archive?kind=standup",
    "/api/sets",
];

/// Pages compared before and after paging on the small fixture (fewer rows than a page).
const SMALL_PAGES: &[&str] = &[
    "/",
    "/ideas",
    "/ideas?day=2026-11-02",
    "/standup/board",
    "/sketch/board",
    "/inspiration/questions",
    "/inspiration/questions/manage",
    "/standup/archive",
    "/sketch/archive",
    "/calendar",
    "/tape",
    "/tape/1",
    "/standup/sets",
    "/sketch/shows",
    "/sketch/portfolio",
    "/sketch/guests",
    "/sketch/scripts/4/comments",
    "/api/archive?kind=standup",
    "/api/archive?kind=sketch&q=Sketch",
    "/api/sets",
];

const SMALL: &str = include_str!("fixtures/small.sql");

/// A filled app (the fixture applied to a fresh, migrated database).
pub fn loaded() -> TestApp {
    let app = TestApp::new();
    app.db()
        .with(|conn| conn.execute_batch(FIXTURE))
        .expect("load fixture");
    // As at boot: the page counts the fixture rows do not carry yet (migration 350).
    comedy_is_art::features::scripts::startup(&app.state);
    app
}

/// Writes every page of the small fixture to `COMEDY_SNAPSHOT_DIR` for diffing.
#[tokio::test]
#[ignore]
async fn small_snapshot() {
    let Ok(dir) = std::env::var("COMEDY_SNAPSHOT_DIR") else {
        return;
    };
    let app = TestApp::new();
    app.db()
        .with(|conn| conn.execute_batch(SMALL))
        .expect("small fixture");
    comedy_is_art::features::scripts::startup(&app.state);
    let owner = app.owner();
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let day = format!("/calendar/day/{today}");
    for path in SMALL_PAGES.iter().copied().chain([day.as_str()]) {
        let res = owner.get(path).await;
        assert_eq!(res.status, 200, "{path}");
        let name = path.replace(['/', '?', '&', '='], "_");
        std::fs::write(format!("{dir}/{name}.html"), &res.body).expect("write");
    }
}

#[tokio::test]
#[ignore]
async fn load_report() {
    let app = loaded();
    if let Ok(path) = std::env::var("COMEDY_LOAD_DB") {
        let _ = std::fs::remove_file(&path);
        app.db()
            .with(|conn| conn.execute("VACUUM INTO ?1", [&path]))
            .expect("write the database");
        println!("wrote {path}");
    }
    let owner = app.owner();
    println!("| Page | Bytes | Server time (median of 5) |");
    println!("|---|---:|---:|");
    let mut worst = (0usize, Duration::ZERO);
    for path in PAGES {
        let mut times = Vec::new();
        let mut bytes = 0;
        for _ in 0..5 {
            let t = Instant::now();
            let res = owner.get(path).await;
            times.push(t.elapsed());
            assert_eq!(res.status, 200, "{path}");
            bytes = res.body.len();
        }
        times.sort();
        let median = times[2];
        worst = (worst.0.max(bytes), worst.1.max(median));
        println!(
            "| `{path}` | {bytes} | {:.1} ms |",
            median.as_secs_f64() * 1000.0
        );
    }
    println!(
        "largest page {} bytes, slowest {:.1} ms",
        worst.0,
        worst.1.as_secs_f64() * 1000.0
    );
}
