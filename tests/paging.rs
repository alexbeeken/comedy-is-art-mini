//! Bounded lists (issue #85): every paged list shows its first page, continues through
//! Show more without gaps or repeats, shows true totals, and refuses to return more than
//! its maximum. Board moves stay right while columns are only partly loaded.

use std::collections::HashSet;

use axum::http::Method;
use chrono::Duration;
use comedy_is_art::core::testing::{Client, TestApp};
use comedy_is_art::core::time;
use serde_json::{json, Value};

// ------------------------------------------------------------------ helpers

fn sql(app: &TestApp, batch: &str) {
    app.db()
        .with(|c| c.execute_batch(batch))
        .unwrap_or_else(|e| panic!("{e}: {batch}"));
}

fn day(ago: i64) -> String {
    (time::today_date() - Duration::days(ago))
        .format("%Y-%m-%d")
        .to_string()
}

/// Every value of `attr="…"` in `html`, in order (`&amp;` unescaped).
fn attrs(html: &str, attr: &str) -> Vec<String> {
    let needle = format!("{attr}=\"");
    html.match_indices(&needle)
        .map(|(i, _)| {
            let rest = &html[i + needle.len()..];
            rest[..rest.find('"').unwrap()]
                .replace("&#38;", "&")
                .replace("&amp;", "&")
        })
        .collect()
}

fn ids(html: &str) -> Vec<String> {
    attrs(html, "data-id")
}

/// The single Show more URL in `html`, if any (panics on several).
fn more(html: &str) -> Option<String> {
    let all = attrs(html, "data-more");
    assert!(all.len() <= 1, "several Show more buttons: {all:?}");
    all.into_iter().next()
}

async fn get(c: &Client, path: &str) -> String {
    let r = c.get(path).await;
    assert_eq!(r.status, 200, "{path}: {}", r.body);
    r.body
}

/// Follows Show more from `start` to the end; returns every page's body.
async fn pages(c: &Client, start: Option<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut next = start;
    while let Some(url) = next {
        assert!(out.len() < 200, "runaway paging at {url}");
        let body = get(c, &url).await;
        next = more(&body);
        out.push(body);
    }
    out
}

/// No id twice, and exactly `want` of them.
fn assert_complete(all: &[String], want: usize) {
    let set: HashSet<&String> = all.iter().collect();
    assert_eq!(set.len(), all.len(), "repeats: {all:?}");
    assert_eq!(all.len(), want, "gaps: got {} of {want}", all.len());
}

/// The HTML of one board column (from its `data-col` to the next column).
fn column<'a>(html: &'a str, col: &str) -> &'a str {
    let start = html
        .find(&format!("data-col=\"{col}\""))
        .unwrap_or_else(|| panic!("no column {col}"));
    let rest = &html[start..];
    let end = rest[1..]
        .find("class=\"col\"")
        .map_or(rest.len(), |e| e + 1);
    &rest[..end]
}

fn sticky_ids(col_html: &str) -> Vec<String> {
    // Cards carry data-id; the column itself does not.
    ids(col_html)
}

fn count_in(col_html: &str) -> i64 {
    let i = col_html.find("data-count").unwrap();
    let rest = &col_html[i..];
    let s = &rest[rest.find('>').unwrap() + 1..];
    s[..s.find('<').unwrap()].trim().parse().unwrap()
}

fn db_order(app: &TestApp, sql_text: &str) -> Vec<String> {
    app.db().with(|c| {
        let mut st = c.prepare(sql_text).unwrap();
        st.query_map([], |r| r.get::<_, i64>(0))
            .unwrap()
            .map(|r| r.unwrap().to_string())
            .collect()
    })
}

// ------------------------------------------------------------------ stand-up board

fn stickies(app: &TestApp, col: &str, n: i64) {
    sql(
        app,
        &format!(
            "WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < {n})
             INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at)
             SELECT 'joke', '{col}', '{col} ' || i, i, '{d}', '2026-01-01T10:00:00Z', '2026-01-01T10:00:00Z' FROM k;",
            d = day(3)
        ),
    );
}

