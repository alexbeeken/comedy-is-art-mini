//! Issue #88: calendar kinds are `writing` and `performing`. The API accepts only those, and
//! migration 320 converts rows saved under the old `practice` / `performance` values.

use std::path::Path;

use axum::http::{Method, StatusCode};
use comedy_is_art::core::db::{is_comment_only, Db};
use comedy_is_art::core::testing::TestApp;
use rusqlite::Connection;
use serde_json::json;

#[tokio::test]
async fn kind_accepts_writing_and_performing_only() {
    let app = TestApp::new();
    let o = app.owner();
    let post = |kind: &'static str| {
        let o = &o;
        async move {
            o.api(
                Method::POST,
                "/api/calendar/events",
                Some(json!({"day":"2026-01-05","kind":kind,"title":"x","focus":"none"})),
            )
            .await
        }
    };
    for kind in ["writing", "performing"] {
        let r = post(kind).await;
        assert_eq!(r.status, StatusCode::CREATED, "{kind}");
        assert_eq!(r.json()["kind"], kind);
    }
    for kind in ["practice", "performance", ""] {
        let r = post(kind).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{kind}");
        assert!(
            r.body.contains("Kind must be writing or performing."),
            "{}",
            r.body
        );
    }
    // A PATCH may not move an event to an old kind either.
    let id = post("writing").await.json()["id"].as_i64().unwrap();
    let url = format!("/api/calendar/events/{id}");
    let r = o
        .api(Method::PATCH, &url, Some(json!({"kind":"practice"})))
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = o
        .api(Method::PATCH, &url, Some(json!({"kind":"performing"})))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    // The schema itself refuses the old values.
    app.db().with(|c| {
        for k in ["practice", "performance"] {
            assert!(c
                .execute(
                    "INSERT INTO events (day, kind, title, focus, created_at, updated_at)
                     VALUES ('2026-01-05', ?1, 't', 'none', 'a', 'a')",
                    [k],
                )
                .is_err());
        }
    });
}

/// Applies every migration file named before `320` the way the runner does.
fn old_schema(path: &Path) {
    let mut conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    conn.execute_batch(
        "CREATE TABLE schema_migrations (name TEXT PRIMARY KEY, applied_at TEXT NOT NULL) STRICT;",
    )
    .unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".sql") && n.as_str() < "320")
        .collect();
    names.sort();
    for name in names {
        let sql = std::fs::read_to_string(dir.join(&name)).unwrap();
        if is_comment_only(&sql) {
            continue;
        }
        let tx = conn.transaction().unwrap();
        tx.execute_batch(&sql).unwrap();
        tx.execute(
            "INSERT INTO schema_migrations (name, applied_at) VALUES (?1, '2026-11-01T00:00:00Z')",
            [&name],
        )
        .unwrap();
        tx.commit().unwrap();
    }
}

/// Every column of every event, in id order.
fn rows(c: &Connection) -> Vec<Vec<String>> {
    let mut st = c
        .prepare(
            "SELECT id, day, kind, title, ifnull(minutes, 'NULL'), focus, notes, planned,
                    ifnull(start_time, 'NULL'), created_at, updated_at
             FROM events ORDER BY id",
        )
        .unwrap();
    st.query_map([], |r| {
        (0..11)
            .map(|i| {
                r.get::<_, rusqlite::types::Value>(i)
                    .map(|v| format!("{v:?}"))
            })
            .collect()
    })
    .unwrap()
    .map(|r| r.unwrap())
    .collect()
}

#[test]
#[allow(clippy::type_complexity)]
fn old_kinds_convert_and_nothing_else_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("comedy.db");
    old_schema(&path);
    let before = {
        let c = Connection::open(&path).unwrap();
        let ins = "INSERT INTO events (id, day, kind, title, minutes, focus, notes, planned, start_time, created_at, updated_at)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, '2026-10-01T00:00:00Z', '2026-10-02T00:00:00Z')";
        let data: [(
            i64,
            &str,
            &str,
            &str,
            Option<i64>,
            &str,
            &str,
            i64,
            Option<&str>,
        ); 5] = [
            (
                1,
                "2026-10-01",
                "practice",
                "Tight five",
                Some(45),
                "standup",
                "notes a",
                0,
                Some("19:00"),
            ),
            (
                2,
                "2026-10-02",
                "performance",
                "Open mic",
                None,
                "standup",
                "",
                0,
                Some("20:30"),
            ),
            (
                3,
                "2026-12-20",
                "practice",
                "Planned jam",
                Some(60),
                "improv",
                "bring pen",
                1,
                None,
            ),
            (
                4,
                "2026-12-21",
                "performance",
                "Showcase",
                Some(15),
                "none",
                "x",
                1,
                Some("21:00"),
            ),
            (
                5,
                "2026-10-03",
                "practice",
                "Sketch pass",
                Some(30),
                "sketch",
                "",
                0,
                None,
            ),
        ];
        for (id, day, kind, title, minutes, focus, notes, planned, start) in data {
            c.execute(
                ins,
                rusqlite::params![id, day, kind, title, minutes, focus, notes, planned, start],
            )
            .unwrap();
        }
        rows(&c)
    };
    assert_eq!(before.len(), 5);

    let db = Db::open(&path).unwrap();
    db.with(|c| {
        let after = rows(c);
        assert_eq!(after.len(), before.len());
        for (b, a) in before.iter().zip(&after) {
            let mut expect = b.clone();
            expect[2] = match b[2].as_str() {
                "Text(\"practice\")" => "Text(\"writing\")".into(),
                "Text(\"performance\")" => "Text(\"performing\")".into(),
                other => panic!("{other}"),
            };
            assert_eq!(*a, expect);
        }
        let n = |k: &str| -> i64 {
            c.query_row("SELECT count(*) FROM events WHERE kind = ?1", [k], |r| {
                r.get(0)
            })
            .unwrap()
        };
        assert_eq!(
            (n("writing"), n("performing"), n("practice"), n("performance")),
            (3, 2, 0, 0)
        );
        // The CHECK now speaks the new values only.
        let ins = "INSERT INTO events (day, kind, title, focus, created_at, updated_at) VALUES ('2026-01-01', ?1, 't', 'none', 'a', 'a')";
        assert!(c.execute(ins, ["writing"]).is_ok());
        assert!(c.execute(ins, ["performing"]).is_ok());
        assert!(c.execute(ins, ["practice"]).is_err());
        assert!(c.execute(ins, ["performance"]).is_err());
        let fk: i64 = c
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(fk, 0);
        let integrity: String = c
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        let applied: i64 = c
            .query_row(
                "SELECT count(*) FROM schema_migrations WHERE name = '320_event_kinds.sql'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(applied, 1);
    });
    drop(db);
    // Re-opening is a no-op (5 migrated rows plus the 2 inserted above).
    let db = Db::open(&path).unwrap();
    db.with(|c| assert_eq!(rows(c).len(), 7));
}

#[test]
fn an_empty_old_database_migrates_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("comedy.db");
    old_schema(&path);
    let db = Db::open(&path).unwrap();
    db.with(|c| {
        let n: i64 = c
            .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    });
}
