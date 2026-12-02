//! Notes hold 1,000 characters: handler limits and the schema CHECKs agree (migration 295).
use comedy_is_art::core::testing::TestApp;

#[tokio::test]
async fn schema_allows_1000_and_refuses_1001() {
    let app = TestApp::new();
    let s = app.add_script("A", "first", "INT. ROOM\n\nANNA\nHello.\n");
    app.db().with(|conn| {
        let ok = "x".repeat(1000);
        let long = "x".repeat(1001);
        conn.execute_batch(
            "INSERT INTO comment_sessions (id, guest_code_id, created_at) VALUES (900, NULL, 'a');",
        )
        .ok();
        let stmts = [
            "INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at) VALUES ('joke', 'joke', ?1, 1, '2026-12-02', 'a', 'a')",
            "INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at) VALUES ('observation', 'observation', ?1, 1, '2026-12-02', 'a', 'a')",
            "INSERT INTO answers (question_text, text, day, created_at) VALUES ('q', ?1, '2026-12-02', 'a')",
        ];
        for sql in stmts {
            assert_eq!(conn.execute(sql, [&ok]).unwrap(), 1, "{sql}");
            assert!(conn.execute(sql, [&long]).is_err(), "{sql}");
        }
        let sticky: i64 = conn
            .query_row("SELECT min(id) FROM stickies", [], |r| r.get(0))
            .unwrap();
        let v = "INSERT INTO sticky_versions (sticky_id, day, text, word_count, created_at) VALUES (?1, ?2, ?3, 1, 'a')";
        assert_eq!(conn.execute(v, rusqlite::params![sticky, "d1", ok]).unwrap(), 1);
        assert!(conn.execute(v, rusqlite::params![sticky, "d2", long]).is_err());
        // The other limits on those tables are untouched.
        let q = "INSERT INTO answers (question_text, text, day, created_at) VALUES (?1, 'a', '2026-12-02', 'a')";
        assert!(conn.execute(q, ["q".repeat(256)]).is_err());
        let sh = "UPDATE stickies SET shorthand = ?1 WHERE id = ?2";
        assert!(conn.execute(sh, rusqlite::params!["s".repeat(41), sticky]).is_err());
        let fk: i64 = conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 0);
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        let _ = s;
    });
}