#[tokio::test]
async fn standup_board_columns_page_by_30_with_true_counts() {
    let app = TestApp::new();
    stickies(&app, "joke", 150);
    stickies(&app, "observation", 3);
    let c = app.owner();
    let html = get(&c, "/standup/board?group=all").await;
    let joke = column(&html, "joke");
    assert_eq!(sticky_ids(joke).len(), 30);
    assert_eq!(count_in(joke), 150);
    assert!(joke.contains("data-unloaded=\"120\""));
    // A short column: everything, no Show more, no data-unloaded.
    let obs = column(&html, "observation");
    assert_eq!((sticky_ids(obs).len(), count_in(obs)), (3, 3));
    assert!(!obs.contains("data-more") && !obs.contains("data-unloaded"));

    let mut all = sticky_ids(joke);
    for p in pages(&c, more(joke)).await {
        all.extend(ids(&p));
    }
    assert_complete(&all, 150);
    let order = db_order(
        &app,
        "SELECT id FROM stickies WHERE col = 'joke' ORDER BY position, id",
    );
    assert_eq!(all, order, "board order, page after page");

    // The handler caps the page size whatever the client asks.
    let first = more(joke).unwrap();
    let big = get(&c, &format!("{first}&limit=1000")).await;
    assert_eq!(ids(&big).len(), 100);
    let one = get(&c, &format!("{first}&limit=0")).await;
    assert_eq!(ids(&one).len(), 1);
    assert_eq!(
        c.get("/standup/board/more?col=nope").await.status.as_u16(),
        422
    );
}

async fn move_sticky(c: &Client, id: &str, body: Value) -> u16 {
    c.api(
        Method::POST,
        &format!("/api/standup/stickies/{id}/move"),
        Some(body),
    )
    .await
    .status
    .as_u16()
}

#[tokio::test]
async fn moves_into_a_partly_loaded_column_land_where_the_client_shows_them() {
    let app = TestApp::new();
    stickies(&app, "joke", 75);
    stickies(&app, "observation", 3);
    let c = app.owner();
    let html = get(&c, "/standup/board?group=all").await;
    let joke = column(&html, "joke");
    let loaded = sticky_ids(joke);
    let next_page = more(joke).unwrap();
    let obs = sticky_ids(column(&html, "observation"));

    // Dropped below the last loaded card (the client sends after_id): it lands right
    // after it, before every card that is not loaded yet.
    let last = loaded.last().unwrap();
    let moved = &obs[0];
    assert_eq!(
        move_sticky(
            &c,
            moved,
            json!({"col": "joke", "before_id": null, "after_id": last.parse::<i64>().unwrap()})
        )
        .await,
        200
    );
    let order = db_order(
        &app,
        "SELECT id FROM stickies WHERE col = 'joke' AND archived_at IS NULL ORDER BY position, id",
    );
    assert_eq!(&order[30], moved, "right after the 30th card");
    assert_eq!(order[..30], loaded[..]);
    // The page the client already holds a cursor for now starts with the moved card;
    // CIA.more skips it (it is in the DOM), and nothing else repeats or goes missing.
    let p2 = ids(&get(&c, &next_page).await);
    assert_eq!(&p2[0], moved);
    let mut all = loaded.clone();
    all.push(moved.clone());
    for p in pages(&c, Some(next_page.clone())).await {
        for id in ids(&p) {
            if !all.contains(&id) {
                all.push(id);
            }
        }
    }
    assert_complete(&all, 76);

    // "Move to" sends top: it lands above every card, loaded or not.
    let top = &obs[1];
    assert_eq!(
        move_sticky(
            &c,
            top,
            json!({"col": "joke", "before_id": null, "top": true})
        )
        .await,
        200
    );
    // Dropped before a loaded card: just before it.
    let between = &obs[2];
    assert_eq!(
        move_sticky(
            &c,
            between,
            json!({"col": "joke", "before_id": loaded[10].parse::<i64>().unwrap()})
        )
        .await,
        200
    );
    // Reload: the first page shows exactly what the client showed.
    let html = get(&c, "/standup/board?group=all").await;
    let joke = column(&html, "joke");
    let first = sticky_ids(joke);
    assert_eq!(&first[0], top);
    assert_eq!(&first[11], between);
    assert_eq!(first[10], loaded[9]);
    assert_eq!(first[12], loaded[10]);
    assert_eq!(count_in(joke), 78);
    assert_eq!(count_in(column(&html, "observation")), 0);

    // A neighbour that is not in the column is refused, as before.
    assert_eq!(
        move_sticky(
            &c,
            &loaded[0],
            json!({"col": "done", "after_id": loaded[1].parse::<i64>().unwrap()})
        )
        .await,
        422
    );
    // No neighbours and no top: the end, as before paging.
    assert_eq!(
        move_sticky(&c, &loaded[0], json!({"col": "done", "before_id": null})).await,
        200
    );
}

