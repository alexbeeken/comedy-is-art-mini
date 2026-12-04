//! The sketch board (issue #80): Ideas, Legs, Drafts hell, Ready. One card per idea for
//! its whole life; it is a note in Ideas and a script from Legs on.
//!
//! Rules covered here: only an explicit move changes a column; one column at a time;
//! Ideas -> Legs splits the note into title and text and Legs -> Ideas joins them back
//! (a round trip is exact); dormant versions, comments, cues, shares, show places and edit
//! days survive a trip to Ideas; Ready -> Drafts hell keeps the show and guests keep the
//! last Ready text; the badge counts distinct edit days; archive and restore from every
//! column; guests reach none of it.

use axum::http::{Method, StatusCode};
use comedy_is_art::core::auth::{GuestCtx, GuestKind};
use comedy_is_art::core::testing::{Client, TestApp};
use serde_json::{json, Value};

fn scalar<T: rusqlite::types::FromSql>(app: &TestApp, sql: &str, id: i64) -> T {
    app.db()
        .with(|c| c.query_row(sql, [id], |r| r.get(0)).unwrap())
}

fn col(app: &TestApp, id: i64) -> String {
    scalar(app, "SELECT col FROM scripts WHERE id = ?1", id)
}

fn title_body(app: &TestApp, id: i64) -> (String, String) {
    app.db().with(|c| {
        c.query_row("SELECT title, body FROM scripts WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap()
    })
}

async fn mv_to(c: &Client, id: i64, to: &str, before: Option<i64>) -> (StatusCode, Value) {
    let r = c
        .api(
            Method::POST,
            &format!("/api/scripts/{id}/move"),
            Some(json!({ "col": to, "before_id": before })),
        )
        .await;
    let v = if r.body.is_empty() {
        Value::Null
    } else {
        r.json()
    };
    (r.status, v)
}

async fn mv(app: &TestApp, id: i64, to: &str) -> StatusCode {
    mv_to(&app.owner(), id, to, None).await.0
}

async fn new_note(app: &TestApp, text: &str) -> i64 {
    let r = app
        .owner()
        .api(
            Method::POST,
            "/api/sketch/notes",
            Some(json!({ "text": text })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()["id"].as_i64().unwrap()
}

async fn version(app: &TestApp, id: i64) -> i64 {
    scalar(app, "SELECT version FROM scripts WHERE id = ?1", id)
}

async fn save_note(app: &TestApp, id: i64, text: &str, base: i64) -> (StatusCode, Value) {
    let r = app
        .owner()
        .api(
            Method::PUT,
            &format!("/api/sketch/notes/{id}"),
            Some(json!({ "text": text, "base_version": base })),
        )
        .await;
    (r.status, r.json())
}

async fn save_script(app: &TestApp, id: i64, title: Option<&str>, body: &str) -> Value {
    let base = version(app, id).await;
    let mut req = json!({ "body": body, "base_version": base });
    if let Some(t) = title {
        req["title"] = json!(t);
    }
    let r = app
        .owner()
        .api(Method::PUT, &format!("/api/scripts/{id}"), Some(req))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()
}

// ------------------------------------------------------------------ board

#[tokio::test]
async fn board_has_four_columns_in_order() {
    let app = TestApp::new();
    let n = app.add_note("An idea\nwith more text below it");
    let a = app.add_script("Alpha", "first", "");
    let b = app.add_script("Bravo", "first", "");
    app.add_script("Charlie", "middle", "");
    app.add_script("Delta", "final", "");
    let r = app.owner().get("/sketch/board").await;
    assert_eq!(r.status, 200);
    let body = &r.body;
    let at = |s: &str| body.find(s).unwrap_or_else(|| panic!("missing {s}"));
    assert!(at(">Ideas <") < at(">Legs <"));
    assert!(at(">Legs <") < at(">Drafts hell <"));
    assert!(at(">Drafts hell <") < at(">Ready <"));
    // a note shows its first line as the title and a short excerpt
    assert!(body.contains(">An idea</span>"));
    assert!(body.contains("with more text below it"));
    assert!(body.contains(&format!("data-id=\"{n}\" data-col=\"ideas\"")));
    assert!(at("An idea") < at("Alpha") && at("Alpha") < at("Bravo"));
    assert!(at("Bravo") < at("Charlie") && at("Charlie") < at("Delta"));
    assert!(body.contains("Memorize"));
    // one add box, one line
    assert!(body.contains("id=\"note-new\"") && body.contains("data-max=\"100000\""));
    // explicit positions beat insertion order
    app.db().with(|c| {
        c.execute("UPDATE scripts SET position = -5 WHERE id = ?1", [b])
            .unwrap()
    });
    let r = app.owner().get("/sketch/board").await;
    assert!(r.body.find("Bravo").unwrap() < r.body.find("Alpha").unwrap());
    let _ = a;
}

#[tokio::test]
async fn old_boards_redirect_to_the_board() {
    let app = TestApp::new();
    for p in ["/sketch/pitches", "/sketch/scripts"] {
        assert!(
            app.owner().get(p).await.redirects_to("/sketch/board"),
            "{p}"
        );
    }
    // the separate "new script" and "start first draft" steps are gone
    let r = app
        .owner()
        .api(Method::POST, "/api/scripts", Some(json!({ "title": "x" })))
        .await;
    assert!(!r.status.is_success());
    let nav = app.owner().get("/sketch/board").await.body;
    for (href, label) in [
        ("/sketch/board", "Board"),
        ("/sketch/shows", "Shows"),
        ("/sketch/portfolio", "Portfolio"),
        ("/sketch/guests", "Guest codes"),
        ("/sketch/archive", "Archive"),
    ] {
        assert!(nav.contains(&format!("href=\"{href}\"")), "{label}");
    }
    assert!(!nav.contains("href=\"/sketch/pitches\"") && !nav.contains("href=\"/sketch/scripts\""));
}

// ------------------------------------------------------------------ notes

#[tokio::test]
async fn notes_are_created_and_saved_verbatim_up_to_the_limit() {
    let app = TestApp::new();
    let c = app.owner();
    for (text, want) in [
        ("", 422),
        ("   ", 422),
        (&*"x".repeat(100_001), 422),
        (&*"x".repeat(100_000), 200),
    ] {
        let r = c
            .api(
                Method::POST,
                "/api/sketch/notes",
                Some(json!({ "text": text })),
            )
            .await;
        assert_eq!(r.status, want, "len {}", text.len());
    }
    let id = new_note(&app, "  Quick idea  ").await;
    assert_eq!(title_body(&app, id), (String::new(), "Quick idea".into()));
    assert_eq!(col(&app, id), "ideas");
    // new notes go to the top of Ideas
    let first: i64 = app.db().with(|c| {
        c.query_row(
            "SELECT id FROM scripts WHERE col = 'ideas' ORDER BY position, id LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(first, id);

    // multi-line text is kept exactly, and each save bumps the version
    let text = "Quick idea\n\n  indented line\nlast line\n";
    let (s, v) = save_note(&app, id, text, 1).await;
    assert_eq!(s, 200);
    assert_eq!(v["version"], 2);
    assert_eq!(title_body(&app, id).1, text);
    // a stale tab, a too long note
    let (s, v) = save_note(&app, id, "other", 1).await;
    assert_eq!(s, 409);
    assert!(v["error"].as_str().unwrap().contains("another tab"));
    let (s, _) = save_note(&app, id, &"y".repeat(100_001), 2).await;
    assert_eq!(s, 422);
    // the modal: a big textarea with the text, Save, the limit
    let m = c.get(&format!("/sketch/notes/{id}/modal")).await;
    assert_eq!(m.status, 200);
    assert!(m.body.contains("<textarea") && m.body.contains("indented line"));
    assert!(m.body.contains("data-max=\"100000\"") && !m.body.contains("data-note-save"));
    // a script is not a note: no note modal, no note save; a note has no script editor
    let s_id = app.add_script("A script", "first", "");
    assert_eq!(
        c.get(&format!("/sketch/notes/{s_id}/modal")).await.status,
        404
    );
    assert_eq!(save_note(&app, s_id, "x", 1).await.0, 409);
    for p in [
        format!("/sketch/scripts/{id}/modal"),
        format!("/sketch/scripts/{id}/print"),
        format!("/sketch/scripts/{id}/export.fountain"),
        format!("/sketch/scripts/{id}/comments"),
        format!("/sketch/scripts/{id}/memorize"),
    ] {
        assert_eq!(c.get(&p).await.status, 404, "{p}");
    }
    let r = c
        .api(
            Method::PUT,
            &format!("/api/scripts/{id}"),
            Some(json!({ "body": "x", "base_version": 2 })),
        )
        .await;
    assert_eq!(r.status, 404);
}

// ------------------------------------------------------------------ moving

#[tokio::test]
async fn cards_move_one_column_at_a_time() {
    let app = TestApp::new();
    let note = app.add_note("Idea");
    let legs = app.add_script("L", "first", "");
    let drafts = app.add_script("D", "middle", "");
    let ready = app.add_script("R", "final", "");
    for (id, to) in [
        (note, "drafts"),
        (note, "ready"),
        (legs, "ready"),
        (drafts, "ideas"),
        (ready, "legs"),
        (ready, "ideas"),
    ] {
        let before = col(&app, id);
        let (s, v) = mv_to(&app.owner(), id, to, None).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{before} -> {to}");
        assert!(v["error"]
            .as_str()
            .unwrap()
            .contains("one column at a time"));
        assert_eq!(col(&app, id), before, "a refused move changes nothing");
    }
    assert_eq!(mv(&app, legs, "nowhere").await, 422);
    assert_eq!(mv(&app, 9999, "legs").await, 404);
    // neighbours either way are fine, and reordering within a column too
    assert_eq!(mv(&app, legs, "drafts").await, 200);
    assert_eq!(mv(&app, legs, "ready").await, 200);
    assert_eq!(mv(&app, legs, "drafts").await, 200);
    assert_eq!(mv(&app, legs, "legs").await, 200);
    assert_eq!(mv(&app, legs, "legs").await, 200);
    let (s, _) = mv_to(&app.owner(), ready, "ready", Some(ready)).await;
    assert_eq!(s, 200);
}

#[tokio::test]
async fn move_honours_before_id() {
    let app = TestApp::new();
    let a = app.add_script("A", "first", "");
    let b = app.add_script("B", "first", "");
    let c = app.add_script("C", "middle", "");
    let (s, _) = mv_to(&app.owner(), c, "legs", Some(a)).await;
    assert_eq!(s, 200);
    let order: Vec<i64> = app.db().with(|conn| {
        let mut st = conn
            .prepare("SELECT id FROM scripts WHERE col = 'legs' ORDER BY position, id")
            .unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    });
    assert_eq!(order, vec![c, a, b]);
}

#[tokio::test]
async fn a_note_becomes_a_script_and_back_exactly() {
    let app = TestApp::new();
    let note =
        "Gym for ghosts\nINT. GYM - NIGHT\n\nA GHOST lifts nothing.\n\nGHOST\nFeel the burn.\n";
    let id = new_note(&app, "Gym for ghosts").await;
    save_note(&app, id, note, 1).await;
    let v0 = version(&app, id).await;
    // Ideas -> Legs: title = first line, text = the rest
    assert_eq!(mv(&app, id, "legs").await, 200);
    assert_eq!(col(&app, id), "legs");
    let (t1, b1) = title_body(&app, id);
    assert_eq!(t1, "Gym for ghosts");
    assert_eq!(
        b1,
        "INT. GYM - NIGHT\n\nA GHOST lifts nothing.\n\nGHOST\nFeel the burn.\n"
    );
    // the card is a script now: editor, comments, sharing
    let c = app.owner();
    assert_eq!(
        c.get(&format!("/sketch/scripts/{id}/modal")).await.status,
        200
    );
    // Legs -> Ideas: note = title + newline + text
    assert_eq!(mv(&app, id, "ideas").await, 200);
    assert_eq!(title_body(&app, id), (String::new(), note.to_string()));
    // and forward again: identical title and text, version untouched by moves
    assert_eq!(mv(&app, id, "legs").await, 200);
    assert_eq!(title_body(&app, id), (t1.clone(), b1.clone()));
    assert_eq!(version(&app, id).await, v0);

    // rename in the script modal, edit, and the round trip carries both
    save_script(&app, id, Some("Ghost gym"), "INT. GYM\n\nNew text.").await;
    assert_eq!(mv(&app, id, "ideas").await, 200);
    assert_eq!(title_body(&app, id).1, "Ghost gym\nINT. GYM\n\nNew text.");
    assert_eq!(mv(&app, id, "legs").await, 200);
    assert_eq!(
        title_body(&app, id),
        ("Ghost gym".into(), "INT. GYM\n\nNew text.".into())
    );

    // a one-line note: empty script text; back it gets the newline (title + "\n" + "")
    let one = new_note(&app, "Single line").await;
    assert_eq!(mv(&app, one, "legs").await, 200);
    assert_eq!(title_body(&app, one), ("Single line".into(), String::new()));
    assert_eq!(mv(&app, one, "ideas").await, 200);
    assert_eq!(title_body(&app, one).1, "Single line\n");
    assert_eq!(mv(&app, one, "legs").await, 200);
    assert_eq!(title_body(&app, one), ("Single line".into(), String::new()));

    // a first line cannot be blank or longer than a title
    let blank = new_note(&app, "x").await;
    save_note(&app, blank, "\nbody", 1).await;
    assert_eq!(mv(&app, blank, "legs").await, 422);
    let long = new_note(&app, &"t".repeat(256)).await;
    assert_eq!(mv(&app, long, "legs").await, 422);
    assert_eq!(col(&app, long), "ideas");
    // title + newline + text must fit in a note
    let big = app.add_script("Big", "first", &"b".repeat(100_000));
    assert_eq!(mv(&app, big, "ideas").await, 422);
    assert_eq!(col(&app, big), "legs");
}

// ------------------------------------------------------------------ dormant data

/// Creates a cowriter code for `script` through the API (it snapshots the script) and
/// returns a client signed in with it.
async fn cowriter(app: &TestApp, script: i64) -> (Client, i64) {
    let r = app
        .owner()
        .api(
            Method::POST,
            "/api/guests",
            Some(json!({ "kind": "cowriter", "script_ids": [script] })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let code_id = r.json()["id"].as_i64().unwrap();
    (
        app.guest_client(GuestCtx {
            code_id,
            kind: GuestKind::Cowriter,
        }),
        code_id,
    )
}

#[tokio::test]
async fn dormant_data_survives_a_trip_to_ideas() {
    let app = TestApp::new();
    let id = new_note(&app, "Bake off").await;
    assert_eq!(mv(&app, id, "legs").await, 200);
    let body = "INT. TENT\n\nMARY\nSoggy bottom.\n\n[[CUE: oven timer]]\n";
    save_script(&app, id, None, body).await;
    let show = app.add_show("Spring", &[id]);
    let (cw, code_id) = cowriter(&app, id).await;
    let r = cw
        .api(
            Method::POST,
            "/api/g/comments",
            Some(json!({ "author": "Sam", "comments": [{ "script_id": id,
              "quote": "Soggy", "start_offset": 0, "end_offset": 5, "text": "funny" }] })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let snapshot = |app: &TestApp| -> i64 {
        scalar(
            app,
            "SELECT count(*) FROM script_snapshots WHERE script_id = ?1",
            id,
        )
    };
    let before = (
        version(&app, id).await,
        snapshot(&app),
        scalar::<i64>(
            &app,
            "SELECT count(*) FROM script_days WHERE script_id = ?1",
            id,
        ),
    );

    // to Ideas: a note; the cowriter sees it as unavailable, nobody can open it as a script
    assert_eq!(mv(&app, id, "ideas").await, 200);
    assert_eq!(cw.get(&format!("/g/scripts/{id}")).await.status, 404);
    assert_eq!(
        cw.get(&format!("/g/scripts/{id}/comment")).await.status,
        404
    );
    let home = cw.get("/g").await.body;
    assert!(home.contains("Unavailable for now") && home.contains("Bake off"));
    assert!(!home.contains(&format!("href=\"/g/scripts/{id}\"")));
    let r = cw
        .api(
            Method::POST,
            "/api/g/comments",
            Some(json!({ "comments": [{ "script_id": id, "quote": "Soggy",
              "start_offset": 0, "end_offset": 5, "text": "again" }] })),
        )
        .await;
    assert!(!r.status.is_success());
    let o = app.owner();
    assert!(!o.get("/sketch/shows").await.body.contains("Bake off"));
    assert!(!o
        .get("/sketch/guests")
        .await
        .body
        .contains("> Bake off</label>"));
    // shares, comments, show place, snapshots and edit days are all still stored
    for (sql, n) in [
        ("SELECT count(*) FROM comments WHERE script_id = ?1", 1),
        (
            "SELECT count(*) FROM guest_code_scripts WHERE script_id = ?1",
            1,
        ),
        (
            "SELECT count(*) FROM guest_code_snapshots WHERE script_id = ?1",
            1,
        ),
        ("SELECT count(*) FROM show_scripts WHERE script_id = ?1", 1),
    ] {
        assert_eq!(scalar::<i64>(&app, sql, id), n, "{sql}");
    }
    // the cue is in the note's text
    assert!(title_body(&app, id).1.contains("[[CUE: oven timer]]"));

    // back to Legs: everything is there again, unchanged
    assert_eq!(mv(&app, id, "legs").await, 200);
    let after = (
        version(&app, id).await,
        snapshot(&app),
        scalar::<i64>(
            &app,
            "SELECT count(*) FROM script_days WHERE script_id = ?1",
            id,
        ),
    );
    assert_eq!(before, after);
    assert_eq!(title_body(&app, id), ("Bake off".into(), body.to_string()));
    assert_eq!(cw.get(&format!("/g/scripts/{id}")).await.status, 200);
    assert_eq!(
        cw.get(&format!("/g/scripts/{id}/comment")).await.status,
        200
    );
    let comments = o.get(&format!("/sketch/scripts/{id}/comments")).await;
    assert_eq!(comments.status, 200);
    assert!(comments.body.contains("funny") && comments.body.contains("Sam"));
    // the comment's version is still the live one: nothing "changed since"
    assert!(!comments
        .body
        .contains("Your script has changed since this version"));
    assert!(o.get("/sketch/shows").await.body.contains("Bake off"));
    assert!(o
        .get(&format!("/sketch/shows/{show}/tech"))
        .await
        .body
        .contains("Soggy bottom"));
    let _ = code_id;
}

// ------------------------------------------------------------------ Ready and shows

const SKETCH: &str = "INT. COURT - DAY\n\nMAUD\nThe harvest is down.\n\nKING\nWho dares?\n";

#[tokio::test]
async fn ready_back_to_drafts_hell_keeps_the_show_and_guests_keep_the_ready_text() {
    let app = TestApp::new();
    let id = new_note(&app, &format!("Court\n{SKETCH}")).await;
    for to in ["legs", "drafts", "ready"] {
        assert_eq!(mv(&app, id, to).await, 200, "{to}");
    }
    let finalized: Option<String> =
        scalar(&app, "SELECT finalized_day FROM scripts WHERE id = ?1", id);
    assert!(finalized.is_some());
    let show = app.add_show("Gala", &[id]);
    let tech = app.guest(GuestKind::Tech, Some(show), &[]);
    let cast = app.guest(GuestKind::Cast, Some(show), &[]);
    let ready_version = version(&app, id).await;
    assert!(tech
        .get(&format!("/g/scripts/{id}"))
        .await
        .body
        .contains("The harvest is down."));

    // back to Drafts hell, then edit and rename
    assert_eq!(mv(&app, id, "drafts").await, 200);
    let finalized: Option<String> =
        scalar(&app, "SELECT finalized_day FROM scripts WHERE id = ?1", id);
    assert!(finalized.is_none());
    save_script(
        &app,
        id,
        Some("Court (new)"),
        "INT. COURT - DAY\n\nMAUD\nA brand new line.\n",
    )
    .await;

    // the owner sees it in the show, flagged
    let o = app.owner();
    let shows = o.get("/sketch/shows").await.body;
    assert!(shows.contains("Court (new)") && shows.contains("not ready"));
    assert!(shows.contains("Drafts hell"));
    let owner_tech = o.get(&format!("/sketch/shows/{show}/tech")).await.body;
    assert!(owner_tech.contains("A brand new line.") && owner_tech.contains("not ready"));

    // guests keep the last Ready version: read view, tech view, versions poll, memorizer
    let page = tech.get(&format!("/g/scripts/{id}")).await;
    assert_eq!(page.status, 200);
    assert!(page.body.contains("The harvest is down.") && !page.body.contains("A brand new line."));
    assert!(page.body.contains("Court") && !page.body.contains("Court (new)"));
    assert!(tech.get("/g").await.body.contains("Court"));
    let tv = tech.get(&format!("/g/shows/{show}/tech")).await.body;
    assert!(tv.contains("The harvest is down.") && !tv.contains("A brand new line."));
    assert!(!tv.contains("not ready"));
    let versions = tech
        .api(Method::GET, &format!("/api/shows/{show}/versions"), None)
        .await
        .json();
    assert_eq!(versions[id.to_string()], ready_version);
    let lines = cast
        .api(Method::GET, &format!("/api/memorizer/{id}/lines"), None)
        .await;
    assert_eq!(lines.status, 200);
    assert!(lines.body.contains("The harvest is down."));
    // the owner cannot memorize or portfolio it while it is not Ready
    assert_eq!(
        o.api(Method::GET, &format!("/api/memorizer/{id}/lines"), None)
            .await
            .status,
        409
    );
    let r = o
        .api(
            Method::POST,
            &format!("/api/scripts/{id}/portfolio"),
            Some(json!({ "on": true })),
        )
        .await;
    assert_eq!(r.status, 409);

    // Ready again: guests see the live text, the kept copy is gone
    assert_eq!(mv(&app, id, "ready").await, 200);
    let page = tech.get(&format!("/g/scripts/{id}")).await.body;
    assert!(page.contains("A brand new line.") && page.contains("Court (new)"));
    let kept: Option<i64> = scalar(
        &app,
        "SELECT ready_snapshot_id FROM scripts WHERE id = ?1",
        id,
    );
    assert!(kept.is_none());
    assert_eq!(
        scalar::<i64>(
            &app,
            "SELECT count(*) FROM script_snapshots WHERE script_id = ?1",
            id
        ),
        0
    );
    // a script that was never Ready stays hidden from tech and cast guests
    let never = app.add_script("Never ready", "middle", SKETCH);
    let show2 = app.add_show("Other", &[never]);
    let t2 = app.guest(GuestKind::Tech, Some(show2), &[]);
    assert_eq!(t2.get(&format!("/g/scripts/{never}")).await.status, 404);
}

#[tokio::test]
async fn notes_cannot_join_shows_or_be_shared() {
    let app = TestApp::new();
    let n = app.add_note("Just an idea");
    let show = app.add_show("S", &[]);
    let o = app.owner();
    let r = o
        .api(
            Method::POST,
            &format!("/api/shows/{show}/scripts"),
            Some(json!({ "script_id": n })),
        )
        .await;
    assert_eq!(r.status, 422);
    let r = o
        .api(
            Method::POST,
            "/api/guests",
            Some(json!({ "kind": "cowriter", "script_ids": [n] })),
        )
        .await;
    assert_eq!(r.status, 422);
    assert!(!o.get("/sketch/shows").await.body.contains("Just an idea"));
}

// ------------------------------------------------------------------ nothing moves by itself

#[tokio::test]
async fn only_a_move_changes_a_column() {
    let app = TestApp::new();
    let note = app.add_note("N");
    let legs = app.add_script("L", "first", "");
    let drafts = app.add_script("D", "middle", "");
    let ready = app.add_script("R", "final", "");
    let o = app.owner();
    // saves, renames, portfolio, archive and restore leave every column alone
    save_note(&app, note, "N\nmore", 1).await;
    for id in [legs, drafts, ready] {
        save_script(&app, id, Some("Renamed"), "INT. X\n\nText.").await;
    }
    o.api(
        Method::POST,
        &format!("/api/scripts/{ready}/portfolio"),
        Some(json!({ "on": true })),
    )
    .await;
    for id in [note, legs, drafts, ready] {
        assert_eq!(
            o.api(Method::POST, &format!("/api/scripts/{id}/archive"), None)
                .await
                .status,
            200
        );
        assert_eq!(
            o.api(
                Method::POST,
                &format!("/api/archive/script/{id}/restore"),
                None
            )
            .await
            .status,
            200
        );
    }
    let cols: Vec<String> = [note, legs, drafts, ready]
        .iter()
        .map(|id| col(&app, *id))
        .collect();
    assert_eq!(cols, ["ideas", "legs", "drafts", "ready"]);
}

#[tokio::test]
async fn moves_record_what_happened() {
    let app = TestApp::new();
    let id = new_note(&app, "Ledger").await;
    let logged = |app: &TestApp, kind: &str| -> i64 {
        app.db().with(|c| {
            c.query_row(
                "SELECT count(*) FROM activity WHERE kind = ?1 AND ref_id = ?2",
                (kind, id),
                |r| r.get(0),
            )
            .unwrap()
        })
    };
    assert_eq!(logged(&app, "pitch_added"), 1);
    assert_eq!(mv(&app, id, "legs").await, 200);
    assert_eq!(logged(&app, "script_started"), 1);
    assert_eq!(mv(&app, id, "drafts").await, 200);
    assert_eq!(mv(&app, id, "ready").await, 200);
    assert_eq!(logged(&app, "script_finalized"), 1);
    let o = app.owner();
    o.api(
        Method::POST,
        &format!("/api/scripts/{id}/portfolio"),
        Some(json!({ "on": true })),
    )
    .await;
    assert_eq!(
        scalar::<i64>(&app, "SELECT in_portfolio FROM scripts WHERE id = ?1", id),
        1
    );
    // leaving Ready takes it out of the portfolio, as finalizing did
    assert_eq!(mv(&app, id, "drafts").await, 200);
    assert_eq!(
        scalar::<i64>(&app, "SELECT in_portfolio FROM scripts WHERE id = ?1", id),
        0
    );
}

// ------------------------------------------------------------------ badge

#[tokio::test]
async fn badge_counts_distinct_edit_days_over_the_whole_life() {
    let app = TestApp::new();
    let id = new_note(&app, "Badge").await;
    // note edits are not script edits
    save_note(&app, id, "Badge\nmore", 1).await;
    assert_eq!(mv(&app, id, "legs").await, 200);
    let card = |app: &TestApp| {
        let app = app.owner();
        async move { app.get(&format!("/api/scripts/{id}/card")).await.body }
    };
    assert!(card(&app).await.contains(">0 days<"));
    // two edits on one day count once
    save_script(&app, id, None, "one").await;
    save_script(&app, id, None, "two").await;
    assert!(card(&app).await.contains(">1 day<"));
    // earlier days (from any column) add up; moving columns does not reset it
    app.db().with(|c| {
        for d in ["2026-01-01", "2026-01-02", "2026-02-10"] {
            c.execute(
                "INSERT INTO script_days (script_id, day) VALUES (?1, ?2)",
                (id, d),
            )
            .unwrap();
        }
    });
    for to in ["drafts", "ready"] {
        assert_eq!(mv(&app, id, to).await, 200);
    }
    save_script(&app, id, None, "three").await;
    let c = card(&app).await;
    assert!(c.contains(">4 days<"), "{c}");
    assert!(c.contains("Script text edited on 4 days"));
}

// ------------------------------------------------------------------ archive

#[tokio::test]
async fn archive_and_restore_from_every_column() {
    let app = TestApp::new();
    let ids = [
        app.add_note("Archived idea"),
        app.add_script("Archived legs", "first", ""),
        app.add_script("Archived drafts", "middle", ""),
        app.add_script("Archived ready", "final", ""),
    ];
    let o = app.owner();
    for id in ids {
        let r = o
            .api(Method::POST, &format!("/api/scripts/{id}/archive"), None)
            .await;
        assert_eq!(r.status, 200);
    }
    let board = o.get("/sketch/board").await.body;
    assert!(!board.contains("Archived"));
    let list = o
        .api(Method::GET, "/api/archive?kind=sketch", None)
        .await
        .body;
    for place in ["Ideas", "Legs", "Drafts hell", "Ready"] {
        assert!(list.contains(&format!("\"place\":\"{place}\"")), "{place}");
    }
    // archived cards cannot be moved
    assert_eq!(mv(&app, ids[1], "drafts").await, 404);
    for id in ids {
        let r = o
            .api(
                Method::POST,
                &format!("/api/archive/script/{id}/restore"),
                None,
            )
            .await;
        assert_eq!(r.status, 200);
    }
    let board = o.get("/sketch/board").await.body;
    for (id, c) in ids.iter().zip(["ideas", "legs", "drafts", "ready"]) {
        assert!(
            board.contains(&format!("data-id=\"{id}\" data-col=\"{c}\"")),
            "{id} back in {c}"
        );
    }
}

// ------------------------------------------------------------------ auth

#[tokio::test]
async fn routes_reject_anon_and_guests() {
    let app = TestApp::new();
    let id = app.add_script("Secret", "final", "");
    let note = app.add_note("Secret idea");
    for page in [
        "/sketch/board".to_string(),
        format!("/sketch/notes/{note}/modal"),
    ] {
        assert!(app.anon().get(&page).await.is_denied(), "{page}");
        for kind in [GuestKind::Cowriter, GuestKind::Tech, GuestKind::Cast] {
            let guest = app.guest(kind, None, &[id]);
            assert!(guest.get(&page).await.is_denied(), "{page}");
        }
    }
    let guest = app.guest(GuestKind::Cowriter, None, &[id]);
    let api = [
        (
            Method::POST,
            "/api/sketch/notes".to_string(),
            Some(json!({"text": "t"})),
        ),
        (
            Method::PUT,
            format!("/api/sketch/notes/{note}"),
            Some(json!({"text": "t", "base_version": 1})),
        ),
        (
            Method::POST,
            format!("/api/scripts/{id}/move"),
            Some(json!({"col": "drafts"})),
        ),
        (
            Method::POST,
            format!("/api/scripts/{id}/portfolio"),
            Some(json!({"on": true})),
        ),
        (Method::POST, format!("/api/scripts/{id}/archive"), None),
        (Method::GET, format!("/api/scripts/{id}/card"), None),
    ];
    for (m, path, body) in api {
        let r = app.anon().api(m.clone(), &path, body.clone()).await;
        assert_eq!(r.status, 401, "anon {path}");
        let r = guest.api(m, &path, body).await;
        assert_eq!(r.status, 403, "guest {path}");
    }
    assert_eq!(col(&app, id), "ready");
    assert_eq!(title_body(&app, note).1, "Secret idea");
}

// ------------------------------------------------------------------ script or bit (issue #103)

async fn set_bit(c: &Client, id: i64, on: bool, base: i64) -> (StatusCode, Value) {
    let r = c
        .api(
            Method::POST,
            &format!("/api/scripts/{id}/bit"),
            Some(json!({ "on": on, "base_version": base })),
        )
        .await;
    let v = if r.body.is_empty() {
        Value::Null
    } else {
        r.json()
    };
    (r.status, v)
}

fn is_bit(app: &TestApp, id: i64) -> bool {
    scalar(app, "SELECT is_bit FROM scripts WHERE id = ?1", id)
}

#[tokio::test]
async fn a_script_switches_to_a_bit_and_back() {
    let app = TestApp::new();
    let body = "INT. FLAT\n\nMAUD\nHello.\n\n[[CUE: Lights]]\n";
    let id = app.add_script("Plant", "first", body);
    let count = |sql: &str| -> i64 { scalar(&app, sql, id) };
    let days = count("SELECT count(*) FROM script_days WHERE script_id = ?1");
    let acts = count("SELECT count(*) FROM activity WHERE ref_id = ?1");
    let v = version(&app, id).await;
    let (st, r) = set_bit(&app.owner(), id, true, v).await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["id"], id);
    assert_eq!(r["is_bit"], true);
    assert_eq!(r["version"], v + 1);
    assert_eq!(r["pages"], 1);
    assert!(is_bit(&app, id));
    assert_eq!(version(&app, id).await, v + 1);
    assert_eq!(
        title_body(&app, id),
        ("Plant".to_string(), body.to_string())
    );
    // no edit day, no activity
    assert_eq!(
        count("SELECT count(*) FROM script_days WHERE script_id = ?1"),
        days
    );
    assert_eq!(
        count("SELECT count(*) FROM activity WHERE ref_id = ?1"),
        acts
    );

    // the same value again changes nothing
    let (st, r) = set_bit(&app.owner(), id, true, v + 1).await;
    assert_eq!(st, 200);
    assert_eq!(r["version"], v + 1);
    assert_eq!(version(&app, id).await, v + 1);

    // a stale base version is the editor's 409
    let (st, r) = set_bit(&app.owner(), id, false, v).await;
    assert_eq!(st, 409);
    assert_eq!(r["error"], "This script changed in another tab — reload");
    assert!(is_bit(&app, id));

    // and back
    let (st, r) = set_bit(&app.owner(), id, false, v + 1).await;
    assert_eq!(st, 200);
    assert_eq!(r["is_bit"], false);
    assert_eq!(r["version"], v + 2);
    assert!(!is_bit(&app, id));
    assert_eq!(title_body(&app, id).1, body);
}

#[tokio::test]
async fn only_live_script_cards_switch() {
    let app = TestApp::new();
    let note = new_note(&app, "An idea\nwith text").await;
    let v = version(&app, note).await;
    assert_eq!(set_bit(&app.owner(), note, true, v).await.0, 404);
    assert!(!is_bit(&app, note));
    assert_eq!(set_bit(&app.owner(), 9999, true, 1).await.0, 404);
    let id = app.add_script("Gone", "first", "x");
    let r = app
        .owner()
        .api(Method::POST, &format!("/api/scripts/{id}/archive"), None)
        .await;
    assert_eq!(r.status, 200);
    let v = version(&app, id).await;
    assert_eq!(set_bit(&app.owner(), id, true, v).await.0, 404);

    // anonymous and guests are refused
    let id = app.add_script("Mine", "final", "x");
    let v = version(&app, id).await;
    assert_eq!(set_bit(&app.anon(), id, true, v).await.0, 401);
    for kind in [GuestKind::Cowriter, GuestKind::Tech, GuestKind::Cast] {
        let guest = app.guest(kind, None, &[id]);
        assert_eq!(set_bit(&guest, id, true, v).await.0, 403);
    }
    assert!(!is_bit(&app, id));
    assert_eq!(version(&app, id).await, v);
}

#[tokio::test]
async fn a_bit_card_says_so_and_stays_a_bit_through_ideas() {
    let app = TestApp::new();
    let note = new_note(&app, "Plants\nSo I bought a plant.\n\nIt died.").await;
    assert_eq!(mv(&app, note, "legs").await, 200);
    let card = app.owner().get(&format!("/api/scripts/{note}/card")).await;
    assert!(card.body.contains("· 1 page</small>"), "{}", card.body);
    assert!(!card.body.contains("bit ·"));
    let v = version(&app, note).await;
    assert_eq!(set_bit(&app.owner(), note, true, v).await.0, 200);
    let today = comedy_is_art::core::time::fmt_day(&comedy_is_art::core::time::today());
    let card = app.owner().get(&format!("/api/scripts/{note}/card")).await;
    assert!(
        card.body
            .contains(&format!("started {today} · bit · 1 page</small>")),
        "{}",
        card.body
    );
    let board = app.owner().get("/sketch/board").await;
    assert!(board.body.contains("· bit · 1 page"));

    // Legs -> Ideas: a note again, is_bit dormant; back in Legs it is a bit again
    assert_eq!(mv(&app, note, "ideas").await, 200);
    assert!(is_bit(&app, note));
    let card = app.owner().get(&format!("/api/scripts/{note}/card")).await;
    assert!(!card.body.contains("bit ·"), "{}", card.body);
    assert_eq!(
        title_body(&app, note).1,
        "Plants\nSo I bought a plant.\n\nIt died."
    );
    assert_eq!(mv(&app, note, "legs").await, 200);
    assert!(is_bit(&app, note));
    let card = app.owner().get(&format!("/api/scripts/{note}/card")).await;
    assert!(card.body.contains("· bit · 1 page"));
    assert_eq!(
        title_body(&app, note),
        (
            "Plants".to_string(),
            "So I bought a plant.\n\nIt died.".to_string()
        )
    );
}
