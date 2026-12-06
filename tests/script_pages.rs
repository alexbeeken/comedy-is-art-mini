//! Stored page counts (issue #106): `scripts.pages` is right after every statement that
//! changes what the count depends on, the startup backfill fills missing ones, and the
//! board, portfolio, shows and the tech view's version poll agree with the old output.

use axum::http::Method;
use comedy_is_art::core::auth::GuestKind;
use comedy_is_art::core::fountain::{self, Form};
use comedy_is_art::core::testing::TestApp;
use serde_json::{json, Value};

/// About three script pages as a script, a different count as a bit (every line is one
/// paragraph in a bit, so wrapping and blank lines differ).
fn long_text() -> String {
    let mut s = String::from("INT. KITCHEN - DAY\n\n");
    for i in 0..40 {
        s.push_str(&format!(
            "MAUD\nLine number {i} of the long speech, which goes on a little while and then a good while more, past any narrow column of text.\n\n"
        ));
    }
    s
}

fn pages(app: &TestApp, id: i64) -> Option<i64> {
    app.db().with(|c| {
        c.query_row("SELECT pages FROM scripts WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    })
}

fn row(app: &TestApp, id: i64) -> (String, bool, i64) {
    app.db().with(|c| {
        c.query_row(
            "SELECT body, is_bit, version FROM scripts WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    })
}

/// `pages` equals what the reader gives for the stored body and form.
fn assert_right(app: &TestApp, id: i64) {
    let (body, is_bit, _) = row(app, id);
    assert_eq!(
        pages(app, id),
        Some(Form::stored_pages(is_bit, &body)),
        "pages is stale"
    );
}

async fn post(app: &TestApp, path: String, body: Value) -> Value {
    let r = app.owner().api(Method::POST, &path, Some(body)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()
}

async fn mv(app: &TestApp, id: i64, to: &str) {
    post(app, format!("/api/scripts/{id}/move"), json!({ "col": to })).await;
}

#[test]
fn counting_path_matches_paginate() {
    let texts = [
        String::new(),
        "x".to_string(),
        long_text(),
        "===\n===\nA\n===\nB".to_string(),
        format!("{}\n===\n{}", long_text(), long_text()),
        "MAUD\n(quietly)\nHi\nBOB\nYo\n".repeat(60),
    ];
    for t in &texts {
        for form in [Form::Script, Form::Bit] {
            let els = form.parse(t);
            assert_eq!(
                fountain::page_count(&els),
                fountain::paginate(&els).len().max(1)
            );
        }
    }
}

#[tokio::test]
async fn pages_follow_save_bit_switch_and_the_ideas_round_trip() {
    let app = TestApp::new();
    let id = app.add_script("Kitchen", "first", "");
    assert_eq!(pages(&app, id), Some(1));

    // save
    let text = long_text();
    let (_, _, v) = row(&app, id);
    let saved = post_put(&app, id, &text, v).await;
    assert_eq!(pages(&app, id), Some(saved["pages"].as_i64().unwrap()));
    assert!(pages(&app, id).unwrap() > 1);
    assert_right(&app, id);

    // bit switch, both ways, with the right count each time
    let (_, _, v) = row(&app, id);
    let r = post(
        &app,
        format!("/api/scripts/{id}/bit"),
        json!({ "on": true, "base_version": v }),
    )
    .await;
    assert_eq!(pages(&app, id), Some(r["pages"].as_i64().unwrap()));
    assert_right(&app, id);
    let as_bit = pages(&app, id).unwrap();
    let (_, _, v) = row(&app, id);
    let r = post(
        &app,
        format!("/api/scripts/{id}/bit"),
        json!({ "on": false, "base_version": v }),
    )
    .await;
    assert_eq!(pages(&app, id), Some(r["pages"].as_i64().unwrap()));
    assert_right(&app, id);
    assert_ne!(
        as_bit,
        Form::stored_pages(false, &text),
        "the fixture should page differently as a bit"
    );

    // Legs -> Ideas clears it, Ideas -> Legs stores it again; twice, and as a bit
    for bit in [false, true] {
        app.db().with(|c| {
            c.execute("UPDATE scripts SET is_bit = ?1 WHERE id = ?2", (bit, id))
                .unwrap()
        });
        mv(&app, id, "ideas").await;
        assert_eq!(pages(&app, id), None);
        mv(&app, id, "legs").await;
        assert_right(&app, id);
        assert!(pages(&app, id).is_some());
    }

    // a stale switch writes nothing
    let (_, _, v) = row(&app, id);
    let r = app
        .owner()
        .api(
            Method::POST,
            &format!("/api/scripts/{id}/bit"),
            Some(json!({ "on": false, "base_version": v - 1 })),
        )
        .await;
    assert_eq!(r.status, 409);
    assert_right(&app, id);
}

async fn post_put(app: &TestApp, id: i64, body: &str, version: i64) -> Value {
    let r = app
        .owner()
        .api(
            Method::PUT,
            &format!("/api/scripts/{id}"),
            Some(json!({ "body": body, "base_version": version })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()
}

#[tokio::test]
async fn pages_survive_archive_and_restore_and_notes_have_none() {
    let app = TestApp::new();
    let id = app.add_script("Kitchen", "final", &long_text());
    let before = pages(&app, id);
    assert!(before.unwrap() > 1);
    post(&app, format!("/api/scripts/{id}/archive"), json!({})).await;
    let r = app
        .owner()
        .api(
            Method::POST,
            &format!("/api/archive/script/{id}/restore"),
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(pages(&app, id), before);
    assert_right(&app, id);

    let n = app.add_note("A note\nwith text");
    assert_eq!(pages(&app, n), None);
}

#[tokio::test]
async fn startup_backfill_fills_missing_counts_and_is_idempotent() {
    let app = TestApp::new();
    let script = app.add_script("Kitchen", "first", &long_text());
    let bit = app.add_script("Bit", "middle", &long_text());
    let note = app.add_note("A note\nwith text");
    app.db().with(|c| {
        c.execute("UPDATE scripts SET is_bit = 1 WHERE id = ?1", [bit])
            .unwrap();
        c.execute("UPDATE scripts SET pages = NULL", []).unwrap();
    });
    comedy_is_art::features::scripts::startup(&app.state);
    assert_right(&app, script);
    assert_right(&app, bit);
    assert_eq!(pages(&app, note), None);
    // a second run changes nothing, even if a count is (wrongly) kept: only NULLs are filled
    app.db().with(|c| {
        c.execute("UPDATE scripts SET pages = 99 WHERE id = ?1", [script])
            .unwrap()
    });
    comedy_is_art::features::scripts::startup(&app.state);
    assert_eq!(pages(&app, script), Some(99));
}

#[tokio::test]
async fn lists_show_the_same_counts_with_or_without_stored_pages() {
    let app = TestApp::new();
    let id = app.add_script("Kitchen", "final", &long_text());
    let n = Form::stored_pages(false, &long_text());
    let show = app.add_show("Friday", &[id]);
    post(
        &app,
        format!("/api/scripts/{id}/portfolio"),
        json!({ "on": true }),
    )
    .await;
    let o = app.owner();
    let render = |o: comedy_is_art::core::testing::Client| async move {
        (
            o.get("/sketch/board").await.body,
            o.get("/sketch/shows").await.body,
            o.get("/sketch/portfolio").await.body,
        )
    };
    let stored = render(o.clone()).await;
    assert!(stored.0.contains(&format!("{n} pages")));
    assert!(stored.1.contains(&format!("{n} pages")) || stored.1.contains(&format!("{n}")));
    assert!(stored.2.contains(&format!("{n} pages")));
    // the fallback (pages missing) renders the same page
    app.db()
        .with(|c| c.execute("UPDATE scripts SET pages = NULL", []).unwrap());
    let computed = render(o).await;
    // Every page embeds the clock (the timer's "now"); the two renders may fall either
    // side of a second, so that one value is left out of the comparison.
    let clockless = |html: &str| {
        let key = "&#34;now&#34;:&#34;";
        match html.find(key) {
            Some(i) => {
                let from = i + key.len();
                let len = html[from..].find("&#34;").unwrap_or(0);
                format!("{}{}", &html[..from], &html[from + len..])
            }
            None => html.to_string(),
        }
    };
    let strip = |t: &(String, String, String)| (clockless(&t.0), clockless(&t.1), clockless(&t.2));
    assert_eq!(strip(&stored), strip(&computed));
    let _ = show;
}

#[tokio::test]
async fn a_note_card_keeps_its_title_and_excerpt() {
    let app = TestApp::new();
    let long_first = "T".repeat(3000);
    app.add_note(&format!("Short title\n{}", "word ".repeat(500)));
    app.add_note(&format!("{long_first}\nrest"));
    let body = app.owner().get("/sketch/board").await.body;
    assert!(body.contains("Short title"));
    assert!(
        body.contains(&long_first),
        "a long first line is shown whole"
    );
}

#[tokio::test]
async fn versions_poll_for_owner_and_tech_guest() {
    let app = TestApp::new();
    let a = app.add_script("A", "final", "one");
    let b = app.add_script("B", "first", "never ready");
    let c = app.add_script("C", "final", "gone");
    let show = app.add_show("Friday", &[a, b, c]);
    let tech = app.guest(GuestKind::Tech, Some(show), &[]);
    let path = format!("/api/shows/{show}/versions");

    let ready_version: i64 = row(&app, c).2;
    // C leaves Ready: guests keep its Ready version, the owner sees the live one
    mv(&app, c, "drafts").await;
    let (_, _, v) = row(&app, c);
    post_put(&app, c, "edited since", v).await;
    let live: i64 = row(&app, c).2;
    assert!(live > ready_version);

    let owner = app.owner().api(Method::GET, &path, None).await.json();
    assert_eq!(owner[a.to_string()], row(&app, a).2);
    assert_eq!(owner[b.to_string()], row(&app, b).2);
    assert_eq!(owner[c.to_string()], live);

    let g = tech.api(Method::GET, &path, None).await.json();
    assert_eq!(g[a.to_string()], row(&app, a).2);
    // never Ready: a guest does not see it at all
    assert!(g.get(b.to_string()).is_none());
    // the snapshot's version
    assert_eq!(g[c.to_string()], ready_version);
    assert_eq!(g.as_object().unwrap().len(), 2);
}