// ------------------------------------------------------------------ sketch board

#[tokio::test]
async fn sketch_board_pages_columns_and_moves_with_partly_loaded_columns() {
    let app = TestApp::new();
    sql(
        &app,
        "WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 70)
         INSERT INTO scripts (title, body, stage, position, first_draft_day, created_at, updated_at)
         SELECT 'Legs ' || i, '', 'first', i, '2026-01-01', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z' FROM k;",
    );
    let note = app.add_note("An idea\nwith legs");
    let c = app.owner();
    let html = get(&c, "/sketch/board?group=all").await;
    let legs = column(&html, "legs");
    let loaded = sticky_ids(legs);
    assert_eq!((loaded.len(), count_in(legs)), (30, 70));
    let mut all = loaded.clone();
    for p in pages(&c, more(legs)).await {
        all.extend(ids(&p));
    }
    assert_complete(&all, 70);
    assert_eq!(
        all,
        db_order(
            &app,
            "SELECT id FROM scripts WHERE col = 'legs' ORDER BY position, id"
        )
    );
    let big = get(&c, &format!("{}&limit=500", more(legs).unwrap())).await;
    assert_eq!(ids(&big).len(), 40, "at most 100, and only what is left");

    // Ideas -> Legs, dropped after the last loaded Legs card.
    let r = c
        .api(
            Method::POST,
            &format!("/api/scripts/{note}/move"),
            Some(json!({"col": "legs", "before_id": null, "after_id": loaded[29].parse::<i64>().unwrap()})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let order = db_order(
        &app,
        "SELECT id FROM scripts WHERE col = 'legs' ORDER BY position, id",
    );
    assert_eq!(order[30], note.to_string());
    // Back to Ideas with "Move to" (top of the column).
    let r = c
        .api(
            Method::POST,
            &format!("/api/scripts/{note}/move"),
            Some(json!({"col": "ideas", "top": true})),
        )
        .await;
    assert_eq!(r.status, 200);
    let html = get(&c, "/sketch/board?group=all").await;
    assert_eq!(count_in(column(&html, "legs")), 70);
    assert_eq!(sticky_ids(column(&html, "ideas")), vec![note.to_string()]);
}

// ------------------------------------------------------------------ ideas wall

#[tokio::test]
async fn ideas_wall_caps_at_100_and_earlier_walls_at_30_days() {
    let app = TestApp::new();
    let today = day(0);
    sql(
        &app,
        &format!(
            "WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 130)
             INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at)
             SELECT 'observation', 'observation', 'today ' || i, i, '{today}',
                    strftime('%Y-%m-%dT%H:%M:%SZ', '2026-01-01 00:00:00', '+' || (i / 2) || ' minutes'),
                    '2026-01-01T00:00:00Z' FROM k;
             WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 45)
             INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at)
             SELECT 'joke', 'joke', 'old ' || i, i, date('{today}', '-' || i || ' days'),
                    '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z' FROM k;"
        ),
    );
    // Pitches today, at the same second as stickies (ties across both tables).
    for i in 0..5 {
        let id = app.add_note(&format!("Pitch {i}"));
        sql(
            &app,
            &format!("UPDATE scripts SET pitch_day = '{today}', created_at = '2026-01-01T00:10:00Z' WHERE id = {id};"),
        );
    }
    let c = app.owner();
    let html = get(&c, "/ideas").await;
    let wall = &html[html.find("id=\"wall\"").unwrap()..html.find("id=\"earlier\"").unwrap()];
    let first = ids(wall);
    assert_eq!(first.len(), 100);
    assert!(html.contains(">135</span> of 100"), "true total");
    let mut all = first.clone();
    for p in pages(&c, more(wall)).await {
        all.extend(ids(&p));
    }
    assert_complete(&all, 135);
    assert_eq!(all.iter().filter(|i| i.starts_with('p')).count(), 5);

    // Earlier walls: the 30 most recent other days, then the rest.
    let earlier = &html[html.find("id=\"earlier\"").unwrap()..];
    let days = attrs(earlier, "href");
    assert_eq!(days.len(), 30);
    let mut all_days = days.clone();
    for p in pages(&c, more(earlier)).await {
        all_days.extend(attrs(&p, "href"));
    }
    assert_complete(&all_days, 45);
    assert_eq!(all_days[0], format!("/ideas?day={}", day(1)));
    let big = get(&c, &format!("{}&limit=1000", more(earlier).unwrap())).await;
    assert_eq!(attrs(&big, "href").len(), 15);
    assert_eq!(c.get("/ideas/more?day=bad").await.status.as_u16(), 422);
}

