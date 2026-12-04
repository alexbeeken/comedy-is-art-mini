//! Server tuning (issue #105): SQLite pragmas on a file database, and archive day counts
//! staying true now that they come from one grouped query.

use axum::http::Method;
use comedy_is_art::core::db::Db;
use comedy_is_art::core::testing::TestApp;
use serde_json::Value;

#[test]
fn file_database_gets_the_tuning_pragmas() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("comedy.db")).unwrap();
    db.with(|c| {
        let n = |p: &str| {
            c.query_row(&format!("PRAGMA {p}"), [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        let journal: String = c
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal, "wal");
        assert_eq!(n("wal_autocheckpoint"), 250);
        assert_eq!(n("journal_size_limit"), 8 * 1024 * 1024);
        assert_eq!(n("temp_store"), 2); // MEMORY
        assert_eq!(n("synchronous"), 1); // NORMAL
        assert_eq!(n("foreign_keys"), 1);
    });
}

#[test]
fn in_memory_database_still_opens() {
    Db::open_in_memory().unwrap();
}

fn sticky(app: &TestApp, text: &str, at: &str) {
    app.db().with(|c| {
        c.execute(
            "INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at, archived_at)
             VALUES ('joke', 'joke', ?1, 1, '2026-01-01', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', ?2)",
            (text, at),
        )
        .unwrap();
    });
}

#[tokio::test]
async fn archive_day_counts_are_true_with_and_without_a_search() {
    let app = TestApp::new();
    for (text, at) in [
        ("fish one", "2026-03-01T12:00:00Z"),
        ("fish two", "2026-03-01T13:00:00Z"),
        ("bird", "2026-03-01T14:00:00Z"),
        ("fish three", "2026-03-05T12:00:00Z"),
        ("bird two", "2026-03-09T12:00:00Z"),
    ] {
        sticky(&app, text, at);
    }
    let o = app.owner();
    let counts = |v: &Value| -> Vec<i64> {
        v["groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["count"].as_i64().unwrap())
            .collect()
    };
    let get = |path: &'static str| {
        let o = &o;
        async move {
            let r = o.api(Method::GET, path, None).await;
            assert_eq!(r.status, 200, "{path}");
            r.json()
        }
    };
    assert_eq!(counts(&get("/api/archive").await), [1, 1, 3]);
    assert_eq!(counts(&get("/api/archive?q=fish").await), [1, 2]);
    assert_eq!(counts(&get("/api/archive?q=zzz").await), Vec::<i64>::new());
}