// ------------------------------------------------------------------ day-group logs

#[tokio::test]
async fn answer_log_pages_days_and_long_days() {
    let app = TestApp::new();
    sql(
        &app,
        &format!(
            "WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 40)
             INSERT INTO answers (question_text, text, day, created_at)
             SELECT 'q', 'a ' || i, date('{t}', '-' || i || ' days'), '2026-01-01T10:00:00Z' FROM k;
             WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 35)
             INSERT INTO answers (question_text, text, day, created_at)
             SELECT 'q', 'busy ' || i, '{t}', '2026-01-01T10:00:00Z' FROM k;",
            t = day(0)
        ),
    );
    let c = app.owner();
    let html = get(&c, "/inspiration/questions").await;
    let groups = attrs(&html, "data-day");
    assert_eq!(groups.len(), 30);
    assert!(html.contains("35 answers"), "true count of the busy day");
    let urls = attrs(&html, "data-more");
    assert_eq!(urls.len(), 2, "the busy day's body and the next groups");
    let (body_url, groups_url) = (&urls[0], &urls[1]);
    assert!(body_url.starts_with("/inspiration/questions/day?day="));
    // The busy day: 30 shown, 5 behind its own Show more.
    let busy_first = &html[html.find("id=\"q-list\"").unwrap()..html.find("data-more=").unwrap()];
    let mut busy = ids(busy_first);
    for p in pages(&c, Some(body_url.clone())).await {
        busy.extend(ids(&p));
    }
    assert_complete(&busy, 35);
    // Older days: 10 more groups, one answer each.
    let mut all_days = groups.clone();
    for p in pages(&c, Some(groups_url.clone())).await {
        all_days.extend(attrs(&p, "data-day"));
    }
    assert_complete(&all_days, 41);
    let big = get(&c, &format!("{body_url}&limit=1000")).await;
    assert_eq!(ids(&big).len(), 5);
}

#[tokio::test]
async fn archive_pages_by_50_and_search_reaches_everything() {
    let app = TestApp::new();
    sql(
        &app,
        "WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 120)
         INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at, archived_at)
         SELECT 'joke', 'joke', CASE WHEN i = 3 THEN 'the needle joke' ELSE 'hay ' || i END, i,
                '2026-01-01', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z',
                strftime('%Y-%m-%dT%H:%M:%SZ', '2026-06-01 12:00:00', '+' || (i / 7) || ' days', '+' || i || ' seconds')
         FROM k;",
    );
    let c = app.owner();
    let html = get(&c, "/standup/archive").await;
    let first = ids(&html);
    assert_eq!(first.len(), 50);
    let mut all = first.clone();
    for p in pages(&c, more(&html)).await {
        all.extend(ids(&p));
    }
    assert_complete(&all, 120);
    // Summary counts are each day's true total even when the day spans two pages.
    let api = c.api(Method::GET, "/api/archive", None).await.json();
    let mut shown = 0;
    for g in api["groups"].as_array().unwrap() {
        let n = g["count"].as_i64().unwrap();
        assert!(n >= g["entries"].as_array().unwrap().len() as i64);
        shown += g["entries"].as_array().unwrap().len();
    }
    assert_eq!(shown, 50);
    let next = api["next"].as_str().unwrap();
    let api2 = c
        .api(
            Method::GET,
            &format!("/api/archive?after={next}&limit=1000"),
            None,
        )
        .await
        .json();
    let rest: usize = api2["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["entries"].as_array().unwrap().len())
        .sum();
    assert_eq!(rest, 70, "capped at 200, and only what is left");
    assert!(api2["next"].is_null());

    // The oldest item (on the last page) is found by search, and opens its day.
    let found = get(&c, "/standup/archive/list?q=needle").await;
    assert_eq!(ids(&found).len(), 1);
    assert!(found.contains("the needle joke") && found.contains(" open "));
}

#[tokio::test]
async fn tape_list_pages_by_day() {
    let app = TestApp::new();
    sql(
        &app,
        &format!(
            "WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 40)
             INSERT INTO tapes (youtube_id, title, day, created_at)
             SELECT 'dQw4w9WgXcQ', 'Set ' || i, date('{t}', '-' || i || ' days'), '2026-01-01T00:00:00Z' FROM k;
             WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 33)
             INSERT INTO tapes (youtube_id, title, day, created_at)
             SELECT 'dQw4w9WgXcQ', 'Busy ' || i, '{t}', '2026-01-01T00:00:00Z' FROM k;",
            t = day(0)
        ),
    );
    let c = app.owner();
    let html = get(&c, "/tape").await;
    let tapes = |h: &str| {
        attrs(h, "href")
            .into_iter()
            .filter(|h| h.starts_with("/tape/"))
            .collect::<Vec<_>>()
    };
    assert_eq!(html.matches("data-ui=\"day-group\"").count(), 30);
    assert!(html.contains(">33</span>"), "true count of the busy day");
    let urls = attrs(&html, "data-more");
    assert_eq!(urls.len(), 2);
    let mut all = tapes(&html);
    for u in urls {
        for p in pages(&c, Some(u)).await {
            all.extend(tapes(&p));
        }
    }
    assert_complete(&all, 73);
}

#[tokio::test]
async fn calendar_day_lists_sessions_50_at_a_time_with_the_true_total() {
    let app = TestApp::new();
    let d = day(1);
    sql(
        &app,
        &format!(
            "WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 60)
             INSERT INTO timer_sessions (day, started_at, ended_at, last_heartbeat_at, focus, seconds)
             SELECT '{d}', strftime('%Y-%m-%dT%H:%M:%SZ', '2026-01-01 00:00:00', '+' || i || ' minutes'),
                    '2026-01-01T23:00:00Z', '2026-01-01T23:00:00Z', 'standup', 60 FROM k;"
        ),
    );
    let c = app.owner();
    let html = get(&c, &format!("/calendar/day/{d}")).await;
    let rows = |h: &str| h.matches("data-ui=\"session-row\"").count();
    assert_eq!(rows(&html), 50);
    assert!(
        html.contains("Sessions · 60 min"),
        "total over every session"
    );
    let mut n = rows(&html);
    for p in pages(&c, more(&html)).await {
        n += rows(&p);
    }
    assert_eq!(n, 60);
    // The month grid sums every session in SQL.
    let month = get(&c, &format!("/calendar?day={d}")).await;
    assert!(month.contains("Sessions · 60 min"));
}

#[tokio::test]
async fn guest_codes_comment_sessions_shows_and_portfolio_page() {
    let app = TestApp::new();
    let ready = app.add_script("Ready one", "final", "INT. GYM\n\nGHOST\nBoo.");
    sql(
        &app,
        &format!(
            "WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 45)
             INSERT INTO guest_codes (kind, code_hash, created_at, expires_at)
             SELECT 'cowriter', randomblob(32), '2026-01-01T00:00:00Z', '2026-01-02T00:00:00Z' FROM k;
             WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 25)
             INSERT INTO comment_sessions (guest_code_id, author, submitted_at)
             SELECT 1, 'Reader ' || i, strftime('%Y-%m-%dT%H:%M:%SZ', '2026-01-01 00:00:00', '+' || i || ' hours') FROM k;
             INSERT INTO comments (session_id, script_id, quote, start_offset, end_offset, text)
             SELECT id, {ready}, 'GYM', 5, 8, 'note' FROM comment_sessions;
             WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 35)
             INSERT INTO shows (name, show_day, created_at)
             SELECT 'Show ' || i, CASE WHEN i % 5 = 0 THEN NULL ELSE date('2026-01-01', '+' || i || ' days') END,
                    '2026-01-01T00:00:00Z' FROM k;
             WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 35)
             INSERT INTO scripts (title, body, stage, position, first_draft_day, finalized_day, in_portfolio, created_at, updated_at)
             SELECT 'Port ' || i, '', 'final', i, '2026-01-01', CASE WHEN i % 4 = 0 THEN NULL ELSE date('2026-01-01', '+' || (i % 9) || ' days') END,
                    1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z' FROM k;"
        ),
    );
    let c = app.owner();

    // Guest codes: 30, then 15.
    let html = get(&c, "/sketch/guests").await;
    let codes = &html[html.find("id=\"g-codes\"").unwrap()..];
    let mut all = ids(codes);
    assert_eq!(all.len(), 30);
    for p in pages(&c, more(codes)).await {
        all.extend(ids(&p));
    }
    assert_complete(&all, 45);
    // The cowriter picker: 36 scripts, 30 then 6.
    let pick = &html[html.find("id=\"g-scripts\"").unwrap()..html.find("id=\"g-error\"").unwrap()];
    let mut boxes = attrs(pick, "value");
    for p in pages(&c, more(pick)).await {
        boxes.extend(attrs(&p, "value"));
    }
    assert_complete(&boxes, 36);

    // Comment sessions: 20, then 5.
    let html = get(&c, &format!("/sketch/scripts/{ready}/comments")).await;
    let sessions = |h: &str| h.matches("data-ui=\"day-group\"").count();
    assert_eq!(sessions(&html), 20);
    let mut n = sessions(&html);
    let mut seen = ids(&html);
    for p in pages(&c, more(&html)).await {
        n += sessions(&p);
        seen.extend(ids(&p));
    }
    assert_eq!(n, 25);
    assert_complete(&seen, 25);

    // Shows: 30, then 5 (dated first, undated last, as before).
    let html = get(&c, "/sketch/shows").await;
    let mut shows = attrs(&html, "data-show");
    assert_eq!(shows.len(), 30);
    for p in pages(&c, more(&html)).await {
        shows.extend(attrs(&p, "data-show"));
    }
    assert_complete(&shows, 35);
    assert_eq!(
        shows,
        db_order(
            &app,
            "SELECT id FROM shows ORDER BY show_day IS NULL, show_day, id"
        )
    );
    // 36 scripts could join a show: a search instead of a 36-entry menu.
    assert!(html.contains("data-add-search") && !html.contains("data-add-select"));
    let show = &shows[0];
    let r = c
        .api(
            Method::GET,
            &format!("/api/shows/{show}/candidates?q=Port"),
            None,
        )
        .await
        .json();
    assert_eq!(r["items"].as_array().unwrap().len(), 30);
    let r2 = c
        .api(Method::GET, r["next"].as_str().unwrap(), None)
        .await
        .json();
    assert_eq!(r2["items"].as_array().unwrap().len(), 5);
    assert!(r2["next"].is_null());

    // Portfolio: 30, then 5 (newest finalized first, undated last).
    let html = get(&c, "/sketch/portfolio").await;
    let list = &html[html.find("id=\"portfolio-list\"").unwrap()..];
    let mut entries = ids(list);
    assert_eq!(entries.len(), 30);
    for p in pages(&c, more(list)).await {
        entries.extend(ids(&p));
    }
    assert_complete(&entries, 35);
    assert_eq!(
        entries,
        db_order(
            &app,
            "SELECT id FROM scripts WHERE in_portfolio = 1 AND stage = 'final'
             ORDER BY finalized_day DESC, id DESC"
        )
    );
}

#[tokio::test]
async fn set_picker_and_backlog_page_by_30() {
    let app = TestApp::new();
    stickies(&app, "tightened", 145);
    let c = app.owner();
    let set = c
        .api(Method::POST, "/api/sets", Some(json!({"name": "S"})))
        .await
        .json()["id"]
        .as_i64()
        .unwrap();
    let first: i64 = db_order(&app, "SELECT id FROM stickies ORDER BY id LIMIT 1")[0]
        .parse()
        .unwrap();
    let r = c
        .api(
            Method::POST,
            &format!("/api/sets/{set}/items"),
            Some(json!({"sticky_id": first})),
        )
        .await;
    assert_eq!(r.status, 200);
    let j = c.api(Method::GET, "/api/sets", None).await.json();
    assert_eq!(j["jokes"].as_array().unwrap().len(), 30);
    assert_eq!(j["jokes_total"], 145);
    assert_eq!(j["backlog"].as_array().unwrap().len(), 30);
    assert_eq!(j["backlog_total"], 144);
    // Follow the backlog to the end.
    let mut all: Vec<String> = j["backlog"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["id"].to_string())
        .collect();
    let mut next = j["backlog_next"].as_str().map(str::to_string);
    while let Some(u) = next {
        let p = c.api(Method::GET, &u, None).await.json();
        all.extend(
            p["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x["id"].to_string()),
        );
        next = p["next"].as_str().map(str::to_string);
    }
    assert_complete(&all, 144);
    // The picker for the set leaves out its joke and searches everything.
    let p = c
        .api(
            Method::GET,
            &format!("/api/sets/jokes?set={set}&limit=1000"),
            None,
        )
        .await
        .json();
    assert_eq!(p["items"].as_array().unwrap().len(), 100, "capped");
    assert_eq!(p["total"], 144);
    let p = c
        .api(Method::GET, "/api/sets/jokes?q=tightened%20145", None)
        .await
        .json();
    assert_eq!(p["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn manage_questions_pages_past_the_seed() {
    let app = TestApp::new();
    sql(
        &app,
        "WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 150)
         INSERT INTO questions (text, builtin, created_at) SELECT 'Own question ' || i, 0, '2026-01-01T00:00:00Z' FROM k;",
    );
    let total: usize = db_order(&app, "SELECT count(*) FROM questions")[0]
        .parse()
        .unwrap();
    let c = app.owner();
    let html = get(&c, "/inspiration/questions/manage").await;
    let list = &html[html.find("id=\"q-manage\"").unwrap()..];
    let mut all = ids(list);
    assert_eq!(all.len(), 500);
    assert!(html.contains(&format!("active of {total}")));
    for p in pages(&c, more(list)).await {
        all.extend(ids(&p));
    }
    assert_complete(&all, total);
}

#[tokio::test]
async fn timer_panel_lists_the_latest_sessions_and_counts_them_all() {
    let app = TestApp::new();
    let d = day(0);
    sql(
        &app,
        &format!(
            "WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 25)
             INSERT INTO timer_sessions (day, started_at, ended_at, last_heartbeat_at, focus, seconds)
             SELECT '{d}', strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (100 - i) || ' minutes'),
                    strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (99 - i) || ' minutes'),
                    strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (99 - i) || ' minutes'), 'sketch', 60 FROM k;"
        ),
    );
    let j = app
        .owner()
        .api(Method::GET, "/api/timer", None)
        .await
        .json();
    assert_eq!(j["sessions_today"].as_array().unwrap().len(), 20);
    assert_eq!(j["sessions_today_total"], 25);
    assert_eq!(j["today_seconds"], 25 * 60);
    assert_eq!(j["by_focus"]["sketch"], 25 * 60);
}

#[tokio::test]
async fn home_streak_reads_back_in_windows() {
    let app = TestApp::new();
    let mut batch = String::new();
    for ago in 1..=300 {
        let d = day(ago);
        batch.push_str(&format!(
            "INSERT INTO timer_sessions (day, started_at, ended_at, last_heartbeat_at, focus, seconds)
             VALUES ('{d}', '2026-01-01T10:00:00Z', '2026-01-01T11:00:00Z', '2026-01-01T11:00:00Z', 'standup', 3600);
             INSERT INTO answers (question_text, text, day, created_at)
             VALUES ('q', 'a', '{d}', '2026-01-01T10:00:00Z'), ('q', 'b', '{d}', '2026-01-01T10:00:00Z'),
                    ('q', 'c', '{d}', '2026-01-01T10:00:00Z');"
        ));
    }
    sql(&app, &batch);
    let html = get(&app.owner(), "/").await;
    assert!(
        html.contains("<dd data-ui=\"stat-value\" data-ui-kind=\"unique\">300 days</dd>"),
        "streak across several windows"
    );
}

#[tokio::test]
async fn caps_on_lists_that_are_bounded_where_they_are_made() {
    let app = TestApp::new();
    let c = app.owner();
    // A tape holds at most 1,000 notes.
    let tape = c
        .api(
            Method::POST,
            "/api/tape",
            Some(json!({"url": "https://youtu.be/dQw4w9WgXcQ"})),
        )
        .await
        .json()["id"]
        .as_i64()
        .unwrap();
    sql(
        &app,
        &format!(
            "WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 1000)
             INSERT INTO tape_notes (tape_id, seconds, text, created_at, updated_at)
             SELECT {tape}, i, 'n', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z' FROM k;"
        ),
    );
    let r = c
        .api(
            Method::POST,
            &format!("/api/tape/{tape}/notes"),
            Some(json!({"seconds": 1, "text": "one more"})),
        )
        .await;
    assert_eq!(r.status.as_u16(), 422);
    // A day holds at most 100 calendar items.
    let d = day(2);
    sql(
        &app,
        &format!(
            "WITH RECURSIVE k(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM k WHERE i < 100)
             INSERT INTO events (day, kind, title, focus, created_at, updated_at)
             SELECT '{d}', 'writing', 'p' || i, 'none', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z' FROM k;"
        ),
    );
    let r = c
        .api(
            Method::POST,
            "/api/calendar/events",
            Some(json!({"day": d, "kind": "writing", "title": "x", "focus": "none"})),
        )
        .await;
    assert_eq!(r.status.as_u16(), 422, "{}", r.body);
}
